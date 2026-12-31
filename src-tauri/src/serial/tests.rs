use super::*;
use tokio::io::AsyncWriteExt;

pub(super) fn config() -> Config {
    serde_json::from_str(
        r#"{
        "baudRate":512000,"dataBits":"Eight","parity":"None","stopBits":"One","flowControl":"None"
    }"#,
    )
    .unwrap()
}

fn test_service() -> Service {
    Service::new(binding::Bindings::new(
        std::env::temp_dir().join(Uuid::new_v4().to_string()),
        Uuid::new_v4(),
    ))
}

fn source() -> Port {
    Port {
        name: "offline".into(),
        description: "unit test input".into(),
    }
}

#[tokio::test]
async fn reader_and_commands_share_one_stream_and_reject_old_epoch() {
    let service = Arc::new(test_service());
    let mut worker = service
        .begin(Uuid::new_v4(), source(), config())
        .unwrap()
        .unwrap();
    let epoch = worker.epoch;
    let (mut wire, mut port) = tokio::io::duplex(512);
    let owner = service.clone();
    let handle = tokio::spawn(async move {
        let result = worker.read(&owner, &mut port, |_| true).await;
        owner.finish(epoch, result);
    });
    let query = rate::Request {
        side: protocol::Side::R,
        hz: 100,
        ticket: Uuid::new_v4(),
    };
    assert!(matches!(
        service.dispatch(Uuid::new_v4(), Request::Rate(query)),
        Err(Fault::Stale)
    ));
    assert_eq!(
        service
            .dispatch(epoch, Request::Rate(query))
            .unwrap()
            .await
            .unwrap(),
        Err(Fault::RateGuard)
    );
    let line = "L,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,3.80\r\n";
    wire.write_all(line.repeat(2).as_bytes()).await.unwrap();
    observe(&service, |p| p.total_blocks == "1").await;
    let query = rate::Request {
        ticket: current_ticket(&service),
        ..query
    };
    service
        .dispatch(epoch, Request::Rate(query))
        .unwrap()
        .await
        .unwrap()
        .unwrap();
    let mut read = [0; 7];
    time::timeout(Duration::from_secs(2), wire.read_exact(&mut read))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&read, b"RATE?\r\n");
    wire.write_all(b"RATE=5").await.unwrap();
    observe(&service, |p| p.total_blocks == "2").await;
    wire.write_all(b"0\r\n").await.unwrap();
    observe(&service, |p| p.total_blocks == "3").await;
    let status = serde_json::to_value(service.feed.latest.borrow().clone()).unwrap();
    assert_eq!(status["rate"]["state"], "setting");
    assert!(status["rate"]["ticket"].is_null());
    assert_eq!(status["rate"]["target"], "R");
    assert_eq!(status["readings"]["sides"][1]["count"], "2");
    let mut command = [0; 10];
    time::timeout(Duration::from_secs(2), wire.read_exact(&mut command))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&command, b"RATE=100\r\n");
    wire.write_all(b"ERR RATE\r\n").await.unwrap();
    observe(&service, |p| p.total_blocks == "4").await;
    let status = serde_json::to_value(service.feed.latest.borrow().clone()).unwrap();
    assert_eq!(status["rate"]["state"], "rejected");
    service.shutdown();
    handle.await.unwrap();
    assert!(service.dispatch(epoch, Request::Rate(query)).is_err());
}

#[test]
fn settings_are_strict_and_validated_before_any_open() {
    let settings = config();
    assert_eq!(settings.validate(), Ok(()));
    assert_eq!(
        Config {
            baud_rate: 0,
            ..settings
        }
        .validate(),
        Err(Fault::Config)
    );
    assert_eq!(
        Config {
            data_bits: tokio_serial::DataBits::Five,
            stop_bits: tokio_serial::StopBits::Two,
            ..settings
        }
        .validate(),
        Err(Fault::Config)
    );
    let mut input = serde_json::to_value(settings).unwrap();
    input["side"] = "left".into();
    assert!(serde_json::from_value::<Config>(input).is_err());
}

