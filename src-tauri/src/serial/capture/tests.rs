use super::*;
use std::time::{Duration, UNIX_EPOCH};
use tempfile::TempDir;

const LEFT: &str = "R,0.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,7.000000,8.000000,9.000000,10.000000,11.000000,3.80\r\n";
const RIGHT: &str = "L,-1.000000,0.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,7.000000,8.000000,9.000000,10.000000,3.87\r\n";

fn source() -> Source {
    Source {
        host: Uuid::new_v4(),
        epoch: Uuid::new_v4(),
        previous_epoch: Some(Uuid::new_v4()),
        origin: Instant::now(),
        sequence: 5,
        partial: false,
        prior_conflict: None,
        actual: super::super::tests::config(),
    }
}

fn stamp(origin: Instant, ms: u64) -> Arrival {
    Arrival {
        at: origin + Duration::from_millis(ms),
        wall: UNIX_EPOCH + Duration::from_millis(ms),
    }
}

fn bytes(s: &mut Sample, rx: &mut Receiver, data: &[u8], t: Arrival) {
    let mut block = Block::default();
    rx.receive_indexed(data, t.at, t.wall, |p, end| s.classify(&mut block, p, end));
    s.accept(t, s.last_sequence + 1, data, block).unwrap();
}

fn read(dir: &TempDir, r: &Receipt) -> Vec<Value> {
    let records = std::fs::read_to_string(dir.path().join(&r.file)).unwrap();
    assert!(records.ends_with('\n'));
    records
        .lines()
        .enumerate()
        .map(|(i, row)| {
            let item: Value = serde_json::from_str(row).unwrap();
            assert_eq!(item["recordNo"], (i + 1).to_string());
            assert!(item["rxNs"].is_string() && item["unixMs"].is_string());
            item
        })
        .collect()
}

