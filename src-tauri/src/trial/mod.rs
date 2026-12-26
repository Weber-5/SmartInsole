//! Only the native receivers can provide observations. Each selected foot
//! keeps its own binding, sequence and continuity, even on a shared port.
mod commands;
mod continuity;
use continuity::{Cause, Change, Coverage};
mod storage;
mod timeline;
mod trace;
pub use commands::*;
use timeline::{Entry, Event, Kind};

use crate::{
    binding::{
        Layout, Source,
        calibration::{Profile, Status},
    },
    diagnostics::Arrival,
    feed::Feed,
    preview::SILENCE,
    serial::protocol::{Measurements, Reading, Side, WireLabel},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
enum Scope {
    L,
    R,
    #[serde(rename = "both")]
    Both,
}

impl Scope {
    fn includes(self, side: Side) -> bool {
        matches!(
            (self, side),
            (Self::Both, _) | (Self::L, Side::L) | (Self::R, Side::R)
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    receipt: Uuid,
    ticket: Uuid,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Draft {
    subject: String,
    activity: String,
    number: String,
    side: Scope,
    note: String,
    raw_only: bool,
    directory: Uuid,
    inputs: [Option<Pin>; 2],
}

const BUSY: &str = "已有试次正在采集或保存，请先结束当前试次。";
const NO_SOURCE: &str = "请连接所选脚并完成六点核验，确认有实时数据后重新检查。";
const DUPLICATE: &str = "同一受试者和动作已有该试次编号，请更换编号。";
const LOSS: &str = "录制中断。请在设备管理重新核验原鞋垫，确认恢复或结束保存。";
const OVERLOAD: &str = "原始数据写入队列已满或已关闭，已停止接纳。请核对已提交位置及未确认尾部。";
const EMPTY: &str = "未收到本次启动后的完整有效帧，未创建正式试次。";
const STORAGE: &str = "本地写入或核对失败，请检查保存位置与剩余空间。";
const LOCATION: &str = "位置无效或不可写，请重新选择本机文件夹。";

impl Draft {
    fn validate(&mut self) -> Result<()> {
        for (s, max) in [
            (&mut self.subject, 64),
            (&mut self.activity, 64),
            (&mut self.number, 32),
        ] {
            *s = s.trim().to_owned();
            if s.is_empty() || s.chars().count() > max || s.chars().any(char::is_control) {
                return Err("请填写受试者编号、动作和试次编号，不能包含控制字符或超长内容。");
            }
        }
        self.note = self.note.trim().to_owned();
        if self.note.chars().count() > 1000 || self.note.contains('\0') {
            return Err("备注最多 1000 字，请检查内容。");
        }
        Ok(())
    }
}

fn increment(number: &str) -> String {
    let prefix = number.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &number[prefix.len()..];
    if let Ok(n) = digits.parse::<u128>() {
        format!("{prefix}{:0width$}", n + 1, width = digits.len())
    } else {
        format!("{prefix}-02")
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    side: Side,
    wire_label: WireLabel,
    layout: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drawing_layout: Option<Value>,
    binding: Uuid,
    ticket: Uuid,
    source: Source,
    endpoint: Value,
    calibration: Profile,
    confirmed_channels: Vec<u8>,
    frequency_hz: Option<f64>,
}

impl Device {
    pub fn from_reading(reading: &Reading, source: Source, endpoint: Value) -> Option<Self> {
        let check = &reading.check;
        if !check.verified || reading.latest.is_none() || reading.interrupted {
            return None;
        }
        // Older readers interpret any non-null layout as physically confirmed.
        let (layout, drawing_layout) = match check.layout {
            Some(l @ Layout::Sole273) => (Some(l.snapshot()), None),
            Some(l @ Layout::Drawing273) => (None, Some(l.snapshot())),
            None => (None, None),
        };
        Some(Self {
            side: reading.wire_label.foot(),
            wire_label: reading.wire_label,
            layout,
            drawing_layout,
            binding: check.receipt?,
            ticket: check.ticket,
            source,
            endpoint,
            calibration: check.calibration.clone(),
            confirmed_channels: check.order.clone(),
            frequency_hz: reading.frequency_hz,
        })
    }

    fn pin(&self) -> Pin {
        Pin {
            receipt: self.binding,
            ticket: self.ticket,
        }
    }

    fn check(&self, draft: &Draft) -> Result<()> {
        if draft.inputs[self.side.index()] != Some(self.pin()) {
            return Err("足侧或校准状态已变更，请重新检查。");
        }
        let statuses = [&self.calibration.pressure, &self.calibration.imu];
        if statuses
            .iter()
            .any(|s| matches!(s, Status::Running { .. } | Status::Saving { .. }))
        {
            return Err("请等本脚校准结束后重试。");
        }
        if !draft.raw_only && statuses.iter().any(|s| !matches!(s, Status::Ready { .. })) {
            return Err("请先完成本脚两项校准，或勾选「仅采集原始数据」。");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Starting,
    Recording,
    Pausing,
    Paused,
    Interrupted,
    Resuming,
    Finalizing,
    Completed,
    Incomplete,
    Failed,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    id: Uuid,
    request_id: Uuid,
    phase: Phase,
    draft: Draft,
    path: Option<PathBuf>,
    received: [i64; 2],
    last_rx: [Option<String>; 2],
    causes: [Option<Cause>; 2],
    foot_ms: [u64; 2],
    pending_ms: u64,
    accepted: i64,
    committed: i64,
    side_counts: [i64; 2],
    written_counts: [i64; 2],
    lost: [bool; 2],
    elapsed_ms: u64,
    active_ms: u64,
    segment: i64,
    mark_count: i64,
    last_mark_ms: Option<u64>,
    boundary_drops: [i64; 2],
    message: Option<&'static str>,
    close_blocked: bool,
}

struct Sample {
    record_no: i64,
    accept_no: i64,
    segment: i64,
    side: Side,
    side_no: i64,
    rx_ns: i64,
    unix_ms: String,
    frame_in_chunk: i64,
    values: Measurements,
    raw: Vec<u8>,
}

struct Session {
    start: Arrival,
    end: Option<Arrival>,
    last: [Instant; 2],
    tx: Option<SyncSender<Entry>>,
    controls: HashMap<Uuid, Kind>,
    boundary: Instant,
    paused: bool,
    coverage: Coverage,
    devices: [Option<Device>; 2],
    since: [Instant; 2],
    pending: std::collections::VecDeque<Instant>,
    progress: Progress,
    interrupted: Option<&'static str>,
}

impl Session {
    fn active(&self, side: Side) -> bool {
        self.tx.is_some()
            && self.progress.draft.side.includes(side)
            && !self.progress.lost[side.index()]
    }

    fn stop(&mut self, reason: Option<&'static str>) {
        self.stop_at(reason, Arrival::now());
    }

    fn stop_at(&mut self, reason: Option<&'static str>, end: Arrival) {
        if self.tx.take().is_some() {
            self.end = Some(end);
            self.progress.phase = Phase::Finalizing;
            self.progress.close_blocked = false;
            self.interrupted = reason.or(self.interrupted).or_else(|| {
                (self.progress.draft.side == Scope::Both && self.progress.side_counts.contains(&0))
                    .then_some("至少一只脚未收到启动后的有效帧，双脚试次不完整。")
            });
            self.progress.message = self.interrupted;
        }
    }
}

#[derive(Default)]
struct State {
    live: [Option<trace::Trace>; 2],
    cursor: u64,
    session: Option<Session>,
    closing: bool,
}

pub struct Recorder {
    origin: Instant,
    state: Mutex<State>,
    feed: Feed<Option<Progress>>,
    directory: Mutex<Option<Directory>>,
    chosen_default: Mutex<Option<Directory>>,
    operations: Mutex<()>,
    repair: Mutex<Option<(Uuid, storage::recovery::Plan)>>,
    exports: storage::export::Exports,
    removal: Mutex<Option<(Uuid, Uuid, Value)>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            state: Mutex::default(),
            feed: Feed::new(None),
            directory: Mutex::default(),
            chosen_default: Mutex::default(),
            operations: Mutex::default(),
            repair: Mutex::default(),
            exports: storage::export::Exports::default(),
            removal: Mutex::default(),
        }
    }
}

impl Recorder {
    pub fn busy(&self) -> bool {
        self.state.lock().unwrap().session.is_some()
    }

    pub fn begin_close(&self) -> bool {
        let Ok(_guard) = self.operations.try_lock() else {
            return false;
        };
        let mut state = self.state.lock().unwrap();
        if let Some(s) = state.session.as_mut() {
            s.progress.close_blocked = true;
            self.publish(s);
            return false;
        }
        state.closing = true;
        true
    }

    pub fn cancel_close(&self) {
        self.state.lock().unwrap().closing = false;
    }

    fn publish(&self, s: &Session) {
        let now = s.end.map_or_else(Instant::now, |end| end.at);
        let mut p = s.progress.clone();
        p.elapsed_ms = now.duration_since(s.start.at).as_millis() as u64;
        let (active, feet) = s.coverage.times(p.draft.side, 0, s.ns(now));
        p.active_ms = active as u64 / 1_000_000;
        p.foot_ms = feet.map(|t| t as u64 / 1_000_000);
        p.pending_ms = s
            .pending
            .front()
            .map_or(0, |at| now.duration_since(*at).as_millis() as u64);
        self.feed.latest.send_replace(Some(p));
    }

    pub fn release(&self, side: Side, receipt: Uuid, invalidated: bool) {
        let mut state = self.state.lock().unwrap();
        if state.live[side.index()]
            .as_ref()
            .is_some_and(|t| t.pin.receipt == receipt)
        {
            state.live[side.index()] = None;
        }
        if let Some(s) = &mut state.session
            && s.progress.draft.inputs[side.index()].is_some_and(|p| p.receipt == receipt)
        {
            s.lose(
                side,
                if invalidated {
                    Cause::Invalidated
                } else {
                    Cause::Disconnected
                },
            );
            self.publish(s);
        }
    }

    pub fn prepare_change(&self, side: Side, receipt: Uuid) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.session.as_ref().is_some_and(|s| {
            !s.progress.lost[side.index()]
                && s.progress.draft.inputs[side.index()].is_some_and(|p| p.receipt == receipt)
        }) {
            return Err(BUSY);
        }
        state.live[side.index()] = None;
        Ok(())
    }

    pub fn observe(
        &self,
        side: Side,
        receipt: Uuid,
        ticket: Uuid,
        row: crate::serial::protocol::Frame<'_>,
    ) {
        let mut state = self.state.lock().unwrap();
        let i = side.index();
        let pin = Pin { receipt, ticket };
        let mut coalesce = false;
        if let Some(s) = &state.session
            && let Some(input) = s.progress.draft.inputs[i]
        {
            if (!s.progress.lost[i] && input != pin)
                || (s.progress.lost[i] && input.receipt == receipt)
            {
                return;
            }
            coalesce = s.pending.len() >= 256;
        }
        state.cursor += 1;
        let cursor = state.cursor;
        let ms = row
            .time
            .at
            .saturating_duration_since(self.origin)
            .as_secs_f64()
            * 1000.;
        let live = state.live[i].get_or_insert_with(|| trace::Trace::new(pin, row.time.at));
        if live.pin != pin {
            *live = trace::Trace::new(pin, row.time.at);
        }
        if !coalesce || row.time.at.duration_since(live.at) >= Duration::from_millis(100) {
            live.push(cursor, row.time.at, ms, row.values);
        }
        let Some(s) = &mut state.session else {
            return;
        };
        if s.tx.is_none() || s.progress.lost[i] || s.progress.draft.inputs[i] != Some(pin) {
            return;
        }
        // A delayed block from the previous segment cannot refresh this one's clock.
        s.progress.received[i] += 1;
        if row.time.at < s.boundary.max(s.since[i]) || row.time.at < s.last[i] {
            s.progress.boundary_drops[i] += 1;
            return;
        }
        let separation = row.time.at.duration_since(s.last[i]);
        if separation >= SILENCE {
            s.lose(side, Cause::Silent);
            self.publish(s);
            return;
        }
        // A shorter break may have no disconnect callback. Only report the
        // observed interval, never infer a missing packet count from the rate.
        if !s.paused
            && s.last[i] > s.since[i].max(s.boundary)
            && separation >= Duration::from_secs(1)
        {
            let change = Change {
                side,
                cause: Cause::Delayed,
                from_ns: s.ns(s.last[i]),
                until_ns: Some(s.ns(row.time.at)),
                device: None,
            };
            if s.changed(Kind::Delay, change, Arrival::now()).is_err() {
                s.stop(Some(OVERLOAD));
                self.publish(s);
                return;
            }
        }
        s.last[i] = row.time.at;
        s.progress.last_rx[i] = Some(row.time.unix_ms());
        if row.began < s.boundary.max(s.since[i]) {
            s.progress.boundary_drops[i] += 1;
            return;
        }
        if s.paused {
            return;
        }
        let sample = Sample {
            record_no: s.progress.accepted + 1,
            accept_no: s.next_accept(),
            segment: s.progress.segment,
            side,
            side_no: s.progress.side_counts[i] + 1,
            rx_ns: row.time.at.duration_since(s.start.at).as_nanos() as i64,
            unix_ms: row.time.unix_ms(),
            frame_in_chunk: row.index as i64,
            values: row.values,
            raw: row.raw.to_vec(),
        };
        if s.tx
            .as_ref()
            .is_none_or(|tx| tx.try_send(Entry::Sample(sample)).is_err())
        {
            s.stop(Some(OVERLOAD));
            self.publish(s);
        } else {
            s.progress.accepted += 1;
            s.progress.side_counts[i] += 1;
            s.pending.push_back(row.time.at);
            if s.pending.len() >= 256 && s.pending.len().is_multiple_of(64) {
                self.publish(s);
            }
        }
    }
}

#[derive(Clone, Serialize)]
pub struct Directory {
    token: Uuid,
    path: PathBuf,
}

struct Recording {
    root: PathBuf,
    directory: PathBuf,
    id: Uuid,
    draft: Draft,
    devices: [Option<Device>; 2],
    host: Uuid,
    options: crate::settings::Experiment,
    start: Arrival,
}

impl Recording {
    fn path(&self) -> PathBuf {
        self.directory.join(self.id.to_string())
    }
}

impl State {
    fn ready(&self, draft: &Draft, devices: &[Option<Device>; 2], now: Instant) -> Result<()> {
        if self.session.is_some() || self.closing {
            return Err(BUSY);
        }
        for side in [Side::L, Side::R] {
            let i = side.index();
            if !draft.side.includes(side) {
                if devices[i].is_some() || draft.inputs[i].is_some() {
                    return Err(NO_SOURCE);
                }
                continue;
            }
            let device = devices[i]
                .as_ref()
                .filter(|d| d.side == side)
                .ok_or(NO_SOURCE)?;
            device.check(draft)?;
            let live = self.live[i].as_ref().ok_or(NO_SOURCE)?;
            if live.pin != device.pin() || now.saturating_duration_since(live.at) >= SILENCE {
                return Err(NO_SOURCE);
            }
        }
        if let [Some(left), Some(right)] = devices
            && (left.binding == right.binding || !left.source.independent(right.source))
        {
            return Err("双脚须分别核验，请检查两脚的来源和连接代次。");
        }
        Ok(())
    }
}

impl Recorder {
    fn start(self: &Arc<Self>, request_id: Uuid, record: Recording) -> Result<Uuid> {
        self.start_using(request_id, record, Arrival::now)
    }

    fn start_using(
        self: &Arc<Self>,
        request_id: Uuid,
        mut record: Recording,
        clock: impl FnOnce() -> Arrival,
    ) -> Result<Uuid> {
        let mut state = self.state.lock().unwrap();
        if let Some(last) = self.feed.latest.borrow().as_ref()
            && last.request_id == request_id
        {
            return Ok(last.id);
        }
        record.start = clock();
        state.ready(&record.draft, &record.devices, record.start.at)?;
        let (tx, rx) = mpsc::sync_channel(1024);
        let id = record.id;
        let session = Session {
            start: record.start,
            end: None,
            last: [record.start.at; 2],
            tx: Some(tx),
            controls: HashMap::new(),
            boundary: record.start.at,
            paused: false,
            coverage: Coverage::default(),
            devices: record.devices.clone(),
            since: [record.start.at; 2],
            pending: Default::default(),
            interrupted: None,
            progress: Progress {
                id,
                request_id,
                phase: Phase::Starting,
                draft: record.draft.clone(),
                path: None,
                received: [0; 2],
                causes: [None; 2],
                foot_ms: [0; 2],
                pending_ms: 0,
                last_rx: [None, None],
                accepted: 0,
                committed: 0,
                side_counts: [0; 2],
                written_counts: [0; 2],
                lost: [false; 2],
                elapsed_ms: 0,
                active_ms: 0,
                segment: 1,
                mark_count: 0,
                last_mark_ms: None,
                boundary_drops: [0; 2],
                message: None,
                close_blocked: false,
            },
        };
        let recorder = self.clone();
        // Disconnecting this channel seals the acceptance boundary without
        // competing with samples for space. The writer drains before finalizing.
        std::thread::Builder::new()
            .name("smartsole-trial".into())
            .spawn(move || {
                let result = storage::write(&recorder, &record, rx);
                recorder.finish(&record, result);
            })
            .map_err(|_| STORAGE)?;
        self.publish(&session);
        state.session = Some(session);
        Ok(id)
    }

    fn stop(&self, id: Uuid) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if let Some(s) = &mut state.session
            && s.progress.id == id
        {
            s.stop(None);
            self.publish(s);
            return Ok(());
        }
        if self
            .feed
            .latest
            .borrow()
            .as_ref()
            .is_some_and(|p| p.id == id)
        {
            return Ok(());
        }
        Err("此试次已变更，请核对当前记录。")
    }

    fn committed(&self, record: &Recording, counts: [i64; 2]) {
        let mut state = self.state.lock().unwrap();
        let Some(s) = &mut state.session else {
            return;
        };
        if s.progress.phase == Phase::Starting
            && [Side::L, Side::R]
                .into_iter()
                .all(|side| !s.active(side) || counts[side.index()] > 0)
        {
            s.progress.phase = Phase::Recording;
        }
        let position = counts.iter().sum::<i64>();
        s.pending
            .drain(..(position - s.progress.committed) as usize);
        s.progress.committed = position;
        s.progress.written_counts = counts;
        s.progress.path = Some(record.path());
        self.publish(s);
    }

    fn finish(&self, record: &Recording, result: Result<()>) {
        let mut state = self.state.lock().unwrap();
        let Some(mut s) = state.session.take() else {
            return;
        };
        let p = &mut s.progress;
        p.close_blocked = false;
        p.message = result.err().or(s.interrupted);
        p.phase = if p.committed == 0 {
            Phase::Failed
        } else if p.message.is_some() || p.written_counts != p.side_counts {
            Phase::Incomplete
        } else {
            Phase::Completed
        };
        if p.committed > 0 {
            p.path = Some(record.path());
        }
        self.publish(&s);
    }
}
