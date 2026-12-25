use super::*;
use crate::{
    apartment::{Event, Mta},
    battery::Reader,
};

#[test]
#[ignore = "需要在 Windows 上配对并连接 HUAWEI FreeClip 2"]
fn live_freeclip_2() {
    let mut reader = Reader::start(Mta::acquire().unwrap(), None).unwrap();
    let start = Instant::now();
    let rows = reader.list(None, true).unwrap();
    for dev in rows.iter().filter(|d| {
        d.name.to_ascii_lowercase().contains("freeclip")
            || d.name.to_ascii_lowercase().contains("freebuds")
    }) {
        eprintln!(
            "{} {:?} classic={} battery={:?} parts={:?} elapsed={:?}",
            dev.name,
            dev.kind,
            dev.classic_address.is_some(),
            dev.battery,
            dev.parts,
            start.elapsed()
        );
    }
    let clip = rows
        .iter()
        .find(|d| d.name.to_ascii_lowercase().contains("freeclip") && target(d).is_some())
        .expect("未发现已连接的 FreeClip");
    assert!(
        clip.parts
            .is_some_and(|p| p.left.is_some() || p.right.is_some()),
        "未读取到独立电量"
    );
}

// EZBuds 公开的 FreeClip 2 实测应答，含总电量和三个分体电量以及其他标签。
const FREECLIP: &[u8] = &[
    0x5a, 0, 27, 0, 1, 8, 1, 1, 96, 2, 3, 99, 96, 69, 3, 3, 0, 0, 0, 4, 2, 20, 10, 5, 2, 0, 0, 6,
    1, 10, 203, 251,
];

#[test]
fn known_models_only() {
    for name in [
        "HUAWEI FreeClip 2",
        "FreeClip2",
        "华为 FreeClip 2 典藏版",
        "FreeBuds Pro 2 (Ac29)",
        "FreeBuds Clip2",
        "FreeArc",
    ] {
        assert!(supported(name), "{name}");
    }
    for name in [
        "FreeBuds 5i",
        "FreeClip 20",
        "FreeClip 2 (other)",
        "My FreeClip 2",
        "HUAWEI Watch",
        "FreeBuds Studio",
        "AirPods Pro",
    ] {
        assert!(!supported(name), "{name}");
    }
}

#[test]
fn freeclip_split_at_every_boundary() {
    let mut decoder = Decoder::default();
    for chunk in &FREECLIP[..FREECLIP.len() - 1] {
        assert!(decoder.feed(&[*chunk]).is_none());
    }
    let value = decoder.feed(FREECLIP.last_chunk::<1>().unwrap()).unwrap();
    let parts = value.parts.unwrap();
    assert_eq!(value.battery, Some(96));
    assert_eq!(value.charging, Some(false));
    assert_eq!(parts.left.unwrap().battery, 99);
    assert_eq!(parts.right.unwrap().battery, 96);
    assert_eq!(parts.case.unwrap().battery, 69);
    assert!(!value.approximate);
}

fn notification(fields: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x5a, 0, 3 + fields.len() as u8, 0, 1, 0x27];
    frame.extend_from_slice(fields);
    frame.extend_from_slice(&xmodem(&frame).to_be_bytes());
    frame
}

#[test]
fn corrupt_or_irrelevant_data_does_not_fabricate_parts() {
    let mut bad = FREECLIP.to_vec();
    bad[11] ^= 1;
    let mut decoder = Decoder::default();
    assert!(decoder.feed(&bad).is_none());
    for fields in [
        &[1, 1, 80, 3, 1, 1][..],
        &[2, 3, 70, 80],
        &[2, 2, 70, 80, 0x7f, 1, 1],
        &[2, 3, 255, 101, 254],
    ] {
        assert!(decoder.feed(&notification(fields)).is_none());
    }
    let mut data = vec![0xff, 0x5a, 0xff, 0xff, 0, 1, 8, 0x5a, 0, 3, 0, 1, 7, 0, 0];
    data.extend(notification(&[2, 2, 255, 100, 3, 2, 0, 1]));
    data.extend_from_slice(FREECLIP);
    let reading = decoder.feed(&data).unwrap();
    assert_eq!(reading.battery, Some(100));
    let parts = reading.parts.unwrap();
    assert!(parts.left.is_none() && parts.case.is_none());
    assert_eq!(
        parts.right,
        Some(PartBattery {
            battery: 100,
            charging: Some(true)
        })
    );
}

