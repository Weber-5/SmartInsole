mod delivery;
use super::*;
use crate::{
    binding::{self, Bindings, calibration::Kind},
    serial::protocol::Receiver,
};
use serde_json::json;
use std::{path::Path, time::Duration};

fn draft() -> Draft {
    Draft {
        subject: "  0012  ".into(),
        activity: "平地步行".into(),
        number: "03".into(),
        side: Scope::R,
        raw_only: true,
        note: "  实验记录  ".into(),
        directory: Uuid::new_v4(),
        inputs: [
            None,
            Some(Pin {
                receipt: Uuid::new_v4(),
                ticket: Uuid::new_v4(),
            }),
        ],
    }
}

#[test]
fn identifiers_are_text_and_only_native_directory_tokens_are_accepted() {
    let mut d = draft();
    d.validate().unwrap();
    assert_eq!(
        (&*d.subject, &*d.number, &*d.note),
        ("0012", "03", "实验记录")
    );
    assert_eq!(increment(&d.number), "04");
    assert_eq!(increment("0099"), "0100");
    assert_eq!(increment("复测A"), "复测A-02");
    let mut forged = serde_json::json!(&d);
    forged["path"] = "D:/external".into();
    assert!(serde_json::from_value::<Draft>(forged).is_err());
    d.subject = " ".into();
    assert!(d.validate().is_err());
    d.subject = "a\nb".into();
    assert!(d.validate().is_err());
}

const RIGHT: &[u8] = b"L,-0.123456,0.000000,1.012345,-0.512345,0.345678,0.043215,0.000000,3.212345,3.223456,3.234567,3.245678,3.256789,4.49\r\n";
const LEFT: &[u8] = b"R,0.000000,0.000000,-1.000000,0.500000,-0.200000,0.300000,3.220000,3.230000,3.240000,3.250000,3.260000,3.270000,4.47\r\n";

fn feed(receiver: &mut Receiver, data: &[u8]) {
    let t = Arrival::now();
    receiver.receive(data, t.at, t.wall, |_| {});
}

async fn verified(root: &Path, ble: bool, side: Side) -> (Receiver, Bindings, Source) {
    let registry = Bindings::new(root.join("diagnostics"), Uuid::new_v4());
    let mut receiver = if ble {
        Receiver::ble()
    } else {
        Receiver::default()
    };
    let source = if ble {
        Source::Ble {
            connection_epoch: Uuid::new_v4(),
            source_id: Uuid::new_v4(),
            subscription_id: Uuid::new_v4(),
        }
    } else {
        Source::Serial {
            connection_epoch: Uuid::new_v4(),
        }
    };
    confirm(&mut receiver, &registry, source, side).await;
    (receiver, registry, source)
}

async fn confirm(receiver: &mut Receiver, registry: &Bindings, source: Source, side: Side) {
    let wire = if side == Side::L { 'R' } else { 'L' };
    let mut actions = vec![binding::Action::Begin];
    actions.extend(
        (1..=6)
            .rev()
            .map(|channel| binding::Action::Point { channel }),
    );
    actions.push(binding::Action::Confirm);
    for action in actions {
        let v = if matches!(action, binding::Action::Point { .. }) {
            1
        } else {
            3
        };
        feed(
            receiver,
            format!("{wire},0.000000,0.000000,1.000000,0.000000,0.000000,0.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,4.49\r\n").as_bytes(),
        );
        let t = Arrival::now();
        let request = binding::Request {
            side,
            ticket: receiver.snapshot(t.at).sides[side.index()].check.ticket,
            action,
        };
        receiver.verify(registry, source, request, t).await.unwrap();
    }
}

pub(super) async fn ready(root: &Path, ble: bool) -> (Receiver, Arc<Recorder>, Recording) {
    let (mut receiver, registry, source) = verified(root, ble, Side::R).await;
    feed(&mut receiver, RIGHT);
    let view = receiver.snapshot(Instant::now());
    let device = Device::from_reading(&view.sides[1], source, json!({"port":"unit"})).unwrap();
    let mut d = draft();
    d.inputs = [None, Some(device.pin())];
    d.validate().unwrap();
    let record = Recording {
        root: root.to_owned(),
        directory: root.join("trials"),
        id: Uuid::new_v4(),
        draft: d,
        devices: [None, Some(device)],
        host: registry.host,
        options: Default::default(),
        start: Arrival::now(),
    };
    (receiver, registry.trials, record)
}

