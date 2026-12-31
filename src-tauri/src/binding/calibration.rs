//! References live only as long as the live source. Saving an
//! audit record never restores a reference into a new connection.
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Claim, persist};
use crate::{diagnostics::Arrival, serial::protocol::Measurements};

#[cfg(test)]
mod tests;

const WINDOW: Duration = Duration::from_secs(2);
const MAX_GAP: Duration = Duration::from_millis(500);
const LOST: &str = "有效帧中断，请检查接收频率与连接后重试。";
const MOVING: &str = "未保持静止，请将鞋垫平放后重试。";
const LOADED: &str = "电压不稳定或低于归零开始值，请移开双脚后重试。";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Pressure,
    Imu,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Values {
    Pressure {
        baseline_v: [f64; 6],
        span_v: [f64; 6],
    },
    Imu {
        gyro_bias_dps: [f64; 3],
        gravity_direction: [f64; 3],
        gyro_span_dps: [f64; 3],
        acceleration_span_g: [f64; 3],
    },
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Status {
    #[default]
    Idle,
    Running {
        at: String,
    },
    Saving {
        at: String,
    },
    Failed {
        at: String,
        message: &'static str,
    },
    Ready {
        at: String,
        id: Uuid,
        frames: usize,
        duration_ms: u64,
        values: Values,
    },
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Profile {
    pub pressure: Status,
    pub imu: Status,
}

impl Profile {
    fn slot(&mut self, kind: Kind) -> &mut Status {
        match kind {
            Kind::Pressure => &mut self.pressure,
            Kind::Imu => &mut self.imu,
        }
    }
}

struct Window {
    kind: Kind,
    started: Arrival,
    initial_volts: [f64; 6],
    first: Option<Arrival>,
    last: Instant,
    frames: Vec<Measurements>,
}

fn norm(v: [f64; 3]) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}

fn stats<const N: usize>(
    samples: &[Measurements],
    get: fn(&Measurements) -> [f64; N],
) -> ([f64; N], [f64; N]) {
    let mut span = [0.; N];
    let median = std::array::from_fn(|axis| {
        let mut v: Vec<_> = samples.iter().map(|s| get(s)[axis]).collect();
        v.sort_unstable_by(f64::total_cmp);
        span[axis] = v[v.len() - 1] - v[0];
        v[v.len() / 2].midpoint(v[(v.len() - 1) / 2])
    });
    (median, span)
}

// Range catches brief disturbances. Standard deviation catches sustained
// changes within that range. The saved reference still uses the median.
fn unstable(
    frames: &[Measurements],
    get: fn(&Measurements) -> [f64; 3],
    span: [f64; 3],
    limits: [(f64, f64); 3],
) -> bool {
    let n = frames.len() as f64;
    limits
        .into_iter()
        .enumerate()
        .any(|(i, (range, deviation))| {
            let mean = frames.iter().map(|m| get(m)[i]).sum::<f64>() / n;
            span[i] > range
                || frames
                    .iter()
                    .map(|m| (get(m)[i] - mean).powi(2))
                    .sum::<f64>()
                    > n * deviation * deviation
        })
}

impl Window {
    fn evaluate(&self) -> Result<Values, &'static str> {
        if self.frames.len() < 12 {
            return Err("静止窗口内有效帧不足，请检查接收频率后重试。");
        }
        // Motion guards for this batch, not physical pressure or load limits.
        let (acc, acceleration_span_g) = stats(&self.frames, |m| m.acceleration_g);
        let (gyro_bias_dps, gyro_span_dps) = stats(&self.frames, |m| m.gyro_dps);
        if self
            .frames
            .iter()
            .any(|s| !(0.85..=1.15).contains(&norm(s.acceleration_g)) || norm(s.gyro_dps) > 6.)
            || acceleration_span_g.iter().any(|&v| v > 0.08)
            || gyro_span_dps.iter().any(|&v| v > 10.)
        {
            return Err(MOVING);
        }
        match self.kind {
            Kind::Pressure => {
                let (baseline_v, span_v) = stats(&self.frames, |m| m.fsr_v);
                if span_v.iter().any(|&v| v > 0.08)
                    || baseline_v
                        .iter()
                        .zip(self.initial_volts)
                        .any(|(&v, rest)| rest - v > 0.10)
                {
                    return Err(LOADED);
                }
                Ok(Values::Pressure { baseline_v, span_v })
            }
            Kind::Imu => {
                // A sustained turn can have near-zero spread. Keep extra room
                // for the higher stationary Z gyro noise on this batch.
                if norm(gyro_bias_dps) > 1.5
                    || unstable(
                        &self.frames,
                        |m| m.acceleration_g,
                        acceleration_span_g,
                        [(0.025, 0.004); 3],
                    )
                    || unstable(
                        &self.frames,
                        |m| m.gyro_dps,
                        gyro_span_dps,
                        [(2., 0.4), (2., 0.4), (6., 1.2)],
                    )
                {
                    return Err(MOVING);
                }
                Ok(Values::Imu {
                    gyro_bias_dps,
                    gravity_direction: acc.map(|v| v / norm(acc)),
                    gyro_span_dps,
                    acceleration_span_g,
                })
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Station {
    pub profile: Profile,
    window: Option<Window>,
    saving: Option<(Kind, oneshot::Receiver<Status>)>,
}

fn failure(message: &'static str) -> Status {
    Status::Failed {
        at: Arrival::now().unix_ms(),
        message,
    }
}

impl Station {
    pub fn begin(
        &mut self,
        kind: Kind,
        time: Arrival,
        initial_volts: [f64; 6],
    ) -> Result<(), &'static str> {
        if self.window.is_some() || self.saving.is_some() {
            return Err("本脚正在校准或保存，请稍候。");
        }
        *self.profile.slot(kind) = Status::Running { at: time.unix_ms() };
        self.window = Some(Window {
            kind,
            started: time,
            initial_volts,
            first: None,
            last: time.at,
            frames: Vec::new(),
        });
        Ok(())
    }

    pub fn invalidate(&mut self, message: &'static str) {
        self.window = None;
        self.saving = None;
        for slot in [&mut self.profile.pressure, &mut self.profile.imu] {
            if !matches!(slot, Status::Idle) {
                *slot = failure(message);
            }
        }
    }

    pub fn poll(&mut self, now: Instant) {
        if let Some(w) = &self.window
            && now.saturating_duration_since(w.last) > MAX_GAP
        {
            *self.profile.slot(w.kind) = failure(LOST);
            self.window = None;
        }
        if let Some((kind, rx)) = &mut self.saving {
            let status = match rx.try_recv() {
                Ok(s) => s,
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(oneshot::error::TryRecvError::Closed) => failure("保存中断，请重试。"),
            };
            *self.profile.slot(*kind) = status;
            self.saving = None;
        }
    }

    pub fn receive(&mut self, claim: &Claim, sample: Measurements, time: Arrival) {
        let Some(w) = &mut self.window else { return };
        if time.at <= w.started.at {
            return;
        }
        if time.at < w.last || time.at.duration_since(w.last) > MAX_GAP || w.frames.len() >= 2048 {
            *self.profile.slot(w.kind) = failure(LOST);
            self.window = None;
            return;
        }
        w.first.get_or_insert(time);
        w.frames.push(sample);
        w.last = time.at;
        // IMU waits for the rest of this read, including rows sharing its timestamp.
        if w.kind == Kind::Pressure {
            self.finish(claim, time);
        }
    }

    pub fn finish(&mut self, claim: &Claim, time: Arrival) {
        let Some(w) = &self.window else { return };
        let Some(first) = w.first else { return };
        if w.last != time.at {
            return;
        }
        let elapsed = time.at.duration_since(first.at);
        if elapsed < WINDOW {
            return;
        }

        let w = self.window.take().unwrap();
        let slot = self.profile.slot(w.kind);
        let values = match w.evaluate() {
            Ok(v) => v,
            Err(e) => {
                *slot = failure(e);
                return;
            }
        };
        let id = Uuid::new_v4();
        let result = Status::Ready {
            at: time.unix_ms(),
            id,
            frames: w.frames.len(),
            duration_ms: elapsed.as_millis() as u64,
            values,
        };
        let record = serde_json::json!({
            "schema":"smartsole.calibration.v1", "appVersion":env!("CARGO_PKG_VERSION"),
            "hostSession":claim.registry.host, "binding":claim.id, "source":claim.source,
            "side":claim.side, "wireLabel":claim.side.wire(), "firstUnixMs":first.unix_ms(),
            "reference":result,
        });
        let root = claim.registry.directory.clone();
        let (tx, rx) = oneshot::channel();
        *slot = Status::Saving { at: time.unix_ms() };
        self.saving = Some((w.kind, rx));
        tokio::task::spawn_blocking(move || {
            let status = match persist(root, format!("T07-{id}.json"), record) {
                Ok(()) => result,
                Err(_) => failure("校准结果未能保存并回读，请检查磁盘后重试。"),
            };
            let _ = tx.send(status);
        });
    }
}
