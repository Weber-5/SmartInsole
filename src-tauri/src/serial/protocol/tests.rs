use super::*;
use std::time::Duration;

pub const EXAMPLES: &str = include_str!("../../../../verification/fixtures/rf-bm-2642.txt");
const LEGACY: &str = "-0.025879,-0.981445,0.218994,-1.708984,-0.213623,-0.015259,3.297582,3.297582,3.295971,3.296777,3.296777,3.298388";

#[test]
fn opening_in_the_middle_of_a_frame_never_poisons_the_following_complete_rows() {
    let now = Instant::now();
    for row in EXAMPLES.lines() {
        let data = format!("{row}\r\n");
        let expected = parse(row.as_bytes(), InputKind::Serial).unwrap();
        let Packet::Frame(label, _) = expected else {
            panic!()
        };
        let index = label.foot().index();
        for skip in 1..data.len() {
            for mut rx in [Receiver::default(), Receiver::ble()] {
                let mut packets = Vec::new();
                let tail = &data.as_bytes()[skip..];
                let split = tail.len() / 2;
                rx.receive(&tail[..split], now, UNIX_EPOCH, |p| packets.push(p));
                let joined = [&tail[split..], data.as_bytes(), data.as_bytes()].concat();
                rx.receive(&joined, now, UNIX_EPOCH, |p| packets.push(p));
                assert!(matches!(packets[0], Packet::Bad(_)));
                assert_eq!(&packets[1..], &[expected, expected]);
                let summary = rx.snapshot(now);
                assert!(
                    summary.conflict.is_none(),
                    "offset {skip}: {:?}",
                    summary.conflict
                );
                assert_eq!(summary.invalid, "1");
                assert!(summary.last_error.is_none());
                assert_eq!(summary.sides[index].count, "2");
                assert!(summary.sides[index].latest.is_some());
                assert_eq!(summary.sides[1 - index].count, "0");
                assert!(!summary.dual_ready && !summary.sides[index].check.verified);
            }
        }
    }
}

#[test]
fn damaged_decimals_never_refresh_a_serial_reading_or_its_diagnostic() {
    let now = Instant::now();
    let row = EXAMPLES.lines().next().unwrap();
    let good = format!("{row}\r\n");
    let damaged = [
        row.replace("-0.071045", "-0071045"),
        row.replace("3.274212", "3274212"),
        row.replace("3.279048", "3.27904"),
        row.replace("3.87", "87"),
        row.replace("3.87", "3.870"),
        row.replace("3.274212", "3.27e+00"),
    ];
    let mut rx = Receiver::default();
    rx.receive(good.as_bytes(), now, UNIX_EPOCH, |_| {});
    for locked in [false, true] {
        let now = now + Duration::from_millis(if locked { 200 } else { 0 });
        if locked {
            rx.receive(&good.as_bytes()[2..], now, UNIX_EPOCH, |_| {});
            rx.receive(good.as_bytes(), now, UNIX_EPOCH, |_| {});
        }
        let before = rx.snapshot(now).sides[1].clone();
        let later = Duration::from_millis(100);
        let mut rejected = 0;
        for raw in format!("{}\r\n", damaged.join("\r\n"))
            .as_bytes()
            .chunks(19)
        {
            rx.receive(raw, now + later, UNIX_EPOCH + later, |packet| {
                assert!(matches!(packet, Packet::Bad(_)), "{packet:?}");
                rejected += 1;
            });
        }
        assert_eq!(rejected, damaged.len());
        let view = rx.snapshot(now + later);
        assert_eq!(view.conflict.is_some(), locked);
        assert!(view.last_error.unwrap().contains("小数"));
        let after = &view.sides[1];
        assert_eq!(after.count, before.count);
        assert_eq!(after.last_rx_ms, before.last_rx_ms);
        assert_eq!(after.latest, before.latest);
        assert_eq!(after.diagnostic, before.diagnostic);
        assert_eq!(after.check.ticket, before.check.ticket);
    }
    let pasted = inspect(&format!("{}\n{row}", damaged.join("\n"))).unwrap();
    assert_eq!(pasted.invalid, damaged.len().to_string());
    assert_eq!(pasted.sides[1].count, "1");
    assert!(pasted.sides[1].latest.is_some());
}

