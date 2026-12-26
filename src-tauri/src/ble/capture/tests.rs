use super::*;
use crate::ble::types::Mode;
use crate::diagnostics::verify_file;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{Duration, UNIX_EPOCH};

fn source() -> Source {
    Source {
        host: Uuid::new_v4(),
        origin: Instant::now(),
        device: Uuid::new_v4(),
        epoch: Uuid::new_v4(),
        subscription: Uuid::new_v4(),
        side: Side::Right,
        feature: Feature {
            id: Uuid::new_v4(),
            service: Uuid::new_v4(),
            characteristic: Uuid::new_v4(),
            handle: 27,
            mode: Mode::Indicate,
        },
    }
}

fn read_back(root: &Path, receipt: &Receipt) -> Vec<Value> {
    let data = std::fs::read_to_string(root.join(&receipt.file)).unwrap();
    assert!(data.ends_with('\n'));
    data.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn review_preserves_notification_boundaries_clocks_and_recovery() {
    use crate::ble::review::{inspect, list};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let identity = source();
    let origin = identity.origin;
    let at = |n: u64| Arrival {
        at: origin + Duration::from_millis(n),
        wall: UNIX_EPOCH + Duration::from_millis(1800000000000 + n),
    };
    let mut sample = Capture::begin(root, identity, "", "", at(0)).await.unwrap();
    let id = sample.status().id;
    let good = "L,-1,2,-3,4,-5,6,3,2,1,3.5,2.5,0.21,4.49\r\n";
    let notice = format!("{} CONNECTED 0\r\n", ["00"; 6].join(":"));
    let chunks = [
        format!("{notice}{}", &good[..good.len() - 1]),
        format!("\n{good}bad\r\n{good}"),
        "L,1,2\r\n".into(),
        good.replace(",1,", ",,"),
        good.replace(",2,", ",NaN,"),
        "x".repeat(4096),
        format!("tail\r\n{good}"),
        "1,2,3,4,5,6,7,8,9,10,11,12\r\n".into(),
        good.replace("-3", "invalid"),
        good.replace("\r\n", "\n"),
        good.repeat(60),
        good.into(),
        format!("{good}L,0"),
    ];
    for (step, chunk) in chunks.iter().enumerate() {
        let time = at(step as u64 + 1);
        if step > 0 {
            sample.mark(id, step as u8, time).await.unwrap();
        }
        sample
            .notification(time, 9007199254740993 + step as u64, chunk.as_bytes())
            .await
            .unwrap();
    }
    let receipt = sample.finish(at(15), None).await;
    assert!(receipt.complete);
    let path = root.join(&receipt.file);
    let original = std::fs::read(&path).unwrap();
    std::fs::write(root.join(format!("T04-S-{id}.jsonl")), b"excluded").unwrap();
    std::fs::write(root.join(format!("T04-{id}.incomplete.jsonl")), b"excluded").unwrap();
    assert_eq!(list(root).unwrap().len(), 1);
    let page = serde_json::to_value(inspect(root, id, 1).unwrap()).unwrap();
    assert_eq!(page["source"]["sampleId"], id.to_string());
    assert_eq!(page["source"]["tentativeSide"], "right");
    assert_eq!(page["notices"], 1);
    assert_eq!(page["frames"], 66);
    assert_eq!(page["invalid"], 9);
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows[0]["raw"], good);
    assert_eq!(rows[0]["lineNo"], 2);
    assert_eq!(rows[0]["firstSeq"], "9007199254740993");
    assert_eq!(rows[0]["seq"], "9007199254740994");
    assert_eq!(rows[0]["recordNo"], "5");
    assert_eq!(rows[0]["rxNs"], "2000000");
    assert_eq!(rows[0]["unixMs"], "1800000000002");
    assert!(rows[0]["step"].is_null());
    assert_eq!(rows[1]["step"], 1);
    assert_eq!(rows[0]["inBlock"], 1);
    assert_eq!(rows[1]["inBlock"], 2);
    assert_eq!(rows[1]["lineNo"], 3);
    assert_eq!(rows[1]["rxNs"], rows[0]["rxNs"]);
    assert_eq!(rows[1]["label"], "L");
    assert_eq!(rows[1]["values"]["accelerationG"], json!([-1.0, 2.0, -3.0]));
    assert_eq!(rows[1]["values"]["gyroDps"], json!([4.0, -5.0, 6.0]));
    assert_eq!(rows[1]["values"]["fsrV"][5], 0.21);
    assert_eq!(rows[1]["values"]["batteryV"], 4.49);
    assert_eq!(rows[2]["error"], "未知提示或文本");
    assert_eq!(rows[3]["raw"], good);
    assert_eq!(rows[4]["error"], "字段数不等于 14");
    assert_eq!(rows[5]["error"], "存在空字段");
    assert_eq!(rows[6]["error"], "存在非有限值");
    assert_eq!(rows[7]["error"], "行过长");
    assert_eq!(rows[7]["raw"], "x".repeat(513));
    assert_eq!(rows[7]["truncated"], true);
    assert_eq!(rows[8]["raw"], good);
    assert_eq!(rows[9]["error"], "无足侧的旧版 12 字段行");
    assert_eq!(rows[10]["error"], "数值格式错误");
    assert_eq!(rows[11]["error"], "行尾不是 CRLF");
    assert_eq!(rows[11]["raw"], good.replace("\r\n", "\n"));
    assert_eq!(rows.last().unwrap()["error"], "文件末尾有未完成行");
    assert_eq!(rows.last().unwrap()["raw"], "L,0");
    assert_eq!(std::fs::read(&path).unwrap(), original);

    let mut records = read_back(root, &receipt);
    for (pos, key, bad) in [
        (0, "sampleId", json!(Uuid::new_v4())),
        (0, "transport", json!("serial")),
        (0, "schema", json!("smartsole.ble.diagnostic.v2")),
        (0, "subscriptionId", json!(null)),
        (1, "recordNo", json!("1")),
        (2, "length", json!(4097)),
        (2, "hex", json!("FF")),
        (3, "action", json!("release")),
        (4, "subscriptionSeq", json!("9")),
        (5, "step", json!(10)),
        (6, "rxNs", json!("0")),
        (records.len() - 1, "rxNs", json!("6000000000")),
        (records.len() - 1, "complete", json!(false)),
        (records.len() - 1, "bytes", json!("10")),
    ] {
        let previous = records[pos][key].take();
        records[pos][key] = bad;
        let text: String = records.iter().map(|r| format!("{r}\n")).collect();
        std::fs::write(&path, text).unwrap();
        assert!(inspect(root, id, 1).is_err(), "{pos} {key}");
        records[pos][key] = previous;
    }
    std::fs::write(&path, &original[..original.len() - 1]).unwrap();
    assert!(inspect(root, id, 1).is_err());
}