async fn wait_for(recorder: &Recorder, phase: Phase) -> Progress {
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        let p = recorder.feed.latest.borrow().clone().unwrap();
        if p.phase == phase {
            return p;
        }
        assert!(
            Instant::now() < until
                && !matches!(
                    p.phase,
                    Phase::Failed | Phase::Incomplete | Phase::Completed
                ),
            "expected {:?}, got {:?} {:?}",
            phase,
            p.phase,
            p.message
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn selected_foot_only_round_trips_raw_rows_same_time_and_first_commit_boundary() {
    for ble in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (mut rx, recorder, r) = ready(root, ble).await;
        let id = r.id;
        let selected = r.draft.clone();
        assert!(storage::preflight(root, &r.directory, &selected).is_ok());
        assert!(!root.join("catalog.sqlite").exists() && !r.directory.exists());
        feed(&mut rx, &RIGHT[..5]);
        feed(&mut rx, &RIGHT[5..10]);
        let request = Uuid::new_v4();
        recorder.start(request, r).unwrap();
        assert!(!recorder.begin_close());
        feed(&mut rx, &RIGHT[10..]);
        if !ble {
            feed(&mut rx, b"R,0.000000,0.000000,1.000000,0.000000,0.000000,0.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,4.50\r\n");
        }
        assert_eq!(
            recorder.feed.latest.borrow().as_ref().unwrap().phase,
            Phase::Starting
        );
        assert!(!root.join("catalog.sqlite").exists());
        feed(&mut rx, &RIGHT.repeat(2));
        let p = wait_for(&recorder, Phase::Recording).await;
        assert!(p.committed > 0 && p.committed <= 2);
        feed(&mut rx, &RIGHT.repeat(55));
        assert!(recorder.stop(Uuid::new_v4()).is_err());
        recorder.stop(id).unwrap();
        recorder.stop(id).unwrap();
        feed(&mut rx, RIGHT);
        let p = wait_for(&recorder, Phase::Completed).await;
        assert_eq!((p.committed, p.accepted), (57, 57));
        assert!(recorder.begin_close());
        drop(recorder);
        drop(rx);
        assert_eq!(
            storage::recent(root).unwrap(),
            Some((id, root.join("trials")))
        );
        let result = storage::review(root, id, 1).unwrap();
        let meta = &result["snapshot"];
        assert_eq!(meta["subject"], "0012");
        assert_eq!(meta["number"], "03");
        assert_eq!(meta["note"], "实验记录");
        assert_eq!(
            meta["devices"][1]["source"]["transport"],
            if ble { "BLE" } else { "serial" }
        );
        assert_eq!(
            meta["devices"][1]["binding"],
            selected.inputs[1].unwrap().receipt.to_string()
        );
        assert_eq!(meta["devices"][1]["wireLabel"], "L");
        assert_eq!(result["count"], 57);
        assert_eq!(result["state"], "completed");
        let rows = result["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0]["rxNs"], rows[1]["rxNs"]);
        assert_eq!(rows[0]["frameInChunk"], 1);
        assert_eq!(rows[1]["frameInChunk"], 2);
        assert_eq!(rows[2]["frameInChunk"], 1);
        for (n, row) in rows.iter().enumerate() {
            assert_eq!(row["side"], "R");
            assert_eq!(row["recordNo"], n as u64 + 1);
            assert!(row["deviceTick"].is_null() && row["deviceSeq"].is_null());
            assert_eq!(row["raw"].as_str().unwrap().as_bytes(), RIGHT);
            assert_eq!(
                row["fsrV"],
                json!([0., 3.212345, 3.223456, 3.234567, 3.245678, 3.256789])
            );
            assert_eq!(row["accelerationG"], json!([-0.123456, 0., 1.012345]));
            assert_eq!(row["gyroDps"], json!([-0.512345, 0.345678, 0.043215]));
        }
        let end = storage::review(root, id, 51).unwrap();
        assert_eq!(end["rows"][6]["recordNo"], 57);
        assert_eq!(
            storage::preflight(root, &root.join("trials"), &selected),
            Err(DUPLICATE)
        );
        assert_eq!(storage::next_number(root, &selected).unwrap(), "04");
    }
}

async fn serial_pair(root: &Path) -> (Receiver, Bindings, Source, Recording) {
    let (mut rx, registry, source) = verified(root, false, Side::R).await;
    confirm(&mut rx, &registry, source, Side::L).await;
    feed(&mut rx, &[LEFT, RIGHT].concat());
    let view = rx.snapshot(Instant::now());
    assert!(view.dual_ready);
    let devices = std::array::from_fn(|i| {
        Device::from_reading(&view.sides[i], source, json!({"port":"test"}))
    });
    let mut d = draft();
    d.side = Scope::Both;
    d.inputs = devices.each_ref().map(|v| v.as_ref().map(Device::pin));
    d.validate().unwrap();
    let record = Recording {
        root: root.to_owned(),
        directory: root.join("trials"),
        id: Uuid::new_v4(),
        draft: d,
        devices,
        host: registry.host,
        options: Default::default(),
        start: Arrival::now(),
    };
    (rx, registry, source, record)
}

#[tokio::test]
async fn two_serial_feet_keep_every_unequal_rate_observation_and_shared_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, _, record) = serial_pair(dir.path()).await;
    let recorder = &registry.trials;
    let d = &record.draft;
    let check = |d: &Draft| {
        recorder
            .state
            .lock()
            .unwrap()
            .ready(d, &record.devices, Instant::now())
    };
    let mut invalid = d.clone();
    invalid.inputs[0] = None;
    assert!(check(&invalid).is_err());
    invalid.inputs[0] = invalid.inputs[1];
    assert!(check(&invalid).is_err());
    check(d).unwrap();
    let id = record.id;
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, RIGHT);
    let until = Instant::now() + Duration::from_secs(5);
    while recorder.feed.latest.borrow().as_ref().unwrap().committed == 0 {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        recorder.feed.latest.borrow().as_ref().unwrap().phase,
        Phase::Starting
    );
    for _ in 0..60 {
        feed(&mut rx, &[LEFT, RIGHT, RIGHT].concat());
    }
    wait_for(recorder, Phase::Recording).await;
    let traces = recorder.traces(0);
    let cursor = traces["cursor"].as_u64().unwrap();
    let seen_left = traces["feet"][0]["rows"].as_array().unwrap();
    let seen_right = traces["feet"][1]["rows"].as_array().unwrap();
    assert_eq!((seen_left.len(), seen_right.len()), (61, 122));
    assert_eq!(seen_left[1]["ms"], seen_right[2]["ms"]);
    assert_eq!(seen_right[2]["ms"], seen_right[3]["ms"]);
    assert_eq!(recorder.traces(cursor)["feet"][0]["rows"], json!([]));
    assert_eq!(recorder.traces(0)["feet"], traces["feet"]);
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Completed).await;
    assert_eq!(p.side_counts, [60, 121]);
    assert_eq!(p.written_counts, p.side_counts);
    assert_eq!(p.committed, 181);
    let mut seen = [0i64; 2];
    let mut first_time = Value::Null;
    for first in [1, 51, 101, 151] {
        let page = storage::review(dir.path(), id, first).unwrap();
        assert_eq!(page["counts"], json!([60, 121]));
        assert_eq!(page["snapshot"]["side"], "both");
        for row in page["rows"].as_array().unwrap() {
            let n = row["recordNo"].as_i64().unwrap();
            let left = n % 3 == 2;
            let i = usize::from(!left);
            seen[i] += 1;
            assert_eq!(row["sideNo"], seen[i]);
            assert_eq!(row["side"], if left { "L" } else { "R" });
            assert_eq!(
                row["raw"].as_str().unwrap().as_bytes(),
                if left { LEFT } else { RIGHT }
            );
            if n == 1 {
                continue;
            }
            if left {
                first_time = row["rxNs"].clone();
            }
            assert_eq!(row["rxNs"], first_time);
            assert_eq!(row["frameInChunk"], (n - 2) % 3 + 1);
            assert!(row["deviceTick"].is_null() && row["deviceSeq"].is_null());
        }
    }
    assert_eq!(seen, [60, 121]);
    // A swapped label must not survive integrity checks even if counts still match.
    let db = rusqlite::Connection::open(p.path.unwrap().join("part-000001.sqlite")).unwrap();
    db.execute("UPDATE observation SET raw=?1 WHERE record_no=52", [LEFT])
        .unwrap();
    assert!(storage::review(dir.path(), id, 1).is_err());
    assert!(storage::review(dir.path(), id, 51).is_err());
}

#[tokio::test]
async fn dual_stop_before_second_first_frame_never_reports_a_complete_pair() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, source, record) = serial_pair(dir.path()).await;
    let id = record.id;
    let recorder = &registry.trials;
    let mut uncalibrated = record.draft.clone();
    uncalibrated.raw_only = false;
    assert!(
        recorder
            .state
            .lock()
            .unwrap()
            .ready(&uncalibrated, &record.devices, Instant::now())
            .is_err()
    );
    assert!(
        recorder
            .state
            .lock()
            .unwrap()
            .ready(&record.draft, &record.devices, Instant::now() + SILENCE)
            .is_err()
    );
    let left = record.draft.inputs[0].unwrap();
    recorder.start(Uuid::new_v4(), record).unwrap();
    let change = binding::Request {
        side: Side::L,
        ticket: left.ticket,
        action: binding::Action::SetLayout {
            layout: Some(binding::Layout::Sole273),
        },
    };
    assert_eq!(
        rx.verify(&registry, source, change, Arrival::now()).await,
        Err(BUSY)
    );
    feed(&mut rx, &RIGHT.repeat(2));
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Incomplete).await;
    assert_eq!(p.written_counts, [0, 2]);
    let result = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(result["counts"], json!([0, 2]));
    assert_eq!(result["state"], "incomplete");
    assert!(result["snapshot"]["devices"][0]["layout"].is_null());
    assert_eq!(
        result["snapshot"]["devices"][0]["drawingLayout"]["id"],
        "sole273-v1"
    );
}

#[tokio::test]
async fn serial_silence_and_reverification_alone_cannot_resume_the_interrupted_side() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, source, record) = serial_pair(dir.path()).await;
    let recorder = &registry.trials;
    let id = record.id;
    let original = record.devices[1].as_ref().unwrap().binding;
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, &[LEFT, RIGHT].concat());
    wait_for(recorder, Phase::Recording).await;
    // Exercise the writer's silence timer even without a UI snapshot.
    let until = Instant::now() + SILENCE + Duration::from_secs(2);
    let mut n = 1;
    while !recorder.feed.latest.borrow().as_ref().unwrap().lost[1] {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(250)).await;
        feed(&mut rx, LEFT);
        n += 1;
    }
    let view = rx.snapshot(Instant::now());
    assert!(!view.sides[1].check.verified);
    assert!(view.sides[0].check.verified);
    confirm(&mut rx, &registry, source, Side::R).await;
    feed(&mut rx, &[RIGHT, LEFT, RIGHT].concat());
    assert_ne!(
        rx.snapshot(Instant::now()).sides[1].check.receipt,
        Some(original)
    );
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Incomplete).await;
    assert_eq!(p.lost, [false, true]);
    assert_eq!(p.written_counts, [n + 1, 1]);
    let page = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(page["snapshot"]["devices"][1]["binding"], json!(original));
    assert_eq!(page["counts"], json!([n + 1, 1]));
}

#[tokio::test]
async fn preview_reads_and_hiding_preserve_independent_pressure_sequences() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, _, record) = serial_pair(dir.path()).await;
    let recorder = &registry.trials;
    let id = record.id;
    recorder.start(Uuid::new_v4(), record).unwrap();
    let mut cursor = recorder.traces(0)["cursor"].as_u64().unwrap();
    let mut expected = Vec::new();
    for n in 0..150 {
        let right = format!(
            "L,0.000000,0.000000,1.000000,1.000000,0.000000,0.000000,3.000000,3.000000,3.000000,3.000000,3.000000,2.{n:03}000,4.50\r\n"
        );
        let left = format!(
            "R,0.000000,0.000000,-1.000000,0.000000,0.000000,1.000000,3.000000,3.000000,3.000000,3.000000,3.000000,1.{n:03}000,4.40\r\n"
        );
        feed(&mut rx, right.as_bytes());
        expected.push(right);
        if n % 3 == 0 {
            feed(&mut rx, left.as_bytes());
            expected.push(left);
        }
        if n == 5 || n == 149 {
            let trace = recorder.traces(cursor);
            assert_eq!(
                trace["feet"][0]["rows"].as_array().unwrap().len(),
                if n == 5 { 2 } else { 48 }
            );
            assert_eq!(
                trace["feet"][1]["rows"].as_array().unwrap().len(),
                if n == 5 { 6 } else { 144 }
            );
            cursor = trace["cursor"].as_u64().unwrap();
            assert_eq!(recorder.traces(cursor)["feet"][1]["rows"], json!([]));
        }
    }
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Completed).await;
    assert_eq!(p.written_counts, [50, 150]);
    for first in [1, 51, 101, 151] {
        let page = storage::review(dir.path(), id, first).unwrap();
        for row in page["rows"].as_array().unwrap() {
            let original = &expected[row["recordNo"].as_u64().unwrap() as usize - 1];
            assert_eq!(row["raw"].as_str().unwrap(), original);
            let v = original.split(',').nth(12).unwrap().parse::<f64>().unwrap();
            assert_eq!(row["fsrV"][5], v);
        }
    }
}

