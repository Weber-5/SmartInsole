//! Repair the disposable index from verified trial directories. Never promote
//! an unfinished trial or infer observations past the last committed record.
use super::*;
use std::collections::HashMap;

const CHANGED: &str = "记录或索引发生了变化，请重新检查。";
const UNSUPPORTED: &str = "索引来自较新版本，请使用相应版本打开。未改动现有文件。";
const COPY: &str = "未能核对新副本，请检查空间和目录权限。原记录保留在原位置。";
const SIDECARS: [&str; 4] = ["", "-wal", "-shm", "-journal"];

pub(super) fn companions(path: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for suffix in SIDECARS {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(&name) {
            Ok(meta) if meta.is_file() && !redirected(&meta) => found.push(PathBuf::from(name)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(READ),
        }
    }
    Ok(found)
}

fn integrity(db: &Connection) -> Result<()> {
    let ok: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|_| READ)?;
    let bad: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |r| r.get(0),
        )
        .map_err(|_| READ)?;
    if ok != "ok" || bad {
        return Err(READ);
    }
    Ok(())
}

fn inspect(folder: &Path, id: Uuid) -> Result<Value> {
    let paths = volumes::paths(folder)?;
    if recording(folder) {
        return Err(super::super::BUSY);
    }
    for path in &paths {
        companions(path)?;
        let db = connect(path, false)?;
        integrity(&db)?;
        let valid: bool = db
            .query_row(
                "SELECT count(*)=1 AND min(id)=?1 FROM trial",
                [id.to_string()],
                |r| r.get(0),
            )
            .map_err(|_| READ)?;
        if !valid {
            return Err(READ);
        }
    }
    let db = volumes::reader(folder, id)?;
    let mut page = review_page(&db, folder, id, 1)?;
    let snapshot = &page["snapshot"];
    if !matches!(page["state"].as_str(), Some("completed" | "incomplete"))
        || !snapshot["rawOnly"].is_boolean()
        || ["subject", "activity", "number"]
            .iter()
            .any(|k| snapshot[*k].as_str().is_none_or(|s| s.trim().is_empty()))
        || snapshot["partNo"].as_u64().unwrap_or(1) != paths.len() as u64
    {
        return Err(READ);
    }
    page.as_object_mut().ok_or(READ)?.remove("path");
    Ok(page)
}

fn catalog_state(root: &Path) -> Result<(&'static str, Option<Connection>)> {
    check_folder(root)?;
    let path = root.join(CATALOG);
    let files = companions(&path)?;
    if files.is_empty() {
        return Ok(("missing", None));
    }
    if files.first() != Some(&path) {
        return Ok(("damaged", None));
    }
    let db = connect(&path, false)?;
    let version = db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0));
    match version {
        Ok(1) => {
            if integrity(&db).is_ok()
                && db
                    .prepare("SELECT id,subject,activity,number,directory FROM catalog")
                    .is_ok()
            {
                return Ok(("ready", Some(db)));
            }
        }
        Ok(0) => {}
        Ok(_) => return Err(UNSUPPORTED),
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ) => {}
        Err(_) => return Err(READ),
    }
    Ok(("damaged", None))
}

#[derive(PartialEq)]
struct Record {
    id: Uuid,
    identity: [String; 3],
    count: i64,
    start: i64,
    incomplete: bool,
}

#[derive(PartialEq)]
pub(crate) struct Plan {
    path: PathBuf,
    status: &'static str,
    pending: Vec<Record>,
    known: usize,
    skipped: usize,
}

