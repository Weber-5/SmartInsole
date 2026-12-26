//! A private, single-writer SQLite part per trial. Only the catalog knows
//! locations. No read or write command accepts a filesystem path from the UI.
mod events;
pub(crate) mod export;
pub(crate) mod history;
pub(crate) mod recovery;
mod volumes;
use super::{Cause, Coverage};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    DUPLICATE, Draft, EMPTY, Entry, Event, Kind, LOCATION, Recorder, Recording, Result, STORAGE,
    Sample, Scope, timeline::Revision,
};
use crate::{
    diagnostics::{checked_directory, redirected},
    serial::protocol::{Side, WireLabel},
};

const CATALOG: &str = "catalog.sqlite";
const PART: &str = "part-000001.sqlite";
const READ: &str = "无法核对本地记录，请检查原目录、文件版本和完整性。";
const INDEX_PENDING: &str = "首帧已提交，索引待修复。请在历史记录中检查保存目录。";
const RESERVE: u64 = 16 * 1024 * 1024;

pub(super) fn check_folder(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.to_str().is_none() {
        return Err(LOCATION);
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::HSTRING};
        let Some(Component::Prefix(drive)) = path.components().next() else {
            return Err(LOCATION);
        };
        if !matches!(drive.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
            return Err(LOCATION);
        }
        let root = HSTRING::from(path.ancestors().last().unwrap().as_os_str());
        if !matches!(unsafe { GetDriveTypeW(&root) }, 2 | 3 | 6) {
            return Err(LOCATION);
        }
    }
    for part in path.ancestors() {
        checked_directory(part).map_err(|_| LOCATION)?;
    }
    Ok(())
}

#[cfg(windows)]
fn free_space(path: &Path) -> Result<u64> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    let mut free = 0;
    let directory = HSTRING::from(path.as_os_str());
    unsafe { GetDiskFreeSpaceExW(&directory, Some(&mut free), None, None) }
        .map_err(|_| LOCATION)?;
    Ok(free)
}

#[cfg(not(windows))]
fn free_space(_: &Path) -> Result<u64> {
    Err(LOCATION)
}

pub(super) fn probe(path: &Path) -> Result<u64> {
    check_folder(path)?;
    let free = free_space(path)?;
    if free < RESERVE {
        return Err("剩余空间不足 16 MiB，请清理磁盘或更换位置。");
    }
    let mut probe = tempfile::NamedTempFile::new_in(path).map_err(|_| LOCATION)?;
    probe.write_all(b"Smartsole").map_err(|_| LOCATION)?;
    probe.as_file().sync_all().map_err(|_| LOCATION)?;
    probe.close().map_err(|_| LOCATION)?;
    Ok(free)
}

fn connect(path: &Path, write: bool) -> Result<Connection> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || redirected(&meta) => return Err(READ),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound || !write => return Err(READ),
        _ => (),
    }
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(
        path,
        flags | OpenFlags::SQLITE_OPEN_NOFOLLOW | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|_| if write { STORAGE } else { READ })?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(|_| STORAGE)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")
        .map_err(|_| READ)?;
    if write {
        let mode: String = db
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(|_| STORAGE)?;
        if mode != "wal" || rusqlite::version_number() < 3_051_003 {
            return Err(STORAGE);
        }
        db.execute_batch("PRAGMA synchronous=FULL;")
            .map_err(|_| STORAGE)?;
    }
    Ok(db)
}

fn catalog(root: &Path, write: bool) -> Result<Option<Connection>> {
    check_folder(root)?;
    let path = root.join(CATALOG);
    let exists = path.try_exists().map_err(|_| READ)?;
    if !exists && !write {
        return Ok(None);
    }
    if write && !exists && !recovery::companions(&path)?.is_empty() {
        return Err("索引存在残留日志，请先在历史记录中检查目录。");
    }
    if exists && write {
        let previous = connect(&path, false)?;
        let version: u32 = previous
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|_| READ)?;
        if version > 1 {
            return Err(READ);
        }
    }
    let db = connect(&path, write)?;
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| READ)?;
    if version == 0 && write {
        db.execute_batch(include_str!("catalog.sql"))
            .map_err(|_| STORAGE)?;
    } else if version != 1 {
        return Err(READ);
    }
    Ok(Some(db))
}