#[tokio::test]
async fn two_ble_clocks_are_independent_and_losing_one_keeps_the_other_writing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut left, registry, a) = verified(dir.path(), true, Side::L).await;
    let mut right = Receiver::ble();
    let b = Source::Ble {
        connection_epoch: Uuid::new_v4(),
        subscription_id: Uuid::new_v4(),
        source_id: Uuid::new_v4(),
    };
    confirm(&mut right, &registry, b, Side::R).await;
    feed(&mut left, LEFT);
    feed(&mut right, RIGHT);
    let now = Instant::now();
    let mut devices = [
        Device::from_reading(&left.snapshot(now).sides[0], a, json!({})),
        Device::from_reading(&right.snapshot(now).sides[1], b, json!({})),
    ];
    let mut d = draft();
    d.side = Scope::Both;
    d.inputs = devices.each_ref().map(|v| v.as_ref().map(Device::pin));
    let recorder = &registry.trials;
    devices[1].as_mut().unwrap().source = a;
    assert!(
        recorder
            .state
            .lock()
            .unwrap()
            .ready(&d, &devices, Instant::now())
            .is_err()
    );
    devices[1].as_mut().unwrap().source = b;
    let id = Uuid::new_v4();
    recorder
        .start(
            Uuid::new_v4(),
            Recording {
                root: dir.path().to_owned(),
                directory: dir.path().join("trials"),
                id,
                draft: d,
                devices,
                host: registry.host,
                options: Default::default(),
                start: Arrival::now(),
            },
        )
        .unwrap();
    let earlier = Arrival::now();
    tokio::time::sleep(Duration::from_millis(3)).await;
    feed(&mut left, LEFT);
    right.receive(RIGHT, earlier.at, earlier.wall, |_| {});
    wait_for(recorder, Phase::Recording).await;
    drop(right);
    assert!(recorder.busy());
    assert!(recorder.traces(0)["feet"][1].is_null());
    feed(&mut left, &LEFT.repeat(10));
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Incomplete).await;
    assert_eq!(p.lost, [false, true]);
    assert_eq!(p.written_counts, [11, 1]);
    let result = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(result["state"], "incomplete");
    assert_eq!(result["counts"], json!([11, 1]));
    let row = |i: usize| {
        result["rows"][i]["rxNs"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap()
    };
    assert!(row(1) < row(0));
    assert_eq!(result["rows"][2]["side"], "L");
}

#[tokio::test]
async fn confirmed_layout_only_follows_the_verified_foot_until_reset() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, source) = verified(dir.path(), false, Side::L).await;
    feed(&mut rx, LEFT);
    let before = rx.snapshot(Instant::now()).sides[0].check.clone();
    assert_eq!(json!(before.layout), "sole273-v1-drawing");
    let layout = binding::Layout::Sole273;
    let select = binding::Request {
        side: Side::L,
        ticket: before.ticket,
        action: binding::Action::SetLayout {
            layout: Some(layout),
        },
    };
    rx.verify(&registry, source, select, Arrival::now())
        .await
        .unwrap();
    assert!(registry.trials.traces(0)["feet"][0].is_null());
    feed(&mut rx, LEFT);
    let view = rx.snapshot(Instant::now());
    let check = &view.sides[0].check;
    assert_ne!(before.ticket, check.ticket);
    assert_eq!(check.layout, Some(layout));
    assert!(view.sides[1].check.layout.is_none());
    assert!(
        json!(Device::from_reading(&view.sides[0], source, json!({})))["drawingLayout"].is_null()
    );
    let snapshot = Device::from_reading(&view.sides[0], source, json!({}))
        .unwrap()
        .layout
        .unwrap();
    assert_eq!(snapshot["id"], json!(layout));
    assert_eq!(snapshot["lengthMm"], 273);
    assert_eq!(snapshot["pointsMm"]["L"].as_array().unwrap().len(), 6);
    let reset = binding::Request {
        side: Side::L,
        ticket: check.ticket,
        action: binding::Action::Reset,
    };
    rx.verify(&registry, source, reset, Arrival::now())
        .await
        .unwrap();
    assert!(rx.snapshot(Instant::now()).sides[0].check.layout.is_none());
    assert!(registry.trials.traces(0)["feet"][0].is_null());
    confirm(&mut rx, &registry, source, Side::L).await;
    assert_eq!(
        json!(rx.snapshot(Instant::now()).sides[0].check.layout),
        "sole273-v1-drawing"
    );
}

#[tokio::test]
async fn temporary_drawing_and_channels_only_are_separate_from_physical_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, source, mut record) = serial_pair(dir.path()).await;
    for device in record.devices.iter().flatten() {
        let d = json!(device);
        assert!(d["layout"].is_null());
        assert_eq!(d["drawingLayout"]["lengthMm"], 273);
        assert_eq!(d["drawingLayout"]["widthMm"], 95.5);
    }
    let previous = record.draft.inputs[0].unwrap();
    let skip = binding::Request {
        side: Side::L,
        ticket: previous.ticket,
        action: binding::Action::SetLayout { layout: None },
    };
    rx.verify(&registry, source, skip, Arrival::now())
        .await
        .unwrap();
    feed(&mut rx, LEFT);
    let view = rx.snapshot(Instant::now());
    assert!(view.sides[0].check.layout.is_none());
    assert_eq!(json!(view.sides[1].check.layout), "sole273-v1-drawing");
    let recorder = &registry.trials;
    assert!(
        recorder
            .state
            .lock()
            .unwrap()
            .ready(&record.draft, &record.devices, Instant::now())
            .is_err()
    );
    let left = Device::from_reading(&view.sides[0], source, json!({})).unwrap();
    assert_ne!(left.pin(), previous);
    let ticket = left.ticket;
    record.draft.inputs[0] = Some(left.pin());
    record.devices[0] = Some(left);
    let id = record.id;
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, &[LEFT, RIGHT].concat());
    recorder.stop(id).unwrap();
    wait_for(recorder, Phase::Completed).await;
    let restore: binding::Request = serde_json::from_value(json!({
        "side":"L","ticket":ticket,"action":{"type":"setLayout","layout":"sole273-v1-drawing"}
    }))
    .unwrap();
    rx.verify(&registry, source, restore, Arrival::now())
        .await
        .unwrap();
    assert_eq!(
        json!(rx.snapshot(Instant::now()).sides[0].check.layout),
        "sole273-v1-drawing"
    );
    let page = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(page["counts"], json!([1, 1]));
    let devices = &page["snapshot"]["devices"];
    assert!(devices[0]["layout"].is_null() && devices[1]["layout"].is_null());
    assert!(devices[0]["drawingLayout"].is_null());
    assert_eq!(devices[1]["drawingLayout"]["id"], "sole273-v1");
    assert_eq!(page["rows"][0]["raw"].as_str().unwrap().as_bytes(), LEFT);
    assert_eq!(page["rows"][1]["raw"].as_str().unwrap().as_bytes(), RIGHT);
}

