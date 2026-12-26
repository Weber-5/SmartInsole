//! Offline lifecycle and byte-boundary tests only. No WinRT device is created.
use super::*;
use crate::ble::{
    OnClose,
    types::{Link, Mode, Side},
};
use serde_json::Value;

fn observer(hub: &Hub) -> (Uuid, Worker) {
    let epoch = Uuid::new_v4();
    let (control, mut worker) = Worker::new(epoch);
    let device = Device {
        id: Uuid::new_v4(),
        name: "private name".into(),
        address: Address {
            value: 0,
            random: None,
        },
        suffix: "0000".into(),
        rssi: 0,
        hint: false,
    };
    let feature = Feature {
        id: Uuid::new_v4(),
        service: Uuid::new_v4(),
        characteristic: Uuid::new_v4(),
        handle: 1,
        mode: Mode::Notify,
    };
    let mut link = Link::new(device, epoch);
    link.phase = Phase::Subscribed;
    let id = Uuid::new_v4();
    link.subscription = Some(id);
    link.selected = Some(feature.id);
    worker.stream = Some(Stream::new(id, feature));
    hub.change(|core| {
        core.controls.insert(epoch, control);
        core.view.links.push(link);
        Ok(())
    })
    .unwrap();
    (id, worker)
}

fn start(subscription: Uuid, side: Side) -> Operation {
    Operation::Start {
        subscription,
        side,
        hardware: String::new(),
        firmware: String::new(),
    }
}

fn select(subscription: Uuid, side: Side) -> Operation {
    Operation::SetSide {
        subscription,
        side: Some(side),
    }
}

async fn check(worker: &mut Worker, hub: &Hub, side: Side, action: binding::Action) -> Result<()> {
    let stream = worker.stream.as_mut().unwrap();
    let time = Arrival::now();
    let side = side.foot();
    let ticket = stream.receiver.snapshot(time.at).sides[side.index()]
        .check
        .ticket;
    let operation = Operation::Verify {
        subscription: stream.id,
        request: binding::Request {
            side,
            action,
            ticket,
        },
    };
    worker.diagnostic(hub, operation, time).await
}