pub(super) fn recent(root: &Path) -> Result<Option<(Uuid, PathBuf)>> {
    let Some(db) = catalog(root, false)? else {
        return Ok(None);
    };
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT id,directory FROM catalog ORDER BY rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| READ)?;
    row.map(|(id, dir)| Ok((Uuid::parse_str(&id).map_err(|_| READ)?, PathBuf::from(dir))))
        .transpose()
}

pub(super) fn location(root: &Path, id: Uuid) -> Result<PathBuf> {
    let db = catalog(root, false)?.ok_or(READ)?;
    let path: String = db
        .query_row(
            "SELECT directory FROM catalog WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .map_err(|_| READ)?;
    let path = PathBuf::from(path).join(id.to_string());
    check_folder(&path)?;
    Ok(path)
}

fn duplicate(db: &Connection, subject: &str, activity: &str, number: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM catalog WHERE subject=?1 AND activity=?2 AND number=?3)",
        params![subject, activity, number],
        |row| row.get(0),
    )
    .map_err(|_| READ)
}

fn available(db: &Connection, subject: &str, activity: &str, number: &str) -> Result<String> {
    if number.chars().count() > 32 {
        return Err(READ);
    }
    let mut suggestion = super::increment(number);
    while suggestion.chars().count() <= 32 {
        if !duplicate(db, subject, activity, &suggestion)? {
            return Ok(suggestion);
        }
        suggestion = super::increment(&suggestion);
    }
    Ok(String::new())
}

pub(super) fn suggest(root: &Path, subject: &str, activity: &str) -> Result<String> {
    if subject.chars().count() > 64 || activity.chars().count() > 64 {
        return Err(READ);
    }
    let Some(db) = catalog(root, false)? else {
        return Ok("01".into());
    };
    let latest:Option<String>=db.query_row(
        "SELECT number FROM catalog WHERE subject=?1 AND activity=?2 ORDER BY rowid DESC LIMIT 1",
        params![subject,activity], |row|row.get(0)).optional().map_err(|_|READ)?;
    match latest {
        Some(n) => available(&db, subject, activity, &n),
        None => Ok("01".into()),
    }
}

pub(super) fn next_number(root: &Path, d: &Draft) -> Result<String> {
    let db = catalog(root, false)?.ok_or(READ)?;
    available(&db, &d.subject, &d.activity, &d.number)
}

pub(super) fn repeat(root: &Path, id: Uuid) -> Result<(PathBuf, String)> {
    let db = catalog(root, false)?.ok_or(READ)?;
    let (path, subject, activity, number): (String, String, String, String) = db
        .query_row(
            "SELECT directory, subject, activity, number FROM catalog WHERE id=?1",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|_| READ)?;
    Ok((path.into(), available(&db, &subject, &activity, &number)?))
}

pub(super) fn preflight(root: &Path, target: &Path, d: &Draft) -> Result<u64> {
    let mut free = probe(root)?;
    if target != root.join("trials") || target.try_exists().map_err(|_| LOCATION)? {
        free = probe(target)?;
    }
    if let Some(db) = catalog(root, false)? {
        if duplicate(&db, &d.subject, &d.activity, &d.number)? {
            return Err(DUPLICATE);
        }
        if fs::metadata(root.join(CATALOG))
            .map_err(|_| READ)?
            .permissions()
            .readonly()
        {
            return Err(LOCATION);
        }
    }
    if !root.join(CATALOG).exists()
        && target.is_dir()
        && fs::read_dir(target)
            .map_err(|_| LOCATION)?
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|s| Uuid::parse_str(s).is_ok())
                    && e.path().join(PART).is_file()
            })
    {
        return Err("找到没有索引的既有试次，请先在历史记录中检查并修复目录。");
    }
    Ok(free)
}

