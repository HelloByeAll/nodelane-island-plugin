use super::*;
use crate::usb::io::compx_checksum;
use endpoints::{MODELS, Model};

fn model(vid: u16, pid: u16) -> Model {
    *MODELS.iter().find(|m| m.id == (vid, pid)).unwrap()
}

#[test]
fn routes_keep_existing_readers_and_shared_ids_separate() {
    assert_eq!(MODELS.len(), 27);
    for (i, m) in MODELS.iter().enumerate() {
        assert!(supports_vid(m.id.0));
        assert!(MODELS[..i].iter().all(|x| x.id != m.id));
        let request = m.protocol.request();
        assert_eq!(m.protocol.decode(request), None);
        assert_eq!(m.protocol.decode(&request[..request.len() - 1]), None);
        if let Some(first) = m.protocol.handshake() {
            assert_eq!(first.len(), request.len());
            assert!(!m.protocol.ready(first));
            assert!(!m.protocol.ready(&[]));
        }
    }
    assert!(!supports_vid(0xFFFF));
    assert!(
        !MODELS
            .iter()
            .any(|m| matches!(m.id, (0x391D, 0x2A06) | (0x395A, 6) | (0x3837, 0x3033)))
    );
    let hi = model(0x258A, 0x02D7);
    assert!(hi.resolve("X98 Wireless 8K Dongle", 64).is_none());
    assert_eq!(hi.resolve("LB Hi87 Pro", 64).unwrap().protocol, Hi87);
    let aula = model(0x05AC, 0x024F);
    assert!(aula.resolve("F108Pro Dongle", 33).is_none());
    assert!(aula.resolve("F98Pro V3 Dongle", 33).is_some());
    let fb = model(0x3554, 0xFB35);
    assert_eq!(fb.resolve("Reload", 17).unwrap().protocol, Reload);
    assert_eq!(
        fb.resolve("2.4G Wireless 8K Receiver", 17)
            .unwrap()
            .protocol,
        Shared8k
    );
    assert!(fb.resolve("G53 Ultra", 17).is_none());
    assert!(model(0x3654, 0x4255).resolve("DaiLingG3", 65).is_none());
    assert!(model(0x395A, 0xA).resolve("V12L RECEIVER", 64).is_none());
}

#[test]
fn interface_collection_and_alternate_endpoint_constraints() {
    for (vid, pid, mi, col, usage) in [
        (0x0ECB, 0x20D9, 3, 2, (0xFF13, 1)),
        (0x35BB, 0xA239, 3, 2, (0xFF02, 2)),
        (0x36EB, 0x1074, 3, 2, (0x008C, 1)),
        (0x372E, 0x10AD, 2, 4, (0xFF10, 0x10)),
        (0x41E4, 0x2201, 1, 6, (0xFF00, 1)),
    ] {
        let m = model(vid, pid);
        let len = m.protocol.request().len();
        let lengths = if m.protocol == G87 {
            (8, 0, len)
        } else {
            (len, len, 0)
        };
        assert!(m.endpoint(Some(mi), Some(col), usage, lengths));
        assert!(!m.endpoint(None, Some(col), usage, lengths));
        assert!(!m.endpoint(Some(mi), Some(col + 1), usage, lengths));
        assert!(!m.endpoint(Some(mi), Some(col), (1, 6), lengths));
    }
    let g75 = model(0x3837, 0x3016);
    assert!(g75.endpoint(Some(2), None, (0xFF00, 1), (8, 0, 520)));
    assert!(!g75.endpoint(Some(2), None, (0xFF00, 1), (8, 8, 520)));
    let pro = model(0x391D, 0x1A37);
    assert!(pro.endpoint(Some(1), Some(1), (0xFF00, 1), (64, 64, 0)));
    assert!(!pro.endpoint(Some(1), Some(2), (0xFF00, 1), (64, 64, 0)));
    let clear = model(0x2B0D, 0x0168);
    assert!(clear.endpoint(None, None, (0xFF90, 4), (64, 64, 0)));
    assert!(!clear.endpoint(None, None, (0xFF02, 2), (64, 64, 0)));
    let g4 = model(0x3654, 0x4255);
    assert!(g4.endpoint(Some(3), None, (0xFF02, 2), (65, 65, 0)));
    assert!(!g4.endpoint(Some(4), None, (0xFF02, 2), (64, 64, 0)));
}