#[tokio::test]
async fn both_references_are_pinned_but_left_foot_observations_remain_original() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut rx, registry, source) = verified(root, false, Side::L).await;
    for kind in [Kind::Pressure, Kind::Imu] {
        feed(&mut rx, LEFT);
        let t = Arrival::now();
        let request = binding::Request {
            side: Side::L,
            ticket: rx.snapshot(t.at).sides[0].check.ticket,
            action: binding::Action::Calibrate { kind },
        };
        rx.verify(&registry, source, request, t).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            tokio::time::sleep(Duration::from_millis(65)).await;
            feed(&mut rx, LEFT);
            let profile = &rx.snapshot(Instant::now()).sides[0].check.calibration;
            let status = match kind {
                Kind::Pressure => &profile.pressure,
                Kind::Imu => &profile.imu,
            };
            if matches!(status, Status::Ready { .. }) {
                break;
            }
            assert!(
                Instant::now() < deadline && !matches!(status, Status::Failed { .. }),
                "{status:?}"
            );
        }
    }
    let view = rx.snapshot(Instant::now());
    let device = Device::from_reading(&view.sides[0], source, json!({"port":"unit"})).unwrap();
    let mut d = draft();
    d.side = Scope::L;
    d.raw_only = false;
    d.inputs = [Some(device.pin()), None];
    d.validate().unwrap();
    let id = Uuid::new_v4();
    let recorder = &registry.trials;
    recorder
        .start(
            Uuid::new_v4(),
            Recording {
                root: root.to_owned(),
                directory: root.join("trials"),
                id,
                draft: d,
                devices: [Some(device), None],
                host: registry.host,
                options: Default::default(),
                start: Arrival::now(),
            },
        )
        .unwrap();
    let reset = binding::Request {
        side: Side::L,
        ticket: view.sides[0].check.ticket,
        action: binding::Action::InvalidateCalibration,
    };
    assert_eq!(
        rx.verify(&registry, source, reset, Arrival::now()).await,
        Err(BUSY)
    );
    feed(&mut rx, RIGHT);
    feed(&mut rx, LEFT);
    wait_for(recorder, Phase::Recording).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    recorder.stop(id).unwrap();
    let saved = wait_for(recorder, Phase::Completed).await;
    drop(rx);
    let page = storage::review(root, id, 1).unwrap();
    let meta = &page["snapshot"];
    assert_eq!(meta["devices"][0]["wireLabel"], "R");
    assert_eq!(meta["side"], "L");
    assert_eq!(meta["rawOnly"], false);
    for key in ["pressure", "imu"] {
        let reference = &meta["devices"][0]["calibration"][key];
        let version = reference["id"].as_str().unwrap();
        let file = registry.directory.join(format!("T07-{version}.json"));
        let original: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(original["binding"], meta["devices"][0]["binding"]);
        assert_eq!(original["reference"], *reference);
    }
    assert_eq!(page["count"], 1);
    let row = &page["rows"][0];
    assert_eq!(row["side"], "L");
    assert_eq!(row["raw"].as_str().unwrap().as_bytes(), LEFT);
    assert_eq!(row["fsrV"], json!([3.22, 3.23, 3.24, 3.25, 3.26, 3.27]));
    assert_eq!(row["gyroDps"], json!([0.5, -0.2, 0.3]));
    assert_eq!(page["durationMs"], saved.elapsed_ms);
}

#[tokio::test]
async fn stale_preflight_raw_consent_cancellation_and_double_start_do_not_leave_empty_records() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (rx, recorder, record) = ready(root, false).await;
    let id = record.id;
    let copy = || Recording {
        root: root.to_owned(),
        directory: record.directory.clone(),
        id: Uuid::new_v4(),
        host: record.host,
        options: Default::default(),
        draft: record.draft.clone(),
        devices: record.devices.clone(),
        start: Arrival::now(),
    };
    let mut uncalibrated = copy();
    uncalibrated.draft.raw_only = false;
    assert!(recorder.start(Uuid::new_v4(), uncalibrated).is_err());
    let mut stale = copy();
    stale.draft.inputs[1].as_mut().unwrap().ticket = Uuid::new_v4();
    assert!(recorder.start(Uuid::new_v4(), stale).is_err());
    let mut stale = copy();
    stale.draft.side = Scope::L;
    assert!(recorder.start(Uuid::new_v4(), stale).is_err());
    let request = Uuid::new_v4();
    let again = copy();
    let concurrent = copy();
    assert_eq!(recorder.start(request, record), Ok(id));
    assert_eq!(recorder.start(request, again), Ok(id));
    assert_eq!(recorder.start(Uuid::new_v4(), concurrent), Err(BUSY));
    assert!(!recorder.begin_close());
    recorder.stop(id).unwrap();
    let result = wait_for(&recorder, Phase::Failed).await;
    assert_eq!(result.message, Some(EMPTY));
    assert!(!root.join("catalog.sqlite").exists() && !root.join("trials").exists());
    assert!(storage::recent(root).unwrap().is_none());
    assert_eq!(
        storage::preflight(root, &root.join("diagnostics").join("missing"), &draft()),
        Err(LOCATION)
    );
    drop(rx);
}

#[tokio::test]
async fn dropped_source_keeps_committed_data_incomplete_and_rejects_old_callbacks() {
    for ble in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (mut rx, recorder, r) = ready(root, ble).await;
        let id = r.id;
        recorder.start(Uuid::new_v4(), r).unwrap();
        feed(&mut rx, RIGHT);
        wait_for(&recorder, Phase::Recording).await;
        feed(&mut rx, b",0,0,1,0,0,0,3,3,3,3,3,3,4.49\r\n");
        feed(&mut rx, RIGHT);
        let interrupted = wait_for(&recorder, Phase::Interrupted).await;
        assert_eq!(interrupted.committed, 1);
        recorder.stop(id).unwrap();
        let p = wait_for(&recorder, Phase::Incomplete).await;
        assert_eq!(p.message, Some(LOSS));
        assert_eq!(p.committed, 1);
        let page = storage::review(root, id, 1).unwrap();
        assert_eq!(page["state"], "incomplete");
        assert_eq!(page["count"], 1);
        assert_eq!(page["durationMs"], p.elapsed_ms);
        assert_eq!(page["reason"], LOSS);
        assert!(storage::review(root, id, 0).is_err());
        assert!(storage::review(root, Uuid::new_v4(), 1).is_err());
    }
}

#[tokio::test]
async fn repeat_uses_the_original_folder_and_skips_numbers_already_used_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = root.join("试次目录");
    std::fs::create_dir(&original).unwrap();
    let mut first = None;
    for number in ["03", "04"] {
        let (mut rx, recorder, mut record) = ready(root, false).await;
        let id = record.id;
        record.draft.number = number.into();
        if number == "03" {
            first = Some(id);
            record.directory = original.clone();
        }
        recorder.start(Uuid::new_v4(), record).unwrap();
        feed(&mut rx, RIGHT);
        recorder.stop(id).unwrap();
        wait_for(&recorder, Phase::Completed).await;
    }
    assert_eq!(
        storage::repeat(root, first.unwrap()).unwrap(),
        (original, "05".to_owned())
    );
}

#[tokio::test]
async fn review_rejects_a_wrong_foot_beyond_the_first_page_or_changed_row_count() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, recorder, record) = ready(dir.path(), false).await;
    let id = record.id;
    let path = record.path().join("part-000001.sqlite");
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, &RIGHT.repeat(51));
    recorder.stop(id).unwrap();
    let p = wait_for(&recorder, Phase::Completed).await;
    assert_eq!(p.committed, 51);
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute("UPDATE observation SET side='L' WHERE record_no=51", [])
        .unwrap();
    assert!(storage::review(dir.path(), id, 1).is_err());
    db.execute("DELETE FROM observation WHERE record_no=51", [])
        .unwrap();
    assert!(storage::review(dir.path(), id, 1).is_err());
}

#[tokio::test]
async fn write_failure_after_preflight_never_publishes_a_successful_trial() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, recorder, r) = ready(dir.path(), false).await;
    storage::preflight(dir.path(), &r.directory, &r.draft).unwrap();
    std::fs::write(&r.directory, b"not a directory").unwrap();
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, RIGHT);
    let p = wait_for(&recorder, Phase::Failed).await;
    assert_eq!(p.committed, 0);
    assert_eq!(
        std::fs::read(dir.path().join("trials")).unwrap(),
        b"not a directory"
    );
    assert!(storage::recent(dir.path()).unwrap().is_none());
}

