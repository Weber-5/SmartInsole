//! Offline library queries. The caller can supply identifiers and time bounds,
//! never a record filename.
use super::*;
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Filter {
    pub subject: String,
    pub activity: String,
    pub number: String,
    pub day_start_ms: Option<i64>,
    pub day_end_ms: Option<i64>,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Selection {
    pub from_ns: String,
    pub until_ns: String,
}

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub from: i64,
    pub until: i64,
}

const RANGE: &str = "选段须在试次内，结束时间须晚于开始时间。";
impl Bounds {
    pub fn new(selection: Option<&Selection>, end: i64) -> Result<Self> {
        let (from, until) = match selection {
            Some(s) => (
                s.from_ns.parse::<i64>().map_err(|_| RANGE)?,
                s.until_ns.parse::<i64>().map_err(|_| RANGE)?,
            ),
            None => (0, end),
        };
        if from < 0 || until <= from || until > end {
            return Err(RANGE);
        }
        Ok(Self { from, until })
    }
}

pub(super) fn endpoint(db: &Connection, duration: Option<i64>, items: &[Event]) -> Result<i64> {
    let last: i64 = db
        .query_row("SELECT max(rx_ns) FROM observation", [], |row| row.get(0))
        .map_err(|_| READ)?;
    let event = items.last().map_or(0, |e| e.at_ns);
    if duration.is_some_and(|end| end < last || end < event) {
        return Err(READ);
    }
    Ok(last
        .checked_add(1)
        .ok_or(READ)?
        .max(duration.unwrap_or(event.saturating_add(1))))
}

fn describe(folder: &Path, id: Uuid, identity: &Value) -> Result<Value> {
    let db = connect(&volumes::latest(folder)?, false)?;
    let mut meta = db
        .prepare(
            "SELECT snapshot,started_ms,duration_ns,committed,state,reason FROM trial WHERE id=?1",
        )
        .map_err(|_| READ)?;
    let mut stream = meta.query([id.to_string()]).map_err(|_| READ)?;
    let row = stream.next().map_err(|_| READ)?.ok_or(READ)?;
    let raw: String = row.get(0).map_err(|_| READ)?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| READ)?;
    let scope: Scope = serde_json::from_value(v["side"].clone()).map_err(|_| READ)?;
    if v["trialId"] != id.to_string()
        || ["subject", "activity", "number"]
            .iter()
            .any(|k| v[*k] != identity[*k])
    {
        return Err(READ);
    }
    let start: i64 = row.get(1).map_err(|_| READ)?;
    let duration: Option<i64> = row.get(2).map_err(|_| READ)?;
    let count: i64 = row.get(3).map_err(|_| READ)?;
    let status: String = row.get(4).map_err(|_| READ)?;
    let reason: Option<String> = row.get(5).map_err(|_| READ)?;
    let counts = match v["schema"].as_str() {
        Some("smartsole.trial.v1") if scope != Scope::Both => {
            let mut values = [0, 0];
            values[usize::from(scope == Scope::R)] = count;
            values
        }
        Some("smartsole.trial.v2" | "smartsole.trial.v3" | "smartsole.trial.v4") => {
            counters(&db, id)?
        }
        _ => return Err(READ),
    };
    let gaps: i64 = if v["schema"] == "smartsole.trial.v4" {
        db.query_row(
            "SELECT count(*) FROM trial_event WHERE kind IN ('lost','delay')",
            [],
            |r| r.get(0),
        )
        .map_err(|_| READ)?
    } else {
        0
    };
    if !matches!(status.as_str(), "completed" | "incomplete")
        || count < 1
        || counts.iter().any(|n| *n < 0)
        || counts[0].checked_add(counts[1]) != Some(count)
        || duration.is_some_and(|n| n < 0)
        || !v["rawOnly"].is_boolean()
    {
        return Err(READ);
    }
    Ok(
        json!({"startedMs":start,"durationMs":duration.map(|ns|ns/1_000_000),
        "side":v["side"],"rawOnly":v["rawOnly"],"counts":counts,"state":status,"reason":reason,"gaps":gaps}),
    )
}

