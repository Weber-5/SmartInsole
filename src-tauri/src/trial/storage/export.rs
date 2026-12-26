//! Streaming exchange of one pinned, read-only trial snapshot.
mod xlsx;
use super::*;
use history::{Bounds, Clock, Selection};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

const WRITE: &str = "导出写入失败，请检查磁盘空间、权限或另选文件夹。原试次已保留。";
const MISMATCH: &str = "导出回读与原试次不一致，未发布结果。请检查原文件或更换目录。";
const CANCEL: &str = "已取消导出，原试次和选段保留。";
const BUSY_EXPORT: &str = "已有导出正在处理，请等待完成或取消。";
const COLLISION: &str = "同名结果已存在，未覆盖。请另选位置或重新导出。";

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Output {
    Csv,
    Xlsx,
}

pub(crate) struct Job {
    id: Uuid,
    cancelled: AtomicBool,
    readback: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
}

impl Job {
    pub(crate) fn new(id: Uuid) -> Self {
        Self {
            id,
            cancelled: AtomicBool::new(false),
            readback: AtomicBool::new(false),
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
        }
    }
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(CANCEL)
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
pub(crate) struct Exports {
    active: Mutex<Option<Arc<Job>>>,
    choice: Mutex<Option<super::super::Directory>>,
    recent: Mutex<Option<(Uuid, Value)>>,
}

impl Exports {
    pub fn busy(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }

    pub fn status(&self, token: Uuid, cancel: bool) -> Value {
        let task = self.active.lock().unwrap();
        let Some(job) = task.as_ref().filter(|j| j.id == token) else {
            return Value::Null;
        };
        if cancel {
            job.cancel();
        }
        json!({"done":job.done.load(Ordering::Relaxed),"total":job.total.load(Ordering::Relaxed),
            "checking":job.readback.load(Ordering::Relaxed)})
    }

    pub fn choose(&self) -> Result<Value> {
        #[cfg(windows)]
        {
            if self.busy() {
                return Err(BUSY_EXPORT);
            }
            let Some(path) = rfd::FileDialog::new()
                .set_title("选择导出目录")
                .pick_folder()
            else {
                return Ok(Value::Null);
            };
            probe(&path)?;
            let dir = super::super::Directory {
                path,
                token: Uuid::new_v4(),
            };
            let value = json!(dir);
            *self.choice.lock().unwrap() = Some(dir);
            Ok(value)
        }
        #[cfg(not(windows))]
        Err(LOCATION)
    }

    pub fn run(
        &self,
        root: &Path,
        id: Uuid,
        token: Uuid,
        choice: Option<Uuid>,
        selection: Option<Selection>,
        output: Output,
    ) -> Result<Value> {
        let job = Arc::new(Job::new(token));
        {
            let mut lock = self.active.lock().unwrap();
            if lock.is_some() {
                return Err(BUSY_EXPORT);
            }
            if let Some((_, value)) = self
                .recent
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(t, _)| *t == token)
            {
                return Ok(value.clone());
            }
            *lock = Some(job.clone());
        }
        let result = (|| {
            let target = if let Some(key) = choice {
                self.choice
                    .lock()
                    .unwrap()
                    .as_ref()
                    .filter(|d| d.token == key)
                    .ok_or(LOCATION)?
                    .path
                    .clone()
            } else {
                let path = root.join("exports");
                fs::create_dir_all(&path).map_err(|_| LOCATION)?;
                path
            };
            publish(root, id, selection.as_ref(), &target, output, &job)
        })();
        if let Ok(v) = &result {
            *self.recent.lock().unwrap() = Some((token, v.clone()));
        }
        *self.active.lock().unwrap() = None;
        result
    }