#[tokio::test]
async fn two_subscriptions_require_the_correct_physical_side_and_independent_rechecks() {
    use binding::Action::*;
    let dir = tempfile::tempdir().unwrap();
    let hub = std::sync::Arc::new(Hub::new(binding::Bindings::new(
        dir.path().into(),
        Uuid::new_v4(),
    )));
    let (a, mut right) = observer(&hub);
    let id = hub
        .change(|core| {
            let mut duplicate = core.view.links[0].device.clone();
            let original = duplicate.id;
            duplicate.id = Uuid::new_v4();
            let alias = duplicate.id;
            core.view.scan.devices.push(duplicate);
            Ok([original, alias])
        })
        .unwrap();
    for device in id {
        assert_eq!(hub.connect(device), Err(Fault::Conflict));
    }
    let (b, mut left) = observer(&hub);
    hub.update(left.epoch, |l| l.device.address.value = 1)
        .unwrap();
    let time = Arrival::now();
    right
        .diagnostic(&hub, select(a, Side::Left), time)
        .await
        .unwrap();
    right
        .receive(a, time, Ok(b"L,0,0,1,1,2,3,3,3,3,3,3,3,4\r\n".to_vec()))
        .await
        .unwrap();
    assert!(check(&mut right, &hub, Side::Left, Begin).await.is_err());
    assert_eq!(
        check(&mut right, &hub, Side::Right, Begin).await,
        Err(Fault::Stale)
    );
    right
        .diagnostic(&hub, select(a, Side::Right), time)
        .await
        .unwrap();
    assert_eq!(
        left.diagnostic(&hub, select(b, Side::Right), time).await,
        Err(Fault::Conflict)
    );
    left.diagnostic(&hub, select(b, Side::Left), time)
        .await
        .unwrap();
    left.receive(b, time, Ok(b"R,0,0,1,1,2,3,3,3,3,3,3,3,4\r\n".to_vec()))
        .await
        .unwrap();
    for (worker, subscription, side, tag) in [
        (&mut right, a, Side::Right, "L"),
        (&mut left, b, Side::Left, "R"),
    ] {
        check(worker, &hub, side, Begin).await.unwrap();
        for channel in (1..=6).rev() {
            let mut volts = ["3"; 6];
            volts[usize::from(channel - 1)] = "0";
            let bytes = format!("{tag},0,0,1,1,2,3,{},4\r\n", volts.join(","));
            worker
                .receive(subscription, Arrival::now(), Ok(bytes.into_bytes()))
                .await
                .unwrap();
            check(worker, &hub, side, Point { channel }).await.unwrap();
        }
        check(worker, &hub, side, Confirm).await.unwrap();
        worker.publish(&hub);
        assert_eq!(hub.feed.latest.borrow().dual_ready, side == Side::Left);
    }
    let previous = right
        .current(a)
        .unwrap()
        .receiver
        .snapshot(Instant::now())
        .sides[1]
        .check
        .ticket;
    right
        .diagnostic(
            &hub,
            Operation::SetSide {
                subscription: a,
                side: None,
            },
            Arrival::now(),
        )
        .await
        .unwrap();
    assert!(!hub.feed.latest.borrow().dual_ready);
    right
        .diagnostic(&hub, select(a, Side::Right), Arrival::now())
        .await
        .unwrap();
    right.publish(&hub);
    let view = hub.feed.latest.borrow();
    let current = &view.links[0].readings.as_ref().unwrap().sides[1].check;
    assert!(!current.verified && current.drop_v.is_none());
    assert_ne!(current.ticket, previous);
    assert!(
        view.links[1].readings.as_ref().unwrap().sides[0]
            .check
            .verified
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[tokio::test]
async fn resubscription_drops_a_partial_frame_and_late_valid_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(dir.path().into(), Uuid::new_v4()));
    let (old, mut worker) = observer(&hub);
    let line = b"L,0,0,1,1,2,3,3,3,3,3,3,0,4\r\n";
    worker
        .receive(old, Arrival::now(), Ok(line[..2].to_vec()))
        .await
        .unwrap();
    let feature = worker.current(old).unwrap().feature.clone();
    worker.detach(old).unwrap();
    let new = Uuid::new_v4();
    worker.stream = Some(Stream::new(new, feature));
    hub.update(worker.epoch, |s| s.subscription = Some(new))
        .unwrap();
    worker
        .receive(old, Arrival::now(), Ok(line.to_vec()))
        .await
        .unwrap();
    worker
        .receive(new, Arrival::now(), Ok(line[2..].to_vec()))
        .await
        .unwrap();
    let stream = worker.current(new).unwrap();
    assert_eq!(stream.sequence, 1);
    assert!(
        stream
            .receiver
            .snapshot(Instant::now())
            .sides
            .iter()
            .all(|s| s.count == "0")
    );
    assert_eq!(
        worker
            .diagnostic(&hub, select(old, Side::Right), Arrival::now())
            .await,
        Err(Fault::Stale)
    );
    worker
        .receive(new, Arrival::now(), Ok(line.to_vec()))
        .await
        .unwrap();
    worker
        .diagnostic(&hub, select(new, Side::Right), Arrival::now())
        .await
        .unwrap();
    check(&mut worker, &hub, Side::Right, binding::Action::Begin)
        .await
        .unwrap();
    worker.publish(&hub);
    let view = hub.feed.latest.borrow();
    assert!(view.links[0].readings.as_ref().unwrap().conflict.is_none());
    let foot = &view.links[0].readings.as_ref().unwrap().sides[1];
    assert_eq!(foot.count, "1");
    assert!(foot.check.drop_v.is_some());
    assert!(!foot.check.verified);
}