pub(crate) fn scan(root: &Path, path: &Path) -> Result<Plan> {
    check_folder(path)?;
    let (status, db) = catalog_state(root)?;
    let mut plan = Plan {
        path: path.to_owned(),
        status,
        pending: Vec::new(),
        skipped: 0,
        known: 0,
    };
    let mut used = HashMap::new();
    for entry in fs::read_dir(path).map_err(|_| LOCATION)? {
        let entry = entry.map_err(|_| READ)?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| Uuid::parse_str(s).ok()) else {
            continue;
        };
        if name != std::ffi::OsStr::new(&id.to_string()) {
            continue;
        }
        let folder = entry.path();
        let Ok(page) = inspect(&folder, id) else {
            plan.skipped += 1;
            continue;
        };
        let fields = ["subject", "activity", "number"]
            .map(|k| page["snapshot"][k].as_str().unwrap().to_owned());
        if let Some(db) = &db {
            let existing:Option<(String,bool)>=db.query_row(
                "SELECT directory,subject=?2 AND activity=?3 AND number=?4 FROM catalog WHERE id=?1",
                params![id.to_string(),fields[0],fields[1],fields[2]],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|READ)?;
            if let Some((dir, same)) = existing {
                if same && Path::new(&dir) == path {
                    plan.known += 1;
                } else {
                    plan.skipped += 1;
                }
                continue;
            }
            if duplicate(db, &fields[0], &fields[1], &fields[2])? {
                plan.skipped += 1;
                continue;
            }
        }
        *used.entry(fields.clone()).or_insert(0usize) += 1;
        plan.pending.push(Record {
            id,
            identity: fields,
            count: page["count"].as_i64().ok_or(READ)?,
            start: page["startedMs"]
                .as_str()
                .ok_or(READ)?
                .parse()
                .map_err(|_| READ)?,
            incomplete: page["state"] == "incomplete",
        });
    }
    // Directory order is not evidence for resolving duplicate trial identities.
    let total = plan.pending.len();
    plan.pending.retain(|r| used[&r.identity] == 1);
    plan.skipped += total - plan.pending.len();
    plan.pending.sort_by_key(|r| (r.start, r.id));
    Ok(plan)
}

impl Plan {
    pub fn describe(&self) -> Value {
        json!({"path":self.path,"status":self.status,"pending":self.pending.len(),"known":self.known,"skipped":self.skipped,
            "incomplete":self.pending.iter().filter(|r|r.incomplete).count(),
            "items":self.pending.iter().map(|r|json!({"subject":r.identity[0],"activity":r.identity[1],"number":r.identity[2],"count":r.count,"incomplete":r.incomplete})).collect::<Vec<_>>()})
    }

    fn insert(&self, root: &Path) -> Result<()> {
        let mut db = catalog(root, true)?.ok_or(STORAGE)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| STORAGE)?;
        for record in &self.pending {
            let [subject, activity, number] = &record.identity;
            tx.execute(
                "INSERT INTO catalog VALUES (?1,?2,?3,?4,?5)",
                params![
                    record.id.to_string(),
                    subject,
                    activity,
                    number,
                    self.path.to_str().ok_or(READ)?
                ],
            )
            .map_err(|_| STORAGE)?;
        }
        integrity(&tx)?;
        tx.commit().map_err(|_| STORAGE)?;
        db.close().map_err(|_| STORAGE)
    }

    pub fn apply(self, root: &Path) -> Result<Value> {
        if self.pending.is_empty() || self != scan(root, &self.path)? {
            return Err(CHANGED);
        }
        probe(root)?;
        let backup = if self.status == "damaged" {
            // Prepare and validate the replacement before touching an unusable
            // index. Keep every original sidecar with its database.
            let temp = tempfile::tempdir_in(root).map_err(|_| STORAGE)?;
            self.insert(temp.path())?;
            let backup = root.join(format!(".catalog-backup-{}", Uuid::new_v4()));
            fs::create_dir(&backup).map_err(|_| STORAGE)?;
            let mut moved = Vec::new();
            let publish = (|| {
                for old in companions(&root.join(CATALOG))? {
                    let other = backup.join(old.file_name().ok_or(READ)?);
                    fs::rename(&old, &other).map_err(|_| STORAGE)?;
                    moved.push((old, other));
                }
                fs::rename(temp.path().join(CATALOG), root.join(CATALOG)).map_err(|_| STORAGE)
            })();
            if let Err(err) = publish {
                for (old, other) in moved.into_iter().rev() {
                    if old.exists() || fs::rename(other, old).is_err() {
                        return Err("请保留应用目录中的 .catalog-backup 备份，重新检查索引。");
                    }
                }
                return Err(err);
            }
            Some(backup)
        } else {
            self.insert(root)?;
            None
        };
        Ok(
            json!({"repaired":self.pending.len(),"backup":backup,"recent":self.pending.last().map(|r|r.id)}),
        )
    }
}

// The first page, events, identity and summary are compared by inspect().
// Compare the observations beyond that page without loading a whole trial.
fn same_rows(a: &Connection, b: &Connection) -> Result<()> {
    let query = "SELECT * FROM observation ORDER BY record_no";
    let mut lhs = a.prepare(query).map_err(|_| COPY)?;
    let mut rhs = b.prepare(query).map_err(|_| COPY)?;
    let columns = lhs.column_count();
    if columns != rhs.column_count() {
        return Err(COPY);
    }
    let mut left = lhs.query([]).map_err(|_| COPY)?;
    let mut right = rhs.query([]).map_err(|_| COPY)?;
    loop {
        match (
            left.next().map_err(|_| COPY)?,
            right.next().map_err(|_| COPY)?,
        ) {
            (None, None) => return Ok(()),
            (Some(first), Some(second)) => {
                for i in 0..columns {
                    if first.get_ref(i).map_err(|_| COPY)? != second.get_ref(i).map_err(|_| COPY)? {
                        return Err(COPY);
                    }
                }
            }
            _ => return Err(COPY),
        }
    }
}

