//! Offline lifecycle and byte-boundary tests only. No WinRT device is created.
use super::*;
use crate::ble::{
    OnClose,
    types::{Feature, Link, Mode},
};
use crate::serial::protocol::Side;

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
    link.features.push(feature);
    worker.stream = Some(Stream::new(id, epoch, link.device.id, hub));
    hub.change(|core| {
        core.controls.insert(epoch, control);
        core.view.links.push(link);
        Ok(())
    })
    .unwrap();
    (id, worker)
}

const RIGHT: &[u8] = b"L,0,0,1,1,2,3,3,3,3,3,3,3,4\r\n";
const LEFT: &[u8] = b"R,0,0,1,1,2,3,3,3,3,3,3,3,4\r\n";

#[tokio::test]
async fn independent_notifications_map_both_feet_without_manual_checks() {
    let dir = tempfile::tempdir().unwrap();
    let hub = std::sync::Arc::new(Hub::new(binding::Bindings::new(
        dir.path().to_owned(),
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
    right
        .receive(a, Arrival::now(), Ok(RIGHT.to_vec()))
        .unwrap();
    right.publish(&hub);
    assert!(hub.trial_device(Side::R).is_some());
    assert!(hub.trial_device(Side::L).is_none());
    left.receive(b, Arrival::now(), Ok(LEFT.to_vec())).unwrap();
    left.publish(&hub);
    assert!(hub.feed.latest.borrow().dual_ready);
    assert!(hub.trial_device(Side::L).is_some());
    right.receive(a, Arrival::now(), Ok(LEFT.to_vec())).unwrap();
    right.publish(&hub);
    assert!(!hub.feed.latest.borrow().dual_ready);
    assert!(hub.trial_device(Side::R).is_none());
    assert!(hub.trial_device(Side::L).is_some());
    assert!(
        hub.feed.latest.borrow().links[0]
            .readings
            .as_ref()
            .unwrap()
            .conflict
            .is_some()
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    assert!(matches!(hub.request_close(), OnClose::Drain));
    for worker in [left, right] {
        let epoch = worker.epoch;
        drop(worker);
        hub.finish(epoch, None);
    }
    hub.drained().await;
    assert!(matches!(hub.request_close(), OnClose::Now));
}

#[test]
fn duplicate_sources_cannot_take_a_side_or_invent_a_pair() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(
        dir.path().to_owned(),
        Uuid::new_v4(),
    ));
    let (a, mut first) = observer(&hub);
    let (b, mut second) = observer(&hub);
    for (id, worker) in [(a, &mut first), (b, &mut second)] {
        worker
            .receive(id, Arrival::now(), Ok(RIGHT.to_vec()))
            .unwrap();
        worker.publish(&hub);
    }
    let overview = hub.feed.latest.borrow().clone();
    assert!(!overview.dual_ready);
    assert_eq!(overview.links[0].live_side(), Some(Side::R));
    assert!(
        overview.links[1]
            .readings
            .as_ref()
            .unwrap()
            .conflict
            .is_some()
    );
    assert!(overview.links[1].live_side().is_none());
    assert!(hub.trial_device(Side::L).is_none());
    assert!(hub.trial_device(Side::R).is_some());
}

#[test]
fn resubscription_drops_a_partial_frame_and_late_valid_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(binding::Bindings::new(
        dir.path().to_owned(),
        Uuid::new_v4(),
    ));
    let (old, mut worker) = observer(&hub);
    let device = hub.feed.latest.borrow().links[0].device.id;
    worker
        .receive(old, Arrival::now(), Ok(RIGHT[..2].to_vec()))
        .unwrap();
    assert_eq!(worker.detach(Uuid::new_v4()), Err(Fault::Stale));
    worker.detach(old).unwrap();
    worker.receive(old, Arrival::now(), Ok(vec![255])).unwrap();
    assert!(worker.stream.is_none());
    let new = Uuid::new_v4();
    worker.stream = Some(Stream::new(new, worker.epoch, device, &hub));
    hub.update(worker.epoch, |s| s.subscription = Some(new))
        .unwrap();
    worker
        .receive(old, Arrival::now(), Ok(RIGHT.to_vec()))
        .unwrap();
    worker
        .receive(new, Arrival::now(), Ok(RIGHT[2..].to_vec()))
        .unwrap();
    worker.publish(&hub);
    assert!(worker.current(old).is_err());
    assert!(hub.trial_device(Side::R).is_none());
    worker
        .receive(new, Arrival::now(), Ok(RIGHT.to_vec()))
        .unwrap();
    worker.publish(&hub);
    assert!(hub.trial_device(Side::R).is_some());
    assert_eq!(
        hub.feed.latest.borrow().links[0]
            .readings
            .as_ref()
            .unwrap()
            .sides[1]
            .count,
        "1"
    );
    let epoch = worker.epoch;
    drop(worker);
    hub.finish(epoch, None);
    let (next, mut worker) = observer(&hub);
    assert_ne!(worker.epoch, epoch);
    assert_eq!(hub.update(epoch, |_| ()), Err(Fault::Stale));
    worker
        .receive(new, Arrival::now(), Err(Fault::InvalidData))
        .unwrap();
    assert_eq!(
        worker.receive(next, Arrival::now(), Err(Fault::InvalidData)),
        Err(Fault::InvalidData)
    );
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
