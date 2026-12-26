mod capture;
mod discovery;
mod gatt;
mod link;
mod radio;
pub(crate) mod review;
mod types;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::{State, ipc::Channel};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::{CommandError, binding::Bindings, feed::Feed};
use types::{Command, Fault, Link, Overview, Phase, Receipt, Result, ScanPhase, Side};

struct Core {
    view: Overview,
    controls: HashMap<Uuid, link::Control>,
    scan_stop: Option<oneshot::Sender<()>>,
    exiting: bool,
}

impl Core {
    fn busy(&self) -> bool {
        self.view
            .links
            .iter()
            .any(|s| s.recording.is_some() || s.saving)
    }

    fn scanning(&self) -> bool {
        matches!(
            self.view.scan.phase,
            ScanPhase::Starting | ScanPhase::Scanning | ScanPhase::Cancelling
        )
    }

    fn disconnect(&mut self, epoch: Option<Uuid>) -> Result<()> {
        let matches = |item: &&mut Link| epoch.is_none_or(|id| item.epoch == id);
        if self
            .view
            .links
            .iter()
            .any(|s| epoch.is_none_or(|id| id == s.epoch) && (s.recording.is_some() || s.saving))
        {
            return Err(Fault::Busy);
        }
        for item in self.view.links.iter_mut().filter(matches) {
            if let Some(control) = self.controls.get(&item.epoch) {
                item.phase = Phase::Closing;
                item.readings = None;
                self.view.dual_ready = false;
                control.cancel();
            }
        }
        Ok(())
    }
}

pub struct Hub {
    core: Mutex<Core>,
    feed: Feed<Overview>,
    bindings: Bindings,
    origin: Instant,
    salt: Uuid,
}

pub enum OnClose {
    Now,
    Wait,
    Drain,
}

impl Hub {
    pub fn trial_device(
        &self,
        side: crate::serial::protocol::Side,
    ) -> Option<crate::trial::Device> {
        let core = self.core.lock().unwrap();
        let l = core.view.links.iter().find(|l| {
            l.phase == Phase::Subscribed
                && l.side.map(|s| s.foot()) == Some(side)
                && l.recording.is_none()
                && !l.saving
        })?;
        let source = crate::binding::Source::Ble {
            connection_epoch: l.epoch,
            subscription_id: l.subscription?,
            source_id: l.device.id,
        };
        let readings = l.readings.as_ref()?;
        if readings.conflict.is_some() {
            return None;
        }
        let feature = l.features.iter().find(|f| Some(f.id) == l.selected)?;
        crate::trial::Device::from_reading(
            &readings.sides[side.index()],
            source,
            serde_json::json!({"feature":feature}),
        )
    }

    pub fn new(bindings: Bindings) -> Self {
        let view = Overview {
            directory: bindings.directory.to_string_lossy().into_owned(),
            ..Overview::default()
        };
        Self {
            feed: Feed::new(view.clone()),
            core: Mutex::new(Core {
                view,
                controls: HashMap::new(),
                scan_stop: None,
                exiting: false,
            }),
            bindings,
            salt: Uuid::new_v4(),
            origin: Instant::now(),
        }
    }

    // Only short in-memory changes occur under the registry lock. GATT,
    // callback delivery and all file I/O are outside it.
    fn change<T>(&self, action: impl FnOnce(&mut Core) -> Result<T>) -> Result<T> {
        let mut core = self.core.lock().unwrap();
        let result = action(&mut core)?;
        core.view.dual_ready = core.view.both_verified();
        self.feed.latest.send_replace(core.view.clone());
        Ok(result)
    }

    fn update<T>(&self, epoch: Uuid, action: impl FnOnce(&mut Link) -> T) -> Result<T> {
        self.change(|core| {
            if !core.controls.contains_key(&epoch) {
                return Err(Fault::Stale);
            }
            let view = core
                .view
                .links
                .iter_mut()
                .find(|item| item.epoch == epoch)
                .filter(|item| item.phase != Phase::Closing)
                .ok_or(Fault::Stale)?;
            Ok(action(view))
        })
    }

    fn assign(&self, epoch: Uuid, side: Option<Side>) -> Result<()> {
        self.change(|core| {
            if side.is_some()
                && core.view.links.iter().any(|item| {
                    item.epoch != epoch
                        && item.side == side
                        && core.controls.contains_key(&item.epoch)
                })
            {
                return Err(Fault::Conflict);
            }
            let link = core
                .view
                .links
                .iter_mut()
                .find(|s| s.epoch == epoch)
                .filter(|s| s.phase == Phase::Subscribed && !s.saving && s.recording.is_none())
                .ok_or(Fault::Stale)?;
            link.side = side;
            link.readings = None;
            Ok(())
        })
    }

    fn remember(&self, receipt: Receipt) {
        let _ = self.change(|core| {
            if let Some(item) = core
                .view
                .links
                .iter_mut()
                .find(|item| item.epoch == receipt.epoch)
            {
                item.recording = None;
                item.saving = false;
            }
            core.view.recent.insert(0, receipt);
            core.view.recent.truncate(16);
            if !core.busy() {
                core.view.close_blocked = false;
            }
            Ok(())
        });
    }

