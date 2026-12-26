//! Only finalized T04 BLE journals under the app's diagnostics directory.
//! Validate the full stream even when the requested page is at the beginning.
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::Path,
    time::UNIX_EPOCH,
};

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use super::{Review, Source, Stamp, Stream};
use crate::diagnostics::{checked_directory, redirected};
use crate::preview::SILENCE;

type Result<T> = std::result::Result<T, &'static str>;
const IO: &str = "无法读取本地留样，请核对目录及文件后重试。";
const INVALID: &str = "留样格式或顺序异常，无法核实完整的 T04 蓝牙来源。请保留原文件。";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    id: Uuid,
    modified_ms: u64,
}

pub(crate) fn list(root: &Path) -> Result<Vec<Sample>> {
    let mut samples = Vec::new();
    if !root.try_exists().map_err(|_| IO)? {
        return Ok(samples);
    }
    checked_directory(root).map_err(|_| IO)?;
    for item in fs::read_dir(root).map_err(|_| IO)? {
        let item = item.map_err(|_| IO)?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name
            .strip_prefix("T04-")
            .and_then(|s| s.strip_suffix(".jsonl"))
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            continue;
        };
        if name != format!("T04-{id}.jsonl") {
            continue;
        }
        let meta = item.metadata().map_err(|_| IO)?;
        if meta.is_file() && !redirected(&meta) {
            let modified = meta.modified().map_err(|_| IO)?;
            samples.push(Sample {
                id,
                modified_ms: modified
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            });
        }
    }
    samples.sort_by_key(|s| std::cmp::Reverse(s.modified_ms));
    Ok(samples)
}

fn count(value: &Value) -> Result<u64> {
    let text = value.as_str().ok_or(INVALID)?;
    if !text.bytes().all(|b| b.is_ascii_digit()) || (text.starts_with('0') && text.len() > 1) {
        return Err(INVALID);
    }
    text.parse().map_err(|_| INVALID)
}

fn payload(row: &Value) -> Result<Vec<u8>> {
    let size = row["length"].as_u64().ok_or(INVALID)?;
    let hex = row["hex"].as_str().ok_or(INVALID)?;
    if size > 4096
        || hex.len() != size as usize * 2
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
    {
        return Err(INVALID);
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| INVALID))
        .collect()
}

pub(crate) fn inspect(root: &Path, id: Uuid, line: u32) -> Result<Review> {
    checked_directory(root).map_err(|_| IO)?;
    let path = root.join(format!("T04-{id}.jsonl"));
    let meta = fs::symlink_metadata(&path).map_err(|_| IO)?;
    if line == 0 || !meta.is_file() || redirected(&meta) {
        return Err(INVALID);
    }
    let mut file = BufReader::new(File::open(path).map_err(|_| IO)?);
    let mut buffer = Vec::new();
    let mut stream = Stream::default();
    let mut page = None;
    let mut record = 0;
    let mut clock = 0;
    let mut last_payload = 0;
    let mut sequence = 0u64;
    let mut marks = 0u8;
    let mut filled = false;
    let mut total = 0u64;
    let mut complete = false;
    loop {
        buffer.clear();
        if file
            .by_ref()
            .take(65536)
            .read_until(b'\n', &mut buffer)
            .map_err(|_| IO)?
            == 0
        {
            break;
        }
        if complete || !buffer.ends_with(b"\n") {
            return Err(INVALID);
        }
        let row: Value = serde_json::from_slice(&buffer).map_err(|_| INVALID)?;
        record += 1;
        let rx_ns = count(&row["rxNs"])?;
        let unix_ms = count(&row["unixMs"])?;
        if count(&row["recordNo"])? != record
            || rx_ns < clock
            || !matches!(row.get("outOfOrder"), None | Some(Value::Bool(false)))
        {
            return Err(INVALID);
        }
        clock = rx_ns;
        if record == 1 {
            last_payload = rx_ns;
            if row["type"] != "header"
                || row["transport"] != "BLE"
                || row["schema"] != "smartsole.ble.diagnostic.v1"
                || row["sideVerified"] != false
            {
                return Err(INVALID);
            }
            let source: Source = serde_json::from_value(row).map_err(|_| INVALID)?;
            if source.sample_id != id {
                return Err(INVALID);
            }
            page = Some(Review::new(source, line as usize));
            continue;
        }
        if rx_ns - last_payload >= SILENCE.as_nanos() as u64 {
            return Err(INVALID);
        }
        let review = page.as_mut().ok_or(INVALID)?;
        match row["type"].as_str() {
            Some("marker") => {
                let action = match marks {
                    0 => "unloaded",
                    n if n.is_multiple_of(2) => "release",
                    _ => "press",
                };
                if marks > 12
                    || row["step"] != marks
                    || row["action"] != action
                    || (marks > 0 && (!filled || row["physicalPoint"] != marks.div_ceil(2)))
                {
                    return Err(INVALID);
                }
                marks += 1;
                filled = false;
            }
            Some("notification") => {
                let seq = count(&row["subscriptionSeq"])?;
                if marks == 0
                    || row["step"] != marks - 1
                    || seq == 0
                    || (sequence != 0 && sequence.checked_add(1) != Some(seq))
                    || row.get("silenceNs").is_some()
                {
                    return Err(INVALID);
                }
                let bytes = payload(&row)?;
                sequence = seq;
                total += bytes.len() as u64;
                if !bytes.is_empty() {
                    last_payload = rx_ns;
                    filled = true;
                }
                stream.push(
                    review,
                    Stamp {
                        record,
                        seq,
                        rx_ns,
                        unix_ms,
                        step: marks - 1,
                    },
                    &bytes,
                );
            }
            Some("end") => {
                if marks != 13
                    || !filled
                    || row["marks"] != marks
                    || row["complete"] != true
                    || row["outOfOrder"] != false
                    || row["allStepsRecorded"] != true
                    || row["segmentsWithBytes"] != serde_json::json!(vec![true; 13])
                    || count(&row["silentIntervals"])? != 0
                    || count(&row["bytes"])? != total
                    || count(&row["notifications"])? != review.notifications as u64
                {
                    return Err(INVALID);
                }
                complete = true;
            }
            _ => return Err(INVALID),
        }
    }
    let mut page = page.ok_or(INVALID)?;
    if !complete {
        return Err(INVALID);
    }
    stream.finish(&mut page);
    if line > 1 && line as usize > page.frames + page.invalid {
        return Err("该行已不存在，请重新打开留样。");
    }
    Ok(page)
}