pub(crate) fn list(root: &Path, f: &Filter) -> Result<Value> {
    let Some(db) = catalog(root, false)? else {
        return Ok(json!([]));
    };
    let mut query=db.prepare("SELECT id,subject,activity,number,directory FROM catalog WHERE
        instr(lower(subject),lower(?1))>0 AND instr(lower(activity),lower(?2))>0 AND instr(lower(number),lower(?3))>0
        ORDER BY rowid DESC").map_err(|_|READ)?;
    let mut rows = query
        .query(params![
            f.subject.trim(),
            f.activity.trim(),
            f.number.trim()
        ])
        .map_err(|_| READ)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(|_| READ)? {
        let field = |i| row.get::<_, String>(i).map_err(|_| READ);
        let id = Uuid::parse_str(&field(0)?).map_err(|_| READ)?;
        let path = PathBuf::from(field(4)?).join(id.to_string());
        let mut item = json!({"id":id,"subject":field(1)?,"activity":field(2)?,"number":field(3)?,"path":path});
        let active = recording(&path);
        item["active"] = json!(active);
        let info = if active {
            Value::Null
        } else {
            describe(&path, id, &item).unwrap_or(Value::Null)
        };
        if let Some(start) = f.day_start_ms {
            let end = f.day_end_ms.ok_or(RANGE)?;
            if !info["startedMs"]
                .as_i64()
                .is_some_and(|t| (start..end).contains(&t))
            {
                continue;
            }
        }
        item["info"] = info;
        result.push(item);
    }
    result.sort_by_key(|v| std::cmp::Reverse(v["info"]["startedMs"].as_i64()));
    Ok(Value::Array(result))
}

pub(super) struct Clock {
    pub version: u32,
    pub scope: Scope,
    pub events: Vec<Event>,
    pub coverage: Coverage,
    pub duration: Option<i64>,
    pub end: i64,
}

impl Clock {
    pub fn read(db: &Connection, id: Uuid) -> Result<Self> {
        let version: u32 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| READ)?;
        let (snapshot, duration): (String, Option<i64>) = db
            .query_row(
                "SELECT snapshot,duration_ns FROM trial WHERE id=?1",
                [id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| READ)?;
        let v: Value = serde_json::from_str(&snapshot).map_err(|_| READ)?;
        if !(1..=4).contains(&version)
            || v["trialId"] != id.to_string()
            || v["schema"] != format!("smartsole.trial.v{version}")
        {
            return Err(READ);
        }
        let scope: Scope = serde_json::from_value(v["side"].clone()).map_err(|_| READ)?;
        let events = if version >= 3 {
            events::load(db, id)?
        } else {
            Vec::new()
        };
        let coverage = Coverage::read(&events, scope)?;
        let end = endpoint(db, duration, &events)?;
        Ok(Self {
            version,
            scope,
            events,
            coverage,
            duration,
            end,
        })
    }

    pub fn statistics(&self, db: &Connection, b: Bounds) -> Result<Value> {
        let counts:[i64;2]=db.query_row(
            "SELECT count(*) FILTER(WHERE side='L'),count(*) FILTER(WHERE side='R') FROM observation WHERE rx_ns>=?1 AND rx_ns<?2",
            params![b.from,b.until],|r|Ok([r.get(0)?,r.get(1)?])).map_err(|_|READ)?;
        let end = b.until.min(self.duration.unwrap_or(self.end)).max(b.from);
        let (active, feet) = self.coverage.times(self.scope, b.from, end);
        let mut gaps = Vec::new();
        if let Value::Array(all) = self.coverage.gaps(&self.events) {
            for mut gap in all {
                let from = gap["fromNs"]
                    .as_str()
                    .and_then(|v| v.parse::<i64>().ok())
                    .ok_or(READ)?
                    .max(b.from);
                let until = gap["untilNs"]
                    .as_str()
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(self.end)
                    .min(b.until);
                if from < until {
                    gap["clipFromNs"] = json!(from.to_string());
                    gap["clipUntilNs"] = json!(until.to_string());
                    gaps.push(gap);
                }
            }
        }
        let marks = self
            .events
            .iter()
            .filter(|e| e.kind == Kind::Mark && (b.from..b.until).contains(&e.at_ns))
            .count();
        Ok(
            json!({"counts":counts,"fromNs":b.from.to_string(),"untilNs":b.until.to_string(),"marks":marks,
            "activeNs":active.to_string(),"footNs":feet.map(|n|n.to_string()),"gaps":gaps}),
        )
    }
}

pub(crate) fn select(root: &Path, id: Uuid, selection: Selection) -> Result<Value> {
    let db = volumes::reader(&location(root, id)?, id)?;
    let clock = Clock::read(&db, id)?;
    clock.statistics(&db, Bounds::new(Some(&selection), clock.end)?)
}

// Advance by (time, record number) so simultaneous samples remain selectable.
pub(crate) fn seek(root: &Path, id: Uuid, stamp: &str, record: i64, step: i8) -> Result<Value> {
    let db = volumes::reader(&location(root, id)?, id)?;
    let clock = Clock::read(&db, id)?;
    let mut at = stamp.parse::<i64>().map_err(|_| RANGE)?;
    if !(0..=clock.end).contains(&at) || record < 0 || !(-1..=1).contains(&step) {
        return Err(RANGE);
    }
    let mut key = if record == 0 && step <= 0 {
        i64::MAX
    } else {
        record
    };
    if step != 0 {
        let direction = if step < 0 {
            "< (?1,?2) ORDER BY rx_ns DESC,record_no DESC"
        } else {
            "> (?1,?2) ORDER BY rx_ns,record_no"
        };
        let query = format!(
            "SELECT rx_ns,record_no FROM observation WHERE (rx_ns,record_no) {direction} LIMIT 1"
        );
        if let Some((time, n)) = db
            .query_row(&query, params![at, key], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .optional()
            .map_err(|_| READ)?
        {
            at = time;
            key = n;
        }
    }
    let mut since = [0; 2];
    let mut lost = [false; 2];
    let mut paused = false;
    let mut marker = None;
    for e in &clock.events {
        if e.at_ns > at || e.at_ns == at && e.after_record >= key {
            break;
        }
        match e.kind {
            Kind::Mark => marker = Some(e.id),
            Kind::Pause => paused = true,
            Kind::Resume => {
                paused = false;
                since = [e.at_ns; 2];
            }
            Kind::Lost | Kind::Restored => {
                let i = e.change.as_ref().ok_or(READ)?.side.index();
                lost[i] = e.kind == Kind::Lost;
                since[i] = e.at_ns;
            }
            _ => (),
        }
    }
    // Short delays are known only once the next sample arrives.
    for c in clock
        .events
        .iter()
        .filter(|e| e.kind == Kind::Delay)
        .filter_map(|e| e.change.as_ref())
    {
        if c.from_ns < at && c.until_ns.is_some_and(|t| at < t) {
            lost[c.side.index()] = true;
        }
    }
    let mut rows = Vec::new();
    if !paused {
        let query = format!(
            "{} WHERE rx_ns>=?1 AND (rx_ns,record_no)<=(?2,?3) AND side=?4 AND trial_id=?5
            ORDER BY rx_ns DESC,record_no DESC LIMIT 100",
            observation_query(clock.version)
        );
        let mut stmt = db.prepare(&query).map_err(|_| READ)?;
        for side in [Side::L, Side::R] {
            let i = side.index();
            if !clock.scope.includes(side) || lost[i] {
                continue;
            }
            let data = stmt
                .query_map(
                    params![since[i], at, key, side_name(side), id.to_string()],
                    observation,
                )
                .map_err(|_| READ)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|_| READ)?;
            rows.extend(data);
        }
        rows.sort_by_key(|r| {
            (
                r["rxNs"].as_str().and_then(|n| n.parse::<i64>().ok()),
                r["recordNo"].as_i64(),
            )
        });
    }
    let selected = rows.last().and_then(|row| row["recordNo"].as_i64());
    Ok(
        json!({"atNs":at.to_string(),"recordNo":selected,"rows":rows,"paused":paused,"lost":lost,"marker":marker}),
    )
}

pub(crate) fn removal(root: &Path, id: Uuid) -> Result<Value> {
    if recording(&location(root, id)?) {
        return Err(super::super::BUSY);
    }
    let page = review(root, id, 1)?;
    let v = &page["snapshot"];
    let folder = location(root, id)?;
    let db = catalog(root, false)?.ok_or(READ)?;
    let matched:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM catalog WHERE id=?1 AND subject=?2 AND activity=?3 AND number=?4)",
        params![id.to_string(),v["subject"].as_str(),v["activity"].as_str(),v["number"].as_str()],|r|r.get(0)).map_err(|_|READ)?;
    if !matched {
        return Err(READ);
    }
    let files = volumes::paths(&folder)?;
    for path in &files {
        for suffix in ["-wal", "-journal"] {
            let mut log = path.as_os_str().to_owned();
            log.push(suffix);
            if fs::symlink_metadata(log).is_ok_and(|m| m.len() > 0) {
                return Err("有待核对的写入日志，请先检查并恢复记录。");
            }
        }
    }
    Ok(
        json!({"id":id,"subject":v["subject"],"number":v["number"],"activity":v["activity"],
        "path":folder,"parts":files.len(),"count":page["count"],"startedMs":page["startedMs"]}),
    )
}

