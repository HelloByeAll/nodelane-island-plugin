use super::*;
use descriptor::{byte_field, hechi_caps, product_matches};
use windows::Win32::Devices::HumanInterfaceDevice::HIDP_VALUE_CAPS;

fn report<const N: usize>(prefix: &[u8]) -> [u8; N] {
    let mut bytes = [0; N];
    bytes[..prefix.len()].copy_from_slice(prefix);
    bytes
}

#[test]
fn exact_ids_and_shared_product_names() {
    assert_eq!(model(0x320F, 0x50C3).unwrap().1, Kind::Keyboard);
    assert_eq!(model(0x320F, 0x2260).unwrap().1, Kind::Mouse);
    assert!(product_matches(0x320F, 0x2260, "DELUX 4K Receive"));
    assert!(!product_matches(0x320F, 0x2260, "DELUX 4K Receiver"));
    assert!(!product_matches(0x320F, 0x50C3, "2.4G Wireless Receiver"));
    assert!(!product_matches(0x4C4A, 0x4155, "ZhuAudio ZG2"));
    assert!(product_matches(0x4C4A, 0x4155, "AULA-G7Pro"));
    assert!(!product_matches(0x38A6, 0x2F1A, ""));
    assert!(!product_matches(0x260D, 0x1114, "DAREU Receiver"));
    assert!(product_matches(0x260D, 0x1175, "dareu receiver"));
    assert!(!product_matches(0x2F68, 0x8041, "DURGOD"));
    for (vid, pid) in [
        (0x046A, 0x01E0),
        (0x0B05, 0x193E),
        (0x372E, 0x1026),
        (0x1915, 0x0723),
        (0x258A, 0x2022),
    ] {
        assert!(!handles(vid, pid));
    }
    assert_eq!((0..=u16::MAX).filter(|&p| handles(0x363C, p)).count(), 37);
    assert!(!handles(0x363C, 0xFF96));
    assert_eq!(
        model(0x363C, 0xFF9B),
        Some((Hechi, Kind::Mouse, "AUSDOM G04 Pro"))
    );
}

#[test]
fn hechi_separates_padded_windows_output_from_ota_and_disambiguates_radio() {
    let cap = |id, count| HIDP_VALUE_CAPS {
        ReportID: id,
        ReportCount: count,
        BitSize: 8,
        ..Default::default()
    };
    let mut caps = [cap(0xA2, 255), cap(0x0B, 63)];
    assert!(hechi_caps(&caps, 256));
    assert!(!hechi_caps(&caps, 128));
    assert!(!byte_field(&[cap(10, 63), cap(10, 1)], 10, 64));
    assert!(byte_field(&[cap(10, 63), cap(0xA1, 63)], 10, 64));
    assert!(!byte_field(&[cap(10, 15), cap(0xA1, 63)], 10, 64));
    caps[1].ReportCount = 31;
    assert!(!hechi_caps(&caps, 256));
    let mut r = report::<64>(&[0x0B, 0x13, 21]);
    r[17..19].copy_from_slice(&[1, 68]);
    assert_eq!(Hechi.parse(&r), Some((68, Some(true))));
    r[0] = 0x0A;
    r[20] = 1;
    assert_eq!(Hechi.parse(&r), Some((68, None)));
    r[20] = 2;
    assert_eq!(Hechi.parse(&r), None);
    r[20] = 1;
    r[18] = 0;
    assert_eq!(Hechi.parse(&r), None);
}

#[test]
fn passive_pushes_require_connection_and_a_numeric_state() {
    let short = report::<64>(&[0xAB, 0x47, 0x4D, 0x86, 3, 1, 1, 23]);
    assert_eq!(G9.parse(&short), Some((23, None)));
    let mut long = report::<64>(&[0xAB, 0x47, 0x4D, 0x86, 4, 1, 34, 2, 1]);
    assert_eq!(G9.parse(&long), Some((34, None)));
    long[5] = 0;
    assert_eq!(G9.parse(&long), None);
    let mut kb = report::<65>(&[0, 0x83, 7, 0xE3, 0x10, 0xC1, 1, 0, 1, 93]);
    assert_eq!(K330.parse(&kb), Some((93, None)));
    assert_eq!(K330.parse(&kb[1..]), None);
    for (i, invalid) in [(4, 0x11), (5, 0xC0), (7, 1), (8, 2), (8, 4), (9, 101)] {
        let saved = kb[i];
        kb[i] = invalid;
        assert_eq!(K330.parse(&kb), None);
        kb[i] = saved;
    }
}