fn side_name(side: Side) -> &'static str {
    match side {
        Side::L => "L",
        Side::R => "R",
    }
}

fn tag_matches(side: Side, raw: &[u8]) -> bool {
    raw.starts_with(match side.wire() {
        WireLabel::L => b"L,",
        WireLabel::R => b"R,",
    })
}

fn offset() -> Option<i32> {
    time::UtcOffset::current_local_offset()
        .ok()
        .map(|o| o.whole_seconds())
}

fn append(
    db: &mut Connection,
    r: &Recording,
    batch: &[Sample],
    event: Option<&Event>,
) -> Result<[i64; 2]> {
    let id = r.id.to_string();
    let mut added = [0i64; 2];
    let tx = db.transaction().map_err(|_| STORAGE)?;
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO observation
            (trial_id,record_no,side,rx_ns,host_unix_ms,frame_in_chunk,
             p1_v,p2_v,p3_v,p4_v,p5_v,p6_v,ax_g,ay_g,az_g,gx_dps,gy_dps,gz_dps,battery_v,raw,side_no,accept_no,segment)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
            )
            .map_err(|_| STORAGE)?;
        for s in batch {
            added[s.side.index()] += 1;
            let p = s.values.fsr_v;
            let a = s.values.acceleration_g;
            let g = s.values.gyro_dps;
            insert
                .execute(params![
                    id,
                    s.record_no,
                    side_name(s.side),
                    s.rx_ns,
                    s.unix_ms,
                    s.frame_in_chunk,
                    p[0],
                    p[1],
                    p[2],
                    p[3],
                    p[4],
                    p[5],
                    a[0],
                    a[1],
                    a[2],
                    g[0],
                    g[1],
                    g[2],
                    s.values.battery_v,
                    s.raw,
                    s.side_no,
                    s.accept_no,
                    s.segment
                ])
                .map_err(|_| STORAGE)?;
        }
    }
    if let Some(e) = event {
        events::insert(&tx, r.id, e)?;
    }
    let Some(last) = batch.last() else {
        let counts = counters(&tx, r.id)?;
        tx.commit().map_err(|_| STORAGE)?;
        return Ok(counts);
    };
    let count = last.record_no;
    let counts = tx
        .query_row(
            "UPDATE trial SET committed=?1, left_count=left_count+?4, right_count=right_count+?5
             WHERE id=?2 AND committed=?3 RETURNING left_count,right_count",
            params![count, id, batch[0].record_no - 1, added[0], added[1]],
            |row| Ok([row.get(0)?, row.get(1)?]),
        )
        .map_err(|_| STORAGE)?;
    tx.commit().map_err(|_| STORAGE)?;
    Ok(counts)
}

// The process lock expires on a crash even if the marker survives.
fn recording(folder: &Path) -> bool {
    let path = folder.join(".recording");
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && !redirected(&meta) => {
            !fs::File::open(path).is_ok_and(|f| f.try_lock().is_ok())
        }
        Ok(_) => true,
        Err(_) => false,
    }
}

