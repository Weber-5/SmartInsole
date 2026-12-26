use super::super::{Event, Kind, timeline::Revision};
use super::*;

pub(super) fn insert(db: &Connection, id: Uuid, event: &Event) -> Result<()> {
    let kind = json!(event.kind);
    db.execute(
        "INSERT INTO trial_event
         (id,trial_id,kind,accept_no,after_record,at_ns,host_unix_ms,segment,dropped_left,dropped_right,link_change)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![event.id.to_string(), id.to_string(), kind.as_str(), event.accept_no,
            event.after_record, event.at_ns, event.unix_ms, event.segment, event.drops[0], event.drops[1], event.change.as_ref().map(|v|json!(v).to_string())],
    ).map_err(|_| STORAGE)?;
    Ok(())
}

pub(super) fn revise(db: &Connection, id: Uuid, revision: &Revision) -> Result<()> {
    let written = db
        .execute(
            "INSERT INTO marker_note (id,marker,edited_ms,note)
         SELECT ?1,id,?2,?3 FROM trial_event WHERE id=?4 AND trial_id=?5 AND kind='mark'
         ON CONFLICT(id) DO NOTHING",
            params![
                revision.id.to_string(),
                crate::diagnostics::Arrival::now().unix_ms(),
                revision.note,
                revision.marker.to_string(),
                id.to_string()
            ],
        )
        .map_err(|_| STORAGE)?;
    if written == 0 {
        let same: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM marker_note n JOIN trial_event e ON e.id=n.marker
             WHERE n.id=?1 AND n.marker=?2 AND n.note=?3 AND e.trial_id=?4)",
                params![
                    revision.id.to_string(),
                    revision.marker.to_string(),
                    revision.note,
                    id.to_string()
                ],
                |row| row.get(0),
            )
            .map_err(|_| READ)?;
        if !same {
            return Err("找不到对应的试次标记，请重新读取。");
        }
    }
    Ok(())
}

pub(super) fn load(db: &Connection, id: Uuid) -> Result<Vec<Event>> {
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| READ)?;
    let change = if version == 3 { "NULL" } else { "link_change" };
    let mut q = db.prepare(&format!(
        "SELECT id,kind,accept_no,after_record,at_ns,host_unix_ms,segment,dropped_left,dropped_right,
          COALESCE((SELECT note FROM marker_note WHERE marker=e.id ORDER BY rowid DESC LIMIT 1),''),{change}
         FROM trial_event e WHERE trial_id=?1 ORDER BY accept_no",
    )).map_err(|_| READ)?;
    let mut rows = q.query([id.to_string()]).map_err(|_| READ)?;
    let mut events = Vec::new();
    while let Some(row) = rows.next().map_err(|_| READ)? {
        let kind = serde_json::from_value(json!(row.get::<_, String>(1).map_err(|_| READ)?))
            .map_err(|_| READ)?;
        events.push(Event {
            id: Uuid::parse_str(&row.get::<_, String>(0).map_err(|_| READ)?).map_err(|_| READ)?,
            kind,
            accept_no: row.get(2).map_err(|_| READ)?,
            after_record: row.get(3).map_err(|_| READ)?,
            at_ns: row.get(4).map_err(|_| READ)?,
            unix_ms: row.get::<_, i64>(5).map_err(|_| READ)?.to_string(),
            segment: row.get(6).map_err(|_| READ)?,
            drops: [row.get(7).map_err(|_| READ)?, row.get(8).map_err(|_| READ)?],
            note: row.get(9).map_err(|_| READ)?,
            change: row
                .get::<_, Option<String>>(10)
                .map_err(|_| READ)?
                .map(|v| serde_json::from_str(&v))
                .transpose()
                .map_err(|_| READ)?,
        });
    }
    Ok(events)
}