#[test]
#[ignore = "Requires a local T04 serial capture or the T19 reconnect diagnostic"]
fn replay_serial_capture() {
    use std::io::{BufRead, BufReader};

    let path = std::env::var_os("SMARTSOLE_CHECK_SERIAL").unwrap();
    let file = BufReader::new(std::fs::File::open(path).unwrap());
    let start = Instant::now();
    let mut rx = Receiver::default();
    let mut blocks = 0;
    let mut first_lock = None;
    let mut rejected = 0;
    let mut end = None;
    let mut at = start;
    for line in file.lines() {
        let record: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let number = |key: &str| record[key].as_str().unwrap().parse::<u64>().unwrap();
        match record["type"].as_str().unwrap() {
            "header" => assert_eq!(record["startsMidLine"], false),
            "end" => end = Some(record),
            "block" => {
                blocks += 1;
                at = start + Duration::from_nanos(number("rxNs"));
                let wall = UNIX_EPOCH + Duration::from_millis(number("unixMs"));
                let hex = record["hex"].as_str().unwrap();
                let bytes: Vec<_> = (0..hex.len())
                    .step_by(2)
                    .map(|n| u8::from_str_radix(&hex[n..n + 2], 16).unwrap())
                    .collect();
                let mut old = record["rowEnds"].as_array().unwrap().iter().peekable();
                rx.receive_indexed(&bytes, at, wall, |packet, offset| {
                    if let Packet::Frame(label, _) = packet {
                        assert_eq!(old.next(), Some(&json!([offset, label])));
                    } else if old.peek().is_some_and(|row| row[0] == offset) {
                        assert_eq!(packet, Packet::Bad(Invalid::Precision));
                        assert_eq!(old.next(), Some(&json!([offset, "L"])));
                        rejected += 1;
                    }
                });
                assert!(old.next().is_none());
                if !rx.identifiable() {
                    first_lock.get_or_insert(number("streamBlock"));
                }
                if first_lock.is_some() {
                    assert!(!rx.identifiable());
                    assert_eq!(rx.last_frames(), [None; 2]);
                }
            }
            _ => {}
        }
    }
    let end = end.unwrap();
    let view = rx.snapshot(at);
    let counts = view.sides.each_ref().map(|s| &s.count);
    println!(
        "blocks={blocks} frames={counts:?} rejected={rejected} invalid={} notices={} first_lock={first_lock:?}",
        view.invalid, view.notices
    );
    assert_eq!(end["blocks"], blocks.to_string());
    assert_eq!(end["endsMidLine"], false);
    assert_eq!(end["notices"], view.notices);
    if end["complete"] == true {
        assert_eq!(rejected, 0);
        assert_eq!(first_lock, None);
        assert_eq!(end["framesLR"], json!(counts));
        assert_eq!(end["invalid"], view.invalid);
    } else {
        assert_eq!(first_lock, Some(922));
        assert_eq!(rejected, 34);
        assert_eq!(json!(counts), json!(["2779", "6585"]));
        assert_eq!(view.invalid, "96");
        assert!(view.conflict.unwrap().contains("缺少足侧"));
        assert!(!view.dual_ready);
        for foot in view.sides {
            assert!(!foot.check.verified && foot.latest.is_none() && foot.diagnostic.is_some());
        }
    }
}

