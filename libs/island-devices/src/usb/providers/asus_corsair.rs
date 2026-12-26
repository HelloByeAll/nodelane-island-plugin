//! ASUS ROG / TUF (G-Helper `12 07`, ROG Omni Multi-Slot, SpeedNova Headsets, ROG Falchion,
//! Raikiri II Gamepad, Strix Go 2.4 / TUF H3 Feature Headsets) and Corsair (Slipstream Bragi
//! Multi-Subdevice Bus, Slipstream V2 SABRE v3 PRO, Void v2 / Virtuoso Max / HS80 Max,
//! HS80 RGB Wireless, and Legacy Void / HS70 `0xFFC5` Wireless Headsets) battery providers.

use std::time::{Duration, Instant};

use crate::{
    battery::Batch,
    model::{DeviceParts, Kind, PartBattery},
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{
            Collection, HidHandle, any_keyboard_key_pressed, process_running, strip_zero_report_id,
        },
    },
};

const ASUS_VID: u16 = 0x0B05;
const CORSAIR_VID: u16 = 0x1B1C;

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(vid, ASUS_VID | CORSAIR_VID)
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    match receiver.vid {
        ASUS_VID => query_asus(receiver, activity, batch),
        CORSAIR_VID => query_corsair(receiver, batch),
        _ => None,
    }
}

fn unique_collection(
    collections: &[Collection],
    mut predicate: impl FnMut(&Collection) -> bool,
) -> Option<&Collection> {
    let mut iter = collections.iter().filter(|c| predicate(c));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn finalize_multi_slot_readings(mut readings: Vec<UsbReading>) -> Option<Vec<UsbReading>> {
    match readings.len() {
        0 => None,
        1 => {
            readings[0].sub_key.clear();
            Some(readings)
        }
        _ => Some(readings),
    }
}

fn query_interrupt_battery<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    request: &[u8],
    drain_reports: usize,
    max_reports: usize,
    timeout: Duration,
    mut decode: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut drained_all = drain_reports > 0;
    for _ in 0..drain_reports {
        if handle.read_raw(batch, Duration::from_millis(12)).is_none() {
            drained_all = false;
            break;
        }
    }
    if drained_all {
        return None;
    }
    if !handle.write(batch, request, Duration::from_millis(300)) {
        return None;
    }
    let deadline = Instant::now() + timeout;
    for _ in 0..max_reports {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_raw(batch, remaining)?;
        // 休眠、错误或本次查询的无效回复均结束本轮，不能再从队列里捡旧电量。
        if reply.iter().all(|&b| b == 0)
            || reply.first() == request.first()
                && (reply.get(1..3) == Some(&[0xFF, 0xAA])
                    || reply.first() == Some(&0xCC) && reply.get(5..7) == Some(&[0xFF, 0xAA]))
        {
            return None;
        }
        if let Some(sample) = decode(&reply) {
            return Some(sample);
        }
        if reply.starts_with(request) {
            return None;
        }
    }
    None
}

// ===========================================================================
// Part 1: ASUS ROG / TUF (`0x0B05`)
// ===========================================================================

const ASUS_ECHO_12_07: (u8, u8) = (0x12, 0x07);
const ASUS_ERROR_FF_AA: (u8, u8) = (0xFF, 0xAA);
const ASUS_REQUEST_12_07: [u8; 3] = [0x00, 0x12, 0x07];
const ASUS_PACKET_LEN: usize = 65;

const OMNI_PID: u16 = 0x1ACE;
const OMNI_INTERFACE: u8 = 2;
const OMNI_PAGE_KEYBOARD: u16 = 0xFF00;
const OMNI_PAGE_MOUSE: u16 = 0xFF01;
const OMNI_PACKET_LEN: usize = 64;
const OMNI_PAIRS_REQUEST: [u8; 4] = [0x01, 0xA0, 0x00, 0x00];
const OMNI_MOUSE_REQUEST: [u8; 3] = [0x03, 0x12, 0x07];
const OMNI_KEYBOARD_REQUEST: [u8; 3] = [0x02, 0x12, 0x01];

const SPEEDNOVA_PID: u16 = 0x1AD0;
const GLADIUS_IV_PID: u16 = 0x1DBF;
const AZOTH_PID: u16 = 0x1A85;
const HARPE_II_CABLE_PID: u16 = 0x1C69;

const ROG_FALCHION_WIRELESS_PID: u16 = 0x193E;
const ROG_DELTA_II_PID: u16 = 0x1AFA;
const ROG_CETRA_SPEEDNOVA_PID: u16 = 0x1AD3;
const ROG_RAIKIRI_II_PID: u16 = 0x1C92;

const ROG_STRIX_GO_PID: u16 = 0x18D6;
const ROG_STRIX_GO_WIRED_PID: u16 = 0x18D7;
const TUF_H3_PID: u16 = 0x1963;

const ASUS_HEADSET_REPORT_ID: u8 = 0xFF;
const ASUS_HEADSET_PACKET_LEN: usize = 64;
const STRIX_GO_HEADER: u8 = 0x1B;
const STRIX_GO_REQUEST: [u8; 10] = [0xFF, 0x08, 0x00, 0xFD, 0x04, 0x12, 0xF1, 0x03, 0x52, 0x01];
const TUF_H3_HEADER: u8 = 0x12;
const TUF_H3_REQUEST: [u8; 9] = [0xFF, 0x07, 0x00, 0xFD, 0x04, 0x0C, 0xF1, 0x02, 0x01];

fn query_asus(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    match receiver.pid {
        ROG_FALCHION_WIRELESS_PID => query_rog_falchion_wireless(receiver, batch),
        ROG_DELTA_II_PID => query_rog_delta_ii(receiver, "ROG Delta II", batch),
        0x1D41 => query_rog_delta_ii(receiver, "ROG Delta II KJP", batch),
        0x1B82 | 0x1B84 => query_rog_delta_ii(receiver, "ROG Pelta", batch),
        ROG_CETRA_SPEEDNOVA_PID => query_rog_cetra_speednova(receiver, batch),
        ROG_RAIKIRI_II_PID => query_rog_raikiri_ii(receiver, batch),
        AZOTH_PID => query_azoth(receiver, batch),
        OMNI_PID | SPEEDNOVA_PID | GLADIUS_IV_PID => query_rog_omni(receiver, batch),
        HARPE_II_CABLE_PID => query_rog_harpe_ii_cable(receiver, batch),
        ROG_STRIX_GO_PID | ROG_STRIX_GO_WIRED_PID => query_rog_strix_go(receiver, batch),
        TUF_H3_PID => query_tuf_h3(receiver, activity, batch),
        pid => {
            let (name, steps_scale) = asus_known_mouse(pid)?;
            query_asus_12_07_mouse(receiver, name, steps_scale, batch)
        }
    }
}

/// Known ASUS ROG / TUF wireless mice using G-Helper `00 12 07` on `MI_00` vendor collection.
/// Returns `(model_name, steps_scale)` where `steps_scale == true` maps `0..=4` -> `0..=100%` (approx).
fn asus_known_mouse(pid: u16) -> Option<(&'static str, bool)> {
    match pid {
        0x1A72 | 0x1A70 => Some(("ROG Gladius III Aimpoint", false)),
        0x1B0C | 0x1B0A => Some(("ROG Gladius III Eva 2", false)),
        0x197F | 0x197D => Some(("ROG Gladius III Wireless", false)),
        0x1A1A | 0x1A18 => Some(("ROG Chakram X", false)),
        0x1A94 | 0x1A92 => Some(("ROG Harpe Ace Aim Lab Edition", false)),
        0x1A68 | 0x1A66 => Some(("ROG Keris Wireless Aimpoint", false)),
        0x1B16 => Some(("ROG Keris II Ace", false)),
        0x1C0C => Some(("ROG Keris II Origin", false)),
        0x1D4C => Some(("ROG Keris II Origin KJP", false)),
        0x1B63 => Some(("ROG Harpe Ace Mini", false)),
        0x1B67 => Some(("ROG Harpe Ace Extreme", false)),
        0x1979 | 0x1977 => Some(("ROG Spatha X", false)),
        0x19F4 => Some(("TUF Gaming M4 Wireless", false)),
        0x1A8D => Some(("TX Gaming Mouse", false)),
        0x1AF5 | 0x1AF3 => Some(("TX Gaming Mouse Mini", false)),
        0x1C5A => Some(("TX Gaming Mouse Mini Miku", false)),
        0x1C57 | 0x1C56 => Some(("TUF Gaming Mini Miku Edition", false)),
        // Older 0..=4 stepped models (* 25%).
        0x18E5 | 0x18E3 => Some(("ROG Chakram", true)),
        0x1960 | 0x195E => Some(("ROG Keris Wireless", true)),
        0x1A59 | 0x1A57 => Some(("ROG Keris EVA Edition", true)),
        0x1908 | 0x1906 => Some(("ROG Pugio II", true)),
        0x1949 | 0x1947 => Some(("ROG Strix Impact II Wireless", true)),
        _ => None,
    }
}

fn omni_mouse_name(pid: u16) -> Option<&'static str> {
    match pid {
        0x1B65 => Some("ROG Harpe Ace Mini"),
        0x1C0E => Some("ROG Keris II Origin"),
        0x1D4E => Some("ROG Keris II Origin KJP"),
        0x1A94 => Some("ROG Harpe Ace Aim Lab Edition"),
        0x1AD7 => Some("ROG Strix Impact III Wireless"),
        0x1A72 => Some("ROG Gladius III Aimpoint"),
        0x1A68 | 0x1A6A => Some("ROG Keris Wireless Aimpoint"),
        0x1B1A | 0x1B18 => Some("ROG Keris II Ace"),
        0x1B68 | 0x1B69 => Some("ROG Harpe Ace Extreme"),
        _ => None,
    }
}

/// Returns `(keyboard_name, battery_byte_index)` for keyboards paired to ROG Omni (`0B05:1ACE`).
fn omni_keyboard_info(pid: u16) -> Option<(&'static str, usize)> {
    match pid {
        AZOTH_PID => Some(("ROG Azoth", 6)),
        0x1B42 => Some(("ROG Azoth Extreme", 6)),
        0x1CF1 => Some(("ROG Azoth Extreme SE", 6)),
        0x1C25 => Some(("ROG Azoth X", 6)),
        0x1AB0 => Some(("ROG Strix Scope II 96 Wireless", 6)),
        0x1B7A => Some(("ROG Strix Scope II 96 RX Wireless", 6)),
        0x1B06 => Some(("ROG Falchion RX Low Profile", 11)),
        0x1CEA => Some(("ROG Strix Morph 96 Wireless", 6)),
        0x1E0C => Some(("ROG Strix Morph 96 X Wireless", 6)),
        0x1E5D => Some(("ROG Strix Morph 96 Wireless PBZ", 6)),
        0x1C12 | 0x1EC3 => Some(("ROG Azoth 96 HE", 6)),
        0x1DA0 => Some(("ROG Azoth II", 6)),
        0x1DA4 => Some(("ROG Azoth Extreme Edition 20", 6)),
        0x1C31 => Some(("ROG Falcata", 6)),
        0x1DF1 | 0x1E3D | 0x1E3E => Some(("ROG Falchion Ace 65 HE Wireless", 6)),
        0x1E05 | 0x1E41 | 0x1E42 => Some(("ROG Falchion Ace TKL HE Wireless", 6)),
        0x1D6A => Some(("ASUS TX75 Analog Gaming Keyboard", 6)),
        _ => None,
    }
}

fn asus_offset(r: &[u8], pair: (u8, u8)) -> Option<usize> {
    if r.len() >= 2 && (r[0], r[1]) == pair {
        Some(0)
    } else if r.len() >= 3 && r[0] == 0x00 && (r[1], r[2]) == pair {
        Some(1)
    } else {
        None
    }
}

fn has_asus_echo(r: &[u8]) -> bool {
    asus_offset(r, ASUS_ECHO_12_07).is_some()
}

fn is_asus_error(r: &[u8]) -> bool {
    asus_offset(r, ASUS_ERROR_FF_AA).is_some()
}