fn create(record: &Recording, first: Sample) -> Result<(Connection, tempfile::NamedTempFile)> {
    let mut index = catalog(&record.root, true)?.ok_or(STORAGE)?;
    let tx = index
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let d = &record.draft;
    if duplicate(&tx, &d.subject, &d.activity, &d.number)? {
        return Err(DUPLICATE);
    }
    if record.directory == record.root.join("trials") {
        fs::create_dir_all(&record.directory).map_err(|_| LOCATION)?;
    }
    check_folder(&record.directory)?;
    let folder = record.path();
    let id = record.id.to_string();
    tx.execute(
        "INSERT INTO catalog VALUES (?1,?2,?3,?4,?5)",
        params![
            id,
            d.subject,
            d.activity,
            d.number,
            record.directory.to_str().ok_or(LOCATION)?
        ],
    )
    .map_err(|_| STORAGE)?;
    fs::create_dir(&folder).map_err(|_| LOCATION)?;
    check_folder(&folder)?;
    let lease = tempfile::Builder::new()
        .prefix(".recording")
        .rand_bytes(0)
        .tempfile_in(&folder)
        .map_err(|_| STORAGE)?;
    lease.as_file().try_lock().map_err(|_| STORAGE)?;
    let mut db = connect(&folder.join(PART), true)?;
    db.execute_batch(include_str!("schema.sql"))
        .map_err(|_| STORAGE)?;
    let snapshot = json!({
        "schema":"smartsole.trial.v4", "appVersion":env!("CARGO_PKG_VERSION"), "trialId":record.id,
        "partNo":1, "hostSession":record.host, "subject":d.subject, "number":d.number,
        "activity":d.activity, "note":d.note, "side":d.side, "rawOnly":d.raw_only,
        "preferences":record.options.snapshot(),
        "devices":record.devices, "protocol":"tagged-ascii-14",
        "layout":"P1-P6 = FSR0-FSR5", "clock":"host monotonic ns, frame end", "axes":"XYZ",
        "units":{"pressure":"V","acceleration":"g","gyro":"°/s","battery":"V"},
        "loadCalibration":null, "deviceClock":null, "referencesEnabled":!d.raw_only,
    });
    db.execute(
        "INSERT INTO trial (id,snapshot,started_ms,offset_s) VALUES (?1,?2,?3,?4)",
        params![id, snapshot.to_string(), record.start.unix_ms(), offset()],
    )
    .map_err(|_| STORAGE)?;
    append(&mut db, record, &[first], Some(&Event::start(record.start)))?;
    tx.commit().map_err(|_| INDEX_PENDING)?;
    Ok((db, lease))
}

fn counters(db: &Connection, id: Uuid) -> Result<[i64; 2]> {
    db.query_row(
        "SELECT left_count,right_count FROM trial WHERE id=?1",
        [id.to_string()],
        |r| Ok([r.get(0)?, r.get(1)?]),
    )
    .map_err(|_| READ)
}

pub(super) fn events(root: &Path, id: Uuid) -> Result<Value> {
    let db = connect(&volumes::latest(&location(root, id)?)?, false)?;
    Ok(events::view(&events::load(&db, id)?))
}

pub(super) fn annotate(root: &Path, id: Uuid, revision: &Revision) -> Result<()> {
    let path = volumes::latest(&location(root, id)?)?;
    let db = connect(&path, false)?;
    let available: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM trial t JOIN trial_event e ON e.trial_id=t.id
         WHERE t.id=?1 AND t.ended_ms IS NOT NULL AND e.id=?2 AND e.kind='mark'
         AND (SELECT user_version FROM pragma_user_version) IN (3,4))",
            params![id.to_string(), revision.marker.to_string()],
            |row| row.get(0),
        )
        .map_err(|_| READ)?;
    if !available {
        return Err(READ);
    }
    drop(db);
    events::revise(&connect(&path, true)?, id, revision)
}

