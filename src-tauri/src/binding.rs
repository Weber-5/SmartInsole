//! Physical confirmation belongs to one live logical source. Neither changing
//! tabs nor a WebView reload owns a binding. Dropping its stream releases it.
use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    diagnostics::{Arrival, checked_directory, verify_file},
    serial::protocol::{Frame, Side},
};

pub mod calibration;
#[cfg(test)]
mod tests;

const STALE: &str = "核验状态已变化，请重新核对当前足侧和来源。";
const BUSY: &str = "来源或足侧已被占用。请先解除原核验，串口与蓝牙不能混合绑定。";
const STORAGE: &str = "核验结论未能保存，请检查留样目录和磁盘空间后重试。";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub side: Side,
    pub ticket: Uuid,
    pub action: Action,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Begin,
    Point { channel: u8 },
    Confirm,
    SetLayout { layout: Option<Layout> },
    Calibrate { kind: calibration::Kind },
    InvalidateCalibration,
    Reset,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub enum Layout {
    #[serde(rename = "sole273-v1")]
    Sole273,
    #[serde(rename = "sole273-v1-drawing")]
    Drawing273,
}

impl Layout {
    pub fn snapshot(self) -> serde_json::Value {
        match self {
            Self::Sole273 | Self::Drawing273 => {
                serde_json::from_str(include_str!("../../src/assets/sole273.json"))
                    .expect("bundled sole geometry")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "transport", rename_all_fields = "camelCase")]
pub enum Source {
    #[serde(rename = "serial")]
    Serial { connection_epoch: Uuid },
    #[serde(rename = "BLE")]
    Ble {
        connection_epoch: Uuid,
        source_id: Uuid,
        subscription_id: Uuid,
    },
}

impl Source {
    pub(crate) fn independent(self, other: Self) -> bool {
        match (self, other) {
            // Two distinct, opposite tags may share a receiver. Never combine
            // endpoints from unrelated sessions or across transports.
            (
                Self::Serial {
                    connection_epoch: a,
                },
                Self::Serial {
                    connection_epoch: b,
                },
            ) => a == b,
            (
                Self::Ble {
                    connection_epoch: a,
                    source_id: x,
                    subscription_id: i,
                },
                Self::Ble {
                    connection_epoch: b,
                    source_id: y,
                    subscription_id: j,
                },
            ) => a != b && x != y && i != j,
            _ => false,
        }
    }
}

#[derive(Clone)]
pub struct Bindings {
    pub directory: PathBuf,
    pub host: Uuid,
    pub trials: Arc<crate::trial::Recorder>,
    slots: Arc<Mutex<[Option<Source>; 2]>>,
}

impl Bindings {
    pub fn new(directory: PathBuf, host: Uuid) -> Self {
        Self {
            directory,
            host,
            slots: Arc::default(),
            trials: Arc::default(),
        }
    }

    fn claim(&self, side: Side, source: Source) -> Result<Claim, &'static str> {
        let mut slots = self.slots.lock().unwrap();
        let index = side.index();
        if slots[index].is_some()
            || slots[1 - index].is_some_and(|other| !source.independent(other))
        {
            return Err(BUSY);
        }
        slots[index] = Some(source);
        Ok(Claim {
            registry: self.clone(),
            source,
            side,
            id: Uuid::new_v4(),
            invalidated: false,
        })
    }
}

struct Claim {
    registry: Bindings,
    source: Source,
    side: Side,
    id: Uuid,
    invalidated: bool,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.registry
            .trials
            .release(self.side, self.id, self.invalidated);
        self.registry.slots.lock().unwrap()[self.side.index()] = None;
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub ticket: Uuid,
    pub order: Vec<u8>,
    pub drop_v: Option<[f64; 6]>,
    pub verified: bool,
    pub receipt: Option<Uuid>,
    pub layout: Option<Layout>,
    pub calibration: calibration::Profile,
}

struct Presses {
    unloaded: [f64; 6],
    drop_v: [f64; 6],
    order: Vec<u8>,
}

pub struct Check {
    ticket: Uuid,
    presses: Option<Presses>,
    claim: Option<Claim>,
    layout: Option<Layout>,
    calibration: calibration::Station,
}

impl Default for Check {
    fn default() -> Self {
        Self {
            ticket: Uuid::new_v4(),
            presses: None,
            claim: None,
            layout: None,
            calibration: calibration::Station::default(),
        }
    }
}

impl Check {
    pub fn view(&self) -> View {
        View {
            ticket: self.ticket,
            order: self
                .presses
                .as_ref()
                .map(|p| p.order.clone())
                .unwrap_or_default(),
            drop_v: self.presses.as_ref().map(|p| p.drop_v),
            verified: self.claim.is_some(),
            receipt: self.claim.as_ref().map(|c| c.id),
            layout: self.layout,
            calibration: self.calibration.profile.clone(),
        }
    }

    pub fn update(&mut self, now: std::time::Instant) {
        self.calibration.poll(now);
    }

    pub fn interrupt(&mut self) {
        self.calibration
            .invalidate("信号已中断，请重新核验足侧并校准。");
        self.ticket = Uuid::new_v4();
        if let Some(claim) = &mut self.claim {
            claim.invalidated = true;
        }
        self.claim = None;
        self.layout = None;
        self.presses = None;
    }