#[test]
fn serial_interleaving_skips_only_the_two_broken_lines() {
    let now = Instant::now();
    let rows = EXAMPLES.lines().collect::<Vec<_>>();
    for (outer, inner) in [(rows[0], rows[1]), (rows[1], rows[0])] {
        let both = format!("{outer}\r\n{inner}\r\n");
        let Packet::Frame(inner_tag, _) = parse(inner.as_bytes(), InputKind::Serial).unwrap()
        else {
            panic!()
        };
        let inserted = format!("{inner}\r\n");
        for split in 2..outer.len() {
            let mut rx = Receiver::default();
            rx.receive(both.as_bytes(), now, UNIX_EPOCH, |_| {});
            let before = rx.snapshot(now);
            let (head, tail) = outer.split_at(split);
            let mut bad = 0;
            for part in format!("{head}{}{tail}\r\n", inserted.repeat(9))
                .as_bytes()
                .chunks(17)
            {
                rx.receive(part, now, UNIX_EPOCH, |p| {
                    bad += usize::from(matches!(p, Packet::Bad(_)))
                });
            }
            let view = rx.snapshot(now);
            assert!(view.conflict.is_none(), "split at {split}");
            assert_eq!(bad, 2);
            assert_eq!(view.invalid, "2");
            assert!(view.last_error.unwrap().contains("交错"));
            for (i, s) in view.sides.iter().enumerate() {
                assert_eq!(s.count, if s.wire_label == inner_tag { "9" } else { "1" });
                assert_eq!(s.check.ticket, before.sides[i].check.ticket);
                assert!(!s.check.verified);
            }
            rx.receive(both.as_bytes(), now, UNIX_EPOCH, |_| {});
            let after = rx.snapshot(now);
            assert!(after.sides.iter().all(|s| s.latest.is_some()));
            for s in after.sides {
                assert_eq!(s.count, if s.wire_label == inner_tag { "10" } else { "2" });
            }
        }
    }
}

#[test]
fn interleaving_needs_a_matching_serial_pair_in_the_same_burst() {
    let now = Instant::now();
    let mut rows = EXAMPLES.lines();
    let (outer, inner) = (rows.next().unwrap(), rows.next().unwrap());
    let both = format!("{outer}\r\n{inner}\r\n");
    let (head, tail) = outer.split_at(9);
    let mixed = format!("{head}{inner}\r\n");
    let send = |rx: &mut Receiver, text: String, at| {
        rx.receive(text.as_bytes(), at, UNIX_EPOCH, |_| {});
    };
    for middle in [
        format!("{head}{outer}\r\n"),
        format!("{head}{}\r\n", inner.replace("3.87", "3.8")),
        format!("{mixed}{outer}\r\n"),
        format!("{mixed}RATE=50\r\n"),
        format!("{mixed}{} CONNECTED 0\r\n", ["00"; 6].join(":")),
        format!("{mixed}bad\r\n"),
    ] {
        let mut rx = Receiver::default();
        send(&mut rx, format!("{both}{middle}{tail}\r\n{both}"), now);
        assert!(!rx.identifiable());
    }
    for mut rx in [Receiver::default(), Receiver::ble()] {
        send(&mut rx, format!("{outer}\r\n{mixed}{tail}\r\n"), now);
        assert!(!rx.identifiable());
    }
    for bad in [
        format!("X,{}", &outer[2..]),
        outer[2..].into(),
        LEGACY.into(),
        tail.replace("3.87", "3.8"),
    ] {
        let mut rx = Receiver::default();
        send(&mut rx, format!("{both}{mixed}{bad}\r\n{both}"), now);
        assert!(!rx.identifiable());
    }
    for extra in [0, 1] {
        let mut rx = Receiver::default();
        send(&mut rx, format!("{both}{mixed}"), now);
        let end = now + INTERLEAVE_WINDOW + Duration::from_millis(extra);
        send(&mut rx, format!("{tail}\r\n"), end);
        assert_eq!(rx.identifiable(), extra == 0);
        send(&mut rx, format!("{tail}\r\n{both}"), end);
        assert!(!rx.identifiable());
    }
    let mut rx = Receiver::default();
    send(
        &mut rx,
        format!("{both}{mixed}"),
        now + Duration::from_millis(1),
    );
    send(&mut rx, both.clone(), now);
    send(
        &mut rx,
        format!("{tail}\r\n"),
        now + Duration::from_millis(2),
    );
    assert!(!rx.identifiable());
    let paste = inspect(&format!("{both}{mixed}{tail}\r\n")).unwrap();
    assert_eq!(paste.last_error.as_deref(), Some("足侧须为 L 或 R"));
}

