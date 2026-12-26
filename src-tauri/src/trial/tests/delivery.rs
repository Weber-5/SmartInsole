//! Exercise the real decoder, admission queue, writer and exchange formats.
//! The deterministic clock and optional offline observations are test-only.
use super::*;
use crate::serial::protocol::{Frame, InputKind, Packet, decode};
use std::time::UNIX_EPOCH;
use storage::export::{Job, Output, publish};
use timeline::Kind;

struct Observation {
    ns: u64,
    ms: u64,
    index: usize,
    raw: Vec<u8>,
}

struct Control {
    kind: Kind,
    after: usize,
    ns: u64,
    ms: u64,
    note: Option<&'static str>,
}

struct Input {
    start_ms: u64,
    duration: u64,
    rows: Vec<Observation>,
    counts: [i64; 2],
    active: u64,
    controls: Vec<Control>,
}

#[derive(Debug, Clone, Copy)]
enum View {
    Hidden,
    Pressure,
    Pages,
    Refresh,
}

async fn replay(input: &Input, mode: View) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (_receiver, registry, _, record) = serial_pair(root).await;
    let recorder = &registry.trials;
    let pins = record.draft.inputs;
    let id = record.id;
    let origin = Instant::now();
    let stamp = |ns, ms| Arrival {
        at: origin + Duration::from_nanos(ns),
        wall: UNIX_EPOCH + Duration::from_millis(ms),
    };
    let at = |ns| stamp(ns, input.start_ms + ns / 1_000_000);
    recorder
        .start_using(Uuid::new_v4(), record, || at(0))
        .unwrap();
    let mut cursor = recorder.traces(0)["cursor"].as_u64().unwrap();
    let mut next = 0;
    let mut previews = 0;
    let mut counts = [0i64; 2];
    let mut started = false;
    let mut controls = input.controls.iter().peekable();
    for n in 0..=input.rows.len() {
        while let Some(event) = controls.next_if(|e| e.after == n) {
            let request = Uuid::new_v4();
            recorder
                .control_using(id, request, event.kind, || stamp(event.ns, event.ms))
                .unwrap();
            if let Some(note) = event.note {
                recorder
                    .annotate(root, id, request, Uuid::new_v4(), note.to_owned())
                    .unwrap();
            }
            if event.kind == Kind::Pause {
                wait_for(recorder, Phase::Paused).await;
            } else if event.kind == Kind::Resume {
                wait_for(recorder, Phase::Recording).await;
            }
        }
        let Some(row) = input.rows.get(n) else { break };
        let time = stamp(row.ns, row.ms);
        let Packet::Frame(wire, values) = decode(&row.raw, InputKind::Serial) else {
            panic!("unreadable input row {n}")
        };
        let side = wire.foot();
        let pin = pins[side.index()].unwrap();
        counts[side.index()] += 1;
        recorder.observe(
            side,
            pin.receipt,
            pin.ticket,
            Frame {
                time,
                began: time.at,
                index: row.index,
                raw: &row.raw,
                values,
            },
        );
        if !started && !counts.contains(&0) {
            wait_for(recorder, Phase::Recording).await;
            started = true;
        }
        if row.ns >= next && !matches!(mode, View::Hidden) {
            let period = match mode {
                View::Hidden => unreachable!(),
                View::Pressure => 160,
                View::Pages => {
                    if previews % 2 == 0 {
                        cursor = 0;
                    }
                    80
                }
                View::Refresh => {
                    if (row.ns / 500_000_000) % 2 == 0 {
                        160
                    } else {
                        500
                    }
                }
            };
            let trace = recorder.traces(cursor);
            cursor = trace["cursor"].as_u64().unwrap();
            assert!(trace["feet"].is_array());
            next = row.ns + period * 1_000_000;
            previews += 1;
        }
        // Feed recorded timestamps as fast as the writer drains. Saturation
        // has a separate test with an explicit SQLite write lock.
        if n % 128 == 127 {
            let limit = Instant::now() + Duration::from_secs(8);
            while recorder
                .state
                .lock()
                .unwrap()
                .session
                .as_ref()
                .unwrap()
                .pending
                .len()
                > 192
            {
                assert!(Instant::now() < limit);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    }
    assert_eq!(counts, input.counts);
    assert!(controls.next().is_none());
    let end = input.duration;
    recorder
        .state
        .lock()
        .unwrap()
        .session
        .as_mut()
        .unwrap()
        .stop_at(None, at(end));
    let progress = wait_for(recorder, Phase::Completed).await;
    assert_eq!(progress.written_counts, counts);
    assert_eq!(progress.received, counts);
    assert_eq!(progress.committed, input.rows.len() as i64);
    assert_eq!(progress.accepted, progress.committed);
    let page = storage::review(root, id, 1).unwrap();
    assert_eq!(page["durationNs"], end.to_string());
    assert_eq!(page["activeMs"], input.active / 1_000_000);
    assert_eq!(
        page["events"].as_array().unwrap().len(),
        input.controls.len() + 2
    );
    for (i, event) in input.controls.iter().enumerate() {
        let saved = &page["events"][i + 1];
        assert_eq!(saved["kind"], json!(event.kind));
        assert_eq!(saved["afterRecord"], event.after);
        assert_eq!(saved["atNs"], event.ns.to_string());
        assert_eq!(saved["unixMs"], event.ms.to_string());
        if let Some(note) = event.note {
            assert_eq!(saved["note"], note);
        }
    }
    assert_eq!(page["gaps"], json!([]));
    let csv = publish(root, id, None, root, Output::Csv, &Job::new(Uuid::new_v4())).unwrap();
    let path = Path::new(csv["path"].as_str().unwrap()).join("observations.csv");
    let mut reader = csv::Reader::from_path(path).unwrap();
    let mut rows = reader.records();
    for (n, original) in input.rows.iter().enumerate() {
        let row = rows.next().unwrap().unwrap();
        assert_eq!(row[1], format!("T:{}", n + 1));
        assert_eq!(row[6], format!("T:{}", original.ns));
        assert_eq!(row[7], format!("T:{}", original.ms));
        assert_eq!(row[10], original.index.to_string());
        assert_eq!(&row[2], if original.raw[0] == b'L' { "R" } else { "L" });
        let hex = &row[30].as_bytes()[4..];
        assert_eq!(hex.len(), original.raw.len() * 2);
        assert!(
            hex.as_chunks::<2>()
                .0
                .iter()
                .zip(&original.raw)
                .all(
                    |(pair, b)| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16)
                        == Ok(*b)
                ),
            "raw row {n} changed"
        );
        let source = std::str::from_utf8(&original.raw)
            .unwrap()
            .trim()
            .split(',')
            .skip(1)
            .map(|v| v.parse::<f64>().unwrap())
            .collect::<Vec<_>>();
        let expected = source[6..12]
            .iter()
            .chain(&source[..6])
            .chain(&source[12..]);
        assert!(
            expected
                .zip(row.iter().skip(16))
                .all(|(v, field)| field.parse::<f64>() == Ok(*v)),
            "value mismatch at row {n}"
        );
    }
    assert!(rows.next().is_none());
    let xlsx = publish(
        root,
        id,
        None,
        root,
        Output::Xlsx,
        &Job::new(Uuid::new_v4()),
    )
    .unwrap();
    for field in [
        "counts",
        "firstRecord",
        "lastRecord",
        "committed",
        "fromNs",
        "untilNs",
        "state",
        "gaps",
    ] {
        assert_eq!(csv[field], xlsx[field]);
    }
    eprintln!(
        "{mode:?}: {} observations {counts:?}, {} ns active, {previews} preview reads, both exports verified",
        input.rows.len(),
        input.active
    );
    drop(reader);
    tmp.close().unwrap();
}