/// Parses an ASUS `12 07` battery reply -> `(percent, charging, approximate)`.
fn parse_asus_12_07(r: &[u8], steps_scale: bool) -> Option<(u8, bool, bool)> {
    let m = asus_offset(r, ASUS_ECHO_12_07)?;
    if r.len() <= m + 9 {
        return None;
    }
    let raw = r[m + 4];
    let charging = r[m + 9] != 0;
    if raw == 0 && !charging {
        return None; // Standby, not an empty battery.
    }
    if steps_scale {
        if raw > 4 {
            return None;
        }
        Some((raw * 25, charging, true))
    } else {
        if raw > 100 {
            return None;
        }
        Some((raw, charging, false))
    }
}

fn parse_omni_pairs(r: &[u8]) -> Vec<u16> {
    if r.len() != OMNI_PACKET_LEN || !r.starts_with(&OMNI_PAIRS_REQUEST[..2]) {
        return Vec::new();
    }
    // 键盘电量偏移取决于型号。只接受零结尾、至多一鼠一键的已知配对表。
    let mut pids = Vec::with_capacity(2);
    for &[low, high, _, _] in r[5..].as_chunks::<4>().0 {
        let pid = u16::from_le_bytes([low, high]);
        if pid == 0 {
            return pids;
        }
        let keyboard = omni_keyboard_info(pid).is_some();
        let mouse = omni_mouse_name(pid).is_some()
            || matches!(
                pid,
                0x1C6B
                    | 0x1D7C
                    | GLADIUS_IV_PID
                    | 0x1DC2
                    | 0x1DE0
                    | 0x1E32
                    | 0x1E4B
                    | 0x1E4F
                    | 0x1E52
            );
        if (!mouse && !keyboard)
            || pids
                .iter()
                .any(|&other| omni_keyboard_info(other).is_some() == keyboard)
        {
            return Vec::new();
        }
        pids.push(pid);
    }
    Vec::new()
}

fn parse_omni_mouse(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() != OMNI_PACKET_LEN || !r.starts_with(&OMNI_MOUSE_REQUEST) {
        return None;
    }
    (1..=100).contains(&r[5]).then_some((r[5], r[10] != 0))
}

fn parse_omni_keyboard(r: &[u8], pid: u16) -> Option<(u8, Option<bool>)> {
    let (_, battery_byte) = omni_keyboard_info(pid)?;
    // Win32 的未编号报告带前导 00，原版 Azoth 余下字段与 OMNI 的 02 报告对齐。
    if !(r.len() == OMNI_PACKET_LEN && r.starts_with(&OMNI_KEYBOARD_REQUEST)
        || pid == AZOTH_PID && r.len() == ASUS_PACKET_LEN && r.starts_with(&[0, 0x12, 1]))
    {
        return None;
    }
    let level = r[battery_byte];
    if !(1..=100).contains(&level) {
        return None;
    }
    // 仅这两款确认了充电字段，其他键盘只报电量。
    let charging = match (pid, r[9]) {
        (AZOTH_PID | 0x1B06, flag @ 0..=1) => Some(flag == 1),
        (AZOTH_PID | 0x1B06, _) => return None,
        _ => None,
    };
    Some((level, charging))
}

fn asus_ask(
    col: &Collection,
    batch: &Batch,
    request: &[u8],
    max_len: usize,
    mut wanted: impl FnMut(&[u8]) -> bool,
) -> Option<Vec<u8>> {
    if col.input_len == 0 || col.output_len < request.len() {
        return None;
    }
    let rid = request.first().copied().unwrap_or(0);
    let mut handle = col.open_read_write()?;
    handle.drain_inputs(batch, 16);
    for _ in 0..3 {
        if !handle.write(batch, request, Duration::from_millis(300)) {
            return None;
        }
        for _ in 0..8 {
            let Some(r) = handle.read_hidapi(batch, max_len, Duration::from_millis(300)) else {
                break;
            };
            if r.is_empty() {
                break;
            }
            let body = if rid != 0 && r.first() == Some(&rid) {
                &r[1..]
            } else {
                r.as_slice()
            };
            if is_asus_error(body) {
                return None;
            }
            if strip_zero_report_id(body).iter().all(|&b| b == 0) {
                return None;
            }
            if wanted(&r) {
                return Some(r);
            }
        }
    }
    None
}

fn query_asus_12_07_mouse(
    receiver: &UsbReceiver,
    name: &'static str,
    steps_scale: bool,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let matches = |c: &Collection| {
        (c.vid, c.pid) == (ASUS_VID, receiver.pid)
            && c.interface == Some(0)
            && c.usage_page >= 0xFF00
            && (c.input_len, c.output_len) == (ASUS_PACKET_LEN, ASUS_PACKET_LEN)
            && c.supports_pair(0, 0)
    };
    // 优先鼠标专用集合；旧固件的其他厂商用途只在通道唯一时使用。
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF01, 1) && matches(c)
    })
    .or_else(|| unique_collection(&receiver.collections, matches))?;
    let reply = asus_ask(
        col,
        batch,
        &ASUS_REQUEST_12_07,
        ASUS_PACKET_LEN,
        has_asus_echo,
    )?;
    if reply.len() != ASUS_PACKET_LEN - 1 {
        return None;
    }
    let (level, charging, approx) = parse_asus_12_07(&reply, steps_scale)?;
    Some(vec![
        UsbReading::named(name, Kind::Mouse, level, Some(charging)).with_approximate(approx),
    ])
}

fn harpe_ii_model_name(receiver: &UsbReceiver, col: &Collection) -> &'static str {
    if col.product_lower().contains("extreme") || receiver.product_lower().contains("extreme") {
        "ROG Harpe II Extreme"
    } else {
        "ROG Harpe II Ace"
    }
}

fn query_rog_harpe_ii_cable(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    for col in &receiver.collections {
        if col.interface != Some(0) || col.usage_page < 0xFF00 {
            continue;
        }
        let Some(reply) = asus_ask(
            col,
            batch,
            &ASUS_REQUEST_12_07,
            OMNI_PACKET_LEN,
            has_asus_echo,
        ) else {
            continue;
        };
        if let Some((level, charging, approx)) = parse_asus_12_07(&reply, false) {
            let name = harpe_ii_model_name(receiver, col);
            return Some(vec![
                UsbReading::named(name, Kind::Mouse, level, Some(charging))
                    .with_approximate(approx),
            ]);
        }
    }
    None
}

fn azoth_product(pid: u16, product: &str) -> bool {
    product.eq_ignore_ascii_case(match pid {
        AZOTH_PID => "ROG AZOTH",
        OMNI_PID => "ROG OMNI RECEIVER",
        SPEEDNOVA_PID => "ROG SPEEDNOVA 8K RECEIVER",
        _ => return false,
    })
}

fn query_azoth(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (ASUS_VID, AZOTH_PID)
            && c.interface == Some(1)
            && (c.usage_page, c.usage) == (OMNI_PAGE_KEYBOARD, 1)
    })?;
    if !azoth_product(AZOTH_PID, &col.product)
        || (col.input_len, col.output_len) != (ASUS_PACKET_LEN, ASUS_PACKET_LEN)
        || !col.supports_pair(0, 0)
        || any_keyboard_key_pressed()
    {
        return None;
    }
    let (level, charging) = query_interrupt_battery(
        &mut col.open_read_write()?,
        batch,
        &[0, 0x12, 1],
        4,
        4,
        Duration::from_millis(350),
        |r| parse_omni_keyboard(r, AZOTH_PID),
    )?;
    Some(vec![UsbReading::named(
        "ROG Azoth",
        Kind::Keyboard,
        level,
        charging,
    )])
}

fn omni_collection(receiver: &UsbReceiver, id: u8) -> Option<&Collection> {
    // OMNI 每个报告独占一个同号集合，Gladius IV 仅在 MI_03 上提供鼠标通道。
    let interface = match (receiver.pid, id) {
        (OMNI_PID | SPEEDNOVA_PID, 1..=3) => OMNI_INTERFACE,
        (GLADIUS_IV_PID, 3) => 3,
        _ => return None,
    };
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (ASUS_VID, receiver.pid)
            && c.interface == Some(interface)
            && c.col == Some(id)
            && match id {
                1 => c.usage_page >= 0xFF00,
                2 => (c.usage_page, c.usage) == (OMNI_PAGE_KEYBOARD, 1),
                _ => (c.usage_page, c.usage) == (OMNI_PAGE_MOUSE, 1),
            }
    })?;
    ((col.input_len, col.output_len) == (OMNI_PACKET_LEN, OMNI_PACKET_LEN)
        && col.unique_input_id() == Some(id)
        && col.unique_output_id() == Some(id))
    .then_some(col)
}

fn omni_read<T>(
    col: &Collection,
    batch: &Batch,
    request: &[u8],
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    query_interrupt_battery(
        &mut col.open_read_write()?,
        batch,
        request,
        4,
        4,
        Duration::from_millis(350),
        parse,
    )
}

fn query_rog_omni(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    // 鼠标有独立的电量通道，缺少配对表时仍可读取，但不能据共享 PID 猜测具体型号。
    let mouse = omni_collection(receiver, 3).and_then(|col| {
        let (level, charging) = omni_read(col, batch, &OMNI_MOUSE_REQUEST, parse_omni_mouse)?;
        Some((col, level, charging))
    });
    let keyboard = omni_collection(receiver, 2)
        .filter(|c| azoth_product(receiver.pid, &c.product) && !any_keyboard_key_pressed());
    let ctrl = omni_collection(receiver, 1);
    let pids = ctrl
        .filter(|c| {
            mouse.is_some() || keyboard.is_some() && azoth_product(receiver.pid, &c.product)
        })
        .and_then(|c| {
            omni_read(c, batch, &OMNI_PAIRS_REQUEST, |r| {
                r.starts_with(&OMNI_PAIRS_REQUEST[..2])
                    .then(|| parse_omni_pairs(r))
            })
        })
        .unwrap_or_default();
    let mut readings = Vec::new();
    if let Some((col, level, charging)) = mouse {
        let name = pids
            .iter()
            .copied()
            .find_map(omni_mouse_name)
            .unwrap_or_else(|| match receiver.pid {
                GLADIUS_IV_PID => "ROG Gladius IV Ace",
                SPEEDNOVA_PID
                    if col.product_lower().contains("harpe")
                        || receiver.product_lower().contains("harpe") =>
                {
                    harpe_ii_model_name(receiver, col)
                }
                SPEEDNOVA_PID => "ROG SpeedNova 8K 无线鼠标",
                _ => "ROG Omni 无线鼠标",
            });
        readings.push(UsbReading::slot(
            "mouse",
            name,
            Kind::Mouse,
            level,
            Some(charging),
        ));
    }

    if let Some(kb) = keyboard
        && ctrl.is_some_and(|c| azoth_product(receiver.pid, &c.product))
        && let Some((pid, name)) = pids
            .iter()
            .find_map(|&pid| omni_keyboard_info(pid).map(|(name, _)| (pid, name)))
        && !any_keyboard_key_pressed()
        && let Some((level, charging)) = omni_read(kb, batch, &OMNI_KEYBOARD_REQUEST, |r| {
            parse_omni_keyboard(r, pid)
        })
    {
        readings.push(UsbReading::slot(
            "kb",
            name,
            Kind::Keyboard,
            level,
            charging,
        ));
    }

    finalize_multi_slot_readings(readings)
}

// --- ROG Falchion Wireless (`0B05:193E`) ---

fn parse_rog_falchion(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    let (level, charge_raw) = if reply.len() == 65 && reply.starts_with(&[0x00, 0x12, 0x01]) {
        (reply[11], reply[9])
    } else if reply.len() == 64 && reply.starts_with(&[0x12, 0x01]) {
        (reply[10], reply[8])
    } else {
        return None;
    };
    if level > 100 || (level == 0 && charge_raw != 1) {
        return None;
    }
    let charging = match charge_raw {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some((level, charging))
}

fn query_rog_falchion_wireless(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(&receiver.collections, |c| {
        c.interface == Some(1)
            && c.usage_page >= 0xFF00
            && (c.input_len, c.output_len) == (65, 65)
            && c.supports_pair(0, 0)
    })?;
    let mut handle = col.open_read_write()?;
    let (level, charging) = query_interrupt_battery(
        &mut handle,
        batch,
        &[0x00, 0x12, 0x01],
        4,
        8,
        Duration::from_millis(300),
        parse_rog_falchion,
    )?;
    Some(vec![UsbReading::named(
        "ROG 魔导士",
        Kind::Keyboard,
        level,
        charging,
    )])
}

// --- ROG Delta II / Pelta / Cetra SpeedNova ---

fn parse_rog_delta_ii_level(reply: &[u8]) -> Option<u8> {
    let level = *reply.get(6)?;
    (reply.starts_with(&[0xCC, 0x12, 0x07, 0, 0]) && (1..=100).contains(&level)).then_some(level)
}

fn parse_rog_delta_ii_charging(reply: &[u8]) -> Option<bool> {
    match reply {
        [0xCC, 0x12, 0x08, 0, 0, flag @ 0..=1, ..] => Some(*flag == 1),
        _ => None,
    }
}

fn gearlink_headset_collection(receiver: &UsbReceiver) -> Option<&Collection> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (ASUS_VID, receiver.pid) && (c.usage_page, c.usage) == (0xFF00, 0x0001)
    })?;
    // GearLink 按集合实际长度填充；多报告集合不能用别的报告长度替代 CC。
    if !(7..=4096).contains(&col.input_len)
        || !(5..=4096).contains(&col.output_len)
        || col.unique_input_id() != Some(0xCC)
        || col.unique_output_id() != Some(0xCC)
    {
        return None;
    }
    Some(col)
}