#[test]
fn concurrent_open_and_stale_callbacks_cannot_take_over_a_reconnection() {
    let service = test_service();
    let id = Uuid::new_v4();
    let begin = |request| service.begin(request, source(), config());
    let first = begin(id).unwrap().unwrap();
    assert!(begin(id).unwrap().is_none());
    assert!(matches!(begin(Uuid::new_v4()), Err(Fault::Active)));
    service.disconnect(Some(first.epoch)).unwrap();
    assert!(matches!(begin(Uuid::new_v4()), Err(Fault::Active)));
    service.publish(first.epoch, |s| s.phase = Phase::Connected);
    assert_eq!(
        service.feed.latest.borrow().as_ref().unwrap().phase,
        Phase::Closing
    );
    service.finish(first.epoch, Ok(()));
    let next = begin(Uuid::new_v4()).unwrap().unwrap();
    assert_ne!(next.epoch, first.epoch);
    service.publish(first.epoch, |s| s.phase = Phase::Failed);
    service.finish(first.epoch, Err(Fault::Lost));
    assert_eq!(service.set_preview(first.epoch, false), Err(Fault::Stale));
    assert_eq!(service.disconnect(Some(first.epoch)), Err(Fault::Stale));
    let current = service.feed.latest.borrow().clone().unwrap();
    assert_eq!(current.phase, Phase::Opening);
    assert_eq!(current.epoch, next.epoch);
    assert!(current.preview.is_none());
}

