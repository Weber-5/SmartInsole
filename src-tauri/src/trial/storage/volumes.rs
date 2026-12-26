//! Rotate only between committed observation batches. Old parts are sealed
//! before the next one becomes visible. Only the last part is writable.
use super::*;
use crate::settings::Division;

fn name(n: u32) -> String {
    format!("part-{n:06}.sqlite")
}

pub(super) fn paths(folder: &Path) -> Result<Vec<PathBuf>> {
    check_folder(folder)?;
    let mut numbers = Vec::new();
    for entry in fs::read_dir(folder).map_err(|_| READ)? {
        let entry = entry.map_err(|_| READ)?;
        let filename = entry.file_name();
        let Some(s) = filename.to_str() else { continue };
        let Some(number) = s
            .strip_prefix("part-")
            .and_then(|v| v.strip_suffix(".sqlite"))
        else {
            continue;
        };
        let n: u32 = number.parse().map_err(|_| READ)?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|_| READ)?;
        if s != name(n) || !meta.is_file() || redirected(&meta) {
            return Err(READ);
        }
        numbers.push(n);
    }
    numbers.sort_unstable();
    if numbers.is_empty()
        || numbers
            .iter()
            .enumerate()
            .any(|(i, &n)| n as usize != i + 1)
    {
        return Err(READ);
    }
    Ok(numbers.into_iter().map(|n| folder.join(name(n))).collect())
}

pub(super) fn latest(folder: &Path) -> Result<PathBuf> {
    paths(folder)?.pop().ok_or(READ)
}

fn uri(path: &Path) -> Result<String> {
    let mut url = tauri::Url::from_file_path(path).map_err(|_| READ)?;
    url.set_query(Some("mode=ro"));
    Ok(url.into())
}

pub(super) fn reader(folder: &Path, id: Uuid) -> Result<Connection> {
    let files = paths(folder)?;
    let db = connect(files.last().ok_or(READ)?, false)?;
    join(&db, &files, id)?;
    Ok(db)
}

