use super::*;
use crate::{
    preview::SILENCE,
    serial::protocol::{Receiver, WireLabel},
};
use serde_json::{Value, json};

fn serial() -> Source {
    Source::Serial {
        connection_epoch: Uuid::new_v4(),
    }
}

fn ble(id: Uuid) -> Source {
    Source::Ble {
        connection_epoch: Uuid::new_v4(),
        source_id: id,
        subscription_id: Uuid::new_v4(),
    }
}

#[test]
fn verification_commands_only_accept_a_foot_ticket_and_user_action() {
    let mut request = json!({
        "side":"R", "ticket":Uuid::new_v4(), "action":{"type":"point","channel":6}
    });
    let parsed: Request = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(parsed.side, Side::R);
    assert!(matches!(parsed.action, Action::Point { channel: 6 }));
    for field in ["source", "path", "wireLabel", "verified", "dropV", "order"] {
        let mut bad = request.clone();
        bad[field] = true.into();
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }
    request["action"]["force"] = true.into();
    assert!(serde_json::from_value::<Request>(request).is_err());
}

#[tokio::test]
async fn calibration_cannot_supply_a_baseline_or_bypass_the_physical_check() {
    let root = tempfile::tempdir().unwrap();
    let registry = Bindings::new(root.path().into(), Uuid::new_v4());
    let mut rx = Receiver::default();
    let stamp = Arrival::now();
    rx.receive(
        b"L,0.000000,0.000000,1.000000,0.000000,0.000000,0.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,4.49\r\n",
        stamp.at,
        stamp.wall,
        |_| {},
    );
    let mut body = json!({
        "side":"R", "ticket":rx.snapshot(stamp.at).sides[1].check.ticket,
        "action":{"type":"calibrate","kind":"pressure"}
    });
    let req: Request = serde_json::from_value(body.clone()).unwrap();
    assert!(rx.verify(&registry, serial(), req, stamp).await.is_err());
    body["action"]["baselineV"] = json!([3, 3, 3, 3, 3, 3]);
    assert!(serde_json::from_value::<Request>(body).is_err());
    assert_eq!(root.path().read_dir().unwrap().count(), 0);
}

#[test]
fn claims_require_independent_sources_on_the_same_transport() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Bindings::new(dir.path().into(), Uuid::new_v4());
    let port = serial();
    let id = Uuid::new_v4();
    let right = registry.claim(Side::R, port).unwrap();
    assert!(registry.claim(Side::R, port).is_err());
    assert!(registry.claim(Side::L, serial()).is_err());
    assert!(registry.claim(Side::L, ble(id)).is_err());
    assert!(registry.claim(Side::L, port).is_ok());
    drop(right);
    let _single = registry.claim(Side::L, ble(id)).unwrap();
    assert!(registry.claim(Side::R, ble(id)).is_err());
    assert!(registry.claim(Side::R, ble(Uuid::new_v4())).is_ok());
}

fn request(rx: &mut Receiver, side: Side, action: Action, at: Arrival) -> Request {
    let ticket = rx.snapshot(at.at).sides[side.index()].check.ticket;
    Request {
        side,
        ticket,
        action,
    }
}