#[test]
fn case_is_not_a_headset_and_combined_flag_is_not_an_ear() {
    let case = decode_fields(&[2, 3, 255, 255, 48, 3, 3, 0, 0, 1]).unwrap();
    assert_eq!(case.battery, None);
    assert_eq!(case.charging, None);
    assert_eq!(case.parts.unwrap().case.unwrap().charging, Some(true));
    let buds = decode_fields(&[3, 1, 1, 2, 3, 0, 30, 100]).unwrap();
    assert_eq!(buds.battery, Some(0));
    assert_eq!(buds.parts.unwrap().left.unwrap().charging, None);
    assert_eq!(buds.charging, None);
}

fn device(address: u64) -> Device {
    let mut dev = Device::new(
        address.to_string(),
        "HUAWEI FreeClip 2".into(),
        Kind::Headphones,
        true,
        true,
    );
    dev.classic_address = Some(address);
    dev.battery = Some(88);
    dev
}

#[test]
fn cancellation_preserves_throttle_without_counting_a_failure() {
    let now = Instant::now();
    let mut batch = Batch {
        stop: Event::new().unwrap(),
        deadline: now + Duration::from_secs(6),
    };
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    cache.collect_with(&[device(1)], &mut out, &batch, now, |_, batch, _| {
        batch.stop.signal().unwrap();
        None
    });
    assert_eq!(cache.entries[&1].failures, 0);
    batch.stop = Event::new().unwrap();
    cache.collect_with(
        &[device(1)],
        &mut out,
        &batch,
        now + Duration::from_secs(15),
        |_, _, _| panic!("过早重试"),
    );
    cache.collect_with(&[device(1)], &mut out, &batch, now + INTERVAL, |_, _, _| {
        Decoder::default().feed(FREECLIP)
    });
    assert_eq!(out.by_classic[&1].battery, Some(96));
}

#[test]
fn disconnect_immediately_after_open_suppresses_only_that_device() {
    let now = Instant::now();
    let batch = Batch {
        stop: Event::new().unwrap(),
        deadline: now + Duration::from_secs(6),
    };
    let mut cache = Cache::default();
    let mut out = Overrides::default();
    cache.collect_with(
        &[device(1), device(2)],
        &mut out,
        &batch,
        now,
        |addr, _, opened| {
            if addr == 1 {
                *opened = Some(now);
            }
            None
        },
    );
    cache.collect_with(
        &[],
        &mut out,
        &batch,
        now + Duration::from_secs(2),
        |_, _, _| unreachable!(),
    );
    let mut queried = vec![];
    cache.collect_with(
        &[device(1), device(2)],
        &mut out,
        &batch,
        now + Duration::from_secs(6),
        |addr, _, _| {
            queried.push(addr);
            None
        },
    );
    assert_eq!(queried, [2]);
}

#[test]
fn address_scoped_cache_expires_backs_off_and_recovers_on_reconnect() {
    use std::{cell::Cell, sync::Arc};
    let now = Instant::now();
    let batch = Batch {
        stop: Event::new().unwrap(),
        deadline: now + Duration::from_secs(6),
    };
    let mut cache = Cache::default();
    let probes = Cell::new(0);
    let mut run = |seconds, devices: Vec<Device>| {
        let mut out = Overrides::default();
        cache.collect_with(
            &devices,
            &mut out,
            &batch,
            now + Duration::from_secs(seconds),
            |addr, _, _| {
                probes.set(probes.get() + 1);
                (addr == 1 && matches!(seconds, 0 | 501))
                    .then(|| Decoder::default().feed(FREECLIP).unwrap())
            },
        );
        out.apply(Arc::new(devices))
    };
    let both = run(0, vec![device(1), device(2)]);
    assert_eq!(both[0].battery, Some(96));
    assert!(both[1].parts.is_none() && both[1].battery == Some(88));
    assert_eq!(run(30, vec![device(1)])[0].parts, both[0].parts);
    assert_eq!(probes.get(), 2);
    assert!(run(60, vec![device(1)])[0].parts.is_some());
    assert!(run(179, vec![device(1)])[0].parts.is_some());
    assert_eq!(probes.get(), 3);
    let stale = run(180, vec![device(1)]);
    assert_eq!(stale[0].battery, Some(88));
    assert!(stale[0].parts.is_none());
    run(300, vec![device(1)]);
    run(499, vec![device(1)]);
    assert_eq!(probes.get(), 5);
    run(500, vec![]);
    assert!(run(501, vec![device(1)])[0].parts.is_some());
    batch.stop.signal().unwrap();
    run(600, vec![device(2)]);
    assert_eq!(probes.get(), 6);
}