fn query_rog_delta_ii(
    receiver: &UsbReceiver,
    name: &str,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let col = gearlink_headset_collection(receiver)?;
    let mut handle = col.open_read_write()?;
    let level = query_interrupt_battery(
        &mut handle,
        batch,
        &[0xCC, 0x12, 0x07],
        4,
        8,
        Duration::from_millis(300),
        |r| parse_rog_delta_ii_level(r).filter(|_| r.len() == col.input_len),
    )?;
    let charging = query_interrupt_battery(
        &mut handle,
        batch,
        &[0xCC, 0x12, 0x08],
        4,
        8,
        Duration::from_millis(300),
        |r| parse_rog_delta_ii_charging(r).filter(|_| r.len() == col.input_len),
    );
    Some(vec![UsbReading::named(
        name,
        Kind::Headphones,
        level,
        charging,
    )])
}

fn parse_rog_cetra_level(reply: &[u8]) -> Option<(u8, Option<u8>, Option<u8>)> {
    if reply.len() != 64 || !reply.starts_with(&[0xCC, 0x12, 0x07]) || reply[5..7] == [0xFF, 0xAA] {
        return None;
    }
    let left = (1..=100).contains(&reply[6]).then_some(reply[6]);
    let right = (1..=100).contains(&reply[7]).then_some(reply[7]);
    let overall = [left, right].into_iter().flatten().min()?;
    Some((overall, left, right))
}

fn parse_rog_cetra_charging_mask(reply: &[u8]) -> Option<u8> {
    if reply.len() == 64
        && reply.starts_with(&[0xCC, 0x12, 0x08])
        && reply[5..7] != [0xFF, 0xAA]
        && reply[5] != 0xFF
    {
        Some(reply[5])
    } else {
        None
    }
}

fn query_rog_cetra_speednova(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = gearlink_headset_collection(receiver)?;
    if (col.input_len, col.output_len) != (64, 64) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let (overall, left, right) = query_interrupt_battery(
        &mut handle,
        batch,
        &[0xCC, 0x12, 0x07],
        4,
        8,
        Duration::from_millis(300),
        parse_rog_cetra_level,
    )?;
    let charge_mask = query_interrupt_battery(
        &mut handle,
        batch,
        &[0xCC, 0x12, 0x08],
        4,
        8,
        Duration::from_millis(300),
        parse_rog_cetra_charging_mask,
    );
    let charging = charge_mask.map(|m| (m & 0x03) != 0);
    let parts = DeviceParts {
        left: left.map(|battery| PartBattery {
            battery,
            charging: charge_mask.map(|m| (m & 0x01) != 0),
        }),
        right: right.map(|battery| PartBattery {
            battery,
            charging: charge_mask.map(|m| (m & 0x02) != 0),
        }),
        case: None,
    };
    Some(vec![
        UsbReading::named(
            "ROG 降临 TWS SpeedNova",
            Kind::Headphones,
            overall,
            charging,
        )
        .with_parts(parts),
    ])
}

// --- ROG Raikiri II Wireless Gamepad (`0B05:1C92`) ---

const RAIKIRI_QUERY: [u8; 3] = [0xB0, 0x12, 0x04];
const RAIKIRI_REPORT_LEN: usize = 64;

fn parse_raikiri_reply(frame: &[u8]) -> Option<(u8, bool)> {
    if frame.len() <= 10 || frame[0..3] != RAIKIRI_QUERY {
        return None;
    }
    let level = frame[5];
    if level > 100 {
        return None;
    }
    Some((level, frame[10] != 0))
}