#[tokio::test]
async fn calibration_uses_live_frames_and_expires_with_the_binding_on_both_transports() {
    use calibration::{Kind, Status};
    use std::time::Duration;
    for (mut rx, source) in [
        (Receiver::default(), serial()),
        (Receiver::ble(), ble(Uuid::new_v4())),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let registry = Bindings::new(dir.path().into(), Uuid::new_v4());
        let mut t = Arrival::now();
        let feed = |rx: &mut Receiver, t: Arrival, v: u8| {
            let line = format!(
                "L,0.000000,0.000000,1.000000,0.300000,0.000000,0.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,4.50\r\n"
            );
            rx.receive(line.as_bytes(), t.at, t.wall, |_| {});
        };
        feed(&mut rx, t, 3);
        let start = request(&mut rx, Side::R, Action::Begin, t);
        rx.verify(&registry, source, start, t).await.unwrap();
        for channel in (1..=6).rev() {
            feed(&mut rx, t, 1);
            let point = request(&mut rx, Side::R, Action::Point { channel }, t);
            rx.verify(&registry, source, point, t).await.unwrap();
        }
        let save = request(&mut rx, Side::R, Action::Confirm, t);
        rx.verify(&registry, source, save, t).await.unwrap();
        feed(&mut rx, t, 3);
        let action = || Action::Calibrate { kind: Kind::Imu };
        let wrong = request(&mut rx, Side::R, action(), t);
        assert!(rx.verify(&registry, serial(), wrong, t).await.is_err());
        // At two seconds the first row is still, but the same read includes motion.
        let moving = request(&mut rx, Side::R, action(), t);
        rx.verify(&registry, source, moving, t).await.unwrap();
        for _ in 0..20 {
            t.at += Duration::from_millis(100);
            t.wall += Duration::from_millis(100);
            feed(&mut rx, t, 3);
        }
        t.at += Duration::from_millis(100);
        t.wall += Duration::from_millis(100);
        rx.receive(
            b"L,0.000000,0.000000,1.000000,0.300000,0.000000,0.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,4.50\r\nL,0.000000,0.000000,1.000000,35.000000,0.000000,0.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,4.50\r\n",
            t.at,
            t.wall,
            |_| {},
        );
        let state = rx.snapshot(t.at);
        assert!(matches!(
            state.sides[1].check.calibration.imu,
            Status::Failed { .. }
        ));
        assert_eq!(state.sides[1].latest.unwrap().gyro_dps[0], 35.);
        assert!(matches!(state.sides[0].check.calibration.imu, Status::Idle));
        feed(&mut rx, t, 3);
        let calibrate = request(&mut rx, Side::R, action(), t);
        rx.verify(&registry, source, calibrate, t).await.unwrap();
        let original = rx.snapshot(t.at).sides[1].latest;
        for _ in 0..21 {
            t.at += Duration::from_millis(100);
            t.wall += Duration::from_millis(100);
            feed(&mut rx, t, 3);
        }
        tokio::time::timeout(Duration::from_secs(4), async {
            while matches!(
                rx.snapshot(t.at).sides[1].check.calibration.imu,
                Status::Saving { .. }
            ) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let state = rx.snapshot(t.at);
        assert_eq!(state.sides[1].latest, original);
        assert!(matches!(
            state.sides[1].check.calibration.imu,
            Status::Ready { .. }
        ));
        assert!(matches!(state.sides[0].check.calibration.imu, Status::Idle));
        let expired = rx.snapshot(t.at + SILENCE);
        assert!(!expired.sides[1].check.verified);
        assert!(matches!(
            expired.sides[1].check.calibration.imu,
            Status::Failed { .. }
        ));
        rx.reset_checks();
        assert!(matches!(
            rx.snapshot(t.at + SILENCE).sides[1].check.calibration.imu,
            Status::Idle
        ));
    }
}

#[tokio::test]
async fn right_first_independent_pressure_checks_require_live_frames_and_all_six_points() {
    let root = tempfile::tempdir().unwrap();
    let registry = Bindings::new(root.path().into(), Uuid::new_v4());
    let source = serial();
    let mut rx = Receiver::default();
    let mut stamp = Arrival::now();
    let feed = |rx: &mut Receiver, tag: &str, point: usize, stamp: Arrival| {
        let mut volts = ["3.270000"; 6];
        if point != 0 {
            volts[point - 1] = "0.000000";
        }
        let line = format!(
            "{tag},1.000000,-2.000000,3.000000,4.000000,-5.000000,6.000000,{},4.49\r\n",
            volts.join(",")
        );
        rx.receive(line.as_bytes(), stamp.at, stamp.wall, |_| {});
    };
    feed(&mut rx, "R", 0, stamp);
    for (side, tag) in [(Side::R, "L"), (Side::L, "R")] {
        feed(&mut rx, tag, 0, stamp);
        let begin = request(&mut rx, side, Action::Begin, stamp);
        let token = begin.ticket;
        rx.verify(&registry, source, begin, stamp).await.unwrap();
        let stale = Request {
            side,
            ticket: token,
            action: Action::Reset,
        };
        assert!(rx.verify(&registry, source, stale, stamp).await.is_err());
        for action in [
            Action::Confirm,
            Action::Point { channel: 0 },
            Action::Point { channel: 7 },
            Action::Point { channel: 6 },
        ] {
            let req = request(&mut rx, side, action, stamp);
            assert!(rx.verify(&registry, source, req, stamp).await.is_err());
        }
        for channel in (1..=6).rev() {
            feed(&mut rx, tag, channel as usize, stamp);
            let view = rx.snapshot(stamp.at);
            if side == Side::R && channel == 6 {
                assert_eq!(view.sides[1].wire_label, WireLabel::L);
                assert_eq!(
                    view.sides[1].check.drop_v.unwrap(),
                    [0., 0., 0., 0., 0., 3.27]
                );
                assert_eq!(json!(view.sides[1].latest)["fsrV"][5], 0.);
                assert_eq!(json!(view.sides[0].latest)["fsrV"][5], 3.27);
                assert!(view.sides[0].check.drop_v.is_none());
            }
            let point = request(&mut rx, side, Action::Point { channel }, stamp);
            rx.verify(&registry, source, point, stamp).await.unwrap();
            if channel == 6 {
                // A zero in a broken line must neither look like a press nor
                // undo the first point or the other foot's confirmation.
                let before = rx.snapshot(stamp.at);
                let zeros = format!("{}4.49", "0.000000,".repeat(12));
                let row = format!("L,{zeros}");
                let (head, tail) = row.split_at(9);
                let burst = format!("{head}R,{zeros}\r\n{tail}\r\n");
                rx.receive(burst.as_bytes(), stamp.at, stamp.wall, |_| {});
                let after = rx.snapshot(stamp.at);
                assert!(after.conflict.is_none());
                for (old, new) in before.sides.iter().zip(&after.sides) {
                    assert_eq!(new.latest, old.latest);
                    assert_eq!(new.check.ticket, old.check.ticket);
                    assert_eq!(new.check.order, old.check.order);
                    assert_eq!(new.check.drop_v, old.check.drop_v);
                    assert_eq!(new.check.receipt, old.check.receipt);
                }
            }
            let duplicate = request(&mut rx, side, Action::Point { channel }, stamp);
            assert!(
                rx.verify(&registry, source, duplicate, stamp)
                    .await
                    .is_err()
            );
        }
        let confirm = request(&mut rx, side, Action::Confirm, stamp);
        rx.verify(&registry, source, confirm, stamp).await.unwrap();
        let summary = rx.snapshot(stamp.at);
        assert_eq!(summary.dual_ready, side == Side::L);
        let checked = &summary.sides[side.index()].check;
        assert!(checked.verified);
        let id = checked.receipt.unwrap();
        let text = std::fs::read_to_string(root.path().join(format!("T06-{id}.json"))).unwrap();
        let receipt: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(receipt["source"], json!(source));
        assert_eq!(receipt["side"], json!(side));
        assert_eq!(receipt["wireLabel"], tag);
        assert_eq!(receipt["confirmedChannels"], json!([6, 5, 4, 3, 2, 1]));
        assert!(!text.contains("3.27") && !text.contains("address") && !text.contains("COM"));
    }
    let stale = request(&mut rx, Side::R, Action::Begin, stamp);
    stamp.at += SILENCE - std::time::Duration::from_millis(10);
    feed(&mut rx, "R", 0, stamp);
    stamp.at += std::time::Duration::from_millis(10);
    let loss = rx.snapshot(stamp.at);
    assert!(!loss.dual_ready && !loss.sides[1].check.verified);
    assert!(loss.sides[0].check.verified && loss.sides[1].interrupted);
    feed(&mut rx, "L", 0, stamp);
    assert!(rx.verify(&registry, source, stale, stamp).await.is_err());
    assert!(!rx.snapshot(stamp.at).sides[1].check.verified);
    drop(rx);
    assert!(registry.claim(Side::R, ble(Uuid::new_v4())).is_ok());
}

#[tokio::test]
async fn failed_receipt_write_cannot_approve_or_reserve_a_source() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let registry = Bindings::new(file.path().into(), Uuid::new_v4());
    let mut check = Check::default();
    let source = serial();
    let stamp = Arrival::now();
    let begin = Request {
        side: Side::R,
        ticket: check.ticket,
        action: Action::Begin,
    };
    check
        .apply(&registry, source, begin, [3.; 6], stamp)
        .await
        .unwrap();
    for channel in 1..=6 {
        if channel > 1 {
            let repeated = Request {
                side: Side::R,
                ticket: check.ticket,
                action: Action::Point { channel },
            };
            assert!(
                check
                    .apply(&registry, source, repeated, [1.; 6], stamp)
                    .await
                    .is_err()
            );
        }
        check.observe([1.; 6]);
        let point = Request {
            side: Side::R,
            ticket: check.ticket,
            action: Action::Point { channel },
        };
        check
            .apply(&registry, source, point, [1.; 6], stamp)
            .await
            .unwrap();
    }
    let confirm = Request {
        side: Side::R,
        ticket: check.ticket,
        action: Action::Confirm,
    };
    assert_eq!(
        check
            .apply(&registry, source, confirm, [1.; 6], stamp)
            .await,
        Err(STORAGE)
    );
    assert!(!check.view().verified);
    assert!(registry.claim(Side::R, source).is_ok());
}