#[test]
fn unknown_labels_and_untagged_rows_after_a_boundary_block_verification() {
    let at = Instant::now();
    let row = format!("{}\r\n", EXAMPLES.lines().next().unwrap());
    let no_tag = &row[2..];
    for invalid in [
        format!("X,{no_tag}"),
        format!("{no_tag}{no_tag}"),
        format!("{row}{no_tag}"),
        format!("{row},{no_tag}"),
        format!("{row}{LEGACY}\r\n"),
        format!("RATE=100\r\n{no_tag}"),
        format!("{} CONNECTED 0\r\n{no_tag}", ["00"; 6].join(":")),
    ] {
        for mut rx in [Receiver::default(), Receiver::ble()] {
            rx.receive(invalid.as_bytes(), at, UNIX_EPOCH, |_| {});
            rx.receive(row.as_bytes(), at, UNIX_EPOCH, |_| {});
            let view = rx.snapshot(at);
            assert!(view.conflict.is_some() && !view.dual_ready);
            assert!(
                view.sides
                    .iter()
                    .all(|s| s.latest.is_none() && !s.check.verified)
            );
        }
    }
    let text = inspect(&format!("{no_tag}{row}")).unwrap();
    assert_eq!(text.invalid, "1");
    assert_eq!(text.last_error.as_deref(), Some("足侧须为 L 或 R"));
}

#[test]
fn empty_tag_stops_verification_but_complete_serial_rows_still_update_diagnostics() {
    let mut rx = Receiver::default();
    let now = Instant::now();
    let mut rows = EXAMPLES.lines();
    let (right, left) = (rows.next().unwrap(), rows.next().unwrap());
    let pair = format!("{right}\r\n{left}\r\n");
    rx.receive(pair.as_bytes(), now, UNIX_EPOCH, |_| {});
    let before = rx.snapshot(now);
    // A 15-field row and an empty tag in the same read, then intact frames.
    let extra = left.replacen(",-0.980713", ",7,-0.980713", 1);
    let fault = format!("{extra}\r\n{}\r\n", &right[1..]);
    rx.receive(fault.as_bytes(), now, UNIX_EPOCH, |_| {});
    let blocked = rx.snapshot(now);
    assert!(blocked.conflict.is_some() && !blocked.dual_ready);
    assert_eq!(blocked.invalid, "2");
    for (old, new) in before.sides.iter().zip(&blocked.sides) {
        assert_eq!(new.count, "1");
        assert!(old.diagnostic.is_none() && new.diagnostic.is_none());
        assert!(new.latest.is_none() && new.interrupted);
        assert_ne!(new.check.ticket, old.check.ticket);
    }
    let t = now + Duration::from_secs(1);
    let data = format!("{right}\r\n{pair}");
    for chunk in data.as_bytes().chunks(17) {
        rx.receive(chunk, t, UNIX_EPOCH + Duration::from_secs(1), |_| {});
    }
    let view = rx.snapshot(t + Duration::from_secs(2));
    assert_eq!(view.sides[0].count, "2");
    assert_eq!(view.sides[1].count, "3");
    assert_eq!(view.sides[0].frequency_hz, Some(0.5));
    assert_eq!(view.sides[1].frequency_hz, Some(1.0));
    assert!(view.conflict.is_some() && !view.dual_ready);
    assert_eq!(rx.last_frames(), [None; 2]);
    for (old, s) in before.sides.iter().zip(&view.sides) {
        assert!(s.latest.is_none() && !s.interrupted);
        assert_eq!(s.diagnostic, old.latest);
        assert!(!s.check.verified && s.check.drop_v.is_none());
        assert_eq!(s.last_rx_ms.as_deref(), Some("1000"));
    }
    let later = t + Duration::from_secs(4);
    rx.receive(format!("{left}\r\n").as_bytes(), later, UNIX_EPOCH, |_| {});
    let silent = rx.snapshot(t + SILENCE);
    assert!(silent.sides[1].interrupted && silent.sides[1].diagnostic.is_none());
    assert!(silent.sides[0].diagnostic.is_some());
    assert!(!rx.identifiable() && !silent.dual_ready);
    let mut fresh = Receiver::default();
    fresh.receive(pair.as_bytes(), later, UNIX_EPOCH, |_| {});
    let reopened = fresh.snapshot(later);
    assert!(reopened.conflict.is_none() && !reopened.dual_ready);
    assert!(
        reopened
            .sides
            .iter()
            .all(|s| s.latest.is_some() && s.diagnostic.is_none() && !s.check.verified)
    );
}

