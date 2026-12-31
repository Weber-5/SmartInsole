//! A separate tagged-frame decoder for each serial connection or BLE subscription.
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::preview::{SILENCE, is_notice};
use crate::{binding, diagnostics::Arrival};

#[cfg(test)]
mod tests;

const MAX_LINE: usize = 512;
// The longest gap between matching fragments in the dual-foot capture was 124 ms.
const INTERLEAVE_WINDOW: Duration = Duration::from_millis(250);

// This RF-BM-2642 pair reports the opposite foot. Preserve the tag for raw evidence.
#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
pub enum WireLabel {
    L,
    R,
}

impl WireLabel {
    pub fn foot(self) -> Side {
        match self {
            Self::L => Side::R,
            Self::R => Side::L,
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub enum Side {
    L,
    R,
}

impl Side {
    pub fn wire(self) -> WireLabel {
        if WireLabel::L.foot() == self {
            WireLabel::L
        } else {
            WireLabel::R
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::L => 0,
            Self::R => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Measurements {
    pub acceleration_g: [f64; 3],
    pub gyro_dps: [f64; 3],
    pub fsr_v: [f64; 6],
    pub battery_v: f64,
}

#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub time: Arrival,
    pub began: Instant,
    pub index: usize,
    pub values: Measurements,
    pub raw: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Rate(u8),
    Accepted(u8),
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Packet {
    Frame(WireLabel, Measurements),
    Control(Reply),
    Notice,
    Bad(Invalid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Empty,
    Terminator,
    Length,
    Incomplete,
    NonAscii,
    Text,
    Fields,
    EmptyField(Option<WireLabel>, usize),
    Side,
    MissingSide,
    Leading,
    Interleaved,
    Number,
    NonFinite,
    Precision,
    Legacy,
    Stale,
    Late,
    MalformedReply,
}

impl Invalid {
    pub fn description(self) -> &'static str {
        match self {
            Self::Empty => "空行",
            Self::Terminator => "行尾不是 CRLF",
            Self::Length => "行过长",
            Self::Incomplete => "文件末尾有未完成行",
            Self::NonAscii => "非 ASCII 字节",
            Self::Text => "未知提示或文本",
            Self::Fields => "字段数不等于 14",
            Self::EmptyField(..) => "存在空字段",
            Self::Side | Self::MissingSide => "足侧须为 L 或 R",
            Self::Leading => "已跳过接入时的首段数据，等待完整的 L / R 报文。",
            Self::Interleaved => "双脚报文交错，已跳过两条残行，继续接收完整帧。",
            Self::Number => "数值格式错误",
            Self::NonFinite => "存在非有限值",
            Self::Precision => "小数格式异常，已跳过该行。IMU 和压力须为 6 位小数，电池须为 2 位。",
            Self::Legacy => "无足侧的旧版 12 字段行",
            Self::Stale => "静默后丢弃未完成行",
            Self::Late => "接收顺序异常，已隔离迟到数据",
            Self::MalformedReply => "采样率回复格式错误",
        }
    }
}

fn parse_rate(value: &str) -> Option<u8> {
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|n| (1..=100).contains(n))
}

fn numbers<const N: usize>(
    label: Option<WireLabel>,
    fields: std::str::Split<'_, char>,
) -> Result<[f64; N], Invalid> {
    if fields.clone().count() != N {
        return Err(Invalid::Fields);
    }
    let mut values = [0.0; N];
    for (index, (dest, field)) in values.iter_mut().zip(fields).enumerate() {
        if field.is_empty() {
            return Err(Invalid::EmptyField(label, index));
        }
        *dest = field.parse::<f64>().map_err(|_| Invalid::Number)?;
        if !dest.is_finite() {
            return Err(Invalid::NonFinite);
        }
    }
    Ok(values)
}

fn fixed_decimal(field: &str, places: usize) -> bool {
    let Some((whole, fraction)) = field.strip_prefix('-').unwrap_or(field).split_once('.') else {
        return false;
    };
    !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && fraction.len() == places
        && fraction.bytes().all(|b| b.is_ascii_digit())
}

fn parse(line: &[u8], kind: InputKind) -> Result<Packet, Invalid> {
    if line.is_empty() {
        return Err(Invalid::Empty);
    }
    if !line.is_ascii() {
        return Err(Invalid::NonAscii);
    }
    if is_notice(line) {
        return Ok(Packet::Notice);
    }
    let text = std::str::from_utf8(line).map_err(|_| Invalid::NonAscii)?;
    if text == "ERR RATE" {
        return Ok(Packet::Control(Reply::Rejected));
    }
    if let Some(value) = text.strip_prefix("OK RATE=") {
        return Ok(Packet::Control(Reply::Accepted(
            parse_rate(value).ok_or(Invalid::MalformedReply)?,
        )));
    }
    if let Some(value) = text.strip_prefix("RATE=") {
        return Ok(Packet::Control(Reply::Rate(
            parse_rate(value).ok_or(Invalid::MalformedReply)?,
        )));
    }
    if !text.contains(',') {
        return Err(Invalid::Text);
    }
    let mut fields = text.split(',');
    let tag = fields.next().unwrap_or_default();
    let label = match tag {
        "L" => WireLabel::L,
        "R" => WireLabel::R,
        _ => {
            return Err(match fields.count() {
                11 if tag.parse::<f64>().is_ok() => Invalid::Legacy,
                12 if tag.parse::<f64>().is_ok() => Invalid::MissingSide,
                13 if tag.is_empty() => Invalid::MissingSide,
                13 => Invalid::Side,
                _ => Invalid::Fields,
            });
        }
    };
    let [ax, ay, az, gx, gy, gz, f0, f1, f2, f3, f4, f5, battery_v] =
        numbers(Some(label), fields.clone())?;
    // A dropped decimal point still parses as a finite number.
    if kind != InputKind::Ble
        && !fields
            .enumerate()
            .all(|(i, field)| fixed_decimal(field, if i == 12 { 2 } else { 6 }))
    {
        return Err(Invalid::Precision);
    }
    Ok(Packet::Frame(
        label,
        Measurements {
            acceleration_g: [ax, ay, az],
            gyro_dps: [gx, gy, gz],
            fsr_v: [f0, f1, f2, f3, f4, f5],
            battery_v,
        },
    ))
}

fn body(raw: &[u8]) -> Result<&[u8], Invalid> {
    if raw.ends_with(b"\n") {
        raw.strip_suffix(b"\r\n").ok_or(Invalid::Terminator)
    } else if raw.len() > MAX_LINE {
        Err(Invalid::Length)
    } else {
        Err(Invalid::Incomplete)
    }
}

pub(crate) fn decode(raw: &[u8], kind: InputKind) -> Packet {
    body(raw)
        .and_then(|line| parse(line, kind))
        .unwrap_or_else(Packet::Bad)
}

// A serial burst can interrupt an unfinished row with rows from the other
// foot. Both fragments must match the same format as intact serial rows.
// Neither the embedded frame nor the reassembled bytes become measurements.
struct SplitRow {
    prefix: Vec<u8>,
    inserted: WireLabel,
    at: Instant,
}

impl SplitRow {
    fn documented(line: &[u8]) -> Option<WireLabel> {
        let Packet::Frame(label, _) = parse(line, InputKind::Serial).ok()? else {
            return None;
        };
        Some(label)
    }

    fn start(raw: &[u8], at: Instant) -> Option<Self> {
        let line = body(raw).ok()?;
        let opposite = match line.get(..2)? {
            b"L," => b"R,",
            b"R," => b"L,",
            _ => return None,
        };
        let split = line.windows(2).position(|w| w == opposite)?;
        Some(Self {
            inserted: Self::documented(&line[split..])?,
            prefix: line[..split].to_vec(),
            at,
        })
    }

    fn completes(mut self, raw: &[u8]) -> bool {
        let Ok(tail) = body(raw) else { return false };
        if tail.is_empty() || self.prefix.len() + raw.len() > MAX_LINE {
            return false;
        }
        self.prefix.extend_from_slice(tail);
        Self::documented(&self.prefix).is_some()
    }
}

#[derive(Default)]
pub(crate) struct Decoder {
    partial: Vec<u8>,
    discarding: bool,
    last: Option<Instant>,
}

impl Decoder {
    fn push(
        &mut self,
        data: &[u8],
        now: Instant,
        kind: InputKind,
        mut accept: impl FnMut(Packet, usize, &[u8]),
    ) {
        if self.last.is_some_and(|t| now.duration_since(t) >= SILENCE)
            && (!self.partial.is_empty() || self.discarding)
        {
            self.partial.clear();
            self.discarding = false;
            accept(Packet::Bad(Invalid::Stale), 0, &[]);
        }
        self.last = Some(now);
        self.lines(data, |raw, end| accept(decode(raw, kind), end, raw));
    }

    pub(crate) fn pending(&self) -> &[u8] {
        &self.partial
    }

    // Preserve the actual terminator. Emit only the bounded prefix of an
    // overlong line, once, then resynchronize at the next LF.
    pub(crate) fn lines(&mut self, data: &[u8], mut accept: impl FnMut(&[u8], usize)) {
        for (index, &byte) in data.iter().enumerate() {
            if self.discarding {
                self.discarding = byte != b'\n';
                continue;
            }
            self.partial.push(byte);
            if byte == b'\n' || self.partial.len() > MAX_LINE {
                accept(&self.partial, index + 1);
                self.partial.clear();
                self.discarding = byte != b'\n';
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub wire_label: WireLabel,
    pub check: binding::View,
    pub count: String,
    pub latest: Option<Measurements>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<Measurements>,
    pub last_rx_ms: Option<String>,
    pub interrupted: bool,
    pub frequency_hz: Option<f64>,
    pub unchanged: Vec<u8>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub sides: [Reading; 2],
    pub dual_ready: bool,
    pub conflict: Option<&'static str>,
    pub invalid: String,
    pub last_error: Option<String>,
    pub notices: String,
    pub replies: String,
}

#[derive(Default)]
struct Foot {
    check: binding::Check,
    changed: [Option<Instant>; 6],
    count: u64,
    latest: Option<Measurements>,
    received: Option<(Instant, SystemTime)>,
    window_start: Option<Instant>,
    window_count: u64,
    hz: Option<f64>,
}

impl Foot {
    fn interrupt(&mut self) {
        if self.latest.take().is_some() {
            self.check.interrupt();
            self.changed = [None; 6];
            self.window_start = None;
            self.window_count = 0;
            self.hz = None;
        }
    }

    fn expire(&mut self, now: Instant) {
        self.check.update(now);
        if self
            .received
            .is_some_and(|(t, _)| now.duration_since(t) >= SILENCE)
        {
            self.interrupt();
        }
    }

    fn add(
        &mut self,
        frame: Frame<'_>,
        side: Side,
        live: Option<&(binding::Bindings, binding::Source)>,
    ) -> Result<(), &'static str> {
        let Arrival { at: time, wall } = frame.time;
        let value = frame.values;
        self.expire(time);
        for (i, changed) in self.changed.iter_mut().enumerate() {
            if self.latest.is_none_or(|old| old.fsr_v[i] != value.fsr_v[i]) {
                *changed = Some(time);
            }
        }
        if let Some((registry, source)) = live {
            self.check.frame(registry, *source, side, frame)?;
        }
        self.count += 1;
        self.latest = Some(value);
        self.received = Some((time, wall));
        self.window_start.get_or_insert(time);
        self.window_count += 1;
        Ok(())
    }

    fn reading(&mut self, now: Instant, side: Side, diagnostic_only: bool) -> Reading {
        self.expire(now);
        let interrupted = self.received.is_some() && self.latest.is_none();
        if let Some(start) = self.window_start {
            let seconds = now.duration_since(start).as_secs_f64();
            if seconds >= 2.0 {
                self.hz = Some(self.window_count as f64 / seconds);
                self.window_start = Some(now);
                self.window_count = 0;
            }
        }
        Reading {
            wire_label: side.wire(),
            check: self.check.view(),
            unchanged: self
                .changed
                .iter()
                .enumerate()
                .filter(|(_, t)| t.is_some_and(|at| now.duration_since(at) >= SILENCE))
                .map(|(i, _)| i as u8 + 1)
                .collect(),
            count: self.count.to_string(),
            latest: self.latest.filter(|_| !diagnostic_only),
            diagnostic: self.latest.filter(|_| diagnostic_only),
            last_rx_ms: self.received.map(|(_, t)| {
                t.duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .to_string()
            }),
            interrupted,
            frequency_hz: self.hz.filter(|_| !interrupted),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum InputKind {
    #[default]
    Serial,
    Ble,
}

#[derive(Default)]
pub struct Receiver {
    decoder: Decoder,
    partial_start: Option<Instant>,
    split: Option<SplitRow>,
    kind: InputKind,
    seen_line: bool,
    conflict: Option<&'static str>,
    live: Option<(binding::Bindings, binding::Source)>,
    sides: [Foot; 2],
    invalid: u64,
    last_error: Option<Invalid>,
    replies: u64,
    notices: u64,
}

impl Receiver {
    pub fn live(registry: &binding::Bindings, source: binding::Source) -> Self {
        Self {
            kind: match source {
                binding::Source::Serial { .. } => InputKind::Serial,
                binding::Source::Ble { .. } => InputKind::Ble,
            },
            live: Some((registry.clone(), source)),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn ble() -> Self {
        Self {
            kind: InputKind::Ble,
            ..Self::default()
        }
    }

    pub fn identifiable(&self) -> bool {
        self.conflict.is_none()
    }

    pub fn configure(
        &mut self,
        request: binding::Request,
        time: Arrival,
    ) -> Result<(), &'static str> {
        if let Some(problem) = self.conflict {
            return Err(problem);
        }
        let foot = &mut self.sides[request.side.index()];
        foot.expire(time.at.max(Instant::now()));
        let value = foot.latest.ok_or("当前足侧没有有效数据。")?;
        foot.check.configure(request, value.fsr_v, time)
    }

    pub fn receive(
        &mut self,
        bytes: &[u8],
        now: Instant,
        wall: SystemTime,
        mut on_line: impl FnMut(Packet),
    ) {
        if self.decoder.last.is_some_and(|last| now < last) {
            self.invalid += 1;
            self.last_error = Some(Invalid::Late);
            self.split = None;
            self.decoder.partial.clear();
            self.partial_start = None;
            self.decoder.discarding = false;
            self.sides.iter_mut().for_each(Foot::interrupt);
            on_line(Packet::Bad(Invalid::Late));
            return;
        }
        let prior = self.partial_start.take().unwrap_or(now);
        let mut row_index = 0;
        self.decoder.push(bytes, now, self.kind, |packet, end, raw| {
            if end > 0 { row_index += 1; }
            let was_identifiable = self.conflict.is_none();
            let split = self.split.take().filter(|s| now.duration_since(s.at) <= INTERLEAVE_WINDOW);
            // Opening a port or subscribing may start partway through a row.
            // Only the first segment lacks a preceding delimiter. Keep the
            // original error for diagnostics and never infer the missing side.
            let leading = !self.seen_line;
            self.seen_line = true;
            match packet {
                Packet::Frame(label, value) => {
                    self.split = split.filter(|s| s.inserted == label);
                    let index = label.foot().index();
                    if self.kind == InputKind::Ble && self.sides[1 - index].count > 0 {
                        self.conflict =
                            Some("同一蓝牙订阅出现两种足侧标签，请检查设备并重新订阅。");
                    }
                    if self.conflict.is_none() || self.kind == InputKind::Serial {
                        if self.last_error == Some(Invalid::Leading) {
                            self.last_error = None;
                        }
                        let frame = Frame {
                            time: Arrival { at: now, wall },
                            began: if raw.len() > end { prior } else { now },
                            index: row_index,
                            values: value,
                            raw,
                        };
                        let live = self.live.as_ref().filter(|_| self.conflict.is_none());
                        if let Err(error) = self.sides[index].add(frame, label.foot(), live) {
                            self.conflict = Some(error);
                        }
                    }
                }
                Packet::Notice => {
                    self.notices += 1;
                    self.sides.iter_mut().for_each(Foot::interrupt);
                }
                Packet::Control(_) => self.replies += 1,
                Packet::Bad(reason) => {
                    self.invalid += 1;
                    self.last_error = Some(reason);
                    let recent = self.sides.each_ref().map(|f| {
                        f.latest.is_some() && f.received.is_some_and(|(t, _)| now.duration_since(t) < SILENCE)
                    });
                    if split.is_some_and(|s| s.completes(raw)) {
                        self.last_error = Some(Invalid::Interleaved);
                    } else if leading && matches!(reason, Invalid::MissingSide | Invalid::Legacy
                        | Invalid::Fields | Invalid::Text | Invalid::Terminator | Invalid::Empty)
                    {
                        self.last_error = Some(Invalid::Leading);
                    } else if self.conflict.is_none()
                        && matches!(reason, Invalid::Side | Invalid::MissingSide | Invalid::Legacy)
                    {
                        self.conflict = Some(if self.kind == InputKind::Ble {
                            "通知中存在无足侧或标签不明的报文。请检查原始通知，核对特征后重新订阅。"
                        } else if reason == Invalid::Legacy {
                            "收到无足侧的 12 字段行。请重连原串口。"
                        } else if reason == Invalid::Side {
                            "收到未知足侧标签。请重连原串口。"
                        } else {
                            "收到缺少足侧的报文。请重连原串口。"
                        });
                    } else if self.kind == InputKind::Serial && self.conflict.is_none()
                        && reason == Invalid::Fields && recent == [true, true]
                    {
                        self.split = SplitRow::start(raw, now);
                    }
                }
            }
            // Drop both checks and readings once. Subsequent tagged serial
            // rows remain visible by wire label only until a new connection.
            if was_identifiable && self.conflict.is_some() {
                self.sides.iter_mut().for_each(Foot::interrupt);
            }
            on_line(packet);
        });
        for foot in &mut self.sides {
            foot.check.finish_batch(Arrival { at: now, wall });
        }
        let pending = self.decoder.pending().len();
        if pending > 0 {
            self.partial_start = Some(if pending > bytes.len() { prior } else { now });
        }
    }

    pub fn snapshot(&mut self, now: Instant) -> Summary {
        let diagnostic_only = self.kind == InputKind::Serial && !self.identifiable();
        let sides = [
            self.sides[0].reading(now, Side::L, diagnostic_only),
            self.sides[1].reading(now, Side::R, diagnostic_only),
        ];
        Summary {
            dual_ready: self.kind == InputKind::Serial
                && self.identifiable()
                && sides
                    .iter()
                    .all(|s| s.check.receipt.is_some() && s.latest.is_some()),
            sides,
            conflict: self.conflict,
            invalid: self.invalid.to_string(),
            last_error: self.last_error.map(|error| {
                if let Invalid::EmptyField(Some(label), index @ 6..=11) = error {
                    let side = if label.foot() == Side::L {
                        "左脚"
                    } else {
                        "右脚"
                    };
                    format!("{side} P{} {}", index - 5, error.description())
                } else {
                    error.description().to_owned()
                }
            }),
            notices: self.notices.to_string(),
            replies: self.replies.to_string(),
        }
    }
}