fn verify(db: &Connection, id: Uuid, scope: Scope, counts: [i64; 2], version: u32) -> Result<()> {
    let integrity: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|_| READ)?;
    let stored: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| READ)?;
    if integrity != "ok"
        || stored != version
        || counts == [0; 2]
        || (version >= 2 && counters(db, id)? != counts)
    {
        return Err(READ);
    }
    let events = if version >= 3 {
        let items = events::load(db, id)?;
        events::verify_events(db, id, counts[0] + counts[1], &items, scope)?;
        items
    } else {
        Vec::new()
    };
    let sql = if version == 1 {
        "SELECT record_no,side,record_no,rx_ns,trial_id=?1,raw FROM observation ORDER BY record_no"
    } else if version >= 3 {
        "SELECT record_no,side,side_no,rx_ns,trial_id=?1,raw,accept_no,segment FROM observation ORDER BY record_no"
    } else {
        "SELECT record_no,side,side_no,rx_ns,trial_id=?1,raw FROM observation ORDER BY record_no"
    };
    let mut query = db.prepare(sql).map_err(|_| READ)?;
    let mut rows = query.query([id.to_string()]).map_err(|_| READ)?;
    let mut seen = [0i64; 2];
    let mut last = [0i64; 2];
    while let Some(row) = rows.next().map_err(|_| READ)? {
        let side = match row
            .get_ref(1)
            .map_err(|_| READ)?
            .as_str()
            .map_err(|_| READ)?
        {
            "L" => Side::L,
            "R" => Side::R,
            _ => return Err(READ),
        };
        let i = side.index();
        seen[i] += 1;
        let at: i64 = row.get(3).map_err(|_| READ)?;
        let raw = row
            .get_ref(5)
            .map_err(|_| READ)?
            .as_blob()
            .map_err(|_| READ)?;
        if !scope.includes(side)
            || !tag_matches(side, raw)
            || row.get::<_, i64>(0).map_err(|_| READ)? != seen[0] + seen[1]
            || row.get::<_, i64>(2).map_err(|_| READ)? != seen[i]
            || at < last[i]
            || !row.get::<_, bool>(4).map_err(|_| READ)?
        {
            return Err(READ);
        }
        if version >= 3 {
            events::verify_sample(
                &events,
                side,
                seen[0] + seen[1],
                at,
                row.get(6).map_err(|_| READ)?,
                row.get(7).map_err(|_| READ)?,
            )?;
        }
        last[i] = at;
    }
    if counts != seen {
        return Err(READ);
    }
    Ok(())
}