fn query_rog_raikiri_ii(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        c.interface == Some(4)
            && (c.usage_page, c.usage) == (0xFF03, 0x0001)
            && c.output_len >= RAIKIRI_QUERY.len()
            && c.input_len > 10
    })?;
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    if !handle.write(batch, &RAIKIRI_QUERY, Duration::from_millis(250)) {
        return None;
    }
    for _ in 0..6 {
        let reply = handle.read_hidapi(batch, RAIKIRI_REPORT_LEN, Duration::from_millis(250))?;
        if let Some((level, charging)) = parse_raikiri_reply(&reply) {
            return Some(vec![UsbReading::named(
                "ROG Raikiri II",
                Kind::Gamepad,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

// --- ROG Strix Go 2.4 (`0B05:18D6` / `18D7`) & TUF Gaming H3 Wireless (`0B05:1963`) ---

const SOLAAR_VOLTAGE_CURVE: &[(u16, u8)] = &[
    (4186, 100),
    (4067, 90),
    (3989, 80),
    (3922, 70),
    (3859, 60),
    (3811, 50),
    (3778, 40),
    (3751, 30),
    (3717, 20),
    (3671, 10),
    (3646, 5),
    (3579, 2),
    (3500, 0),
];

fn solaar_voltage_to_percent(mv: u16) -> u8 {
    if mv >= SOLAAR_VOLTAGE_CURVE[0].0 {
        return 100;
    }
    for pair in SOLAAR_VOLTAGE_CURVE.windows(2) {
        let (hi_mv, hi_p) = pair[0];
        let (lo_mv, lo_p) = pair[1];
        if mv >= lo_mv {
            let num = f64::from(mv - lo_mv) * f64::from(hi_p - lo_p);
            let den = f64::from(hi_mv - lo_mv);
            return (f64::from(lo_p) + num / den).round().clamp(0.0, 100.0) as u8;
        }
    }
    0
}

fn parse_asus_headset_frame(r: &[u8], header: u8) -> Option<(u16, Option<u8>)> {
    if r.len() < 4 {
        return None;
    }
    let skip = usize::from(r[0] != ASUS_HEADSET_REPORT_ID);
    let at = |n: usize| n.checked_sub(skip).and_then(|idx| r.get(idx).copied());

    if (at(1), at(2)) == (Some(0xFF), Some(0xAA)) {
        return None;
    }
    if (at(1), at(2), at(3)) == (Some(0), Some(0), Some(0)) {
        return None;
    }
    if at(1) != Some(header) {
        return None;
    }
    let lsb = at(11)?;
    let msb = at(12)?;
    let mv = (u16::from(msb) << 8) | u16::from(lsb);
    Some((mv, at(9)))
}

fn parse_strix_go_reply(r: &[u8]) -> Option<(u8, bool)> {
    let (mut mv, state) = parse_asus_headset_frame(r, STRIX_GO_HEADER)?;
    let charging = state == Some(0x0A);
    if charging && mv < 4100 {
        mv = mv.saturating_sub(160);
    }
    let msb = (mv >> 8) as u8;
    let level = if msb >= 0x10 || mv >= 4100 {
        100
    } else if msb >= 0x0F || mv >= 3800 {
        75
    } else if mv >= 3700 {
        50
    } else if msb >= 0x0E || mv >= 3500 {
        25
    } else {
        10
    };
    Some((level, charging))
}

fn parse_tuf_h3_reply(r: &[u8]) -> Option<(u8, Option<bool>)> {
    let (mv, state) = parse_asus_headset_frame(r, TUF_H3_HEADER)?;
    if !(3000..=4500).contains(&mv) {
        return None;
    }
    let level = solaar_voltage_to_percent(mv).div_ceil(25) * 25;
    let charging = match state {
        Some(0x03) => Some(false),
        Some(0x05) => Some(true),
        _ => None,
    };
    Some((level, charging))
}

fn pick_asus_headset_collection(collections: &[Collection]) -> Option<&Collection> {
    collections
        .iter()
        .find(|c| {
            c.feature_len >= ASUS_HEADSET_PACKET_LEN && c.supports_feature(ASUS_HEADSET_REPORT_ID)
        })
        .or_else(|| {
            collections
                .iter()
                .find(|c| c.feature_len >= ASUS_HEADSET_PACKET_LEN)
        })
}

fn read_asus_feature_headset<T>(
    col: &Collection,
    batch: &Batch,
    request: &[u8],
    parse: fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut handle = col.open_read_write().or_else(|| col.open_read_only())?;
    for _ in 0..3 {
        if !handle.set_feature(batch, request, Duration::from_millis(300)) {
            return None;
        }
        if !batch.sleep(Duration::from_millis(35)) {
            return None;
        }
        let Some(reply) =
            handle.get_feature(batch, ASUS_HEADSET_REPORT_ID, Duration::from_millis(300))
        else {
            continue;
        };
        return parse(&reply);
    }
    None
}

fn query_rog_strix_go(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = pick_asus_headset_collection(&receiver.collections)?;
    let (level, mut charging) =
        read_asus_feature_headset(col, batch, &STRIX_GO_REQUEST, parse_strix_go_reply)?;
    if receiver.pid == ROG_STRIX_GO_WIRED_PID {
        charging = true;
    }
    Some(vec![UsbReading::named(
        "ROG Strix Go 2.4",
        Kind::Headphones,
        level,
        Some(charging),
    )])
}

#[derive(Default)]
struct TufH3State {
    settled_charging: Option<bool>,
    first_battery_seen: Option<Instant>,
}

fn asus_software_running() -> bool {
    process_running("asus_framework.exe") || process_running("ArmouryCrate.Service.exe")
}

fn query_tuf_h3(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let col = pick_asus_headset_collection(&receiver.collections)?;
    let (level, observed_charging) =
        read_asus_feature_headset(col, batch, &TUF_H3_REQUEST, parse_tuf_h3_reply)?;
    let key = format!("{}#tuf_h3", receiver.instance);
    let state = activity.state_mut::<TufH3State>(&key);

    let charging = match observed_charging {
        Some(true) => {
            state.settled_charging = Some(true);
            state.first_battery_seen = None;
            Some(true)
        }
        Some(false) => {
            if state.settled_charging == Some(false) {
                Some(false)
            } else if !asus_software_running() {
                state.settled_charging = Some(false);
                state.first_battery_seen = None;
                Some(false)
            } else if let Some(first_at) = state.first_battery_seen {
                if first_at.elapsed() >= Duration::from_millis(2600) {
                    state.settled_charging = Some(false);
                    state.first_battery_seen = None;
                    Some(false)
                } else {
                    None
                }
            } else {
                state.first_battery_seen = Some(Instant::now());
                None
            }
        }
        None => state.settled_charging,
    };

    Some(vec![UsbReading::named(
        "TUF Gaming H3 Wireless",
        Kind::Headphones,
        level,
        charging,
    )])
}

// ===========================================================================
// Part 2: Corsair (`0x1B1C`)
// ===========================================================================

const CORSAIR_VENDOR_PAGE: u16 = 0xFF42;
const CORSAIR_CONTROL_USAGE: u16 = 0x0001;

const BRAGI_MSG_SIZE: usize = 64;
const BRAGI_ROUTE_DONGLE: u8 = 0x08;
const BRAGI_ROUTE_SUB1: u8 = 0x09;
const BRAGI_CMD_GET: u8 = 0x02;
const BRAGI_PROP_BATTERY: u8 = 0x0F;
const BRAGI_PROP_CHARGE: u8 = 0x10;
const BRAGI_PROP_PRODUCT_ID: u8 = 0x12;
const BRAGI_PROP_FIRMWARE: u8 = 0x13;
const BRAGI_PROP_SUBDEVICES: u8 = 0x36;
const BRAGI_LEVEL_MAX: u16 = 1000;

const HS80_USB_PID: u16 = 0x0A69;
const HS80_CHARGING_CABLE_PID: u16 = 0x0A6A;
const HS80_RECEIVER_PID: u16 = 0x0A6B;
const HS80_INTERFACE: u8 = 3;

const VOID_V2_CONTROL_INTERFACE: u8 = 4;

const M65_RECEIVER_PID: u16 = 0x1BA6;
const M65_CABLE_PID: u16 = 0x1BB5;
const VIRTUOSO_SE_CABLE_PID: u16 = 0x0A3D;
const VIRTUOSO_SE_RECEIVER_PID: u16 = 0x0A3E;
const VIRTUOSO_SLIPSTREAM_PID: u16 = 0x0A40;
const VIRTUOSO_XT_CABLE_PID: u16 = 0x0A62;
const VIRTUOSO_XT_RECEIVER_PID: u16 = 0x0A64;

const SABRE_V3_RECEIVER_PID: u16 = 0x2B42;
const SABRE_V3_CABLE_PID: u16 = 0x2B43;
const SABRE_V3_MAX_READ: usize = 513;

const VOID_LEGACY_PAGE: u16 = 0xFFC5;
const VOID_LEGACY_USAGE: u16 = 0x0001;
const VOID_LEGACY_REPORT_OUT: u8 = 0xC9;
const VOID_LEGACY_ASK: u8 = 0x64;
const VOID_LEGACY_REPLY_ID: u8 = 0x64;
const VOID_LEGACY_MARKER: u8 = 0xB1;

fn query_corsair(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    match receiver.pid {
        HS80_USB_PID => query_corsair_hs80(receiver, BRAGI_ROUTE_DONGLE, Some(true), batch),
        HS80_RECEIVER_PID => {
            let col = unique_collection(&receiver.collections, |c| {
                (c.vid, c.pid) == (CORSAIR_VID, HS80_RECEIVER_PID)
                    && (c.interface, c.col) == (Some(HS80_INTERFACE), Some(4))
                    && (c.usage_page, c.usage) == (CORSAIR_VENDOR_PAGE, CORSAIR_CONTROL_USAGE)
            })?;
            if (col.input_len, col.output_len) != (BRAGI_MSG_SIZE, BRAGI_MSG_SIZE)
                || col.unique_input_id() != Some(1)
                || col.unique_output_id() != Some(2)
            {
                return None;
            }
            query_corsair_bragi_collection(receiver, col, batch)
        }
        HS80_CHARGING_CABLE_PID => Some(vec![UsbReading {
            sub_key: String::new(),
            name: Some("Corsair HS80 RGB Wireless".to_owned()),
            kind: Some(Kind::Headphones),
            battery: None,
            charging: Some(true),
            approximate: false,
            parts: None,
        }]),
        SABRE_V3_RECEIVER_PID | SABRE_V3_CABLE_PID => query_corsair_sabre_v3(receiver, batch),
        pid => {
            if let Some(name) = corsair_void_v2_name(pid) {
                query_corsair_void_v2(receiver, name, batch)
            } else if let Some(name) = corsair_void_legacy_name(pid) {
                query_corsair_void_legacy(receiver, name, batch)
            } else if is_corsair_bragi_target_pid(pid) {
                query_corsair_bragi(receiver, batch)
            } else {
                // Explicitly leave CompX Corsair mice (e.g. 0x2B2A, 0x2B34, 0x2B35) and non-battery
                // USB hardware untouched so downstream providers can handle them safely.
                None
            }
        }
    }
}

fn corsair_void_v2_name(pid: u16) -> Option<&'static str> {
    match pid {
        0x2A08 => Some("Corsair Void v2 Wireless"),
        0x2A02 => Some("Corsair Virtuoso Max Wireless"),
        0x0A97 => Some("Corsair HS80 Max Wireless"),
        _ => None,
    }
}

/// Legacy Corsair Void / Void Pro / Void Elite / HS70 / HS70 Pro wireless headsets (`0xFFC5:0x0001`).
fn corsair_void_legacy_name(pid: u16) -> Option<&'static str> {
    match pid {
        0x0A0C | 0x0A2B | 0x1B23 | 0x1B25 | 0x1B27 => Some("Corsair Void Wireless"),
        0x0A14 | 0x0A16 | 0x0A1A => Some("Corsair Void Pro Wireless"),
        0x0A38 => Some("Corsair HS70 Wireless"),
        0x0A4F => Some("Corsair HS70 Pro Wireless"),
        0x0A51 | 0x0A55 | 0x0A75 => Some("Corsair Void Elite Wireless"),
        _ => None,
    }
}

/// Corsair Bragi / Slipstream receivers and USB cable modes eligible for `0xFF42:0x0001` Bragi queries.
fn is_corsair_bragi_target_pid(pid: u16) -> bool {
    matches!(
        pid,
        // Direct HaloBattery BRAGI_PIDS:
        0x1B7F
            | M65_CABLE_PID
            | M65_RECEIVER_PID
            | 0x2B07
            | 0x1BDC
            | VIRTUOSO_SLIPSTREAM_PID
            | VIRTUOSO_SE_RECEIVER_PID
            | VIRTUOSO_SE_CABLE_PID
            | VIRTUOSO_XT_RECEIVER_PID
            | VIRTUOSO_XT_CABLE_PID
            // Additional Slipstream Multipoint Bragi wireless receivers:
            | 0x0A42
            | 0x1B5D
            | 0x1B65
            | 0x1B6F
            | 0x1B81
            | 0x1B93
            | 0x1B96
            | 0x1B99
            | 0x1BA4
            | 0x1BB7
            | 0x1BC5
            | 0x1BC8
            | 0x1BCA
            | 0x1BE2
            | 0x1BE4
    )
}

/// Maps a Corsair Bragi receiver or paired subdevice USB PID (`PROP_PRODUCT_ID = 0x12`) to `(name, Kind)`.
fn corsair_bragi_model(pid: u16) -> Option<(&'static str, Kind)> {
    match pid {
        // Mice (wireless body PIDs + Slipstream dongle PIDs)
        0x1B7E | 0x1B7F => Some(("Corsair Dark Core RGB Pro SE", Kind::Mouse)),
        0x1B80 | 0x1B81 => Some(("Corsair Dark Core RGB Pro", Kind::Mouse)),
        0x1B4C | 0x1B5D => Some(("Corsair Ironclaw RGB Wireless", Kind::Mouse)),
        0x1B5E | 0x1B65 => Some(("Corsair Harpoon RGB Wireless", Kind::Mouse)),
        0x1B93 | 0x1B94 => Some(("Corsair Katar Pro Wireless", Kind::Mouse)),
        0x1B96 | 0x1B98 | 0x1B99 => Some(("Corsair Sabre RGB Pro Wireless", Kind::Mouse)),
        M65_RECEIVER_PID | M65_CABLE_PID => Some(("Corsair M65 RGB Ultra Wireless", Kind::Mouse)),
        0x1BC4 | 0x1BC5 => Some(("Corsair Katar Elite Wireless", Kind::Mouse)),
        0x1BC7 | 0x1BC8 => Some(("Corsair Darkstar Wireless", Kind::Mouse)),
        0x1BC9 | 0x1BCA => Some(("Corsair Nightsabre Wireless", Kind::Mouse)),
        0x1BDB | 0x1BDC => Some(("Corsair M75 Wireless", Kind::Mouse)),
        0x1BE1 | 0x1BE2 => Some(("Corsair M75 Air Wireless", Kind::Mouse)),
        0x1BE3 | 0x1BE4 => Some(("Corsair Scimitar Elite Wireless", Kind::Mouse)),
        // Keyboards
        0x1B6E | 0x1B6F => Some(("Corsair K57 RGB Wireless", Kind::Keyboard)),
        0x1B8B | 0x1BA4 => Some(("Corsair K70 Pro Mini Wireless", Kind::Keyboard)),
        0x1BB3 | 0x1BB7 => Some(("Corsair K100 Air Wireless", Kind::Keyboard)),
        0x2B06 | 0x2B07 => Some(("Corsair K65 PLUS Wireless", Kind::Keyboard)),
        // Headsets
        VIRTUOSO_SE_CABLE_PID | VIRTUOSO_SE_RECEIVER_PID | VIRTUOSO_SLIPSTREAM_PID => {
            Some(("Corsair Virtuoso RGB Wireless SE", Kind::Headphones))
        }
        0x0A41 | 0x0A42 => Some(("Corsair Virtuoso RGB Wireless", Kind::Headphones)),
        VIRTUOSO_XT_CABLE_PID | VIRTUOSO_XT_RECEIVER_PID => {
            Some(("Corsair Virtuoso RGB Wireless XT", Kind::Headphones))
        }
        HS80_USB_PID | HS80_RECEIVER_PID => Some(("Corsair HS80 RGB Wireless", Kind::Headphones)),
        0x0A97 => Some(("Corsair HS80 Max Wireless", Kind::Headphones)),
        0x2A02 => Some(("Corsair Virtuoso Max Wireless", Kind::Headphones)),
        0x2A08 => Some(("Corsair Void v2 Wireless", Kind::Headphones)),
        _ => None,
    }
}

fn is_bragi_bare_pid(pid: u16) -> bool {
    matches!(
        pid,
        HS80_RECEIVER_PID
            | VIRTUOSO_SLIPSTREAM_PID
            | VIRTUOSO_SE_RECEIVER_PID
            | VIRTUOSO_SE_CABLE_PID
            | VIRTUOSO_XT_RECEIVER_PID
            | VIRTUOSO_XT_CABLE_PID
    )
}

fn is_bragi_wired_pid(pid: u16) -> bool {
    matches!(
        pid,
        M65_CABLE_PID | VIRTUOSO_SE_CABLE_PID | VIRTUOSO_XT_CABLE_PID
    )
}

fn supports_bragi_charge_prop(receiver_pid: u16, sub_pid: Option<u16>, multi_slot: bool) -> bool {
    if multi_slot || is_bragi_bare_pid(receiver_pid) {
        return true;
    }
    let effective = sub_pid.unwrap_or(receiver_pid);
    // Dark Core RGB Pro SE (0x1B7F) and K65 PLUS dongle (0x2B07) do not implement property 0x10
    // in single-device mode.
    !matches!(effective, 0x1B7E | 0x1B7F | 0x2B06 | 0x2B07)
}

fn drain_corsair(handle: &mut HidHandle, batch: &Batch, max_packets: usize, max_len: usize) {
    for _ in 0..max_packets {
        if handle
            .read_hidapi(batch, max_len, Duration::from_millis(25))
            .is_none()
        {
            break;
        }
    }
}

fn write_corsair_report02_or_00(
    handle: &mut HidHandle,
    col: &Collection,
    batch: &Batch,
    endpoint: u8,
    sub: u8,
    command: u8,
) -> bool {
    let framed = [0x00, 0x02, endpoint, sub, command];
    // 64 字节的 02 报告与带 00 槽的 65 字节报告共用负载，只按描述符选择一种。
    let request = match col.output_len {
        64 if col.supports_output(2) => &framed[1..],
        65 if col.supports_output(0) => &framed[..],
        _ => return false,
    };
    handle.write(batch, request, Duration::from_millis(300))
}

// --- 1. Corsair HS80 RGB Wireless (`0A69` direct USB / `0A6B` wireless receiver) ---

fn parse_hs80_usb_battery(report: &[u8], target: u8) -> Option<u8> {
    let child = target.checked_sub(BRAGI_ROUTE_DONGLE)?;
    let r = if report.len() == BRAGI_MSG_SIZE + 1 && report[0] == 0x00 {
        &report[1..]
    } else {
        report
    };
    if r.len() != BRAGI_MSG_SIZE || !r.starts_with(&[1, child, BRAGI_CMD_GET, 0]) {
        return None;
    }
    let tenths = u16::from_le_bytes([r[4], r[5]]);
    if !(10..=BRAGI_LEVEL_MAX).contains(&tenths) {
        return None;
    }
    Some((tenths / 10) as u8)
}

fn query_corsair_hs80(
    receiver: &UsbReceiver,
    target: u8,
    charging: Option<bool>,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| c.interface == Some(HS80_INTERFACE) && c.usage_page == CORSAIR_VENDOR_PAGE)
        .collect();
    cols.sort_by_key(|c| (u8::from(c.usage != CORSAIR_CONTROL_USAGE), c.usage));

    for col in cols {
        if col.input_len == 0 || col.output_len == 0 {
            continue;
        }
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        drain_corsair(&mut handle, batch, 4, BRAGI_MSG_SIZE);
        if !write_corsair_report02_or_00(
            &mut handle,
            col,
            batch,
            target,
            BRAGI_CMD_GET,
            BRAGI_PROP_BATTERY,
        ) {
            continue;
        }
        for _ in 0..3 {
            let Some(report) =
                handle.read_hidapi(batch, BRAGI_MSG_SIZE, Duration::from_millis(500))
            else {
                continue;
            };
            if let Some(level) = parse_hs80_usb_battery(&report, target) {
                return Some(vec![UsbReading::named(
                    "Corsair HS80 RGB Wireless",
                    Kind::Headphones,
                    level,
                    charging,
                )]);
            }
        }
    }
    None
}

// --- 2. Corsair Void v2 / Virtuoso Max / HS80 Max (`2A08`, `2A02`, `0A97`) ---

fn parse_void_v2_level(reply: &[u8]) -> Option<u8> {
    parse_hs80_usb_battery(reply, BRAGI_ROUTE_SUB1)
}

fn query_corsair_void_v2(
    receiver: &UsbReceiver,
    name: &'static str,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (CORSAIR_VID, receiver.pid)
            && c.interface == Some(VOID_V2_CONTROL_INTERFACE)
            && (c.usage_page, c.usage) == (CORSAIR_VENDOR_PAGE, CORSAIR_CONTROL_USAGE)
    })?;
    match col.input_len {
        64 if col.supports_input(1) => (),
        65 if col.supports_input(0) => (),
        _ => return None,
    }
    let mut handle = col.open_read_write()?;

    // Minimal wake handshake (no software-mode switch, avoiding audible headset pop).
    let _ = write_corsair_report02_or_00(
        &mut handle,
        col,
        batch,
        BRAGI_ROUTE_DONGLE,
        BRAGI_CMD_GET,
        BRAGI_PROP_FIRMWARE,
    );
    let _ = write_corsair_report02_or_00(
        &mut handle,
        col,
        batch,
        BRAGI_ROUTE_DONGLE,
        BRAGI_CMD_GET,
        BRAGI_PROP_PRODUCT_ID,
    );
    drain_corsair(&mut handle, batch, 4, BRAGI_MSG_SIZE);

    if !write_corsair_report02_or_00(
        &mut handle,
        col,
        batch,
        BRAGI_ROUTE_SUB1,
        BRAGI_CMD_GET,
        BRAGI_PROP_PRODUCT_ID,
    ) {
        return None;
    }
    // Sleeping / powered-off headset does not answer the heartbeat.
    handle.read_hidapi(batch, BRAGI_MSG_SIZE, Duration::from_millis(500))?;
    drain_corsair(&mut handle, batch, 4, BRAGI_MSG_SIZE);

    for _ in 0..3 {
        if !write_corsair_report02_or_00(
            &mut handle,
            col,
            batch,
            BRAGI_ROUTE_SUB1,
            BRAGI_CMD_GET,
            BRAGI_PROP_BATTERY,
        ) {
            return None;
        }
        let Some(reply) = handle.read_hidapi(batch, BRAGI_MSG_SIZE, Duration::from_millis(500))
        else {
            continue;
        };
        if let Some(level) = parse_void_v2_level(&reply) {
            return Some(vec![UsbReading::named(name, Kind::Headphones, level, None)]);
        }
    }
    None
}