#[test]
fn serial_conflict_evidence_is_masked_frozen_and_scoped_to_the_connection() {
    let at = Instant::now();
    let mut rx = Receiver::default();
    let row = EXAMPLES.lines().next().unwrap();
    let good = format!("{row}\r\n");
    rx.receive(good.as_bytes(), at, UNIX_EPOCH, |_| {});
    rx.receive(b"L,-1.23R,456\r\n", at, UNIX_EPOCH, |_| {});
    assert!(rx.prior_conflict(at).is_none());
    let unknown = format!("DEVICE-123,{}\r\n", &row[2..]);
    let later = at + Duration::from_millis(100);
    for byte in unknown.as_bytes() {
        rx.receive(&[*byte], later, UNIX_EPOCH, |_| {});
    }
    let evidence = rx.prior_conflict(at).unwrap();
    assert_eq!(evidence["previous"]["shape"], "L,-#.##R,###");
    assert_eq!(evidence["previous"]["rxNs"], "0");
    assert_eq!(evidence["trigger"]["rxNs"], "100000000");
    assert_eq!(evidence["trigger"]["recentLR"], json!([false, true]));
    let shape = evidence["trigger"]["shape"].as_str().unwrap();
    assert!(shape.starts_with("??????-###,-#.######,"));
    assert!(!shape.bytes().any(|b| b.is_ascii_digit()));
    rx.receive(
        format!("{LEGACY}\r\n{good}").as_bytes(),
        later,
        UNIX_EPOCH,
        |_| {},
    );
    assert_eq!(rx.prior_conflict(at).unwrap(), evidence);
    assert!(
        rx.snapshot(later)
            .conflict
            .unwrap()
            .contains("未知足侧标签")
    );
    for mut fresh in [Receiver::default(), Receiver::ble()] {
        assert!(fresh.prior_conflict(at).is_none());
        fresh.receive(unknown.as_bytes(), at, UNIX_EPOCH, |_| {});
        assert_eq!(
            fresh.prior_conflict(at).is_some(),
            fresh.kind == InputKind::Serial
        );
    }
}

#[test]
fn a_single_ble_subscription_never_multiplexes_two_feet() {
    let at = Instant::now();
    let mut serial = Receiver::default();
    let mut ble = Receiver::ble();
    let rows = format!("{}\r\n", EXAMPLES.lines().collect::<Vec<_>>().join("\r\n"));
    for rx in [&mut serial, &mut ble] {
        for byte in rows.as_bytes() {
            rx.receive(&[*byte], at, UNIX_EPOCH, |_| {});
        }
    }
    let view = serial.snapshot(at);
    assert!(view.conflict.is_none());
    assert!(view.sides.iter().all(|s| s.latest.is_some()));
    let rejected = ble.snapshot(at);
    assert!(rejected.conflict.is_some());
    assert!(rejected.sides.iter().all(|s| s.latest.is_none()));
    assert!(rejected.sides.iter().all(|s| s.diagnostic.is_none()));
    serial.receive(
        format!("{LEGACY}\r\n{rows}").as_bytes(),
        at,
        UNIX_EPOCH,
        |_| {},
    );
    assert!(serial.snapshot(at).conflict.is_some());
    assert!(!serial.identifiable());
}

#[test]
fn raw_prompts_errors_and_empty_windows_never_keep_a_binding_alive() {
    let mut rx = Receiver::ble();
    let start = Instant::now();
    let good = format!("{}\r\n", EXAMPLES.lines().next().unwrap());
    let send = |rx: &mut Receiver, data: &str, seconds| {
        rx.receive(
            data.as_bytes(),
            start + Duration::from_secs(seconds),
            UNIX_EPOCH,
            |_| {},
        );
    };
    send(&mut rx, "RATE=100\r\nbad\r\n", 0);
    let empty = rx.snapshot(start);
    assert!(
        empty
            .sides
            .iter()
            .all(|s| s.last_rx_ms.is_none() && !s.interrupted)
    );
    send(&mut rx, &good.repeat(4), 1);
    send(&mut rx, "RATE=5\r\nL,1,\r\n", 2);
    let view = rx.snapshot(start + Duration::from_secs(3));
    assert_eq!(view.sides[1].frequency_hz, Some(2.0));
    assert_eq!(view.sides[1].count, "4");
    assert!(view.sides[0].latest.is_none());
    let ticket = view.sides[1].check.ticket;
    send(&mut rx, "bad\r\n", 6);
    let lost = rx.snapshot(start + Duration::from_secs(6));
    assert!(lost.sides[1].interrupted);
    assert!(lost.sides[1].latest.is_none() && lost.sides[1].frequency_hz.is_none());
    assert_ne!(lost.sides[1].check.ticket, ticket);
    send(&mut rx, &good, 7);
    let recovered = rx.snapshot(start + Duration::from_secs(7));
    assert!(recovered.sides[1].latest.is_some());
    assert!(recovered.sides[1].frequency_hz.is_none());
    assert!(!recovered.sides[1].check.verified);
}