#[test]
fn no_feature_or_alternate_report_fallback() {
    for (p, len) in [
        (N9, 62),
        (King, 64),
        (G2Max, 64),
        (G4, 65),
        (Tr50, 64),
        (Nut108, 33),
    ] {
        assert!(p.accepts_lengths((len, len, 0)));
        assert!(!p.accepts_lengths((len, len, 1)));
        assert!(!p.accepts_lengths((len - 1, len, 0)));
        assert!(!p.accepts_lengths((len, len + 1, 0)));
    }
    assert!(!N9.accepts_lengths((3, 0, 17)));
    assert!(!G4.accepts_lengths((64, 64, 0)));
    assert!(!G87.accepts_lengths((520, 520, 0)));
    assert!(!Gladius03.accepts_lengths((65, 65, 0)));
    assert!(!Hi87.accepts_lengths((20, 20, 0)));
    assert_eq!(Ikf.request()[0], 0x55);
    assert_eq!(G2Max.request()[0], 0xD0);
}

#[test]
fn handshake_and_online_evidence_are_both_required() {
    let mut online = frame::<64>(&[4, 0, 0, 0xAA], &[]);
    online[8] = 255;
    assert!(Cherry.ready(&online));
    online[7] = 254;
    assert!(!Cherry.ready(&online));
    let mut status = frame::<64>(&[4, 0, 0, 0x1A, 6, 0, 0, 0, 36], &[]);
    assert_eq!(Cherry.decode(&status), Some((36, None)));
    status[7] = 255;
    assert_eq!(Cherry.decode(&status), None);
    assert!(AiMouse.ready(&frame::<33>(&[12, 0x4D, 6, 0x61], &[])));
    let mut mouse = frame::<33>(&[12, 0x4D, 6, 0x69, 0, 91], &[]);
    assert_eq!(AiMouse.decode(&mouse), Some((91, None)));
    mouse[4] = 2;
    assert_eq!(AiMouse.decode(&mouse), None);
    assert!(Nut108.ready(&frame::<33>(&[0, 0x28, 2], &[])));
    assert!(!Nut108.ready(&frame::<33>(&[0, 0x28, 2], &[1])));
    let mut radio = frame::<33>(&[0, 0x2E, 0, 100, 6, 2, 2], &[]);
    assert_eq!(Nut108.decode(&radio), None);
    radio[7] = 2;
    assert_eq!(Nut108.decode(&radio), Some((100, Some(false))));
    radio[6] = 0;
    assert_eq!(Nut108.decode(&radio), None);
}

#[test]
fn keyboard_checksums_and_wired_charge_flags() {
    let mut f98 = frame::<33>(&[0, 0x20, 1, 0, 63], &[]);
    f98[32] = sum_u8(&f98[..32]);
    assert_eq!(F98.decode(&f98), Some((63, None)));
    f98[4] ^= 1;
    assert_eq!(F98.decode(&f98), None);
    let mut hi = frame::<64>(&[9, 0x87, 0, 0, 1, 0, 2, 21, 0x10], &[]);
    hi[63] = !sum_u8(&hi[..63]);
    assert_eq!(Hi87.decode(&hi), Some((21, Some(true))));
    hi[63] ^= 1;
    assert_eq!(Hi87.decode(&hi), None);
    let mut glw = frame::<65>(&[0, 0xAA, 5, 0, 0, 56], &[]);
    glw[41] = 0x80 | 37;
    glw[4] = sum_u8(&glw[5..]);
    assert_eq!(Glw.decode(&glw), Some((37, Some(true))));
    glw[40] = 1;
    assert_eq!(Glw.decode(&glw), None);
    let mut report = G75.request().to_vec();
    report[8] = 32;
    assert_eq!(G75.decode(&report), Some((32, None)));
    report[9] = 0x10;
    assert_eq!(G75.decode(&report), Some((32, Some(true))));
    report[8] = 100;
    assert_eq!(G87.decode(&report), Some((100, Some(false))));
    report[6] ^= 1;
    assert_eq!(G75.decode(&report), None);
}