// --- 3. Corsair SABRE v3 PRO Ultralight (Slipstream V2, `2B42` receiver / `2B43` cable) ---

fn sabre_v3_request(endpoint: u8, prop: u8) -> [u8; 6] {
    [0x00, endpoint, 0x01, 0x01, BRAGI_CMD_GET, prop]
}

fn parse_sabre_v3_reply(reply: &[u8], endpoint: u8, cmd: u8) -> Option<(u8, &[u8])> {
    for start in [0usize, 1usize] {
        if start == 1 && reply.first() != Some(&0x00) {
            break;
        }
        if reply.len() < start + 5 {
            break;
        }
        if reply[start] == endpoint && reply[start + 3] == cmd {
            return Some((reply[start + 4], &reply[start + 5..]));
        }
    }
    None
}

fn parse_sabre_v3_level(data: &[u8]) -> Option<u8> {
    if data.len() < 2 {
        return None;
    }
    let raw = u16::from_le_bytes([data[0], data[1]]);
    if !(10..=BRAGI_LEVEL_MAX).contains(&raw) {
        return None;
    }
    Some((raw / 10) as u8)
}

fn parse_sabre_v3_charge(data: &[u8]) -> Option<bool> {
    match *data.first()? {
        1 => Some(true),
        2 | 3 => Some(false),
        _ => None,
    }
}

fn sabre_v3_ask(
    handle: &mut HidHandle,
    batch: &Batch,
    endpoint: u8,
    prop: u8,
) -> Option<(u8, Vec<u8>)> {
    drain_corsair(handle, batch, 8, SABRE_V3_MAX_READ);
    let req = sabre_v3_request(endpoint, prop);
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(600);
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_hidapi(batch, SABRE_V3_MAX_READ, remaining)?;
        if let Some((status, payload)) = parse_sabre_v3_reply(&reply, endpoint, BRAGI_CMD_GET) {
            return Some((status, payload.to_vec()));
        }
    }
}

fn query_corsair_sabre_v3(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        (c.usage_page, c.usage) == (CORSAIR_VENDOR_PAGE, CORSAIR_CONTROL_USAGE)
            && c.output_len >= 65
            && c.input_len >= 64
    })?;
    let endpoint = if receiver.pid == SABRE_V3_CABLE_PID {
        0x00
    } else {
        0x01
    };
    let mut handle = col.open_read_write()?;
    let (status, level_data) = sabre_v3_ask(&mut handle, batch, endpoint, BRAGI_PROP_BATTERY)?;
    if status != 0 {
        return None;
    }
    let level = parse_sabre_v3_level(&level_data)?;
    let mut charging = match sabre_v3_ask(&mut handle, batch, endpoint, BRAGI_PROP_CHARGE) {
        Some((0, charge_data)) => parse_sabre_v3_charge(&charge_data),
        _ => None,
    };
    if charging.is_none() && receiver.pid == SABRE_V3_CABLE_PID {
        charging = Some(true);
    }
    Some(vec![UsbReading::named(
        "Corsair SABRE v3 PRO Ultralight",
        Kind::Mouse,
        level,
        charging,
    )])
}

// --- 4. Corsair Legacy Void / HS70 Wireless Headsets (`0xFFC5:0x0001`) ---

fn void_legacy_request() -> [u8; 2] {
    [VOID_LEGACY_REPORT_OUT, VOID_LEGACY_ASK]
}

fn parse_void_legacy(reply: &[u8]) -> Option<(u8, bool)> {
    if reply.len() < 5 || reply[0] != VOID_LEGACY_REPLY_ID || reply[3] != VOID_LEGACY_MARKER {
        return None;
    }
    let status = reply[4];
    if status == 0 {
        return None; // No headset connected to receiver.
    }
    let level = reply[2] & 0x7F; // Bit 7 is microphone boom flag.
    if level > 100 {
        return None;
    }
    Some((level, matches!(status, 4 | 5)))
}

fn query_corsair_void_legacy(
    receiver: &UsbReceiver,
    name: &'static str,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (VOID_LEGACY_PAGE, VOID_LEGACY_USAGE)
                && c.output_len >= 2
                && c.input_len >= 5
        })
        .collect();
    cols.sort_by_key(|c| c.interface.unwrap_or(u8::MAX));

    let req = void_legacy_request();
    for col in cols {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        if !handle.write(batch, &req, Duration::from_millis(300)) {
            continue;
        }
        for _ in 0..3 {
            let Some(reply) = handle.read_hidapi(batch, BRAGI_MSG_SIZE, Duration::from_millis(500))
            else {
                break;
            };
            if let Some((level, charging)) = parse_void_legacy(&reply) {
                return Some(vec![UsbReading::named(
                    name,
                    Kind::Headphones,
                    level,
                    Some(charging),
                )]);
            }
        }
    }
    None
}

// --- 5. Corsair Slipstream Bragi Multi-Subdevice Bus & Peripherals (`0xFF42:0x0001`) ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BragiReply {
    status: u8,
    u16_val: u16,
    u32_val: u32,
}

fn bragi_framed_request(route: u8, prop: u8) -> [u8; 4] {
    [0x00, route, BRAGI_CMD_GET, prop]
}

fn bragi_bare_request(route: u8, prop: u8) -> [u8; 4] {
    [0x02, route, BRAGI_CMD_GET, prop]
}

fn parse_bragi_subdevice_slots(mask: u32) -> Vec<u8> {
    let low = (mask & 0xFF) as u8;
    if (low & 0xFE) != 0 {
        (1u8..=7).filter(|&slot| (low & (1 << slot)) != 0).collect()
    } else if (low & 0x01) != 0 {
        vec![1]
    } else {
        Vec::new()
    }
}

/// Parses a Bragi `CMD_GET` reply for `route` (`0x08` dongle/cable or `0x09..=0x0F` subdevices).
/// Handles both Report-ID-1 numbered 64-byte frames (`[0x01, child, 0x02, status, lo, hi, ...]`)
/// and unnumbered frames (`[child, 0x02, status, lo, hi, ...]` or 65-byte `0x00`-prefixed).
fn parse_bragi_reply_for_route(
    raw: &[u8],
    route: u8,
    numbered_input: Option<bool>,
    allow_short_cable: bool,
) -> Option<BragiReply> {
    let child = route.checked_sub(BRAGI_ROUTE_DONGLE)?;
    let data = if raw.len() == BRAGI_MSG_SIZE + 1 && raw[0] == 0x00 {
        &raw[1..]
    } else {
        raw
    };

    // 1. Numbered Report ID 0x01: `[0x01, child, 0x02, status, b0, b1, (b2, b3)...]`
    if numbered_input != Some(false)
        && data.len() >= 6
        && data[0] == 0x01
        && data[1] == child
        && data[2] == BRAGI_CMD_GET
    {
        let u16_val = u16::from_le_bytes([data[4], data[5]]);
        let u32_val = if data.len() >= 8 {
            u32::from_le_bytes([data[4], data[5], data[6], data[7]])
        } else {
            u32::from(u16_val)
        };
        return Some(BragiReply {
            status: data[3],
            u16_val,
            u32_val,
        });
    }

    // 2. Unnumbered: `[child, 0x02, status, b0, b1, (b2, b3)...]`
    if numbered_input != Some(true)
        && data.len() >= 5
        && data[0] == child
        && data[1] == BRAGI_CMD_GET
    {
        let u16_val = u16::from_le_bytes([data[3], data[4]]);
        let u32_val = if data.len() >= 7 {
            u32::from_le_bytes([data[3], data[4], data[5], data[6]])
        } else {
            u32::from(u16_val)
        };
        return Some(BragiReply {
            status: data[2],
            u16_val,
            u32_val,
        });
    }

    // 3. M65 USB cable (`0x1BB5`, `child == 0`) when a single leading `0x00` was already stripped.
    if allow_short_cable
        && child == 0
        && numbered_input != Some(true)
        && data.len() >= 4
        && data[0] == BRAGI_CMD_GET
        && data[1] == 0x00
    {
        let u16_val = u16::from_le_bytes([data[2], data[3]]);
        let u32_val = if data.len() >= 6 {
            u32::from_le_bytes([data[2], data[3], data[4], data[5]])
        } else {
            u32::from(u16_val)
        };
        return Some(BragiReply {
            status: 0,
            u16_val,
            u32_val,
        });
    }

    None
}

fn hs80_receiver_value(raw: &[u8], route: u8) -> Option<u16> {
    if raw.len() != BRAGI_MSG_SIZE || !matches!(route, BRAGI_ROUTE_DONGLE | BRAGI_ROUTE_SUB1) {
        return None;
    }
    // 两条路由均可能返回短头 01 02 00；长头多一个来源字节，须与请求的子设备一致。
    match raw {
        [1, BRAGI_CMD_GET, 0, lo, hi, ..] => Some(u16::from_le_bytes([*lo, *hi])),
        [1, child, BRAGI_CMD_GET, 0, lo, hi, ..] if *child == route - BRAGI_ROUTE_DONGLE => {
            Some(u16::from_le_bytes([*lo, *hi]))
        }
        _ => None,
    }
}