#[tokio::test]
async fn pause_previews_only_and_resume_rejects_split_rows_on_serial_and_ble() {
    use super::Kind;
    for ble in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (mut rx, recorder, r) = ready(root, ble).await;
        let id = r.id;
        recorder.start(Uuid::new_v4(), r).unwrap();
        assert!(recorder.control(id, Uuid::new_v4(), Kind::Pause).is_err());
        feed(&mut rx, RIGHT);
        wait_for(&recorder, Phase::Recording).await;
        feed(&mut rx, &RIGHT.repeat(2));
        let marker = Uuid::new_v4();
        recorder.control(id, marker, Kind::Mark).unwrap();
        recorder.control(id, marker, Kind::Mark).unwrap();
        feed(&mut rx, &RIGHT[..20]);
        recorder.control(id, Uuid::new_v4(), Kind::Pause).unwrap();
        let paused = wait_for(&recorder, Phase::Paused).await;
        assert_eq!(
            (paused.accepted, paused.committed, paused.mark_count),
            (3, 3, 1)
        );
        assert!(recorder.control(id, Uuid::new_v4(), Kind::Mark).is_err());
        let cursor = recorder.traces(0)["cursor"].as_u64().unwrap();
        feed(&mut rx, &RIGHT[20..]);
        feed(&mut rx, &RIGHT.repeat(12));
        let preview = recorder.traces(cursor);
        assert_eq!(preview["feet"][1]["rows"].as_array().unwrap().len(), 13);
        recorder
            .annotate(root, id, marker, Uuid::new_v4(), "转身".into())
            .unwrap();
        let first = storage::events(root, id).unwrap();
        assert_eq!(first[1]["note"], "转身");
        tokio::time::sleep(Duration::from_millis(240)).await;
        let tick = wait_for(&recorder, Phase::Paused).await;
        assert_eq!(tick.active_ms, paused.active_ms);
        assert!(tick.elapsed_ms > paused.elapsed_ms);
        assert_eq!(tick.accepted, 3);
        feed(&mut rx, &RIGHT[..31]);
        recorder.control(id, Uuid::new_v4(), Kind::Resume).unwrap();
        wait_for(&recorder, Phase::Recording).await;
        feed(&mut rx, &RIGHT[31..]);
        feed(&mut rx, RIGHT);
        recorder.stop(id).unwrap();
        let summary = wait_for(&recorder, Phase::Completed).await;
        assert_eq!(summary.boundary_drops, [0, 2]);
        assert_eq!(summary.committed, 4);
        assert!(summary.elapsed_ms >= summary.active_ms + 200);
        let page = storage::review(root, id, 1).unwrap();
        assert_eq!(page["rows"][1]["rxNs"], page["rows"][2]["rxNs"]);
        assert_eq!(page["rows"][3]["segment"], 2);
        assert_eq!(page["rows"][3]["acceptNo"], 8);
        assert_eq!(page["activeMs"], summary.active_ms);
        let events = page["events"].as_array().unwrap();
        assert_eq!(
            events
                .iter()
                .map(|e| e["kind"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["start", "mark", "pause", "resume", "end"]
        );
        assert_eq!(events[1]["acceptNo"], 5);
        assert_eq!(events[1]["atNs"], first[1]["atNs"]);
        assert_eq!(events[2]["afterRecord"], 3);
        assert_eq!(events[3]["afterRecord"], 3);
        assert_eq!(events[4]["acceptNo"], 9);
        assert_eq!(events[4]["boundaryDrops"], json!([0, 2]));
        let ns = |v: &Value| v.as_str().unwrap().parse::<i64>().unwrap();
        assert!(ns(&page["rows"][2]["rxNs"]) <= ns(&events[2]["atNs"]));
        assert!(ns(&page["rows"][3]["rxNs"]) >= ns(&events[3]["atNs"]));
        assert_eq!(
            (ns(&events[4]["atNs"]) - ns(&events[3]["atNs"]) + ns(&events[2]["atNs"])) / 1_000_000,
            summary.active_ms as i64
        );
        assert!(
            recorder
                .annotate(root, id, Uuid::new_v4(), Uuid::new_v4(), "错误".into())
                .is_err()
        );
        let revision = Uuid::new_v4();
        for _ in 0..2 {
            recorder
                .annotate(root, id, marker, revision, "  左转  ".into())
                .unwrap();
        }
        let after = storage::review(root, id, 1).unwrap();
        assert_eq!(after["events"][1]["note"], "左转");
        assert_eq!(after["events"][1]["atNs"], first[1]["atNs"]);
        assert_eq!(after["rows"], page["rows"]);
        let db = rusqlite::Connection::open(
            root.join("trials")
                .join(id.to_string())
                .join("part-000001.sqlite"),
        )
        .unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM marker_note", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
    }
}

#[tokio::test]
async fn close_while_paused_can_cancel_or_finish_exactly_once() {
    use super::Kind;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut rx, recorder, r) = ready(root, false).await;
    let id = r.id;
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, RIGHT);
    wait_for(&recorder, Phase::Recording).await;
    assert!(!recorder.begin_close());
    assert!(recorder.keep_open(Uuid::new_v4()).is_err());
    recorder.keep_open(id).unwrap();
    assert!(!wait_for(&recorder, Phase::Recording).await.close_blocked);
    feed(&mut rx, RIGHT);
    recorder.control(id, Uuid::new_v4(), Kind::Pause).unwrap();
    let paused = wait_for(&recorder, Phase::Paused).await;
    assert!(!recorder.begin_close());
    assert!(wait_for(&recorder, Phase::Paused).await.close_blocked);
    recorder.keep_open(id).unwrap();
    feed(&mut rx, &RIGHT.repeat(3));
    assert!(!recorder.begin_close());
    recorder.finish_for_close(id).await.unwrap();
    recorder.stop(id).unwrap();
    let done = wait_for(&recorder, Phase::Completed).await;
    assert_eq!(done.active_ms, paused.active_ms);
    assert_eq!(done.committed, 2);
    assert!(recorder.begin_close());
    let page = storage::review(root, id, 1).unwrap();
    assert_eq!(page["events"].as_array().unwrap().len(), 3);
    assert_eq!(page["events"][2]["kind"], "end");
    assert_eq!(page["events"][2]["afterRecord"], 2);
    assert_eq!(page["activeMs"], paused.active_ms);
    assert_eq!(storage::recent(root).unwrap().unwrap().0, id);
}

#[test]
fn ninety_seconds_subtracts_unions_not_double_counted_gaps() {
    use super::continuity::Coverage;
    let mut c = Coverage::default();
    c.pause(10).unwrap();
    c.resume(20).unwrap();
    c.open(Side::R, 40).unwrap();
    c.close(Side::R, 43).unwrap();
    assert_eq!(c.times(Scope::Both, 0, 90), (80, [80, 77]));
    assert_eq!(c.times(Scope::Both, 20, 43), (23, [23, 20]));
    c.open(Side::L, 15).unwrap();
    c.close(Side::L, 42).unwrap();
    assert_eq!(c.times(Scope::Both, 0, 90), (78, [58, 77]));
    assert_eq!(c.times(Scope::R, 0, 90), (77, [0, 77]));
    c.open(Side::R, 60).unwrap();
    assert_eq!(c.times(Scope::Both, 60, 90), (30, [30, 0]));
    assert!(c.close(Side::R, 58).is_err());
}

#[tokio::test]
async fn serial_conflict_excludes_damaged_and_diagnostic_rows_until_explicit_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, source, record) = serial_pair(dir.path()).await;
    let recorder = &registry.trials;
    let id = record.id;
    let stale = record.devices[1].clone().unwrap();
    recorder.start(Uuid::new_v4(), record).unwrap();
    let pair = [LEFT, RIGHT].concat();
    feed(&mut rx, &pair);
    wait_for(recorder, Phase::Recording).await;
    let broken = std::str::from_utf8(RIGHT)
        .unwrap()
        .replace("3.212345", "3212345");
    feed(&mut rx, broken.as_bytes());
    assert!(rx.snapshot(Instant::now()).dual_ready);
    feed(&mut rx, &[&LEFT[2..], &pair, broken.as_bytes()].concat());
    let lost = wait_for(recorder, Phase::Interrupted).await;
    assert_eq!(lost.lost, [true, true]);
    let view = rx.snapshot(Instant::now());
    assert!(view.conflict.is_some() && !view.dual_ready);
    let right = &view.sides[1];
    assert_eq!(right.diagnostic.unwrap().fsr_v[1], 3.212345);
    let request = binding::Request {
        side: Side::R,
        ticket: right.check.ticket,
        action: binding::Action::Begin,
    };
    assert!(
        rx.verify(&registry, source, request, Arrival::now())
            .await
            .is_err()
    );
    drop(rx);

    let source = Source::Serial {
        connection_epoch: Uuid::new_v4(),
    };
    let mut rx = Receiver::default();
    feed(&mut rx, &pair);
    assert!(!rx.snapshot(Instant::now()).dual_ready);
    assert!(recorder.restore(id, stale.pin(), stale).is_err());
    for side in [Side::R, Side::L] {
        confirm(&mut rx, &registry, source, side).await;
    }
    feed(&mut rx, &pair);
    let ready = rx.snapshot(Instant::now());
    assert!(ready.dual_ready);
    assert_eq!(
        recorder.feed.latest.borrow().as_ref().unwrap().lost,
        [true, true]
    );
    for i in [1, 0] {
        let device = Device::from_reading(&ready.sides[i], source, json!({"port":"test"})).unwrap();
        recorder.restore(id, device.pin(), device).unwrap();
        wait_for(recorder, Phase::Recording).await;
    }
    feed(&mut rx, &pair);
    recorder.stop(id).unwrap();
    let done = wait_for(recorder, Phase::Completed).await;
    assert_eq!(done.written_counts, [2, 2]);
    let page = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(page["gaps"].as_array().unwrap().len(), 2);
    assert_eq!(page["rows"][1]["segment"], 1);
    assert_eq!(page["rows"][2]["segment"], 2);
}