#[tokio::test]
async fn no_notification_empty_and_stale_data_cannot_start_sampling() {
    let folder = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(
        folder.path().join("diagnostics"),
        Uuid::new_v4(),
    ));
    let (id, mut worker) = observer(&hub);
    hub.assign(worker.epoch, Some(Side::Right)).unwrap();
    worker
        .receive(id, Arrival::now(), Ok(vec![]))
        .await
        .unwrap();
    worker
        .receive(Uuid::new_v4(), Arrival::now(), Ok(vec![1]))
        .await
        .unwrap();
    assert_eq!(
        worker
            .diagnostic(&hub, start(id, Side::Right), Arrival::now())
            .await,
        Err(Fault::NoNotifications)
    );
    worker
        .receive(id, Arrival::now(), Ok(vec![1]))
        .await
        .unwrap();
    let mut future = Arrival::now();
    future.at += Duration::from_secs(6);
    assert_eq!(
        worker
            .diagnostic(&hub, start(id, Side::Right), future)
            .await,
        Err(Fault::NoNotifications)
    );
    assert!(!hub.bindings.directory.exists());
}

#[tokio::test]
async fn cancel_discard_late_callbacks_and_restart_in_new_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(dir.path().into(), Uuid::new_v4()));
    let (id, mut worker) = observer(&hub);
    worker
        .receive(id, Arrival::now(), Ok(b"fragment".to_vec()))
        .await
        .unwrap();
    assert_eq!(worker.current(id).unwrap().sequence, 1);
    assert_eq!(worker.detach(Uuid::new_v4()), Err(Fault::Stale));
    worker.detach(id).unwrap();
    worker
        .receive(id, Arrival::now(), Ok(vec![255]))
        .await
        .unwrap();
    assert!(worker.stream.is_none());
    let epoch = worker.epoch;
    hub.finish(epoch, None);
    drop(worker);
    let (next, mut new_reader) = observer(&hub);
    assert_ne!(next, id);
    assert_ne!(new_reader.epoch, epoch);
    new_reader
        .receive(id, Arrival::now(), Err(Fault::InvalidData))
        .await
        .unwrap();
    new_reader
        .receive(next, Arrival::now(), Ok(vec![0]))
        .await
        .unwrap();
    assert_eq!(new_reader.current(next).unwrap().sequence, 1);
    assert_eq!(hub.update(epoch, |_| ()), Err(Fault::Stale));
    assert_eq!(
        new_reader
            .receive(next, Arrival::now(), Err(Fault::InvalidData))
            .await,
        Err(Fault::InvalidData)
    );
}

