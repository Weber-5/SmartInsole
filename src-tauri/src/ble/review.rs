//! Offline review only. The file fixes the source, the operator selects the
//! tagged format, and a notification boundary never resets the decoder.
mod file;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

use super::{
    Hub,
    types::{Feature, Side},
};
use crate::{
    CommandError,
    serial::protocol::{Decoder, InputKind, Invalid, Measurements, Packet, WireLabel, decode},
};
pub(super) use file::{inspect, list};

const PAGE_SIZE: usize = 256;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    sample_id: Uuid,
    host_session: Uuid,
    source_id: Uuid,
    connection_epoch: Uuid,
    subscription_id: Uuid,
    feature: Feature,
    tentative_side: Side,
}

#[derive(Clone, Copy, Default)]
struct Stamp {
    record: u64,
    seq: u64,
    rx_ns: u64,
    unix_ms: u64,
    step: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    line_no: usize,
    first_seq: String,
    seq: String,
    record_no: String,
    in_block: usize,
    rx_ns: String,
    unix_ms: String,
    step: Option<u8>,
    raw: String,
    truncated: bool,
    label: Option<WireLabel>,
    values: Option<Measurements>,
    error: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    source: Source,
    notifications: usize,
    frames: usize,
    invalid: usize,
    notices: usize,
    replies: usize,
    steps: [Option<usize>; 13],
    first_error: Option<usize>,
    next_error: Option<usize>,
    start: usize,
    rows: Vec<Row>,
}

impl Review {
    fn new(source: Source, line: usize) -> Self {
        Self {
            source,
            notifications: 0,
            frames: 0,
            invalid: 0,
            notices: 0,
            replies: 0,
            steps: [None; 13],
            first_error: None,
            next_error: None,
            start: (line - 1) / PAGE_SIZE * PAGE_SIZE + 1,
            rows: Vec::new(),
        }
    }

    fn add(&mut self, first: Stamp, last: Stamp, index: usize, raw: &[u8]) {
        let packet = decode(raw, InputKind::Ble);
        let (label, values, error) = match packet {
            Packet::Notice => {
                self.notices += 1;
                return;
            }
            Packet::Control(_) => {
                self.replies += 1;
                return;
            }
            Packet::Frame(tag, values) => (Some(tag), Some(values), None),
            Packet::Bad(reason) => (None, None, Some(reason.description())),
        };
        let n = self.frames + self.invalid + 1;
        let step = (first.step == last.step).then_some(last.step);
        if error.is_some() {
            self.invalid += 1;
            self.first_error.get_or_insert(n);
            if n >= self.start + PAGE_SIZE {
                self.next_error.get_or_insert(n);
            }
        } else {
            self.frames += 1;
            if let Some(step) = step {
                self.steps[step as usize].get_or_insert(n);
            }
        }
        if n < self.start || n >= self.start + PAGE_SIZE {
            return;
        }
        self.rows.push(Row {
            line_no: n + self.notices + self.replies,
            first_seq: first.seq.to_string(),
            seq: last.seq.to_string(),
            record_no: last.record.to_string(),
            in_block: index,
            rx_ns: last.rx_ns.to_string(),
            unix_ms: last.unix_ms.to_string(),
            step,
            raw: if raw.is_ascii() {
                String::from_utf8_lossy(raw).into_owned()
            } else {
                format!("HEX {}", crate::diagnostics::hex(raw))
            },
            truncated: packet == Packet::Bad(Invalid::Length),
            label,
            values,
            error,
        });
    }
}

#[derive(Default)]
struct Stream {
    decoder: Decoder,
    first: Stamp,
    last: Stamp,
    index: usize,
}

impl Stream {
    fn push(&mut self, page: &mut Review, stamp: Stamp, bytes: &[u8]) {
        page.notifications += 1;
        if bytes.is_empty() {
            return;
        }
        if self.decoder.pending().is_empty() {
            self.first = stamp;
        }
        self.last = stamp;
        self.index = 0;
        self.decoder.lines(bytes, |raw, _| {
            self.index += 1;
            page.add(self.first, stamp, self.index, raw);
            self.first = stamp;
        });
    }

    fn finish(self, page: &mut Review) {
        let tail = self.decoder.pending();
        if !tail.is_empty() {
            page.add(self.first, self.last, self.index + 1, tail);
        }
    }
}

async fn read<T: Send + 'static>(
    request_id: Uuid,
    task: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .unwrap_or(Err("读取留样失败，请重试。"))
        .map_err(|message| CommandError {
            request_id,
            code: "BLE_REVIEW_FAILED",
            scope: "bluetooth",
            message,
            retryable: true,
        })
}

#[tauri::command]
pub async fn list_ble_samples(
    hub: State<'_, Arc<Hub>>,
    request_id: Uuid,
) -> Result<Vec<file::Sample>, CommandError> {
    let root = hub.bindings.directory.clone();
    read(request_id, move || list(&root)).await
}

#[tauri::command]
pub async fn inspect_ble_sample(
    hub: State<'_, Arc<Hub>>,
    request_id: Uuid,
    sample_id: Uuid,
    line: u32,
) -> Result<Review, CommandError> {
    let root = hub.bindings.directory.clone();
    read(request_id, move || inspect(&root, sample_id, line)).await
}