    pub fn frame(&mut self, frame: Frame<'_>) {
        if let Some(claim) = &self.claim {
            self.calibration.receive(claim, frame.values, frame.time);
            claim
                .registry
                .trials
                .observe(claim.side, claim.id, self.ticket, frame);
        } else {
            self.observe(frame.values.fsr_v);
        }
    }

    pub fn finish_batch(&mut self, time: Arrival) {
        if let Some(claim) = &self.claim {
            self.calibration.finish(claim, time);
        }
    }

    fn observe(&mut self, volts: [f64; 6]) {
        if self.claim.is_none()
            && let Some(p) = &mut self.presses
        {
            for (i, v) in volts.into_iter().enumerate() {
                let drop = p.unloaded[i] - v;
                if drop.is_finite() && !p.order.contains(&(i as u8 + 1)) {
                    p.drop_v[i] = p.drop_v[i].max(drop);
                }
            }
        }
    }

    pub async fn apply(
        &mut self,
        registry: &Bindings,
        source: Source,
        request: Request,
        volts: [f64; 6],
        time: Arrival,
    ) -> Result<(), &'static str> {
        if request.ticket != self.ticket {
            return Err(STALE);
        }
        if let Some(claim) = &self.claim {
            claim.registry.trials.prepare_change(claim.side, claim.id)?;
        }
        match request.action {
            Action::Begin if self.presses.is_none() => {
                self.presses = Some(Presses {
                    unloaded: volts,
                    drop_v: [0.; 6],
                    order: Vec::new(),
                });
            }
            Action::Point { channel } if self.claim.is_none() && (1..=6).contains(&channel) => {
                let p = self.presses.as_mut().ok_or(STALE)?;
                if p.order.contains(&channel) {
                    return Err(STALE);
                }
                if p.drop_v[usize::from(channel - 1)] <= 0. {
                    return Err("该通道还没有相对空载的压降，请按压对应实物点并观察读数。");
                }
                p.order.push(channel);
                // A single observation cannot count as multiple manual presses.
                // Keep the confirmed peaks. Other channels need fresh input.
                for (i, drop) in p.drop_v.iter_mut().enumerate() {
                    if !p.order.contains(&(i as u8 + 1)) {
                        *drop = 0.;
                    }
                }
            }
            Action::Confirm if self.claim.is_none() => {
                let p = self
                    .presses
                    .as_ref()
                    .filter(|p| p.order.len() == 6)
                    .ok_or(STALE)?;
                let claim = registry.claim(request.side, source)?;
                let id = claim.id;
                let record = serde_json::json!({
                    "schema":"smartsole.binding.v1", "appVersion":env!("CARGO_PKG_VERSION"),
                    "id":id, "hostSession":registry.host, "source":source, "side":request.side,
                    "wireLabel":request.side.wire(), "confirmedChannels":p.order,
                    "confirmedUnixMs":time.unix_ms(),
                });
                let root = registry.directory.clone();
                tokio::task::spawn_blocking(move || {
                    persist(root, format!("T06-{id}.json"), record)
                })
                .await
                .map_err(|_| STORAGE)??;
                self.claim = Some(claim);
                // Channel verification alone does not confirm this pair's dimensions.
                self.layout = Some(Layout::Drawing273);
            }
            Action::SetLayout { layout } => {
                self.claim
                    .as_ref()
                    .filter(|c| c.source == source && c.side == request.side)
                    .ok_or("请先完成本脚的六点核验并保存。")?;
                self.layout = layout;
            }
            Action::Calibrate { kind } => {
                self.claim
                    .as_ref()
                    .filter(|c| c.source == source && c.side == request.side)
                    .ok_or("请先完成本脚的六点核验并保存。")?;
                let unloaded = self.presses.as_ref().ok_or(STALE)?.unloaded;
                self.calibration.begin(kind, time, unloaded)?;
            }
            Action::InvalidateCalibration if self.claim.is_some() => {
                self.layout = None;
                self.calibration
                    .invalidate("设备已移位，请在新位置重新校准。");
            }
            Action::Reset => {
                *self = Self::default();
                return Ok(());
            }
            _ => return Err(STALE),
        }
        self.ticket = Uuid::new_v4();
        Ok(())
    }
}

fn persist(root: PathBuf, name: String, record: serde_json::Value) -> Result<(), &'static str> {
    std::fs::create_dir_all(&root).map_err(|_| STORAGE)?;
    checked_directory(&root).map_err(|_| STORAGE)?;
    let mut file = tempfile::NamedTempFile::new_in(&root).map_err(|_| STORAGE)?;
    let bytes = serde_json::to_vec_pretty(&record).map_err(|_| STORAGE)?;
    file.write_all(&bytes).map_err(|_| STORAGE)?;
    file.as_file().sync_all().map_err(|_| STORAGE)?;
    verify_file(file.path(), Sha256::new().chain_update(bytes)).map_err(|_| STORAGE)?;
    file.persist_noclobber(root.join(name))
        .map_err(|_| STORAGE)?;
    Ok(())
}
