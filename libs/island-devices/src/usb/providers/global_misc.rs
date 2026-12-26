//! Global single-device peripheral wireless battery protocols:
//! Alienware, Arbiter, Areson, Audeze, Bloody, CHERRY, Cooler Master, Endgame Gear, Fantech,
//! Finalmouse, Fractal, Glorious, G-Wolves, iRocks, Jabra, JBL,
//! Keychron, LAMZU, Lunafury, MSI, Ninjutso / Sprime, NZXT, Plantronics / Poly, Pulsar, Red Square,
//! Saitek, Skullcandy, Sony (INZONE / PULSE Explore), Valve Steam Controller,
//! Turtle Beach, URX, VAXEE, WLmouse, Wraith, and BenQ ZOWIE.

use super::reports;
mod saitek;
mod sora_v2;

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use windows::Win32::Devices::HumanInterfaceDevice::{HidP_Feature, HidP_Input, HidP_Output};

use crate::{
    battery::Batch,
    model::{DeviceParts, Kind, PartBattery},
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{
            Collection, HidHandle, any_keyboard_key_pressed, compx_checksum, strip_zero_report_id,
            sum_u8,
        },
    },
};

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x0461 // Alienware AW610M
            | 0x046A // CHERRY
            | 0x047F // Plantronics / Poly
            | 0x04A5 // BenQ ZOWIE
            | 0x054C // Sony (INZONE Mouse-A / PULSE Explore)
            | 0x0738 // Saitek SST
            | 0x093A // PixArt (Ninjutso Sora V3 / Wraith W1)
            | 0x0B0E // Jabra
            | 0x0DB0 // MSI
            | 0x0ECB // JBL
            | 0x10F5 // Turtle Beach
            | 0x14A5 // iRocks
            | 0x1915 // Nordic (Ninjutso Sora V2 / Sprime PM1)
            | 0x1956 // Bloody
            | 0x1E71 // NZXT
            | 0x2516 // Cooler Master
            | 0x258A // Sinowealth (Glorious)
            | 0x25A7 // Areson / Fantech / Redragon
            | 0x28DE // Valve Steam Controller Puck
            | 0x3057 // VAXEE
            | 0x3329 // Audeze
            | 0x3367 // Endgame Gear
            | 0x33E4 // G-Wolves
            | 0x342D // Red Square
            | 0x3434 // Keychron
            | 0x34F0 // Skullcandy
            | 0x361D // Finalmouse
            | 0x36A7 // WLmouse
            | 0x36B0 // URX
            | 0x36BC // Fractal Design
            | 0x3710 // Pulsar
            | 0x373E // Arbiter Studio / LAMZU / Lunafury
            | 0x37B0 // LAMZU Aurora
            | 0x413C // Alienware Pro Wireless Keyboard
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    match (receiver.vid, receiver.pid) {
        // Alienware
        (0x0461, 0x4EC0) => query_aw610m(receiver, batch),
        (0x413C, 0x211D) => query_alienware_pro_kb(receiver, batch),

        // 373E 为多家共用，只查各自明确列出的 PID。
        (0x373E, 0x000A | 0x0039 | 0x0067) => query_arbiter(receiver, batch),
        (0x373E, 0x0032 | 0x0033 | 0x0054 | 0x0084 | 0x0086) => query_lunafury(receiver, batch),
        (0x373E | 0x37B0, _) => query_lamzu_aurora(receiver, batch),

        // Areson & Fantech / Redragon (VID 0x25A7)
        (0x25A7, 0xFA07 | 0xFA08) => query_areson(receiver, batch),
        (0x25A7, 0xFA7C | 0xFA7E) => query_fantech(receiver, batch),

        // Audeze Maxwell
        (0x3329, 0x4B18 | 0x4B19 | 0x4B28 | 0x4B29) => query_audeze(receiver, activity, batch),

        (0x1956, 0x3031 | 0x3064) => query_bloody(receiver, batch),

        // CHERRY MX 3.0S Wireless / MX 2.0S WL Pro / MW5500
        (0x046A, 0x00EA) => query_cherry(receiver, batch),
        (0x046A, 0x01DE | 0x01E0) => query_cherry_mx2(receiver, batch),
        (0x046A, 0x0133) => query_mw5500(receiver, batch),

        // Cooler Master MM712 / MM731
        (0x2516, 0x01B7) => query_coolermaster(receiver, batch),

        // Endgame Gear XM2we
        (0x3367, 0x1961) => query_xm2we(receiver, batch),

        // Finalmouse UltralightX
        (0x361D, 0x0100) => query_finalmouse(receiver, batch),

        // Fractal Design Scape
        (0x36BC, 0x0001) => query_fractal(receiver, batch),

        // Glorious Model O / O- / D / D- Wireless
        (0x258A, 0x2022..=0x2025) => query_glorious(receiver, batch),

        // G-Wolves wireless receivers
        (0x33E4, _) => query_gwolves(receiver, batch),

        // Pulsar 的 CompX 型号由 compx_atk 独占，不能跳过活动门槛再次发送查询。
        (0x3710, 0x5403) => query_pulsar_sonix(receiver, batch),

        // iRocks M31R
        (0x14A5, 0xC009) => query_irocks(receiver, batch),

        // Jabra Link 380 / 390
        (0x0B0E, 0x24C7..=0x24CA | 0x24E9 | 0x2E57) => query_jabra(receiver, activity, batch),

        // JBL Quantum
        (0x0ECB, 0x206B) => query_jbl_quantum350(receiver, batch),
        (0x0ECB, 0x2125 | 0x213B | 0x2127 | 0x213E | 0x218D | 0x21A7 | 0x219A) => {
            query_jbl_hidv3(receiver, batch)
        }

        // Keychron Link-KM & Ultra-Link 8K
        (0x3434, 0xD026 | 0xD028 | 0xD048) => query_keychron(receiver, batch),

        // MSI wireless mice & keyboards
        (0x0DB0, 0x9E22 | 0x0D3C | 0x0D4C | 0x1FC6 | 0x1620) => query_msi(receiver, batch),

        // Ninjutso Sora V3 & Wraith W1 / W1 Freestyle (VID 0x093A)
        (0x093A, 0xEB02) => query_ninjutso_sora_v3(receiver, batch),
        (0x093A, 0x522C) => query_wraith(receiver, batch),

        // Ninjutso Sora V2 & Sprime PM1 (VID 0x1915)
        (0x1915, 0xAE11..=0xAE16 | 0xAE1C | 0xAE8A | 0xAE8C) => sora_v2::query(receiver, batch),
        (0x1915, 0xAC1C | 0xAD8C) => query_sprime(receiver, batch),

        // NZXT Lift Elite Wireless
        (0x1E71, 0x2101 | 0x2129) => query_nzxt(receiver, batch),

        // Plantronics / Poly BT600
        (0x047F, 0x02EE | 0x02F7) => query_plantronics(receiver, batch),

        // Red Square Alumix TKL
        (0x342D, 0xE411) => query_redsquare(receiver, batch),

        (0x0738, 0x1709) => saitek::query(receiver, batch),

        // Skullcandy PLYR / Crusher PLYR 720
        (0x34F0, 0x3210 | 0x5310) => query_skullcandy(receiver, batch),

        // Sony INZONE Mouse-A and PlayStation Link PULSE Explore
        (0x054C, 0x0ECC) => query_sony_pulse_explore(receiver, batch),
        (0x054C, 0x0FAE | 0x0FAF) => query_inzone_mouse(receiver, batch),

        // Valve Steam Controller Puck (Proteus / Nereid)
        (0x28DE, 0x1304 | 0x1305) => query_steam(receiver, activity, batch),

        // Turtle Beach wireless transmitters
        (0x10F5, 0x229B | 0x2285 | 0x225E | 0x2250 | 0x2251) => query_turtlebeach(receiver, batch),

        // URX Core75 Wireless
        (0x36B0, 0x3002) => query_urx(receiver, batch),

        // VAXEE wireless dongles
        (0x3057, 0x1001 | 0x1002 | 0x2001 | 0x2002) => query_vaxee(receiver, batch),

        // 初代 4K 直连只使用 FF1C，不能回退到其他型号的 Feature 0。
        (0x36A7, 0xA888) => query_wlmouse_4k(receiver, batch),
        (0x36A7, _) => query_wlmouse(receiver, batch),

        // BenQ ZOWIE EC-CW / U2 / DW
        (0x04A5, 0x8005 | 0x8006 | 0x8008 | 0x800A) => query_zowie(receiver, activity, batch),

        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Shared Helpers
// ---------------------------------------------------------------------------

fn can_output(col: &Collection, report_id: u8, min_len: usize) -> bool {
    col.output_len >= min_len && (col.supports_output(report_id) || col.has_constant_only_output())
}

fn unique_collection(
    collections: &[Collection],
    predicate: impl Fn(&Collection) -> bool,
) -> Option<&Collection> {
    let mut iter = collections.iter().filter(|c| predicate(c));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

// topology 按物理 USB 父节点分组。先数同用途集合，再核对 HID 属性，不能因另一集合缺证而误判唯一。
fn vendor_collection(receiver: &UsbReceiver, page: u16, usage: u16) -> Option<&Collection> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (page, usage)
    })?;
    ((col.vid, col.pid) == (receiver.vid, receiver.pid)).then_some(col)
}

fn drain_bounded(handle: &mut HidHandle, batch: &Batch, limit: usize, timeout: Duration) -> bool {
    for _ in 0..limit {
        if handle.read_raw(batch, timeout).is_none() {
            return true;
        }
    }
    false
}

const REPORT_83_QUERY: [u8; 7] = [0x00, 0x00, 0x00, 0x02, 0x02, 0x00, 0x83];

fn parse_report_83(reply: &[u8]) -> Option<(u8, bool)> {
    let payload = strip_zero_report_id(reply);
    match payload {
        [
            0xA1 | 0xA2,
            0x00,
            0x02,
            0x02,
            0x00,
            0x83,
            charge @ 0..=1,
            level @ 1..=100,
            ..,
        ] => Some((*level, *charge != 0)),
        _ => None,
    }
}

fn poll_mouse_feature(
    col: &Collection,
    batch: &Batch,
    attempts: usize,
    request: &[u8],
    parse: impl Fn(&[u8]) -> Option<(u8, bool)>,
) -> Option<(u8, bool)> {
    if !reports::full(col, HidP_Feature, 0, 65, true) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    if !handle.set_feature(batch, request, Duration::from_millis(400)) {
        return None;
    }
    for _ in 0..attempts {
        if !batch.sleep(Duration::from_millis(50)) {
            return None;
        }
        if let Some(reply) = handle.get_feature(batch, 0x00, Duration::from_millis(300))
            && reply.len() == 65
            && let Some(parsed) = parse(&reply)
        {
            return Some(parsed);
        }
    }
    None
}

const COMPX_LEN: usize = 17;

fn make_compx_request(cmd: u8) -> [u8; COMPX_LEN] {
    let mut frame = [0u8; COMPX_LEN];
    frame[0] = 0x08;
    frame[1] = cmd;
    frame[16] = compx_checksum(&frame[..16]);
    frame
}

// ---------------------------------------------------------------------------
// 1. Alienware (AW610M & Pro Wireless Gaming Keyboard)
// ---------------------------------------------------------------------------

const AW610M_QUERY: [u8; 3] = [0x00, 0xC0, 0x0A];

fn parse_aw610m_reply(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = strip_zero_report_id(report);
    match payload {
        [
            0xC0,
            0x0A,
            0x04,
            0x00,
            0x01,
            0x46,
            charge @ 0..=1,
            0x00,
            _,
            0x02,
            level @ 1..=100,
            ..,
        ] => Some((*level, Some(*charge == 1))),
        _ => None,
    }
}

fn query_aw610m(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.interface, c.usage_page, c.usage) == (Some(2), 0xFF00, 0x0001)
            && (c.input_len, c.output_len, c.feature_len) == (65, 65, 0)
    })?;
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    for _ in 0..3 {
        if !handle.write(batch, &AW610M_QUERY, Duration::from_millis(300)) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(300);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            let Some(report) = handle.read_raw(batch, rem) else {
                break;
            };
            if let Some((level, charging)) = parse_aw610m_reply(&report) {
                return Some(vec![UsbReading::named(
                    "Alienware AW610M",
                    Kind::Mouse,
                    level,
                    charging,
                )]);
            }
        }
    }
    None
}

fn make_alienware_pro_kb_request() -> [u8; 65] {
    let mut frame = [0u8; 65];
    frame[1] = 0x0E;
    frame[2] = 0xA1;
    frame
}

fn parse_alienware_pro_kb_reply(frame: &[u8]) -> Option<(u8, bool)> {
    if frame.len() < 4 {
        return None;
    }
    let start = [0usize, 1]
        .into_iter()
        .find(|&i| frame.len() > i + 2 && frame[i] == 0x0E && frame[i + 1] == 0xA1)?;
    let level = frame[start + 2];
    if !(1..=100).contains(&level) {
        return None;
    }
    let state = frame.get(start + 3).copied().unwrap_or(0);
    Some((level, state == 0x04))
}

fn query_alienware_pro_kb(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = receiver.collections.iter().find(|c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF00, 0x0001)
            && c.feature_len >= 65
            && c.input_len >= 4
            && c.supports_feature(0x00)
    })?;
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 4);
    let req = make_alienware_pro_kb_request();
    if !handle.set_feature(batch, &req, Duration::from_millis(350)) {
        return None;
    }
    for _ in 0..6 {
        let Some(frame) = handle.read_hidapi(batch, 65, Duration::from_millis(250)) else {
            continue;
        };
        if let Some((level, charging)) = parse_alienware_pro_kb_reply(&frame) {
            return Some(vec![UsbReading::named(
                "Alienware Pro Wireless Gaming Keyboard",
                Kind::Keyboard,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 2. Arbiter Studio Akitsu
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArbiterReply {
    Battery(u8, bool),
    Asleep,
}

fn parse_arbiter_reply(r: &[u8]) -> Option<ArbiterReply> {
    let (status, chg, level) = if r.len() >= 9 && r[4] == 0x02 && r[6] == 0x83 {
        (r[1], r[7], r[8])
    } else if r.len() >= 8 && r[3] == 0x02 && r[5] == 0x83 {
        (r[0], r[6], r[7])
    } else {
        return None;
    };
    if status == 0xA0 {
        return Some(ArbiterReply::Asleep);
    }
    if !matches!(status, 0xA1 | 0xA2) || !(1..=100).contains(&level) {
        return None;
    }
    Some(ArbiterReply::Battery(level, chg == 1))
}

fn query_arbiter(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = match receiver.pid {
        0x000A => "Arbiter Studio Akitsu",
        0x0039 => "Arbiter Studio Akitsu 3950",
        0x0067 => "Arbiter Studio Akitsu Medium",
        _ => return None,
    };
    for col in &receiver.collections {
        if col.usage_page != 0xFFFF || col.feature_len != 65 || !col.supports_feature(0x00) {
            continue;
        }
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        for _ in 0..2 {
            if !handle.set_feature(batch, &REPORT_83_QUERY, Duration::from_millis(350)) {
                break;
            }
            if !batch.sleep(Duration::from_millis(100)) {
                return None;
            }
            let Some(reply) = handle.get_feature(batch, 0x00, Duration::from_millis(300)) else {
                continue;
            };
            match parse_arbiter_reply(&reply) {
                Some(ArbiterReply::Battery(level, charging)) => {
                    return Some(vec![UsbReading::named(
                        name,
                        Kind::Mouse,
                        level,
                        Some(charging),
                    )]);
                }
                Some(ArbiterReply::Asleep) => return None,
                None => {}
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 3. Areson (Redragon FA07 / FA08)
// ---------------------------------------------------------------------------

fn parse_areson_reply(r: &[u8]) -> Option<(u8, bool)> {
    let b = r.get(..COMPX_LEN)?;
    if sum_u8(b) != 0x55 || b[0] != 0x09 || b[1] != 0x04 || b[2] != 0x00 || b[6] > 10 {
        return None;
    }
    Some((b[6] * 10, b[7] != 0))
}

fn query_areson(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let cmd = receiver.collections.iter().find(|c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.feature_len >= COMPX_LEN
            && c.supports_feature(0x08)
    })?;
    let rep = receiver.collections.iter().find(|c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF01, 0x0000)
            && c.input_len >= COMPX_LEN
            && c.supports_input(0x09)
    })?;
    let mut rep_handle = rep.open_read_only()?;
    let mut cmd_handle = cmd.open_read_write()?;
    rep_handle.drain_inputs(batch, 4);
    let req = make_compx_request(0x04);
    for attempt in 0..2 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(200)) {
            return None;
        }
        if !cmd_handle.set_feature(batch, &req, Duration::from_millis(350)) {
            break;
        }
        let deadline = Instant::now() + Duration::from_millis(750);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            let timeout = rem.min(Duration::from_millis(250));
            let Some(frame) = rep_handle.read_hidapi(batch, 64, timeout) else {
                break;
            };
            if let Some((level, charging)) = parse_areson_reply(&frame) {
                return Some(vec![UsbReading::named(
                    "Redragon wireless mouse",
                    Kind::Mouse,
                    level,
                    Some(charging),
                )]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 4. Audeze Maxwell / Maxwell 2
// ---------------------------------------------------------------------------

const AUDEZE_MSG_SIZE: usize = 62;
const AUDEZE_BATTERY_MARKER: [u8; 4] = [0xD6, 0x0C, 0x00, 0x00];
const AUDEZE_BATTERY_QUERY: &[u8] = &[0x06, 0x07, 0x80, 0x05, 0x5A, 0x03, 0x00, 0xD6, 0x0C];

const AUDEZE_FULL_SEQUENCE: &[&[u8]] = &[
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x20],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x25],
    &[0x06, 0x07, 0x80, 0x05, 0x5A, 0x03, 0x00, 0x07, 0x1C],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x28],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x83, 0x2C, 0x01],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x83, 0x2C, 0x07],
    &[0x06, 0x07, 0x00, 0x05, 0x5A, 0x03, 0x00, 0x07, 0x1C],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x2D],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x2C],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x83, 0x2C, 0x0B],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x24],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x2F],
    AUDEZE_BATTERY_QUERY,
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x22],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x83, 0x2C, 0x0B],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x24],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x01, 0x09, 0x2C],
    &[0x06, 0x08, 0x80, 0x05, 0x5A, 0x04, 0x00, 0x83, 0x2C, 0x07],
];

#[derive(Default)]
struct AudezeState {
    short_useless: bool,
    up_since: Option<Instant>,
}

fn find_audeze_level(data: &[u8]) -> Option<u8> {
    let mut start = 0usize;
    while start + 5 <= data.len() {
        let pos = data[start..]
            .windows(4)
            .position(|w| w == AUDEZE_BATTERY_MARKER)?;
        let idx = start + pos;
        let level = *data.get(idx + 4)?;
        if level <= 100 {
            return Some(level);
        }
        start = idx + 1;
    }
    None
}