#[test]
fn audio_55_keeps_aula_only_states_out_of_ht6() {
    for protocol in [AulaAudio, Ht6] {
        let parse = |pct, state| protocol.parse(&report::<64>(&[0x55, 0x65, pct, state]));
        assert_eq!(parse(52, 2), Some((52, Some(false))));
        assert_eq!(parse(66, 3), Some((66, Some(true))));
        assert_eq!(parse(52, 0x1A), None);
        assert_eq!(parse(1, 0), None);
        assert_eq!(parse(99, 4), None);
        assert_eq!(parse(100, 4).is_some(), protocol == AulaAudio);
        assert_eq!(parse(20, 0).is_some(), protocol == AulaAudio);
    }
}

#[test]
fn epos_targets_and_gate_do_not_cross() {
    let mut r = report::<107>(&[1, 0xEB, 0xFE, 1, 0, 4, 0, 0, 0, 6]);
    r[13..18].copy_from_slice(&[1, 0, 9, 0, 0]);
    assert_eq!(EposRx.online(&r), Some(false));
    r[17] = 1;
    assert_eq!(EposRx.online(&r), Some(true));
    assert_eq!(EposRx.parse(&r), None);
    r[13..18].copy_from_slice(&[0x12, 0, 3, 0, 43]);
    assert_eq!(EposUsb.parse(&r), Some((43, None)));
    assert_eq!(EposRx.parse(&r), None);
    r[7] = 4;
    assert_eq!(EposRx.parse(&r), Some((43, None)));
    r[18] = 1;
    assert_eq!(EposRx.parse(&r), None);
}

#[test]
fn evision_and_cd28s_do_not_share_reply_rules() {
    let mut r = report::<64>(&[4, 0x20, 0, 0x1A, 6, 0, 0, 0, 12, 1]);
    assert!(echo(&report::<64>(TELINK), TELINK));
    assert!(!echo(&r, TELINK));
    for protocol in [Akko, Mx2, Mx3] {
        assert_eq!(protocol.parse(&r), Some((12, Some(true))));
        assert_eq!(protocol.parse(&r[..63]), None);
    }
    r[1] = 0;
    assert_eq!(Mx2.parse(&r), None);
    r[0] = 5;
    r[9] = 2;
    assert_eq!(Cd28s.parse(&r), Some((12, Some(true))));
    r[7] = 0xFE;
    assert_eq!(Cd28s.parse(&r), None);
    let mut k = report::<64>(&[4, 0xAA, 0, 0xAA]);
    assert_eq!(K63.online(&k), Some(false));
    k[8] = 0xFF;
    assert_eq!(K63.online(&k), Some(true));
    k[3] = 0x9A;
    k[8] = 24;
    assert_eq!(K63.parse(&k), Some((24, Some(false))));
    k[7] = 1;
    assert_eq!(K63.parse(&k), None);
    let mut m = report::<64>(&[0xA1, 2]);
    m[20..23].copy_from_slice(&[2, 0x25, 1]);
    assert_eq!(M50.parse(&m), Some((1, None)));
    m[21] ^= 1;
    assert_eq!(M50.parse(&m), None);
}

#[test]
fn unnumbered_input_retains_windows_id_and_model_specific_offsets() {
    let mut r = report::<65>(&[0, 0x12, 1, 0, 0, 0, 7, 0, 0, 1, 0, 66]);
    assert_eq!(Falchion.parse(&r), Some((66, Some(true))));
    assert_eq!(Rog.parse(&r), Some((7, Some(true))));
    r[6] = 0;
    assert_eq!(Rog.parse(&r), None);
    r[..4].copy_from_slice(&[0, 0xC0, 0x0A, 3]);
    assert_eq!(Aw610m.parse(&r), None);
    r[3] = 4;
    assert_eq!(Aw610m.parse(&r), Some((66, Some(false))));
    r[7] = 2;
    assert_eq!(Aw610m.parse(&r), None);
    let mut x = report::<65>(&[0, 0x55, 0x12, 5, 0, 0, 19, 0, 0x21]);
    assert_eq!(X7.parse(&x), Some((19, Some(false))));
    x[8] = 0x20;
    assert_eq!(X7.parse(&x), None);
}