pub(crate) fn migrate(root: &Path, id: Uuid, target: &Path) -> Result<Value> {
    let folder = location(root, id)?;
    let dest = target.join(id.to_string());
    probe(target)?;
    if dest.try_exists().map_err(|_| COPY)? || target.starts_with(&folder) {
        return Err("目标已包含该试次或位于原试次内，请另选空位置。");
    }
    let before = inspect(&folder, id)?;
    let dir = tempfile::tempdir_in(target).map_err(|_| COPY)?;
    for part in volumes::paths(&folder)? {
        let source = connect(&part, false)?;
        let copy = dir.path().join(part.file_name().ok_or(READ)?);
        source
            .backup(rusqlite::MAIN_DB, &copy, rusqlite::backup::NO_PROGRESS)
            .map_err(|_| COPY)?;
        same_rows(&source, &connect(&copy, false)?)?;
    }
    if inspect(dir.path(), id)? != before {
        return Err(COPY);
    }
    let mut index = catalog(root, true)?.ok_or(STORAGE)?;
    let tx = index
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let v = &before["snapshot"];
    if tx.execute("UPDATE catalog SET directory=?1 WHERE id=?2 AND directory=?3 AND subject=?4 AND activity=?5 AND number=?6",
        params![target.to_str().ok_or(LOCATION)?,id.to_string(),folder.parent().and_then(Path::to_str).ok_or(READ)?,
        v["subject"].as_str(),v["activity"].as_str(),v["number"].as_str()]).map_err(|_|STORAGE)?!=1 {return Err(CHANGED)}
    if dest.exists() {
        return Err(COPY);
    }
    fs::rename(dir.path(), &dest).map_err(|_| COPY)?;
    tx.commit()
        .map_err(|_| "副本已校验。切换索引未确认，请保留两处文件并检查历史记录。")?;
    Ok(
        json!({"path":dest,"count":before["count"],"counts":before["counts"],"state":before["state"]}),
    )
}

#[cfg(test)]
#[tokio::test]
async fn database_full_rolls_back_samples_and_boundary_together() {
    use crate::trial::{Measurements, tests::ready};
    let temp = tempfile::tempdir().unwrap();
    let (_, _, record) = ready(temp.path(), false).await;
    let sample = |n| Sample {
        side: Side::R,
        record_no: n,
        side_no: n,
        segment: 1,
        accept_no: n + 1,
        rx_ns: n,
        unix_ms: record.start.unix_ms(),
        frame_in_chunk: 1,
        raw: b"L,0,0,1,0,0,0,3,3,3,3,3,3,4.49\r\n".to_vec(),
        values: Measurements {
            acceleration_g: [0., 0., 1.],
            gyro_dps: [0.; 3],
            fsr_v: [3.; 6],
            battery_v: 4.49,
        },
    };
    let (mut db, _lease) = create(&record, sample(1)).unwrap();
    let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
    db.pragma_update(None, "max_page_count", pages).unwrap();
    let batch: Vec<_> = (2..=65).map(sample).collect();
    let mut mark = Event::start(record.start);
    mark.kind = Kind::Mark;
    mark.accept_no = 67;
    mark.after_record = 65;
    mark.at_ns = 66;
    assert_eq!(append(&mut db, &record, &batch, Some(&mark)), Err(STORAGE));
    let page = review(temp.path(), record.id, 1).unwrap();
    assert_eq!(page["count"], 1);
    assert_eq!(page["events"].as_array().unwrap().len(), 1);
    assert_eq!(page["state"], "incomplete");
    db.pragma_update(None, "max_page_count", pages + 256)
        .unwrap();
    assert_eq!(
        append(&mut db, &record, &batch, Some(&mark)).unwrap(),
        [0, 65]
    );
    assert!(append(&mut db, &record, &batch, Some(&mark)).is_err());
    let page = review(temp.path(), record.id, 1).unwrap();
    assert_eq!(page["count"], 65);
    assert_eq!(page["events"][1]["kind"], "mark");
}