fn newest_audeze_level(frames: &[Vec<u8>]) -> Option<u8> {
    frames.iter().rev().find_map(|f| find_audeze_level(f))
}

fn audeze_no_headset_linked<'a>(
    usb_product: Option<&'a str>,
    collection_products: impl IntoIterator<Item = &'a str>,
) -> bool {
    usb_product
        .into_iter()
        .chain(collection_products)
        .any(|p| p.trim().to_ascii_lowercase().ends_with("dongle"))
}

fn run_audeze_sequence(
    handle: &mut HidHandle,
    batch: &Batch,
    requests: &[&[u8]],
) -> Option<(Vec<Vec<u8>>, bool)> {
    let mut frames = Vec::new();
    let mut unanswered = 0usize;
    for req in requests {
        let mut pkt = [0u8; AUDEZE_MSG_SIZE];
        pkt[..req.len()].copy_from_slice(req);
        if !handle.write(batch, &pkt, Duration::from_millis(300)) {
            break;
        }
        if !batch.sleep(Duration::from_millis(60)) {
            return None;
        }
        if let Some(frame) = handle.get_input_report(batch, 0x07, Duration::from_millis(250)) {
            frames.push(frame);
        } else if frames.is_empty() {
            unanswered += 1;
            if unanswered >= 3 {
                return Some((frames, false));
            }
        }
    }
    for _ in 0..2 {
        if !batch.sleep(Duration::from_millis(60)) {
            return None;
        }
        if let Some(frame) = handle.get_input_report(batch, 0x07, Duration::from_millis(250)) {
            frames.push(frame);
        }
    }
    Some((frames, true))
}

fn query_audeze(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if audeze_no_headset_linked(
        receiver.usb_product.as_deref(),
        receiver.collections.iter().map(|c| c.product.as_str()),
    ) {
        let state_key = format!("{}#audeze", receiver.instance);
        activity.state_mut::<AudezeState>(&state_key).up_since = None;
        return None;
    }

    let cands: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (0xFF13, 0x0001)
                && can_output(c, 0x06, AUDEZE_MSG_SIZE)
                && c.input_len >= AUDEZE_MSG_SIZE
                && c.supports_input(0x07)
        })
        .collect();
    if cands.is_empty() {
        return None;
    }

    let state_key = format!("{}#audeze", receiver.instance);
    let short_first = !activity.state_mut::<AudezeState>(&state_key).short_useless;

    let mut found_level = None;
    for col in cands {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let mut answered = true;
        let mut level = None;
        if short_first {
            let (frames, ans) = run_audeze_sequence(&mut handle, batch, &[AUDEZE_BATTERY_QUERY])?;
            answered = ans;
            level = newest_audeze_level(&frames);
        }
        if level.is_none() && answered {
            let (more, _) = run_audeze_sequence(&mut handle, batch, AUDEZE_FULL_SEQUENCE)?;
            level = newest_audeze_level(&more);
        }
        if level.is_some() {
            found_level = level;
            break;
        }
    }

    let state = activity.state_mut::<AudezeState>(&state_key);
    if let Some(level) = found_level {
        state.short_useless = false;
        let now = Instant::now();
        let since = *state.up_since.get_or_insert(now);
        if level == 0 && now.saturating_duration_since(since) < Duration::from_secs(90) {
            return None;
        }
        let name = if matches!(receiver.pid, 0x4B28 | 0x4B29) {
            "Audeze Maxwell 2"
        } else {
            "Audeze Maxwell"
        };
        Some(vec![UsbReading::named(name, Kind::Headphones, level, None)])
    } else {
        if short_first {
            state.short_useless = true;
        }
        state.up_since = None;
        None
    }
}

// Bloody R72 Pro Duo：基站缓存与鼠标直读在不同的集合回包，只有直读的 1 表示未连接。
fn bloody_level(frame: &[u8], direct: bool) -> Option<u8> {
    match (direct, frame) {
        (false, [0x06, 0x56, level @ 1..=100, ..]) | (true, [0x8B, level @ 2..=100, ..]) => {
            Some(*level)
        }
        _ => None,
    }
}

fn read_bloody(handle: &mut HidHandle, batch: &Batch, direct: bool) -> Option<u8> {
    let deadline = Instant::now() + Duration::from_millis(if direct { 600 } else { 800 });
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let frame = handle.read_hidapi(batch, 65, left)?;
        if frame.starts_with(if direct { &[0x8B][..] } else { &[0x06, 0x56] }) {
            return bloody_level(&frame, direct);
        }
    }
    None
}

fn query_bloody(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let cmd = vendor_collection(receiver, 0xFF02, 1)?;
    let rep = vendor_collection(receiver, 0xFF01, 1)?;
    if !reports::full(cmd, HidP_Feature, 0, 9, true)
        || rep.input_len < 8
        || !(rep.supports_input(6) || rep.supports_input(0))
    {
        return None;
    }
    let mut reader = rep.open_read_only()?;
    let mut writer = cmd.open_read_write()?;
    let timeout = Duration::from_millis(300);
    if !drain_bounded(&mut reader, batch, 32, Duration::from_millis(2))
        || !writer.set_feature(batch, &[0, 0x80, 0xFF, 0, 0, 0, 0, 0, 0x80], timeout)
    {
        return None;
    }
    let level = read_bloody(&mut reader, batch, false).or_else(|| {
        if !(cmd.input_len >= 3 && cmd.supports_input(0)
            || cmd.input_len >= 2 && cmd.supports_input(0x8B))
            || !drain_bounded(&mut writer, batch, 32, Duration::from_millis(2))
            || !writer.set_feature(batch, &[0, 0x8B, 0, 0, 0, 0, 0, 0, 0x74], timeout)
        {
            return None;
        }
        read_bloody(&mut writer, batch, true)
    })?;
    Some(vec![UsbReading::named(
        "Bloody R72 Pro Duo",
        Kind::Mouse,
        level,
        None,
    )])
}

// ---------------------------------------------------------------------------
// 5. CHERRY MX 2.0S WL Pro / MX 3.0S Wireless / MW5500
// ---------------------------------------------------------------------------

fn ff1c_04(receiver: &UsbReceiver) -> Option<&Collection> {
    let col = vendor_collection(receiver, 0xFF1C, 0x0092)?;
    // MX 2.0S 要求所有输入、输出字段仅属于 04；WLmouse 允许另有已分离的报告。
    let only = receiver.vid == 0x046A;
    (reports::full(col, HidP_Input, 4, 64, only) && reports::full(col, HidP_Output, 4, 64, only))
        .then_some(col)
}

const MX2_QUERY: [u8; 5] = [4, 0x20, 0, 0x1A, 6];

fn parse_cherry_mx2(frame: &[u8]) -> Option<(u8, bool)> {
    if frame.len() != 64 || !frame.starts_with(&MX2_QUERY) || frame[7] != 0 {
        return None;
    }
    match frame[8..10] {
        [level @ 1..=100, charge @ 0..=1] => Some((level, charge == 1)),
        _ => None,
    }
}

fn query_cherry_mx2(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = ff1c_04(receiver)?;
    if col.interface != Some(1)
        || !matches!(
            (receiver.pid, col.product.as_str()),
            (0x01DE, "MX 2.0S WL Pro") | (0x01E0, "MX 2.0S Pro Dongle")
        )
        || any_keyboard_key_pressed()
    {
        return None;
    }
    let (level, charging) = col.open_read_write()?.write_read_until(
        batch,
        &MX2_QUERY,
        Duration::from_millis(500),
        parse_cherry_mx2,
    )?;
    Some(vec![UsbReading::named(
        "CHERRY MX 2.0S WL Pro",
        Kind::Keyboard,
        level,
        Some(charging),
    )])
}

// 最高位为充电标志，低七位为百分比；仅有充电位不能证明电量为零。
fn flagged_level(byte: u8) -> Option<(u8, bool)> {
    let level = byte & 0x7F;
    (1..=100)
        .contains(&level)
        .then_some((level, byte & 0x80 != 0))
}

fn parse_mw5500(frame: &[u8], input_len: usize) -> Option<(u8, bool)> {
    // ReadFile 保留无编号 ID 槽，载荷的 byte 8 在原始报告的索引 9。
    if frame.len() != input_len || frame.first() != Some(&0) {
        return None;
    }
    flagged_level(*frame.get(9)?)
}

fn query_mw5500(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = vendor_collection(receiver, 0xFF10, 1)?;
    if !(10..=4096).contains(&col.input_len)
        || !reports::full(col, HidP_Feature, 0, 9, true)
        || !reports::full(col, HidP_Input, 0, col.input_len, true)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    if !drain_bounded(&mut handle, batch, 8, Duration::from_millis(2))
        || !handle.set_feature(batch, &[0, 0x82], Duration::from_millis(300))
    {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    for _ in 0..32 {
        let frame = handle.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
        if let Some((level, charging)) = parse_mw5500(&frame, col.input_len) {
            return Some(vec![UsbReading::named(
                "CHERRY MW5500",
                Kind::Mouse,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

fn build_cherry_query() -> [u8; 64] {
    let mut f = [0u8; 64];
    f[0] = 0x04;
    f[3] = 0x1A;
    f[4] = 0x03;
    f[7] = 0x55;
    let total: u16 = f[3..].iter().map(|&b| u16::from(b)).sum();
    f[1] = (total & 0xFF) as u8;
    f[2] = (total >> 8) as u8;
    f
}

fn parse_cherry_reply(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 10 || r[0] != 0x04 || r[3] != 0x1A || r[8] > 100 || r == build_cherry_query() {
        return None;
    }
    Some((r[8], r[9] != 0))
}

fn query_cherry(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (0xFF1C, 0x0092)
            && c.input_len == 64
            && c.output_len == 64
            && can_output(c, 0x04, 64)
            && c.supports_input(0x04)
    })?;
    let mut handle = col.open_read_write()?;
    let query = build_cherry_query();
    for attempt in 0..2 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(100)) {
            return None;
        }
        handle.drain_inputs(batch, 4);
        if !handle.write(batch, &query, Duration::from_millis(300)) {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(400);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250))) else {
                break;
            };
            if let Some((level, charging)) = parse_cherry_reply(&r) {
                return Some(vec![UsbReading::named(
                    "CHERRY MX 3.0S Wireless",
                    Kind::Keyboard,
                    level,
                    Some(charging),
                )]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 6. Cooler Master MM712 / MM731
// ---------------------------------------------------------------------------

const COOLERMASTER_REQUEST: [u8; 4] = [0x00, 0x46, 0x81, 0x00];

fn coolermaster_model_name(model: u8) -> &'static str {
    match model {
        0x50 => "Cooler Master MM712",
        0x70 => "Cooler Master MM731",
        _ => "Cooler Master wireless mouse",
    }
}

fn parse_coolermaster_reply(r: &[u8]) -> Option<(u8, bool, u8)> {
    let b = strip_zero_report_id(r);
    if b.len() < 13 || b[0] != 0x47 || b[1] != 0x81 || !(1..=100).contains(&b[10]) {
        return None;
    }
    Some((b[10], b[11] != 0, b[2]))
}

fn query_coolermaster(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    for col in &receiver.collections {
        if col.interface != Some(3)
            || col.usage_page != 0xFF0A
            || col.output_len < 4
            || col.input_len < 13
        {
            continue;
        }
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        for _ in 0..2 {
            handle.drain_inputs(batch, 4);
            if !handle.write(batch, &COOLERMASTER_REQUEST, Duration::from_millis(300)) {
                continue;
            }
            let deadline = Instant::now() + Duration::from_millis(500);
            while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250)))
                else {
                    break;
                };
                if let Some((level, charging, model)) = parse_coolermaster_reply(&r) {
                    return Some(vec![UsbReading::named(
                        coolermaster_model_name(model),
                        Kind::Mouse,
                        level,
                        Some(charging),
                    )]);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 7. Endgame Gear XM2we
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Xm2weStatus {
    Link = 0x03,
    Battery = 0x04,
}

fn xm2we_request(status: Xm2weStatus) -> [u8; COMPX_LEN] {
    make_compx_request(status as u8)
}

fn parse_xm2we_reply(data: &[u8], status: Xm2weStatus) -> Option<(u8, Option<u8>)> {
    let frame = data.get(..COMPX_LEN)?;
    let payload_len = frame[5];
    if !frame.starts_with(&[0x09, status as u8, 0, 0, 0])
        || frame[16] != compx_checksum(&frame[..16])
        || !(1..=10).contains(&payload_len)
        || data[COMPX_LEN..].iter().any(|&b| b != 0)
    {
        return None;
    }
    Some((frame[6], (payload_len >= 2).then_some(frame[7])))
}

fn resolve_xm2we_battery(
    mut ask: impl FnMut(Xm2weStatus) -> Option<(u8, Option<u8>)>,
) -> Option<(u8, Option<bool>)> {
    let (level, charging) = ask(Xm2weStatus::Battery)?;
    if level > 100 {
        return None;
    }
    let charging = match charging {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    };
    let online =
        charging == Some(true) || ask(Xm2weStatus::Link).is_some_and(|(link, _)| link == 1);
    online.then_some((level, charging))
}

fn query_xm2we(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let req_col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.interface.is_some()
            && c.feature_len == COMPX_LEN
            && c.supports_feature(0x08)
    })?;
    let rep_col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF01, 0x0000)
            && c.interface == req_col.interface
            && c.input_len >= COMPX_LEN
            && c.supports_input(0x09)
    })?;
    let mut rep_handle = rep_col.open_read_only()?;
    let mut req_handle = req_col.open_read_write()?;
    rep_handle.drain_inputs(batch, 4);

    let (level, charging) = resolve_xm2we_battery(|status| {
        let req = xm2we_request(status);
        if !req_handle.set_feature(batch, &req, Duration::from_millis(350)) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(400);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            let report = rep_handle.read_raw(batch, rem)?;
            if let Some(payload) = parse_xm2we_reply(&report, status) {
                return Some(payload);
            }
        }
        None
    })?;

    Some(vec![UsbReading::named(
        "Endgame Gear XM2we",
        Kind::Mouse,
        level,
        charging,
    )])
}

// ---------------------------------------------------------------------------
// 8. Fantech Helios Go XD5 & Redragon Invader Pro
// ---------------------------------------------------------------------------

fn parse_fantech_reply(r: &[u8], tenths: bool) -> Option<(u8, bool, bool)> {
    if r.is_empty() {
        return None;
    }
    let checksum_ok = r.len() >= COMPX_LEN && sum_u8(&r[..COMPX_LEN]) == 0x55;
    let plausible = |power: usize, charge: usize| -> Option<(u8, bool, bool)> {
        if r.len() <= charge || !(1..=100).contains(&r[power]) || r[charge] > 1 {
            return None;
        }
        let level = if tenths {
            r[power].checked_mul(10)?
        } else {
            r[power]
        };
        if level > 100 {
            return None;
        }
        Some((level, r[charge] == 1, checksum_ok))
    };
    if r.len() >= 7 && r[0] == 0x04 {
        plausible(5, 6).or_else(|| plausible(4, 5))
    } else if r.len() >= 8 && r[1] == 0x04 {
        plausible(6, 7)
    } else {
        None
    }
}

fn query_fantech(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let tenths = receiver.pid == 0xFA7E;
    let name = if tenths {
        "Redragon Invader Pro"
    } else {
        "Fantech Helios Go XD5"
    };
    let cmd_col = receiver
        .collections
        .iter()
        .find(|c| c.feature_len >= COMPX_LEN && c.supports_feature(0x08))?;

    let mut cmd_handle = cmd_col.open_read_write()?;
    let mut readers: Vec<HidHandle> = receiver
        .collections
        .iter()
        .filter(|c| c.path != cmd_col.path && c.input_len >= 6)
        .filter_map(Collection::open_read_only)
        .collect();

    cmd_handle.drain_inputs(batch, 4);
    for r in &mut readers {
        r.drain_inputs(batch, 4);
    }

    let req = make_compx_request(0x04);
    if !cmd_handle.set_feature(batch, &req, Duration::from_millis(350)) {
        return None;
    }

    let deadline = Instant::now() + Duration::from_millis(500);
    let mut best: Option<(u8, bool, bool)> = None;
    while Instant::now() < deadline && batch.remaining().is_some() {
        let mut any_read = false;
        if cmd_col.input_len >= 6
            && let Some(r) = cmd_handle.read_hidapi(batch, 64, Duration::from_millis(80))
        {
            any_read = true;
            if let Some(parsed) = parse_fantech_reply(&r, tenths) {
                if parsed.2 {
                    return Some(vec![UsbReading::named(
                        name,
                        Kind::Mouse,
                        parsed.0,
                        Some(parsed.1),
                    )]);
                }
                if best.is_none() {
                    best = Some(parsed);
                }
            }
        }
        for dev in &mut readers {
            if let Some(r) = dev.read_hidapi(batch, 64, Duration::from_millis(80)) {
                any_read = true;
                if let Some(parsed) = parse_fantech_reply(&r, tenths) {
                    if parsed.2 {
                        return Some(vec![UsbReading::named(
                            name,
                            Kind::Mouse,
                            parsed.0,
                            Some(parsed.1),
                        )]);
                    }
                    if best.is_none() {
                        best = Some(parsed);
                    }
                }
            }
        }
        if !any_read {
            break;
        }
    }

    if let Some((level, charging, _)) = best {
        return Some(vec![UsbReading::named(
            name,
            Kind::Mouse,
            level,
            Some(charging),
        )]);
    }

    if let Some(feat) = cmd_handle.get_feature(batch, 0x08, Duration::from_millis(250))
        && let Some((level, charging, _)) = parse_fantech_reply(&feat, tenths)
    {
        return Some(vec![UsbReading::named(
            name,
            Kind::Mouse,
            level,
            Some(charging),
        )]);
    }
    None
}

// ---------------------------------------------------------------------------
// 9. Finalmouse UltralightX
// ---------------------------------------------------------------------------

const FINALMOUSE_CMD_VBAT: u8 = 5;
const FINALMOUSE_CMD_LINK: u8 = 36;
const FINALMOUSE_CMD_CHARGING: u8 = 37;
const FINALMOUSE_CMD_BATTERY: u8 = 38;

fn finalmouse_request(cmd: u8, payload: &[u8]) -> [u8; 64] {
    let mut out = [0u8; 64];
    let plen = payload.len().min(60);
    out[0] = 0x04;
    out[1] = (2 + plen) as u8;
    out[2] = 0x80 | cmd;
    out[3] = plen as u8;
    out[4..4 + plen].copy_from_slice(&payload[..plen]);
    out
}