    fn connect(self: &Arc<Self>, id: Uuid) -> Result<()> {
        let (epoch, device, worker) = self.change(|core| {
            if core.exiting || core.controls.len() >= 2 {
                return Err(Fault::Busy);
            }
            let device = core
                .view
                .scan
                .devices
                .iter()
                .chain(core.view.links.iter().map(|l| &l.device))
                .find(|d| d.id == id)
                .cloned()
                .ok_or(Fault::Missing)?;
            if core.view.links.iter().any(|l| {
                (l.device.id == id || l.device.address.value == device.address.value)
                    && core.controls.contains_key(&l.epoch)
            }) {
                return Err(Fault::Conflict);
            }
            core.view.links.retain(|l| l.device.id != id);
            if core.view.links.len() >= 2 {
                let index = core
                    .view
                    .links
                    .iter()
                    .position(|l| !core.controls.contains_key(&l.epoch))
                    .ok_or(Fault::Busy)?;
                core.view.links.remove(index);
            }
            let epoch = Uuid::new_v4();
            let (control, worker) = link::Worker::new(epoch);
            core.controls.insert(epoch, control);
            core.view.links.push(Link::new(device.clone(), epoch));
            Ok((epoch, device, worker))
        })?;
        let hub = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = worker.run(&hub, device).await;
            hub.finish(epoch, result.err());
        });
        Ok(())
    }

    fn finish(&self, epoch: Uuid, failure: Option<Fault>) {
        let _ = self.change(|core| {
            core.controls.remove(&epoch).ok_or(Fault::Stale)?;
            let link = core
                .view
                .links
                .iter_mut()
                .find(|s| s.epoch == epoch)
                .ok_or(Fault::Stale)?;
            link.problem = failure.map(Fault::message);
            link.phase = if failure.is_some() {
                Phase::Failed
            } else {
                Phase::Disconnected
            };
            link.features.clear();
            link.subscription = None;
            link.selected = None;
            link.side = None;
            link.preview = None;
            link.readings = None;
            link.recording = None;
            link.saving = false;
            if !core.busy() {
                core.view.close_blocked = false;
            }
            Ok(())
        });
    }

    pub fn request_close(&self) -> OnClose {
        let mut core = self.core.lock().unwrap();
        if core.busy() {
            core.view.close_blocked = true;
            self.feed.latest.send_replace(core.view.clone());
            return OnClose::Wait;
        }
        if core.controls.is_empty() && !core.scanning() {
            return OnClose::Now;
        }
        if core.exiting {
            return OnClose::Wait;
        }
        core.exiting = true;
        if let Some(cancel) = core.scan_stop.take() {
            core.view.scan.phase = ScanPhase::Cancelling;
            let _ = cancel.send(());
        }
        let _ = core.disconnect(None);
        self.feed.latest.send_replace(core.view.clone());
        OnClose::Drain
    }

    pub async fn drained(&self) {
        loop {
            {
                let core = self.core.lock().unwrap();
                if core.controls.is_empty() && !core.scanning() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn show_directory(&self) -> Result<()> {
        crate::diagnostics::checked_directory(&self.bindings.directory)?;
        let windows = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or(Fault::Folder)?;
        std::process::Command::new(windows.join("explorer.exe"))
            .arg(&self.bindings.directory)
            .spawn()
            .map_err(|_| Fault::Folder)?;
        Ok(())
    }

    async fn execute(self: &Arc<Self>, command: Command) -> Result<()> {
        match command {
            Command::Scan => self.scan(),
            Command::CancelScan { scan_id } => self.cancel_scan(scan_id),
            Command::Connect { device_id } => self.connect(device_id),
            Command::Disconnect { epoch } => self.change(|c| c.disconnect(Some(epoch))),
            Command::DisconnectAll => self.change(|c| c.disconnect(None)),
            Command::ShowDirectory => self.show_directory(),
            Command::Operate { epoch, operation } => {
                let reply = {
                    let core = self.core.lock().unwrap();
                    if core.exiting {
                        return Err(Fault::Busy);
                    }
                    core.controls
                        .get(&epoch)
                        .ok_or(Fault::Stale)?
                        .send(operation)?
                };
                reply.await.unwrap_or(Err(Fault::Stale))
            }
        }
    }
}

#[tauri::command]
pub async fn ble_action(
    hub: State<'_, Arc<Hub>>,
    request_id: Uuid,
    command: Command,
) -> std::result::Result<(), CommandError> {
    hub.execute(command).await.map_err(|fault| CommandError {
        request_id,
        code: "BLE_OPERATION_FAILED",
        scope: "bluetooth",
        message: fault.message(),
        retryable: true,
    })
}

#[tauri::command]
pub fn subscribe_ble(hub: State<'_, Arc<Hub>>, subscription_id: Uuid, channel: Channel<Overview>) {
    hub.feed.subscribe(subscription_id, channel);
}

#[tauri::command]
pub fn ack_ble(hub: State<'_, Arc<Hub>>, subscription_id: Uuid) {
    hub.feed.acknowledge(subscription_id);
}