    pub fn directory(&self, token: Uuid) -> Result<PathBuf> {
        let guard = self.recent.lock().unwrap();
        let path = guard
            .as_ref()
            .filter(|(key, _)| *key == token)
            .and_then(|(_, v)| v["path"].as_str())
            .ok_or(LOCATION)?;
        let target = Path::new(path);
        let directory = if target.is_file() {
            target.parent().ok_or(LOCATION)?
        } else {
            target
        };
        check_folder(directory)?;
        Ok(directory.to_owned())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Table {
    Trial,
    Devices,
    Observations,
    Events,
    Quality,
}
impl Table {
    fn name(self) -> &'static str {
        match self {
            Self::Trial => "trial",
            Self::Devices => "devices",
            Self::Observations => "observations",
            Self::Events => "events",
            Self::Quality => "quality",
        }
    }
    fn header(self) -> &'static [&'static str] {
        match self {
            Self::Trial => &[
                "trial_id",
                "export_schema",
                "schema",
                "app_version",
                "export_app_version",
                "subject",
                "activity",
                "number",
                "note",
                "scope",
                "state",
                "reason",
                "raw_only",
                "started_unix_ms",
                "ended_unix_ms",
                "from_ns",
                "until_ns_exclusive",
                "elapsed_ns",
                "active_ns",
                "left_active_ns",
                "right_active_ns",
                "committed",
                "selected",
                "left_rows",
                "right_rows",
                "parts",
                "clock",
                "units",
                "preferences",
                "first_record",
                "last_record",
                "snapshot_sha256",
                "range",
                "committed_rx_ns",
                "unknown_tail_after_record",
            ],
            Self::Devices => &[
                "trial_id",
                "side",
                "since_accept_no",
                "wire_label",
                "transport",
                "connection_epoch",
                "subscription",
                "source",
                "binding",
                "receiver",
                "frequency_hz",
                "calibration",
                "layout_source",
                "layout",
                "confirmed_channels",
            ],
            Self::Observations => &[
                "trial_id",
                "record_no",
                "side",
                "side_no",
                "accept_no",
                "segment",
                "rx_ns",
                "host_unix_ms",
                "device_tick",
                "device_seq",
                "frame_in_chunk",
                "wire_label",
                "connection_epoch",
                "binding",
                "pressure_ref",
                "imu_ref",
                "p1_v",
                "p2_v",
                "p3_v",
                "p4_v",
                "p5_v",
                "p6_v",
                "ax_g",
                "ay_g",
                "az_g",
                "gx_dps",
                "gy_dps",
                "gz_dps",
                "battery_v",
                "quality",
                "raw_hex",
                "part_no",
            ],
            Self::Events => &[
                "trial_id",
                "event_id",
                "kind",
                "rx_ns",
                "host_unix_ms",
                "accept_no",
                "after_record",
                "segment",
                "side",
                "cause",
                "note",
                "boundary_drops_left",
                "boundary_drops_right",
            ],
            Self::Quality => &[
                "trial_id",
                "kind",
                "id",
                "side",
                "original_from_ns",
                "original_until_ns",
                "clip_from_ns",
                "clip_until_ns",
                "missing_count",
                "boundary",
                "detail",
            ],
        }
    }
}

#[derive(Debug)]
enum Cell {
    Blank,
    Text(String),
    Label(String),
    Number(String),
}
fn text(s: impl ToString) -> Cell {
    Cell::Text(s.to_string())
}
fn label(s: impl ToString) -> Cell {
    Cell::Label(s.to_string())
}
fn number(n: impl ToString) -> Cell {
    Cell::Number(n.to_string())
}
fn value(v: &Value) -> Cell {
    match v {
        Value::Null => Cell::Blank,
        Value::String(s) => text(s),
        _ => text(v),
    }
}
fn exact(v: Option<i64>) -> Cell {
    v.map_or(Cell::Blank, text)
}

trait Target {
    fn begin(&mut self, table: Table) -> Result<()>;
    fn row(&mut self, cells: &[Cell]) -> Result<()>;
}

// Include every cell length, even for an empty field. Order, quoting, zeroes,
// embedded newlines and field boundaries must survive the independent read.
#[derive(Default)]
struct Fingerprint {
    hash: Sha256,
    rows: u64,
}

impl Fingerprint {
    fn add<'a>(&mut self, fields: impl IntoIterator<Item = &'a str>) {
        for field in fields {
            self.hash.update((field.len() as u64).to_le_bytes());
            self.hash.update(field.as_bytes());
        }
        self.rows += 1;
        self.hash.update(u64::MAX.to_le_bytes());
    }
    fn finish(self) -> (u64, Vec<u8>) {
        (self.rows, self.hash.finalize().to_vec())
    }
}

struct Csv<'a> {
    dir: &'a Path,
    file: Option<csv::Writer<fs::File>>,
    expected: Vec<(Table, Fingerprint)>,
}

