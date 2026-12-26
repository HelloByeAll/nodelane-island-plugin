use super::*;

#[test]
fn sony_needs_a_connected_b0_frame() {
    let mut frame = [0xB0, 0, 1, 37, 0x28, 0, 0, 0];
    assert_eq!(sony_level(&frame), Some(37));
    assert_eq!(sony_level(&frame[..7]), None);
    frame[4] = 0x20;
    assert_eq!(sony_level(&frame), None);
    frame[4] = 8;
    for invalid in [0, 101, 0x80] {
        frame[3] = invalid;
        assert_eq!(sony_level(&frame), None);
    }
}

#[test]
fn savage_unnumbered_reply_excludes_echo() {
    let mut frame = [0; 65];
    frame[1] = 0x8B;
    frame[8] = 0x74;
    assert_eq!(savage_level(&frame), None);
    frame[2] = 54;
    assert_eq!(savage_level(&frame), Some(54));
    assert_eq!(savage_level(&frame[1..]), None);
    frame[1] = 0x8C;
    assert_eq!(savage_level(&frame), None);
}

#[test]
fn link_battery_and_pushed_status_have_separate_link_checks() {
    let mut frame = [0; 64];
    frame[..2].copy_from_slice(&[0xB4, 6]);
    frame[20] = 0x80 | 49;
    assert_eq!(skn_level(&frame, false), Some((49, true)));
    frame[20] = 0x80;
    assert_eq!(skn_level(&frame, true), None);
    frame[..6].copy_from_slice(&[0xB6, 0xE2, 0, 1, 0, 29]);
    assert_eq!(skn_level(&frame, true), Some((29, false)));
    assert_eq!(skn_level(&frame[..21], true), Some((29, false)));
    assert_eq!(skn_level(&frame[..20], true), None);
    assert_eq!(skn_level(&frame, false), None);
    frame[3] = 0;
    assert_eq!(skn_level(&frame, true), None);
}

#[test]
fn falcon_reply_must_match_the_selected_input_report() {
    let mut frame = [0; 64];
    frame[..4].copy_from_slice(&[0xA1, 2, 0x25, 71]);
    assert_eq!(ldms_level(&frame, 64, 0xA1), Some(71));
    assert_eq!(ldms_level(&frame[..33], 64, 0xA1), None);
    assert_eq!(ldms_level(&frame[..33], 33, 0xA0), None);
    frame[0] = 0xA0;
    assert_eq!(ldms_level(&frame, 64, 0xA1), None);
    assert_eq!(ldms_level(&frame[..33], 33, 0xA0), Some(71));
    frame[3] = 0;
    assert_eq!(ldms_level(&frame[..33], 33, 0xA0), None);
}