#[test]
fn legacy_vector_uses_the_same_framer_without_enabling_protocol_guessing() {
    let bytes = format!("{LEGACY}\r\n");
    assert_eq!(bytes.len(), 114);
    let mut expected = None;
    for at in 1..bytes.len() {
        let mut decoder = Decoder::default();
        let mut rows = Vec::new();
        for chunk in [&bytes.as_bytes()[..at], &bytes.as_bytes()[at..]] {
            decoder.lines(chunk, |line, _| {
                assert_eq!(line, bytes.as_bytes());
                let text = std::str::from_utf8(body(line).unwrap()).unwrap();
                assert_eq!(text, LEGACY);
                rows.push(numbers::<12>(None, text.split(',')).unwrap());
            });
        }
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], *expected.get_or_insert(rows[0]));
        assert_eq!(
            (rows[0][1], rows[0][3], rows[0][11]),
            (-0.981445, -1.708984, 3.298388)
        );
    }
    let mut decoder = Decoder::default();
    let mut events = Vec::new();
    let joined = format!(
        "{} CONNECTED 0\r\n1,,2\r\n{bytes}{bytes}",
        ["00"; 6].join(":")
    );
    decoder.lines(joined.as_bytes(), |line, _| {
        let raw = body(line).unwrap();
        if !is_notice(raw) {
            events.push(numbers::<12>(
                None,
                std::str::from_utf8(raw).unwrap().split(','),
            ));
        }
    });
    let good = Ok(expected.unwrap());
    assert_eq!(events, [Err(Invalid::Fields), good, good]);
    assert_eq!(
        parse(LEGACY.as_bytes(), InputKind::Serial),
        Err(Invalid::Legacy)
    );
}

#[test]
fn serial_labels_follow_the_physical_foot_even_when_the_right_foot_arrives_first() {
    let right = "L,1.000000,2.000000,3.000000,4.000000,5.000000,6.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.210000,4.50";
    let left = "R,-1.000000,-2.000000,-3.000000,-4.000000,-5.000000,-6.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.250000,4.48";
    let [l, r] = inspect(&format!("{right}\n{left}\n{right}")).unwrap().sides;
    assert_eq!((l.count.as_str(), r.count.as_str()), ("1", "2"));
    let (l, r) = (l.latest.unwrap(), r.latest.unwrap());
    assert_eq!((l.fsr_v[5], r.fsr_v[5]), (0.25, 0.21));
    assert_eq!((l.acceleration_g[0], r.acceleration_g[0]), (-1., 1.));
    assert_eq!((l.gyro_dps[2], r.gyro_dps[2]), (-6., 6.));
    assert_eq!((l.battery_v, r.battery_v), (4.48, 4.50));
}