pub(super) fn write(recorder: &Recorder, r: &Recording, rx: Receiver<Entry>) -> Result<()> {
    let Entry::Sample(first) = rx
        .recv_timeout(crate::preview::SILENCE)
        .map_err(|_| EMPTY)?
    else {
        return Err(EMPTY);
    };
    let mut counts = [0i64; 2];
    counts[first.side.index()] = 1;
    let (mut db, _lease) = match create(r, first) {
        Err(INDEX_PENDING) => {
            recorder.committed(r, counts);
            return Err(INDEX_PENDING);
        }
        result => result?,
    };
    let mut volumes = volumes::Volumes::new(r);
    recorder.committed(r, counts);
    let mut batch = Vec::with_capacity(64);
    loop {
        let deadline = Instant::now() + Duration::from_millis(80);
        let mut done = false;
        let mut event = None;
        let mut note = None;
        while batch.len() < 64 {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Entry::Sample(s)) => batch.push(s),
                Ok(Entry::Event(e)) => {
                    event = Some(e);
                    break;
                }
                Ok(Entry::Note(revision, reply)) => {
                    note = Some((revision, reply));
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        let idle = batch.is_empty() && event.is_none();
        if !idle {
            counts = if !batch.is_empty() && volumes.due(r)? {
                volumes.roll(&mut db, r, &batch, event.as_ref())?
            } else {
                append(&mut db, r, &batch, event.as_ref())?
            };
            batch.clear();
            recorder.committed(r, counts);
            if let Some(e) = event {
                recorder.committed_event(&e);
            }
        }
        if let Some((revision, reply)) = note {
            let result = events::revise(&db, r.id, &revision);
            let _ = reply.send(result);
        }
        if done {
            break;
        }
        let mut state = recorder.state.lock().unwrap();
        let s = state.session.as_mut().ok_or(STORAGE)?;
        if idle {
            recorder.publish(s);
        }
        for side in [Side::L, Side::R] {
            if s.active(side) && s.last[side.index()].elapsed() >= crate::preview::SILENCE {
                s.lose(side, Cause::Silent);
                recorder.publish(s);
            }
        }
    }
    let (reason, end, finish, active_ns) = {
        let state = recorder.state.lock().unwrap();
        let s = state.session.as_ref().ok_or(STORAGE)?;
        if counts != s.progress.side_counts {
            return Err(STORAGE);
        }
        let end = s.end.ok_or(STORAGE)?;
        (
            s.interrupted,
            end,
            s.event(Uuid::new_v4(), Kind::End, end),
            s.coverage.times(r.draft.side, 0, s.ns(end.at)).0,
        )
    };
    let committed = counts[0] + counts[1];
    let state = if reason.is_some() {
        "incomplete"
    } else {
        "completed"
    };
    let duration = end.at.saturating_duration_since(r.start.at).as_nanos() as i64;
    volumes::join(&db, &volumes.files, r.id)?;
    let tx = db.transaction().map_err(|_| STORAGE)?;
    events::insert(&tx, r.id, &finish)?;
    let written = tx
        .execute(
            "UPDATE trial SET ended_ms=?1, end_offset_s=?2, duration_ns=?3, state=?4, reason=?5,active_ns=?8
             WHERE id=?6 AND committed=?7",
            params![
                end.unix_ms(),
                offset(),
                duration,
                state,
                reason,
                r.id.to_string(),
                committed,
                active_ns
            ],
        )
        .map_err(|_| STORAGE)?;
    if written != 1 {
        return Err(STORAGE);
    }
    verify(&tx, r.id, r.draft.side, counts, 4)?;
    tx.commit().map_err(|_| STORAGE)?;
    db.close().map_err(|_| STORAGE)?;
    let reopened = volumes::reader(&r.path(), r.id)?;
    let confirmed: bool = reopened
        .query_row(
            "SELECT state=?1 AND committed=?2 AND duration_ns=?3 FROM trial WHERE id=?4",
            params![state, committed, duration, r.id.to_string()],
            |row| row.get(0),
        )
        .map_err(|_| READ)?;
    if !confirmed {
        return Err(READ);
    }
    verify(&reopened, r.id, r.draft.side, counts, 4)
}

fn observation_query(version: u32) -> String {
    let sequence = if version == 1 { "record_no" } else { "side_no" };
    let control = if version >= 3 {
        "accept_no,segment"
    } else {
        "record_no,1"
    };
    format!("SELECT record_no,side,rx_ns,host_unix_ms,frame_in_chunk,device_tick,device_seq,
        p1_v,p2_v,p3_v,p4_v,p5_v,p6_v,ax_g,ay_g,az_g,gx_dps,gy_dps,gz_dps,battery_v,raw,{sequence},{control} FROM observation")
}

fn observation(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let raw: Vec<u8> = r.get(20)?;
    let numbers = |start, end| {
        (start..end)
            .map(|i: usize| r.get::<_, f64>(i))
            .collect::<rusqlite::Result<Vec<_>>>()
    };
    Ok(json!({
        "recordNo": r.get::<_, i64>(0)?, "sideNo":r.get::<_,i64>(21)?, "side": r.get::<_, String>(1)?,
        "acceptNo":r.get::<_,i64>(22)?, "segment":r.get::<_,i64>(23)?,
        "rxNs": r.get::<_, i64>(2)?.to_string(), "unixMs": r.get::<_, i64>(3)?.to_string(),
        "frameInChunk": r.get::<_, i64>(4)?, "deviceTick": r.get::<_, Option<i64>>(5)?,
        "deviceSeq": r.get::<_, Option<i64>>(6)?, "fsrV": numbers(7, 13)?,
        "accelerationG": numbers(13, 16)?, "gyroDps": numbers(16, 19)?,
        "batteryV": r.get::<_, f64>(19)?, "raw": String::from_utf8_lossy(&raw),
    }))
}

pub(super) fn review(root: &Path, id: Uuid, from: i64) -> Result<Value> {
    let folder = location(root, id)?;
    let db = volumes::reader(&folder, id)?;
    review_page(&db, &folder, id, from)
}

fn review_page(db: &Connection, folder: &Path, id: Uuid, from: i64) -> Result<Value> {
    let (data, count, state, started, ended, duration, reason) = db
        .query_row(
            "SELECT snapshot, committed, state, started_ms, ended_ms, duration_ns, reason
             FROM trial WHERE id=?1",
            [id.to_string()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .map_err(|_| READ)?;
    let mut snapshot: Value = serde_json::from_str(&data).map_err(|_| READ)?;
    let scope: Scope = serde_json::from_value(snapshot["side"].clone()).map_err(|_| READ)?;
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| READ)?;
    if snapshot["trialId"] != id.to_string()
        || !matches!(state.as_str(), "completed" | "incomplete")
        || ended.is_some() != duration.is_some()
        || duration.is_some_and(|v| v < 0)
        || from < 1
        || from > count
        || (state == "completed" && (ended.is_none() || duration.is_none()))
    {
        return Err(READ);
    }
    // Project the old single-foot snapshot into the reader's two slots in memory only.
    let counts = match (version, snapshot["schema"].as_str()) {
        (1, Some("smartsole.trial.v1")) if scope != Scope::Both => {
            let i = usize::from(scope == Scope::R);
            let mut device = snapshot["device"].as_object().ok_or(READ)?.clone();
            device.insert("side".into(), snapshot["side"].clone());
            device.insert("wireLabel".into(), snapshot["wireLabel"].clone());
            device.insert("layout".into(), Value::Null);
            snapshot["devices"] = json!([null, null]);
            snapshot["devices"][i] = Value::Object(device);
            let mut counts = [0; 2];
            counts[i] = count;
            counts
        }
        (2, Some("smartsole.trial.v2")) => counters(db, id)?,
        (3, Some("smartsole.trial.v3")) | (4, Some("smartsole.trial.v4")) => counters(db, id)?,
        _ => return Err(READ),
    };
    if counts[0].checked_add(counts[1]) != Some(count) {
        return Err(READ);
    }
    for side in [Side::L, Side::R] {
        let i = side.index();
        let device = &snapshot["devices"][i];
        if scope.includes(side) {
            if device["side"] != side_name(side)
                || device["wireLabel"] != json!(side.wire())
                || counts[i] < 0
                || (state == "completed" && counts[i] == 0)
            {
                return Err(READ);
            }
        } else if counts[i] != 0 || !device.is_null() {
            return Err(READ);
        }
    }
    if from == 1 {
        verify(db, id, scope, counts, version)?;
    }
    let (active, items) = if version >= 3 {
        let active: Option<i64> = db
            .query_row(
                "SELECT active_ns FROM trial WHERE id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .map_err(|_| READ)?;
        (active, events::load(db, id)?)
    } else {
        (duration, Vec::new())
    };
    let end = history::endpoint(db, duration, &items)?;
    let coverage = Coverage::read(&items, scope)?;
    let feet = duration.map(|until| coverage.times(scope, 0, until).1.map(|n| n / 1_000_000));
    let gaps = coverage.gaps(&items);
    let events = events::view(&items);
    let mut query = db
        .prepare(&format!(
            "{} WHERE record_no>=?1 AND trial_id=?2 ORDER BY record_no LIMIT 50",
            observation_query(version)
        ))
        .map_err(|_| READ)?;
    let rows = query
        .query_map(params![from, id.to_string()], observation)
        .map_err(|_| READ)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| READ)?;
    if rows.len() as i64 != (count - from + 1).min(50)
        || rows.iter().enumerate().any(|(i, row)| {
            let side = match row["side"].as_str() {
                Some("L") => Side::L,
                Some("R") => Side::R,
                _ => return true,
            };
            !scope.includes(side)
                || !row["raw"]
                    .as_str()
                    .is_some_and(|raw| tag_matches(side, raw.as_bytes()))
                || row["recordNo"] != from + i as i64
                || !row["sideNo"]
                    .as_i64()
                    .is_some_and(|n| (1..=counts[side.index()]).contains(&n))
        })
    {
        return Err(READ);
    }
    Ok(json!({
        "snapshot":snapshot, "path":folder, "count":count, "counts":counts, "state":state,
        "startedMs":started.to_string(), "endedMs":ended.map(|n|n.to_string()), "reason":reason,
        "durationMs":duration.map(|ns|ns/1_000_000),"durationNs":duration.map(|n|n.to_string()),"untilNs":end.to_string(), "rows":rows,
        "activeMs":active.map(|ns|ns/1_000_000), "events":events,"footMs":feet,"gaps":gaps,
    }))
}