impl Target for Csv<'_> {
    fn begin(&mut self, table: Table) -> Result<()> {
        self.close()?;
        let mut file = fs::File::create_new(self.dir.join(format!("{}.csv", table.name())))
            .map_err(|_| WRITE)?;
        file.write_all(b"\xef\xbb\xbf").map_err(|_| WRITE)?;
        let mut writer = csv::WriterBuilder::new()
            .terminator(csv::Terminator::CRLF)
            .from_writer(file);
        writer.write_record(table.header()).map_err(|_| WRITE)?;
        self.expected.push((table, Fingerprint::default()));
        self.file = Some(writer);
        Ok(())
    }

    fn row(&mut self, cells: &[Cell]) -> Result<()> {
        let mut row = csv::StringRecord::new();
        for cell in cells {
            match cell {
                Cell::Blank => row.push_field(""),
                Cell::Text(v) => row.push_field(&format!("T:{v}")),
                Cell::Label(v) | Cell::Number(v) => row.push_field(v),
            }
        }
        self.file
            .as_mut()
            .ok_or(WRITE)?
            .write_record(&row)
            .map_err(|_| WRITE)?;
        self.expected.last_mut().ok_or(WRITE)?.1.add(&row);
        Ok(())
    }
}

impl Csv<'_> {
    fn close(&mut self) -> Result<()> {
        if let Some(writer) = self.file.take() {
            writer
                .into_inner()
                .map_err(|_| WRITE)?
                .sync_all()
                .map_err(|_| WRITE)?;
        }
        Ok(())
    }
    fn verify(mut self, job: &Job) -> Result<()> {
        self.close()?;
        job.readback.store(true, Ordering::Relaxed);
        for (table, expected) in self.expected {
            job.check()?;
            let mut reader = csv::Reader::from_path(self.dir.join(format!("{}.csv", table.name())))
                .map_err(|_| MISMATCH)?;
            if !reader
                .headers()
                .map_err(|_| MISMATCH)?
                .iter()
                .eq(table.header().iter().copied())
            {
                return Err(MISMATCH);
            }
            let mut computed = Fingerprint::default();
            let mut row = csv::StringRecord::new();
            while reader.read_record(&mut row).map_err(|_| MISMATCH)? {
                job.check()?;
                computed.add(&row);
            }
            if expected.finish() != computed.finish() {
                return Err(MISMATCH);
            }
        }
        Ok(())
    }
}

const GUIDE: &str = "Smartsole 原始数据交换 v1 · UTF-8 CSV（含 BOM）\r\n\
trial 试次和范围，devices 设备、连接代次与校准，observations 原始观测，events 事件，quality 缺口和暂停。\r\n\
trial_id 可在历史记录定位。选区为 [from_ns, until_ns_exclusive)，全量包括最后一帧。按 rx_ns、record_no 排序，一行一脚，不补齐。\r\n\
编号、纳秒、长整数、自由文本等使用 T: 前缀。用 CSV 解析器按文本读入，只移除首个 T:，保留其余字符，不以公式执行。空字段代表缺失，T: 代表空字符串，0 是实测数值。\r\n\
rx_ns 是距试次起点的主机单调时间，host_unix_ms 是主机日历时间。device_tick 和 device_seq 无来源时为空。帧序号不能换算硬件丢包数。\r\n\
side 是实际足侧，wire_label 保留原标签。P1–P6 和电池为 V，加速度 g，角速度 °/s。raw_hex 移除 HEX: 后按两位十六进制还原每个字节。\r\n\
质量区间保留原边界及选段交集。estimated 为估计边界，未知结束和缺失数量留空。未完成试次仅含已提交记录。\r\n";

struct Snapshot<'a> {
    db: &'a Connection,
    page: Value,
    stats: Value,
    bounds: Bounds,
    whole: bool,
    version: u32,
    ends: Vec<i64>,
    counts: [i64; 2],
    first: Option<i64>,
    last: Option<i64>,
}