pub(super) fn view(events: &[Event]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|e| {
                json!({
                    "id":e.id, "kind":e.kind, "atNs":e.at_ns.to_string(), "unixMs":e.unix_ms,
                    "acceptNo":e.accept_no, "afterRecord":e.after_record, "segment":e.segment,
                    "boundaryDrops":e.drops, "note":e.note, "side":e.change.as_ref().map(|c|c.side),
                    "cause":e.change.as_ref().map(|c|c.cause),
                    "device":e.change.as_ref().and_then(|c|c.device.as_ref()),
                })
            })
            .collect(),
    )
}

// Check the merged order without materializing observations or sorting by receive time.
pub(super) fn verify_events(
    db: &Connection,
    id: Uuid,
    count: i64,
    events: &[Event],
    scope: Scope,
) -> Result<()> {
    let (duration, active, state): (Option<i64>, Option<i64>, String) = db
        .query_row(
            "SELECT duration_ns,active_ns,state FROM trial WHERE id=?1",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| READ)?;
    let mut position = 0;
    let mut segment = 1;
    let mut paused = false;
    let mut last = 0;
    let mut coverage = Coverage::default();
    let mut drops = [0; 2];
    for (i, e) in events.iter().enumerate() {
        if Some(e.accept_no) != e.after_record.checked_add(i as i64 + 1)
            || !(position..=count).contains(&e.after_record)
            || e.at_ns < last
            || (paused && e.after_record != position)
            || e.drops[0] < drops[0]
            || e.drops[1] < drops[1]
        {
            return Err(READ);
        }
        let stopped = coverage.interrupted(scope);
        coverage.apply(e, scope)?;
        match e.kind {
            Kind::Start if i == 0 && e.after_record == 0 && e.at_ns == 0 => (),
            Kind::Mark if !paused && !stopped && i > 0 => (),
            Kind::Lost | Kind::Delay if i > 0 => (),
            Kind::Restored if i > 0 => {
                if stopped && !paused {
                    segment += 1;
                }
            }
            Kind::Pause if !paused && i > 0 => paused = true,
            Kind::Resume if paused => {
                paused = false;
                segment += 1;
            }
            Kind::End
                if i + 1 == events.len()
                    && e.after_record == count
                    && duration == Some(e.at_ns)
                    && active == Some(coverage.times(scope, 0, e.at_ns).0) => {}
            _ => return Err(READ),
        }
        if e.segment != segment {
            return Err(READ);
        }
        position = e.after_record;
        last = e.at_ns;
        drops = e.drops;
    }
    if events.first().map(|v| v.kind) != Some(Kind::Start)
        || (duration.is_some() || active.is_some() || state == "completed")
            && events.last().map(|v| v.kind) != Some(Kind::End)
        || paused && position != count
    {
        return Err(READ);
    }
    Ok(())
}

pub(super) fn verify_sample(
    events: &[Event],
    side: Side,
    n: i64,
    at: i64,
    accept: i64,
    segment: i64,
) -> Result<()> {
    let i = events.partition_point(|e| e.after_record < n);
    let prior = i.checked_sub(1).and_then(|k| events.get(k)).ok_or(READ)?;
    if Some(accept) != n.checked_add(i as i64)
        || prior.segment != segment
        || matches!(prior.kind, Kind::Pause | Kind::End)
        || events.get(i).is_some_and(|e| at > e.at_ns)
        || events[..i]
            .iter()
            .rev()
            .find(|e| {
                matches!(e.kind, Kind::Start | Kind::Resume | Kind::Pause)
                    || matches!(e.kind, Kind::Lost | Kind::Restored)
                        && e.change.as_ref().is_some_and(|c| c.side == side)
            })
            .is_none_or(|start| matches!(start.kind, Kind::Pause | Kind::Lost) || at < start.at_ns)
        || events[..i]
            .iter()
            .rev()
            .find(|e| matches!(e.kind, Kind::Start | Kind::Pause | Kind::Resume))
            .is_none_or(|e| e.kind == Kind::Pause)
    {
        return Err(READ);
    }
    Ok(())
}