#[tokio::test]
async fn review_keeps_sources_and_pages_separate_even_at_a_partial_line() {
    use crate::ble::review::inspect;

    let dir = tempfile::tempdir().unwrap();
    let mut ids = Vec::new();
    for tag in ["R", "L"] {
        let mut identity = source();
        if tag == "R" {
            identity.side = Side::Left;
        }
        let mut sample = Capture::begin(dir.path(), identity, "", "", Arrival::now())
            .await
            .unwrap();
        let id = sample.status().id;
        ids.push(id);
        let line = format!("{tag},-1,2,3,4,5,6,0,1,2,3,4,5,4.50\r\n");
        let mut seq = 0;
        for step in 0..=12 {
            if step > 0 {
                sample.mark(id, step, Arrival::now()).await.unwrap();
            }
            let mut data = line.repeat(20).into_bytes();
            if step == 12 {
                data.extend_from_slice(b"RATE=96\r\n\xFF\r\nL,1");
            }
            seq += 1;
            sample
                .notification(Arrival::now(), seq, &data)
                .await
                .unwrap();
        }
        assert!(sample.finish(Arrival::now(), None).await.complete);
    }
    for (id, tag) in [(ids[0], "R"), (ids[1], "L"), (ids[0], "R")] {
        let page = serde_json::to_value(inspect(dir.path(), id, 256).unwrap()).unwrap();
        assert_eq!(page["source"]["sampleId"], id.to_string());
        assert_eq!(page["start"], 1);
        assert_eq!(page["frames"], 260);
        assert_eq!(page["invalid"], 2);
        assert_eq!(page["replies"], 1);
        assert_eq!(page["nextError"], 261);
        assert_eq!(page["steps"][12], 241);
        assert_eq!(page["rows"].as_array().unwrap().len(), 256);
        assert_eq!(page["rows"][0]["label"], tag);
        let tail = serde_json::to_value(inspect(dir.path(), id, 257).unwrap()).unwrap();
        assert_eq!(tail["start"], 257);
        assert_eq!(tail["rows"][0]["label"], tag);
        assert_eq!(tail["rows"][4]["raw"], "HEX FF0D0A");
        assert_eq!(tail["rows"][4]["error"], "非 ASCII 字节");
        assert_eq!(tail["rows"][5]["raw"], "L,1");
        assert!(tail["rows"][5]["values"].is_null());
        assert!(inspect(dir.path(), id, 0).is_err());
        assert!(inspect(dir.path(), id, 263).is_err());
    }
}

