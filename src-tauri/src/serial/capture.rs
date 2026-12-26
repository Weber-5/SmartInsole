//! RF-BM-2642 diagnostic evidence. A read can end zero, one or many rows.
//! Only bytes accepted after Start belong to the file. L/R remain tentative.
#[cfg(test)]
mod tests;
mod writer;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, time::Instant};
use uuid::Uuid;

use super::{
    Config, Fault,
    protocol::{Packet, Receiver, Side, WireLabel},
};
use crate::{
    diagnostics::{Arrival, Failure, Journal, hex, version},
    preview::SILENCE,
};
use writer::Writer;

impl From<Failure> for Fault {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Metadata => Fault::Metadata,
            Failure::Storage => Fault::Storage,
            Failure::Verify => Fault::Verify,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Left,
    Right,
    Both,
    Raw,
}

impl Mode {
    fn expected(self) -> [bool; 2] {
        [
            matches!(self, Self::Left | Self::Both),
            matches!(self, Self::Right | Self::Both),
        ]
    }
    fn steps(self) -> u8 {
        match self {
            Self::Both => 4,
            Self::Raw => 0,
            Self::Left | Self::Right => 12,
        }
    }
    fn marker(self, step: u8) -> Value {
        if self == Self::Raw {
            return json!({"type":"marker","step":0,"action":"rawStart"});
        }
        if step == 0 {
            return json!({"type":"marker","step":0,"action":"unloaded"});
        }
        let side = match self {
            Self::Left => Side::L,
            Self::Right => Side::R,
            Self::Both if step <= 2 => Side::L,
            Self::Both => Side::R,
            Self::Raw => unreachable!(),
        };
        json!({
            "type":"marker", "step":step, "tentativeSide":side,
            "action": if step.is_multiple_of(2) { "release" } else { "press" },
            "physicalPoint": if self == Self::Both { 1 } else { step.div_ceil(2) }
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Start {
        ticket: Uuid,
        mode: Mode,
        confirmed: bool,
        hardware: String,
        firmware: String,
    },
    Mark {
        sample_id: Uuid,
        step: u8,
    },
    Stop {
        sample_id: Uuid,
    },
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    pub guided: Option<Mode>,
    pub raw: bool,
}

impl Availability {
    pub fn check(rx: &Receiver, now: Instant, pending: bool) -> Self {
        if pending {
            return Self::default();
        }
        let recent = |t: Instant| now.duration_since(t) < SILENCE;
        let guided = match rx.last_frames() {
            _ if !rx.identifiable() => None,
            [Some(l), None] if recent(l) => Some(Mode::Left),
            [None, Some(r)] if recent(r) => Some(Mode::Right),
            [Some(l), Some(r)] if recent(l) && recent(r) => Some(Mode::Both),
            _ => None,
        };
        Self {
            guided,
            raw: rx.last_input().is_some_and(recent),
        }
    }
    pub fn allows(self, mode: Mode) -> bool {
        if mode == Mode::Raw {
            self.raw
        } else {
            self.guided == Some(mode)
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub ticket: Uuid,
    pub available: Availability,
    pub recording: Option<Recording>,
    pub saving: bool,
    pub close_blocked: bool,
    pub recent: Vec<Receipt>,
}

impl View {
    pub fn new(recent: Vec<Receipt>) -> Self {
        Self {
            ticket: Uuid::new_v4(),
            available: Availability::default(),
            recording: None,
            saving: false,
            close_blocked: false,
            recent,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub id: Uuid,
    pub mode: Mode,
    pub step: u8,
    pub total_steps: u8,
    pub blocks: String,
    pub bytes: String,
    pub frames: [String; 2],
    pub segment_frames: [String; 2],
    pub segment_ready: bool,
    pub problem: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub id: Uuid,
    pub mode: Mode,
    pub epoch: Uuid,
    pub file: String,
    pub blocks: String,
    pub bytes: String,
    pub frames: [String; 2],
    pub marks: u8,
    pub complete: bool,
    pub verified: bool,
    pub detail: &'static str,
}

pub struct Source {
    pub host: Uuid,
    pub epoch: Uuid,
    pub previous_epoch: Option<Uuid>,
    pub origin: Instant,
    pub actual: Config,
    pub sequence: u64,
    pub partial: bool,
    pub prior_conflict: Option<Value>,
}

#[derive(Default)]
pub struct Block {
    // Exclusive byte offset in this block and declared label, in wire order.
    rows: Vec<(usize, WireLabel)>,
    invalid: u32,
    notices: u32,
    replies: u32,
    // A row that started before Start cannot be reconstituted from this file.
    leading_end: Option<usize>,
    across_marker: bool,
}

pub struct Sample {
    pub id: Uuid,
    mode: Mode,
    epoch: Uuid,
    writer: Writer,
    last_sequence: u64,
    leading: bool,
    split: bool,
    step: u8,
    frames: [u64; 2],
    segments: Vec<[u64; 2]>,
    blocks: u64,
    bytes: u64,
    last: [Instant; 2],
    gaps: [u64; 2],
    invalid: u64,
    notices: u64,
    replies: u64,
    conflict: bool,
}

impl Sample {
    pub async fn begin(
        root: &Path,
        source: Source,
        mode: Mode,
        hardware: &str,
        firmware: &str,
        time: Arrival,
    ) -> Result<Self, Fault> {
        let hardware = version(hardware)?;
        let firmware = version(firmware)?;
        let id = Uuid::new_v4();
        let mut file = Journal::create(root, &format!("T04-S-{id}"), source.origin).await?;
        let mut header = json!({
            "type":"header", "schema":"smartsole.serial.diagnostic.v2", "appVersion":env!("CARGO_PKG_VERSION"),
            "transport":"serial", "receiver":"RF-BM-2642", "sampleId":id,
            "wireToFoot":{"L":WireLabel::L.foot(), "R":WireLabel::R.foot()},
            "hostSession":source.host, "connectionEpoch":source.epoch, "previousConnectionEpoch":source.previous_epoch,
            "actualConfig":source.actual, "mode":mode, "sideVerified":false,
            "hardware":hardware, "firmware":firmware, "precedingBlock":source.sequence.to_string(),
            "startsMidLine":source.partial,
            "timebase":"host monotonic ns since port read loop and Unix ms at receipt",
            "rowEnds":"[exclusive byte offset within this block, wire label]. No pairing or device clocks.",
            "pointOrder":"physical order only, channel mapping unknown"
        });
        if mode == Mode::Raw
            && let Some(conflict) = source.prior_conflict
        {
            header["priorConflict"] = conflict;
        }
        file.append(time, header).await?;
        file.append(time, mode.marker(0)).await?;
        file.flush().await?;
        Ok(Self {
            id,
            mode,
            epoch: source.epoch,
            writer: Writer::new(file),
            last_sequence: source.sequence,
            leading: source.partial,
            split: false,
            step: 0,
            frames: [0; 2],
            segments: vec![[0; 2]; mode.steps() as usize + 1],
            blocks: 0,
            bytes: 0,
            last: [time.at; 2],
            gaps: [0; 2],
            invalid: 0,
            notices: 0,
            replies: 0,
            conflict: false,
        })
    }

    pub fn classify(&mut self, block: &mut Block, packet: Packet, end: usize) {
        if std::mem::take(&mut self.leading) {
            block.leading_end = Some(end);
            // The prefix precedes the file, so the row cannot count as
            // evidence. A conflicting label must still disqualify the sample.
            match packet {
                Packet::Frame(label, _)
                    if self.mode != Mode::Raw && !self.mode.expected()[label.foot().index()] =>
                {
                    self.conflict = true;
                }
                Packet::Notice => block.notices += 1,
                Packet::Control(_) => block.replies += 1,
                _ => {}
            }
            return;
        }
        let split = std::mem::take(&mut self.split);
        match packet {
            Packet::Frame(label, _) => {
                block.rows.push((end, label));
                block.across_marker |= split;
            }
            Packet::Bad(_) => block.invalid += 1,
            Packet::Notice => block.notices += 1,
            Packet::Control(_) => block.replies += 1,
        }
    }

    pub fn accept(
        &mut self,
        time: Arrival,
        sequence: u64,
        bytes: &[u8],
        block: Block,
    ) -> Result<(), Fault> {
        if sequence != self.last_sequence + 1 || bytes.is_empty() || bytes.len() > 4096 {
            return Err(Fault::Overflow);
        }
        self.writer.queue(time, json!({
            "type":"block", "streamBlock":sequence.to_string(), "length":bytes.len(), "hex":hex(bytes),
            "step":self.step, "rowEnds":block.rows, "leadingEnd":block.leading_end,
            "firstRowAcrossMarker":block.across_marker, "invalid":block.invalid,
            "notices":block.notices, "replies":block.replies,
        }), false)?;
        self.last_sequence = sequence;
        self.blocks += 1;
        self.bytes += bytes.len() as u64;
        self.invalid += u64::from(block.invalid);
        self.notices += u64::from(block.notices);
        self.replies += u64::from(block.replies);
        for (n, (_, label)) in block.rows.iter().enumerate() {
            let i = label.foot().index();
            if self.mode != Mode::Raw && !self.mode.expected()[i] {
                self.conflict = true;
            }
            self.frames[i] += 1;
            if n > 0 || !block.across_marker {
                self.segments[self.step as usize][i] += 1;
            }
            if time.at.duration_since(self.last[i]) >= SILENCE {
                self.gaps[i] += 1;
            }
            self.last[i] = self.last[i].max(time.at);
        }
        Ok(())
    }

    pub fn failed(&self) -> bool {
        self.writer.failed()
    }

    fn current_ready(&self) -> bool {
        self.mode != Mode::Raw
            && self
                .mode
                .expected()
                .iter()
                .enumerate()
                .all(|(i, needed)| !*needed || self.segments[self.step as usize][i] > 0)
    }

    fn problem(&self, now: Instant) -> Option<&'static str> {
        if self.mode == Mode::Raw {
            Some("仅供排查原文，未核对足侧与动作。")
        } else if self.conflict {
            Some("单脚留样出现另一侧报文。请保存片段，单脚供电后重连。")
        } else if self.notices > 0 || self.replies > 0 {
            Some("留样期间收到连接提示或采样率回复，请核对连接并重新留样。")
        } else if self.invalid > 0 {
            Some("存在无法识别的行，请保留原始文件并重新留样。")
        } else if self.mode.expected().iter().enumerate().any(|(i, needed)| {
            *needed && (self.gaps[i] > 0 || now.duration_since(self.last[i]) >= SILENCE)
        }) {
            Some("所需足侧曾有至少 5 秒无有效行。请检查供电和连接后重新留样。")
        } else {
            None
        }
    }

    pub fn status(&self, now: Instant) -> Recording {
        Recording {
            id: self.id,
            mode: self.mode,
            step: self.step,
            total_steps: self.mode.steps(),
            bytes: self.bytes.to_string(),
            blocks: self.blocks.to_string(),
            frames: self.frames.map(|n| n.to_string()),
            segment_frames: self.segments[self.step as usize].map(|n| n.to_string()),
            segment_ready: self.current_ready(),
            problem: self.problem(now),
        }
    }

    pub fn mark(&mut self, id: Uuid, step: u8, partial: bool, time: Arrival) -> Result<(), Fault> {
        if id != self.id
            || step != self.step + 1
            || step > self.mode.steps()
            || !self.current_ready()
            || self.problem(time.at).is_some()
        {
            return Err(Fault::BadMarker);
        }
        self.writer.queue(time, self.mode.marker(step), true)?;
        self.step = step;
        self.split = partial;
        Ok(())
    }

    pub async fn finish(mut self, time: Arrival, partial: bool, fault: Option<Fault>) -> Receipt {
        let mut reason = fault
            .map(|f| f.error(self.id).message)
            .or_else(|| self.problem(time.at));
        if reason.is_none() && (self.step < self.mode.steps() || !self.current_ready()) {
            reason = Some("缺少完整操作或最后一段的有效行。请保留片段并重新留样。");
        }
        for (i, expected) in self.mode.expected().iter().enumerate() {
            if *expected && time.at.duration_since(self.last[i]) >= SILENCE {
                self.gaps[i] += 1;
            }
        }
        let mut receipt = Receipt {
            id: self.id,
            mode: self.mode,
            epoch: self.epoch,
            file: format!("T04-S-{}.partial", self.id),
            blocks: self.blocks.to_string(),
            bytes: self.bytes.to_string(),
            frames: self.frames.map(|n| n.to_string()),
            marks: self.step + 1,
            complete: false,
            verified: false,
            detail: "文件未确认。",
        };
        let result: Result<_, Fault> = async {
            let mut file = self.writer.drain().await?;
            if fault == Some(Fault::Storage) { return Err(Fault::Storage); }
            let out_of_order = file.out_of_order(time);
            if out_of_order { reason = Some("主机时间顺序异常，请保留文件并重新留样。"); }
            let complete = reason.is_none();
            let detail = reason.unwrap_or(if self.mode == Mode::Both {
                "每段均有左右两侧有效行。足侧、并发能力及实际响应待人工核验。"
            } else {
                "空载与六组按下、松开均有对应报文。实际足侧和点位待人工核验。"
            });
            file.append(time, json!({
                "type":"end", "blocks":receipt.blocks, "bytes":receipt.bytes, "marks":receipt.marks,
                "framesLR":receipt.frames,
                "segmentFramesLR":self.segments.iter().map(|c| c.map(|n| n.to_string())).collect::<Vec<_>>(),
                "silentIntervalsLR":self.gaps.map(|n| n.to_string()), "outOfOrder":out_of_order,
                "invalid":self.invalid.to_string(), "notices":self.notices.to_string(), "replies":self.replies.to_string(),
                "endsMidLine":partial, "sideConflict":self.conflict, "complete":complete, "detail":detail,
                "reason":fault.map(|f| f.error(self.id).code),
            })).await?;
            Ok((file.publish(complete).await?, complete, detail))
        }.await;
        match result {
            Ok((name, complete, detail)) => {
                receipt.file = name;
                receipt.verified = true;
                receipt.complete = complete;
                receipt.detail = detail;
            }
            Err(error) => receipt.detail = error.error(self.id).message,
        }
        receipt
    }
}