async fn compare(input: Input) {
    for view in [View::Hidden, View::Pressure, View::Pages, View::Refresh] {
        replay(&input, view).await;
    }
}

#[tokio::test]
async fn delivery_same_input_all_preview_patterns() {
    let start_ms = 1_800_000_000_000;
    let mut rows = Vec::new();
    for n in 1..=300 {
        let ns = n * 10_000_000;
        for (i, raw) in [RIGHT, LEFT].into_iter().enumerate() {
            if i == 1 && n % 3 == 0 {
                continue;
            }
            rows.push(Observation {
                ns,
                ms: start_ms + ns / 1_000_000,
                index: i + 1,
                raw: raw.to_vec(),
            });
        }
    }
    let mid = rows.len() / 2;
    let t = rows[mid - 1].ns;
    let pause = 500_000_000;
    for row in &mut rows[mid..] {
        row.ns += pause;
        row.ms += pause / 1_000_000;
    }
    let control = |kind, ns, note| Control {
        kind,
        after: mid,
        ns,
        ms: start_ms + ns / 1_000_000,
        note,
    };
    compare(Input {
        start_ms,
        duration: 3_000_000_000 + pause,
        rows,
        counts: [200, 300],
        active: 3_000_000_000,
        controls: vec![
            control(Kind::Mark, t, Some("转身")),
            control(Kind::Pause, t, None),
            control(Kind::Resume, t + pause, None),
        ],
    })
    .await;
}