#[tokio::test]
async fn full_sequence_preserves_every_notification_and_marker_in_one_file() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("独立留样");
    let identity = source();
    let service = identity.feature.service;
    let ch = identity.feature.characteristic;
    let epoch = identity.epoch;
    let origin = identity.origin;
    let stamp = |n: u64| Arrival {
        at: origin + Duration::from_nanos(n),
        wall: UNIX_EPOCH + Duration::from_millis(1800000000000 + n),
    };
    let mut sample = Capture::begin(&directory, identity, "4.0", "", stamp(0))
        .await
        .unwrap();
    let id = sample.status().id;
    let payload: Vec<u8> = (0..=255).cycle().take(512).collect();
    for segment in 0..=12u8 {
        let moment = u64::from(segment) * 3;
        if segment != 0 {
            sample.mark(id, segment, stamp(moment)).await.unwrap();
        }
        sample
            .notification(stamp(moment + 1), moment + 81, &payload)
            .await
            .unwrap();
        sample
            .notification(stamp(moment + 2), moment + 82, &[0, 13, 10, 255])
            .await
            .unwrap();
    }
    let receipt = sample.finish(stamp(40), None).await;
    assert!(receipt.complete && receipt.verified);
    assert_eq!(receipt.notifications, "26");
    assert_eq!(receipt.bytes, (13 * 516).to_string());
    assert_eq!(receipt.marks, 13);
    assert_eq!(directory.read_dir().unwrap().count(), 1);
    let lines = read_back(&directory, &receipt);
    // This writer fixture deliberately supplies non-contiguous stream numbers
    // (81, 82, 84, 85...). The bytes round-trip but a sequence audit must fail.
    let audit = crate::diagnostics::run_fixture(&directory, &receipt.file);
    assert_eq!(audit.status.code(), Some(1));
    assert!(audit.stdout.is_empty());
    assert_eq!(lines.len(), 41);
    assert_eq!(lines[0]["feature"]["service"], service.to_string());
    assert_eq!(lines[0]["feature"]["characteristic"], ch.to_string());
    assert_eq!(lines[0]["feature"]["mode"], "indicate");
    assert_eq!(lines[0]["connectionEpoch"], epoch.to_string());
    assert_eq!(lines[0]["tentativeSide"], "right");
    assert_eq!(lines[0]["sideVerified"], false);
    assert_eq!(lines[0]["firmware"], "未知");
    assert!(lines[0].get("address").is_none() && lines[0].get("deviceName").is_none());
    assert_eq!(lines[1]["action"], "unloaded");
    for (i, row) in lines.iter().enumerate() {
        assert_eq!(row["recordNo"], (i + 1).to_string());
        assert!(row["unixMs"].is_string() && row["rxNs"].is_string());
    }
    for segment in 0..=12usize {
        let i = 1 + segment * 3;
        assert_eq!(lines[i]["step"], segment);
        if segment > 0 {
            assert_eq!(
                lines[i]["action"],
                if segment.is_multiple_of(2) {
                    "release"
                } else {
                    "press"
                }
            );
            assert_eq!(lines[i]["physicalPoint"], segment.div_ceil(2));
        }
        let hex = lines[i + 1]["hex"].as_str().unwrap();
        assert_eq!(hex.len(), 1024);
        let restored: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|j| u8::from_str_radix(&hex[j..j + 2], 16).unwrap())
            .collect();
        assert_eq!(restored, payload);
        assert_eq!(lines[i + 1]["length"], 512);
        assert_eq!(lines[i + 1]["rxNs"], (segment * 3 + 1).to_string());
        assert_eq!(lines[i + 2]["hex"], "000D0AFF");
        assert_eq!(
            lines[i + 2]["subscriptionSeq"],
            (segment * 3 + 82).to_string()
        );
    }
    assert_eq!(lines[40]["allStepsRecorded"], true);
}

