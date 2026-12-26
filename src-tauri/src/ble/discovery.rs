use std::{sync::Arc, time::Duration};

use sha2::{Digest, Sha256};
use tokio::{sync::oneshot, time};
use uuid::Uuid;

use super::{
    Hub,
    radio::{Discovery, ScanGuard},
    types::{Device, Fault, Result, Scan, ScanPhase},
};

const MAX_DEVICES: usize = 128;

fn merge(scan: &mut Scan, salt: Uuid, event: Discovery) {
    if let Some(old) = scan
        .devices
        .iter_mut()
        .find(|d| d.address.value == event.address.value)
    {
        if !event.name.is_empty() {
            old.name = event.name;
        }
        if event.address.random.is_some() {
            old.address.random = event.address.random;
        }
        old.rssi = event.rssi;
        old.hint |= event.hint;
        return;
    }
    if scan.devices.len() >= MAX_DEVICES {
        scan.limited = true;
        return;
    }
    // One anonymous alias per observed address in this app session. A private
    // address change cannot be used as proof of physical identity.
    let mut digest = Sha256::new();
    digest.update(salt.as_bytes());
    digest.update(event.address.value.to_le_bytes());
    let mut alias = [0; 16];
    alias.copy_from_slice(&digest.finalize()[..16]);
    scan.devices.push(Device {
        id: uuid::Builder::from_random_bytes(alias).into_uuid(),
        name: event.name,
        suffix: format!("{:04X}", event.address.value & 0xffff),
        address: event.address,
        rssi: event.rssi,
        hint: event.hint,
    });
}

impl Hub {
    pub(super) fn scan(self: &Arc<Self>) -> Result<()> {
        let (stop, mut cancel) = oneshot::channel();
        let id = Uuid::new_v4();
        self.change(|core| {
            if core.scanning() || core.exiting {
                return Err(Fault::Busy);
            }
            core.scan_stop = Some(stop);
            core.view.scan = Scan {
                id: Some(id),
                phase: ScanPhase::Starting,
                ..Scan::default()
            };
            Ok(())
        })?;
        let hub = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = &mut cancel => Ok(ScanPhase::Cancelled),
                result = hub.collect(id) => result.map(|_| ScanPhase::Complete),
            };
            let _ = hub.change(|core| {
                if core.view.scan.id != Some(id) {
                    return Err(Fault::Stale);
                }
                core.scan_stop = None;
                let scan = &mut core.view.scan;
                if scan.phase == ScanPhase::Cancelling {
                    scan.phase = ScanPhase::Cancelled;
                } else {
                    scan.phase = result.unwrap_or(ScanPhase::Failed);
                    scan.problem = result.err().map(|fault| match fault {
                        Fault::ScanStage(stage, code) => {
                            format!("{}（{stage}，0x{code:08X}）", fault.message())
                        }
                        _ => fault.message().to_owned(),
                    });
                }
                Ok(())
            });
        });
        Ok(())
    }

    pub(super) fn cancel_scan(&self, id: Uuid) -> Result<()> {
        self.change(|core| {
            if core.view.scan.id != Some(id) {
                return Err(Fault::Stale);
            }
            if let Some(stop) = core.scan_stop.take() {
                core.view.scan.phase = ScanPhase::Cancelling;
                let _ = stop.send(());
            }
            Ok(())
        })
    }

    async fn collect(&self, id: Uuid) -> Result<()> {
        let mut guard = time::timeout(Duration::from_secs(6), ScanGuard::start())
            .await
            .map_err(|_| Fault::Radio)??;
        let mut scan = Scan {
            id: Some(id),
            phase: ScanPhase::Scanning,
            ..Scan::default()
        };
        let mut tick = time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let end = time::sleep(Duration::from_secs(12));
        tokio::pin!(end);
        loop {
            tokio::select! {
                biased;
                _ = &mut end => break,
                _ = tick.tick() => {
                    guard.check_running()?;
                    self.change(|core| {
                        if core.view.scan.id != Some(id) || core.scan_stop.is_none() {
                            return Err(Fault::Stale);
                        }
                        core.view.scan = scan.clone();
                        Ok(())
                    })?;
                }
                event = guard.events.recv() => {
                    merge(&mut scan, self.salt, event.ok_or(Fault::Scan)?);
                }
            }
        }
        self.change(|core| {
            if core.view.scan.id != Some(id) || core.scan_stop.is_none() {
                return Err(Fault::Stale);
            }
            core.view.scan = scan;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ble::types::Address;

    fn item(value: u64, name: &str) -> Discovery {
        Discovery {
            address: Address {
                value,
                random: Some(true),
            },
            name: name.into(),
            rssi: -45,
            hint: false,
        }
    }

    #[test]
    fn same_name_different_sources_never_merge_and_no_raw_address_reaches_the_ui() {
        let mut scan = Scan::default();
        let salt = Uuid::new_v4();
        merge(&mut scan, salt, item(1, ""));
        let alias = scan.devices[0].id;
        merge(&mut scan, salt, item(1, "same"));
        merge(&mut scan, salt, item(2, "same"));
        merge(&mut scan, salt, item(1, ""));
        assert_eq!(scan.devices.len(), 2);
        assert_eq!(scan.devices[0].name, "same");
        assert_eq!(scan.devices[0].id, alias);
        assert_ne!(scan.devices[1].id, alias);
        let output = serde_json::to_value(&scan.devices[0]).unwrap();
        assert!(output.get("address").is_none());
        let mut rescan = Scan::default();
        merge(&mut rescan, salt, item(1, "renamed"));
        assert_eq!(rescan.devices[0].id, alias);
        let mut restart = Scan::default();
        merge(&mut restart, Uuid::new_v4(), item(1, "renamed"));
        assert_ne!(restart.devices[0].id, alias);
    }

    #[test]
    fn scan_results_have_a_visible_limit_and_late_cancellation_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::binding::Bindings::new(
            dir.path().join("diagnostics"),
            Uuid::new_v4(),
        ));
        let mut scan = Scan {
            id: Some(Uuid::new_v4()),
            ..Scan::default()
        };
        for i in 1..=(MAX_DEVICES + 1) {
            merge(&mut scan, hub.salt, item(i as u64, ""));
        }
        assert!(scan.limited);
        assert_eq!(scan.devices.len(), MAX_DEVICES);
        hub.change(|c| {
            c.view.scan = scan;
            Ok(())
        })
        .unwrap();
        assert_eq!(hub.cancel_scan(Uuid::new_v4()), Err(Fault::Stale));
        assert!(!hub.bindings.directory.exists());
    }
}