impl Snapshot<'_> {
    fn write(&self, out: &mut impl Target, job: &Job) -> Result<()> {
        let page = &self.page;
        let snap = &page["snapshot"];
        let stats = &self.stats;
        let events = page["events"].as_array().ok_or(READ)?;
        let trial = || value(&snap["trialId"]);
        let counts = self.counts;
        let b = self.bounds;
        let include = |n| self.whole || (b.from..b.until).contains(&n);
        let digest = Sha256::digest(
            json!([snap, page["count"], page["state"], events, self.ends]).to_string(),
        );
        let digest = digest.iter().fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
            s
        });
        let scope = if self.whole { "whole" } else { "selection" };
        let committed = page["count"].as_i64().ok_or(READ)?;
        let last_rx: i64 = self
            .db
            .query_row(
                "SELECT rx_ns FROM observation WHERE record_no=?1",
                [committed],
                |r| r.get(0),
            )
            .map_err(|_| READ)?;
        let end = page["durationNs"]
            .as_str()
            .map(|s| s.parse::<i64>())
            .transpose()
            .map_err(|_| READ)?;
        let elapsed = match end {
            Some(n) => text((b.until.min(n) - b.from).max(0)),
            None if self.whole => Cell::Blank,
            None => text(b.until - b.from),
        };
        out.begin(Table::Trial)?;
        out.row(&[
            trial(),
            label("smartsole.export.v1"),
            value(&snap["schema"]),
            value(&snap["appVersion"]),
            label(env!("CARGO_PKG_VERSION")),
            value(&snap["subject"]),
            value(&snap["activity"]),
            value(&snap["number"]),
            value(&snap["note"]),
            value(&snap["side"]),
            value(&page["state"]),
            value(&page["reason"]),
            value(&snap["rawOnly"]),
            value(&page["startedMs"]),
            value(&page["endedMs"]),
            text(b.from),
            text(b.until),
            elapsed,
            value(&stats["activeNs"]),
            value(&stats["footNs"][0]),
            value(&stats["footNs"][1]),
            value(&page["count"]),
            number(counts.iter().sum::<i64>()),
            number(counts[0]),
            number(counts[1]),
            number(self.ends.len()),
            value(&snap["clock"]),
            value(&snap["units"]),
            value(&snap["preferences"]),
            exact(self.first),
            exact(self.last),
            text(digest),
            label(scope),
            text(last_rx),
            exact(end.is_none().then_some(committed)),
        ])?;
        out.begin(Table::Devices)?;
        let mut active = [&snap["devices"][0], &snap["devices"][1]];
        let changes = events
            .iter()
            .filter(|e| !e["device"].is_null())
            .map(|e| (&e["device"], e));
        for (device, since) in active
            .iter()
            .copied()
            .filter(|v| !v.is_null())
            .map(|v| (v, None))
            .chain(changes.clone().map(|(d, e)| (d, e["acceptNo"].as_i64())))
        {
            let source = &device["source"];
            let (layout, origin) = if !device["layout"].is_null() {
                (&device["layout"], "confirmed")
            } else if !device["drawingLayout"].is_null() {
                (&device["drawingLayout"], "drawing")
            } else {
                (&Value::Null, "unknown")
            };
            out.row(&[
                trial(),
                value(&device["side"]),
                text(since.unwrap_or(1)),
                value(&device["wireLabel"]),
                value(&source["transport"]),
                value(&source["connectionEpoch"]),
                value(&source["subscriptionId"]),
                value(source),
                value(&device["binding"]),
                value(&device["endpoint"]),
                device["frequencyHz"].as_f64().map_or(Cell::Blank, number),
                value(&device["calibration"]),
                label(origin),
                value(layout),
                value(&device["confirmedChannels"]),
            ])?;
        }
        out.begin(Table::Observations)?;
        let mut changes = changes.peekable();
        let mut statement = self
            .db
            .prepare(&format!(
                "{} WHERE rx_ns>=?1 AND rx_ns<?2 ORDER BY rx_ns,record_no",
                observation_query(self.version)
            ))
            .map_err(|_| READ)?;
        let mut rows = statement
            .query(params![b.from, b.until])
            .map_err(|_| READ)?;
        let mut seen = [0i64; 2];
        let mut first = None;
        let mut last = None;
        while let Some(row) = rows.next().map_err(|_| READ)? {
            job.check()?;
            let integer = |i: usize| row.get::<_, i64>(i).map_err(|_| READ);
            let record = integer(0)?;
            let side = row.get::<_, String>(1).map_err(|_| READ)?;
            let i = match side.as_str() {
                "L" => 0,
                "R" => 1,
                _ => return Err(READ),
            };
            let accept = integer(22)?;
            while let Some(&(d, e)) = changes.peek() {
                if e["acceptNo"].as_i64().ok_or(READ)? > accept {
                    break;
                }
                active[usize::from(d["side"] == "R")] = d;
                changes.next();
            }
            let d = active[i];
            let raw = row.get::<_, Vec<u8>>(20).map_err(|_| READ)?;
            let mut hex = String::with_capacity(4 + 2 * raw.len());
            hex.push_str("HEX:");
            const DIGITS: &[u8] = b"0123456789ABCDEF";
            for byte in raw {
                hex.push(DIGITS[usize::from(byte >> 4)] as char);
                hex.push(DIGITS[usize::from(byte & 15)] as char);
            }
            let mut cells = vec![
                trial(),
                text(record),
                label(side),
                text(integer(21)?),
                text(accept),
                number(integer(23)?),
                text(integer(2)?),
                text(integer(3)?),
                exact(row.get(5).map_err(|_| READ)?),
                exact(row.get(6).map_err(|_| READ)?),
                number(integer(4)?),
                value(&d["wireLabel"]),
                value(&d["source"]["connectionEpoch"]),
                value(&d["binding"]),
                value(&d["calibration"]["pressure"]["id"]),
                value(&d["calibration"]["imu"]["id"]),
            ];
            for index in 7..=19 {
                let v = row.get::<_, f64>(index).map_err(|_| READ)?;
                if !v.is_finite() {
                    return Err(READ);
                }
                cells.push(number(v));
            }
            cells.extend([
                label("valid"),
                label(hex),
                number(1 + self.ends.partition_point(|&n| n < record)),
            ]);
            out.row(&cells)?;
            seen[i] += 1;
            first.get_or_insert(record);
            last = Some(record);
            job.done.fetch_add(1, Ordering::Relaxed);
        }
        if seen != counts || first != self.first || last != self.last {
            return Err(MISMATCH);
        }
        out.begin(Table::Events)?;
        for event in events {
            job.check()?;
            if !include(stamp(event)?) {
                continue;
            }
            out.row(&[
                trial(),
                value(&event["id"]),
                value(&event["kind"]),
                value(&event["atNs"]),
                value(&event["unixMs"]),
                value(&event["acceptNo"]),
                value(&event["afterRecord"]),
                value(&event["segment"]),
                value(&event["side"]),
                value(&event["cause"]),
                value(&event["note"]),
                value(&event["boundaryDrops"][0]),
                value(&event["boundaryDrops"][1]),
            ])?;
        }
        out.begin(Table::Quality)?;
        for gap in stats["gaps"].as_array().ok_or(READ)? {
            out.row(&[
                trial(),
                label("gap"),
                value(&gap["id"]),
                value(&gap["side"]),
                value(&gap["fromNs"]),
                value(&gap["untilNs"]),
                value(&gap["clipFromNs"]),
                value(&gap["clipUntilNs"]),
                value(&gap["missing"]),
                label("estimated"),
                value(&gap["cause"]),
            ])?;
        }
        for (index, event) in events
            .iter()
            .enumerate()
            .filter(|(_, e)| e["kind"] == "pause")
        {
            let from = stamp(event)?;
            let until = events[index + 1..]
                .iter()
                .find(|e| e["kind"] == "resume" || e["kind"] == "end")
                .map(stamp)
                .transpose()?;
            let start = b.from.max(from);
            let end = b.until.min(until.unwrap_or(b.until));
            if start < end {
                out.row(&[
                    trial(),
                    label("pause"),
                    value(&event["id"]),
                    Cell::Blank,
                    text(from),
                    exact(until),
                    text(start),
                    text(end),
                    Cell::Blank,
                    label("host"),
                    Cell::Blank,
                ])?;
            }
        }
        if page["state"] == "incomplete" {
            out.row(&[
                trial(),
                label("incomplete"),
                Cell::Blank,
                Cell::Blank,
                Cell::Blank,
                Cell::Blank,
                Cell::Blank,
                Cell::Blank,
                Cell::Blank,
                label(if page["endedMs"].is_null() {
                    "unknown_tail"
                } else {
                    "incomplete"
                }),
                if page["reason"].is_null() {
                    text(format!(
                        "仅确认至第 {} 帧，之后的时间与数量未知。",
                        page["count"]
                    ))
                } else {
                    value(&page["reason"])
                },
            ])?;
        }
        Ok(())
    }
}