pub(super) fn join(db: &Connection, files: &[PathBuf], id: Uuid) -> Result<()> {
    if files.len() == 1 {
        return Ok(());
    }
    // SQLite normally permits ten attachments. For larger chains, use its
    // disk-backed temporary store and detach each source after streaming it.
    let spill = files.len() > 9;
    let mut sql = String::from("CREATE TEMP VIEW observation AS SELECT * FROM main.observation");
    if spill {
        db.execute_batch("PRAGMA temp_store=FILE; CREATE TEMP TABLE observation AS SELECT * FROM main.observation;").map_err(|_|READ)?;
    }
    let mut first = 1;
    for (index, path) in files.iter().enumerate() {
        let last = index + 1 == files.len();
        let schema = if last {
            "main".to_owned()
        } else {
            format!("v{index}")
        };
        if !last {
            db.execute(&format!("ATTACH DATABASE ?1 AS {schema}"), [uri(path)?])
                .map_err(|_| READ)?;
        }
        let query = format!(
            "SELECT snapshot,committed,(SELECT min(record_no) FROM {schema}.observation),
            (SELECT max(record_no) FROM {schema}.observation) FROM {schema}.trial WHERE id=?1"
        );
        let (snapshot, count, lo, hi): (String, i64, i64, i64) = db
            .query_row(&query, [id.to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(|_| READ)?;
        let meta: Value = serde_json::from_str(&snapshot).map_err(|_| READ)?;
        if meta["partNo"] != index + 1
            || meta["trialId"] != id.to_string()
            || lo != first
            || hi != count
            || (index > 0 && meta["firstRecord"] != first)
        {
            return Err(READ);
        }
        if last {
            break;
        }
        let seal: i64 = db
            .query_row(
                &format!("SELECT last_record FROM {schema}.volume_end WHERE next_part=?1"),
                [index as i64 + 2],
                |r| r.get(0),
            )
            .map_err(|_| READ)?;
        if seal != count {
            return Err(READ);
        }
        first = count.checked_add(1).ok_or(READ)?;
        if spill {
            db.execute_batch(&format!("INSERT INTO temp.observation SELECT * FROM {schema}.observation; DETACH DATABASE {schema};")).map_err(|_|READ)?;
        } else {
            sql.push_str(&format!(" UNION ALL SELECT * FROM {schema}.observation"));
        }
    }
    if spill {
        db.execute_batch(
            "CREATE UNIQUE INDEX temp.combined_no ON observation(record_no);
            CREATE INDEX temp.combined_time ON observation(rx_ns,record_no);",
        )
        .map_err(|_| READ)?;
    } else {
        db.execute_batch(&sql).map_err(|_| READ)?;
    }
    Ok(())
}

pub(super) struct Volumes {
    pub files: Vec<PathBuf>,
    opened: Instant,
}

impl Volumes {
    pub fn new(record: &Recording) -> Self {
        Self {
            files: vec![record.path().join(PART)],
            opened: record.start.at,
        }
    }

    fn bytes(&self) -> Result<u64> {
        let current = self.files.last().ok_or(STORAGE)?;
        let mut wal = current.as_os_str().to_owned();
        wal.push("-wal");
        let len = fs::metadata(current).map_err(|_| STORAGE)?.len();
        match fs::metadata(wal) {
            Ok(meta) => Ok(len + meta.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(len),
            Err(_) => Err(STORAGE),
        }
    }

    pub fn due(&self, record: &Recording) -> Result<bool> {
        Ok(match record.options.division {
            None => false,
            Some(Division::Minutes(n)) => self.opened.elapsed().as_secs() >= u64::from(n) * 60,
            Some(Division::Mib(n)) => self.bytes()? >= u64::from(n) * 1_048_576,
        })
    }

    pub fn roll(
        &mut self,
        db: &mut Connection,
        r: &Recording,
        batch: &[Sample],
        event: Option<&Event>,
    ) -> Result<[i64; 2]> {
        let number = self.files.len() as u32 + 1;
        let next = r.path().join(name(number));
        let last = batch.first().ok_or(STORAGE)?.record_no - 1;
        let tx = db.transaction().map_err(|_| STORAGE)?;
        tx.execute_batch("CREATE TABLE volume_end(next_part INTEGER PRIMARY KEY,last_record INTEGER,bytes INTEGER) STRICT;").map_err(|_|STORAGE)?;
        tx.execute(
            "INSERT INTO volume_end VALUES (?1,?2,?3)",
            params![number, last, self.bytes()? as i64],
        )
        .map_err(|_| STORAGE)?;
        tx.commit().map_err(|_| STORAGE)?;

        let temp = tempfile::NamedTempFile::new_in(r.path())
            .map_err(|_| STORAGE)?
            .into_temp_path();
        let mut new = connect(&temp, true)?;
        new.execute_batch(include_str!("../schema.sql"))
            .map_err(|_| STORAGE)?;
        new.execute(
            "ATTACH DATABASE ?1 AS old",
            [uri(self.files.last().ok_or(STORAGE)?)?],
        )
        .map_err(|_| STORAGE)?;
        // Carry the complete event prefix so open pauses, side gaps and marker
        // revisions remain resolvable. Observations never cross between files.
        new.execute_batch(
            "INSERT INTO main.trial SELECT * FROM old.trial;
            INSERT INTO main.trial_event SELECT * FROM old.trial_event;
            INSERT INTO main.marker_note SELECT * FROM old.marker_note ORDER BY rowid;
            DETACH DATABASE old;",
        )
        .map_err(|_| STORAGE)?;
        let updated=new.execute("UPDATE trial SET snapshot=json_set(snapshot,'$.partNo',?1,'$.firstRecord',?2,'$.previousPart',?3)
            WHERE id=?4 AND committed=?5",params![number,last+1,number-1,r.id.to_string(),last]).map_err(|_|STORAGE)?;
        if updated != 1 {
            return Err(STORAGE);
        }
        let counts = append(&mut new, r, batch, event)?;
        new.close().map_err(|_| STORAGE)?;
        temp.persist_noclobber(&next).map_err(|_| STORAGE)?;
        *db = connect(&next, true)?;
        self.files.push(next);
        self.opened = Instant::now();
        Ok(counts)
    }
}