#[test]
fn both_documented_rows_survive_every_byte_split() {
    let now = Instant::now();
    let rows = EXAMPLES.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 2);
    for (index, row) in rows.iter().rev().enumerate() {
        let expected = parse(row.as_bytes(), InputKind::Serial).unwrap();
        let data = format!("{row}\r\n");
        assert_eq!(data.len(), 120);
        for split in 1..data.len() {
            let mut rx = Receiver::default();
            let mut packets = Vec::new();
            rx.receive(&data.as_bytes()[..split], now, UNIX_EPOCH, |item| {
                packets.push(item)
            });
            assert!(packets.is_empty());
            let wall = UNIX_EPOCH + Duration::from_millis(321);
            rx.receive(&data.as_bytes()[split..], now, wall, |item| {
                packets.push(item)
            });
            assert_eq!(packets, [expected]);
            let summary = rx.snapshot(now);
            assert_eq!(summary.sides[index].count, "1");
            assert_eq!(summary.sides[index].last_rx_ms.as_deref(), Some("321"));
            assert!(summary.sides[1 - index].latest.is_none());
        }
    }
    let readings = inspect(EXAMPLES).unwrap().sides;
    let left = readings[0].latest.unwrap();
    let right = readings[1].latest.unwrap();
    assert_eq!(right.acceleration_g, [-0.071045, -0.014648, 1.012451]);
    assert_eq!(left.acceleration_g, [-0.134766, 0.019043, -0.980713]);
    assert_eq!(right.gyro_dps, [-0.579834, 0.610352, -0.183105]);
    assert_eq!(left.gyro_dps, [-0.381470, 0.701904, -1.373291]);
    assert_eq!(
        right.fsr_v,
        [3.274212, 3.279048, 3.275018, 3.275018, 3.277436, 3.279854]
    );
    assert_eq!(
        left.fsr_v,
        [3.288718, 3.295165, 3.282271, 3.295971, 3.270183, 3.294359]
    );
    assert_eq!((left.battery_v, right.battery_v), (3.87, 3.87));
    assert!(
        readings
            .iter()
            .all(|s| s.last_rx_ms.is_none() && s.frequency_hz.is_none())
    );
}

#[test]
fn a_new_connection_notice_or_old_block_invalidates_the_current_epoch_checks() {
    let mut rx = Receiver::default();
    let start = Instant::now();
    let current = start + Duration::from_millis(1);
    let data = format!("{}\r\n", EXAMPLES.lines().collect::<Vec<_>>().join("\r\n"));
    rx.receive(data.as_bytes(), current, UNIX_EPOCH, |_| {});
    let before = rx.snapshot(current);
    rx.receive(data.as_bytes(), start, UNIX_EPOCH, |_| {});
    let late = rx.snapshot(current);
    assert_eq!(rx.last_error, Some(Invalid::Late));
    for (i, item) in late.sides.iter().enumerate() {
        assert_eq!(item.count, "1");
        assert_ne!(item.check.ticket, before.sides[i].check.ticket);
        assert!(item.interrupted && item.latest.is_none());
    }
    rx.receive(data.as_bytes(), current, UNIX_EPOCH, |_| {});
    let notice = format!("{} CONNECTED 0\r\n", ["00"; 6].join(":"));
    rx.receive(notice.as_bytes(), current, UNIX_EPOCH, |_| {});
    assert_eq!(rx.last_frames(), [None; 2]);
    assert!(rx.snapshot(current).sides.iter().all(|s| s.interrupted));
}

#[test]
fn missing_right_p6_is_reported_without_reusing_the_opposite_foot() {
    let broken = "L,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,,4.00";
    let valid = "R,0.000000,0.000000,1.000000,1.000000,2.000000,3.000000,3.000000,3.000000,3.000000,3.000000,3.000000,0.000000,4.00";
    let result = inspect(&format!("{broken}\n{valid}")).unwrap();
    assert_eq!(result.last_error.as_deref(), Some("右脚 P6 存在空字段"));
    assert_eq!(result.sides[1].count, "0");
    assert!(result.sides[1].latest.is_none());
    assert_eq!(result.sides[0].latest.unwrap().fsr_v[5], 0.);
}

#[test]
fn bad_fields_are_not_filtered_or_shifted() {
    let sample = "R,0.000000,1.000000,-2.000000,3.000000,4.000000,-5.000000,6.000000,7.000000,8.000000,9.000000,10.000000,11.000000,3.93";
    let Packet::Frame(WireLabel::R, data) = parse(sample.as_bytes(), InputKind::Serial).unwrap()
    else {
        panic!()
    };
    assert_eq!(data.acceleration_g, [0., 1., -2.]);
    assert_eq!(data.fsr_v, [6., 7., 8., 9., 10., 11.]);
    assert_eq!(data.battery_v, 3.93);
    for (line, error) in [
        (sample.replace('R', "X"), Invalid::Side),
        (
            sample.replace(",6.000000,", ",,"),
            Invalid::EmptyField(Some(WireLabel::R), 6),
        ),
        (sample.replace(",7.000000,", ",NaN,"), Invalid::NonFinite),
        (sample.replace(",7.000000,", ",-inf,"), Invalid::NonFinite),
        (sample.replace(",7.000000,", ",1e999,"), Invalid::NonFinite),
        (sample.replace(",7.000000,", ",?, "), Invalid::Number),
        (sample.replace(",7.000000,", ","), Invalid::Fields),
        (format!("{sample},8"), Invalid::Fields),
        (LEGACY.to_owned(), Invalid::Legacy),
        ("ERR".to_owned(), Invalid::Text),
        ("".to_owned(), Invalid::Empty),
        ("中文".to_owned(), Invalid::NonAscii),
        ("RATE=0".to_owned(), Invalid::MalformedReply),
        ("OK RATE=101".to_owned(), Invalid::MalformedReply),
    ] {
        assert_eq!(parse(line.as_bytes(), InputKind::Serial), Err(error));
    }
}