#[test]
fn mouse_uni_requires_both_checksums_and_connected_status() {
    let mut init = report::<64>(&[8, 0xFD, 0, 0x38]);
    init[12] = 64;
    init[13] = !sum_u8(&init[..13]);
    assert_eq!(Ipi.online(&init), Some(true));
    init[4] ^= 1;
    assert_ne!(Ipi.online(&init), Some(true));
    let mut r = report::<64>(&[8, 2, 0, 0, 4, 1, 1, 0x80 | 31]);
    r[9] = !sum_u8(&r[..9]);
    assert_eq!(Ipi.parse(&r), Some((31, Some(true))));
    r[6] = 0;
    r[9] = !sum_u8(&r[..9]);
    assert_eq!(Ipi.parse(&r), None);
    r[6] = 1;
    assert_eq!(Ipi.parse(&r), None);
}

#[test]
fn jm_and_aula_gate_status_before_reading_the_mouse() {
    assert_eq!((jm(3)[16], jm(4)[16]), (0x4A, 0x49));
    assert_eq!(Dareu.parse(&jm(4)), None);
    let mut r = jm(3);
    r[6] = 1;
    r[16] = compx_checksum(&r[..16]);
    assert_eq!(Dareu.online(&r), Some(true));
    r[6] = 0;
    r[16] = compx_checksum(&r[..16]);
    assert_eq!(Dareu.online(&r), Some(false));
    r[1] = 4;
    r[7] = 2;
    r[16] = compx_checksum(&r[..16]);
    assert_eq!(Dareu.parse(&r), Some((0, Some(true))));
    r[6] = 50;
    assert_eq!(Dareu.parse(&r), None);
    let mut a = report::<64>(&[0x0A, 0xD0, 2, 0, 1]);
    assert_eq!(AulaMouse.online(&a), Some(true));
    a[4] = 0;
    assert_eq!(AulaMouse.online(&a), Some(false));
    a[1] = 0x81;
    a[18] = 57;
    assert_eq!(AulaMouse.parse(&a), Some((57, Some(false))));
    a[17] = 2;
    assert_eq!(AulaMouse.parse(&a), None);
}

#[test]
fn feature_offsets_and_wired_identity() {
    let mut y = report::<520>(Y95_BATTERY);
    assert_eq!(Y95.parse(&y), None);
    y[8] = 55;
    assert_eq!(Y95.parse(&y[..9]), None);
    assert_eq!(Y95.parse(&y[..10]), Some((55, None)));
    assert_eq!(Y95.parse(&y), Some((55, None)));
    let mut d = report::<33>(&[0x0C, 0, 0x20]);
    d[18..20].copy_from_slice(&[11, 1]);
    assert_eq!(Delux.parse(&d), Some((11, Some(true))));
    d[18] = 0;
    assert_eq!(Delux.parse(&d), None);
    let mut b = report::<64>(&[3, 0x50, 0, 0x0B, 0, 1, 0x80 | 87]);
    for seq in [0, 2, 4] {
        b[4] = seq;
        assert_eq!(Beiyin.parse(&b), (seq != 4).then_some((87, Some(true))));
    }
    let mut w = report::<33>(&[0, 0x30, 0, 1, 0x0B]);
    w[5..9].copy_from_slice(b"M302");
    w[14..16].copy_from_slice(&[92, 1]);
    assert_eq!(EweadnUsb.parse(&w), Some((92, Some(true))));
    w[15] = 0;
    assert_eq!(EweadnUsb.parse(&w), None);
    w[15] = 1;
    w[5] = 0;
    assert_eq!(EweadnUsb.parse(&w), None);
}
