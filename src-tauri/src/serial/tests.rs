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
    let query = rate::Request::Query {
        side: protocol::Side::R,
        isolated: true,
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
    assert_eq!(status["rate"]["confirmedHz"], 50);
    assert_eq!(status["rate"]["target"], "R");
    assert_eq!(status["readings"]["sides"][1]["count"], "2");
    let ticket = serde_json::from_value(status["rate"]["ticket"].clone()).unwrap();
    service
        .dispatch(
            epoch,
            Request::Rate(rate::Request::Set {
                side: protocol::Side::R,
                isolated: true,
                hz: 100,
                ticket,
            }),
        )
        .unwrap()
        .await
        .unwrap()
        .unwrap();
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

fn start_sample(ticket: Uuid, mode: capture::Mode) -> Request {
    Request::Sample(capture::Request::Start {
        ticket,
        mode,
        confirmed: true,
        hardware: "RF-BM-2642".into(),
        firmware: "".into(),
    })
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
    assert!(before.sample.available.allows(capture::Mode::Right));
    let begin = Request::Verify(binding::Request {
        side: protocol::Side::R,
        ticket: view.sides[1].check.ticket,
        action: binding::Action::Begin,
    });
    command(&service, epoch, begin).await.unwrap();
    assert!(
        status(&service).readings.unwrap().sides[1]
            .check
            .drop_v
            .is_some()
    );

    writer.write_all(&data).await.unwrap();
    observe(&service, |p| p.total_blocks == "2").await;
    let blocked = status(&service);
    let view = blocked.readings.unwrap();
    assert!(view.conflict.is_some() && !view.dual_ready);
    assert!(view.sides[1].check.drop_v.is_none() && view.sides[1].latest.is_none());
    assert_eq!(view.sides[1].count, "4");
    assert!(view.sides[1].diagnostic.is_some() && view.sides[0].diagnostic.is_none());
    assert!(blocked.sample.available.raw && blocked.sample.available.guided.is_none());
    let verify = Request::Verify(binding::Request {
        side: protocol::Side::R,
        ticket: view.sides[1].check.ticket,
        action: binding::Action::Begin,
    });
    assert!(matches!(
        command(&service, epoch, verify).await,
        Err(Fault::Binding(_))
    ));
    let guided = start_sample(blocked.sample.ticket, capture::Mode::Right);
    assert_eq!(command(&service, epoch, guided).await, Err(Fault::NoSource));
    let write = Request::Rate(rate::Request::Set {
        side: protocol::Side::R,
        isolated: true,
        ticket: Uuid::new_v4(),
        hz: 50,
    });
    assert_eq!(command(&service, epoch, write).await, Err(Fault::RateGuard));
    let query = Request::Rate(rate::Request::Query {
        side: protocol::Side::R,
        isolated: true,
    });
    assert_eq!(command(&service, epoch, query).await, Err(Fault::RateGuard));
    // A new fault and good rows can arrive while the operator opens the dialog.
    // Keep the first cause, without adding pre-start bytes to the recording.
    writer
        .write_all(b"X,1,2,3,4,5,6,7,8,9,10,11,12,13\r\n")
        .await
        .unwrap();
    observe(&service, |p| p.total_blocks == "3").await;
    assert!(!service.bindings.directory.exists());
    command(
        &service,
        epoch,
        start_sample(blocked.sample.ticket, capture::Mode::Raw),
    )
    .await
    .unwrap();
    let sample_id = status(&service).sample.recording.unwrap().id;
    writer.write_all(line).await.unwrap();
    observe(&service, |p| p.total_blocks == "4").await;
    command(
        &service,
        epoch,
        Request::Sample(capture::Request::Stop { sample_id }),
    )
    .await
    .unwrap();
    let sample = status(&service).sample;
    let receipt = &sample.recent[0];
    assert!(receipt.verified && !receipt.complete);
    assert_eq!(receipt.bytes, line.len().to_string());
    let text = std::fs::read_to_string(service.bindings.directory.join(&receipt.file)).unwrap();
    let rows = text
        .lines()
        .map(|r| serde_json::from_str::<serde_json::Value>(r).unwrap())
        .collect::<Vec<_>>();
    let evidence = &rows[0]["priorConflict"];
    assert_eq!(
        evidence["trigger"]["shape"],
        format!("{}#.##", "#.######,".repeat(12))
    );
    assert_eq!(
        evidence["trigger"]["framesLR"],
        serde_json::json!(["0", "2"])
    );
    assert_eq!(
        evidence["previous"]["framesLR"],
        serde_json::json!(["0", "0"])
    );
    assert_eq!(rows[0]["precedingBlock"], "3");
    assert_eq!(rows[2]["hex"], crate::diagnostics::hex(line));
    assert_eq!(rows.last().unwrap()["invalid"], "0");
    service.disconnect(Some(epoch)).unwrap();
    time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn changing_ports_drops_the_old_half_frame_and_rejects_old_confirmations() {
    let service = Arc::new(test_service());
    let row = b"L,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.000000,4.00\r\n";
    let verify = |ticket| {
        Request::Verify(binding::Request {
            side: protocol::Side::R,
            action: binding::Action::Begin,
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
                    .all(|s| s.latest.is_none() && s.check.drop_v.is_none())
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
            assert!(!view.dual_ready && view.sides.iter().all(|s| s.count == "1"));
            writer.write_all(&row[2..]).await.unwrap();
            observe(&service, |p| p.total_blocks == "4").await;
            let after = status(&service);
            assert!(after.readings.unwrap().conflict.is_some());
            assert!(after.sample.available.guided.is_none() && after.sample.available.raw);
        } else {
            writer
                .write_all(&[&row[..], &row[..14]].concat())
                .await
                .unwrap();
            observe(&service, |p| p.total_blocks == "1").await;
            let ticket = status(&service).readings.unwrap().sides[1].check.ticket;
            command(&service, epoch, verify(ticket)).await.unwrap();
            let view = status(&service).readings.unwrap();
            assert!(view.sides[1].check.drop_v.is_some() && view.sides[0].latest.is_none());
            old = Some((epoch, view.sides[1].check.ticket));
        }
        service.disconnect(Some(epoch)).unwrap();
        time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn reader_records_despite_hidden_preview_and_rejects_stale_actions() {
    use capture::{Mode, Request as Sample};
    let root = tempfile::tempdir().unwrap();
    let service = Arc::new(Service::new(binding::Bindings::new(
        root.path().join("原始"),
        Uuid::new_v4(),
    )));
    let hub = crate::ble::Hub::new(service.bindings.clone());
    let mut worker = service
        .begin(Uuid::new_v4(), source(), config())
        .unwrap()
        .unwrap();
    let epoch = worker.epoch;
    let (mut wire, mut port) = tokio::io::duplex(4096);
    service.publish(epoch, |s| s.phase = Phase::Connected);
    let owner = service.clone();
    let handle = tokio::spawn(async move {
        let result = worker.read(&owner, &mut port, |_| true).await;
        owner.finish(epoch, result);
        result
    });
    let ticket = status(&service).sample.ticket;
    let left = "R,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,3.82\r\n";
    let query = rate::Request::Query {
        side: protocol::Side::L,
        isolated: true,
    };
    assert_eq!(
        command(&service, epoch, start_sample(ticket, Mode::Raw)).await,
        Err(Fault::NoSource)
    );
    wire.write_all(left.repeat(2).as_bytes()).await.unwrap();
    observe(&service, |p| p.total_blocks == "1").await;
    for mode in [Mode::Both, Mode::Right] {
        assert_eq!(
            command(&service, epoch, start_sample(ticket, mode)).await,
            Err(Fault::NoSource)
        );
    }
    assert_eq!(
        command(
            &service,
            epoch,
            Request::Sample(Sample::Start {
                ticket,
                mode: Mode::Left,
                confirmed: false,
                hardware: "".into(),
                firmware: "".into(),
            })
        )
        .await,
        Err(Fault::NoSource)
    );
    command(&service, epoch, Request::Rate(query))
        .await
        .unwrap();
    let mut sent = [0; 7];
    wire.read_exact(&mut sent).await.unwrap();
    assert_eq!(sent, *b"RATE?\r\n");
    assert_eq!(
        command(&service, epoch, start_sample(ticket, Mode::Left)).await,
        Err(Fault::NoSource)
    );
    wire.write_all(b"RATE=100\r\n").await.unwrap();
    observe(&service, |p| p.total_blocks == "2").await;
    assert!(serde_json::to_value(status(&service)).unwrap()["rate"]["ticket"].is_string());
    assert!(!service.bindings.directory.exists());
    command(&service, epoch, start_sample(ticket, Mode::Left))
        .await
        .unwrap();
    let view = status(&service);
    assert!(serde_json::to_value(&view).unwrap()["rate"]["ticket"].is_null());
    let sample_id = view.sample.recording.unwrap().id;
    assert!(matches!(
        service.request_close(&hub),
        crate::ble::OnClose::Wait
    ));
    assert!(status(&service).sample.close_blocked);
    assert_eq!(service.disconnect(Some(epoch)), Err(Fault::Recording));
    assert_eq!(
        command(&service, epoch, Request::Rate(query)).await,
        Err(Fault::Recording)
    );
    assert_eq!(
        command(&service, epoch, start_sample(ticket, Mode::Left)).await,
        Err(Fault::Recording)
    );
    assert_eq!(
        command(
            &service,
            epoch,
            Request::Sample(Sample::Stop {
                sample_id: Uuid::new_v4()
            })
        )
        .await,
        Err(Fault::Stale)
    );
    service.set_preview(epoch, false).unwrap();
    observe(&service, |p| !p.visible).await;
    let body = left.repeat(30);
    wire.write_all(body.as_bytes()).await.unwrap();
    let preview = observe(&service, |p| p.total_blocks == "3").await;
    assert!(preview.blocks.is_empty());
    let mark = || Request::Sample(Sample::Mark { sample_id, step: 1 });
    command(&service, epoch, mark()).await.unwrap();
    assert_eq!(
        command(&service, epoch, mark()).await,
        Err(Fault::BadMarker)
    );
    let stop = || Request::Sample(Sample::Stop { sample_id });
    command(&service, epoch, stop()).await.unwrap();
    let view = status(&service).sample;
    assert!(!view.close_blocked && !view.saving && view.recording.is_none());
    assert_eq!(view.recent.len(), 1);
    let receipt = &view.recent[0];
    assert_eq!(receipt.frames, ["30", "0"]);
    assert_eq!(receipt.bytes, body.len().to_string());
    assert!(receipt.verified && !receipt.complete);
    let text = std::fs::read_to_string(service.bindings.directory.join(&receipt.file)).unwrap();
    let block: serde_json::Value = serde_json::from_str(text.lines().nth(2).unwrap()).unwrap();
    assert_eq!(block["streamBlock"], "3");
    assert_eq!(block["rowEnds"][0][1], "R");
    assert_eq!(block["hex"], crate::diagnostics::hex(body.as_bytes()));
    assert_eq!(command(&service, epoch, stop()).await, Err(Fault::Stale));
    assert_eq!(
        command(&service, epoch, start_sample(ticket, Mode::Left)).await,
        Err(Fault::Stale)
    );
    assert_eq!(service.bindings.directory.read_dir().unwrap().count(), 1);
    assert!(matches!(
        service.request_close(&hub),
        crate::ble::OnClose::Now
    ));
    assert_eq!(handle.await.unwrap(), Ok(()));
    assert!(matches!(
        service.begin(Uuid::new_v4(), source(), config()),
        Err(Fault::Stale)
    ));
}

#[tokio::test]
async fn unexpected_disconnect_saves_only_that_epoch_and_retains_receipts() {
    use capture::Mode;
    let root = tempfile::tempdir().unwrap();
    let service = Arc::new(Service::new(binding::Bindings::new(
        root.path().join("本地"),
        Uuid::new_v4(),
    )));
    let mut previous = None;
    for (index, mode) in [Mode::Raw, Mode::Both].into_iter().enumerate() {
        let mut worker = service
            .begin(Uuid::new_v4(), source(), config())
            .unwrap()
            .unwrap();
        let epoch = worker.epoch;
        assert_eq!(worker.previous_epoch, previous);
        if let Some(old) = previous {
            assert!(matches!(
                service.dispatch(old, start_sample(status(&service).sample.ticket, mode)),
                Err(Fault::Stale)
            ));
        }
        let (mut wire, mut port) = tokio::io::duplex(4096);
        service.publish(epoch, |s| s.phase = Phase::Connected);
        let owner = service.clone();
        let handle = tokio::spawn(async move {
            let result = worker.read(&owner, &mut port, |_| true).await;
            owner.finish(epoch, result);
            result
        });
        let data: &[u8] = if mode == Mode::Raw {
            b"\x00x\xff\r\n"
        } else {
            b"R,0.000000,0.000000,0.000000,0.000000,0.000000,0.000000,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,3.90\r\nL,0.000000,0.000000,0.000000,0.000000,0.000000,0.000000,6.000000,5.000000,4.000000,3.000000,2.000000,1.000000,3.80\r\n"
        };
        wire.write_all(data).await.unwrap();
        observe(&service, |s| s.total_blocks == "1").await;
        command(
            &service,
            epoch,
            start_sample(status(&service).sample.ticket, mode),
        )
        .await
        .unwrap();
        wire.write_all(data).await.unwrap();
        wire.shutdown().await.unwrap();
        assert_eq!(handle.await.unwrap(), Err(Fault::Lost));
        let view = status(&service);
        assert_eq!(view.phase, Phase::Failed);
        assert_eq!(view.sample.recent.len(), index + 1);
        assert!(view.sample.recording.is_none() && !view.sample.saving);
        let receipt = &view.sample.recent[0];
        assert!(!receipt.complete && receipt.verified);
        assert_eq!(receipt.epoch, epoch);
        assert_eq!(receipt.bytes, data.len().to_string());
        let rows = std::fs::read_to_string(service.bindings.directory.join(&receipt.file)).unwrap();
        assert!(rows.contains("SERIAL_LOST"));
        assert!(rows.contains(&crate::diagnostics::hex(data)));
        previous = Some(epoch);
    }
}

#[test]
fn sampling_commands_are_typed_and_never_accept_paths_or_sample_bytes() {
    let epoch = Uuid::new_v4();
    let mut valid = serde_json::json!({
        "type":"sample","epoch":epoch,
        "request":{"type":"start","ticket":Uuid::new_v4(),"confirmed":true,"mode":"left","hardware":"","firmware":""}
    });
    assert!(serde_json::from_value::<Action>(valid.clone()).is_ok());
    for field in [
        "path",
        "address",
        "payload",
        "bytes",
        "frames",
        "sideVerified",
    ] {
        let mut bad = valid.clone();
        bad["request"][field] = "untrusted".into();
        assert!(serde_json::from_value::<Action>(bad).is_err());
    }
    for request in [
        serde_json::json!({"type":"mark","sampleId":epoch,"step":1}),
        serde_json::json!({"type":"stop","sampleId":epoch}),
    ] {
        valid["request"] = request;
        assert!(serde_json::from_value::<Action>(valid.clone()).is_ok());
    }
}