#[test]
fn multiplexing_uses_labels_not_position_or_connection_messages() {
    let mut rx = Receiver::default();
    let mut lines = EXAMPLES.lines();
    let (right, left) = (lines.next().unwrap(), lines.next().unwrap());
    let message = format!(
        "{} CONNECTED 0\r\n{right}\r\n{right}\r\nRATE=100\r\n{left}\r\nOK RATE=50\r\nERR RATE\r\n{right}\r\n",
        ["00"; 6].join(":")
    );
    let start = Instant::now();
    rx.receive(message.as_bytes(), start, UNIX_EPOCH, |_| {});
    let view = rx.snapshot(start + Duration::from_secs(2));
    assert_eq!(view.notices, "1");
    assert_eq!(view.replies, "3");
    assert_eq!(view.invalid, "0");
    assert_eq!(view.sides[0].frequency_hz, Some(0.5));
    assert_eq!(view.sides[1].frequency_hz, Some(1.5));
    rx.receive(
        format!("{right}\r\n").as_bytes(),
        start + Duration::from_secs(4),
        UNIX_EPOCH,
        |_| {},
    );
    let view = rx.snapshot(start + SILENCE);
    assert!(view.sides[0].interrupted && view.sides[0].latest.is_none());
    assert_eq!(view.sides[0].frequency_hz, None);
    assert_eq!(view.sides[1].count, "4");
    assert!(!view.sides[1].interrupted);
}

#[test]
fn reject_bad_terminators_and_discard_giant_lines_then_recover() {
    let now = Instant::now();
    let mut rx = Receiver::default();
    let row = EXAMPLES.lines().next().unwrap();
    rx.receive(&[b'x'; 50000], now, UNIX_EPOCH, |_| {});
    assert!(rx.decoder.partial.len() <= MAX_LINE);
    let tail = format!("{row}\r\n{row}\n{row}\r\n");
    for &byte in tail.as_bytes() {
        rx.receive(&[byte], now, UNIX_EPOCH, |_| {});
    }
    let view = rx.snapshot(now);
    assert_eq!(view.invalid, "2");
    assert_eq!(view.sides[1].count, "1");
    assert_eq!(rx.last_error, Some(Invalid::Terminator));
    rx.receive(b"L,", now, UNIX_EPOCH, |_| {});
    rx.receive(
        format!("{row}\r\n").as_bytes(),
        now + SILENCE,
        UNIX_EPOCH,
        |_| {},
    );
    assert_eq!(rx.last_error, Some(Invalid::Stale));
    assert_eq!(rx.snapshot(now + SILENCE).sides[1].count, "2");
}

#[test]
fn offline_text_has_a_byte_limit_and_does_not_survive_reinspection() {
    assert!(inspect(" \t").is_none());
    assert!(inspect(&"x".repeat(MAX_TEXT + 1)).is_none());
    assert_eq!(inspect(EXAMPLES).unwrap().sides[1].count, "1");
    assert_eq!(inspect(LEGACY).unwrap().sides[1].count, "0");
    let mixed = inspect(&format!("{LEGACY}\n{EXAMPLES}")).unwrap();
    assert_eq!(mixed.invalid, "1");
    assert!(
        mixed
            .sides
            .iter()
            .all(|s| s.count == "1" && s.latest.is_some())
    );
    assert!(!mixed.dual_ready);
}