#[tokio::test]
async fn two_sources_own_their_samples_and_disconnect_independently() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(dir.path().into(), Uuid::new_v4()));
    let (a, mut left) = observer(&hub);
    let (b, mut right) = observer(&hub);
    hub.assign(left.epoch, Some(Side::Left)).unwrap();
    assert_eq!(
        hub.assign(right.epoch, Some(Side::Left)),
        Err(Fault::Conflict)
    );
    hub.assign(right.epoch, Some(Side::Right)).unwrap();
    for (id, worker, side) in [(a, &mut left, Side::Left), (b, &mut right, Side::Right)] {
        worker
            .receive(id, Arrival::now(), Ok(vec![1]))
            .await
            .unwrap();
        worker
            .diagnostic(&hub, start(id, side), Arrival::now())
            .await
            .unwrap();
        worker
            .diagnostic(
                &hub,
                Operation::Preview {
                    subscription: id,
                    visible: false,
                },
                Arrival::now(),
            )
            .await
            .unwrap();
        assert_eq!(worker.detach(id), Err(Fault::Busy));
        assert_eq!(
            worker
                .diagnostic(&hub, start(id, side), Arrival::now())
                .await,
            Err(Fault::Busy)
        );
    }
    assert!(matches!(hub.request_close(), OnClose::Wait));
    assert_eq!(hub.change(|c| c.disconnect(None)), Err(Fault::Busy));
    left.receive(a, Arrival::now(), Ok(vec![0, 255, 13]))
        .await
        .unwrap();
    right
        .receive(b, Arrival::now(), Ok(vec![7, 8]))
        .await
        .unwrap();
    left.receive(a, Arrival::now(), Ok(vec![10])).await.unwrap();
    left.finish_sample(&hub, Arrival::now(), Some(Fault::Disconnected))
        .await
        .unwrap();
    hub.finish(left.epoch, Some(Fault::Disconnected));
    assert!(matches!(hub.request_close(), OnClose::Wait));
    right.receive(b, Arrival::now(), Ok(vec![9])).await.unwrap();
    let id = right.capture.as_ref().unwrap().status().id;
    right
        .diagnostic(&hub, Operation::Stop { sample_id: id }, Arrival::now())
        .await
        .unwrap();
    assert_eq!(
        right
            .diagnostic(&hub, Operation::Stop { sample_id: id }, Arrival::now())
            .await,
        Err(Fault::Stale)
    );
    let view = hub.feed.latest.borrow().clone();
    assert_eq!(view.recent.len(), 2);
    assert!(!view.close_blocked);
    for item in view.recent {
        assert!(item.verified && !item.complete);
        assert_eq!(item.notifications, "2");
        let contents = std::fs::read_to_string(dir.path().join(item.file)).unwrap();
        assert!(!contents.contains("private name"));
        let rows: Vec<Value> = contents
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows[0]["connectionEpoch"], item.epoch.to_string());
        assert_eq!(rows[2]["subscriptionSeq"], "2");
        if item.side == Side::Left {
            assert_eq!(rows[2]["hex"], "00FF0D");
            assert_eq!(rows[3]["hex"], "0A");
            assert_eq!(item.detail, Fault::Disconnected.message());
        } else {
            assert_eq!(rows[2]["hex"], "0708");
            assert_eq!(rows[3]["hex"], "09");
        }
    }
    assert!(matches!(hub.request_close(), OnClose::Drain));
    hub.finish(right.epoch, None);
    assert!(matches!(hub.request_close(), OnClose::Now));
}

#[tokio::test]
async fn complete_worker_recording_can_be_reviewed_without_exposing_bytes() {
    let root = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(
        root.path().join("diagnostics"),
        Uuid::new_v4(),
    ));
    let (subscription, mut worker) = observer(&hub);
    hub.assign(worker.epoch, Some(Side::Left)).unwrap();
    worker
        .receive(subscription, Arrival::now(), Ok(vec![1]))
        .await
        .unwrap();
    worker
        .diagnostic(&hub, start(subscription, Side::Left), Arrival::now())
        .await
        .unwrap();
    let sample_id = worker.capture.as_ref().unwrap().status().id;
    for step in 0..=12 {
        if step > 0 {
            worker
                .diagnostic(&hub, Operation::Mark { sample_id, step }, Arrival::now())
                .await
                .unwrap();
        }
        worker
            .receive(subscription, Arrival::now(), Ok(vec![step; 4096]))
            .await
            .unwrap();
        worker
            .receive(subscription, Arrival::now(), Ok(vec![0, 255, 13, 10]))
            .await
            .unwrap();
    }
    worker
        .diagnostic(&hub, Operation::Stop { sample_id }, Arrival::now())
        .await
        .unwrap();
    let receipt = hub.feed.latest.borrow().recent[0].clone();
    assert!(receipt.verified && receipt.complete);
    let review = crate::diagnostics::check_fixture(&hub.bindings.directory, &receipt.file, true);
    assert_eq!(review["transport"], "BLE");
    assert_eq!(review["blocks"], 26);
    assert_eq!(review["bytes"], 13 * 4100);
    assert_eq!(review["marks"], 13);
}

#[test]
fn full_queue_signals_a_gap_even_when_no_slot_remains() {
    let (tx, worker) = Worker::new(Uuid::new_v4());
    let id = Uuid::new_v4();
    for _ in 0..=QUEUE_SIZE {
        tx.notify(id, Arrival::now(), Ok(vec![0]));
    }
    assert_eq!(worker.reason(), Err(Fault::Overflow));
    tx.cancel();
    assert_eq!(worker.reason(), Err(Fault::Overflow));
}