#[tokio::test]
async fn both_lost_require_explicit_recovery_verified_against_original_device() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, source, record) = serial_pair(dir.path()).await;
    let recorder = &registry.trials;
    let id = record.id;
    let stale = record.devices[1].clone().unwrap();
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, &[LEFT, RIGHT].concat());
    wait_for(recorder, Phase::Recording).await;
    rx.reset_checks();
    let p = wait_for(recorder, Phase::Interrupted).await;
    assert_eq!(p.lost, [true, true]);
    assert!(
        recorder
            .control(id, Uuid::new_v4(), timeline::Kind::Resume)
            .is_err()
    );
    assert!(recorder.restore(id, stale.pin(), stale).is_err());
    for side in [Side::R, Side::L] {
        confirm(&mut rx, &registry, source, side).await;
        feed(&mut rx, &[LEFT, RIGHT].concat());
        let view = rx.snapshot(Instant::now());
        let foot = &view.sides[side.index()];
        let wrong = Device::from_reading(foot, source, json!({"port":"other"})).unwrap();
        assert!(recorder.restore(id, wrong.pin(), wrong).is_err());
        let device = Device::from_reading(foot, source, json!({"port":"test"})).unwrap();
        recorder.restore(id, device.pin(), device).unwrap();
        wait_for(recorder, Phase::Recording).await;
    }
    feed(&mut rx, &[LEFT, RIGHT].concat());
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Completed).await;
    assert_eq!(p.lost, [false, false]);
    assert_eq!(p.written_counts[0], 2);
    let page = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(page["gaps"].as_array().unwrap().len(), 2);
    assert_eq!(page["gaps"][0]["missing"], Value::Null);
    assert_eq!(page["rows"][0]["segment"], 1);
    assert_eq!(
        page["rows"].as_array().unwrap().last().unwrap()["segment"],
        2
    );
}

#[tokio::test]
async fn real_sqlite_backpressure_never_overwrites_the_committed_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, recorder, record) = ready(dir.path(), false).await;
    let id = record.id;
    let path = record.path().join("part-000001.sqlite");
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, RIGHT);
    wait_for(&recorder, Phase::Recording).await;
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let cursor = recorder.traces(0)["cursor"].as_u64().unwrap();
    for _ in 0..1200 {
        feed(&mut rx, RIGHT);
    }
    let stalled = recorder.feed.latest.borrow().clone().unwrap();
    assert_eq!(stalled.committed, 1);
    assert_eq!(stalled.phase, Phase::Finalizing);
    assert_eq!(stalled.received[1], stalled.accepted + 1);
    assert!((1025..=1089).contains(&stalled.accepted));
    assert!(
        recorder.traces(cursor)["feet"][1]["rows"]
            .as_array()
            .unwrap()
            .len()
            < 500
    );
    db.execute_batch("ROLLBACK").unwrap();
    let p = wait_for(&recorder, Phase::Incomplete).await;
    assert_eq!(p.message, Some(OVERLOAD));
    assert_eq!(p.committed, p.accepted);
    let page = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(page["count"], p.committed);
    assert_eq!(page["rows"][0]["recordNo"], 1);
}

#[tokio::test]
async fn short_silence_is_a_timed_gap_without_assuming_a_packet_count() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rx, registry, _, record) = serial_pair(dir.path()).await;
    let recorder = &registry.trials;
    let id = record.id;
    recorder.start(Uuid::new_v4(), record).unwrap();
    feed(&mut rx, &[LEFT, RIGHT].concat());
    wait_for(recorder, Phase::Recording).await;
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(270)).await;
        feed(&mut rx, LEFT);
    }
    feed(&mut rx, RIGHT);
    recorder.stop(id).unwrap();
    let p = wait_for(recorder, Phase::Completed).await;
    assert!(p.foot_ms[0] >= p.foot_ms[1] + 1000);
    assert_eq!(p.foot_ms[0], p.active_ms);
    let page = storage::review(dir.path(), id, 1).unwrap();
    assert_eq!(page["gaps"][0]["cause"], "delayed");
    assert_eq!(page["gaps"][0]["side"], "R");
    assert_eq!(page["gaps"][0]["missing"], Value::Null);
    assert_eq!(page["counts"], json!([5, 2]));
}

#[tokio::test]
async fn split_on_commit_preserves_markers_counts_and_one_catalog_entry() {
    for parts in [3usize, 11] {
        let dir = tempfile::tempdir().unwrap();
        let (mut rx, recorder, mut record) = ready(dir.path(), false).await;
        // Force a roll per committed sample batch in this native unit test only.
        record.options.division = Some(crate::settings::Division::Minutes(0));
        let id = record.id;
        recorder.start(Uuid::new_v4(), record).unwrap();
        feed(&mut rx, RIGHT);
        wait_for(&recorder, Phase::Recording).await;
        let marker = Uuid::new_v4();
        recorder.control(id, marker, timeline::Kind::Mark).unwrap();
        recorder
            .annotate(dir.path(), id, marker, Uuid::new_v4(), "第一卷".into())
            .unwrap();
        for _ in 1..parts {
            feed(&mut rx, &RIGHT.repeat(2));
            recorder
                .control(id, Uuid::new_v4(), timeline::Kind::Pause)
                .unwrap();
            wait_for(&recorder, Phase::Paused).await;
            recorder
                .control(id, Uuid::new_v4(), timeline::Kind::Resume)
                .unwrap();
            wait_for(&recorder, Phase::Recording).await;
        }
        recorder.stop(id).unwrap();
        wait_for(&recorder, Phase::Completed).await;
        let page = storage::review(dir.path(), id, 1).unwrap();
        assert_eq!(page["snapshot"]["partNo"], parts);
        assert_eq!(page["counts"], json!([0, parts * 2 - 1]));
        assert_eq!(page["events"][1]["note"], "第一卷");
        assert_eq!(page["rows"][parts * 2 - 2]["recordNo"], parts * 2 - 1);
        assert_eq!(
            storage::suggest(dir.path(), "0012", "平地步行").unwrap(),
            "04"
        );
        assert_eq!(
            storage::suggest(dir.path(), "新受试者", "平地步行").unwrap(),
            "01"
        );
        let token = Uuid::new_v4();
        let result = recorder
            .exports
            .run(
                dir.path(),
                id,
                token,
                None,
                None,
                storage::export::Output::Csv,
            )
            .unwrap();
        let output = recorder.exports.directory(token).unwrap();
        let rows = csv::Reader::from_path(output.join("observations.csv"))
            .unwrap()
            .into_records()
            .collect::<csv::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(result["counts"], page["counts"]);
        assert_eq!(rows.len(), parts * 2 - 1);
        assert_eq!(rows[0].get(31), Some("1"));
        assert_eq!(rows.last().unwrap()[31].parse::<usize>().unwrap(), parts);
        assert_eq!(
            recorder
                .exports
                .run(
                    dir.path(),
                    id,
                    token,
                    None,
                    None,
                    storage::export::Output::Csv
                )
                .unwrap(),
            result
        );
        assert!(recorder.exports.directory(Uuid::new_v4()).is_err());
        let folder = storage::location(dir.path(), id).unwrap();
        std::fs::rename(folder.join("part-000002.sqlite"), folder.join("missing")).unwrap();
        assert!(storage::review(dir.path(), id, 1).is_err());
    }
}

#[test]
fn saved_locations_require_a_native_selection_and_are_checked_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("中文目录和 空格");
    std::fs::create_dir(&path).unwrap();
    let recorder = Recorder::default();
    let mut prefs = crate::settings::Preferences::default();
    prefs.directory = Some(path.clone());
    let token = Uuid::new_v4();
    assert!(
        recorder
            .save_preferences(root.path(), &prefs, Some(token))
            .is_err()
    );
    *recorder.chosen_default.lock().unwrap() = Some(Directory {
        token,
        path: path.clone(),
    });
    recorder
        .save_preferences(root.path(), &prefs, Some(token))
        .unwrap();
    std::fs::rename(&path, root.path().join("已移走")).unwrap();
    assert!(
        recorder
            .save_preferences(root.path(), &prefs, None)
            .is_err()
    );
    assert_eq!(
        crate::settings::Preferences::read(root.path())
            .unwrap()
            .directory,
        Some(path)
    );
}