// A reversible removal moves only verified SQLite parts beside the original
// folder. External references and unrecognized files are never moved.
pub(crate) fn remove(root: &Path, id: Uuid, expected: &Value) -> Result<Value> {
    if &removal(root, id)? != expected {
        return Err("试次内容或位置已变化，请重新确认。");
    }
    let folder = location(root, id)?;
    let parent = folder.parent().ok_or(READ)?;
    let files = volumes::paths(&folder)?;
    let target = parent.join(format!(".removed-{id}-{}", Uuid::new_v4()));
    let mut db = catalog(root, true)?.ok_or(STORAGE)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    if tx
        .execute(
            "DELETE FROM catalog WHERE id=?1 AND directory=?2",
            params![id.to_string(), parent.to_str().ok_or(READ)?],
        )
        .map_err(|_| STORAGE)?
        != 1
    {
        return Err(READ);
    }
    fs::create_dir(&target).map_err(|_| LOCATION)?;
    let mut moved = Vec::new();
    let result = (|| {
        for path in files {
            let to = target.join(path.file_name().ok_or(READ)?);
            fs::rename(&path, &to).map_err(|_| STORAGE)?;
            moved.push((path, to));
        }
        tx.commit().map_err(|_| STORAGE)
    })();
    if let Err(e) = result {
        for (old, new) in moved.into_iter().rev() {
            if old.exists() || fs::rename(new, old).is_err() {
                return Err("移动未完成，请保留原目录及同级 .removed 文件夹并修复索引。");
            }
        }
        let _ = fs::remove_dir(target);
        return Err(e);
    }
    Ok(json!({"path":target}))
}