fn stamp(event: &Value) -> Result<i64> {
    event["atNs"]
        .as_str()
        .ok_or(READ)?
        .parse()
        .map_err(|_| READ)
}

pub(crate) fn publish(
    root: &Path,
    id: Uuid,
    selection: Option<&Selection>,
    target: &Path,
    output: Output,
    job: &Job,
) -> Result<Value> {
    job.check()?;
    probe(target)?;
    let folder = location(root, id)?;
    if recording(&folder) {
        return Err(super::super::BUSY);
    }
    let files = volumes::paths(&folder)?;
    let db = volumes::reader(&folder, id)?;
    let tx = db.unchecked_transaction().map_err(|_| READ)?;
    let page = review_page(&tx, &folder, id, 1)?;
    job.check()?;
    let clock = Clock::read(&tx, id)?;
    let bounds = Bounds::new(selection, clock.end)?;
    let stats = clock.statistics(&tx, bounds)?;
    let counts: [i64; 2] = serde_json::from_value(stats["counts"].clone()).map_err(|_| READ)?;
    let total = counts.iter().sum::<i64>();
    job.total.store(total as u64, Ordering::Relaxed);
    let edge = |order: &str| -> Result<Option<i64>> {
        tx.query_row(&format!("SELECT record_no FROM observation WHERE rx_ns>=?1 AND rx_ns<?2 ORDER BY rx_ns {order},record_no {order} LIMIT 1"),
            params![bounds.from,bounds.until],|r|r.get(0)).optional().map_err(|_|READ)
    };
    let mut ends = Vec::new();
    for path in &files[..files.len() - 1] {
        let n: i64 = connect(path, false)?
            .query_row(
                "SELECT committed FROM trial WHERE id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .map_err(|_| READ)?;
        ends.push(n);
    }
    ends.push(page["count"].as_i64().ok_or(READ)?);
    let plan = Snapshot {
        db: &tx,
        page,
        stats,
        bounds,
        whole: selection.is_none(),
        version: clock.version,
        ends,
        counts,
        first: edge("ASC")?,
        last: edge("DESC")?,
    };
    let dir = tempfile::Builder::new()
        .prefix(".smartsole-export-")
        .tempdir_in(target)
        .map_err(|_| WRITE)?;
    let base = format!("Smartsole-{id}-{}", job.id);
    let path = match output {
        Output::Xlsx => xlsx::publish(&plan, job, dir.path(), target.join(format!("{base}.xlsx")))?,
        Output::Csv => {
            let dest = target.join(format!("{base}-CSV"));
            if dest.exists() {
                return Err(COLLISION);
            }
            let mut csv = Csv {
                dir: dir.path(),
                file: None,
                expected: Vec::new(),
            };
            plan.write(&mut csv, job)?;
            fs::write(dir.path().join("README.txt"), GUIDE).map_err(|_| WRITE)?;
            csv.verify(job)?;
            job.check()?;
            fs::rename(dir.path(), &dest).map_err(|_| WRITE)?;
            dest
        }
    };
    Ok(
        json!({"path":path,"count":total,"counts":counts,"committed":plan.page["count"],
        "firstRecord":plan.first,"lastRecord":plan.last,"fromNs":bounds.from.to_string(),"untilNs":bounds.until.to_string(),
        "state":plan.page["state"],"gaps":plan.stats["gaps"].as_array().map(Vec::len)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_csv_and_cancellation_are_not_reported_as_success() {
        for interrupt in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut output = Csv {
                dir: root.path(),
                file: None,
                expected: Vec::new(),
            };
            let job = Job::new(Uuid::new_v4());
            output.begin(Table::Quality).unwrap();
            let fields: Vec<_> = Table::Quality.header().iter().map(text).collect();
            output.row(&fields).unwrap();
            output.close().unwrap();
            if interrupt {
                job.cancel();
                assert_eq!(output.verify(&job), Err(CANCEL));
            } else {
                let file = root.path().join("quality.csv");
                let changed = fs::read_to_string(&file)
                    .unwrap()
                    .replace("T:boundary", "T:changed");
                fs::write(file, changed).unwrap();
                assert_eq!(output.verify(&job), Err(MISMATCH));
            }
        }
    }
}