fn parse_bragi_battery_for_route(
    raw: &[u8],
    pid: u16,
    route: u8,
    numbered_input: Option<bool>,
) -> Option<u8> {
    if pid == HS80_RECEIVER_PID {
        let value = hs80_receiver_value(raw, route)?;
        return (10..=BRAGI_LEVEL_MAX)
            .contains(&value)
            .then_some((value / 10) as u8);
    }
    if pid == VIRTUOSO_XT_CABLE_PID && route == BRAGI_ROUTE_DONGLE {
        let data = if raw.len() == BRAGI_MSG_SIZE + 1 && raw[0] == 0x00 {
            &raw[1..]
        } else {
            raw
        };
        if data.len() != BRAGI_MSG_SIZE || data[0..4] != [0x01, 0x00, BRAGI_CMD_GET, 0x00] {
            return None;
        }
        let val = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
        return (val <= u32::from(BRAGI_LEVEL_MAX)).then_some((val / 10) as u8);
    }

    let reply = parse_bragi_reply_for_route(raw, route, numbered_input, pid == M65_CABLE_PID)?;
    if reply.status != 0 || reply.u16_val == 0 || reply.u16_val > BRAGI_LEVEL_MAX {
        return None;
    }
    Some((reply.u16_val / 10) as u8)
}

fn parse_bragi_charge_for_route(
    raw: &[u8],
    pid: u16,
    route: u8,
    numbered_input: Option<bool>,
) -> Option<bool> {
    if pid == HS80_RECEIVER_PID {
        return match hs80_receiver_value(raw, route)? {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        };
    }
    if pid == VIRTUOSO_XT_CABLE_PID && route == BRAGI_ROUTE_DONGLE {
        let data = if raw.len() == BRAGI_MSG_SIZE + 1 && raw[0] == 0x00 {
            &raw[1..]
        } else {
            raw
        };
        if data.len() != BRAGI_MSG_SIZE || data[0..4] != [0x01, 0x00, BRAGI_CMD_GET, 0x00] {
            return None;
        }
        return match u32::from_le_bytes([data[4], data[5], data[6], data[7]]) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        };
    }

    let reply = parse_bragi_reply_for_route(raw, route, numbered_input, pid == M65_CABLE_PID)?;
    if reply.status != 0 {
        return None;
    }
    if pid == M65_CABLE_PID {
        return match reply.u16_val {
            1 => Some(true),
            0 | 2 | 3 => Some(false),
            _ => None,
        };
    }
    match reply.u16_val {
        1 => Some(true),
        2 | 3 => Some(false),
        _ => None,
    }
}

struct BragiSession<'a> {
    handle: &'a mut HidHandle,
    col: &'a Collection,
    batch: &'a Batch,
    receiver_pid: u16,
    numbered_input: Option<bool>,
}

fn bragi_fallback_routes(pid: u16) -> &'static [u8] {
    match pid {
        M65_CABLE_PID => &[BRAGI_ROUTE_DONGLE],
        VIRTUOSO_SE_CABLE_PID | VIRTUOSO_XT_CABLE_PID => &[BRAGI_ROUTE_DONGLE, BRAGI_ROUTE_SUB1],
        VIRTUOSO_SE_RECEIVER_PID | VIRTUOSO_XT_RECEIVER_PID | HS80_RECEIVER_PID => {
            &[BRAGI_ROUTE_SUB1, BRAGI_ROUTE_DONGLE]
        }
        _ => &[BRAGI_ROUTE_SUB1],
    }
}

impl BragiSession<'_> {
    fn write_get(&mut self, route: u8, prop: u8) -> bool {
        let bare = bragi_bare_request(route, prop);
        let framed = bragi_framed_request(route, prop);
        if is_bragi_bare_pid(self.receiver_pid)
            || (self.col.output_len == 64 && self.col.supports_output(0x02))
        {
            self.handle
                .write(self.batch, &bare, Duration::from_millis(300))
        } else {
            let (first, second): (&[u8], &[u8]) =
                if self.col.output_len == 65 || self.col.supports_output(0x00) {
                    (&framed, &bare)
                } else {
                    (&bare, &framed)
                };
            self.handle
                .write(self.batch, first, Duration::from_millis(300))
                || self
                    .handle
                    .write(self.batch, second, Duration::from_millis(300))
        }
    }

    fn ask_raw(&mut self, route: u8, prop: u8, window: Duration) -> Option<BragiReply> {
        if !self.write_get(route, prop) {
            return None;
        }
        let allow_short = self.receiver_pid == M65_CABLE_PID;
        let deadline = Instant::now() + window;
        for _ in 0..48 {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let read_wait = remaining.min(Duration::from_millis(400));
            let raw = self.handle.read_raw(self.batch, read_wait)?;
            if let Some(reply) =
                parse_bragi_reply_for_route(&raw, route, self.numbered_input, allow_short)
            {
                return Some(reply);
            }
        }
        None
    }

    fn ask_parsed<T>(
        &mut self,
        route: u8,
        prop: u8,
        window: Duration,
        mut parse: impl FnMut(&[u8]) -> Option<T>,
    ) -> Option<T> {
        if !self.write_get(route, prop) {
            return None;
        }
        let allow_short = self.receiver_pid == M65_CABLE_PID;
        let deadline = Instant::now() + window;
        for _ in 0..48 {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let read_wait = remaining.min(Duration::from_millis(450));
            let raw = self.handle.read_raw(self.batch, read_wait)?;
            if let Some(val) = parse(&raw) {
                return Some(val);
            }
            // Stop immediately if the device explicitly rejected this property (`status != 0`).
            if let Some(reply) =
                parse_bragi_reply_for_route(&raw, route, self.numbered_input, allow_short)
                && reply.status != 0
            {
                return None;
            }
        }
        None
    }

    fn query_route(&mut self, route: u8, multi_slot: bool) -> Option<UsbReading> {
        let receiver_pid = self.receiver_pid;
        let numbered_input = self.numbered_input;

        // Query paired subdevice PID (`0x12`) on wireless subdevices (`route >= 0x09`) when either
        // multiple subdevices are online or the dongle is a shared Slipstream receiver.
        let sub_pid = if route >= BRAGI_ROUTE_SUB1
            && (multi_slot
                || receiver_pid == VIRTUOSO_SLIPSTREAM_PID
                || corsair_bragi_model(receiver_pid).is_none())
        {
            drain_corsair(self.handle, self.batch, 3, BRAGI_MSG_SIZE + 1);
            self.ask_raw(route, BRAGI_PROP_PRODUCT_ID, Duration::from_millis(220))
                .filter(|r| r.status == 0 && (0x0A00..=0x2FFF).contains(&r.u16_val))
                .map(|r| r.u16_val)
        } else {
            None
        };

        let resolved_model = sub_pid.and_then(corsair_bragi_model).or_else(|| {
            (!multi_slot)
                .then_some(receiver_pid)
                .and_then(corsair_bragi_model)
        });

        if let Some((_, Kind::Keyboard)) = resolved_model
            && any_keyboard_key_pressed()
        {
            return None;
        }

        drain_corsair(self.handle, self.batch, 3, BRAGI_MSG_SIZE + 1);
        let battery_window = if multi_slot {
            Duration::from_millis(650)
        } else {
            Duration::from_millis(1400)
        };
        let first = self.ask_parsed(route, BRAGI_PROP_BATTERY, battery_window, |raw| {
            parse_bragi_battery_for_route(raw, receiver_pid, route, numbered_input)
        })?;

        // Confirming battery read prevents cross-talk if iCUE / SignalRGB is polling another property.
        let second = self.ask_parsed(
            route,
            BRAGI_PROP_BATTERY,
            Duration::from_millis(400),
            |raw| parse_bragi_battery_for_route(raw, receiver_pid, route, numbered_input),
        );
        if let Some(confirmed) = second
            && confirmed != first
        {
            return None;
        }

        let charging = if supports_bragi_charge_prop(receiver_pid, sub_pid, multi_slot) {
            self.ask_parsed(
                route,
                BRAGI_PROP_CHARGE,
                Duration::from_millis(350),
                |raw| parse_bragi_charge_for_route(raw, receiver_pid, route, numbered_input),
            )
        } else {
            None
        };

        let slot_num = route.saturating_sub(BRAGI_ROUTE_DONGLE);
        let sub_key = if slot_num == 0 {
            String::new()
        } else {
            format!("sub{slot_num}")
        };
        let (name, kind) = match (resolved_model, sub_pid) {
            (Some((n, k)), _) => (n.to_owned(), k),
            (None, Some(pid)) => (format!("Corsair Slipstream (0x{pid:04X})"), Kind::Wireless),
            (None, None) => (
                format!("Corsair Slipstream Slot {slot_num}"),
                Kind::Wireless,
            ),
        };

        Some(UsbReading::slot(sub_key, name, kind, first, charging))
    }
}

fn query_corsair_bragi_collection(
    receiver: &UsbReceiver,
    col: &Collection,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let numbered_input = if col.supports_input(0x01) && !col.supports_input(0x00) {
        Some(true)
    } else if col.supports_input(0x00) && !col.supports_input(0x01) {
        Some(false)
    } else {
        None
    };

    let mut handle = col.open_read_write()?;
    drain_corsair(&mut handle, batch, 4, BRAGI_MSG_SIZE + 1);
    let mut session = BragiSession {
        handle: &mut handle,
        col,
        batch,
        receiver_pid: receiver.pid,
        numbered_input,
    };

    // Virtuoso SE / Slipstream Multipoint (`0x0A40`) dongle wake handshake.
    if receiver.pid == VIRTUOSO_SLIPSTREAM_PID {
        let _ = session.ask_raw(
            BRAGI_ROUTE_DONGLE,
            BRAGI_PROP_FIRMWARE,
            Duration::from_millis(200),
        );
        let _ = session.ask_raw(
            BRAGI_ROUTE_DONGLE,
            BRAGI_PROP_PRODUCT_ID,
            Duration::from_millis(200),
        );
        drain_corsair(session.handle, batch, 4, BRAGI_MSG_SIZE + 1);
    }

    // 1. On wireless Slipstream dongles, probe `PROP_SUBDEVICES (0x36)` on dongle endpoint `0x08`
    //    to discover all active subdevices `1..=7` (`0x09..=0x0F`).
    // HS80 仅查询 09/08 两条路径的电量和充电属性，不向接收器枚举子设备。
    if receiver.pid != HS80_RECEIVER_PID
        && !is_bragi_wired_pid(receiver.pid)
        && let Some(mask_reply) = session.ask_raw(
            BRAGI_ROUTE_DONGLE,
            BRAGI_PROP_SUBDEVICES,
            Duration::from_millis(200),
        )
        && mask_reply.status == 0
    {
        let slots = parse_bragi_subdevice_slots(mask_reply.u32_val);
        if slots.is_empty() {
            return None; // All paired wireless subdevices are currently offline.
        }
        let multi_slot = slots.len() > 1;
        let mut readings = Vec::with_capacity(slots.len());
        for slot in slots {
            if batch.remaining().is_none() {
                break;
            }
            let route = BRAGI_ROUTE_DONGLE | slot;
            if let Some(reading) = session.query_route(route, multi_slot) {
                readings.push(reading);
            }
        }
        return finalize_multi_slot_readings(readings);
    }

    // 2. Fallback when `PROP_SUBDEVICES` is unsupported or receiver is a direct USB cable.
    if receiver.pid == VIRTUOSO_SLIPSTREAM_PID {
        let _ = session.ask_raw(
            BRAGI_ROUTE_SUB1,
            BRAGI_PROP_PRODUCT_ID,
            Duration::from_millis(250),
        );
    }

    for &route in bragi_fallback_routes(receiver.pid) {
        if batch.remaining().is_none() {
            break;
        }
        if let Some(reading) = session.query_route(route, false) {
            return finalize_multi_slot_readings(vec![reading]);
        }
    }
    None
}