#[test]
fn mouse_queries_use_the_selected_framing_and_link_status() {
    let rog = model(0x0B05, 0x1DB0);
    for (protocol, len, id) in [(Gladius, 65, 0), (Gladius03, 64, 3)] {
        assert_eq!(
            rog.resolve("ROG GLADIUS IV ACE", len).unwrap().protocol,
            protocol
        );
        let mut raw = protocol.request().to_vec();
        assert_eq!((raw.len(), raw[0]), (len, id));
        raw[5] = 28;
        assert_eq!(protocol.decode(&raw), Some((28, Some(false))));
        raw[10] = 2;
        assert_eq!(protocol.decode(&raw), None);
    }
    let mut v5 = V5.request().to_vec();
    v5[5] = 49;
    assert_eq!(V5.decode(&v5), Some((49, None)));
    v5[5] = 255;
    assert_eq!(V5.decode(&v5), None);
    let mut scyrox = frame::<64>(&[8, 0x2E, 0, 0, 70, 1, 1], &[]);
    scyrox[63] = sum_u8(&scyrox[..63]);
    assert_eq!(Scyrox.decode(&scyrox), Some((70, Some(true))));
    scyrox[6] = 0;
    scyrox[63] -= 1;
    assert_eq!(Scyrox.decode(&scyrox), None);
    for p in [King, Ajazz] {
        let mut data = p.request().to_vec();
        data[16..19].copy_from_slice(&[2, 94, 22]);
        assert_eq!(p.decode(&data), Some((94, None)));
        data[8] = 0xF0;
        data[17] = 1;
        assert_eq!(p.decode(&data), (p == Ajazz).then_some((22, Some(true))));
        data[9] = 0x40;
        assert_eq!(p.decode(&data), None);
    }
}

#[test]
fn mouse_uni_handshake_and_checksum_cover_different_lengths() {
    let mut ack = frame::<64>(&[8, 0xFD, 0, 2], &[]);
    ack[13] = !sum_u8(&ack[..13]);
    assert!(F1Pro.ready(&ack));
    ack[13] ^= 8;
    assert!(!F1Pro.ready(&ack));
    for (p, n) in [(F1Pro, 64), (F1Se, 21)] {
        let mut raw = vec![0; n];
        raw[..8].copy_from_slice(&[8, 2, 0, 0, 4, 0, 1, 0x80 | 13]);
        raw[9] = !sum_u8(&raw[..9]);
        assert_eq!(p.decode(&raw), Some((13, Some(true))));
        raw[6] = 0;
        raw[9] = !sum_u8(&raw[..9]);
        assert_eq!(p.decode(&raw), None);
    }
}

#[test]
fn headset_flags_are_specific_to_each_model() {
    let mut r = frame::<64>(&[0x55, 0x65, 58, 3], &[]);
    assert_eq!(ClearW.decode(&r), Some((58, None)));
    for p in [Taidu, Ikf] {
        assert_eq!(p.decode(&r), Some((58, Some(true))));
        r[3] = 26;
        assert_eq!(p.decode(&r), None);
        r[3] = 3;
    }
    r[0] = 2;
    assert_eq!(Ikf.decode(&r), None);
    let mut g4 = frame::<65>(&[0, 0x55, 0x65, 58, 4], &[]);
    assert_eq!(G4.decode(&g4), Some((58, Some(false))));
    g4[4] = 5;
    assert_eq!(G4.decode(&g4), None);
    assert_eq!(
        Tr50.decode(&frame::<64>(&[2, 0x12, 1, 0, 38], &[])),
        Some((38, Some(false)))
    );
    assert_eq!(Tr50.decode(&frame::<64>(&[2, 0x12, 1, 0, 0xBC], &[])), None);
    let mut g2 = frame::<64>(&[0xD0, 0x35, 0xBB, 3, 0, 1, 89, 1], &[]);
    for n in [3, 4, 10] {
        g2[3] = n;
        assert_eq!(G2Max.decode(&g2), Some((89, (n != 3).then_some(true))));
    }
    for (index, val) in [(0, 0xED), (3, 6), (5, 0), (6, 0), (7, 3)] {
        let mut bad = g2;
        bad[index] = val;
        assert_eq!(G2Max.decode(&bad), None);
    }
}

