//! One live source per physical side. A claim follows a valid tagged stream.
//! A claim does not certify that the shoe or drawing has been physically checked.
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

const STALE: &str = "数据来源已变化，请重新连接后再试。";
const BUSY: &str = "该脚已由其他设备接入。请断开重复来源，串口与蓝牙不能混用。";
const STORAGE: &str = "校准结果未能保存，请检查目录和磁盘空间。";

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
    SetLayout { layout: Option<Layout> },
    Calibrate { kind: calibration::Kind },
    InvalidateCalibration,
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
    pub receipt: Option<Uuid>,
    pub layout: Option<Layout>,
    pub calibration: calibration::Profile,
}

pub struct Check {
    ticket: Uuid,
    claim: Option<Claim>,
    layout: Option<Layout>,
    calibration: calibration::Station,
}

impl Default for Check {
    fn default() -> Self {
        Self {
            ticket: Uuid::new_v4(),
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
            .invalidate("信号已中断，请重新连接并校准。");
        self.ticket = Uuid::new_v4();
        if let Some(claim) = &mut self.claim {
            claim.invalidated = true;
        }
        self.claim = None;
        self.layout = None;
    }

    pub fn frame(
        &mut self,
        registry: &Bindings,
        source: Source,
        side: Side,
        frame: Frame<'_>,
    ) -> Result<(), &'static str> {
        if self.claim.is_none() {
            self.claim = Some(registry.claim(side, source)?);
            self.layout = Some(Layout::Drawing273);
        }
        let claim = self.claim.as_ref().ok_or(STALE)?;
        if claim.source != source || claim.side != side {
            return Err(STALE);
        }
        self.calibration.receive(claim, frame.values, frame.time);
        registry.trials.observe(side, claim.id, self.ticket, frame);
        Ok(())
    }

    pub fn finish_batch(&mut self, time: Arrival) {
        if let Some(claim) = &self.claim {
            self.calibration.finish(claim, time);
        }
    }

    pub fn configure(
        &mut self,
        request: Request,
        volts: [f64; 6],
        time: Arrival,
    ) -> Result<(), &'static str> {
        let claim = self
            .claim
            .as_ref()
            .filter(|c| c.side == request.side && request.ticket == self.ticket)
            .ok_or(STALE)?;
        claim.registry.trials.prepare_change(claim.side, claim.id)?;
        match request.action {
            Action::SetLayout { layout } => self.layout = layout,
            Action::Calibrate { kind } => self.calibration.begin(kind, time, volts)?,
            Action::InvalidateCalibration => {
                self.layout = None;
                self.calibration
                    .invalidate("设备已移位，请在新位置重新校准。");
            }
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
