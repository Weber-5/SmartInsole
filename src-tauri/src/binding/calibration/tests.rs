use super::*;
use crate::{
    binding::{Bindings, Source},
    serial::protocol::Side,
};

fn claim(root: &std::path::Path, side: Side) -> Claim {
    Bindings::new(root.to_owned(), Uuid::new_v4())
        .claim(
            side,
            Source::Serial {
                connection_epoch: Uuid::new_v4(),
            },
        )
        .unwrap()
}

fn still() -> Measurements {
    Measurements {
        fsr_v: [3.25, 3.26, 3.27, 3.28, 3.29, 3.30],
        acceleration_g: [0., 0.6, -0.8],
        gyro_dps: [0.1, -0.5, 0.],
        battery_v: 4.49,
    }
}

async fn run(
    station: &mut Station,
    owner: &Claim,
    kind: Kind,
    alter: impl Fn(usize, &mut Measurements),
) {
    let mut time = Arrival::now();
    station.begin(kind, time, still().fsr_v).unwrap();
    assert!(station.begin(kind, time, still().fsr_v).is_err());
    for i in 0..=20 {
        time.at += Duration::from_millis(100);
        time.wall += Duration::from_millis(100);
        let mut sample = still();
        alter(i, &mut sample);
        station.receive(owner, sample, time);
        station.finish(owner, time);
    }
    tokio::time::timeout(Duration::from_secs(4), async {
        while station.saving.is_some() {
            tokio::time::sleep(Duration::from_millis(2)).await;
            station.poll(time.at);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn only_stable_windows_publish_matching_versions_and_keep_other_reference() {
    let dir = tempfile::tempdir().unwrap();
    let owner = claim(dir.path(), Side::L);
    let mut station = Station::default();
    run(&mut station, &owner, Kind::Pressure, |i, v| {
        if i == 5 {
            v.fsr_v[0] -= 0.01;
        }
    })
    .await;
    let Status::Ready {
        id,
        values: Values::Pressure { baseline_v, .. },
        ..
    } = station.profile.pressure
    else {
        panic!()
    };
    assert_eq!(baseline_v, still().fsr_v);
    let path = dir.path().join(format!("T07-{id}.json"));
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["side"], "L");
    assert_eq!(saved["wireLabel"], "R");
    assert_eq!(saved["binding"], owner.id.to_string());
    assert_eq!(
        saved["reference"],
        serde_json::json!(station.profile.pressure)
    );
    run(&mut station, &owner, Kind::Imu, |i, m| {
        if i == 3 {
            m.gyro_dps[0] = 30.;
        }
    })
    .await;
    assert!(matches!(
        station.profile.imu,
        Status::Failed {
            message: MOVING,
            ..
        }
    ));
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    run(&mut station, &owner, Kind::Imu, |_, _| {}).await;
    let Status::Ready {
        values:
            Values::Imu {
                gyro_bias_dps,
                gravity_direction,
                ..
            },
        ..
    } = station.profile.imu
    else {
        panic!()
    };
    assert_eq!(gyro_bias_dps, still().gyro_dps);
    assert_eq!(gravity_direction, [0., 0.6, -0.8]);
    assert!(matches!(station.profile.pressure, Status::Ready { id: old, .. } if id == old));
    run(&mut station, &owner, Kind::Pressure, |_, m| m.fsr_v[5] = 1.).await;
    assert!(matches!(
        station.profile.pressure,
        Status::Failed {
            message: LOADED,
            ..
        }
    ));
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    station.invalidate("移位");
    assert!(matches!(station.profile.imu, Status::Failed { .. }));
}

#[tokio::test]
async fn gaps_too_few_frames_and_unwritable_roots_never_report_success() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let owner = claim(file.path(), Side::R);
    let mut s = Station::default();
    let t = Arrival::now();
    s.begin(Kind::Pressure, t, still().fsr_v).unwrap();
    s.poll(t.at + Duration::from_secs(1));
    assert!(matches!(
        s.profile.pressure,
        Status::Failed { message: LOST, .. }
    ));
    s.begin(Kind::Imu, t, still().fsr_v).unwrap();
    for i in 1..=5 {
        let at = Arrival {
            at: t.at + MAX_GAP * i,
            ..t
        };
        s.receive(&owner, still(), at);
        s.finish(&owner, at);
    }
    assert!(matches!(s.profile.imu, Status::Failed { .. }));
    run(&mut s, &owner, Kind::Imu, |_, _| {}).await;
    assert!(matches!(s.profile.imu, Status::Failed { message, .. } if message.contains("磁盘")));
}

#[tokio::test]
async fn imu_rejects_brief_and_sustained_motion_inside_the_old_limits() {
    let dir = tempfile::tempdir().unwrap();
    let owner = claim(dir.path(), Side::L);
    let mut station = Station::default();
    run(&mut station, &owner, Kind::Imu, |_, _| {}).await;
    assert!(matches!(station.profile.imu, Status::Ready { .. }));
    for case in 0..6 {
        run(&mut station, &owner, Kind::Imu, |i, m| {
            let sign = if i % 2 == 0 { 1. } else { -1. };
            match case {
                0 if i == 20 => m.acceleration_g[0] = 0.079,
                1 => m.gyro_dps[1] = 3.78 * sign,
                2 => m.gyro_dps[2] = 2.5,
                3 => m.acceleration_g[0] = 0.009 * sign,
                4 => m.gyro_dps[2] = 1.6 * sign,
                5 if i == 0 => m.gyro_dps[0] = 2.6,
                _ => {}
            }
        })
        .await;
        assert!(
            matches!(
                station.profile.imu,
                Status::Failed {
                    message: MOVING,
                    ..
                }
            ),
            "motion case {case} accepted: {:?}",
            station.profile.imu
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    // The stationary Z gyro on this pair has noticeably higher noise than X/Y.
    run(&mut station, &owner, Kind::Imu, |i, m| {
        let sign = if i % 2 == 0 { 1. } else { -1. };
        m.acceleration_g[0] = 0.003 * sign;
        m.gyro_dps[2] = match i {
            0 => -2.8,
            1 => 2.8,
            _ => (i % 3) as f64 - 1.,
        };
    })
    .await;
    assert!(matches!(station.profile.imu, Status::Ready { .. }));
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
}