#[tokio::test]
async fn adjacent_ranges_ties_and_reversible_removal_keep_external_files() {
    use storage::history::{self, Filter, Selection};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut rx, registry, _, r) = serial_pair(root).await;
    let id = r.id;
    let recorder = &registry.trials;
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, &[LEFT, RIGHT].concat());
    wait_for(recorder, Phase::Recording).await;
    recorder
        .control(id, Uuid::new_v4(), timeline::Kind::Mark)
        .unwrap();
    recorder
        .control(id, Uuid::new_v4(), timeline::Kind::Pause)
        .unwrap();
    wait_for(recorder, Phase::Paused).await;
    recorder
        .control(id, Uuid::new_v4(), timeline::Kind::Resume)
        .unwrap();
    wait_for(recorder, Phase::Recording).await;
    feed(&mut rx, &[RIGHT, RIGHT, LEFT].concat());
    recorder.stop(id).unwrap();
    wait_for(recorder, Phase::Completed).await;
    let p = storage::review(root, id, 1).unwrap();
    let boundary = p["rows"][2]["rxNs"].as_str().unwrap();
    let end = p["untilNs"].as_str().unwrap();
    let select = |a: &str, b: &str| {
        history::select(
            root,
            id,
            Selection {
                from_ns: a.into(),
                until_ns: b.into(),
            },
        )
    };
    assert_eq!(select("0", boundary).unwrap()["counts"], json!([1, 1]));
    assert_eq!(select(boundary, end).unwrap()["counts"], json!([1, 2]));
    assert!(select(boundary, boundary).is_err());
    let seek = |at: &str, no: i64, step: i8| history::seek(root, id, at, no, step).unwrap();
    let first = p["rows"][0]["rxNs"].as_str().unwrap();
    assert_eq!(seek(first, 1, 1)["recordNo"], 2);
    assert_eq!(seek(first, 2, 1)["recordNo"], 3);
    assert_eq!(seek(boundary, 4, -1)["recordNo"], 3);
    let pause = p["events"][2]["atNs"].as_str().unwrap();
    let frame = seek(pause, 0, 0);
    assert_eq!(frame["paused"], true);
    assert_eq!(frame["rows"], json!([]));
    let mut filter = Filter::default();
    assert_eq!(history::list(root, &filter).unwrap()[0]["id"], json!(id));
    filter.subject = "OTHER".into();
    assert_eq!(history::list(root, &filter).unwrap(), json!([]));
    let folder = storage::location(root, id).unwrap();
    let extra = folder.join("外部参考.c3d");
    std::fs::write(&extra, "external").unwrap();
    let request = history::removal(root, id).unwrap();
    assert!(history::remove(root, id, &Value::Null).is_err());
    assert_eq!(storage::review(root, id, 1).unwrap()["count"], 5);
    history::remove(root, id, &request).unwrap();
    assert!(storage::recent(root).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(extra).unwrap(), "external");
}

#[tokio::test]
async fn csv_export_readback_adjacent_ranges_and_cancel_preserve_all_1952_observations() {
    use storage::{
        export::{self, Job, Output},
        history::Selection,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut rx, registry, _, mut r) = serial_pair(root).await;
    let recorder = &registry.trials;
    r.draft.note = "=转身, \"备注\"\n第二行".into();
    let id = r.id;
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, &[LEFT, RIGHT].concat());
    wait_for(recorder, Phase::Recording).await;
    let marker = Uuid::new_v4();
    recorder.control(id, marker, timeline::Kind::Mark).unwrap();
    recorder
        .annotate(
            root,
            id,
            marker,
            Uuid::new_v4(),
            "+中文,\"引号\"\n下一行".into(),
        )
        .unwrap();
    for count in [240, 240, 240, 251] {
        for _ in 0..count {
            feed(&mut rx, &[LEFT, RIGHT].concat());
        }
        recorder
            .control(id, Uuid::new_v4(), timeline::Kind::Pause)
            .unwrap();
        wait_for(recorder, Phase::Paused).await;
        recorder
            .control(id, Uuid::new_v4(), timeline::Kind::Resume)
            .unwrap();
        wait_for(recorder, Phase::Recording).await;
    }
    feed(&mut rx, &LEFT.repeat(8));
    recorder.stop(id).unwrap();
    wait_for(recorder, Phase::Completed).await;
    let page = storage::review(root, id, 1).unwrap();
    let boundary = page["events"][2]["atNs"].as_str().unwrap();
    let target = root.join("导出");
    std::fs::create_dir(&target).unwrap();
    let make = |choice: Option<Selection>, job: &Job| {
        export::publish(root, id, choice.as_ref(), &target, Output::Csv, job)
    };
    let cancelled = Job::new(Uuid::new_v4());
    cancelled.cancel();
    assert!(make(None, &cancelled).is_err());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    let job = Job::new(Uuid::new_v4());
    let whole = make(None, &job).unwrap();
    let path = Path::new(whole["path"].as_str().unwrap());
    let read = |path: &Path| {
        csv::Reader::from_path(path.join("observations.csv"))
            .unwrap()
            .into_records()
            .collect::<csv::Result<Vec<_>>>()
            .unwrap()
    };
    let all = read(path);
    assert_eq!(all.len(), 1952);
    assert_eq!(all[0].get(8), Some(""));
    assert_eq!(all[0].get(9), Some(""));
    for row in &all {
        assert_eq!(&row[11], if &row[2] == "L" { "T:R" } else { "T:L" });
        assert!(row[12].starts_with("T:"));
        assert!(row[30].starts_with("HEX:"));
        assert!(row[21].parse::<f64>().is_ok());
    }
    assert_eq!(whole["counts"], json!([980, 972]));
    assert!(
        std::fs::read_to_string(path.join("trial.csv"))
            .unwrap()
            .contains("T:0012")
    );
    let event = csv::Reader::from_path(path.join("events.csv"))
        .unwrap()
        .into_records()
        .nth(1)
        .unwrap()
        .unwrap();
    assert!(event.iter().any(|s| s == "T:+中文,\"引号\"\n下一行"));
    // Both formats must represent the same pinned observations, including exact text fields.
    use calamine::{Data, Reader, Xlsx, open_workbook};
    let workbook = export::publish(
        root,
        id,
        None,
        &target,
        Output::Xlsx,
        &Job::new(Uuid::new_v4()),
    )
    .unwrap();
    let filename = Path::new(workbook["path"].as_str().unwrap());
    let mut book: Xlsx<_> = open_workbook(filename).unwrap();
    assert_eq!(
        book.sheet_names(),
        ["目录", "试次", "设备", "原始观测_001", "事件", "质量"]
    );
    let trial = book.worksheet_range("试次").unwrap();
    assert_eq!(trial[(1, 5)], Data::String("0012".into()));
    assert_eq!(
        trial[(1, 8)],
        Data::String("=转身, \"备注\"\n第二行".into())
    );
    let events = book.worksheet_range("事件").unwrap();
    assert_eq!(
        events[(2, 10)],
        Data::String("+中文,\"引号\"\n下一行".into())
    );
    let data = book.worksheet_range("原始观测_001").unwrap();
    assert_eq!(data.height(), 1953);
    for (row, original) in data.rows().skip(1).zip(&all) {
        assert_eq!(row.len(), original.len());
        for (cell, field) in row.iter().zip(original) {
            match cell {
                Data::String(s) => assert_eq!(s, field.strip_prefix("T:").unwrap_or(field)),
                Data::Float(v) => assert_eq!(*v, field.parse::<f64>().unwrap()),
                Data::Int(v) => assert_eq!(*v, field.parse::<i64>().unwrap()),
                Data::Empty => assert!(field.is_empty()),
                _ => panic!("unexpected cell {cell:?}"),
            }
        }
        assert!(matches!(row[6], Data::String(_)));
        assert!(matches!(row[20], Data::Float(_) | Data::Int(_)));
        assert!(matches!(row[21], Data::Float(_) | Data::Int(_)));
    }
    assert_eq!(workbook["counts"], whole["counts"]);
    let index = book.worksheet_range("目录").unwrap();
    assert_eq!(index[(3, 0)], Data::String("原始观测_001".into()));
    assert_eq!(index[(3, 2)].to_string(), "1952");
    assert_eq!(index[(3, 3)], Data::String("1".into()));
    assert_eq!(index[(3, 4)], Data::String("1952".into()));
    assert!(export::publish(root, id, None, &target, Output::Xlsx, &cancelled).is_err());
    let slice = |a: &str, b: &str| {
        let part = make(
            Some(Selection {
                from_ns: a.into(),
                until_ns: b.into(),
            }),
            &Job::new(Uuid::new_v4()),
        )
        .unwrap();
        read(Path::new(part["path"].as_str().unwrap()))
    };
    let mut combined = slice("0", boundary);
    combined.extend(slice(boundary, page["untilNs"].as_str().unwrap()));
    assert_eq!(combined, all);
    assert!(make(None, &job).is_err());
    assert_eq!(read(path), all);
    assert_eq!(storage::review(root, id, 1).unwrap()["count"], 1952);
}