#[test]
fn reload_voltage_interpolates_and_never_substitutes_missing_data() {
    for (mv, pct, expected) in [
        (3702u16, 88, Some(29)),
        (4115, 0, Some(99)),
        (0, 44, Some(44)),
        (0, 0, None),
        (4800, 91, None),
        (3049, 91, None),
    ] {
        let mut r = frame::<17>(&[8, 4, 0, 0, 0, 4, pct, 1], &[]);
        r[8..10].copy_from_slice(&mv.to_be_bytes());
        r[16] = compx_checksum(&r[..16]);
        assert_eq!(Reload.decode(&r), expected.map(|n| (n, Some(true))));
        r[16] ^= 1;
        assert_eq!(Reload.decode(&r), None);
    }
}

#[test]
fn paired_model_must_stay_online_and_unchanged() {
    for (before, link, after, commands, result) in [
        (19, 1, 19, &[1, 3, 4, 1][..], Some((56, Some(false)))),
        (23, 1, 13, &[1, 3, 4, 1], None),
        (20, 0, 20, &[1, 3], None),
        (17, 1, 17, &[1], None),
    ] {
        let mut sent = Vec::new();
        let sample = compx::paired(|request| {
            assert_eq!((request.len(), sum_u8(request)), (17, 0x55));
            sent.push(request[1]);
            let mut reply = [0; 17];
            reply[..2].copy_from_slice(&request[..2]);
            match request[1] {
                1 => {
                    reply[5] = 7;
                    let mid = if sent.len() == 1 { before } else { after };
                    reply[10..13].copy_from_slice(&[41, mid, 5]);
                }
                3 => reply[5..7].copy_from_slice(&[1, link]),
                4 => reply[5..8].copy_from_slice(&[2, 56, 0]),
                _ => unreachable!(),
            }
            reply[16] = compx_checksum(&reply[..16]);
            Some(reply.to_vec())
        });
        assert_eq!(sent, commands);
        assert_eq!(sample, result);
    }
    assert_eq!(compx::paired(|req| Some(req.to_vec())), None);
}

#[test]
fn race_requires_fresh_ack_bounded_messages_and_no_cached_tail() {
    let ack = [5, 0x5B, 3, 0, 0xD6, 12, 0];
    let event = [5, 0x5D, 5, 0, 0xD6, 12, 0, 0, 83];
    let mut raw = frame::<62>(&[7, 7, 0x80], &[]);
    raw[3..10].copy_from_slice(&ack);
    raw[10..19].copy_from_slice(&event);
    let mut stream = headsets::Race::default();
    assert_eq!(stream.push(&event), Ok(None));
    assert_eq!(stream.push(headsets::fragment(&raw).unwrap()), Ok(None));
    assert_eq!(stream.push(&event[..2]), Ok(None));
    assert_eq!(stream.push(&event[..2]), Ok(None));
    assert_eq!(stream.push(&event[2..]), Ok(Some(83)));
    raw[1] = 60;
    assert_eq!(headsets::fragment(&raw), None);
    assert!(stream.push(&[5, 0x5B, 1, 4]).is_err());
    let mut rejected = ack;
    rejected[6] = 1;
    assert!(headsets::Race::default().push(&rejected).is_err());
}

#[test]
fn am_case_uses_one_integer_in_ordered_fragments() {
    let read = |text: &[u8], reversed: bool| {
        let n = text.len().div_ceil(13) as u8;
        let mut chunks = text.chunks(13).enumerate();
        headsets::case_status(|_| {
            let (i, part) = if reversed {
                chunks.next_back()?
            } else {
                chunks.next()?
            };
            let mut r = frame::<21>(&[2, 0xEE, 0xEE, i as u8, n], &[0xEF, 0xEF]);
            r[5..5 + part.len()].copy_from_slice(part);
            Some(r.to_vec())
        })
    };
    let valid = br#"{"L":12,"R":64,"case":on,"UPDATE-BAT-CHA":39}"#;
    assert_eq!(read(valid, false), Some((39, None)));
    assert_eq!(read(valid, true), None);
    for bad in [
        "0",
        "101",
        "true",
        "\"48\"",
        "1,\"UPDATE-BAT-CHA\":2",
        "1.7",
    ] {
        let text = format!("{{\"UPDATE-BAT-CHA\":{bad}}}");
        assert_eq!(read(text.as_bytes(), false), None);
    }
}