fn query_corsair_bragi(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (CORSAIR_VENDOR_PAGE, CORSAIR_CONTROL_USAGE)
                && matches!(c.input_len, 64 | 65)
                && matches!(c.output_len, 64 | 65)
        })
        .collect();
    cols.sort_by_key(|c| c.interface.unwrap_or(99));

    for col in cols {
        if batch.remaining().is_none() {
            break;
        }
        if let Some(readings) = query_corsair_bragi_collection(receiver, col, batch) {
            return Some(readings);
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

    fn hex_report(prefix_hex: &str, size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(size);
        for token in prefix_hex.split_whitespace() {
            out.push(u8::from_str_radix(token, 16).expect("valid hex byte"));
        }
        assert!(out.len() <= size);
        out.resize(size, 0);
        out
    }

    #[test]
    fn supports_asus_and_corsair_vids_only() {
        assert!(supports_vid(0x0B05));
        assert!(supports_vid(0x1B1C));
        assert!(!supports_vid(0x1532));
        assert!(!supports_vid(0x046D));
    }

    #[test]
    fn asus_12_07_parses_exact_and_stepped_replies_and_rejects_standby_or_error() {
        // Unprefixed hidapi reply (`12 07`, level at index 4, charging at index 9).
        let unprefixed = hex_report("12 07 00 00 57 00 00 00 00 01", 64);
        assert_eq!(
            parse_asus_12_07(&unprefixed, false),
            Some((87, true, false))
        );

        // Report-ID-0 prefixed reply (`00 12 07`, level at index 5, charging at index 10).
        let prefixed = hex_report("00 12 07 00 00 40 00 00 00 00 00", 65);
        assert_eq!(parse_asus_12_07(&prefixed, false), Some((64, false, false)));

        // 0% while charging is valid; 0% without charging is standby -> None.
        let zero_charging = hex_report("12 07 00 00 00 00 00 00 00 01", 64);
        assert_eq!(
            parse_asus_12_07(&zero_charging, false),
            Some((0, true, false))
        );
        let standby = hex_report("12 07 00 00 00 00 00 00 00 00", 64);
        assert_eq!(parse_asus_12_07(&standby, false), None);

        // Out of range (>100) rejected.
        let invalid = hex_report("12 07 00 00 65 00 00 00 00 00", 64);
        assert_eq!(parse_asus_12_07(&invalid, false), None);

        // Older 4-step ROG mice (`0..=4` -> `* 25%`, `approximate = true`).
        let stepped = hex_report("12 07 00 00 03 00 00 00 00 00", 64);
        assert_eq!(parse_asus_12_07(&stepped, true), Some((75, false, true)));
        let stepped_bad = hex_report("12 07 00 00 05 00 00 00 00 00", 64);
        assert_eq!(parse_asus_12_07(&stepped_bad, true), None);

        // Error frame `FF AA` detection.
        assert!(is_asus_error(&hex_report("FF AA 00 00", 64)));
        assert!(is_asus_error(&hex_report("00 FF AA 00", 65)));
        assert!(!is_asus_error(&unprefixed));
    }

    #[test]
    fn rog_omni_parses_pair_list_and_multi_slot_mouse_and_keyboard() {
        // Captured Morph 96 single-slot pair list from HaloBattery #340.
        let morph_pairs = hex_report("01 A0 00 01 00 EA 1C 02 04", 64);
        assert_eq!(parse_omni_pairs(&morph_pairs), vec![0x1CEA]);
        assert_eq!(
            omni_keyboard_info(0x1CEA),
            Some(("ROG Strix Morph 96 Wireless", 6))
        );

        // Two-slot pair list: Harpe Ace Mini (0x1B65) + Falchion RX Low Profile (0x1B06).
        let dual_pairs = hex_report("01 A0 00 02 00 65 1B 01 04 06 1B 02 04 00 00", 64);
        let pids = parse_omni_pairs(&dual_pairs);
        assert_eq!(pids, vec![0x1B65, 0x1B06]);
        assert_eq!(omni_mouse_name(pids[0]), Some("ROG Harpe Ace Mini"));
        assert_eq!(
            omni_keyboard_info(pids[1]),
            Some(("ROG Falchion RX Low Profile", 11))
        );

        // Omni mouse reply (`03 12 07`, level at byte 5, charging at byte 10).
        let mouse_reply = hex_report("03 12 07 00 00 4B 00 00 00 00 00", 64);
        assert_eq!(parse_omni_mouse(&mouse_reply), Some((75, false)));

        // Omni keyboard reply: Azoth family (level at byte 6, charging at byte 9).
        let azoth_reply = hex_report("02 12 01 00 00 00 5C 00 00 01", 64);
        assert_eq!(
            parse_omni_keyboard(&azoth_reply, AZOTH_PID),
            Some((92, Some(true)))
        );

        // Omni Falchion RX Low Profile reply (byte 6 is 0..10 gauge, byte 11 is exact %).
        let falchion_omni = hex_report("02 12 01 00 00 00 08 00 00 00 00 53", 64);
        assert_eq!(
            parse_omni_keyboard(&falchion_omni, 0x1B06),
            Some((83, Some(false)))
        );

        // Omni sleeping keyboard error (`02 FF AA`) and standby `0%` rejected.
        assert_eq!(
            parse_omni_keyboard(&hex_report("02 FF AA 00", 64), AZOTH_PID),
            None
        );
        assert_eq!(
            parse_omni_keyboard(&hex_report("02 12 01 00 00 00 00 00 00 00", 64), AZOTH_PID),
            None
        );

        // Sub-key normalization: 1 online device -> `sub_key == ""`, 2 online -> `"mouse"` & `"kb"`.
        let single = finalize_multi_slot_readings(vec![UsbReading::slot(
            "mouse",
            "ROG Harpe Ace Mini",
            Kind::Mouse,
            75,
            Some(false),
        )])
        .unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].sub_key, "");

        let dual = finalize_multi_slot_readings(vec![
            UsbReading::slot("mouse", "ROG Harpe Ace Mini", Kind::Mouse, 75, Some(false)),
            UsbReading::slot(
                "kb",
                "ROG Falchion RX Low Profile",
                Kind::Keyboard,
                83,
                Some(false),
            ),
        ])
        .unwrap();
        assert_eq!(dual[0].sub_key, "mouse");
        assert_eq!(dual[1].sub_key, "kb");
    }

    #[test]
    fn azoth_direct_and_omni_require_distinct_reports_and_known_pairs() {
        assert!(azoth_product(0x1A85, "Rog Azoth"));
        assert!(!azoth_product(0x1AD0, "ROG OMNI RECEIVER"));
        assert!(!azoth_product(0x1DBF, "ROG AZOTH"));
        let mut direct = hex_report("00 12 01 00 00 00 30 00 00 01", 65);
        assert_eq!(parse_omni_keyboard(&direct, 0x1A85), Some((48, Some(true))));
        assert_eq!(parse_omni_keyboard(&direct, 0x1EC3), None);
        direct[9] = 2;
        assert_eq!(parse_omni_keyboard(&direct, 0x1A85), None);
        let mut reply = hex_report("02 12 01 00 00 00 29 00 00 FF", 64);
        for pid in [
            0x1E0C, 0x1E5D, 0x1C12, 0x1EC3, 0x1DA0, 0x1DA4, 0x1C31, 0x1DF1, 0x1E3D, 0x1E3E, 0x1E05,
            0x1E41, 0x1E42, 0x1D6A,
        ] {
            assert_eq!(parse_omni_keyboard(&reply, pid), Some((41, None)));
        }
        reply[6] = 0;
        assert_eq!(parse_omni_keyboard(&reply, 0x1C12), None);
        let mut pairs = hex_report("01 A0 00 00 00 31 1C 00 00 52 1E", 64);
        assert_eq!(parse_omni_pairs(&pairs), [0x1C31, 0x1E52]);
        assert!(parse_omni_pairs(&pairs[..63]).is_empty());
        for pid in [0x1C31u16, 0x1DA0, 0xFFFE] {
            pairs[9..11].copy_from_slice(&pid.to_le_bytes());
            assert!(parse_omni_pairs(&pairs).is_empty());
        }
    }

    #[test]
    fn asus_wired_mouse_and_omni_paths_are_distinct() {
        for pid in [0x1B16, 0x1C0C, 0x1D4C, 0x1B63, 0x1B67] {
            assert!(matches!(asus_known_mouse(pid), Some((_, false))));
        }
        assert_eq!(asus_known_mouse(GLADIUS_IV_PID), None);
        let mut frame = hex_report("03 12 07 00 00 1B 00 00 00 00 01", 64);
        assert_eq!(parse_omni_mouse(&frame), Some((27, true)));
        assert_eq!(parse_omni_mouse(&frame[..63]), None);
        frame[5] = 0;
        assert_eq!(parse_omni_mouse(&frame), None);
    }

    #[test]
    fn pelta_rejects_sleep_error_and_unrelated_gearlink_frames() {
        let mut frame = hex_report("CC 12 07 00 00 09 3A", 64);
        assert_eq!(parse_rog_delta_ii_level(&frame), Some(58));
        assert_eq!(parse_rog_delta_ii_level(&frame[..6]), None);
        frame[3] = 9;
        assert_eq!(parse_rog_delta_ii_level(&frame), None);
        frame[3] = 0;
        for value in [0, 0xFE, 0xFF] {
            frame[6] = value;
            assert_eq!(parse_rog_delta_ii_level(&frame), None);
        }
        assert_eq!(parse_rog_delta_ii_charging(&frame), None);
    }

    #[test]
    fn hs80_receiver_checks_child_and_separates_charge_from_percent() {
        assert_eq!(bragi_fallback_routes(HS80_RECEIVER_PID), &[9, 8]);
        assert!(is_bragi_bare_pid(HS80_RECEIVER_PID));
        let level = |r: &[u8], route| {
            parse_bragi_battery_for_route(r, HS80_RECEIVER_PID, route, Some(true))
        };
        let state = |r: &[u8]| parse_bragi_charge_for_route(r, HS80_RECEIVER_PID, 9, Some(true));
        let mut raw = hex_report("01 01 02 00 9A 01", 64);
        assert_eq!(level(&raw, 9), Some(41));
        assert_eq!(level(&raw, 8), None);
        assert_eq!(level(&raw[..6], 9), None);
        assert_eq!(state(&raw), None);
        raw[4..6].copy_from_slice(&[1, 0]);
        assert_eq!(level(&raw, 9), None);
        assert_eq!(state(&raw), Some(true));
        raw[4] = 2;
        assert_eq!(state(&raw), Some(false));
        raw[4] = 3;
        assert_eq!(state(&raw), None);
        raw[4] = 0;
        assert_eq!(level(&raw, 9), None);
        raw[1] = 0;
        raw[4] = 120;
        assert_eq!(level(&raw, 8), Some(12));
        let mut compact = hex_report("01 02 00 21 02", 64);
        for route in [8, 9] {
            assert_eq!(level(&compact, route), Some(54));
        }
        compact[3..5].copy_from_slice(&[2, 0]);
        assert_eq!(state(&compact), Some(false));
        compact[2] = 5;
        assert_eq!(state(&compact), None);
    }

    #[test]
    fn rog_speednova_headsets_and_falchion_match_captured_vectors() {
        // 1. ROG Falchion Wireless (`0B05:193E`) vectors from `test_feedback_receivers.py`.
        let falchion_req = hex_report("00 12 01", 65);
        let falchion_reply = hex_report("00 12 01 00 00 00 08 00 00 01 00 4E", 65);
        assert_eq!(parse_rog_falchion(&falchion_req), None);
        assert_eq!(parse_rog_falchion(&falchion_req[1..]), None);
        assert_eq!(parse_rog_falchion(&falchion_reply), Some((78, Some(true))));
        assert_eq!(
            parse_rog_falchion(&falchion_reply[1..]),
            Some((78, Some(true)))
        );

        // 2. ROG Delta II (`0B05:1AFA`) vectors from `test_feedback_receivers.py`.
        let delta_offline = hex_report("CC 12 07 00 00 FF AA", 64);
        let delta_level = hex_report("CC 12 07 00 00 05 4F 1E 01 00", 64);
        assert_eq!(parse_rog_delta_ii_level(&delta_offline), None);
        assert_eq!(parse_rog_delta_ii_level(&delta_level), Some(79));
        assert_eq!(
            parse_rog_delta_ii_charging(&hex_report("CC 12 08 00 00 01", 64)),
            Some(true)
        );
        assert_eq!(
            parse_rog_delta_ii_charging(&hex_report("CC 12 08 00 00 00", 64)),
            Some(false)
        );
        assert_eq!(
            parse_rog_delta_ii_charging(&hex_report("CC 12 08 00 00 FF AA", 64)),
            None
        );

        // 3. ROG Cetra SpeedNova (`0B05:1AD3`) vectors from `test_feedback_receivers.py`.
        let cetra_offline = hex_report("CC 12 07 00 00 FF AA", 64);
        let cetra_level = hex_report("CC 12 07 00 00 05 50 42 11", 64);
        assert_eq!(parse_rog_cetra_level(&cetra_offline), None);
        // Left = 80%, Right = 66%, Case byte 0x11 ignored; overall = min(80, 66) = 66%.
        assert_eq!(
            parse_rog_cetra_level(&cetra_level),
            Some((66, Some(80), Some(66)))
        );
        let cetra_charge = hex_report("CC 12 08 00 00 02", 64);
        let mask = parse_rog_cetra_charging_mask(&cetra_charge).unwrap();
        assert_eq!(mask, 0x02);
        assert_ne!(mask & 0x03, 0);
        assert_eq!(mask & 0x01, 0);
        assert_ne!(mask & 0x02, 0);
        assert_eq!(
            parse_rog_cetra_charging_mask(&hex_report("CC 12 08 00 00 FF AA", 64)),
            None
        );
    }

    #[test]
    fn rog_strix_go_and_tuf_h3_voltage_curves_match_captured_measurements() {
        // Strix Go 2.4 (`0x1B` header): 3831 mV (0x0EF7) discharging -> 75%.
        let mut strix_75 = hex_report("FF 1B 00 00", 64);
        strix_75[9] = 0x03;
        strix_75[11..13].copy_from_slice(&3831u16.to_le_bytes());
        assert_eq!(parse_strix_go_reply(&strix_75), Some((75, false)));

        // Strix Go 2.4: 3897 mV while charging (0x0A) -> 3897 - 160 = 3737 mV -> 50%.
        let mut strix_chg = hex_report("FF 1B 00 00", 64);
        strix_chg[9] = 0x0A;
        strix_chg[11..13].copy_from_slice(&3897u16.to_le_bytes());
        assert_eq!(parse_strix_go_reply(&strix_chg), Some((50, true)));

        // Strix Go 2.4 error and offline frames rejected.
        assert_eq!(parse_strix_go_reply(&hex_report("FF FF AA", 64)), None);
        assert_eq!(parse_strix_go_reply(&hex_report("FF 00 00 00", 64)), None);

        // TUF Gaming H3 (`0x12` header): 3970 mV on battery (0x03) -> 100%, Some(false).
        let mut tuf_100 = hex_report("FF 12 05 FE 0C 04 1F 0B 01 03 05", 64);
        tuf_100[11..13].copy_from_slice(&3970u16.to_le_bytes());
        assert_eq!(parse_tuf_h3_reply(&tuf_100), Some((100, Some(false))));

        // TUF Gaming H3: 3916 mV on USB-C cable (0x05) -> 75%, Some(true).
        let mut tuf_75 = tuf_100.clone();
        tuf_75[9] = 0x05;
        tuf_75[11..13].copy_from_slice(&3916u16.to_le_bytes());
        assert_eq!(parse_tuf_h3_reply(&tuf_75), Some((75, Some(true))));

        // TUF Gaming H3: 0x0A Armoury Crate interleaved frame -> charging unknown (None).
        let mut tuf_0a = tuf_75.clone();
        tuf_0a[9] = 0x0A;
        assert_eq!(parse_tuf_h3_reply(&tuf_0a), Some((75, None)));

        // Filler voltage 0xFFFF rejected.
        let mut tuf_bad = tuf_100;
        tuf_bad[11..13].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(parse_tuf_h3_reply(&tuf_bad), None);
    }

    #[test]
    fn rog_raikiri_ii_gamepad_parses_level_and_charging() {
        let wireless = hex_report("B0 12 04 00 00 46 00 00 00 00 00", 64);
        assert_eq!(parse_raikiri_reply(&wireless), Some((70, false)));

        let charging = hex_report("B0 12 04 00 00 45 00 00 00 00 01", 64);
        assert_eq!(parse_raikiri_reply(&charging), Some((69, true)));

        let corrupt = hex_report("B0 12 04 00 00 65 00 00 00 00 00", 64);
        assert_eq!(parse_raikiri_reply(&corrupt), None);
    }

    #[test]
    fn corsair_bragi_parses_single_cable_and_multi_subdevice_frames() {
        // CompX Corsair mice must NOT match Corsair Bragi / headset tables.
        for compx_pid in [0x2B2A, 0x2B34, 0x2B35] {
            assert!(!is_corsair_bragi_target_pid(compx_pid));
            assert!(corsair_void_v2_name(compx_pid).is_none());
            assert!(corsair_void_legacy_name(compx_pid).is_none());
        }

        // Request builders.
        assert_eq!(
            bragi_framed_request(BRAGI_ROUTE_SUB1, BRAGI_PROP_BATTERY),
            [0x00, 0x09, 0x02, 0x0F]
        );
        assert_eq!(
            bragi_bare_request(BRAGI_ROUTE_SUB1, BRAGI_PROP_BATTERY),
            [0x02, 0x09, 0x02, 0x0F]
        );

        // Captured Dark Core RGB Pro SE (`01 02 00 26 02` -> 55%) & K65 PLUS (`01 02 00 E8 03` -> 100%).
        let dark_core = hex_report("01 02 00 26 02", 64);
        assert_eq!(
            parse_bragi_battery_for_route(&dark_core, 0x1B7F, BRAGI_ROUTE_SUB1, Some(false)),
            Some(55)
        );
        let k65 = hex_report("01 02 00 E8 03", 64);
        assert_eq!(
            parse_bragi_battery_for_route(&k65, 0x2B07, BRAGI_ROUTE_SUB1, Some(false)),
            Some(100)
        );

        // Captured M65 RGB Ultra receiver (`01 02 00 D4 03` -> 98%) & cable (`00 02 00 3E 03` -> 83%).
        let m65_rx = hex_report("01 02 00 D4 03", 64);
        assert_eq!(
            parse_bragi_battery_for_route(&m65_rx, M65_RECEIVER_PID, BRAGI_ROUTE_SUB1, Some(false)),
            Some(98)
        );
        let m65_cable_65 = hex_report("00 00 02 00 3E 03", 65);
        assert_eq!(
            parse_bragi_battery_for_route(
                &m65_cable_65,
                M65_CABLE_PID,
                BRAGI_ROUTE_DONGLE,
                Some(false)
            ),
            Some(83)
        );
        let m65_cable_stripped = hex_report("02 00 3E 03", 64);
        assert_eq!(
            parse_bragi_battery_for_route(
                &m65_cable_stripped,
                M65_CABLE_PID,
                BRAGI_ROUTE_DONGLE,
                Some(false)
            ),
            Some(83)
        );
        // M65 cable charge states: 1 -> true, 3 (full) -> false.
        assert_eq!(
            parse_bragi_charge_for_route(
                &hex_report("00 02 00 01 00", 64),
                M65_CABLE_PID,
                BRAGI_ROUTE_DONGLE,
                Some(false)
            ),
            Some(true)
        );
        assert_eq!(
            parse_bragi_charge_for_route(
                &hex_report("00 02 00 03 00", 64),
                M65_CABLE_PID,
                BRAGI_ROUTE_DONGLE,
                Some(false)
            ),
            Some(false)
        );

        // Captured Virtuoso SE / Slipstream (`01 01 02 00 2A 03` -> 81%) & Virtuoso XT cable.
        let virtuoso_se = hex_report("01 01 02 00 2A 03", 64);
        assert_eq!(
            parse_bragi_battery_for_route(
                &virtuoso_se,
                VIRTUOSO_SLIPSTREAM_PID,
                BRAGI_ROUTE_SUB1,
                Some(true)
            ),
            Some(81)
        );
        let xt_cable = hex_report("01 00 02 00 E8 03 00 00", 64);
        assert_eq!(
            parse_bragi_battery_for_route(
                &xt_cable,
                VIRTUOSO_XT_CABLE_PID,
                BRAGI_ROUTE_DONGLE,
                Some(true)
            ),
            Some(100)
        );

        // Multi-subdevice bitmask (`0x36`) & subdevice 2 (`route = 0x0A`, `child = 2`) parsing.
        assert_eq!(parse_bragi_subdevice_slots(0x00), Vec::<u8>::new());
        assert_eq!(parse_bragi_subdevice_slots(0x02), vec![1]);
        assert_eq!(parse_bragi_subdevice_slots(0x06), vec![1, 2]);
        assert_eq!(parse_bragi_subdevice_slots(0x0E), vec![1, 2, 3]);

        let sub2_unnumbered = hex_report("02 02 00 BC 02", 64);
        assert_eq!(
            parse_bragi_battery_for_route(&sub2_unnumbered, 0x1B7F, 0x0A, Some(false)),
            Some(70)
        );
        let sub2_numbered = hex_report("01 02 02 00 BC 02", 64);
        assert_eq!(
            parse_bragi_battery_for_route(
                &sub2_numbered,
                VIRTUOSO_SLIPSTREAM_PID,
                0x0A,
                Some(true)
            ),
            Some(70)
        );
        // Subdevice 1 notice/reply must never be accepted when waiting for subdevice 2.
        assert_eq!(
            parse_bragi_battery_for_route(&dark_core, 0x1B7F, 0x0A, Some(false)),
            None
        );

        // Subdevice PID (`0x12`) model lookup.
        assert_eq!(
            corsair_bragi_model(0x1BB5),
            Some(("Corsair M65 RGB Ultra Wireless", Kind::Mouse))
        );
        assert_eq!(
            corsair_bragi_model(0x1BB3),
            Some(("Corsair K100 Air Wireless", Kind::Keyboard))
        );
    }

    #[test]
    fn corsair_sabre_v3_hs80_void_v2_and_legacy_void_hs70_parsers() {
        // 1. SABRE v3 PRO (Slipstream V2, captured in HaloBattery #543: `01 00 01 02 00 84 03` -> 90%).
        let sabre_notice = hex_report("00 00 04 0D", 64);
        assert_eq!(
            parse_sabre_v3_reply(&sabre_notice, 0x01, BRAGI_CMD_GET),
            None
        );

        let sabre_reply = hex_report("01 00 01 02 00 84 03", 512);
        let (status, payload) = parse_sabre_v3_reply(&sabre_reply, 0x01, BRAGI_CMD_GET).unwrap();
        assert_eq!(status, 0);
        assert_eq!(parse_sabre_v3_level(payload), Some(90));
        assert_eq!(parse_sabre_v3_charge(&[1]), Some(true));
        assert_eq!(parse_sabre_v3_charge(&[2]), Some(false));
        assert_eq!(parse_sabre_v3_charge(&[3]), Some(false));

        // 2. HS80 RGB Wireless (USB target `0x08` and wireless target `0x09`).
        assert_eq!(
            parse_hs80_usb_battery(&hex_report("01 00 02 00 20 03", 64), 0x08),
            Some(80)
        );
        assert_eq!(
            parse_hs80_usb_battery(&hex_report("01 01 02 00 20 03", 64), 0x09),
            Some(80)
        );
        assert_eq!(
            parse_hs80_usb_battery(&hex_report("01 00 02 00 20 03", 64), 0x09),
            None
        );

        // 3. Void v2 Wireless (`01 01 02 00 2A 03` -> 81%, error status rejected).
        assert_eq!(
            parse_void_v2_level(&hex_report("01 01 02 00 2A 03", 64)),
            Some(81)
        );
        assert_eq!(parse_void_v2_level(&[1, 1, 2, 0, 42, 3]), None);
        assert_eq!(
            parse_void_v2_level(&hex_report("01 01 02 06 2A 03", 64)),
            None
        );
        assert_eq!(
            parse_void_v2_level(&hex_report("01 00 02 00 2A 03", 64)),
            None
        );

        // 4. Legacy Void / HS70 (`0xFFC5`, `64 00 <level|mic> B1 <status>`).
        assert_eq!(void_legacy_request(), [0xC9, 0x64]);
        // Mic boom bit 0x80 masked out: 0xD4 & 0x7F = 0x54 = 84%, status 1 = discharging.
        assert_eq!(
            parse_void_legacy(&[0x64, 0x00, 0xD4, 0xB1, 0x01]),
            Some((84, false))
        );
        // Status 4 = charging.
        assert_eq!(
            parse_void_legacy(&[0x64, 0x00, 50, 0xB1, 0x04]),
            Some((50, true))
        );
        // Status 0 = headset powered off -> None.
        assert_eq!(parse_void_legacy(&[0x64, 0x00, 80, 0xB1, 0x00]), None);
        assert_eq!(
            corsair_void_legacy_name(0x0A38),
            Some("Corsair HS70 Wireless")
        );
        assert_eq!(
            corsair_void_legacy_name(0x0A55),
            Some("Corsair Void Elite Wireless")
        );
    }
}
