use super::*;
use crate::{preview::SILENCE, serial::protocol::Receiver};
use serde_json::json;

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
fn only_calibration_and_layout_commands_are_accepted() {
    let ticket = Uuid::new_v4();
    let request =
        json!({"side":"R","ticket":ticket,"action":{"type":"calibrate","kind":"pressure"}});
    assert!(serde_json::from_value::<Request>(request.clone()).is_ok());
    for key in ["source", "path", "wireLabel", "verified", "dropV", "order"] {
        let mut payload = request.clone();
        payload[key] = true.into();
        assert!(serde_json::from_value::<Request>(payload).is_err());
    }
    for action in [
        json!({"type":"begin"}),
        json!({"type":"point","channel":6}),
        json!({"type":"confirm"}),
        json!({"type":"reset"}),
        json!({"type":"calibrate","kind":"pressure","baselineV":[3,3,3,3,3,3]}),
    ] {
        let mut payload = request.clone();
        payload["action"] = action;
        assert!(serde_json::from_value::<Request>(payload).is_err());
    }
}
#[test]
fn no_source_no_binding_and_no_calibration() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Bindings::new(dir.path().into(), Uuid::new_v4());
    let mut rx = Receiver::live(&registry, serial());
    let time = Arrival::now();
    let request = request(
        &mut rx,
        Side::R,
        Action::Calibrate {
            kind: calibration::Kind::Pressure,
        },
        time,
    );
    rx.receive(b"bad\r\nL,1,2\r\n", time.at, time.wall, |_| {});
    assert!(rx.configure(request, time).is_err());
    assert!(registry.slots.lock().unwrap()[1].is_none());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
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
    for source in [serial(), ble(Uuid::new_v4())] {
        let dir = tempfile::tempdir().unwrap();
        let registry = Bindings::new(dir.path().into(), Uuid::new_v4());
        let mut rx = Receiver::live(&registry, source);
        let mut t = Arrival::now();
        let feed = |rx: &mut Receiver, t: Arrival, v: u8| {
            let line = format!(
                "L,0.000000,0.000000,1.000000,0.300000,0.000000,0.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,{v}.000000,4.50\r\n"
            );
            rx.receive(line.as_bytes(), t.at, t.wall, |_| {});
        };
        feed(&mut rx, t, 3);
        assert!(rx.snapshot(t.at).sides[1].check.receipt.is_some());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let action = || Action::Calibrate { kind: Kind::Imu };
        let wrong = request(&mut rx, Side::L, action(), t);
        assert!(rx.configure(wrong, t).is_err());
        // At two seconds the first row is still, but the same read includes motion.
        let moving = request(&mut rx, Side::R, action(), t);
        rx.configure(moving, t).unwrap();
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
        rx.configure(calibrate, t).unwrap();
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
        assert!(expired.sides[1].check.receipt.is_none());
        assert!(matches!(
            expired.sides[1].check.calibration.imu,
            Status::Failed { .. }
        ));
        rx = Receiver::live(&registry, source);
        assert!(matches!(
            rx.snapshot(t.at + SILENCE).sides[1].check.calibration.imu,
            Status::Idle
        ));
    }
}

#[test]
fn automatic_mapping_requires_a_valid_frame_and_does_not_certify_channels() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Bindings::new(dir.path().join("diagnostics"), Uuid::new_v4());
    let mut rx = Receiver::live(&registry, serial());
    let time = Arrival::now();
    let right=b"L,0.000000,0.000000,1.000000,0.000000,0.000000,0.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,4.50\r\n";
    let mut left = right.to_vec();
    left[0] = b'R';
    rx.receive(&right[..20], time.at, time.wall, |_| {});
    assert!(
        rx.snapshot(time.at)
            .sides
            .iter()
            .all(|f| f.check.receipt.is_none())
    );
    rx.receive(&right[20..], time.at, time.wall, |_| {});
    let first = rx.snapshot(time.at);
    let id = first.sides[1].check.receipt.unwrap();
    assert!(first.sides[0].check.receipt.is_none());
    assert_eq!(first.sides[1].check.layout, Some(Layout::Drawing273));
    assert!(!first.dual_ready);
    let ticket = first.sides[1].check.ticket;
    rx.receive(&left, time.at, time.wall, |_| {});
    let pair = rx.snapshot(time.at);
    assert!(pair.dual_ready);
    assert_ne!(pair.sides[0].check.receipt, Some(id));
    assert_eq!(pair.sides[1].check.receipt, Some(id));
    assert_eq!(pair.sides[1].latest.unwrap().fsr_v[0], 1.0);
    assert!(registry.slots.lock().unwrap()[1].is_some());
    assert!(!registry.directory.exists());
    let later = Arrival {
        at: time.at + SILENCE,
        ..time
    };
    rx.receive(right, later.at, time.wall, |_| {});
    let after = rx.snapshot(later.at);
    assert_ne!(after.sides[1].check.receipt, Some(id));
    assert!(!after.dual_ready);
    assert!(after.sides[0].interrupted);
    let stale = Request {
        side: Side::R,
        ticket,
        action: Action::SetLayout { layout: None },
    };
    assert!(rx.configure(stale, later).is_err());
    rx.receive(&right[2..], later.at, time.wall, |_| {});
    assert!(rx.snapshot(later.at).conflict.is_some());
    assert!(registry.slots.lock().unwrap()[1].is_none());
    assert!(!registry.directory.exists());
}