fn parse_finalmouse_frame(r: &[u8]) -> Option<(u8, &[u8])> {
    if r.len() < 4 || r[0] != 0x05 {
        return None;
    }
    let plen = usize::from(r[3]);
    let payload = r.get(4..4 + plen)?;
    Some((r[2] & 0x7F, payload))
}

fn finalmouse_volts_to_percent(mv: u16) -> Option<u8> {
    const VOLTS: [f64; 7] = [3.0, 3.62, 3.66, 3.74, 3.88, 4.17, 4.38];
    const PERCENT: [f64; 7] = [0.2, 5.0, 10.0, 25.0, 50.0, 75.0, 100.0];
    if mv == 0 || mv == 0xFFFF {
        return None;
    }
    let v = f64::from(mv) / 1000.0;
    if v > VOLTS[VOLTS.len() - 1] {
        return Some(100);
    }
    if v < VOLTS[0] {
        return Some(0);
    }
    for i in 0..VOLTS.len() - 1 {
        let (lo, hi) = (VOLTS[i], VOLTS[i + 1]);
        if (lo..=hi).contains(&v) {
            let pct = (PERCENT[i] + (PERCENT[i + 1] - PERCENT[i]) * (v - lo) / (hi - lo) + 0.5)
                .floor() as i64;
            return Some(pct.clamp(0, 100) as u8);
        }
    }
    Some(100)
}

fn ask_finalmouse(handle: &mut HidHandle, batch: &Batch, cmd: u8) -> Option<Vec<u8>> {
    let req = finalmouse_request(cmd, &[]);
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(50))) else {
            continue;
        };
        if let Some((reply_cmd, payload)) = parse_finalmouse_frame(&r)
            && reply_cmd == cmd
        {
            return Some(payload.to_vec());
        }
    }
    None
}

fn query_finalmouse(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut vendor: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            c.usage_page == 0xFF00
                && can_output(c, 0x04, 64)
                && c.input_len >= 5
                && c.supports_input(0x05)
        })
        .collect();
    vendor.sort_by_key(|c| c.usage != 0x0001);
    let col = *vendor.first()?;
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 4);

    if let Some(link) = ask_finalmouse(&mut handle, batch, FINALMOUSE_CMD_LINK)
        && link.first() == Some(&0)
    {
        return None;
    }

    let mut level = ask_finalmouse(&mut handle, batch, FINALMOUSE_CMD_BATTERY).and_then(|p| {
        if p.len() >= 3 && p[0] <= 100 {
            Some(p[0])
        } else {
            None
        }
    });
    if level.is_none() {
        level = ask_finalmouse(&mut handle, batch, FINALMOUSE_CMD_VBAT).and_then(|p| {
            let mv = u16::from_le_bytes([*p.first()?, *p.get(1)?]);
            finalmouse_volts_to_percent(mv)
        });
    }
    let level = level?;
    let charging = ask_finalmouse(&mut handle, batch, FINALMOUSE_CMD_CHARGING)
        .is_some_and(|p| p.first() == Some(&1));

    Some(vec![UsbReading::named(
        "Finalmouse UltralightX",
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

// ---------------------------------------------------------------------------
// 10. Fractal Design Scape
// ---------------------------------------------------------------------------

fn parse_fractal_state(r: &[u8], device_type: u8) -> Option<&[u8]> {
    if r.len() >= 24 && r[0] == 0x02 && r[1] == device_type && r[2] == 0x21 {
        Some(r)
    } else {
        None
    }
}

fn wait_fractal_state(handle: &mut HidHandle, batch: &Batch, device_type: u8) -> Option<Vec<u8>> {
    handle.drain_inputs(batch, 4);
    if !handle.write(
        batch,
        &[0x02, device_type, 0x21],
        Duration::from_millis(300),
    ) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(1000);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250))) else {
            break;
        };
        if parse_fractal_state(&r, device_type).is_some() {
            return Some(r);
        }
    }
    None
}

fn query_fractal(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (0xFF00, 0x0001)
            && can_output(c, 0x02, 4)
            && c.input_len >= 24
            && c.supports_input(0x02)
    })?;
    let mut handle = col.open_read_write()?;
    let dongle = wait_fractal_state(&mut handle, batch, 0x11)?;
    if dongle.get(4) != Some(&1) {
        return None;
    }
    let headset = wait_fractal_state(&mut handle, batch, 0xF1)?;
    let level = *headset.get(15)?;
    if level > 100 {
        return None;
    }
    let charging = headset.get(23) == Some(&1);
    Some(vec![UsbReading::named(
        "Fractal Scape",
        Kind::Headphones,
        level,
        Some(charging),
    )])
}

// ---------------------------------------------------------------------------
// 11. Glorious Model O / O- / D / D- Wireless
// ---------------------------------------------------------------------------

fn parse_glorious_reply(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() <= 8 || r[0] != 0x00 || r[1] != 0xA1 || r[6] != 0x83 || r[8] > 100 {
        return None;
    }
    Some((r[8], r[7] != 0))
}