async fn observe(service: &Service, condition: impl Fn(&Preview) -> bool) -> Preview {
    let mut rx = service.feed.latest.subscribe();
    let value = time::timeout(
        Duration::from_secs(3),
        rx.wait_for(|s| {
            s.as_ref()
                .and_then(|s| s.preview.as_ref())
                .is_some_and(&condition)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    value.as_ref().unwrap().preview.clone().unwrap()
}

#[tokio::test]
async fn split_reads_preview_toggle_and_shutdown_use_the_actual_reader_loop() {
    // Exercise the byte consumer without a COM device, driver or application fixture.
    let service = Arc::new(test_service());
    let mut worker = service
        .begin(Uuid::new_v4(), source(), config())
        .unwrap()
        .unwrap();
    let epoch = worker.epoch;
    let (mut write, mut read) = tokio::io::duplex(120);
    let owner = service.clone();
    let handle = tokio::spawn(async move {
        let result = worker.read(&owner, &mut read, |_| true).await;
        owner.finish(epoch, result);
        result
    });
    let address = ["00"; 6].join(":");
    write
        .write_all(format!("{address} CON").as_bytes())
        .await
        .unwrap();
    observe(&service, |s| s.total_blocks == "1").await;
    write.write_all(b"NECTED 0\r\n").await.unwrap();
    let s = observe(&service, |s| s.notices == "1").await;
    assert_eq!(s.blocks.len(), 2);
    service.set_preview(epoch, false).unwrap();
    observe(&service, |s| !s.visible).await;
    write.write_all(b"unverified\r\n").await.unwrap();
    let hidden = observe(&service, |s| s.total_blocks == "3").await;
    assert!(hidden.blocks.is_empty());
    service.set_preview(epoch, true).unwrap();
    assert!(observe(&service, |s| s.visible).await.blocks.is_empty());
    service.shutdown();
    assert_eq!(
        time::timeout(Duration::from_secs(1), handle)
            .await
            .unwrap()
            .unwrap(),
        Ok(())
    );
    assert_eq!(
        service.feed.latest.borrow().as_ref().unwrap().phase,
        Phase::Disconnected
    );
}

#[tokio::test]
async fn driver_loss_and_eof_are_visible_and_release_the_slot() {
    let service = test_service();
    for live in [false, true] {
        let mut reader = service
            .begin(Uuid::new_v4(), source(), config())
            .unwrap()
            .unwrap();
        let result = reader
            .read(&service, &mut tokio::io::empty(), |_| live)
            .await;
        assert_eq!(result, Err(Fault::Lost));
        service.finish(reader.epoch, result);
        let snapshot = service.feed.latest.borrow().clone().unwrap();
        assert_eq!(snapshot.phase, Phase::Failed);
        assert_eq!(snapshot.error.unwrap().code, "SERIAL_LOST");
    }
}

#[tokio::test]
async fn reconnect_has_no_old_bytes_or_partial_notice() {
    let service = Arc::new(test_service());
    let mut previous_epoch = None;
    let start = format!("{} CON", ["00"; 6].join(":"));
    for bytes in [start.as_bytes(), b"NECTED 0\r\n"] {
        let mut worker = service
            .begin(Uuid::new_v4(), source(), config())
            .unwrap()
            .unwrap();
        let epoch = worker.epoch;
        assert_ne!(previous_epoch, Some(epoch));
        previous_epoch = Some(epoch);
        let (mut writer, mut reader) = tokio::io::duplex(64);
        let owner = service.clone();
        let task = tokio::spawn(async move {
            let result = worker.read(&owner, &mut reader, |_| true).await;
            owner.finish(epoch, result);
        });
        writer.write_all(bytes).await.unwrap();
        let view = observe(&service, |p| !p.blocks.is_empty()).await;
        assert_eq!(view.notices, "0");
        assert_eq!(view.total_blocks, "1");
        assert_eq!(view.total_bytes, bytes.len().to_string());
        service.disconnect(Some(epoch)).unwrap();
        time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
    }
}

fn current_ticket(service: &Service) -> Uuid {
    let view = serde_json::to_value(status(service).rate).unwrap();
    serde_json::from_value(view["ticket"].clone()).unwrap()
}

fn status(service: &Service) -> Status {
    service.feed.latest.borrow().clone().unwrap()
}

async fn command(service: &Service, epoch: Uuid, request: Request) -> Result<(), Fault> {
    time::timeout(Duration::from_secs(3), service.dispatch(epoch, request)?)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn startup_tail_recovers_but_a_later_missing_label_leaves_only_raw_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    let service = Arc::new(Service::new(binding::Bindings::new(
        root.path().join("原始"),
        Uuid::new_v4(),
    )));
    let mut worker = service
        .begin(Uuid::new_v4(), source(), config())
        .unwrap()
        .unwrap();
    let epoch = worker.epoch;
    let (mut writer, mut reader) = tokio::io::duplex(512);
    service.publish(epoch, |s| s.phase = Phase::Connected);
    let owner = service.clone();
    let task = tokio::spawn(async move {
        let result = worker.read(&owner, &mut reader, |_| true).await;
        owner.finish(epoch, result);
    });
    let line = b"L,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.000000,4.00\r\n";
    let data = [&line[2..], line, line].concat();
    writer.write_all(&data).await.unwrap();
    observe(&service, |p| p.total_blocks == "1").await;
    let before = status(&service);
    let view = before.readings.unwrap();
    assert_eq!(view.invalid, "1");
    assert!(view.conflict.is_none() && view.last_error.is_none());
    assert_eq!(view.sides[1].count, "2");
    assert!(view.sides[1].check.receipt.is_some());
    assert!(view.sides[0].check.receipt.is_none());
    assert!(!root.path().join("原始").exists());
    writer.write_all(&data).await.unwrap();
    observe(&service, |p| p.total_blocks == "2").await;
    let blocked = status(&service);
    let view = blocked.readings.unwrap();
    assert!(view.conflict.is_some() && !view.dual_ready);
    assert!(view.sides[1].check.receipt.is_none() && view.sides[1].latest.is_none());
    assert_eq!(view.sides[1].count, "4");
    assert!(view.sides[1].diagnostic.is_some() && view.sides[0].diagnostic.is_none());
    let verify = Request::Configure(binding::Request {
        side: protocol::Side::R,
        ticket: view.sides[1].check.ticket,
        action: binding::Action::SetLayout { layout: None },
    });
    assert!(matches!(
        command(&service, epoch, verify).await,
        Err(Fault::Binding(_))
    ));
    let write = Request::Rate(rate::Request {
        side: protocol::Side::R,
        hz: 50,
        ticket: Uuid::new_v4(),
    });
    assert_eq!(command(&service, epoch, write).await, Err(Fault::RateGuard));
    assert!(service.trial_device(protocol::Side::R).is_none());
    assert!(!service.bindings.directory.exists());
    service.disconnect(Some(epoch)).unwrap();
    time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn changing_ports_drops_the_old_half_frame_and_rejects_stale_configuration() {
    let service = Arc::new(test_service());
    let row = b"L,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.000000,4.00\r\n";
    let verify = |ticket| {
        Request::Configure(binding::Request {
            side: protocol::Side::R,
            action: binding::Action::SetLayout { layout: None },
            ticket,
        })
    };
    let mut old = None;
    for name in ["COM1", "COM2"] {
        let port = Port {
            name: name.into(),
            ..source()
        };
        let mut worker = service
            .begin(Uuid::new_v4(), port, config())
            .unwrap()
            .unwrap();
        let epoch = worker.epoch;
        let (mut writer, mut reader) = tokio::io::duplex(512);
        let owner = service.clone();
        let task = tokio::spawn(async move {
            let result = worker.read(&owner, &mut reader, |_| true).await;
            owner.finish(epoch, result);
        });
        if let Some((previous, token)) = old {
            writer.write_all(&row[14..]).await.unwrap();
            observe(&service, |p| p.total_blocks == "1").await;
            let readings = status(&service).readings.unwrap();
            assert!(
                readings
                    .sides
                    .iter()
                    .all(|s| s.latest.is_none() && s.check.receipt.is_none())
            );
            assert_eq!(
                command(&service, previous, verify(token)).await,
                Err(Fault::Stale)
            );
            writer
                .write_all(b"R,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,4.00\r\n")
                .await
                .unwrap();
            observe(&service, |p| p.total_blocks == "2").await;
            writer.write_all(row).await.unwrap();
            observe(&service, |p| p.total_blocks == "3").await;
            assert!(matches!(
                command(&service, epoch, verify(token)).await,
                Err(Fault::Binding(_))
            ));
            let view = status(&service).readings.unwrap();
            assert!(view.dual_ready && view.sides.iter().all(|s| s.count == "1"));
            writer.write_all(&row[2..]).await.unwrap();
            observe(&service, |p| p.total_blocks == "4").await;
            let after = status(&service);
            assert!(after.readings.unwrap().conflict.is_some());
            assert!(!service.bindings.directory.exists());
        } else {
            writer
                .write_all(&[&row[..], &row[..14]].concat())
                .await
                .unwrap();
            observe(&service, |p| p.total_blocks == "1").await;
            let ticket = status(&service).readings.unwrap().sides[1].check.ticket;
            command(&service, epoch, verify(ticket)).await.unwrap();
            let view = status(&service).readings.unwrap();
            assert!(view.sides[1].check.receipt.is_some() && view.sides[0].latest.is_none());
            old = Some((epoch, view.sides[1].check.ticket));
        }
        service.disconnect(Some(epoch)).unwrap();
        time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[test]
fn removed_actions_and_injected_frequency_commands_are_rejected() {
    let id = Uuid::new_v4();
    for action in [
        serde_json::json!({"type":"sample","epoch":id,"request":{"type":"stop","sampleId":id}}),
        serde_json::json!({"type":"verify","epoch":id,"request":{"type":"begin"}}),
        serde_json::json!({"type":"rate","epoch":id,"request":{"type":"query","isolated":true,"side":"R"}}),
        serde_json::json!({"type":"rate","epoch":id,"request":{"side":"R","ticket":id,"hz":50,"text":"RATE=300"}}),
    ] {
        assert!(serde_json::from_value::<Action>(action).is_err());
    }
    let valid =
        serde_json::json!({"type":"rate","epoch":id,"request":{"side":"R","ticket":id,"hz":50}});
    assert!(serde_json::from_value::<Action>(valid).is_ok());
}

#[tokio::test]
async fn dual_traffic_in_query_reply_block_prevents_the_write() {
    let service = Arc::new(test_service());
    let mut worker = service
        .begin(Uuid::new_v4(), source(), config())
        .unwrap()
        .unwrap();
    let epoch = worker.epoch;
    service.publish(epoch, |view| {
        view.phase = Phase::Connected;
        view.actual = Some(config());
    });
    let owner = service.clone();
    let (mut wire, mut port) = tokio::io::duplex(1024);
    let task = tokio::spawn(async move {
        let result = worker.read(&owner, &mut port, |_| true).await;
        owner.finish(epoch, result);
    });
    let row=b"L,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.000000,4.00\r\n";
    wire.write_all(&row.repeat(2)).await.unwrap();
    observe(&service, |p| p.total_blocks == "1").await;
    assert!(service.trial_device(protocol::Side::R).is_some());
    let ticket = current_ticket(&service);
    let request = rate::Request {
        side: protocol::Side::R,
        hz: 37,
        ticket,
    };
    command(&service, epoch, Request::Rate(request))
        .await
        .unwrap();
    assert!(service.trial_device(protocol::Side::R).is_none());
    let mut query = [0; 7];
    time::timeout(Duration::from_secs(2), wire.read_exact(&mut query))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&query, b"RATE?\r\n");
    wire.write_all(&[b"RATE=100\r\nR".as_slice(), &row[1..]].concat())
        .await
        .unwrap();
    observe(&service, |p| p.total_blocks == "2").await;
    let view = status(&service);
    assert!(view.readings.unwrap().dual_ready);
    assert!(serde_json::to_value(view.rate).unwrap()["ticket"].is_null());
    assert!(
        time::timeout(Duration::from_millis(100), wire.read_u8())
            .await
            .is_err()
    );
    service.shutdown();
    task.await.unwrap();
}