#[tokio::test]
#[ignore = "Explicit local opt-in. Requires a closed, complete dual trial, no nonempty WAL."]
async fn delivery_closed_observations() {
    let path = PathBuf::from(std::env::var_os("SMARTSOLE_CHECK_PART").unwrap());
    for suffix in ["-wal", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::metadata(name) {
            Ok(meta) => assert_eq!(meta.len(), 0),
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
        }
    }
    let mut uri = tauri::Url::from_file_path(&path).unwrap();
    uri.set_query(Some("mode=ro&immutable=1"));
    use rusqlite::OpenFlags as Flags;
    let db = rusqlite::Connection::open_with_flags(
        uri.as_str(),
        Flags::SQLITE_OPEN_URI | Flags::SQLITE_OPEN_NOFOLLOW | Flags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (start_ms,duration,counts,count):(u64,u64,[i64;2],usize)=db.query_row(
        "SELECT started_ms,duration_ns,left_count,right_count,committed FROM trial WHERE state='completed' AND left_count>0 AND right_count>0 AND ended_ms IS NOT NULL",
        [],|r|Ok((r.get::<_,i64>(0)?.try_into().unwrap(), r.get::<_,i64>(1)?.try_into().unwrap(), [r.get(2)?,r.get(3)?], r.get::<_,i64>(4)?.try_into().unwrap()))).unwrap();
    let rows = db
        .prepare("SELECT rx_ns,host_unix_ms,frame_in_chunk,raw FROM observation ORDER BY record_no")
        .unwrap()
        .query_map([], |r| {
            Ok(Observation {
                ns: r.get::<_, i64>(0)?.try_into().unwrap(),
                ms: r.get::<_, i64>(1)?.try_into().unwrap(),
                index: r.get::<_, i64>(2)?.try_into().unwrap(),
                raw: r.get(3)?,
            })
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    // Older closed trials have no timeline. Preserve recorded control boundaries
    // when present so that a pause is never replayed as a transport delay.
    let mut controls = Vec::new();
    let has_events: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='trial_event')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let active = if has_events {
        let mut stmt = db
            .prepare(
                "SELECT kind,after_record,at_ns,host_unix_ms FROM trial_event
             WHERE kind NOT IN ('start','end') ORDER BY accept_no",
            )
            .unwrap();
        let mut events = stmt.query([]).unwrap();
        while let Some(row) = events.next().unwrap() {
            let kind = match row.get::<_, String>(0).unwrap().as_str() {
                "mark" => Kind::Mark,
                "pause" => Kind::Pause,
                "resume" => Kind::Resume,
                _ => panic!("delivery comparison requires a trial without link changes"),
            };
            controls.push(Control {
                kind,
                after: row.get::<_, i64>(1).unwrap().try_into().unwrap(),
                ns: row.get::<_, i64>(2).unwrap().try_into().unwrap(),
                ms: row.get::<_, i64>(3).unwrap().try_into().unwrap(),
                note: None,
            });
        }
        db.query_row("SELECT active_ns FROM trial", [], |r| r.get::<_, i64>(0))
            .unwrap()
            .try_into()
            .unwrap()
    } else {
        duration
    };
    drop(db);
    assert_eq!(rows.len(), count);
    assert!(rows.windows(2).all(|pair| pair[0].ns <= pair[1].ns));
    compare(Input {
        start_ms,
        duration,
        rows,
        counts,
        active,
        controls,
    })
    .await;
}