#[tokio::test]
async fn six_points_each_side_and_two_feet_share_one_unmodified_stream() {
    for mode in [Mode::Left, Mode::Right, Mode::Both] {
        let dir = tempfile::tempdir().unwrap();
        let source = source();
        let (origin, epoch, previous) =
            (source.origin, source.epoch, source.previous_epoch.unwrap());
        let mut rx = Receiver::default();
        let mut s = Sample::begin(dir.path(), source, mode, "RF-BM-2642", "", stamp(origin, 0))
            .await
            .unwrap();
        let mut data = match mode {
            Mode::Left => LEFT.repeat(15),
            Mode::Right => RIGHT.repeat(15),
            Mode::Both => format!("{RIGHT}{LEFT}{RIGHT}").repeat(5),
            Mode::Raw => unreachable!(),
        };
        assert!(data.len() > 256);
        for step in 0..=mode.steps() {
            let t = stamp(origin, u64::from(step) * 1000);
            if step > 0 {
                s.mark(s.id, step, false, t).unwrap();
            }
            assert!(!s.status(t.at).segment_ready);
            let split = 7 + step as usize;
            bytes(&mut s, &mut rx, &data.as_bytes()[..split], t);
            assert!(!s.current_ready());
            bytes(&mut s, &mut rx, &data.as_bytes()[split..], t);
            assert!(s.current_ready());
        }
        // Preserve a trailing fragment but never treat it as a full frame.
        let end = stamp(origin, u64::from(mode.steps()) * 1000 + 11);
        bytes(&mut s, &mut rx, b"L,", end);
        let receipt = s.finish(end, rx.has_partial_line(), None).await;
        assert!(receipt.verified && receipt.complete);
        assert_eq!(receipt.marks, mode.steps() + 1);
        assert_eq!(
            receipt.frames,
            match mode {
                Mode::Left => ["195", "0"],
                Mode::Right => ["0", "195"],
                Mode::Both => ["25", "50"],
                Mode::Raw => unreachable!(),
            }
        );
        let rows = read(&dir, &receipt);
        let review = crate::diagnostics::check_fixture(dir.path(), &receipt.file, true);
        assert_eq!(
            review["framesLR"],
            json!(receipt.frames.each_ref().map(|v| v.parse::<u64>().unwrap()))
        );
        assert_eq!(review["marks"], receipt.marks);
        let h = &rows[0];
        assert_eq!(h["schema"], "smartsole.serial.diagnostic.v2");
        assert_eq!(h["wireToFoot"], json!({"L":"R", "R":"L"}));
        assert_eq!(h["sideVerified"], false);
        assert!(h.get("priorConflict").is_none());
        assert_eq!(h["firmware"], "未知");
        assert_eq!(h["connectionEpoch"], epoch.to_string());
        assert_eq!(h["previousConnectionEpoch"], previous.to_string());
        assert_eq!(h["actualConfig"]["baudRate"], 512000);
        assert_eq!(h["transport"], "serial");
        assert!(h.get("address").is_none() && h.get("port").is_none());
        let marks = rows
            .iter()
            .filter(|r| r["type"] == "marker")
            .collect::<Vec<_>>();
        assert_eq!(marks.len(), mode.steps() as usize + 1);
        for (i, marker) in marks.iter().enumerate() {
            assert_eq!(marker["step"], i);
            if i == 0 {
                assert_eq!(marker["action"], "unloaded");
                continue;
            }
            assert_eq!(
                marker["action"],
                if i % 2 == 1 { "press" } else { "release" }
            );
            assert_eq!(
                marker["physicalPoint"],
                if mode == Mode::Both { 1 } else { i.div_ceil(2) }
            );
            let side = if mode == Mode::Left || (mode == Mode::Both && i <= 2) {
                "L"
            } else {
                "R"
            };
            assert_eq!(marker["tentativeSide"], side);
        }
        let mut raw = vec![];
        for (i, block) in rows.iter().filter(|r| r["type"] == "block").enumerate() {
            assert_eq!(block["streamBlock"], (6 + i).to_string());
            let code = block["hex"].as_str().unwrap();
            assert_eq!(code.len(), block["length"].as_u64().unwrap() as usize * 2);
            let start = raw.len();
            raw.extend(
                (0..code.len())
                    .step_by(2)
                    .map(|n| u8::from_str_radix(&code[n..n + 2], 16).unwrap()),
            );
            for row in block["rowEnds"].as_array().unwrap() {
                let end = start + row[0].as_u64().unwrap() as usize;
                let line = if row[1] == "L" { RIGHT } else { LEFT };
                assert_eq!(&raw[end - line.len()..end], line.as_bytes());
            }
        }
        data = data.repeat(mode.steps() as usize + 1);
        data.push_str("L,");
        assert_eq!(raw, data.as_bytes());
        assert_eq!(rows.last().unwrap()["endsMidLine"], true);
        assert_eq!(rows.last().unwrap()["complete"], true);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}

#[tokio::test]
async fn no_credit_for_a_row_started_before_sampling_or_across_a_marker() {
    let dir = tempfile::tempdir().unwrap();
    let mut source = source();
    let t = stamp(source.origin, 1);
    let mut rx = Receiver::default();
    rx.receive(b"R,", t.at, t.wall, |_| {});
    source.partial = rx.has_partial_line();
    let mut s = Sample::begin(dir.path(), source, Mode::Left, "", "", t)
        .await
        .unwrap();
    bytes(&mut s, &mut rx, &LEFT.as_bytes()[2..], t);
    assert_eq!(s.frames, [0, 0]);
    assert_eq!(s.mark(s.id, 1, false, t), Err(Fault::BadMarker));
    bytes(&mut s, &mut rx, format!("{LEFT}R,").as_bytes(), t);
    assert!(s.current_ready());
    for (id, step) in [(Uuid::new_v4(), 1), (s.id, 0), (s.id, 2), (s.id, 255)] {
        assert_eq!(s.mark(id, step, true, t), Err(Fault::BadMarker));
    }
    s.mark(s.id, 1, rx.has_partial_line(), t).unwrap();
    bytes(&mut s, &mut rx, &LEFT.as_bytes()[2..5], t);
    bytes(&mut s, &mut rx, &LEFT.as_bytes()[5..], t);
    assert!(!s.current_ready());
    assert_eq!(s.frames, [2, 0]);
    assert_eq!(s.mark(s.id, 2, false, t), Err(Fault::BadMarker));
    bytes(&mut s, &mut rx, LEFT.as_bytes(), t);
    assert!(s.current_ready());
    assert_eq!(s.mark(s.id, 1, false, t), Err(Fault::BadMarker));
    let r = s.finish(t, false, None).await;
    assert!(!r.complete && r.verified);
    let review = crate::diagnostics::check_fixture(dir.path(), &r.file, false);
    assert_eq!(review["state"], "INCOMPLETE");
    let rows = read(&dir, &r);
    assert_eq!(rows[0]["startsMidLine"], true);
    assert_eq!(rows[2]["leadingEnd"], LEFT.len() - 2);
    assert_eq!(rows[6]["firstRowAcrossMarker"], true);
    assert_eq!(
        rows.last().unwrap()["segmentFramesLR"][1],
        json!(["1", "0"])
    );
}

#[tokio::test]
async fn corruption_conflict_control_or_independent_gaps_never_certify_a_file() {
    for anomaly in [
        "bad", "other", "reply", "notice", "silent", "reverse", "lost", "overflow", "storage",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = source();
        let origin = source.origin;
        let t = stamp(origin, 10);
        let mode = if anomaly == "other" {
            Mode::Right
        } else {
            Mode::Both
        };
        let mut s = Sample::begin(dir.path(), source, mode, "", "", t)
            .await
            .unwrap();
        let mut rx = Receiver::default();
        for step in 0..=mode.steps() {
            if step > 0 {
                s.mark(s.id, step, false, t).unwrap();
            }
            bytes(&mut s, &mut rx, RIGHT.as_bytes(), t);
            if mode == Mode::Both {
                assert!(!s.current_ready());
                bytes(&mut s, &mut rx, LEFT.as_bytes(), t);
            }
            assert!(s.current_ready());
        }
        let mut end = t;
        let mut fault = None;
        match anomaly {
            "bad" => bytes(&mut s, &mut rx, b"\xFF\x00\r\n", t),
            "other" => bytes(&mut s, &mut rx, LEFT.as_bytes(), t),
            "reply" => bytes(&mut s, &mut rx, b"RATE=100\r\n", t),
            "notice" => bytes(
                &mut s,
                &mut rx,
                format!("{} CONNECTED 0\r\n", ["00"; 6].join(":")).as_bytes(),
                t,
            ),
            "silent" => {
                bytes(&mut s, &mut rx, LEFT.as_bytes(), stamp(origin, 4010));
                end = stamp(origin, 5010);
            }
            "reverse" => end = stamp(origin, 5),
            "lost" => fault = Some(Fault::Lost),
            "overflow" => fault = s.accept(t, 999, b"missing", Block::default()).err(),
            "storage" => fault = Some(Fault::Storage),
            _ => panic!(),
        }
        let r = s.finish(end, false, fault).await;
        assert!(!r.complete, "{anomaly}");
        if anomaly == "storage" {
            assert!(!r.verified && r.file.ends_with(".partial"));
            continue;
        }
        assert!(r.verified && r.file.ends_with(".incomplete.jsonl"));
        let rows = read(&dir, &r);
        let last = rows.last().unwrap();
        assert_eq!(last["complete"], false);
        if anomaly == "silent" {
            assert_eq!(last["silentIntervalsLR"], json!(["0", "1"]));
        }
        if anomaly == "bad" {
            assert_eq!(rows[rows.len() - 2]["hex"], "FF000D0A");
        }
        if anomaly == "other" {
            assert_eq!(last["sideConflict"], true);
        }
    }
}

#[tokio::test]
async fn an_opposite_prefix_already_in_flight_never_credits_the_selected_side() {
    let root = tempfile::tempdir().unwrap();
    let mut source = source();
    let t = stamp(source.origin, 50);
    let mut rx = Receiver::default();
    rx.receive(format!("{LEFT}L,").as_bytes(), t.at, t.wall, |_| {});
    source.partial = rx.has_partial_line();
    assert!(Availability::check(&rx, t.at, false).allows(Mode::Left));
    let mut s = Sample::begin(root.path(), source, Mode::Left, "", "", t)
        .await
        .unwrap();
    bytes(&mut s, &mut rx, &RIGHT.as_bytes()[2..], t);
    bytes(&mut s, &mut rx, LEFT.as_bytes(), t);
    assert_eq!(s.frames, [1, 0]);
    assert!(s.conflict);
    assert_eq!(s.mark(s.id, 1, false, t), Err(Fault::BadMarker));
    let receipt = s.finish(t, false, None).await;
    assert!(!receipt.complete && receipt.verified);
    let rows = read(&root, &receipt);
    assert_eq!(rows.last().unwrap()["sideConflict"], true);
}

#[test]
fn losing_one_foot_does_not_reclassify_a_dual_connection_as_single() {
    let mut rx = Receiver::default();
    let t = Arrival::now();
    assert!(!Availability::check(&rx, t.at, false).raw);
    rx.receive(RIGHT.as_bytes(), t.at, t.wall, |_| {});
    let later = t.at + SILENCE - Duration::from_millis(1);
    rx.receive(LEFT.as_bytes(), later, t.wall, |_| {});
    assert!(Availability::check(&rx, later, false).allows(Mode::Both));
    let state = Availability::check(&rx, t.at + SILENCE, false);
    assert!(state.raw && state.guided.is_none());
    let pending = Availability::check(&rx, later, true);
    assert!(!pending.raw && pending.guided.is_none());
    let silent = Availability::check(&rx, later + SILENCE, false);
    assert!(!silent.raw && silent.guided.is_none());
}

#[tokio::test]
async fn independent_reader_rejects_truncation_reordering_and_mislabelled_rows() {
    let root = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let source = source();
    let t = stamp(source.origin, 200);
    let mut rx = Receiver::default();
    let mut s = Sample::begin(root.path(), source, Mode::Both, "", "", t)
        .await
        .unwrap();
    for step in 0..=4 {
        if step > 0 {
            s.mark(s.id, step, false, t).unwrap();
        }
        bytes(&mut s, &mut rx, format!("{LEFT}{RIGHT}").as_bytes(), t);
    }
    let receipt = s.finish(t, false, None).await;
    let rows = read(&root, &receipt);
    assert!(receipt.complete && receipt.verified);
    for fault in [
        "truncated",
        "duplicate",
        "marker",
        "label",
        "mapping",
        "block",
        "byte",
        "time",
        "origin",
        "totals",
    ] {
        let mut records = rows.clone();
        match fault {
            "truncated" => {
                records.pop();
            }
            "duplicate" => records.insert(3, records[2].clone()),
            "marker" => records[3]["action"] = "release".into(),
            "label" => records[2]["rowEnds"][0][1] = "L".into(),
            "mapping" => records[0]["wireToFoot"] = json!({"L":"L", "R":"R"}),
            "block" => records[4]["streamBlock"] = "6".into(),
            "byte" => records[2]["hex"] = "BAD".into(),
            "time" => records[5]["rxNs"] = "0".into(),
            "origin" => records[0]["connectionEpoch"] = "private detail".into(),
            "totals" => records.last_mut().unwrap()["framesLR"][0] = "500".into(),
            _ => unreachable!(),
        }
        let body = records.iter().map(|r| format!("{r}\n")).collect::<String>();
        std::fs::write(copy.path().join(&receipt.file), body).unwrap();
        let output = crate::diagnostics::run_fixture(copy.path(), &receipt.file);
        assert_eq!(output.status.code(), Some(1), "{fault}");
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(!error.contains("private detail") && !error.contains(&receipt.file));
    }
    assert_eq!(read(&root, &receipt), rows);
}