#[tokio::test]
async fn abrupt_exit_lost_index_and_verified_backup_keep_only_durable_prefix() {
    use std::fs;
    use storage::recovery;
    const CHILD: &str = "SMARTSOLE_DISPOSABLE_CRASH_TEST";
    if let Some(path) = std::env::var_os(CHILD) {
        let root = Path::new(&path);
        assert_eq!(
            fs::read(root.join("isolated-child")).unwrap(),
            b"crash-test"
        );
        let (mut rx, recorder, r) = ready(root, false).await;
        let id = r.id;
        recorder.start(Uuid::new_v4(), r).unwrap();
        feed(&mut rx, &RIGHT.repeat(5));
        wait_for(&recorder, Phase::Recording).await;
        recorder
            .control(id, Uuid::new_v4(), timeline::Kind::Mark)
            .unwrap();
        recorder
            .control(id, Uuid::new_v4(), timeline::Kind::Pause)
            .unwrap();
        wait_for(&recorder, Phase::Paused).await;
        let path = storage::location(root, id).unwrap();
        let db = rusqlite::Connection::open(path.join("part-000001.sqlite")).unwrap();
        db.execute_batch("BEGIN IMMEDIATE; UPDATE trial SET committed=9999, state='completed';")
            .unwrap();
        // Exit with an uncommitted transaction and without dropping either connection.
        std::process::exit(73);
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("isolated-child"), b"crash-test").unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x08000000);
    }
    let status = child
        .args([
            "--exact",
            "trial::tests::abrupt_exit_lost_index_and_verified_backup_keep_only_durable_prefix",
        ])
        .env(CHILD, root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    let (id, dir) = storage::recent(root).unwrap().unwrap();
    let original = storage::location(root, id).unwrap();
    let db = original.join("part-000001.sqlite");
    let wal = original.join("part-000001.sqlite-wal");
    let bytes = fs::read(&db).unwrap();
    let log = fs::read(&wal).unwrap();
    assert!(!log.is_empty());
    // Move the entire closed *index* aside. Orphan sidecars alone are a damaged
    // index, not a fresh library. Keep the production trial and its WAL in place.
    for suffix in ["", "-wal", "-shm"] {
        let part = root.join(format!("catalog.sqlite{suffix}"));
        if part.exists() {
            fs::rename(part, root.join(format!("old-index{suffix}"))).unwrap();
        }
    }
    let plan = recovery::scan(root, &dir).unwrap();
    let info = plan.describe();
    assert_eq!(info["status"], "missing");
    assert_eq!(info["incomplete"], 1);
    assert_eq!(info["pending"], 1);
    assert!(storage::recent(root).unwrap().is_none());
    assert_eq!(plan.apply(root).unwrap()["repaired"], 1);
    let page = storage::review(root, id, 1).unwrap();
    assert_eq!(page["count"], 5);
    assert_eq!(page["counts"], json!([0, 5]));
    assert_eq!(page["state"], "incomplete");
    assert_eq!(page["events"][1]["kind"], "mark");
    assert_eq!(page["durationNs"], Value::Null);
    let target = root.join("换盘");
    fs::create_dir(&target).unwrap();
    let collision = target.join(id.to_string());
    fs::create_dir(&collision).unwrap();
    assert!(recovery::migrate(root, id, &target).is_err());
    assert_eq!(storage::location(root, id).unwrap(), original);
    fs::remove_dir(&collision).unwrap();
    let dest = recovery::migrate(root, id, &target).unwrap();
    assert_eq!(dest["count"], 5);
    assert_eq!(
        storage::location(root, id).unwrap(),
        target.join(id.to_string())
    );
    let reopened = storage::review(root, id, 1).unwrap();
    for field in ["rows", "events", "snapshot", "state", "counts"] {
        assert_eq!(page[field], reopened[field]);
    }
    assert_eq!(fs::read(db).unwrap(), bytes);
    assert_eq!(fs::read(wal).unwrap(), log);
    let exported = storage::export::Exports::default()
        .run(
            root,
            id,
            Uuid::new_v4(),
            None,
            None,
            storage::export::Output::Csv,
        )
        .unwrap();
    let quality =
        fs::read_to_string(Path::new(exported["path"].as_str().unwrap()).join("quality.csv"))
            .unwrap();
    assert!(quality.contains("incomplete"));
    assert!(quality.contains("unknown_tail"));
    assert_eq!(
        recovery::scan(root, &target).unwrap().describe()["pending"],
        0
    );
    assert_eq!(recovery::scan(root, &dir).unwrap().describe()["skipped"], 1);
}

#[tokio::test]
async fn corrupted_index_rebuild_rechecks_identity_and_rejects_unknown_versions() {
    use std::fs;
    use storage::recovery;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut rx, recorder, r) = ready(root, false).await;
    let id = r.id;
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, RIGHT);
    wait_for(&recorder, Phase::Recording).await;
    recorder.stop(id).unwrap();
    wait_for(&recorder, Phase::Completed).await;
    let trials = root.join("trials");
    let original = trials.join(id.to_string()).join("part-000001.sqlite");
    let wrong = trials.join(Uuid::new_v4().to_string());
    fs::create_dir(&wrong).unwrap();
    fs::copy(&original, wrong.join("part-000001.sqlite")).unwrap();
    fs::write(root.join("catalog.sqlite"), b"broken-index").unwrap();
    let plan = recovery::scan(root, &trials).unwrap();
    assert_eq!(plan.describe()["skipped"], 1);
    assert_eq!(plan.describe()["status"], "damaged");
    assert_eq!(
        fs::read(root.join("catalog.sqlite")).unwrap(),
        b"broken-index"
    );
    let repaired = plan.apply(root).unwrap();
    assert_eq!(repaired["repaired"], 1);
    assert_eq!(
        fs::read(Path::new(repaired["backup"].as_str().unwrap()).join("catalog.sqlite")).unwrap(),
        b"broken-index"
    );
    assert_eq!(storage::review(root, id, 1).unwrap()["state"], "completed");
    let path = root.join("catalog.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=99;")
        .unwrap();
    assert!(recovery::scan(root, &trials).is_err());
    let version: i64 = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99);
}

#[tokio::test]
async fn orphan_index_sidecars_are_preserved_before_any_replacement() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (mut rx, recorder, r) = ready(root, false).await;
    let id = r.id;
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, RIGHT);
    wait_for(&recorder, Phase::Recording).await;
    recorder.stop(id).unwrap();
    wait_for(&recorder, Phase::Completed).await;
    fs::rename(
        root.join("catalog.sqlite"),
        root.join("index-in-another-place"),
    )
    .unwrap();
    fs::write(root.join("catalog.sqlite-wal"), b"orphan-log").unwrap();
    let plan = storage::recovery::scan(root, &root.join("trials")).unwrap();
    assert_eq!(plan.describe()["status"], "damaged");
    let repaired = plan.apply(root).unwrap();
    let backup = Path::new(repaired["backup"].as_str().unwrap());
    assert_eq!(
        fs::read(backup.join("catalog.sqlite-wal")).unwrap(),
        b"orphan-log"
    );
    assert_eq!(storage::review(root, id, 1).unwrap()["count"], 1);
}

#[tokio::test]
async fn active_trial_cannot_be_recovered_copied_removed_or_exported() {
    use storage::{export, history, recovery};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut rx, recorder, r) = ready(root, false).await;
    let id = r.id;
    recorder.start(Uuid::new_v4(), r).unwrap();
    feed(&mut rx, RIGHT);
    wait_for(&recorder, Phase::Recording).await;
    let items = history::list(root, &history::Filter::default()).unwrap();
    assert_eq!(items[0]["active"], true);
    assert_eq!(
        recovery::scan(root, &root.join("trials"))
            .unwrap()
            .describe()["skipped"],
        1
    );
    assert!(recovery::migrate(root, id, root).is_err());
    assert!(history::removal(root, id).is_err());
    assert!(
        export::publish(
            root,
            id,
            None,
            root,
            export::Output::Csv,
            &export::Job::new(Uuid::new_v4())
        )
        .is_err()
    );
    recorder.stop(id).unwrap();
    wait_for(&recorder, Phase::Completed).await;
    let items = history::list(root, &history::Filter::default()).unwrap();
    assert_eq!(items[0]["active"], false);
    assert_eq!(items[0]["info"]["state"], "completed");
}