#[tokio::test]
async fn empty_duplicate_wrong_and_skipped_steps_cannot_complete_the_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let mut sample = Capture::begin(dir.path(), source(), "", "", Arrival::now())
        .await
        .unwrap();
    let id = sample.status().id;
    sample.notification(Arrival::now(), 1, &[]).await.unwrap();
    assert_eq!(
        sample.mark(id, 1, Arrival::now()).await,
        Err(Fault::BadMarker)
    );
    sample.notification(Arrival::now(), 2, &[1]).await.unwrap();
    for (token, step) in [(id, 2), (id, 13), (Uuid::new_v4(), 1)] {
        assert_eq!(
            sample.mark(token, step, Arrival::now()).await,
            Err(Fault::BadMarker)
        );
    }
    sample.mark(id, 1, Arrival::now()).await.unwrap();
    assert_eq!(
        sample.mark(id, 1, Arrival::now()).await,
        Err(Fault::BadMarker)
    );
    let receipt = sample.finish(Arrival::now(), None).await;
    assert!(!receipt.complete && receipt.verified);
    assert!(receipt.file.ends_with(".incomplete.jsonl"));
    let rows = read_back(dir.path(), &receipt);
    let review = crate::diagnostics::check_fixture(dir.path(), &receipt.file, false);
    assert_eq!(review["state"], "INCOMPLETE");
    assert_eq!(rows[2]["length"], 0);
    assert_eq!(rows.last().unwrap()["allStepsRecorded"], false);
}

#[tokio::test]
async fn invalid_metadata_or_unwritable_directory_cannot_start_a_sample() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("not-a-directory");
    std::fs::write(&file, b"original").unwrap();
    assert!(matches!(
        Capture::begin(&file, source(), "", "", Arrival::now()).await,
        Err(Fault::Storage)
    ));
    assert_eq!(std::fs::read(file).unwrap(), b"original");
    for text in ["../trial", "a\nb", &["00"; 6].join(":"), &"a".repeat(33)] {
        assert!(matches!(
            Capture::begin(root.path(), source(), text, "", Arrival::now()).await,
            Err(Fault::Metadata)
        ));
    }
    assert_eq!(root.path().read_dir().unwrap().count(), 1);
}

#[tokio::test]
async fn corrupt_readback_and_write_errors_never_publish_success() {
    let root = tempfile::tempdir().unwrap();
    let sample = Capture::begin(root.path(), source(), "", "", Arrival::now())
        .await
        .unwrap();
    let output = sample.finish(Arrival::now(), Some(Fault::Storage)).await;
    assert!(!output.complete && !output.verified && output.file.ends_with(".partial"));
    let mut expected = Sha256::new();
    expected.update(b"unrelated");
    assert_eq!(
        verify_file(&root.path().join(output.file), expected).map_err(Fault::from),
        Err(Fault::Verify)
    );
}

#[tokio::test]
async fn silence_and_time_reversals_are_visible_even_with_all_markers() {
    let root = tempfile::tempdir().unwrap();
    for backwards in [false, true] {
        let mut current = Arrival::now();
        let mut sample = Capture::begin(root.path(), source(), "", "", current)
            .await
            .unwrap();
        let id = sample.status().id;
        for step in 0..=12 {
            if step > 0 {
                sample.mark(id, step, current).await.unwrap();
            }
            current.at += Duration::from_millis(100);
            sample
                .notification(current, step as u64 + 1, &[0])
                .await
                .unwrap();
        }
        if backwards {
            current.at -= Duration::from_millis(25);
        } else {
            current.at += SILENCE;
        }
        sample.notification(current, 14, &[255]).await.unwrap();
        let receipt = sample.finish(current, None).await;
        assert!(receipt.verified && !receipt.complete);
        let rows = read_back(root.path(), &receipt);
        let footer = rows.last().unwrap();
        assert_eq!(footer["allStepsRecorded"], true);
        assert_eq!(footer["complete"], false);
        assert_eq!(footer["outOfOrder"], backwards);
        assert_eq!(footer["silentIntervals"], if backwards { "0" } else { "1" });
        assert_eq!(rows[rows.len() - 2]["hex"], "FF");
    }
}