fn query_glorious(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = match receiver.pid {
        0x2022 => "Glorious Model O Wireless",
        0x2023 => "Glorious Model D Wireless",
        0x2024 => "Glorious Model O- Wireless",
        0x2025 => "Glorious Model D- Wireless",
        _ => return None,
    };
    let mut cands: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| c.usage_page >= 0xFF00 && c.feature_len > 8 && c.supports_feature(0x00))
        .collect();
    cands.sort_by_key(|c| (c.feature_len != 65, c.interface != Some(2)));

    for col in cands {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        for _ in 0..2 {
            if !handle.set_feature(batch, &REPORT_83_QUERY, Duration::from_millis(350)) {
                break;
            }
            if !batch.sleep(Duration::from_millis(100)) {
                return None;
            }
            let Some(reply) = handle.get_feature(batch, 0x00, Duration::from_millis(300)) else {
                continue;
            };
            if let Some((level, charging)) = parse_glorious_reply(&reply) {
                return Some(vec![UsbReading::named(
                    name,
                    Kind::Mouse,
                    level,
                    Some(charging),
                )]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 12. G-Wolves (Feature 0x83 / 0x8F)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GWolvesProto {
    New,
    Old { wired: bool },
}

fn gwolves_model(pid: u16) -> Option<(&'static str, GWolvesProto)> {
    use GWolvesProto::New;
    // 旧固件 8F 查询的目标字节区分线缆和接收器，不能按型号或 PID 尾数推测。
    let old = |cable| GWolvesProto::Old {
        wired: pid == cable,
    };
    Some(match pid {
        0x3854 => ("G-Wolves mouse", New),
        0x5418 | 0x5419 => ("G-Wolves HTS Plus", New),
        0x5219 => ("G-Wolves HTS Plus Pro", New),
        0x4718 | 0x4719 => ("G-Wolves Lycan", New),
        0x3519 => ("G-Wolves Fenrir Asym", New),
        0x2719 => ("G-Wolves HTX Mini", New),
        0x4219 => ("G-Wolves WARG", New),
        0x3808 | 0x3817 => ("G-Wolves HTM Plus", New),
        0x6808 | 0x6817 => ("G-Wolves HSK Pro 2.0", New),
        0x5608 | 0x5617..=0x5619 => ("G-Wolves HTXU", New),
        0x3608 | 0x3617 | 0x3619 => ("G-Wolves Fenrir Pro", New),
        0x3908 | 0x3917 => ("G-Wolves VUK", old(0x3908)),
        0x7904 | 0x7913 => ("G-Wolves HT-S2", old(0x7904)),
        0x3708 | 0x3717 => ("G-Wolves Fenrir Max", old(0x3708)),
        0x5308 | 0x5317 => ("G-Wolves HTS Ultra", old(0x5308)),
        0x7704 | 0x7713 => ("G-Wolves HTR", old(0x7704)),
        0x3508 | 0x3517 => ("G-Wolves Fenrir", old(0x3508)),
        0x7908 | 0x7917 => ("G-Wolves HT-S2 Pro", old(0x7908)),
        0x5808 | 0x5817 | 0x5807 => ("G-Wolves HSK Pro", old(0x5808)),
        0x2708 | 0x2717 => ("G-Wolves HTX Mini", old(0x2708)),
        0x5408 | 0x5417 | 0x5407 => ("G-Wolves HTS Plus", old(0x5408)),
        0x5708 | 0x5717 | 0x5707 => ("G-Wolves HTX", old(0x5708)),
        0x5908 | 0x5917 | 0x5907 => ("G-Wolves HSK Plus", old(0x5908)),
        0x7204 | 0x7203 => ("G-Wolves HSK Lite", old(0x7204)),
        0x7708 | 0x7717 => ("G-Wolves HTR Pro", old(0x7708)),
        0x5804 | 0x5803 => ("G-Wolves HSK Pro ACE", old(0x5804)),
        0x5404 | 0x5403 => ("G-Wolves HTS Plus ACE", old(0x5404)),
        0x5704 | 0x5703 => ("G-Wolves HTX ACE", old(0x5704)),
        0x5904 | 0x5903 => ("G-Wolves HSK Plus ACE", old(0x5904)),
        _ => return None,
    })
}

fn make_gwolves_old_request(wired: bool) -> [u8; 65] {
    let mut req = [0u8; 65];
    req[2] = 0x02;
    req[3] = 0x8F;
    req[4] = u8::from(!wired);
    req
}

fn parse_gwolves_old(resp: &[u8]) -> Option<(u8, bool)> {
    match strip_zero_report_id(resp) {
        [0xA1, 2, 0x8F, _, charge @ 0..=1, level @ 1..=100, ..] => Some((*level, *charge == 1)),
        _ => None,
    }
}

fn query_gwolves(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let (name, proto) = gwolves_model(receiver.pid)?;
    // 3854 的 FF02:0002 / 17B 变体已由排在前面的 compx_atk 严格匹配，勿重复探测。
    let col = unique_collection(&receiver.collections, |c| c.feature_len == 65)?;
    if (col.vid, col.pid) != (receiver.vid, receiver.pid) || col.usage_page < 0xFF00 {
        return None;
    }
    let (level, charging) = match proto {
        GWolvesProto::New => poll_mouse_feature(col, batch, 15, &REPORT_83_QUERY, parse_report_83),
        GWolvesProto::Old { wired } => poll_mouse_feature(
            col,
            batch,
            15,
            &make_gwolves_old_request(wired),
            parse_gwolves_old,
        ),
    }?;
    Some(vec![UsbReading::named(
        name,
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

// ---------------------------------------------------------------------------
// 14. iRocks M31R (14A5:C009)
// ---------------------------------------------------------------------------

fn parse_irocks_online(reply: &[u8]) -> Option<bool> {
    let frame = reply.get(..COMPX_LEN)?;
    if !matches!(frame[0], 0x08 | 0x09)
        || frame[1] != 0x03
        || frame[2] != 0
        || frame[16] != compx_checksum(&frame[..16])
    {
        return None;
    }
    Some(frame[6] == 1)
}

fn parse_irocks_power(reply: &[u8]) -> Option<(u8, bool)> {
    let frame = reply.get(..COMPX_LEN)?;
    if !matches!(frame[0], 0x08 | 0x09)
        || frame[1] != 0x04
        || frame[16] != compx_checksum(&frame[..16])
        || frame == make_compx_request(0x04)
        || frame[6] > 100
    {
        return None;
    }
    Some((frame[6], frame[7] != 0))
}

fn query_irocks(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let cmd = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.feature_len >= COMPX_LEN
            && c.supports_feature(0x08)
    })?;
    let rep = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (0xFF01, 0x0000)
            && c.input_len >= COMPX_LEN
            && (c.supports_input(0x08) || c.supports_input(0x09))
    })?;
    let mut reader = rep.open_read_only()?;
    let mut writer = cmd.open_read_write()?;
    reader.drain_inputs(batch, 4);

    if !writer.set_feature(batch, &make_compx_request(0x03), Duration::from_millis(350)) {
        return None;
    }
    let mut online = false;
    for _ in 0..8 {
        let Some(frame) = reader.read_hidapi(batch, COMPX_LEN, Duration::from_millis(500)) else {
            break;
        };
        if let Some(is_online) = parse_irocks_online(&frame) {
            online = is_online;
            break;
        }
        if !batch.sleep(Duration::from_millis(20)) {
            return None;
        }
    }
    if !online {
        return None;
    }

    reader.drain_inputs(batch, 4);
    if !writer.set_feature(batch, &make_compx_request(0x04), Duration::from_millis(350)) {
        return None;
    }
    for _ in 0..8 {
        let Some(frame) = reader.read_hidapi(batch, COMPX_LEN, Duration::from_millis(250)) else {
            break;
        };
        if let Some((level, charging)) = parse_irocks_power(&frame) {
            return Some(vec![UsbReading::named(
                "iRocks M31R",
                Kind::Mouse,
                level,
                Some(charging),
            )]);
        }
        if !batch.sleep(Duration::from_millis(20)) {
            return None;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 15. Jabra Link 380 / 390 (GN Protocol)
// ---------------------------------------------------------------------------

struct JabraState {
    seq: u8,
    headset_name: Option<String>,
}

impl Default for JabraState {
    fn default() -> Self {
        Self {
            seq: 0x20,
            headset_name: None,
        }
    }
}

fn make_jabra_request(seq: u8, cls: u8, op: u8) -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = 0x05;
    frame[1] = 0x04;
    frame[2] = 0x00;
    frame[3] = seq;
    frame[4] = 0x40 | 6;
    frame[5] = cls;
    frame[6] = op;
    frame
}

fn jabra_reply_payload(r: &[u8], seq: u8, cls: u8, op: u8) -> Option<&[u8]> {
    if r.len() < 6
        || r[0] != 0x05
        || r[1] != 0x00
        || r[2] != 0x04
        || r[3] != seq
        || (r[4] & 0xC0) != 0xC0
    {
        return None;
    }
    if r[5] == 0xFE {
        return Some(&[]);
    }
    if r.len() < 7 || r[5] != cls || r[6] != op {
        return None;
    }
    let length = usize::from(r[4] & 0x3F);
    if length < 6 || length + 1 > r.len() {
        return None;
    }
    Some(&r[7..length + 1])
}

fn parse_jabra_name(payload: &[u8]) -> Option<String> {
    let n = usize::from(*payload.first()?);
    if n == 0 || n > payload.len() - 1 {
        return None;
    }
    let s = String::from_utf8_lossy(&payload[1..1 + n])
        .trim()
        .to_owned();
    (!s.is_empty()).then_some(s)
}

fn parse_jabra_battery(payload: &[u8]) -> Option<(u8, bool)> {
    if payload.len() < 2 || payload[1] > 100 {
        return None;
    }
    Some((payload[1], (payload[0] & 0x01) != 0))
}

fn ask_jabra(handle: &mut HidHandle, batch: &Batch, seq: u8, cls: u8, op: u8) -> Option<Vec<u8>> {
    let req = make_jabra_request(seq, cls, op);
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..6 {
        let Some(r) = handle.read_hidapi(batch, 64, Duration::from_millis(300)) else {
            continue;
        };
        if let Some(payload) = jabra_reply_payload(&r, seq, cls, op) {
            return Some(payload.to_vec());
        }
    }
    None
}

fn query_jabra(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (0xFF00, 0x0001)
            && can_output(c, 0x05, 64)
            && c.input_len >= 64
            && c.supports_input(0x05)
    })?;
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 4);

    let state_key = format!("{}#jabra", receiver.instance);
    let seq1 = {
        let st = activity.state_mut::<JabraState>(&state_key);
        let s = st.seq;
        st.seq = st.seq.wrapping_add(1);
        s
    };

    let Some(bat_payload) = ask_jabra(&mut handle, batch, seq1, 0x12, 0x02) else {
        activity.state_mut::<JabraState>(&state_key).headset_name = None;
        return None;
    };
    let Some((level, charging)) = parse_jabra_battery(&bat_payload) else {
        activity.state_mut::<JabraState>(&state_key).headset_name = None;
        return None;
    };

    let cached_name = activity
        .state_mut::<JabraState>(&state_key)
        .headset_name
        .clone();
    let name = if let Some(existing) = cached_name {
        existing
    } else {
        let seq2 = {
            let st = activity.state_mut::<JabraState>(&state_key);
            let s = st.seq;
            st.seq = st.seq.wrapping_add(1);
            s
        };
        let fetched =
            ask_jabra(&mut handle, batch, seq2, 0x02, 0x00).and_then(|p| parse_jabra_name(&p));
        if let Some(n) = &fetched {
            activity.state_mut::<JabraState>(&state_key).headset_name = Some(n.clone());
        }
        fetched.unwrap_or_else(|| {
            if receiver.pid == 0x2E57 {
                "Jabra headset (Jabra Link 390)".to_owned()
            } else {
                "Jabra headset (Jabra Link 380)".to_owned()
            }
        })
    };

    Some(vec![UsbReading::named(
        name,
        Kind::Headphones,
        level,
        Some(charging),
    )])
}

// ---------------------------------------------------------------------------
// 16. JBL Quantum (HIDV3 and Quantum 350)
// ---------------------------------------------------------------------------

const JBL_HIDV3_REQUEST: [u8; 11] = [
    0x88, 0x00, 0xDD, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x0D, 0x00,
];

fn parse_jbl_hidv3_reply(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 16
        || r[0] != 0x86
        || r[1..6] != [0x00, 0xDD, 0x01, 0x00, 0x01]
        || (r[10] & 0x80) != 0
        || r[11] != 0x0D
        || r[12] != 0x00
        || (r[13] == 0 && r[14] == 0)
    {
        return None;
    }
    let raw = r[15];
    let level = raw & 0x7F;
    if level > 100 {
        return None;
    }
    Some((level, (raw & 0x80) != 0))
}

fn query_jbl_hidv3(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = match receiver.pid {
        0x2125 => "JBL Quantum 650 Wireless",
        0x213B => "JBL Quantum 650X Wireless",
        0x2127 => "JBL Quantum 950 Wireless",
        0x213E => "JBL Quantum 950X Wireless",
        0x218D => "JBL Quantum 520 Wireless",
        0x21A7 => "JBL Quantum 520X Wireless",
        0x219A => "JBL Quantum 850 Wireless",
        _ => return None,
    };
    let col = receiver.collections.iter().find(|c| {
        c.usage_page == 0xFF12
            && c.feature_len >= JBL_HIDV3_REQUEST.len()
            && c.input_len >= 16
            && c.supports_feature(0x88)
            && c.supports_input(0x86)
    })?;
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 4);
    if !handle.set_feature(batch, &JBL_HIDV3_REQUEST, Duration::from_millis(350)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(800);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250))) else {
            break;
        };
        if let Some((level, charging)) = parse_jbl_hidv3_reply(&r) {
            return Some(vec![UsbReading::named(
                name,
                Kind::Headphones,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

fn parse_jbl_quantum350_feature(report: &[u8], report_id: u8) -> Option<u8> {
    if report.len() == 2 && report[0] == report_id {
        Some(report[1])
    } else {
        None
    }
}

fn query_jbl_quantum350(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        c.interface == Some(3)
            && (c.usage_page, c.usage) == (0x0001, 0x0000)
            && c.feature_len >= 2
            && c.supports_feature(0x68)
            && c.supports_feature(0x49)
    })?;
    let mut handle = col.open_read_only()?;
    for _ in 0..2 {
        let Some(link_rep) = handle.get_feature(batch, 0x68, Duration::from_millis(250)) else {
            continue;
        };
        let Some(link) = parse_jbl_quantum350_feature(&link_rep, 0x68) else {
            continue;
        };
        if link != 1 {
            return None;
        }
        let Some(lvl_rep) = handle.get_feature(batch, 0x49, Duration::from_millis(250)) else {
            continue;
        };
        if let Some(level) = parse_jbl_quantum350_feature(&lvl_rep, 0x49)
            && level <= 100
        {
            return Some(vec![UsbReading::named(
                "JBL Quantum 350 Wireless",
                Kind::Headphones,
                level,
                None,
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 17. Keychron Link-KM & Ultra-Link 8K
// ---------------------------------------------------------------------------

const KEYCHRON_REQUEST: [u8; 64] = {
    let mut buf = [0u8; 64];
    buf[0] = 0xB3;
    buf[1] = 0x06;
    buf
};

fn parse_keychron_level(r: &[u8]) -> Option<(u8, bool)> {
    match r {
        [0xB4, 0x06, ..] => flagged_level(*r.get(20)?),
        // B6 主动推送的电量与充电位分开存放，断联时即使带有上次的电量也要丢弃。
        [0xB6, 0xE2, _, 1, charge @ 0..=1, level @ 1..=100, ..] => Some((*level, *charge == 1)),
        _ => None,
    }
}

fn query_keychron(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let has_keyboard = receiver.pid == 0xD026
        || receiver
            .collections
            .iter()
            .any(|c| (c.usage_page, c.usage) == (0x0001, 0x0006));
    if has_keyboard && any_keyboard_key_pressed() {
        return None;
    }

    // FFC1 为新固件的 Output 通道。传统 Feature 查询只允许 MI_04 的厂商集合。
    let ffc1 = receiver
        .collections
        .iter()
        .any(|c| (c.usage_page, c.usage) == (0xFFC1, 1));
    let col = if ffc1 {
        vendor_collection(receiver, 0xFFC1, 1)?
    } else {
        unique_collection(&receiver.collections, |c| {
            (c.vid, c.pid) == (receiver.vid, receiver.pid)
                && c.interface == Some(4)
                && c.usage_page >= 0xFF00
                && c.usage_page != 0xFF60
                && c.feature_len == 64
                && c.supports_feature(0xB3)
        })?
    };
    let output = ffc1 && reports::full(col, HidP_Output, 0xB3, 64, false);
    let b4 = reports::full(col, HidP_Input, 0xB4, 64, false);
    let b6 = reports::full(col, HidP_Input, 0xB6, 64, false);
    if !(b4 || b6)
        || !output
            && !(col.interface == Some(4) && reports::full(col, HidP_Feature, 0xB3, 64, false))
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 16);
    for attempt in 0..3 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(100)) {
            return None;
        }
        let timeout = Duration::from_millis(350);
        let sent = if output {
            handle.write(batch, &KEYCHRON_REQUEST, timeout)
        } else {
            handle.set_feature(batch, &KEYCHRON_REQUEST, timeout)
        };
        if !sent {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        for _ in 0..8 {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Some(r) = handle.read_raw(batch, left) else {
                break;
            };
            if r.len() == 64
                && (r[0] == 0xB4 && b4 || r[0] == 0xB6 && b6)
                && let Some((level, charging)) = parse_keychron_level(&r)
            {
                let mut reading = UsbReading::single(level, Some(charging));
                if receiver.pid == 0xD048 {
                    reading = reading.with_name("Keychron M5").with_kind(Kind::Mouse);
                }
                return Some(vec![reading]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 18. LAMZU Aurora / Lunafury (Feature 0x83) & Thorn / Atlantis CompX
// ---------------------------------------------------------------------------

fn lamzu_model(vid: u16, pid: u16) -> Option<&'static str> {
    // 37B0 的 0002/0004/0008/000A 为 DFU，引导程序不能按相邻 PID 归入接收器。
    Some(match (vid, pid) {
        (0x373E, 0x001C..=0x001E) | (0x37B0, 0x003A | 0x003B | 0x0044) => "LAMZU Maya X",
        (0x373E, 0x0016) | (0x37B0, 0x001F) => "LAMZU Maya X V2",
        (0x37B0, 0x0001 | 0x0036 | 0x0048) => "LAMZU Aurora 8K Receiver",
        (0x37B0, 0x0003) => "LAMZU Aurora 1K Receiver",
        (0x37B0, 0x0005 | 0x000B | 0x000C) => "LAMZU Tachi",
        (0x37B0, 0x0007 | 0x000D | 0x000E) => "LAMZU Paro Aurora",
        (0x37B0, 0x0009 | 0x000F | 0x0010) => "LAMZU Inca 8K",
        (0x37B0, 0x0011 | 0x0013 | 0x0015 | 0x003C | 0x0050) => "LAMZU Maya",
        (0x37B0, 0x0017 | 0x0019 | 0x001B) => "LAMZU Thorn",
        (0x37B0, 0x001C | 0x001E) => "LAMZU Tachi Lite",
        (0x37B0, 0x0021 | 0x0023 | 0x0030 | 0x0032 | 0x0040) => "LAMZU Thorn V2",
        (0x37B0, 0x0025 | 0x0027) => "LAMZU Atlantis OG Champion",
        (0x37B0, 0x0028 | 0x002A | 0x002B | 0x003E | 0x003F) => "LAMZU Atlantis Mini",
        (0x37B0, 0x002C | 0x0052) => "LAMZU Maya M",
        (0x37B0, 0x002E) => "LAMZU Maya M / Thorn V2",
        (0x37B0, 0x0034) => "LAMZU DM198",
        (0x37B0, 0x0038) => "LAMZU DM198_OP",
        (0x37B0, 0x0042) => "LAMZU Orcus",
        (0x37B0, 0x0046 | 0x0054) => "LAMZU Mini",
        (0x37B0, 0x0056) => "LAMZU Orcus V2",
        (0x37B0, 0x0058) => "LAMZU LX11",
        (0x37B0, 0x005A) => "LAMZU Inca V2",
        _ => return None,
    })
}

fn query_lamzu_aurora(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = lamzu_model(receiver.vid, receiver.pid)?;
    let col = unique_collection(&receiver.collections, |c| {
        c.interface == Some(2) && c.usage_page == 0xFFFF && c.feature_len == 65
    })?;
    if (col.vid, col.pid) != (receiver.vid, receiver.pid) {
        return None;
    }
    let (level, charging) = poll_mouse_feature(col, batch, 10, &REPORT_83_QUERY, parse_report_83)?;
    Some(vec![UsbReading::named(
        name,
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

fn parse_lunafury(reply: &[u8]) -> Option<(u8, bool)> {
    // XVI 的目标字段随固件变化，A2 是忙状态，不得沿用其他 83 设备的解析。
    match strip_zero_report_id(reply) {
        [
            0xA1,
            _,
            _,
            2,
            _,
            0x83,
            charge @ 0..=1,
            level @ 1..=100,
            rest @ ..,
        ] if rest.len() == 56 => Some((*level, *charge == 1)),
        _ => None,
    }
}

fn query_lunafury(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = match receiver.pid {
        0x0032 => "Lunafury LUNA33",
        0x0033 => "Lunafury LUNA33 8K",
        0x0054 | 0x0084 => "Lunafury TYPE33EVO",
        0x0086 => "由刃 破荒零 PONG ZERO 8K",
        _ => return None,
    };
    // 同一鼠标会暴露多个厂商集合。无 Feature 的兄弟集合也须先核对 HID 路径。
    let prefix = format!(r"\\?\hid#vid_373e&pid_{:04x}", receiver.pid);
    let mut target = None;
    for col in receiver
        .collections
        .iter()
        .filter(|c| matches!((c.usage_page, c.usage), (0xFFA0, 1) | (0xFFFF, 0 | 1)))
    {
        if (col.vid, col.pid) != (receiver.vid, receiver.pid)
            || !col
                .path
                .to_ascii_lowercase()
                .strip_prefix(&prefix)?
                .starts_with(['&', '#'])
        {
            return None;
        }
        if col.feature_len != 0 && target.replace(col).is_some() {
            return None;
        }
    }
    let (level, charging) =
        poll_mouse_feature(target?, batch, 8, &REPORT_83_QUERY, parse_lunafury)?;
    Some(vec![UsbReading::named(
        name,
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

// ---------------------------------------------------------------------------
// 19. MSI Wireless Mice & Keyboards
// ---------------------------------------------------------------------------

const MSI_PRO_REQUEST: [u8; 65] = {
    let mut buf = [0u8; 65];
    buf[1] = 0x0D;
    buf[2] = 0xB0;
    buf[3] = 0x01;
    buf[7] = 0x05;
    buf
};

fn parse_msi_query(r: &[u8]) -> Option<(u8, bool)> {
    let b = if r.len() > 1 && r[0] == 0x00 && r[1] == 0x0F {
        &r[1..]
    } else {
        r
    };
    if b.len() < 15 || b[0] != 0x0F || b[1] != 0x20 {
        return None;
    }
    let level = b[14] & 0x7F;
    let charging = (b[14] & 0x80) != 0;
    if level > 100 || (level == 0 && !charging) {
        return None;
    }
    Some((level, charging))
}

fn msi_gm41_percent(raw: u8) -> u8 {
    ((u32::from(raw) * 51 + 1760 + 50) / 100).min(100) as u8
}

fn parse_msi_passive(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 4 || r[0] != 0xA0 || r[2] != 0x07 {
        return None;
    }
    Some((msi_gm41_percent(r[1]), false))
}

fn parse_msi_pro_reply(r: &[u8]) -> Option<(u8, bool)> {
    let (marker, level, charging_state) = if r.len() == 64 {
        (r[6], r[8], r[9])
    } else if r.len() >= 65 {
        (r[7], r[9], r[10])
    } else {
        return None;
    };
    if marker != 0x05 || !(1..=100).contains(&level) || !matches!(charging_state, 0x01 | 0x02) {
        return None;
    }
    Some((level, charging_state == 0x01))
}

fn query_msi(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    match receiver.pid {
        0x9E22 | 0x0D3C => {
            let (name, page, usage) = if receiver.pid == 0x9E22 {
                ("MSI VERSA 300 ELITE WIRELESS", 0xFF0D, 0x00B0)
            } else {
                ("MSI Clutch GM31 Lightweight Wireless", 0xFF00, 0x0001)
            };
            let col = receiver.collections.iter().find(|c| {
                c.interface == Some(1)
                    && (c.usage_page, c.usage) == (page, usage)
                    && c.output_len >= 65
                    && c.input_len >= 65
            })?;
            let mut handle = col.open_read_write()?;
            handle.drain_inputs(batch, 4);
            if !handle.write(batch, &[0x00, 0x0F, 0x20], Duration::from_millis(300)) {
                return None;
            }
            let deadline = Instant::now() + Duration::from_millis(1000);
            while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250)))
                else {
                    break;
                };
                if let Some((level, charging)) = parse_msi_query(&r) {
                    return Some(vec![UsbReading::named(
                        name,
                        Kind::Mouse,
                        level,
                        Some(charging),
                    )]);
                }
            }
            None
        }
        0x0D4C => {
            let col = receiver.collections.iter().find(|c| {
                c.interface == Some(1)
                    && (c.usage_page, c.usage) == (0xFF10, 0x0006)
                    && c.input_len >= 7
            })?;
            let mut handle = col.open_read_only()?;
            let deadline = Instant::now() + Duration::from_millis(600);
            while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250)))
                else {
                    break;
                };
                if let Some((level, charging)) = parse_msi_passive(&r)
                    && level > 0
                {
                    return Some(vec![UsbReading::named(
                        "MSI Clutch GM41 Lightweight Wireless",
                        Kind::Mouse,
                        level,
                        Some(charging),
                    )]);
                }
            }
            None
        }
        0x1FC6 | 0x1620 => {
            let (name, kind) = if receiver.pid == 0x1620 {
                if any_keyboard_key_pressed() {
                    return None;
                }
                ("MSI STRIKE PRO WIRELESS", Kind::Keyboard)
            } else {
                ("MSI VERSA PRO WIRELESS", Kind::Mouse)
            };
            let col = receiver.collections.iter().find(|c| {
                c.interface == Some(1)
                    && (c.usage_page, c.usage) == (0x00FF, 0x0001)
                    && can_output(c, 0x00, 65)
                    && c.input_len >= 65
            })?;
            let mut handle = col.open_read_write()?;
            handle.drain_inputs(batch, 4);
            if !handle.write(batch, &MSI_PRO_REQUEST, Duration::from_millis(350)) {
                return None;
            }
            let deadline = Instant::now() + Duration::from_millis(1000);
            while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                let Some(r) = handle.read_hidapi(batch, 65, rem.min(Duration::from_millis(250)))
                else {
                    break;
                };
                if let Some((level, charging)) = parse_msi_pro_reply(&r) {
                    return Some(vec![UsbReading::named(name, kind, level, Some(charging))]);
                }
            }
            None
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 20. Ninjutso Sora V3 & Ninjutso Sora V2 / Sprime PM1
// ---------------------------------------------------------------------------

fn make_sora_v3_request(cmd: u8) -> [u8; 16] {
    let mut pkt = [0u8; 16];
    pkt[0] = 0x06;
    pkt[1] = cmd;
    pkt[4] = 0x01;
    pkt
}

fn parse_sora_v3_value(reply: &[u8], cmd: u8) -> Option<u8> {
    if reply.len() >= 9 && reply[0] == 0x06 && reply[1] == cmd {
        Some(reply[8])
    } else if reply.len() >= 8 && reply[0] == cmd {
        Some(reply[7])
    } else {
        None
    }
}

fn ask_sora_v3(handle: &mut HidHandle, batch: &Batch, cmd: u8) -> Option<u8> {
    let pkt = make_sora_v3_request(cmd);
    for attempt in 0..4 {
        if !handle.set_feature(batch, &pkt, Duration::from_millis(300)) {
            return None;
        }
        let delay = if attempt == 0 {
            Duration::from_millis(30)
        } else {
            Duration::from_millis(60)
        };
        if !batch.sleep(delay) {
            return None;
        }
        let Some(reply) = handle.get_feature(batch, 0x06, Duration::from_millis(250)) else {
            continue;
        };
        if let Some(val) = parse_sora_v3_value(&reply, cmd) {
            return Some(val);
        }
    }
    None
}

fn query_ninjutso_sora_v3(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    for col in &receiver.collections {
        if (col.usage_page, col.usage) != (0xFF01, 0x0001)
            || col.feature_len < 16
            || !col.supports_feature(0x06)
        {
            continue;
        }
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let Some(level) = ask_sora_v3(&mut handle, batch, 0x12) else {
            continue;
        };
        if level > 100 {
            continue;
        }
        let charging = ask_sora_v3(&mut handle, batch, 0x11).map(|c| c != 0);
        return Some(vec![UsbReading::named(
            "Ninjutso Sora V3",
            Kind::Mouse,
            level,
            charging,
        )]);
    }
    None
}

const SORA_SPRIME_STATUS: [u8; 5] = [5, 0x15, 0, 0, 1];

fn parse_sprime_reply(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 13 || r[0] != 0x05 || r[1] != 0x15 || r[9] > 100 || r[12] == 0 {
        return None;
    }
    if r[11] != 0 {
        return Some((100, false));
    }
    Some((if r[9] == 0 { 100 } else { r[9] }, r[10] != 0))
}

fn query_sprime(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (0xFFA0, 0x0001)
            && c.feature_len >= 32
            && c.supports_feature(0x05)
    })?;
    let mut handle = col.open_read_write()?;
    for attempt in 0..4 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(90)) {
            return None;
        }
        if !handle.set_feature(batch, &SORA_SPRIME_STATUS, Duration::from_millis(300)) {
            break;
        }
        if !batch.sleep(Duration::from_millis(15)) {
            return None;
        }
        let Some(reply) = handle.get_feature(batch, 0x05, Duration::from_millis(250)) else {
            continue;
        };
        if let Some((level, charging)) = parse_sprime_reply(&reply) {
            return Some(vec![UsbReading::named(
                "Sprime PM1",
                Kind::Mouse,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 21. NZXT Lift Elite Wireless
// ---------------------------------------------------------------------------

const NZXT_REQUEST: [u8; 64] = {
    let mut buf = [0u8; 64];
    buf[0] = 0x4E;
    buf[1] = 0x02;
    buf[2] = 0x81;
    buf[4] = 0xB0;
    buf
};

fn parse_nzxt_telemetry(r: &[u8]) -> Option<(u8, u16, bool)> {
    if r.len() < 27 || r[0] != 0x4E || r[1] != 0x02 || r[2] != 0x97 {
        return None;
    }
    let level = u16::from_le_bytes([r[17], r[18]]);
    if !(1..=100).contains(&level) {
        return None;
    }
    let mv = u16::from_be_bytes([r[8], r[9]]);
    let charging = (r[22] & 0x01) != 0;
    Some((level as u8, mv, charging))
}

fn query_nzxt(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = vendor_collection(receiver, 0xFFCA, 1)?;
    if !reports::full(col, HidP_Input, 0x4E, 64, false)
        || !reports::full(col, HidP_Output, 0x4E, 64, false)
    {
        return None;
    }
    // 2101 和 2129 的遥测帧一致，跳过前置 4E E5 确认帧。
    let (level, _, charging) = col.open_read_write()?.write_read_until(
        batch,
        &NZXT_REQUEST,
        Duration::from_millis(1500),
        parse_nzxt_telemetry,
    )?;
    Some(vec![UsbReading::named(
        "NZXT Lift Elite",
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

// ---------------------------------------------------------------------------
// 22. Plantronics / Poly BT600
// ---------------------------------------------------------------------------

fn plantronics_frame(op: u8, grp: u8, item: u8, addr: u8) -> [u8; 64] {
    let mut f = [0u8; 64];
    f[0] = 0x07;
    f[1] = 0x01;
    f[2] = 0x01;
    f[3] = 0x10;
    f[4] = if op == 0x02 { 0x06 } else { 0x07 };
    f[5] = addr;
    f[8] = op;
    f[9] = grp;
    f[10] = item;
    f
}

fn is_plantronics_reply(r: &[u8], op: u8, grp: u8, item: u8, addr: u8) -> bool {
    r.len() > 10
        && r[0] == 0x07
        && r[1..4] == [0x01, 0x01, 0x10]
        && r[5] == addr
        && r[8] == op
        && r[9] == grp
        && r[10] == item
}

fn parse_plantronics_battery(r: &[u8]) -> Option<(u8, bool)> {
    if !is_plantronics_reply(r, 0x03, 0x0A, 0x1A, 0x02) || r.len() < 14 {
        return None;
    }
    let level = r[11];
    let count = r[12];
    if count < 2 || level >= count {
        return None;
    }
    let pct = ((u16::from(level) * 100) / (u16::from(count) - 1)).min(100) as u8;
    Some((pct, r[13] != 0))
}

fn await_plantronics(
    handle: &mut HidHandle,
    batch: &Batch,
    op: u8,
    grp: u8,
    item: u8,
    addr: u8,
) -> Option<Vec<u8>> {
    for _ in 0..16 {
        let r = handle.read_hidapi(batch, 64, Duration::from_millis(350))?;
        if is_plantronics_reply(&r, op, grp, item, addr) {
            return Some(r);
        }
    }
    None
}

fn query_plantronics(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut cands: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (0xFFA2, 0x0003)
                && can_output(c, 0x07, 64)
                && c.input_len >= 16
                && c.supports_input(0x07)
        })
        .collect();
    cands.sort_by_key(|c| c.interface.unwrap_or(0));

    for col in cands {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        handle.drain_inputs(batch, 4);
        if col.supports_output(0x06) || col.has_constant_only_output() {
            let _ = handle.write(batch, &[0x06, 0x01], Duration::from_millis(200));
        }

        // HELLO dongle (best-effort)
        let _ = handle.write(
            batch,
            &plantronics_frame(0x01, 0x01, 0x02, 0x00),
            Duration::from_millis(300),
        );
        let _ = await_plantronics(&mut handle, batch, 0x08, 0x01, 0x02, 0x00);

        // HELLO headset (must succeed for headset to be online)
        if !handle.write(
            batch,
            &plantronics_frame(0x01, 0x01, 0x02, 0x20),
            Duration::from_millis(300),
        ) {
            continue;
        }
        if await_plantronics(&mut handle, batch, 0x08, 0x01, 0x02, 0x02).is_none() {
            continue;
        }

        // GET battery
        if !handle.write(
            batch,
            &plantronics_frame(0x02, 0x0A, 0x1A, 0x20),
            Duration::from_millis(300),
        ) {
            continue;
        }
        if let Some(rep) = await_plantronics(&mut handle, batch, 0x03, 0x0A, 0x1A, 0x02)
            && let Some((level, charging)) = parse_plantronics_battery(&rep)
        {
            return Some(vec![UsbReading::named(
                "Plantronics headset",
                Kind::Headphones,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 23. Pulsar Sonix X2 V3 Mini
// ---------------------------------------------------------------------------

fn make_pulsar_sonix_request() -> [u8; 65] {
    let mut req = [0u8; 65];
    req[2] = 0x08;
    req[3] = 0x81;
    req[4] = 0x01;
    let check: u16 = req[1..63].iter().map(|&b| u16::from(b)).sum();
    req[63] = (check & 0xFF) as u8;
    req[64] = (check >> 8) as u8;
    req
}

fn parse_pulsar_sonix_power(response: &[u8]) -> Option<u8> {
    if response.len() <= 7
        || response[2..5] != [0x08, 0x81, 0x01]
        || response == make_pulsar_sonix_request()
        || response[7] > 100
    {
        return None;
    }
    Some(response[7])
}

fn query_pulsar_sonix(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = receiver
        .collections
        .iter()
        .find(|c| {
            c.interface == Some(3)
                && c.usage_page >= 0xFF00
                && c.feature_len == 65
                && c.supports_feature(0x00)
        })
        .or_else(|| {
            receiver
                .collections
                .iter()
                .find(|c| c.interface == Some(3) && c.feature_len == 65 && c.supports_feature(0x00))
        })?;
    let mut handle = col.open_read_write()?;
    let req = make_pulsar_sonix_request();
    if !handle.set_feature(batch, &req, Duration::from_millis(350)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(50)) {
        return None;
    }
    let resp = handle.get_feature(batch, 0x00, Duration::from_millis(300))?;
    let level = parse_pulsar_sonix_power(&resp)?;
    Some(vec![UsbReading::named(
        "Pulsar X2 V3 Mini",
        Kind::Mouse,
        level,
        Some(false),
    )])
}

// ---------------------------------------------------------------------------
// 24. Red Square Alumix TKL (RSQ-20055)
// ---------------------------------------------------------------------------

fn make_redsquare_request() -> [u8; 33] {
    let mut frame = [0u8; 33];
    frame[0] = 0x07;
    frame[1..7].copy_from_slice(&[0x05, 0x01, 0x01, 0x0A, 0x07, 0x8B]);
    frame
}

fn parse_redsquare_reply(report: &[u8]) -> Option<u8> {
    let data = if report.len() >= 2 && report[0] == 0x07 && report[1] == 0x05 {
        &report[1..]
    } else {
        report
    };
    if data.len() < 9
        || data[..6] != [0x05, 0xA1, 0x01, 0x0A, 0x07, 0x8B]
        || !(1..=100).contains(&data[8])
    {
        return None;
    }
    Some(data[8])
}

fn query_redsquare(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = receiver.collections.iter().find(|c| {
        c.product.trim() == "RSQ_20055_2.4G"
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && can_output(c, 0x07, 33)
            && c.input_len >= 10
            && c.supports_input(0x07)
    })?;
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 4);
    let req = make_redsquare_request();
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..6 {
        let Some(reply) = handle.read_hidapi(batch, 33, Duration::from_millis(120)) else {
            continue;
        };
        if let Some(level) = parse_redsquare_reply(&reply) {
            return Some(vec![UsbReading::named(
                "Red Square Alumix TKL",
                Kind::Keyboard,
                level,
                None,
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 25. Skullcandy PLYR / Crusher PLYR 720 (Airoha RACE)
// ---------------------------------------------------------------------------

const SKULLCANDY_ASK: [u8; 62] = {
    let mut buf = [0u8; 62];
    buf[0] = 0x06;
    buf[1] = 0x07;
    buf[2] = 0x80;
    buf[3] = 0x05;
    buf[4] = 0x5A;
    buf[5] = 0x03;
    buf[6] = 0x00;
    buf[7] = 0xD6;
    buf[8] = 0x0C;
    buf[9] = 0x00;
    buf
};

fn skullcandy_battery_percent(report: &[u8]) -> Option<u8> {
    if report.len() < 9 {
        return None;
    }
    let stream = if report[0] == 0x07 {
        if report.len() < 3 || report[2] != 0x80 {
            return None;
        }
        let end = 3 + usize::from(report[1]);
        report.get(3..end)?
    } else if report[0] == 0x05 {
        report
    } else {
        return None;
    };

    let mut i = 0usize;
    while i + 6 <= stream.len() {
        if stream[i] != 0x05 {
            i += 1;
            continue;
        }
        let ty = stream[i + 1];
        let len = usize::from(u16::from_le_bytes([stream[i + 2], stream[i + 3]]));
        if len < 2 || i + 4 + len > stream.len() {
            break;
        }
        let opcode = u16::from_le_bytes([stream[i + 4], stream[i + 5]]);
        let payload = &stream[i + 6..i + 4 + len];
        if ty == 0x5D
            && opcode == 0x0CD6
            && payload.len() >= 3
            && payload[0] == 0
            && payload[1] == 0x00
            && payload[2] <= 100
        {
            return Some(payload[2]);
        }
        i += 4 + len;
    }

    const PATTERN: [u8; 6] = [0x05, 0x5D, 0x05, 0x00, 0xD6, 0x0C];
    if let Some(pos) = stream.windows(6).position(|w| w == PATTERN)
        && let Some(tail) = stream.get(pos + 6..pos + 9)
        && tail[0] == 0
        && tail[1] == 0x00
        && tail[2] <= 100
    {
        return Some(tail[2]);
    }
    None
}

fn query_skullcandy(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = match receiver.pid {
        0x3210 => "Skullcandy PLYR",
        0x5310 => "Skullcandy Crusher PLYR 720",
        _ => return None,
    };
    let col = receiver.collections.iter().find(|c| {
        c.usage_page == 0xFF13
            && can_output(c, 0x06, 62)
            && c.input_len >= 12
            && c.supports_input(0x07)
    })?;
    let mut handle = col.open_read_write()?;
    let before = handle.get_input_report(batch, 0x07, Duration::from_millis(120));

    if !drain_bounded(&mut handle, batch, 16, Duration::from_millis(12)) {
        return None;
    }
    if !handle.write(batch, &SKULLCANDY_ASK, Duration::from_millis(300)) {
        return None;
    }

    for _ in 0..12 {
        if !batch.sleep(Duration::from_millis(60)) {
            return None;
        }
        if let Some(incoming) = handle.read_hidapi(batch, 62, Duration::from_millis(12))
            && let Some(pct) = skullcandy_battery_percent(&incoming)
        {
            return Some(vec![UsbReading::named(name, Kind::Headphones, pct, None)]);
        }
        if let Some(prev) = &before
            && let Some(snap) = handle.get_input_report(batch, 0x07, Duration::from_millis(100))
            && &snap != prev
            && let Some(pct) = skullcandy_battery_percent(&snap)
        {
            return Some(vec![UsbReading::named(name, Kind::Headphones, pct, None)]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 26. Sony (INZONE Mouse-A and PULSE Explore)
// ---------------------------------------------------------------------------

// INZONE Mouse-A 的 GET 回显不带数据，不能把回显中的零误解为最低一档。
fn inzone_mouse_value(frame: &[u8], index: u8) -> Option<u8> {
    if frame.len() != 65 || !frame.starts_with(&[0, 0xA0, index]) || !(1..=60).contains(&frame[4]) {
        return None;
    }
    Some(frame[5])
}

fn inzone_mouse_power(
    dongle: bool,
    mut get: impl FnMut(u8) -> Option<u8>,
) -> Option<(u8, Option<bool>)> {
    if dongle && get(3)? != 0xCC {
        return None;
    }
    let level = *[10, 40, 70, 100].get(usize::from(get(4)?))?;
    let charging = get(9).filter(|&v| v <= 1).map(|v| v == 1);
    Some((level, charging))
}

fn query_inzone_mouse(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = match receiver.pid {
        0x0FAE => vendor_collection(receiver, 0xFF00, 1)?,
        0x0FAF => vendor_collection(receiver, 0xFF90, 0xFF00)?,
        _ => return None,
    };
    if col.interface != Some(2)
        || !reports::full(col, HidP_Input, 0, 65, true)
        || !reports::full(col, HidP_Output, 0, 65, true)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let (level, charging) = inzone_mouse_power(receiver.pid == 0x0FAF, |index| {
        handle.write_read_until(batch, &[0, 0xA0, index], Duration::from_millis(800), |r| {
            inzone_mouse_value(r, index)
        })
    })?;
    Some(vec![
        UsbReading::named("Sony INZONE Mouse-A", Kind::Mouse, level, charging)
            .with_approximate(true),
    ])
}

fn parse_sony_pulse_explore(report: &[u8]) -> Option<(u8, DeviceParts)> {
    if report.len() != 64
        || !report.starts_with(&[0xB0, 0x50, 0x01])
        || report[29..31] != [0x11, 0x00]
        || (report[39] & 0x01) == 0
    {
        return None;
    }
    let scale = |tier: u8| ((u16::from(tier) * 100 + 7) / 15) as u8;
    let left_raw = ((report[56] & 0x10) != 0).then_some(report[55] & 0x0F);
    let right_raw = ((report[56] & 0x20) != 0).then_some(report[55] >> 4);
    let min_raw = [left_raw, right_raw].into_iter().flatten().min()?;
    let overall = scale(min_raw);
    let parts = DeviceParts {
        left: left_raw.map(|t| PartBattery {
            battery: scale(t),
            charging: None,
        }),
        right: right_raw.map(|t| PartBattery {
            battery: scale(t),
            charging: None,
        }),
        case: None,
    };
    Some((overall, parts))
}

fn query_sony_pulse_explore(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF01, 0x0020)
            && (c.input_len, c.output_len, c.feature_len) == (64, 0, 64)
            && c.supports_feature(0xB0)
    })?;
    let mut handle = col.open_read_only()?;
    let report = handle.get_feature(batch, 0xB0, Duration::from_millis(350))?;
    let (level, parts) = parse_sony_pulse_explore(&report)?;
    Some(vec![
        UsbReading::named("索尼 PULSE Explore", Kind::Headphones, level, None)
            .with_approximate(true)
            .with_parts(parts),
    ])
}

// ---------------------------------------------------------------------------
// 27. Valve Steam Controller Puck (Proteus 1304 / Nereid 1305)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SteamState {
    slots: BTreeMap<u8, (u8, bool)>,
}

fn parse_steam_charge(byte: u8) -> Option<bool> {
    match byte {
        1 => Some(false),
        2 | 4 => Some(true),
        _ => None,
    }
}

fn parse_steam_battery(data: &[u8]) -> Option<(u8, bool)> {
    if data.len() < 15 || data[0] != 0x43 || data[2] > 100 {
        return None;
    }
    Some((data[2], parse_steam_charge(data[1])?))
}

fn pick_steam_slot_collection(collections: &[Collection], iface: u8) -> Option<&Collection> {
    let mut on_iface: Vec<&Collection> = collections
        .iter()
        .filter(|c| c.interface == Some(iface) && c.input_len >= 15)
        .collect();
    on_iface.sort_by_key(|c| (c.usage_page, c.usage));
    on_iface
        .iter()
        .copied()
        .find(|c| (c.usage_page, c.usage) == (0xFF00, 0x0001))
        .or_else(|| on_iface.iter().copied().find(|c| c.usage_page >= 0xFF00))
        .or_else(|| {
            on_iface
                .iter()
                .copied()
                .find(|c| (c.usage_page, c.usage) == (0x0001, 0x0005))
        })
}

fn query_steam(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let mut opened: Vec<(u8, HidHandle)> = Vec::new();
    for iface in [2u8, 3, 4, 5] {
        if let Some(col) = pick_steam_slot_collection(&receiver.collections, iface)
            && let Some(handle) = col.open_read_only()
        {
            opened.push((iface, handle));
        }
    }
    if opened.is_empty() {
        return None;
    }

    let state_key = format!("{}#steam", receiver.instance);
    let mut readings = Vec::new();

    for (iface, mut handle) in opened {
        batch.remaining()?;
        let had_cached = activity
            .state_mut::<SteamState>(&state_key)
            .slots
            .contains_key(&iface);
        let mut active = false;
        let mut disconnected = false;
        let mut fresh_battery: Option<(u8, bool)> = None;

        // Live slots stream state reports every ~4 ms; 90 ms quickly detects awake controllers.
        let probe_start = Instant::now();
        let mut count = 0usize;
        while count < 1024 && batch.remaining().is_some() {
            let elapsed = probe_start.elapsed();
            let window = if active {
                if had_cached {
                    Duration::from_millis(160)
                } else {
                    // Puck transmits 0x43 every ~2.5 s (~0.4 Hz) while awake.
                    Duration::from_millis(2800)
                }
            } else {
                Duration::from_millis(90)
            };
            let Some(rem) = window.checked_sub(elapsed) else {
                break;
            };
            let Some(data) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(45)))
            else {
                if !active {
                    break;
                }
                continue;
            };
            count += 1;
            match data[0] {
                0x42 | 0x45 | 0x47 => {
                    active = true;
                }
                0x79 | 0x46 if data.len() >= 2 => {
                    if data[1] == 1 {
                        disconnected = true;
                        break;
                    } else if data[1] == 2 {
                        active = true;
                    }
                }
                0x43 => {
                    active = true;
                    if let Some(parsed) = parse_steam_battery(&data) {
                        fresh_battery = Some(parsed);
                        break;
                    }
                }
                _ => {}
            }
        }

        let st = activity.state_mut::<SteamState>(&state_key);
        if disconnected {
            st.slots.remove(&iface);
            continue;
        }
        if let Some(bat) = fresh_battery {
            st.slots.insert(iface, bat);
        }
        if active && let Some(&(level, charging)) = st.slots.get(&iface) {
            readings.push(UsbReading::slot(
                format!("slot{iface}"),
                "Steam Controller",
                Kind::Gamepad,
                level,
                Some(charging),
            ));
        }
    }

    (!readings.is_empty()).then_some(readings)
}

// ---------------------------------------------------------------------------
// 28. Turtle Beach (Swarm II SInf/GSI & CoAP-over-RACE JSON)
// ---------------------------------------------------------------------------

const TB_MSG_SIZE: usize = 62;

const TB_ASK_GSI: [u8; TB_MSG_SIZE] = [
    0x06, 0x18, 0x00, 0x05, 0x5A, 0x14, 0x00, 0x02, 0x99, 0x48, 0x01, 0x44, 0x14, 0x04, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x61, 0x00, 0x53, 0x47, 0x53, 0x49, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

const TB_ASK_GSI_FRESH: [u8; TB_MSG_SIZE] = {
    let mut buf = TB_ASK_GSI;
    buf[12] = 0x11;
    buf[13] = 0x01;
    buf
};

const TB_ASK_SINF: [u8; TB_MSG_SIZE] = [
    0x06, 0x18, 0x00, 0x05, 0x5A, 0x14, 0x00, 0x02, 0x99, 0x48, 0x01, 0xC0, 0x4A, 0x01, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x61, 0x00, 0x53, 0x49, 0x6E, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn tb_race_report(cmd_id: u16, payload: &[u8]) -> [u8; TB_MSG_SIZE] {
    let race_len = (payload.len() + 2) as u16;
    let total_frame_len = (6 + payload.len()) as u16;
    let mut out = [0u8; TB_MSG_SIZE];
    out[0] = 0x06;
    out[1] = (total_frame_len & 0xFF) as u8;
    out[2] = (total_frame_len >> 8) as u8;
    out[3] = 0x05;
    out[4] = 0x5A;
    out[5] = (race_len & 0xFF) as u8;
    out[6] = (race_len >> 8) as u8;
    out[7] = (cmd_id & 0xFF) as u8;
    out[8] = (cmd_id >> 8) as u8;
    out[9..9 + payload.len()].copy_from_slice(payload);
    out
}

fn tb_coap_get_gsi() -> [u8; 8] {
    [0x40, 0x01, 0x00, 0x01, 0xB3, b'G', b'S', b'I']
}

fn tb_strip_frames(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in frames {
        if f.len() < 3 || f[0] != 0x07 {
            continue;
        }
        let n = usize::from(f[1]).min(f.len() - 3);
        out.extend_from_slice(&f[3..3 + n]);
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TbGsiDoc {
    name: Option<String>,
    level: Option<u8>,
    charging: Option<bool>,
}

struct MiniJson<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> MiniJson<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, i: 0 }
    }

    fn skip_ws(&mut self) {
        while let Some(&c) = self.b.get(self.i) {
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn consume(&mut self, expected: u8) -> Option<()> {
        self.skip_ws();
        if self.b.get(self.i) == Some(&expected) {
            self.i += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        self.skip_ws();
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out = String::new();
        while let Some(&c) = self.b.get(self.i) {
            self.i += 1;
            if c == b'"' {
                return Some(out);
            }
            if c == b'\\' {
                let esc = *self.b.get(self.i)?;
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
                        let code = u16::from_str_radix(hex, 16).ok()?;
                        self.i += 4;
                        out.push(char::from_u32(u32::from(code)).unwrap_or('\u{FFFD}'));
                    }
                    _ => return None,
                }
            } else if (0x20..0x80).contains(&c) {
                out.push(c as char);
            } else {
                return None;
            }
        }
        None
    }

    fn parse_number_token(&mut self) -> Option<&'a str> {
        self.skip_ws();
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        let digits_start = self.i;
        while self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        if self.i == digits_start {
            return None;
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            let frac = self.i;
            while self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
                self.i += 1;
            }
            if self.i == frac {
                return None;
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            let exp = self.i;
            while self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
                self.i += 1;
            }
            if self.i == exp {
                return None;
            }
        }
        std::str::from_utf8(&self.b[start..self.i]).ok()
    }

    fn skip_value(&mut self) -> Option<()> {
        self.skip_ws();
        match *self.b.get(self.i)? {
            b'"' => {
                self.parse_string()?;
                Some(())
            }
            b'{' => {
                self.i += 1;
                self.skip_ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(());
                }
                loop {
                    self.parse_string()?;
                    self.consume(b':')?;
                    self.skip_value()?;
                    self.skip_ws();
                    match *self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(());
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                self.skip_ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(());
                }
                loop {
                    self.skip_value()?;
                    self.skip_ws();
                    match *self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(());
                        }
                        _ => return None,
                    }
                }
            }
            b't' if self.b.get(self.i..self.i + 4) == Some(b"true") => {
                self.i += 4;
                Some(())
            }
            b'f' if self.b.get(self.i..self.i + 5) == Some(b"false") => {
                self.i += 5;
                Some(())
            }
            b'n' if self.b.get(self.i..self.i + 4) == Some(b"null") => {
                self.i += 4;
                Some(())
            }
            b'-' | b'0'..=b'9' => {
                self.parse_number_token()?;
                Some(())
            }
            _ => None,
        }
    }

    // Returns Some((text, was_json_string)) for scalar values, or Some(None) for null/nested.
    fn parse_kvp_value(&mut self) -> Option<Option<(String, bool)>> {
        self.skip_ws();
        match *self.b.get(self.i)? {
            b'"' => self.parse_string().map(|s| Some((s, true))),
            b'-' | b'0'..=b'9' => self
                .parse_number_token()
                .map(|s| Some((s.to_owned(), false))),
            b't' if self.b.get(self.i..self.i + 4) == Some(b"true") => {
                self.i += 4;
                Some(Some(("True".to_owned(), false)))
            }
            b'f' if self.b.get(self.i..self.i + 5) == Some(b"false") => {
                self.i += 5;
                Some(Some(("False".to_owned(), false)))
            }
            _ => {
                self.skip_value()?;
                Some(None)
            }
        }
    }
}

fn parse_tb_gsi_object(slice: &[u8]) -> Option<Option<TbGsiDoc>> {
    let mut p = MiniJson::new(slice);
    p.consume(b'{')?;
    p.skip_ws();
    if p.b.get(p.i) == Some(&b'}') {
        p.i += 1;
        p.skip_ws();
        return (p.i == slice.len()).then_some(None);
    }

    let mut or_val: Option<String> = None;
    let mut up_val: Option<String> = None;
    let mut kvp_doc: Option<TbGsiDoc> = None;

    loop {
        let key = p.parse_string()?;
        p.consume(b':')?;
        match key.as_str() {
            "OR" | "UP" => {
                p.skip_ws();
                let val = if p.b.get(p.i) == Some(&b'"') {
                    Some(p.parse_string()?)
                } else {
                    p.skip_value()?;
                    None
                };
                if key == "OR" {
                    or_val = val;
                } else {
                    up_val = val;
                }
            }
            "KVP" => {
                p.skip_ws();
                if p.b.get(p.i) == Some(&b'{') {
                    p.i += 1;
                    let mut doc = TbGsiDoc::default();
                    p.skip_ws();
                    if p.b.get(p.i) == Some(&b'}') {
                        p.i += 1;
                    } else {
                        loop {
                            let k = p.parse_string()?;
                            p.consume(b':')?;
                            let v = p.parse_kvp_value()?;
                            match (k.as_str(), v) {
                                ("220", Some((s, true))) if !s.is_empty() => doc.name = Some(s),
                                ("240", Some((s, _))) => {
                                    if let Ok(n) = s.trim().parse::<i32>()
                                        && (0..=100).contains(&n)
                                    {
                                        doc.level = Some(n as u8);
                                    }
                                }
                                ("250", Some((s, _))) => {
                                    doc.charging = Some(s == "1");
                                }
                                _ => {}
                            }
                            p.skip_ws();
                            match *p.b.get(p.i)? {
                                b',' => p.i += 1,
                                b'}' => {
                                    p.i += 1;
                                    break;
                                }
                                _ => return None,
                            }
                        }
                    }
                    kvp_doc = Some(doc);
                } else {
                    p.skip_value()?;
                }
            }
            _ => p.skip_value()?,
        }
        p.skip_ws();
        match *p.b.get(p.i)? {
            b',' => p.i += 1,
            b'}' => {
                p.i += 1;
                break;
            }
            _ => return None,
        }
    }
    p.skip_ws();
    if p.i != slice.len() {
        return None;
    }
    let tag = up_val
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(or_val.as_deref());
    if tag == Some("GSI")
        && let Some(doc) = kvp_doc
    {
        return Some(Some(doc));
    }
    Some(None)
}

fn tb_extract_gsi_status(blob: &[u8]) -> (Option<u8>, Option<String>, Option<bool>) {
    let mut gsi_docs = Vec::new();
    let mut i = 0usize;
    while i + 2 <= blob.len() {
        let Some(rel) = blob[i..].windows(2).position(|w| w == b"{\"") else {
            break;
        };
        let s = i + rel;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        let mut end = None;
        let mut j = s;
        while j < blob.len() {
            let c = blob[j];
            if !(0x20..0x80).contains(&c) && !in_str {
                break;
            }
            if in_str {
                if c >= 0x80 {
                    break;
                }
                if esc {
                    esc = false;
                } else if c == b'\\' {
                    esc = true;
                } else if c == b'"' {
                    in_str = false;
                } else if c < 0x20 {
                    break;
                }
            } else if c == b'"' {
                in_str = true;
            } else if c == b'{' {
                depth += 1;
            } else if c == b'}' {
                depth -= 1;
                if depth == 0 {
                    end = Some(j + 1);
                    break;
                }
            }
            j += 1;
        }
        let Some(end_idx) = end else {
            i = s + 1;
            continue;
        };
        if let Some(Some(doc)) = parse_tb_gsi_object(&blob[s..end_idx]) {
            gsi_docs.push(doc);
        }
        i = end_idx;
    }

    let mut level = None;
    let mut name = None;
    for doc in &gsi_docs {
        if let Some(n) = &doc.name {
            name = Some(n.clone());
        }
        if let Some(lv) = doc.level {
            level = Some(lv);
        }
    }
    let charging = gsi_docs.iter().rev().find_map(|d| d.charging);
    (level, name, charging)
}

fn read_tb_sinf(
    handle: &mut HidHandle,
    batch: &Batch,
) -> Option<(u8, Option<String>, Option<bool>)> {
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut payload_seen = false;
    let mut budget = 32usize;
    let mut level = None;
    let mut name = None;

    for (is_fresh_fallback, req, max_reads) in [
        (false, &TB_ASK_SINF, 10usize),
        (false, &TB_ASK_GSI, 16usize),
        (true, &TB_ASK_GSI_FRESH, 16usize),
    ] {
        if level.is_some() {
            break;
        }
        let reads = if is_fresh_fallback && !payload_seen {
            max_reads.min(5)
        } else {
            max_reads
        };
        if !handle.write(batch, req, Duration::from_millis(300)) {
            return None;
        }
        for _ in 0..reads {
            if budget == 0 {
                break;
            }
            budget -= 1;
            if !batch.sleep(Duration::from_millis(60)) {
                return None;
            }
            let Some(frame) = handle.get_input_report(batch, 0x07, Duration::from_millis(250))
            else {
                break;
            };
            if frame.len() > 3 && frame[1] > 0 {
                payload_seen = true;
            }
            frames.push(frame);
            let (lv, nm, _) = tb_extract_gsi_status(&tb_strip_frames(&frames));
            level = lv;
            name = nm;
            if level.is_some() {
                break;
            }
        }
    }

    let level = level?;
    let (_, _, charging) = tb_extract_gsi_status(&tb_strip_frames(&frames));
    Some((level, name, charging))
}

fn read_tb_coap(
    handle: &mut HidHandle,
    batch: &Batch,
) -> Option<(u8, Option<String>, Option<bool>)> {
    for _ in 0..5 {
        let _ = handle.get_input_report(batch, 0x07, Duration::from_millis(80));
    }
    let enable = tb_race_report(0x9942, &[]);
    if !handle.write(batch, &enable, Duration::from_millis(300)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..5 {
        let _ = handle.get_input_report(batch, 0x07, Duration::from_millis(80));
    }
    let get_gsi = tb_race_report(0x9902, &tb_coap_get_gsi());
    if !handle.write(batch, &get_gsi, Duration::from_millis(300)) {
        return None;
    }
    let mut frames = Vec::new();
    for _ in 0..30 {
        if !batch.sleep(Duration::from_millis(30)) {
            return None;
        }
        let Some(frame) = handle.get_input_report(batch, 0x07, Duration::from_millis(250)) else {
            break;
        };
        frames.push(frame);
        let (lv, nm, _) = tb_extract_gsi_status(&tb_strip_frames(&frames));
        if let Some(level) = lv {
            // Key 250 does not track charging on Stealth 700 Gen 3.
            return Some((level, nm, None));
        }
    }
    None
}

fn query_turtlebeach(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let default_name = match receiver.pid {
        0x229B => "Turtle Beach Stealth Pro II",
        0x2285 => "Turtle Beach Stealth Pro II Xbox",
        0x225E => "Turtle Beach Atlas Air",
        0x2250 | 0x2251 => "Turtle Beach Stealth 700 Gen 3",
        _ => return None,
    };
    let use_coap = matches!(receiver.pid, 0x2250 | 0x2251);

    let mut cands: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            c.usage_page >= 0xFF00
                && can_output(c, 0x06, TB_MSG_SIZE)
                && c.input_len >= TB_MSG_SIZE
                && c.supports_input(0x07)
        })
        .collect();
    cands.sort_by_key(|c| {
        if (c.usage_page, c.usage) == (0xFF13, 0x0001) {
            0u8
        } else if c.usage_page == 0xFF13 {
            1
        } else {
            2
        }
    });

    for col in cands {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let res = if use_coap {
            read_tb_coap(&mut handle, batch)
        } else {
            read_tb_sinf(&mut handle, batch)
        };
        if let Some((level, _gsi_name, charging)) = res {
            let name = if use_coap && !col.product.trim().is_empty() {
                col.product.trim().to_owned()
            } else {
                default_name.to_owned()
            };
            return Some(vec![UsbReading::named(
                name,
                Kind::Headphones,
                level,
                charging,
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 29. URX Core75 Wireless (36B0:3002)
// ---------------------------------------------------------------------------

fn is_urx_core75_product(product: &str) -> bool {
    let normalized = product
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    normalized == "urx core75 wireless"
}

fn make_urx_request() -> [u8; 33] {
    let mut frame = [0u8; 33];
    frame[1] = 0x08;
    frame[2] = 0x00;
    frame[3] = 0x07;
    frame
}

fn parse_urx_reply(r: &[u8]) -> Option<u8> {
    if r.len() < 32 {
        return None;
    }
    let start = if r[0] == 0x08 && r[1] == 0x00 && r[2] == 0x07 {
        0
    } else if r.len() >= 33 && r[0] == 0x00 && r[1] == 0x08 && r[2] == 0x00 && r[3] == 0x07 {
        1
    } else {
        return None;
    };
    let level = r[start + 3];
    (1..=100).contains(&level).then_some(level)
}

fn query_urx(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = super::unique_collection(receiver, |c| {
        is_urx_core75_product(&c.product)
            && c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && can_output(c, 0x00, 33)
            && c.input_len >= 33
    })?;
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 4);
    let req = make_urx_request();
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..6 {
        let Some(r) = handle.read_hidapi(batch, 33, Duration::from_millis(250)) else {
            continue;
        };
        if let Some(level) = parse_urx_reply(&r) {
            return Some(vec![UsbReading::named(
                "URX Core75",
                Kind::Keyboard,
                level,
                None,
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 30. VAXEE Wireless Mice (3057)
// ---------------------------------------------------------------------------

const VAXEE_REPORT: u8 = 0x0E;
const VAXEE_CMD_BATTERY: u8 = 0x0B;
const VAXEE_CMD_CHARGING: u8 = 0x10;

fn parse_vaxee_value(reply: &[u8], cmd: u8) -> Option<u8> {
    if !reply.starts_with(&[VAXEE_REPORT, 0xA5, cmd]) {
        return None;
    }
    match (cmd, *reply.get(5)?) {
        (VAXEE_CMD_BATTERY, ticks @ 1..=20) => Some(ticks),
        (VAXEE_CMD_CHARGING, state @ 0..=1) => Some(state),
        _ => None,
    }
}

fn ask_vaxee(handle: &mut HidHandle, batch: &Batch, cmd: u8) -> Option<u8> {
    if !handle.set_feature(
        batch,
        &[VAXEE_REPORT, 0xA5, cmd, 0x01, 0x01],
        Duration::from_millis(350),
    ) {
        return None;
    }
    for _ in 0..3 {
        if !batch.sleep(Duration::from_millis(100)) {
            return None;
        }
        let reply = handle.get_feature(batch, VAXEE_REPORT, Duration::from_millis(300))?;
        if reply.len() == 64 && reply.starts_with(&[VAXEE_REPORT, 0xA5, cmd]) {
            return parse_vaxee_value(&reply, cmd);
        }
    }
    None
}

fn query_vaxee(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = vendor_collection(receiver, 0xFF05, 1)?;
    if !reports::full(col, HidP_Feature, VAXEE_REPORT, 64, false) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    // 电量只有 20 档；零档（包括请求回显）不能作为有效读数。
    let ticks = ask_vaxee(&mut handle, batch, VAXEE_CMD_BATTERY)?;
    let charging = ask_vaxee(&mut handle, batch, VAXEE_CMD_CHARGING).map(|c| c != 0);
    let mut reading = UsbReading::single(ticks * 5, charging)
        .with_kind(Kind::Mouse)
        .with_approximate(true);
    if receiver.catalog_name.is_none() {
        reading = reading.with_name("VAXEE mouse");
    }
    Some(vec![reading])
}

// ---------------------------------------------------------------------------
// 31. WLmouse (Beast X / Mini Pro / Beast X Max / Beast G 8K + Heartbeat)
// ---------------------------------------------------------------------------

fn parse_wlmouse_4k(frame: &[u8]) -> Option<u8> {
    if frame.len() != 64 || frame[0] != 4 || frame[3] != 0x1A {
        return None;
    }
    (1..=100).contains(&frame[8]).then_some(frame[8])
}

fn query_wlmouse_4k(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut handle = ff1c_04(receiver)?.open_read_write()?;
    if !drain_bounded(&mut handle, batch, 16, Duration::from_millis(2)) {
        return None;
    }
    let level = handle.write_read_until(
        batch,
        &[4, 0, 0, 0x1A],
        Duration::from_millis(500),
        parse_wlmouse_4k,
    )?;
    Some(vec![UsbReading::named(
        "WLmouse Beast X 4K",
        Kind::Mouse,
        level,
        None,
    )])
}

fn wlmouse_known_name(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0xA887 => "WLmouse Beast X",
        0xA868 => "WLmouse Beast X Mini Pro",
        0xA880 => "WLmouse Beast X Max",
        0xA860 => "WLmouse Beast G 8K",
        // OpenMouse 明列的普通协议 PID，未证实的型号不从 PID 猜名称。
        0xA861
        | 0xA863
        | 0xA864
        | 0xA866
        | 0xA867
        | 0xA869
        | 0xA870..=0xA875
        | 0xA878
        | 0xA879
        | 0xA881..=0xA886 => "WLmouse",
        _ => return None,
    })
}

fn parse_wlmouse_heartbeat(data: &[u8]) -> Option<(u8, bool)> {
    match strip_zero_report_id(data) {
        [3, 0, level @ 1..=100, charge @ 0..=1, ..] => Some((*level, *charge == 1)),
        _ => None,
    }
}

fn query_wlmouse(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = wlmouse_known_name(receiver.pid)?;
    if let Some(col) = vendor_collection(receiver, 0xFFFF, 0)
        && let Some((level, charging)) =
            poll_mouse_feature(col, batch, 12, &REPORT_83_QUERY, parse_report_83)
    {
        return Some(vec![UsbReading::named(
            name,
            Kind::Mouse,
            level,
            Some(charging),
        )]);
    }

    // Read-only passive heartbeat fallback on vendor collections.
    for col in receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (receiver.vid, receiver.pid)
                && c.usage_page >= 0xFF00
                && (c.input_len >= 4 && c.supports_input(3)
                    || c.input_len >= 5 && c.supports_input(0))
        })
        .take(2)
    {
        let Some(mut handle) = col.open_read_only() else {
            continue;
        };
        let deadline = Instant::now() + Duration::from_millis(180);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            let Some(data) = handle.read_raw(batch, rem.min(Duration::from_millis(60))) else {
                break;
            };
            if let Some((level, charging)) = parse_wlmouse_heartbeat(&data)
                && col.supports_input(data[0])
            {
                return Some(vec![UsbReading::named(
                    name,
                    Kind::Mouse,
                    level,
                    Some(charging),
                )]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 32. Wraith W1 / W1 Freestyle (093A:522C, excluding Incott 8K)
// ---------------------------------------------------------------------------

fn wraith_model_name(model: u8) -> &'static str {
    if model == 20 {
        "Wraith W1 Freestyle"
    } else {
        "Wraith W1"
    }
}

fn parse_wraith_model_reply(r: &[u8]) -> Option<Option<u8>> {
    if r.len() >= 4 && r[0] == 0x09 && r[1] == 0x8F {
        if matches!(r[3], 18 | 20) {
            Some(Some(r[3]))
        } else {
            Some(None)
        }
    } else {
        None
    }
}

fn parse_wraith_status(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 2 || r[0] != 0x09 {
        return None;
    }
    let level = r[1] & 0x7F;
    if level > 100 {
        return None;
    }
    Some((level, (r[1] & 0x80) != 0))
}

fn listen_wraith_readers(
    readers: &mut [HidHandle],
    batch: &Batch,
    window: Duration,
) -> Option<(u8, bool)> {
    let deadline = Instant::now() + window;
    while Instant::now() < deadline && batch.remaining().is_some() {
        let mut any_data = false;
        for dev in readers.iter_mut() {
            if let Some(r) = dev.read_hidapi(batch, 64, Duration::from_millis(40)) {
                any_data = true;
                if let Some(parsed) = parse_wraith_status(&r) {
                    return Some(parsed);
                }
            }
        }
        if !any_data && !batch.sleep(Duration::from_millis(15)) {
            return None;
        }
    }
    None
}

fn trigger_wraith_button(cmd_handle: &mut HidHandle, batch: &Batch, button: u8) -> bool {
    if !cmd_handle.set_feature(batch, &[0x09, 0x86, button], Duration::from_millis(250)) {
        return false;
    }
    for delay in [Duration::from_millis(120), Duration::from_millis(20)] {
        if !batch.sleep(delay) {
            return false;
        }
        let _ = cmd_handle.get_feature(batch, 0x09, Duration::from_millis(150));
    }
    true
}

fn query_wraith(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    // 093A:522C is shared with passive-only Incott 8K Wireless Mouse; never write to Incott.
    if receiver.product_lower() == "incott 8k wireless mouse"
        || receiver
            .collections
            .iter()
            .any(|c| c.product_lower() == "incott 8k wireless mouse")
    {
        return None;
    }

    let colls: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| c.usage_page == 0xFF05 && c.feature_len >= 9 && c.supports_feature(0x09))
        .collect();
    if colls.is_empty() {
        return None;
    }

    let mut model = None;
    for col in colls.iter().rev() {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        if !handle.set_feature(batch, &[0x09, 0x8F], Duration::from_millis(250)) {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(450);
        while Instant::now() < deadline && batch.remaining().is_some() {
            if let Some(r) = handle.get_feature(batch, 0x09, Duration::from_millis(150))
                && let Some(res) = parse_wraith_model_reply(&r)
            {
                model = res;
                break;
            }
            if !batch.sleep(Duration::from_millis(20)) {
                return None;
            }
        }
        if model.is_some() {
            break;
        }
    }
    let model = model?;

    let mut readers: Vec<HidHandle> = receiver
        .collections
        .iter()
        .filter(|c| c.usage_page == 0xFF05 && c.input_len >= 2 && c.supports_input(0x09))
        .filter_map(Collection::open_read_only)
        .collect();
    if readers.is_empty() {
        return None;
    }
    for r in &mut readers {
        r.drain_inputs(batch, 4);
    }

    let mut cmd_handle = colls.last()?.open_read_write()?;
    if !batch.sleep(Duration::from_millis(150)) {
        return None;
    }

    for button in [0u8, 1, 2, 4, 3] {
        if !trigger_wraith_button(&mut cmd_handle, batch, button) {
            continue;
        }
        if let Some((level, charging)) =
            listen_wraith_readers(&mut readers, batch, Duration::from_millis(250))
        {
            return Some(vec![UsbReading::named(
                wraith_model_name(model),
                Kind::Mouse,
                level,
                Some(charging),
            )]);
        }
    }
    for _ in 0..2 {
        if !trigger_wraith_button(&mut cmd_handle, batch, 0) {
            break;
        }
        if let Some((level, charging)) =
            listen_wraith_readers(&mut readers, batch, Duration::from_millis(350))
        {
            return Some(vec![UsbReading::named(
                wraith_model_name(model),
                Kind::Mouse,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 33. BenQ ZOWIE (EC-CW & DW / U2)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ZowieTrendState {
    initialized: bool,
    charging: bool,
    peak: u32,
    trough: u32,
}

impl ZowieTrendState {
    fn update(&mut self, mv: u32) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.charging = mv >= 4250;
            self.peak = mv;
            self.trough = mv;
            return self.charging;
        }
        if self.charging {
            self.peak = self.peak.max(mv);
            if mv + 20 <= self.peak {
                self.charging = false;
                self.trough = mv;
            }
        } else {
            self.trough = self.trough.min(mv);
            if mv >= self.trough + 50 {
                self.charging = true;
                self.peak = mv;
            }
        }
        self.charging
    }
}

fn zowie_percent_for(mv: u32) -> u8 {
    const V: [u32; 6] = [4200, 4000, 3890, 3760, 3680, 3500];
    const P: [u32; 6] = [100, 75, 50, 25, 10, 0];
    if mv >= V[0] {
        return 100;
    }
    if mv <= V[V.len() - 1] {
        return 0;
    }
    for i in 0..V.len() - 1 {
        let (v1, p1) = (V[i], P[i]);
        let (v2, p2) = (V[i + 1], P[i + 1]);
        if (v2..=v1).contains(&mv) {
            let pct = f64::from(p2) + f64::from(mv - v2) * f64::from(p1 - p2) / f64::from(v1 - v2);
            return (pct.round() as i64).clamp(0, 100) as u8;
        }
    }
    0
}

// `r` is the 64-byte payload returned by `read_hidapi` (single unnumbered 0x00 report ID stripped).
// Returns Some(None) when mv == 0 (mouse not linked), None on unrelated/invalid frame.
fn parse_zowie_cw_hidapi(r: &[u8]) -> Option<Option<(u8, u32)>> {
    if r.len() != 64 || r[2] > 100 {
        return None;
    }
    let mv = u32::from(u16::from_le_bytes([r[0], r[1]]));
    if mv == 0 {
        return (r[2] == 0).then_some(None);
    }
    if !(3000..=4500).contains(&mv) {
        return None;
    }
    let pct = if (1..=100).contains(&r[2]) {
        r[2]
    } else {
        zowie_percent_for(mv)
    };
    Some(Some((pct, mv)))
}

fn parse_zowie_dw_reply(r: &[u8]) -> Option<Option<(u8, u32)>> {
    if r.len() != 16 || r[0] != 0x09 || r[1] == 0xE6 || r[3..5] != [0, 0xC8] {
        return None;
    }
    let mv = (u32::from(r[1]) * 256 + u32::from(r[2])) * 10;
    if mv == 0 {
        return Some(None);
    }
    (3000..=4500)
        .contains(&mv)
        .then(|| Some((zowie_percent_for(mv), mv)))
}

fn query_zowie(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if matches!(receiver.pid, 0x8005 | 0x8006) {
        let col = vendor_collection(receiver, 0x00FF, 1)?;
        if col.interface != Some(1)
            || !reports::full(col, HidP_Input, 0, 65, true)
            || !reports::full(col, HidP_Output, 0, 65, true)
        {
            return None;
        }
        // 无编号报告只去掉一个 ID 槽，电压低字节本身也可能是 0。直连不等于正在充电。
        let (level, estimated) = col.open_read_write()?.write_read_until(
            batch,
            &[0, 0xA5, 3],
            Duration::from_secs(1),
            |raw| {
                let payload = raw.strip_prefix(&[0])?;
                Some(parse_zowie_cw_hidapi(payload)?.map(|(level, _)| (level, payload[2] == 0)))
            },
        )??;
        return Some(vec![
            UsbReading::named("ZOWIE EC-CW", Kind::Mouse, level, None).with_approximate(estimated),
        ]);
    }

    // DW (0x800A) and U2 (0x8008) dual-collection exchange
    let cmd = vendor_collection(receiver, 0xFF03, 0)?;
    let rep = vendor_collection(receiver, 0xFF04, 0)?;
    if !reports::full(cmd, HidP_Output, 8, 16, false)
        || !reports::full(rep, HidP_Input, 9, 16, false)
    {
        return None;
    }
    let mut in_dev = rep.open_read_only()?;
    let mut out_dev = cmd.open_read_write()?;
    in_dev.drain_inputs(batch, 4);

    if !out_dev.write(batch, &[0x08, 0xB4, 0x15], Duration::from_millis(300)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(1000);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        let Some(r) = in_dev.read_hidapi(batch, 16, rem.min(Duration::from_millis(250))) else {
            break;
        };
        if let Some(parsed) = parse_zowie_dw_reply(&r) {
            let (level, mv) = parsed?;
            let state_key = format!("{}#zowie_trend", receiver.instance);
            let charging = activity.state_mut::<ZowieTrendState>(&state_key).update(mv);
            let mut reading = UsbReading::single(level, Some(charging))
                .with_kind(Kind::Mouse)
                .with_approximate(true);
            if receiver.pid == 0x8008 {
                reading = reading.with_name("ZOWIE U2");
            } else if receiver.catalog_name.is_none() {
                let prod = receiver
                    .usb_product
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("ZOWIE DW mouse");
                reading = reading.with_name(prod);
            }
            return Some(vec![reading]);
        }
    }
    None
}

// ===========================================================================
// Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_vid_covers_all_global_misc_vendors() {
        for vid in [
            0x0461, 0x046A, 0x047F, 0x04A5, 0x054C, 0x0738, 0x093A, 0x0B0E, 0x0DB0, 0x0ECB, 0x10F5,
            0x14A5, 0x1915, 0x1956, 0x1E71, 0x2516, 0x258A, 0x25A7, 0x28DE, 0x3057, 0x3329, 0x3367,
            0x33E4, 0x342D, 0x3434, 0x34F0, 0x361D, 0x36A7, 0x36B0, 0x36BC, 0x3710, 0x373E, 0x37B0,
            0x413C,
        ] {
            assert!(supports_vid(vid), "missing VID {vid:04X}");
        }
        assert!(!supports_vid(0x0000));
        assert!(!supports_vid(0xFFFF));
    }

    #[test]
    fn bloody_keeps_cache_and_direct_status_separate() {
        assert_eq!(bloody_level(&[6, 0x56, 1, 0], false), Some(1));
        assert_eq!(bloody_level(&[6, 0x56, 0], false), None);
        assert_eq!(bloody_level(&[6, 0x56, 83], true), None);
        assert_eq!(bloody_level(&[0x8B, 71], true), Some(71));
        for bad in [0, 1, 101, 255] {
            assert_eq!(bloody_level(&[0x8B, bad], true), None);
        }
        assert_eq!(bloody_level(&[0x8B, 72], false), None);
        assert_eq!(bloody_level(&[6, 0x56], false), None);
    }

    #[test]
    fn ff1c_requires_the_correct_reply_and_ignores_echoes() {
        let mut r = [0; 64];
        r[..5].copy_from_slice(&MX2_QUERY);
        assert_eq!(parse_cherry_mx2(&r), None);
        r[8..10].copy_from_slice(&[34, 1]);
        assert_eq!(parse_cherry_mx2(&r), Some((34, true)));
        r[9] = 2;
        assert_eq!(parse_cherry_mx2(&r), None);
        r[9] = 0;
        r[7] = 1;
        assert_eq!(parse_cherry_mx2(&r), None);
        r[..10].fill(0);
        r[0] = 4;
        r[3] = 0x1A;
        assert_eq!(parse_wlmouse_4k(&r), None);
        r[8] = 29;
        assert_eq!(parse_wlmouse_4k(&r), Some(29));
        assert_eq!(parse_cherry_mx2(&r), None);
        assert_eq!(parse_wlmouse_4k(&r[..63]), None);
        r[3] = 0;
        assert_eq!(parse_wlmouse_4k(&r), None);
        assert_eq!(wlmouse_known_name(0xA888), None);
        assert!(wlmouse_known_name(0xA881).is_some());
        assert_eq!(wlmouse_known_name(0xA862), None);
        assert_eq!(parse_wlmouse_heartbeat(&[3, 0, 0, 1]), None);
    }

    #[test]
    fn mw5500_and_keychron_validate_id_slot_link_and_level() {
        let mut raw = [0; 11];
        raw[8] = 99;
        raw[9] = 0x80 | 43;
        assert_eq!(parse_mw5500(&raw, 11), Some((43, true)));
        assert_eq!(parse_mw5500(&raw, 12), None);
        raw[0] = 1;
        assert_eq!(parse_mw5500(&raw, 11), None);
        let mut b4 = [0; 64];
        b4[..2].copy_from_slice(&[0xB4, 6]);
        for bad in [0, 0x80, 101, 255] {
            b4[20] = bad;
            assert_eq!(parse_keychron_level(&b4), None);
        }
        let mut b6 = [0xB6, 0xE2, 2, 1, 0, 42];
        assert_eq!(parse_keychron_level(&b6), Some((42, false)));
        b6[3] = 0;
        assert_eq!(parse_keychron_level(&b6), None);
        b6[3..].copy_from_slice(&[1, 1, 0]);
        assert_eq!(parse_keychron_level(&b6), None);
    }

    #[test]
    fn feature_mice_use_only_listed_runtime_ids_and_awake_replies() {
        assert_eq!(lamzu_model(0x373E, 0x001C), Some("LAMZU Maya X"));
        assert_eq!(lamzu_model(0x37B0, 0x0015), Some("LAMZU Maya"));
        assert_eq!(lamzu_model(0x373E, 0x0033), None);
        for pid in [2, 4, 8, 10, 0xFFFF] {
            assert_eq!(lamzu_model(0x37B0, pid), None);
        }
        assert_eq!(
            gwolves_model(0x3917).unwrap().1,
            GWolvesProto::Old { wired: false }
        );
        assert_eq!(
            gwolves_model(0x3908).unwrap().1,
            GWolvesProto::Old { wired: true }
        );
        assert_eq!(gwolves_model(0x4219).unwrap().1, GWolvesProto::New);
        assert_eq!(gwolves_model(0x421A), None);
        assert_eq!(make_gwolves_old_request(true)[4], 0);
        assert_eq!(parse_gwolves_old(&[0xA1, 2, 0x8F, 1, 1, 0]), None);
        let mut r = [0; 65];
        r[1] = 0xA1;
        r[4] = 2;
        r[6..9].copy_from_slice(&[0x83, 1, 37]);
        assert_eq!(parse_lunafury(&r), Some((37, true)));
        assert_eq!(parse_lunafury(&r[1..]), Some((37, true)));
        assert_eq!(parse_lunafury(&r[..64]), None);
        r[1] = 0xA2;
        assert_eq!(parse_lunafury(&r), None);
        r[1] = 0xA1;
        r[8] = 0;
        assert_eq!(parse_lunafury(&r), None);
        r[3] = 2;
        assert_eq!(parse_report_83(&r), None);
    }

    #[test]
    fn inzone_checks_rf_before_reading_levels_and_rejects_echoes() {
        let mut reply = [0; 65];
        reply[1..3].copy_from_slice(&[0xA0, 4]);
        assert_eq!(inzone_mouse_value(&reply, 4), None);
        reply[4] = 1;
        assert_eq!(inzone_mouse_value(&reply, 4), Some(0));
        assert_eq!(inzone_mouse_value(&reply, 9), None);
        assert_eq!(inzone_mouse_value(&reply[..64], 4), None);
        reply[4] = 61;
        assert_eq!(inzone_mouse_value(&reply, 4), None);
        let mut requests = Vec::new();
        assert_eq!(
            inzone_mouse_power(true, |idx| {
                requests.push(idx);
                Some(0xDD)
            }),
            None
        );
        assert_eq!(requests, [3]);
        let mut values = [0xCC, 2, 1].into_iter();
        assert_eq!(
            inzone_mouse_power(true, |_| values.next()),
            Some((70, Some(true)))
        );
        for (index, level) in [10, 40, 70, 100].into_iter().enumerate() {
            assert_eq!(
                inzone_mouse_power(false, |idx| match idx {
                    4 => Some(index as u8),
                    9 => None,
                    _ => panic!(),
                }),
                Some((level, None))
            );
        }
        assert_eq!(inzone_mouse_power(false, |_| Some(4)), None);
    }

    #[test]
    fn vaxee_zowie_nzxt_ignore_invalid_levels_and_acks() {
        for bad in [0, 21, 255] {
            assert_eq!(
                parse_vaxee_value(&[0x0E, 0xA5, 0x0B, 1, 1, bad], VAXEE_CMD_BATTERY),
                None
            );
        }
        assert_eq!(
            parse_vaxee_value(&[0x0E, 0xA5, 0x10, 1, 1, 2], VAXEE_CMD_CHARGING),
            None
        );
        let mut cw = [0; 64];
        assert_eq!(parse_zowie_cw_hidapi(&cw), Some(None));
        cw[..2].copy_from_slice(&4000u16.to_le_bytes());
        assert_eq!(parse_zowie_cw_hidapi(&cw), Some(Some((75, 4000))));
        cw[2] = 255;
        assert_eq!(parse_zowie_cw_hidapi(&cw), None);
        assert_eq!(parse_zowie_cw_hidapi(&cw[..3]), None);
        let mut dw = [0; 16];
        dw[..5].copy_from_slice(&[9, 0xFF, 0xFF, 0, 0xC8]);
        assert_eq!(parse_zowie_dw_reply(&dw), None);
        let mut nzxt = [0; 64];
        nzxt[..2].copy_from_slice(&[0x4E, 0xE5]);
        assert_eq!(parse_nzxt_telemetry(&nzxt), None);
        nzxt[1..3].copy_from_slice(&[2, 0x97]);
        assert_eq!(parse_nzxt_telemetry(&nzxt), None);
        nzxt[8..10].copy_from_slice(&4201u16.to_be_bytes());
        nzxt[17] = 59;
        nzxt[22] = 1;
        assert_eq!(parse_nzxt_telemetry(&nzxt), Some((59, 4201, true)));
    }

    #[test]
    fn alienware_aw610m_and_pro_kb_parse_captured_frames() {
        // Real hardware captures from aw610m.rs
        let battery = [0, 0xC0, 0x0A, 4, 0, 1, 0x46, 0, 0, 0xE2, 2, 0x42];
        let charging = [0, 0xC0, 0x0A, 4, 0, 1, 0x46, 1, 0, 0xEC, 2, 0x42];
        assert_eq!(parse_aw610m_reply(&battery), Some((66, Some(false))));
        assert_eq!(parse_aw610m_reply(&charging[1..]), Some((66, Some(true))));
        assert_eq!(parse_aw610m_reply(&[0, 0xC0, 0x0A, 3, 0, 1, 0xFA, 3]), None);

        let mut frame = [0, 0xC0, 0x0A, 4, 0, 1, 0x46, 0, 0, 0xF1, 2, 100];
        assert_eq!(parse_aw610m_reply(&frame), Some((100, Some(false))));
        assert_eq!(parse_aw610m_reply(&frame[..11]), None);
        for invalid in [0u8, 101, 0xFF] {
            frame[11] = invalid;
            assert_eq!(parse_aw610m_reply(&frame), None);
        }

        // Alienware Pro Wireless Gaming Keyboard (#287 capture: 37%, state 0x04 charging)
        let req = make_alienware_pro_kb_request();
        assert_eq!(&req[..4], &[0x00, 0x0E, 0xA1, 0x00]);
        assert_eq!(
            parse_alienware_pro_kb_reply(&[0x00, 0x0E, 0xA1, 0x25, 0x04]),
            Some((37, true))
        );
        assert_eq!(
            parse_alienware_pro_kb_reply(&[0x0E, 0xA1, 0x25, 0x00]),
            Some((37, false))
        );
        assert_eq!(parse_alienware_pro_kb_reply(&req), None);
    }

    #[test]
    fn report_83_arbiter_glorious_gwolves_and_wlmouse_vectors() {
        // Real Beast X Max 8K & cable captures (feature_mice.rs & wlmouse.py)
        let beast_x_max = [0, 0xA1, 0, 2, 2, 0, 0x83, 0, 0x1A, 0, 0, 0];
        let beast_cable = [0, 0xA1, 0, 2, 2, 0, 0x83, 1, 0x60, 0, 0, 0];
        assert_eq!(parse_report_83(&beast_x_max), Some((26, false)));
        assert_eq!(parse_report_83(&beast_cable), Some((96, true)));
        assert_eq!(parse_report_83(&beast_cable[1..]), Some((96, true)));
        assert_eq!(parse_report_83(&REPORT_83_QUERY), None);
        assert_eq!(parse_report_83(&[0, 0xA4, 0, 2, 2, 0, 0x83, 0, 50]), None);

        // Arbiter asleep vs battery
        assert_eq!(
            parse_arbiter_reply(&[0, 0xA0, 0, 2, 2, 0, 0x83, 0, 0]),
            Some(ArbiterReply::Asleep)
        );
        assert_eq!(
            parse_arbiter_reply(&beast_cable),
            Some(ArbiterReply::Battery(96, true))
        );
        assert_eq!(
            parse_arbiter_reply(&[0, 0xA1, 0, 2, 2, 0, 0x83, 0, 0]),
            None
        );

        // Glorious requires strict 0xA1 awake status
        assert_eq!(parse_glorious_reply(&beast_x_max), Some((26, false)));
        assert_eq!(
            parse_glorious_reply(&[0, 0xA2, 0, 2, 2, 0, 0x83, 0, 26]),
            None
        );

        // G-Wolves OLD 0x8F protocol
        let old_req = make_gwolves_old_request(false);
        assert_eq!(&old_req[..5], &[0x00, 0x00, 0x02, 0x8F, 0x01]);
        assert_eq!(
            parse_gwolves_old(&[0x00, 0xA1, 0x02, 0x8F, 0x00, 0x01, 75]),
            Some((75, true))
        );
        assert_eq!(
            parse_gwolves_old(&[0xA1, 0x02, 0x8F, 0x00, 0x00, 80]),
            Some((80, false))
        );

        // WLmouse passive heartbeat
        assert_eq!(
            parse_wlmouse_heartbeat(&[0x03, 0x00, 85, 0x01]),
            Some((85, true))
        );
        assert_eq!(
            parse_wlmouse_heartbeat(&[0x00, 0x03, 0x00, 42, 0x00]),
            Some((42, false))
        );
    }

    #[test]
    fn endgame_xm2we_verifies_checksum_link_and_charging() {
        const ON_BATTERY: [u8; 17] = [0x09, 0x04, 0, 0, 0, 2, 90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xEC];
        const CHARGING: [u8; 17] = [0x09, 0x04, 0, 0, 0, 2, 90, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xEB];
        const ONLINE: [u8; 17] = [0x09, 0x03, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x47];
        const OFFLINE: [u8; 17] = [0x09, 0x03, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x48];

        assert_eq!(
            xm2we_request(Xm2weStatus::Battery),
            [8, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x49]
        );
        assert_eq!(
            xm2we_request(Xm2weStatus::Link),
            [8, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x4A]
        );
        assert_eq!(
            resolve_xm2we_battery(|s| match s {
                Xm2weStatus::Battery => parse_xm2we_reply(&ON_BATTERY, s),
                Xm2weStatus::Link => parse_xm2we_reply(&ONLINE, s),
            }),
            Some((90, Some(false)))
        );
        assert_eq!(
            resolve_xm2we_battery(|s| match s {
                Xm2weStatus::Battery => parse_xm2we_reply(&ON_BATTERY, s),
                Xm2weStatus::Link => parse_xm2we_reply(&OFFLINE, s),
            }),
            None
        );
        assert_eq!(
            resolve_xm2we_battery(|s| match s {
                Xm2weStatus::Battery => parse_xm2we_reply(&CHARGING, s),
                Xm2weStatus::Link => panic!("link must not be queried while charging"),
            }),
            Some((90, Some(true)))
        );
        let mut corrupt = ON_BATTERY;
        corrupt[16] ^= 1;
        assert_eq!(parse_xm2we_reply(&corrupt, Xm2weStatus::Battery), None);
    }

    #[test]
    fn sony_pulse_explore_vectors() {
        // SonyPulseExploreProvider exact test vectors from test_feedback_receivers.py
        let mut frame = [0u8; 64];
        frame[0..3].copy_from_slice(&[0xB0, 0x50, 0x01]);
        frame[29] = 0x11;
        frame[39] = 0x01;
        frame[55] = 0xE6; // left = 6 -> 40%, right = 14 -> 93%

        frame[56] = 0x30;
        let (lvl, parts) = parse_sony_pulse_explore(&frame).unwrap();
        assert_eq!(lvl, 40);
        assert_eq!(parts.left.unwrap().battery, 40);
        assert_eq!(parts.right.unwrap().battery, 93);

        frame[56] = 0x10;
        let (lvl, parts) = parse_sony_pulse_explore(&frame).unwrap();
        assert_eq!(lvl, 40);
        assert!(parts.left.is_some() && parts.right.is_none());

        frame[56] = 0x20;
        let (lvl, parts) = parse_sony_pulse_explore(&frame).unwrap();
        assert_eq!(lvl, 93);
        assert!(parts.left.is_none() && parts.right.is_some());

        frame[56] = 0x00;
        assert_eq!(parse_sony_pulse_explore(&frame), None);

        frame[56] = 0x30;
        for (idx, bad) in [(0, 0x82), (29, 0x10), (30, 0x01), (39, 0x00)] {
            let mut wrong = frame;
            wrong[idx] = bad;
            assert_eq!(parse_sony_pulse_explore(&wrong), None);
        }
    }

    #[test]
    fn pulsar_sonix_and_irocks_vectors() {
        // Pulsar Sonix X2 V3 Mini
        let sonix_req = make_pulsar_sonix_request();
        assert_eq!((sonix_req[63], sonix_req[64]), (0x8A, 0x00));
        assert_eq!(parse_pulsar_sonix_power(&sonix_req), None);
        let mut sonix_rep = sonix_req;
        sonix_rep[7] = 73;
        assert_eq!(parse_pulsar_sonix_power(&sonix_rep), Some(73));

        // iRocks M31R 0x09 header support
        let irocks_online = [0x09, 0x03, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x47];
        let irocks_power = [0x09, 0x04, 0, 0, 0, 2, 75, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFB];
        assert_eq!(parse_irocks_online(&irocks_online), Some(true));
        assert_eq!(parse_irocks_power(&irocks_power), Some((75, false)));
    }

    #[test]
    fn audio_headsets_audeze_skullcandy_turtlebeach_jabra_jbl_plantronics() {
        // Audeze rolling buffer & linked check
        assert!(audeze_no_headset_linked(
            Some("Audeze Maxwell XBOX Dongle"),
            []
        ));
        assert!(!audeze_no_headset_linked(Some("Audeze Maxwell HID"), []));
        let f1 = vec![
            0x07, 0x00, 0xD6, 0x0C, 0x00, 0x00, 0xFF, 0xD6, 0x0C, 0x00, 0x00, 86,
        ];
        let f2 = vec![0x07, 0x00, 0xD6, 0x0C, 0x00, 0x00, 85];
        assert_eq!(find_audeze_level(&f1), Some(86));
        assert_eq!(newest_audeze_level(&[f1, f2]), Some(85));

        // Skullcandy RACE ack + 0x5D battery indication in same report (#104: 70%)
        let mut race = vec![0x07, 16, 0x80];
        race.extend_from_slice(&[0x05, 0x5B, 0x03, 0x00, 0xD6, 0x0C, 0x00]);
        race.extend_from_slice(&[0x05, 0x5D, 0x05, 0x00, 0xD6, 0x0C, 0x00, 0x00, 0x46]);
        race.resize(62, 0);
        assert_eq!(skullcandy_battery_percent(&race), Some(70));

        // Turtle Beach multi-report JSON GSI reassembly + CoAP frames
        let enable = tb_race_report(0x9942, &[]);
        assert_eq!(
            &enable[..9],
            &[0x06, 0x06, 0x00, 0x05, 0x5A, 0x02, 0x00, 0x42, 0x99]
        );
        let coap = tb_race_report(0x9902, &tb_coap_get_gsi());
        assert_eq!(
            &coap[..17],
            &[
                0x06, 0x0E, 0x00, 0x05, 0x5A, 0x0A, 0x00, 0x02, 0x99, 0x40, 0x01, 0x00, 0x01, 0xB3,
                b'G', b'S', b'I'
            ]
        );
        let json_stream = br#"noise{"OR":"GSI","KVP":{"200":"1","220":"My Headset","240":"86","250":"1"}}tail{"UP":"GSI","KVP":{"240":"84"}}"#;
        let mut p1 = vec![0x07, 40, 0x00];
        p1.extend_from_slice(&json_stream[..40]);
        let mut p2 = vec![0x07, (json_stream.len() - 40) as u8, 0x00];
        p2.extend_from_slice(&json_stream[40..]);
        let stripped = tb_strip_frames(&[p1, p2]);
        assert_eq!(
            tb_extract_gsi_status(&stripped),
            (Some(84), Some("My Headset".to_owned()), Some(true))
        );

        // Jabra Link 380 GNP (#21% captured `04 15` & UTF-8 name)
        assert_eq!(parse_jabra_battery(&[0x04, 0x15]), Some((21, false)));
        assert_eq!(parse_jabra_battery(&[0x01, 0x40]), Some((64, true)));
        let mut name_pkt = vec![0x05, 0x00, 0x04, 0x20, 0xC0 | 22, 0x02, 0x00, 15];
        name_pkt.extend_from_slice(b"Jabra Evolve2 6");
        name_pkt.resize(64, 0);
        let payload = jabra_reply_payload(&name_pkt, 0x20, 0x02, 0x00).unwrap();
        assert_eq!(
            parse_jabra_name(payload).as_deref(),
            Some("Jabra Evolve2 6")
        );

        // JBL 910, HIDV3, Quantum 350

        let jbl_v3 = [
            0x86,
            0x00,
            0xDD,
            0x01,
            0x00,
            0x01,
            0,
            0,
            0,
            0,
            0x00,
            0x0D,
            0x00,
            0x01,
            0x00,
            0x80 | 68,
        ];
        assert_eq!(parse_jbl_hidv3_reply(&jbl_v3), Some((68, true)));
        assert_eq!(parse_jbl_quantum350_feature(&[0x68, 1], 0x68), Some(1));
        assert_eq!(parse_jbl_quantum350_feature(&[0x49, 85], 0x49), Some(85));

        // Plantronics BT600 (7 / (11 - 1) = 70%)
        let mut poly = [0u8; 64];
        poly[0..4].copy_from_slice(&[0x07, 0x01, 0x01, 0x10]);
        poly[5] = 0x02;
        poly[8..14].copy_from_slice(&[0x03, 0x0A, 0x1A, 7, 11, 1]);
        assert_eq!(parse_plantronics_battery(&poly), Some((70, true)));
    }

    #[test]
    fn remaining_mice_keyboards_and_gamepads_vectors() {
        // CHERRY MX 3.0S
        let cherry_q = build_cherry_query();
        assert_eq!((cherry_q[1], cherry_q[2]), (0x72, 0x00));
        assert_eq!(parse_cherry_reply(&cherry_q), None);
        let mut cherry_r = [0u8; 64];
        cherry_r[0] = 0x04;
        cherry_r[3] = 0x1A;
        cherry_r[8] = 91;
        cherry_r[9] = 1;
        assert_eq!(parse_cherry_reply(&cherry_r), Some((91, true)));

        // Cooler Master MM712 (0x50)
        let mut cm = [0u8; 16];
        cm[0..3].copy_from_slice(&[0x47, 0x81, 0x50]);
        cm[10] = 64;
        cm[11] = 1;
        assert_eq!(parse_coolermaster_reply(&cm), Some((64, true, 0x50)));
        assert_eq!(coolermaster_model_name(0x50), "Cooler Master MM712");

        // Areson & Fantech
        let mut areson = [0u8; 17];
        areson[0] = 0x09;
        areson[1] = 0x04;
        areson[6] = 8;
        areson[7] = 1;
        areson[16] = compx_checksum(&areson[..16]);
        assert_eq!(parse_areson_reply(&areson), Some((80, true)));
        assert_eq!(parse_fantech_reply(&areson, true), Some((80, true, true)));

        // Finalmouse ULX frame & XPanel voltage curve
        let fm_req = finalmouse_request(36, &[]);
        assert_eq!(&fm_req[..4], &[0x04, 0x02, 0x80 | 36, 0x00]);
        assert_eq!(
            parse_finalmouse_frame(&[0x05, 0x03, 0x80 | 36, 0x01, 0x01]),
            Some((36, &[0x01][..]))
        );
        assert_eq!(finalmouse_volts_to_percent(3880), Some(50));
        assert_eq!(finalmouse_volts_to_percent(4380), Some(100));
        assert_eq!(finalmouse_volts_to_percent(0), None);

        // Fractal Scape
        let mut frac = [0u8; 24];
        frac[0..3].copy_from_slice(&[0x02, 0xF1, 0x21]);
        frac[15] = 77;
        frac[23] = 1;
        assert!(parse_fractal_state(&frac, 0xF1).is_some());

        // Keychron B4 06
        let mut kc = [0u8; 64];
        kc[0] = 0xB4;
        kc[1] = 0x06;
        kc[20] = 0x80 | 63;
        assert_eq!(parse_keychron_level(&kc), Some((63, true)));

        // MSI query, GM41 passive, and VERSA/STRIKE PRO
        let mut msi_q = [0u8; 16];
        msi_q[0] = 0x0F;
        msi_q[1] = 0x20;
        msi_q[14] = 0x80 | 55;
        assert_eq!(parse_msi_query(&msi_q), Some((55, true)));
        assert_eq!(
            parse_msi_passive(&[0xA0, 100, 0x07, 0x00]),
            Some((69, false))
        );
        let mut msi_pro = [0u8; 64];
        msi_pro[6] = 0x05;
        msi_pro[8] = 82;
        msi_pro[9] = 0x01;
        assert_eq!(parse_msi_pro_reply(&msi_pro), Some((82, true)));

        // Ninjutso Sora V3 & Sprime PM1
        assert_eq!(
            parse_sora_v3_value(&[0x06, 0x12, 0, 0, 1, 0, 1, 0, 94], 0x12),
            Some(94)
        );
        let mut sprime = [0u8; 32];
        sprime[0] = 0x05;
        sprime[1] = 0x15;
        sprime[9] = 0; // 0 means 100%
        sprime[10] = 1;
        sprime[11] = 1; // fully charged on Sprime
        sprime[12] = 1; // online
        assert_eq!(parse_sprime_reply(&sprime), Some((100, false)));
        sprime[12] = 0;
        assert_eq!(parse_sprime_reply(&sprime), None);

        // NZXT Lift Elite real capture (#148: 77%, 4093 mV, wireless)
        let mut nzxt = [0u8; 32];
        nzxt[..20].copy_from_slice(&[
            0x4E, 0x02, 0x97, 0x00, 0x01, 0x40, 0x01, 0x86, 0x0F, 0xFD, 0xFF, 0x40, 0x01, 0xF6,
            0x00, 0x43, 0x00, 0x4D, 0x00, 0x64,
        ]);
        assert_eq!(parse_nzxt_telemetry(&nzxt), Some((77, 4093, false)));

        // Red Square Alumix TKL & URX Core75
        assert_eq!(
            parse_redsquare_reply(&[0x07, 0x05, 0xA1, 0x01, 0x0A, 0x07, 0x8B, 5, 10, 88]),
            Some(88)
        );
        assert!(is_urx_core75_product("  URX   Core75 Wireless "));
        assert!(!is_urx_core75_product("URX EVO75 Wireless"));
        let mut urx = [0u8; 32];
        urx[..4].copy_from_slice(&[0x08, 0x00, 0x07, 0x4C]);
        assert_eq!(parse_urx_reply(&urx), Some(76));
        assert_eq!(parse_urx_reply(&make_urx_request()), None);

        // VAXEE
        let vaxee_rep = [VAXEE_REPORT, 0xA5, VAXEE_CMD_BATTERY, 1, 1, 17];
        assert_eq!(parse_vaxee_value(&vaxee_rep, VAXEE_CMD_BATTERY), Some(17));
        assert_eq!(parse_vaxee_value(&vaxee_rep, VAXEE_CMD_CHARGING), None);

        // Steam Controller Puck TritonBatteryStatus (0x43, 15 bytes)
        let mut steam = [0u8; 15];
        steam[0] = 0x43;
        steam[1] = 1;
        steam[2] = 62;
        assert_eq!(parse_steam_battery(&steam), Some((62, false)));
        steam[1] = 4;
        assert_eq!(parse_steam_battery(&steam), Some((62, true)));
        steam[1] = 3;
        assert_eq!(parse_steam_battery(&steam), None);

        // Wraith W1 / Freestyle
        assert_eq!(
            parse_wraith_model_reply(&[0x09, 0x8F, 0x00, 20]),
            Some(Some(20))
        );
        assert_eq!(parse_wraith_status(&[0x09, 0x80 | 53]), Some((53, true)));

        // ZOWIE EC-CW (3840 mV = 0x0F00 low-byte-zero edge case) & DW / U2 trend
        let mut cw = [0u8; 64];
        cw[0..3].copy_from_slice(&[0x00, 0x0F, 44]);
        assert_eq!(parse_zowie_cw_hidapi(&cw), Some(Some((44, 3840))));
        let mut dw = [0; 16];
        dw[..5].copy_from_slice(&[0x09, 0x01, 0x90, 0x00, 0xC8]);
        assert_eq!(parse_zowie_dw_reply(&dw), Some(Some((75, 4000))));
        let mut trend = ZowieTrendState::default();
        assert!(!trend.update(3900));
        assert!(trend.update(3960)); // +60 mV >= +50 mV -> charging
        assert!(!trend.update(3935)); // -25 mV <= -20 mV -> discharging
    }
}
