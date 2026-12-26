//! MCHOSE (迈从) and Rapoo (雷柏) 2.4G USB wireless peripheral battery protocols.
//!
//! 迈从的同名设备可能使用不同主控，接收器也可能共用 VID/PID。
//! 雷柏 VT/MT 的被动通知与 MT760mini 的主动查询严格分开。

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_BUTTON_CAPS, HIDP_REPORT_TYPE, HidP_Feature, HidP_GetButtonCaps, HidP_Input, HidP_Output,
};

use super::compx_atk::{
    compx_kb_request as by_request, keyboard_13_transport, read_compx_keyboard,
};
use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{
            Collection, HIDP_STATUS_SUCCESS, HidHandle, any_keyboard_key_pressed, parse_hex_marker,
            process_running, strip_zero_report_id, sum_u8, xor_u8,
        },
    },
};

const VID_MCHOSE_A5: u16 = 0x2023;
const VID_REALTEK: u16 = 0x0BDA;
const VID_RAPOO: u16 = 0x24AE;
const VID_MCHOSE_V9_PRO: u16 = 0x291D;
const VID_MCHOSE_NEW: u16 = 0x3837;
const VID_MCHOSE_KB: u16 = 0x41E4;
const VID_MCHOSE_RTK: u16 = 0x5253;
const VID_YJX: u16 = 0xA8A5;

const M7_CMD_STATUS: u8 = 0x06;
const M7_SHORT_REPORT: u8 = 0x11;
const M7_SHORT_WIRE_LEN: usize = 21;
const M7_LONG_WIRE_LEN: usize = 65;
const M7_SETTLE: Duration = Duration::from_millis(120);

const A5_REPORT_LEN: usize = 65;
const A5_CMD_BATTERY: u8 = 0x83;

const MC_REPORT_ID: u8 = 0x4D;
const MC_REPORT_LEN: usize = 64;
const MC_HEADER_LEN: usize = 8;

const AUDIO_REPORT_ID: u8 = 0x55;
const AUDIO_REPORT_LEN: usize = 64;
const STATUS_DISCHARGING: u8 = 2;
const STATUS_CHARGING: u8 = 3;
const STATUS_FULL: u8 = 4;
const STATUS_ASLEEP: u8 = 26;

const KB_41E4_REPORT_ID: u8 = 0x13;
const KB_41E4_CMD_BATTERY: u8 = 0x4A;
const KB_41E4_REPORT_LEN: usize = 20;

const K99_WIRE_LEN: usize = 65;
const K99_FLAG_REQ: u8 = 0x55;
const K99_MAGIC_RESP: u8 = 0xAA;
const K99_CMD_CONFIG: u8 = 0x05;
const K99_READ_SIZE: u8 = 56;
const K99_PAYLOAD_AT: usize = 8;
const K99_BATTERY_AT: usize = 32;
const K99_REFRESH: Duration = Duration::from_secs(120);
const K99_RETRY: Duration = Duration::from_secs(30);

const A7_REFRESH: Duration = Duration::from_secs(60);
const A7_ACTIVITY_PROBE: Duration = Duration::from_millis(120);

const RAPOO_BA_REPORT_ID: u8 = 0xBA;
const RAPOO_BA_REPORT_LEN: usize = 32;

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        VID_MCHOSE_A5
            | VID_REALTEK
            | 0x05AC
            | 0x10D6
            | 0x3554
            | VID_RAPOO
            | VID_MCHOSE_V9_PRO
            | VID_MCHOSE_NEW
            | VID_MCHOSE_KB
            | VID_MCHOSE_RTK
            | VID_YJX
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let id = (receiver.vid, receiver.pid);
    if matches!(
        id,
        (VID_MCHOSE_KB, 0x2001 | 0x2004)
            | (VID_MCHOSE_NEW, 0x201B)
            | (0x05AC, 0x024F)
            | (0x3554, 0xFA09)
    ) {
        return query_by_keyboard(receiver, activity, batch).map(|r| vec![r]);
    }
    if !supports_vid(receiver.vid) || receiver.collections.iter().any(|c| (c.vid, c.pid) != id) {
        return None;
    }
    let reading = match id {
        (VID_MCHOSE_RTK, 0x1020 | 0x1021 | 0x100A | 0x100B | 0x0031)
        | (VID_MCHOSE_NEW, 0x100A | 0x100B | 0x1020 | 0x4015 | 0x4018 | 0x4019 | 0x4021..=0x4023) => {
            query_m7(receiver, batch, false)
        }
        (VID_REALTEK, 0x4762) | (VID_MCHOSE_KB, 0x1102) | (VID_MCHOSE_NEW, 0x1001 | 0x100C) => {
            query_m7(receiver, batch, true)
        }
        (VID_MCHOSE_A5, 0xF013 | 0xF015 | 0xF017..=0xF019 | 0xF024) => {
            query_mchose_a5(receiver, batch)
        }
        (VID_YJX, 0x2255) => query_mchose_yjx(receiver, activity, batch),
        (VID_MCHOSE_V9_PRO, 0x385D)
        | (VID_MCHOSE_NEW, 0x600A | 0x600D | 0x6045)
        | (0x10D6, 0xB011) => query_blk_headset(receiver, activity, batch),
        (VID_MCHOSE_NEW, _) => query_mchose_3837(receiver, activity, batch),
        (VID_RAPOO, _) => query_rapoo(receiver, activity, batch),
        _ => None,
    }?;
    Some(vec![reading])
}

fn collection_product_lower(col: &Collection, receiver: &UsbReceiver) -> String {
    if !col.product.trim().is_empty() {
        col.product_lower()
    } else {
        receiver
            .usb_product
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default()
    }
}

fn shared_product_lower(col: &Collection, receiver: &UsbReceiver) -> Option<String> {
    // 共用 PID 时产品名冲突须停止，不能把 G3 A 当 G7 跳过在线检查，或把 P1 当 V9 Pro。
    let name = collection_product_lower(col, receiver);
    receiver
        .collections
        .iter()
        .map(|c| c.product.trim())
        .chain(receiver.usb_product.as_deref().map(str::trim))
        .all(|other| other.is_empty() || other.eq_ignore_ascii_case(&name))
        .then_some(name)
}

fn unique_collection(
    collections: &[Collection],
    mut predicate: impl FnMut(&Collection) -> bool,
) -> Option<&Collection> {
    let mut iter = collections.iter().filter(|c| predicate(c));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn numbered_len(id: u8, max: usize, fields: impl IntoIterator<Item = (u8, u16)>) -> Option<usize> {
    // 混合报告每个 ID 必须对应一个完整数组，且最长的数组能解释集合最大长度。
    let mut lengths = [0usize; 256];
    let mut longest = 0;
    for (report, count) in fields {
        let len = &mut lengths[usize::from(report)];
        if report == 0 || count == 0 || *len != 0 {
            return None;
        }
        *len = usize::from(count) + 1;
        longest = longest.max(*len);
    }
    let len = lengths[usize::from(id)];
    (len > 0 && longest == max).then_some(len)
}

fn report_bytes(c: &Collection, direction: HIDP_REPORT_TYPE, id: u8) -> Option<usize> {
    let (max, supports): (_, fn(&Collection, u8) -> bool) = if direction == HidP_Input {
        (c.input_len, Collection::supports_input)
    } else if direction == HidP_Output {
        (c.output_len, Collection::supports_output)
    } else {
        (c.feature_len, Collection::supports_feature)
    };
    if !(2..=4096).contains(&max) || !supports(c, id) {
        return None;
    }
    // 集合最大长度只对单 ID 成立。11/12、BD/07 等混合集合按各自的字节数组核对。
    if !(0..=u8::MAX).any(|other| other != id && supports(c, other)) {
        return Some(max);
    }
    if id == 0 || supports(c, 0) {
        return None;
    }
    let (values, buttons) = super::reports::counts(c, direction)?;
    match (values, buttons) {
        (1..=64, 0) => {
            let fields = super::reports::values(c, direction, values)?;
            if fields.iter().any(|v| v.IsAlias || v.BitSize != 8) {
                return None;
            }
            numbered_len(id, max, fields.iter().map(|v| (v.ReportID, v.ReportCount)))
        }
        (0, 1..=64) => {
            // Realtek 固定 Usage 的 Data,Array 可能被 Windows 分类为按钮。
            let mut fields = vec![HIDP_BUTTON_CAPS::default(); usize::from(buttons)];
            let mut n = buttons;
            // SAFETY: n 不超过 fields 容量。
            if unsafe { HidP_GetButtonCaps(direction, fields.as_mut_ptr(), &mut n, c.preparsed()) }
                .0
                != HIDP_STATUS_SUCCESS
                || n != buttons
            {
                return None;
            }
            for v in &fields {
                if v.IsAlias || v.IsRange || v.BitField & 3 != 0 {
                    return None;
                }
                // SAFETY: 上面已排除 IsRange；固定用法的两个槽位应相同。
                let fixed = unsafe { v.Anonymous.NotRange };
                if fixed.Usage != fixed.Reserved1 {
                    return None;
                }
            }
            numbered_len(id, max, fields.iter().map(|v| (v.ReportID, v.ReportCount)))
        }
        _ => None,
    }
}

fn has_pair(c: &Collection, id: u8, len: usize) -> bool {
    (c.input_len, c.output_len) == (len, len)
        && report_bytes(c, HidP_Input, id) == Some(len)
        && report_bytes(c, HidP_Output, id) == Some(len)
}

fn mhub_running() -> bool {
    ["M HUB.exe", "MHub.exe", "MCHOSE HUB.exe"]
        .into_iter()
        .any(process_running)
}

// ---------------------------------------------------------------------------
// 1. MCHOSE Inverted Feature Status 0x06
// ---------------------------------------------------------------------------

fn m7_status_request() -> [u8; M7_SHORT_WIRE_LEN] {
    // 只有 20 字节正文取反。set_feature 按 Windows 集合最大长度补零，不发 12。
    let mut req = [0xFFu8; M7_SHORT_WIRE_LEN];
    req[0] = M7_SHORT_REPORT;
    req[1] = !M7_CMD_STATUS;
    req
}

fn parse_m7_status(status: &[u8], vid: u16, pid: u16) -> Option<(u8, Option<bool>, u16)> {
    if !matches!(status.len(), M7_SHORT_WIRE_LEN | M7_LONG_WIRE_LEN)
        || !status.starts_with(&[M7_SHORT_REPORT, !M7_CMD_STATUS])
    {
        return None;
    }
    let header = u16::from_le_bytes([!status[2], !status[3]]);
    let model = u16::from_le_bytes([!status[4], !status[5]]);
    // A5 V2 的主控标识与接收器 VID 可以不同；4762 还要核对鼠标自身的 PID。
    let valid = match (vid, pid) {
        (VID_REALTEK, 0x4762) => matches!(header, 1 | VID_REALTEK) && model == pid,
        (VID_MCHOSE_NEW, 0x100C) | (VID_MCHOSE_KB, 0x1102) => {
            matches!(header, 1 | VID_MCHOSE_RTK | VID_MCHOSE_KB | VID_MCHOSE_NEW)
        }
        (VID_MCHOSE_NEW, 0x1001) => matches!(header, VID_MCHOSE_RTK | VID_MCHOSE_NEW),
        _ => header == vid && matches!(vid, VID_MCHOSE_RTK | VID_MCHOSE_NEW),
    };
    let level = !status[11];
    if !valid || model == 0 || level > 100 {
        return None;
    }
    let charging = match !status[12] {
        0 => Some(false),
        1 => Some(true),
        _ if matches!(pid, 0x100C | 0x1102 | 0x4762) => Some(true),
        _ => None,
    };
    Some((level, charging, model))
}

fn ultra_name(vid: u16, pid: u16, product: &str) -> Option<&'static str> {
    match (vid, pid, product) {
        (VID_MCHOSE_NEW, 0x1001, "mchose k7 ultra") => Some("迈从 K7 Ultra"),
        (VID_MCHOSE_NEW, 0x100C, "mchose a5 v2 ultra")
        | (VID_MCHOSE_KB, 0x1102, "mchose a5 v2 ultra") => Some("迈从 A5 V2 Ultra"),
        (VID_MCHOSE_NEW, 0x100C, "a5 ultra")
        | (VID_REALTEK, 0x4762, "a5 ultra" | "mchose a5 ultra") => Some("迈从 A5 Ultra"),
        (VID_REALTEK, 0x4762, "g3 mouse 4k" | "mchose g3 ultra 4k") => Some("迈从 G3 Ultra 4K"),
        (VID_REALTEK, 0x4762, "g3 mouse 8k" | "mchose g3 ultra 8k") => Some("迈从 G3 Ultra 8K"),
        _ => None,
    }
}

fn query_m7(receiver: &UsbReceiver, batch: &Batch, confirm: bool) -> Option<UsbReading> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF01, 0x0001)
    })?;
    let name = if confirm {
        Some(ultra_name(
            receiver.vid,
            receiver.pid,
            &shared_product_lower(col, receiver)?,
        )?)
    } else {
        None
    };
    let declared = report_bytes(col, HidP_Feature, M7_SHORT_REPORT)?;
    if !matches!(col.feature_len, M7_SHORT_WIRE_LEN | M7_LONG_WIRE_LEN)
        || !matches!(declared, M7_SHORT_WIRE_LEN | M7_LONG_WIRE_LEN)
        || mhub_running()
    {
        return None;
    }
    let req = m7_status_request();
    let deadline = Instant::now() + Duration::from_secs(2);
    // 11/21 与 12/65 并存的接收器有的要求集合长度，有的只收 21 字节。
    // 仅在描述符证明短帧时缩短本次 I/O 缓冲区，不改变原集合，也不向 12 发命令。
    let mut endpoint = col.clone();
    let mut attempts = if confirm { 20 } else { 4 };
    let before_fallback = if confirm { 4 } else { 2 };
    loop {
        let mut handle = endpoint.open_read_write()?;
        let mut previous: Option<[u8; 11]> = None;
        let can_shorten = declared < endpoint.feature_len;
        let mut tried = 0;
        while attempts > 0 {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            attempts -= 1;
            tried += 1;
            if !handle.set_feature(batch, &req, remaining.min(Duration::from_millis(150))) {
                break;
            }
            if deadline.saturating_duration_since(Instant::now()) < M7_SETTLE
                || !batch.sleep(M7_SETTLE)
            {
                return None;
            }
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let reply = handle.get_feature(
                batch,
                M7_SHORT_REPORT,
                remaining.min(Duration::from_millis(150)),
            );
            let Some((level, charging, model, sig)) = reply.as_deref().and_then(|raw| {
                let (level, charging, model) = parse_m7_status(raw, receiver.vid, receiver.pid)?;
                Some((level, charging, model, raw[2..13].try_into().ok()?))
            }) else {
                previous = None;
                if can_shorten && tried >= before_fallback {
                    break;
                }
                continue;
            };
            // 连续两次身份、状态和电量都一致才接受；回显、超时会打断连续性。
            if !confirm || previous == Some(sig) {
                let mut reading = UsbReading::single(level, charging).with_kind(Kind::Mouse);
                if let Some(name) = name.or((model == 0x0031).then_some("MCHOSE M7 Ultra")) {
                    reading = reading.with_name(name);
                }
                return Some(reading);
            }
            previous = Some(sig);
        }
        if !can_shorten || attempts == 0 {
            return None;
        }
        batch.remaining()?;
        endpoint.feature_len = declared;
    }
}

// ---------------------------------------------------------------------------
// 2. MCHOSE A5 / AX5
// ---------------------------------------------------------------------------

fn a5_request() -> [u8; A5_REPORT_LEN] {
    let mut req = [0u8; A5_REPORT_LEN];
    req[3] = 2; // mouse route
    req[4] = 2; // length
    req[6] = A5_CMD_BATTERY;
    req
}

fn parse_a5_reply(data: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = strip_zero_report_id(data);
    if payload.len() < 8 || payload[0] != 0xA1 || payload[4] != 0 || payload[5] != A5_CMD_BATTERY {
        return None;
    }
    let charge = payload[6];
    let level = payload[7];
    (level <= 100).then_some((level, Some(charge != 0)))
}

fn query_a5_handle(handle: &mut HidHandle, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let req = a5_request();
    let deadline = Instant::now() + Duration::from_millis(500);
    for attempt in 0..8 {
        if Instant::now() >= deadline {
            break;
        }
        if matches!(attempt, 0 | 3) {
            if !handle.set_feature(batch, &req, Duration::from_millis(120)) {
                return None;
            }
            if !batch.sleep(Duration::from_millis(34)) {
                return None;
            }
        }
        if let Some(resp) = handle.get_feature(batch, 0, Duration::from_millis(120))
            && let Some(parsed) = parse_a5_reply(&resp)
        {
            return Some(parsed);
        }
        if !batch.sleep(Duration::from_millis(30)) {
            return None;
        }
    }
    None
}

fn query_mchose_a5(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if matches!(receiver.pid, 0xF017 | 0xF018 | 0xF024) {
        let col = unique_collection(&receiver.collections, |c| {
            c.usage_page == 0xFFFF && c.feature_len == A5_REPORT_LEN && c.supports_feature(0)
        })?;
        let name = match receiver.pid {
            0xF024 if collection_product_lower(col, receiver) == "mchose ax5 2.4g" => "迈从 AX5",
            0xF017 => "迈从 A5 Pro",
            0xF018 => "迈从 A5 Pro Max",
            _ => return None,
        };
        let (level, charging) = query_a5_handle(&mut col.open_read_write()?, batch)?;
        return Some(UsbReading::named(name, Kind::Mouse, level, charging));
    }
    // 1K receiver exposes two verified 0xFFFF collections; never touch 0xFFA0.
    let mut tried_any = false;
    for (iface, usage) in [(1u8, 1u16), (2u8, 0u16)] {
        let mut matches = receiver.collections.iter().filter(|c| {
            (c.interface, c.usage_page, c.usage) == (Some(iface), 0xFFFF, usage)
                && c.feature_len == A5_REPORT_LEN
                && c.supports_feature(0)
        });
        let Some(col) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            return None;
        }
        tried_any = true;
        if let Some(mut handle) = col.open_read_write()
            && let Some((level, charging)) = query_a5_handle(&mut handle, batch)
        {
            return Some(UsbReading::single(level, charging).with_kind(Kind::Mouse));
        }
    }
    if !tried_any
        && let Some(col) = unique_collection(&receiver.collections, |c| {
            c.usage_page == 0xFFFF && c.feature_len == A5_REPORT_LEN && c.supports_feature(0)
        })
        && let Some(mut handle) = col.open_read_write()
        && let Some((level, charging)) = query_a5_handle(&mut handle, batch)
    {
        return Some(UsbReading::single(level, charging).with_kind(Kind::Mouse));
    }
    None
}

// ---------------------------------------------------------------------------
// 3. MCHOSE M HUB 0x4D / 0x0900
// ---------------------------------------------------------------------------

fn mc_request() -> [u8; MC_REPORT_LEN] {
    let mut req = [0u8; MC_REPORT_LEN];
    req[..9].copy_from_slice(&[MC_REPORT_ID, 0x01, 0x01, 0x00, 0x00, 0x09, 0x00, 0x00, 0x08]);
    req
}

fn mc_payload(resp: &[u8]) -> Option<&[u8]> {
    if !(10..=MC_REPORT_LEN).contains(&resp.len()) {
        return None;
    }
    if resp[..2] != [MC_REPORT_ID, 0x01] || resp[2] > 1 || resp[4..6] != [0x00, 0x09] {
        return None;
    }
    let len = usize::from(resp[3]);
    let end = MC_HEADER_LEN + len;
    // 标志 1 在正文后附 XOR，标志 0 没有校验字节。
    let tail = end + usize::from(resp[2]);
    if len == 0 || tail > resp.len() {
        return None;
    }
    if (resp[2] == 1 && resp[end] != xor_u8(&resp[2..end])) || resp[tail..].iter().any(|&b| b != 0)
    {
        return None;
    }
    Some(&resp[MC_HEADER_LEN..end])
}

fn parse_mc_info(resp: &[u8]) -> Option<(u8, bool)> {
    let payload = mc_payload(resp)?;
    if payload.len() < 14
        || payload[..2] != [0x37, 0x38]
        || payload[10] == 0
        || payload[11] > 2
        || !(1..=100).contains(&payload[12])
    {
        return None;
    }
    Some((payload[12], payload[11] == 1))
}

fn parse_mc_mouse(resp: &[u8], v7_pro: bool) -> Option<(u8, bool)> {
    if resp.len() != MC_REPORT_LEN {
        return None;
    }
    let reading = parse_mc_info(resp)?;
    // V7 Pro 仅有 403E 在线、满电的 16 字节状态页证实了状态 02。
    if v7_pro
        && resp[19] == 2
        && !(resp[2..4] == [1, 16]
            && resp[6..8] == [0, 0]
            && resp[10..12] == [0x3E, 0x40]
            && resp[18] == 1
            && reading.0 == 100)
    {
        return None;
    }
    Some(reading)
}

fn mchose_v3_mouse_name(pid: u16, product_lower: &str) -> Option<&'static str> {
    match (pid, product_lower) {
        (0x101D, "mchose v7 pro") => Some("迈从 V7 Pro"),
        (0x1016, "mchose v7") => Some("迈从 V7"),
        (0x1016, "mchose g3 v3") => Some("迈从 G3 V3"),
        // 多款鼠标共用这些接收器，空产品串不推断具体型号。
        (0x1014 | 0x101C, "") => Some("迈从 V3 鼠标接收器"),
        (0x1016, "") => Some("迈从 V3 1K 鼠标接收器"),
        (0x1018, "") => Some("迈从 V3 8K 鼠标接收器"),
        (0x1014 | 0x1018, "mchose a5 v3 ultra+(3955)") => Some("迈从 A5 V3 Ultra+(3955)"),
        (0x1014 | 0x1018, "mchose a7 v3") => Some("迈从 A7 V3"),
        (0x1014 | 0x1018, "mchose a7 v3 ultra+") => Some("迈从 A7 V3 Ultra+"),
        (0x1014 | 0x1018, "mchose a7 v3 ultra") => Some("迈从 A7 V3 Ultra"),
        (0x1014 | 0x1018, "mchose a7 v3 pro") => Some("迈从 A7 V3 Pro"),
        (0x1014 | 0x1018, "mchose a7 v3 pro+") => Some("迈从 A7 V3 Pro+"),
        (0x1014 | 0x1018, "mchose a7 v3-x") => Some("迈从 A7 V3-X"),
        (0x1014 | 0x1018, "mchose a7 v3 magnetic") => Some("迈从 A7 V3 Magnetic"),
        (0x1014 | 0x1018, "mchose k5 ultra") => Some("迈从 K5 Ultra"),
        (0x1014 | 0x1018, "mchose k5 pro") => Some("迈从 K5 Pro"),
        (0x1014 | 0x1018, "mchose k7 v2 ultra+") => Some("迈从 K7 V2 Ultra+"),
        (0x1014 | 0x1018, "mchose k7 v2 ultra") => Some("迈从 K7 V2 Ultra"),
        (0x1014 | 0x1018, "mchose k7 v2 pro+") => Some("迈从 K7 V2 Pro+"),
        (0x1014 | 0x1018, "mchose k7 v2 pro") => Some("迈从 K7 V2 Pro"),
        (0x1014 | 0x1018, "mchose r7 ultra") => Some("迈从 R7 Ultra"),
        _ => None,
    }
}

#[derive(Default)]
struct A7ActivityState {
    sample: Option<(u8, bool)>,
    sampled_at: Option<Instant>,
}

fn read_mc_status(col: &Collection, batch: &Batch) -> Option<(u8, bool)> {
    let mut handle = col.open_read_write()?;
    let req = mc_request();
    let deadline = Instant::now() + Duration::from_millis(1500);
    'send: for attempt in 0..3 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(30)) {
            return None;
        }
        let _ = handle.flush_queue();
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if !handle.write(batch, &req, remaining.min(Duration::from_millis(250))) {
            return None;
        }
        for _ in 0..16 {
            let resp = handle.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
            if resp.len() == MC_REPORT_LEN
                && let Some(payload) = mc_payload(&resp)
            {
                // 仅 V7 Pro 的显式忙碌允许重发；失联或休眠时不继续唤醒。
                if col.pid == 0x101D && payload[0] == 0xFF {
                    continue 'send;
                }
                return parse_mc_mouse(&resp, col.pid == 0x101D);
            }
        }
        break;
    }
    None
}

fn query_a7_activity_gated(
    receiver: &UsbReceiver,
    col: &Collection,
    device_name: &str,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let key = format!("{}#mchose_a7", receiver.instance);
    let now = Instant::now();
    {
        let state = activity.state_mut::<A7ActivityState>(&key);
        if let (Some((level, charging)), Some(at)) = (state.sample, state.sampled_at)
            && now.saturating_duration_since(at) < A7_REFRESH
        {
            return Some(UsbReading::named(
                device_name,
                Kind::Mouse,
                level,
                Some(charging),
            ));
        }
    }
    // 易被轮询唤醒的接收器仅在检测到本机鼠标活动后读取。
    if !activity.wait_mouse_activity(receiver, batch, A7_ACTIVITY_PROBE) {
        return None;
    }
    let (level, charging) = read_mc_status(col, batch)?;
    let state = activity.state_mut::<A7ActivityState>(&key);
    state.sample = Some((level, charging));
    state.sampled_at = Some(Instant::now());
    Some(UsbReading::named(
        device_name,
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

fn find_verified_mc_control(receiver: &UsbReceiver) -> Option<&Collection> {
    let mut primary = receiver
        .collections
        .iter()
        .filter(|c| (c.usage_page, c.usage) == (0xFF01, 1));
    let first = primary.next();
    if primary.next().is_some() {
        return None;
    }
    // 仅 1018 在主集合不存在或明确装不下 4D/64 时可改走 00C4；长度未知时停止。
    let col = if receiver.pid == 0x1018
        && first.is_none_or(|c| {
            (2..=4096).contains(&c.input_len)
                && (2..=4096).contains(&c.output_len)
                && (c.input_len < MC_REPORT_LEN
                    || c.output_len < MC_REPORT_LEN
                    || c.unique_input_id().is_some_and(|id| id != MC_REPORT_ID)
                    || c.unique_output_id().is_some_and(|id| id != MC_REPORT_ID))
        }) {
        unique_collection(&receiver.collections, |c| {
            (c.usage_page, c.usage) == (0xFF0B, 0x00C4)
        })?
    } else {
        first?
    };
    ((receiver.pid != 0x101D || col.interface == Some(2))
        && has_pair(col, MC_REPORT_ID, MC_REPORT_LEN))
    .then_some(col)
}

fn query_mchose_v3(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = find_verified_mc_control(receiver)?;
    let prod = shared_product_lower(col, receiver)?;
    if mhub_running() {
        return None;
    }
    let name = match receiver.pid {
        0x1014 | 0x1016 | 0x1018 | 0x101D => mchose_v3_mouse_name(receiver.pid, &prod)?,
        0x101C if prod.is_empty() => mchose_v3_mouse_name(receiver.pid, &prod)?,
        _ if prod.starts_with("mchose ")
            && !col.product.is_empty()
            && receiver
                .collections
                .iter()
                .any(|c| (c.usage_page, c.usage) == (1, 2)) =>
        {
            col.product.trim()
        }
        _ => return None,
    };
    if matches!(receiver.pid, 0x1014 | 0x1018) && prod != "mchose k7 v2 ultra+" {
        return query_a7_activity_gated(receiver, col, name, activity, batch);
    }
    let (level, charging) = read_mc_status(col, batch)?;
    Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)))
}

fn decode_mchose_1015_keyboard(reply: &[u8], is_g87: bool) -> Option<(u8, bool)> {
    if reply.len() != MC_REPORT_LEN || reply[2] != 1 {
        return None;
    }
    let identity = reply.get(MC_HEADER_LEN..MC_HEADER_LEN + 4)?;
    let trimmed = if identity == [0x37, 0x38, 0x29, 0x20] {
        if !is_g87 || reply[3] != 20 {
            return None;
        }
        // G87 V3 的 2029 状态页在 XOR 校验位后可能残留旧数据。
        let end = MC_HEADER_LEN + usize::from(reply[3]) + 1;
        reply.get(..end)?
    } else if identity == [0x37, 0x38, 0x23, 0x20] {
        reply
    } else {
        return None;
    };
    let payload = mc_payload(trimmed)?;
    if payload.len() < 20 || payload[10] == 0 {
        return None;
    }
    parse_mc_info(trimmed)
}

fn mchose_1015_model_name(product_lower: &str) -> Option<&'static str> {
    match product_lower {
        "mchose k87 v3 2.4g" => Some("迈从 K87 V3"),
        "mchose g98 v3 2.4g" => Some("迈从 G98 V3"),
        "mchose g87 v3 2.4g" => Some("迈从 G87 V3"),
        _ => None,
    }
}

fn qhw_request(sequence: u8) -> [u8; 9] {
    [MC_REPORT_ID, 1, 3, 0, 4, 9, 0, sequence, 0x0E ^ sequence]
}

fn parse_qhw_reply(reply: &[u8], sequence: u8) -> Option<(u8, bool)> {
    // QHW 的响应校验算法未确认，按命令、业务码和逐次递增的序号配对。
    if reply.len() < 11
        || reply[..8] != [MC_REPORT_ID, 1, 3, 2, 4, 9, 0, sequence]
        || reply[8] > 2
        || !(1..=100).contains(&reply[9])
    {
        return None;
    }
    Some((reply[9], reply[8] == 1))
}

fn query_mchose_1015_kb(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF80, 0x0001)
    })?;
    let prod = collection_product_lower(col, receiver);
    let name = mchose_1015_model_name(&prod)?;
    let is_g87 = prod == "mchose g87 v3 2.4g";

    if !(11..=4096).contains(&col.input_len)
        || !(9..=4096).contains(&col.output_len)
        || col.unique_input_id() != Some(MC_REPORT_ID)
        || col.supports_output(0)
        || col.unique_output_id() != Some(MC_REPORT_ID)
        || any_keyboard_key_pressed()
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    // 保留已验证的 64 字节 0900 路径；静默时才尝试同集合的 QHW 电量页。
    if (col.input_len, col.output_len) == (MC_REPORT_LEN, MC_REPORT_LEN)
        && let Some(reply) =
            handle.write_read_until(batch, &mc_request(), Duration::from_millis(300), |raw| {
                raw.starts_with(&[MC_REPORT_ID, 1, 1, 20, 0, 9])
                    .then(|| decode_mchose_1015_keyboard(raw, is_g87))
            })
    {
        let (level, charging) = reply?;
        return Some(UsbReading::named(
            name,
            Kind::Keyboard,
            level,
            Some(charging),
        ));
    }
    if any_keyboard_key_pressed() {
        return None;
    }
    let seq = activity.state_mut::<u8>(&format!("{}#qhw", receiver.instance));
    let sequence = *seq;
    *seq = seq.wrapping_add(1);
    let (level, charging) = handle.write_read_until(
        batch,
        &qhw_request(sequence),
        Duration::from_millis(400),
        |raw| {
            if raw.len() != col.input_len {
                return None;
            }
            parse_qhw_reply(raw, sequence)
        },
    )?;
    Some(UsbReading::named(
        name,
        Kind::Keyboard,
        level,
        Some(charging),
    ))
}

// ---------------------------------------------------------------------------
// 4. MCHOSE YJX Family: G3 A (A8A5:2255), G7 (A8A5:2255), G3 V2 (3837:4245)
// ---------------------------------------------------------------------------

fn yjx_online_request() -> [u8; 65] {
    let mut req = [0u8; 65];
    req[1] = 0x55;
    req[2] = 0xED;
    req
}

fn yjx_battery_request() -> [u8; 65] {
    let mut req = [0u8; 65];
    req[1..9].copy_from_slice(&[0x55, 0x30, 0xA5, 0x0B, 0x2E, 0x01, 0x01, 0x01]);
    req
}

fn parse_yjx_g7(resp: &[u8]) -> Option<(u8, bool)> {
    if resp.len() != 64 || !resp.starts_with(&[0xAA, 0x30]) {
        return None;
    }
    yjx_level(resp)
}

fn yjx_level(resp: &[u8]) -> Option<(u8, bool)> {
    let level = *resp.get(8)?;
    let charging = *resp.get(9)? == 1;
    // G7 进入省电后仍会回复 0，不能把这个值压进中位数窗口。
    (level <= 100 && (level > 0 || charging)).then_some((level, charging))
}

fn parse_eweadn_freq_a(resp: &[u8]) -> Option<(u8, bool)> {
    if resp.len() != 64 {
        return None;
    }
    // 部分固件在消息前多带一个字节；回显可能只替换了帧头。
    let body = [resp, &resp[1..]]
        .into_iter()
        .find(|b| matches!(b[..2], [0xAA | 0xF0, 0x30]))?;
    if body[2..8] == [1, 0x0B, 0x2E, 1, 1, 1] {
        return None;
    }
    yjx_level(body)
}

fn parse_yjx_gated_battery(resp: &[u8]) -> Option<(u8, Option<bool>)> {
    if resp.len() != 64 || !resp.starts_with(&[0xAA, 0x30]) || !(1..=100).contains(&resp[8]) {
        return None;
    }
    let charging = match resp[9] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some((resp[8], charging))
}

fn parse_g3_4245(resp: &[u8]) -> Option<(u8, bool)> {
    let (level, charging) = parse_yjx_gated_battery(resp)?;
    // 4245 的 M HUB 电量按最近的 10% 档位显示，最低一档为 10%。
    Some((((level + 5) / 10).max(1) * 10, charging?))
}

fn yjx_online(vid: u16, resp: &[u8]) -> bool {
    // 两款 G3 A 的接收器使用相同命令，只有 3837:4245 还接受状态 00。
    resp.len() == 64
        && resp.starts_with(&[0xAA, 0xED])
        && matches!((vid, resp[8]), (VID_MCHOSE_NEW, 0 | 2) | (VID_YJX, 2))
}

#[derive(Default)]
struct G7Smoother {
    samples: VecDeque<u8>,
    seen_at: Option<Instant>,
    sample_at: Option<Instant>,
    startup_80: u8,
    eighty_at: Option<Instant>,
    low: Option<(u8, Instant)>,
}

impl G7Smoother {
    fn median_val(&self) -> Option<f64> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted: Vec<u8> = self.samples.iter().copied().collect();
        sorted.sort_unstable();
        let mid = sorted.len() / 2;
        if sorted.len().is_multiple_of(2) {
            Some((f64::from(sorted[mid - 1]) + f64::from(sorted[mid])) / 2.0)
        } else {
            Some(f64::from(sorted[mid]))
        }
    }

    fn push_sample(&mut self, value: u8, now: Instant) {
        if self.samples.len() == 5 {
            self.samples.pop_front();
        }
        self.samples.push_back(value);
        self.sample_at = Some(now);
    }

    fn smooth(&mut self, level: u8, charging: bool, now: Instant) -> Option<u8> {
        if charging
            || self
                .seen_at
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(600))
        {
            self.samples.clear();
            self.sample_at = None;
            self.startup_80 = 0;
            self.eighty_at = None;
            self.low = None;
        }
        self.seen_at = Some(now);

        if charging {
            self.push_sample(level, now);
        } else if level == 80 && self.samples.is_empty() {
            if self
                .eighty_at
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(5))
            {
                self.startup_80 = self.startup_80.saturating_add(1);
                self.eighty_at = Some(now);
                if self.startup_80 >= 5 {
                    self.push_sample(80, now);
                }
            }
        } else {
            self.startup_80 = 0;
            self.eighty_at = None;
            let centre = self.median_val();
            if level == 80 && centre.is_some_and(|c| (c - 80.0).abs() >= 10.0) {
                self.low = None;
            } else if self
                .sample_at
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(5))
            {
                if let Some(c) = centre
                    && c - f64::from(level) > 20.0
                {
                    if let Some((pending_lvl, pending_at)) = self.low
                        && pending_lvl.abs_diff(level) <= 5
                        && now.saturating_duration_since(pending_at) >= Duration::from_secs(5)
                    {
                        self.samples.clear();
                        self.samples.push_back(pending_lvl);
                        self.low = None;
                    } else {
                        self.low = Some((level, now));
                    }
                } else {
                    self.low = None;
                }
                self.push_sample(level, now);
            } else if let Some((pending_lvl, _)) = self.low
                && (centre.is_none_or(|c| c - f64::from(level) <= 20.0)
                    || pending_lvl.abs_diff(level) > 5)
            {
                self.low = None;
            }
        }
        self.median_val().map(|m| m.round() as u8)
    }
}

fn read_yjx_exchange(
    handle: &mut HidHandle,
    batch: &Batch,
    request: &[u8; 65],
    max_reads: usize,
    deadline: Instant,
    mut matches_frame: impl FnMut(&[u8]) -> bool,
) -> Option<Vec<u8>> {
    let _ = handle.flush_queue();
    let timeout = deadline
        .checked_duration_since(Instant::now())?
        .min(Duration::from_millis(250));
    if !handle.write(batch, request, timeout) {
        return None;
    }
    for _ in 0..max_reads {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_raw(batch, remaining)?;
        if reply.len() == 65 && reply[0] == 0 && matches_frame(&reply[1..]) {
            return Some(reply[1..].to_vec());
        }
    }
    None
}

fn yjx_model(vid: u16, product: &str) -> Option<&'static str> {
    match (vid, product) {
        (VID_MCHOSE_NEW | VID_YJX, "mchose g3 a") => Some("MCHOSE G3 A"),
        (VID_MCHOSE_NEW, "mchose g3 v2") => Some("MCHOSE G3 V2"),
        (VID_MCHOSE_NEW, "mchose g3 v2 pro") => Some("MCHOSE G3 V2 Pro"),
        (VID_YJX, "mchose g7") => Some("MCHOSE G7"),
        (VID_YJX, "eweadn x23se") => Some("EWEADN X23SE"),
        (VID_YJX, "eweadn x23") => Some("EWEADN X23"),
        (VID_YJX, "eweadn x23max") => Some("EWEADN X23MAX"),
        (VID_YJX, "eweadn x23 carbon") => Some("EWEADN X23 Carbon"),
        (VID_YJX, "eweadn x23l carbon") => Some("EWEADN X23L Carbon"),
        _ => None,
    }
}

fn query_mchose_yjx(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    // A8A5:2255 还用于返回固定 100% 的 F0/64 固件，只允许无编号的双向 65 字节集合。
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF01, 0x0010)
    })?;
    let product = shared_product_lower(col, receiver)?;
    let name = yjx_model(receiver.vid, &product)?;
    if !has_pair(col, 0, 65)
        || (receiver.vid == VID_MCHOSE_NEW
            && (col.interface.is_none() || parse_hex_marker(&col.path, "&mi_") != col.interface))
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let deadline = Instant::now() + Duration::from_millis(550);
    if product == "mchose g7" || product.starts_with("eweadn ") {
        let mut req = yjx_battery_request();
        let g7 = product == "mchose g7";
        if !g7 {
            req[3] = 1;
        }
        let (raw_level, charging) =
            handle.write_read_until(batch, &req, Duration::from_millis(500), |raw| {
                let body = raw.strip_prefix(&[0])?;
                if g7 {
                    parse_yjx_g7(body)
                } else {
                    parse_eweadn_freq_a(body)
                }
            })?;
        let level = if g7 {
            activity
                .state_mut::<G7Smoother>(&format!("{}#mchose_g7", receiver.instance))
                .smooth(raw_level, charging, Instant::now())?
        } else {
            raw_level
        };
        return Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)));
    }
    let online = read_yjx_exchange(
        &mut handle,
        batch,
        &yjx_online_request(),
        5,
        deadline,
        |r| r.starts_with(&[0xAA, 0xED]),
    )?;
    if !yjx_online(receiver.vid, &online) {
        return None;
    }
    let reply = read_yjx_exchange(
        &mut handle,
        batch,
        &yjx_battery_request(),
        5,
        deadline,
        |r| r.starts_with(&[0xAA, 0x30]),
    )?;
    if receiver.vid == VID_MCHOSE_NEW {
        let (level, charging) = parse_g3_4245(&reply)?;
        return Some(
            UsbReading::named(name, Kind::Mouse, level, Some(charging)).with_approximate(true),
        );
    }
    let (level, charging) = parse_yjx_gated_battery(&reply)?;
    Some(UsbReading::named(name, Kind::Mouse, level, charging))
}

// ---------------------------------------------------------------------------
// 5. MCHOSE BLK / MC headsets
// ---------------------------------------------------------------------------

fn status_55_request() -> [u8; AUDIO_REPORT_LEN] {
    let mut req = [0u8; AUDIO_REPORT_LEN];
    req[0] = AUDIO_REPORT_ID;
    req[1] = 0x65;
    req[2] = 0x01;
    req
}

fn parse_status_55(resp: &[u8], allow_full: bool) -> Option<(Option<u8>, bool)> {
    if resp.len() != AUDIO_REPORT_LEN
        || !resp.starts_with(&[AUDIO_REPORT_ID, 0x65])
        || resp == status_55_request()
    {
        return None;
    }
    let level = resp[2];
    // 外接电源时百分比可能固定；仅原版 V9 Pro 的 04/100 能确认已充满。
    match resp[3] {
        STATUS_DISCHARGING if level <= 100 => Some((Some(level), false)),
        0 | STATUS_CHARGING => Some((None, true)),
        STATUS_FULL if allow_full => Some(((level == 100).then_some(level), false)),
        _ => None,
    }
}

fn blk_firmware_ok(reply: &[u8], minimum: u8) -> Option<bool> {
    if reply.len() != AUDIO_REPORT_LEN
        || !reply.starts_with(&[0xAA, 1])
        || (reply[2] == 1 && reply[3..].iter().all(|&b| b == 0))
    {
        return None;
    }
    // 四字节按十进制拼接；门槛只有 0006 和 0008，前三位非零时必已满足。
    Some(reply[2..5] != [0; 3] || reply[5] >= minimum)
}

fn read_blk_firmware(receiver: &UsbReceiver, batch: &Batch, minimum: u8) -> Option<bool> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF22, 1)
    })?;
    if col.feature_len != AUDIO_REPORT_LEN
        || !col.supports_feature(0xAA)
        || (0..=u8::MAX).any(|id| id != 0xAA && col.supports_feature(id))
    {
        return None;
    }
    // AA/01 只读接收器版本；不访问升级通道。
    let mut req = [0; AUDIO_REPORT_LEN];
    req[..3].copy_from_slice(&[0xAA, 1, 1]);
    let mut handle = col.open_read_write()?;
    if !handle.set_feature(batch, &req, Duration::from_millis(200))
        || !batch.sleep(Duration::from_millis(300))
    {
        return None;
    }
    blk_firmware_ok(
        &handle.get_feature(batch, 0xAA, Duration::from_millis(200))?,
        minimum,
    )
}

fn blk_model(pid: u16, product: &str) -> Option<&'static str> {
    match (pid, product) {
        // 385D 还分配给不支持电量的 S9 Pro / G9 / V9，不能仅按 PID 探测。
        (0x385D, "mchose v9 pro" | "") => Some("MCHOSE V9 Pro"),
        (0x385D, "mchose g9 pro") => Some("MCHOSE G9 Pro"),
        (0x600A, "mchose v9 turbo+" | "") => Some("MCHOSE V9 Turbo+"),
        (0x600D, "mchose v9 turbo") => Some("MCHOSE V9 Turbo"),
        (0x6045, "mchose x9") => Some("MCHOSE X9"),
        // Actions 同一 PID 还用于 S9 Gaming Headset；仅 VK S1 全名可查 55/65。
        (0xB011, "valkyrie vk s1" | "vk s1") => Some("Valkyrie VK S1"),
        _ => None,
    }
}

fn query_blk_headset(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF90, 1)
    })?;
    let product = if matches!(receiver.vid, VID_MCHOSE_V9_PRO | 0x10D6) {
        shared_product_lower(col, receiver)?
    } else {
        collection_product_lower(col, receiver)
    };
    let name = blk_model(receiver.pid, &product)?;
    if !has_pair(col, AUDIO_REPORT_ID, AUDIO_REPORT_LEN) {
        return None;
    }
    if receiver.vid == VID_MCHOSE_V9_PRO {
        let minimum = if product == "mchose g9 pro" { 6 } else { 8 };
        // 同一接收器只查一次版本，版本未知仍允许 55/65，批次取消则下轮重试。
        let allowed = activity.state_mut::<Option<bool>>(&format!(
            "{}#blk#{}#{minimum}",
            receiver.instance, col.path
        ));
        if allowed.is_none() {
            let result = read_blk_firmware(receiver, batch, minimum);
            batch.remaining()?;
            *allowed = Some(result.unwrap_or(true));
        }
        if *allowed == Some(false) {
            return None;
        }
    }
    let mut handle = col.open_read_write()?;
    handle.write_read_until(
        batch,
        &status_55_request(),
        Duration::from_millis(750),
        |raw| {
            if raw.len() == AUDIO_REPORT_LEN
                && raw.starts_with(&[AUDIO_REPORT_ID, 0x65])
                && raw[3] == STATUS_ASLEEP
            {
                return Some(None);
            }
            let (level, charging) = parse_status_55(raw, product == "mchose v9 pro")?;
            // Turbo+ 在底座上也可能报 02，无法据此排除充电。
            let charging = (charging || receiver.pid != 0x600A).then_some(charging);
            let mut reading = UsbReading::named(name, Kind::Headphones, raw[2], charging);
            reading.battery = level;
            Some(Some(reading))
        },
    )?
}

fn v9_pro2_request() -> [u8; AUDIO_REPORT_LEN] {
    let mut req = [0u8; AUDIO_REPORT_LEN];
    req[..8].copy_from_slice(&[AUDIO_REPORT_ID, 0xAA, 0x01, 0x00, 0x01, 0x00, 0x01, 0x0B]);
    req
}

fn matches_v9_pro2_frame(frame: &[u8]) -> bool {
    if frame.len() != AUDIO_REPORT_LEN
        || frame[..3] != [AUDIO_REPORT_ID, 0xAA, 0x01]
        || !matches!(frame[5..8], [0, 1, 0x0B] | [0, 4, 0x22])
        || frame[4] < 3
    {
        return false;
    }
    // 负载长度含主题末字节，校验位紧随正文；同时接收电量查询响应和主动推送。
    let end = 7 + usize::from(frame[4]);
    end < frame.len()
        && match frame[3] {
            0 => frame[end] == 0,
            1 => frame[end] == xor_u8(&frame[3..end]),
            _ => false,
        }
}

fn parse_v9_pro2_reply(frame: &[u8]) -> Option<(u8, bool)> {
    if !matches_v9_pro2_frame(frame) || frame[8] == 0 {
        return None;
    }
    let level = frame[9] & 0x7F;
    (level <= 100).then_some((level, frame[9] & 0x80 != 0))
}

fn query_mchose_v9_pro_2(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF07, 0x0222)
    })?;
    let prod = collection_product_lower(col, receiver);
    let name = match (receiver.pid, prod.as_str()) {
        (0x6011, "mchose v9 pro 2" | "bestechnic mchose v9 pro 2") if col.interface == Some(3) => {
            "MCHOSE V9 Pro 2"
        }
        (0x6013, "mchose r9") => "MCHOSE R9",
        _ => return None,
    };
    if !has_pair(col, AUDIO_REPORT_ID, AUDIO_REPORT_LEN) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    let req = v9_pro2_request();
    if !handle.write(batch, &req, Duration::from_millis(250)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(400);
    for _ in 0..5 {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_hidapi(batch, AUDIO_REPORT_LEN, remaining)?;
        if matches_v9_pro2_frame(&reply) {
            let (level, charging) = parse_v9_pro2_reply(&reply)?;
            return Some(UsbReading::named(
                name,
                Kind::Headphones,
                level,
                Some(charging),
            ));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 6. MCHOSE Keyboards: BY (0x13 / 0x4A) & GLW (0x55 / 0x04 / 0x05)
// ---------------------------------------------------------------------------

fn by_payload(resp: &[u8], command: u8) -> Option<&[u8]> {
    // 05 识别回复的尾字节含义未定；4A 保留旧机型的和校验，允许共享接收器的零尾字节。
    if resp.len() != KB_41E4_REPORT_LEN
        || resp[..4] != [KB_41E4_REPORT_ID, command, 1, 0]
        || resp == by_request(command)
        || (command == KB_41E4_CMD_BATTERY && resp[19] != 0 && resp[19] != sum_u8(&resp[..19]))
    {
        return None;
    }
    Some(&resp[5..19])
}

fn by_model(code: [u8; 6]) -> Option<&'static str> {
    // 型号是完整六字节标识；同一 VID/PID 可能配不同键盘。
    let [family, 0, 0, 0, hi, lo] = code else {
        return None;
    };
    match (family, u16::from_be_bytes([hi, lo])) {
        (3, 0x21C) => Some("迈从 G87"),
        (3, 0x077) => Some("迈从 K99"),
        (3, 0x1DF) => Some("迈从 K99 V2"),
        (3, 0x132) => Some("迈从 G98"),
        (3, 0x0D6) => Some("迈从 X75"),
        (3, 0x1C6) => Some("迈从 X75 V2"),
        (3, 0x115) => Some("迈从 G75 Pro"),
        (3, 0x1C7) => Some("迈从 KX75"),
        (3, 0x174) => Some("迈从 GX87"),
        (3, 0x1ED) => Some("迈从 GX87 V2"),
        (3, 0x135) => Some("迈从 K87"),
        (3, 0x335) => Some("迈从 G75 V2"),
        (10, 1) => Some("迈从 Z75"),
        (10, 3) => Some("迈从 G98 Pro"),
        (10, 9) => Some("迈从 Z75S"),
        (10, 0x18) => Some("迈从 G98 V2"),
        (10, 0x2B) => Some("迈从 UT98"),
        (10, 0x34) => Some("迈从 G87 V2"),
        _ => None,
    }
}

fn parse_by_battery(resp: &[u8], generic: bool) -> Option<(u8, Option<bool>)> {
    // 0A/type 05 是独立通知，只在已识别键盘的 4A 等待窗口内采用。
    let data = if !generic
        && resp.len() == KB_41E4_REPORT_LEN
        && resp.starts_with(&[KB_41E4_REPORT_ID, 0x0A])
        && resp[5] == 5
    {
        &resp[6..]
    } else {
        by_payload(resp, KB_41E4_CMD_BATTERY)?
    };
    let level = data[0];
    if !(1..=100).contains(&level) {
        return None;
    }
    if generic {
        return Some((level, None));
    }
    // 旧 41E4 的充电标志可能未知。完整且校验通过的 4A 仍可取电量，通知帧不放宽。
    let flags = data[1];
    if flags & !0x11 != 0 {
        return (resp[1] == KB_41E4_CMD_BATTERY && resp[4] == 2 && resp[19] == sum_u8(&resp[..19]))
            .then_some((level, None));
    }
    Some((level, Some(flags & 0x10 != 0 && level < 100)))
}

fn by_receiver_product(product: &str) -> bool {
    matches!(product, "2.4g wireless receiver" | "mchose 2.4g wireless")
}

#[derive(Default)]
struct ByState {
    code: Option<[u8; 6]>,
    failures: u32,
    retry_at: Option<Instant>,
}

fn by_identity(pid: u16, code: [u8; 6]) -> Option<(&'static str, bool)> {
    match by_model(code) {
        // FA09 的 G87 码也见于机械师 KG98。
        Some("迈从 G87") if pid == 0xFA09 => Some(("迈从 G87 / 机械师 KG98", false)),
        Some(name) => Some((name, false)),
        None if pid == 0xFA09 => Some(("2.4G 无线键盘（3554:FA09）", true)),
        None => None,
    }
}

fn identify_by_keyboard(
    handle: &mut HidHandle,
    state: &mut ByState,
    pid: u16,
    batch: &Batch,
) -> Option<(&'static str, bool)> {
    if state.retry_at.is_some_and(|at| at > Instant::now()) {
        return None;
    }
    if state.code.is_none() {
        state.code =
            handle.write_read_until(batch, &by_request(5), Duration::from_millis(550), |raw| {
                let code: [u8; 6] = by_payload(raw, 5)?[..6].try_into().ok()?;
                (code != [0; 6] && code != [0xFF; 6]).then_some(code)
            });
        if state.code.is_none() {
            // 仅退避 05 型号查询，旧固件的在线和电量查询不依赖它。
            batch.remaining()?;
            if state.failures > 0 {
                let seconds = (60u64 << (state.failures - 1).min(5)).min(1800);
                state.retry_at = Some(Instant::now() + Duration::from_secs(seconds));
            }
            state.failures = state.failures.saturating_add(1);
            return None;
        }
    }
    by_identity(pid, state.code?)
}

#[derive(Debug, PartialEq)]
enum KeyboardQuery {
    Online { try_identity: bool },
    Battery { name: &'static str, generic: bool },
}

fn keyboard_query(
    pid: u16,
    page: u16,
    interface: Option<u8>,
    product: &str,
    has_marker: bool,
    identify: impl FnOnce() -> Option<(&'static str, bool)>,
) -> Option<KeyboardQuery> {
    let by = has_marker && by_receiver_product(product);
    if by && let Some((name, generic)) = identify() {
        return Some(KeyboardQuery::Battery { name, generic });
    }
    // 只有 FF02 有旧协议。05 静默或退避时仍可查 07，但不能再查一遍 05。
    if page != 0xFF02 {
        return None;
    }
    let name = match (pid, product.trim_end_matches(" 2.4g")) {
        (0xFA09, _) => return Some(KeyboardQuery::Online { try_identity: !by }),
        // 旧 41E4 接收器使用同一条 4A，型号只影响显示名。
        (0x2001, _) if interface != Some(1) => return None,
        (0x2001, "mchose k87") => "迈从 K87",
        (0x2001, "mchose g87 v2") => "迈从 G87 V2",
        (0x2001, _) => "迈从 2.4G 键盘",
        (0x2004, "mchose g98 v2") => "迈从 G98 V2",
        (0x2004, "mchose g98 pro") => "迈从 G98 Pro",
        (0x2004, _) => "迈从 G98 Pro / G98 V2",
        _ => return None,
    };
    Some(KeyboardQuery::Battery {
        name,
        generic: false,
    })
}

fn query_by_keyboard(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    // FF04/FF00 可能只有 Feature。先筛出双向 13/20 通道，两个通道都能通信时不猜。
    let marker = if matches!(receiver.pid, 0x2004 | 0x201B) {
        (0xFF00, 1)
    } else {
        (0xFF04, 2)
    };
    let col = super::unique_collection(receiver, |c| {
        c.usage == 2
            && (c.usage_page == 0xFF02 || (c.usage_page == 0xFF04 && marker.0 == 0xFF04))
            && keyboard_13_transport(c)
    })?;
    let has_marker = receiver.collections.iter().any(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && (c.usage_page, c.usage) == marker
            && by_receiver_product(&c.product_lower())
    });
    let mut handle = col.open_read_write()?;
    let query = keyboard_query(
        col.pid,
        col.usage_page,
        col.interface,
        &collection_product_lower(col, receiver),
        has_marker,
        || {
            let state =
                activity.state_mut::<ByState>(&format!("{}#by#{}", receiver.instance, col.path));
            identify_by_keyboard(&mut handle, state, col.pid, batch)
        },
    )?;
    let (name, generic) = match query {
        KeyboardQuery::Online { try_identity } => {
            return read_compx_keyboard(&mut handle, batch, try_identity);
        }
        KeyboardQuery::Battery { name, generic } => (name, generic),
    };
    if any_keyboard_key_pressed() {
        return None;
    }
    let (level, charging) = handle.write_read_until(
        batch,
        &by_request(KB_41E4_CMD_BATTERY),
        Duration::from_millis(800),
        |raw| {
            // FA09 识别后也可能收到命令高位置位的旧应答，复用同一帧，不再发一次查询。
            if col.pid == 0xFA09 && col.usage_page == 0xFF02 && raw.get(1) == Some(&0xCA) {
                return super::compx_atk::parse_compx_kb_battery(raw)
                    .map(|(level, _)| (level, None));
            }
            parse_by_battery(raw, generic)
        },
    )?;
    Some(UsbReading::named(name, Kind::Keyboard, level, charging))
}

fn glw_request(command: u8, offset: u8, size: u8) -> Option<[u8; K99_WIRE_LEN]> {
    // 只读活动槽位表和四个配置槽之一，每槽 64 字节分 56 + 8 两次取回。
    match (command, offset % 64, size) {
        (4, 0, K99_READ_SIZE) if offset == 0 => {}
        (K99_CMD_CONFIG, 0, K99_READ_SIZE) | (K99_CMD_CONFIG, K99_READ_SIZE, 8) => {}
        _ => return None,
    }
    let mut req = [0; K99_WIRE_LEN];
    req[1..7].copy_from_slice(&[
        K99_FLAG_REQ,
        command,
        0,
        size.wrapping_add(offset),
        size,
        offset,
    ]);
    Some(req)
}

fn glw_block<'a>(
    raw: &'a [u8],
    input_id: u8,
    req: &[u8; K99_WIRE_LEN],
    checksum: bool,
) -> Option<&'a [u8]> {
    // K 系列抓包验证了全帧和校验；G 系列仅确认了命令、长度和偏移回显。
    if raw.len() < K99_WIRE_LEN
        || raw[0] != input_id
        || raw[1] != K99_MAGIC_RESP
        || raw[2] != req[2]
        || raw[5..8] != req[5..8]
        || (checksum && raw[4] != sum_u8(&raw[5..]))
    {
        return None;
    }
    let start = K99_PAYLOAD_AT + 1;
    raw.get(start..start + usize::from(req[5]))
}

fn glw_slot(base: &[u8]) -> Option<u8> {
    let index = *base.first()?;
    if base.len() != usize::from(K99_READ_SIZE) || index >= 4 {
        return None;
    }
    // 新固件用排列映射物理槽位；旧固件直接使用活动索引，不修复设备配置。
    let mut slots: [u8; 4] = base[2..6].try_into().ok()?;
    slots.sort_unstable();
    Some(if slots == [0, 1, 2, 3] {
        base[2 + usize::from(index)]
    } else {
        index
    })
}

fn glw_battery(config: &[u8]) -> Option<(u8, bool)> {
    let raw = *config.get(K99_BATTERY_AT)?;
    let level = raw & 0x7F;
    (raw != 0 && level <= 100).then_some((level, raw & 0x80 != 0))
}

fn glw_model(product: &str, interface: Option<u8>, input_id: u8) -> Option<&'static str> {
    match product {
        "mchose k99 v3 2.4g" if interface == Some(1) && input_id == 0 => Some("MCHOSE K99 V3"),
        "mchose k87s 2.4g" if interface == Some(1) && input_id == 0 => Some("MCHOSE K87S"),
        "mchose g75 v2 2.4g" => Some("迈从 G75 V2"),
        "mchose g87 v2 2.4g" => Some("迈从 G87 V2"),
        _ => None,
    }
}

#[derive(Default)]
struct K99State {
    sample: Option<(u8, bool)>,
    fresh_at: Option<Instant>,
    tried_at: Option<Instant>,
}

fn query_mchose_k99(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = unique_collection(&receiver.collections, |c| (c.usage_page, c.usage) == (1, 0))?;
    if !(K99_WIRE_LEN..=4096).contains(&col.input_len)
        || col.output_len != K99_WIRE_LEN
        || !col.supports_output(0)
        || (1..=u8::MAX).any(|id| col.supports_output(id))
    {
        return None;
    }
    let input_id = col.unique_input_id()?;
    let product = collection_product_lower(col, receiver);
    let name = glw_model(&product, col.interface, input_id)?;
    let k_series = product.starts_with("mchose k");
    if k_series && col.input_len != K99_WIRE_LEN {
        return None;
    }
    let key = format!("{}#mchose_k99", receiver.instance);
    let now = Instant::now();
    {
        let state = activity.state_mut::<K99State>(&key);
        if let (Some((level, charging)), Some(fresh)) = (state.sample, state.fresh_at)
            && now.saturating_duration_since(fresh) < K99_REFRESH
        {
            return Some(UsbReading::named(
                name,
                Kind::Keyboard,
                level,
                Some(charging),
            ));
        }
        if let Some(tried) = state.tried_at
            && now.saturating_duration_since(tried) < K99_RETRY
        {
            return None;
        }
    }
    if any_keyboard_key_pressed() {
        return None;
    }
    activity.state_mut::<K99State>(&key).tried_at = Some(now);

    let mut handle = col.open_read_write()?;
    let mut read = |command, offset, size| {
        if any_keyboard_key_pressed() {
            return None;
        }
        let req = glw_request(command, offset, size)?;
        handle.write_read_until(batch, &req, Duration::from_millis(350), |raw| {
            if raw.len() != col.input_len {
                return None;
            }
            glw_block(raw, input_id, &req, k_series).map(<[u8]>::to_vec)
        })
    };
    let offset = glw_slot(&read(4, 0, K99_READ_SIZE)?)? * 64;
    let config = read(K99_CMD_CONFIG, offset, K99_READ_SIZE)?;
    read(K99_CMD_CONFIG, offset + K99_READ_SIZE, 8)?;
    let (level, charging) = glw_battery(&config)?;
    let state = activity.state_mut::<K99State>(&key);
    state.sample = Some((level, charging));
    state.fresh_at = Some(Instant::now());
    Some(UsbReading::named(
        name,
        Kind::Keyboard,
        level,
        Some(charging),
    ))
}

fn query_mchose_3837(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    match receiver.pid {
        // 包含 V3 直连 403E，另查厂商名和鼠标集合。排除底座 1012、灯控 6008 和 X9 直连 6044。
        0x1014
        | 0x1016
        | 0x1018
        | 0x101C
        | 0x101D
        | 0x4026..=0x402A
        | 0x4030..=0x4035
        | 0x4037
        | 0x4038
        | 0x403A
        | 0x403B
        | 0x403D
        | 0x403E
        | 0x4041 => query_mchose_v3(receiver, activity, batch),
        0x1015 => query_mchose_1015_kb(receiver, activity, batch),
        0x3033 => query_mchose_k99(receiver, activity, batch),
        0x4245 => query_mchose_yjx(receiver, activity, batch),
        0x6011 | 0x6013 => query_mchose_v9_pro_2(receiver, batch),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 7. Rapoo MT760mini (24AE:1871)
// ---------------------------------------------------------------------------

fn parse_rapoo_ba(report: &[u8]) -> Option<(u8, bool)> {
    let data = report.strip_prefix(&[RAPOO_BA_REPORT_ID]).unwrap_or(report);
    if data.len() < 3 || data[0] != 1 || !matches!(data[1], 1 | 2) || data[2] > 100 {
        return None;
    }
    Some((data[2], data[1] == 2))
}

fn rapoo_ba_report_verified(col: &Collection) -> bool {
    (col.interface, col.usage_page, col.usage) == (Some(1), 0xFF00, 0x000E)
        && has_pair(col, RAPOO_BA_REPORT_ID, RAPOO_BA_REPORT_LEN)
}

fn query_rapoo_mt760_mini(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(&receiver.collections, rapoo_ba_report_verified)?;
    let mut handle = col.open_read_write()?;
    let mut query = [0u8; RAPOO_BA_REPORT_LEN];
    query[..3].copy_from_slice(&[RAPOO_BA_REPORT_ID, 0xA5, 0xAA]);
    if !handle.write(batch, &query, Duration::from_millis(250)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(40)) {
        return None;
    }
    let report = handle.get_input_report(batch, RAPOO_BA_REPORT_ID, Duration::from_millis(250))?;
    if !(report.len() == 31
        || (report.len() == RAPOO_BA_REPORT_LEN && report[0] == RAPOO_BA_REPORT_ID))
    {
        return None;
    }
    let (level, charging) = parse_rapoo_ba(&report)?;
    Some(UsbReading::named(
        "雷柏 MT760mini",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

// ---------------------------------------------------------------------------
// 8. Rapoo BB / BD / 07
// ---------------------------------------------------------------------------

fn rapoo_passive_vt_name(pid: u16) -> Option<&'static str> {
    match pid {
        0x1410 => Some("雷柏 VT0"),
        0x1411 => Some("雷柏 VT3S"),
        0x1412 => Some("雷柏 VT3"),
        0x1413 => Some("雷柏 VT7"),
        0x1414 => Some("雷柏 VT9"),
        0x1415 => Some("雷柏 VT1"),
        0x1416 => Some("雷柏 VT7 MAX"),
        0x1417 => Some("雷柏 VT3 MAX"),
        0x1418 => Some("雷柏 VT9 MAX"),
        0x1420 => Some("雷柏 VT0 MAX"),
        0x1421 => Some("雷柏 VT3S Max"),
        0x1422 => Some("雷柏 VT2"),
        0x1423 => Some("雷柏 VT2 MAX"),
        0x1444 => Some("雷柏 VT1 MAX"),
        0x144A => Some("雷柏 VT0 MAX MASTER"),
        0x144B => Some("雷柏 VT3S MAX MASTER"),
        0x1451 => Some("雷柏 VT6"),
        0x1452 => Some("雷柏 VT6 Max"),
        0x1453 => Some("雷柏 VT9S V2"),
        0x1459 => Some("雷柏 VT7S V2"),
        0x145A => Some("雷柏无线鼠标（VPR8 RT MASTER 底座）"),
        0x145B => Some("雷柏 VT4 V2"),
        0x145D => Some("雷柏 VT2S V2"),
        0x1460 => Some("雷柏 VT7 V2"),
        0x1462 => Some("雷柏 VT3 V2"),
        0x1464 => Some("雷柏 VT3S V2"),
        0x1466 => Some("雷柏 VT9 V2"),
        0x1468 => Some("雷柏 VT2 V2"),
        0x146A => Some("雷柏 VT1S V2"),
        0x146C => Some("雷柏 VT8 V2"),
        0x146D => Some("雷柏 VT3 MAX MASTER V2"),
        0x146E => Some("雷柏 VT3S MAX MASTER V2"),
        0x1470 => Some("雷柏 VT7 MAX MASTER V2"),
        0x1471 => Some("雷柏 VT7S MAX MASTER V2"),
        0x1473 => Some("雷柏 VT9 MAX MASTER V2"),
        0x1474 => Some("雷柏 VT9S MAX MASTER V2"),
        0x1475 => Some("雷柏 VT2 MAX MASTER V2"),
        0x1476 => Some("雷柏 VT2S MAX MASTER V2"),
        0x1477 => Some("雷柏 VT4 MAX MASTER V2"),
        0x1478 => Some("雷柏 VT8 MAX MASTER V2"),
        0x14A1 => Some("雷柏 VT0 Air MAX"),
        0x14A2 => Some("雷柏 VT3S Air MAX"),
        0x14A4 => Some("雷柏 VT2K MAX"),
        0x14A5 => Some("雷柏 VT3 PRO V2"),
        0x14A6 => Some("雷柏 VT3S PRO V2"),
        0x14A7 => Some("雷柏 VT7 PRO V2"),
        0x14A8 => Some("雷柏 VT7S PRO V2"),
        0x14A9 => Some("雷柏 VT9 PRO V2"),
        0x14AA => Some("雷柏 VT9S PRO V2"),
        0x1B01 => Some("雷柏 VT9S MAX V2"),
        0x1B02 => Some("雷柏 VT7S MAX V2"),
        0x1B03 => Some("雷柏 VT4 MAX V2"),
        0x1B04 => Some("雷柏 VT2S MAX V2"),
        0x1B05 => Some("雷柏 VT7 MAX V2"),
        0x1B06 => Some("雷柏 VT3 MAX V2"),
        0x1B07 => Some("雷柏 VT3S MAX V2"),
        0x1B08 => Some("雷柏 VT9 MAX V2"),
        0x1B09 => Some("雷柏 VT2 MAX V2"),
        0x1B0A => Some("雷柏 VT1S MAX V2"),
        0x1B0B => Some("雷柏 VT8 MAX V2"),
        0x1B0C => Some("雷柏 VT3 Air MAX V2"),
        0x1B0D => Some("雷柏 VT3S Air MAX V2"),
        0x1B0E => Some("雷柏 VT7 Air MAX V2"),
        0x1B0F => Some("雷柏 VT7S Air MAX V2"),
        0x1B10 => Some("雷柏 VT9 Air MAX V2"),
        0x1B11 => Some("雷柏 VT9S Air MAX V2"),
        0x1B12 => Some("雷柏 VT2 Air MAX V2"),
        0x1B13 => Some("雷柏 VT2S Air MAX V2"),
        0x1B14 => Some("雷柏 VT4 Air MAX V2"),
        0x1B15 => Some("雷柏 VT8 Air MAX V2"),
        0x1B20 => Some("雷柏 VT2 RT V2"),
        0x1B21 => Some("雷柏 VT2 RT MASTER V2"),
        _ => None,
    }
}

fn parse_rapoo_passive_vt(r: &[u8]) -> Option<(u8, Option<bool>)> {
    // 低四位为 2 时是 USB 模式或底座鼠标已断开，不能当成在用的无线鼠标。
    if r.len() < 9 || r[0] != 0x07 || (r[1] & 0x0F) != 0 || r[8] > 100 {
        return None;
    }
    let charging = match r[7] {
        1 => Some(false),
        2 | 3 => Some(true),
        _ if matches!(r[8], 0 | 100) => return None,
        _ => None,
    };
    Some((r[8], charging))
}

fn parse_rapoo_vt9pro_bb(r: &[u8]) -> Option<(u8, bool)> {
    if !(7..=64).contains(&r.len()) || r[7..].iter().any(|&b| b != 0) {
        return None;
    }
    if r[0] != 0xBB || r[1] != 0xB0 || r[4] != 0x03 {
        return None;
    }
    let state = r[5];
    let level = r[6];
    if !matches!(state, 1 | 2) || level > 100 {
        return None;
    }
    Some((level, state == 2))
}

fn parse_rapoo_gen2_push(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() <= 8 {
        return None;
    }
    match r[0] {
        0xBD if r[1] == 0x01 => {}
        0x07 if r[7] == 3 && r[8] <= 100 => return Some((r[8], true)),
        0x07 => {}
        _ => return None,
    }
    let state = r[7];
    let level = r[8];
    if !matches!(state, 1 | 2) || level > 100 {
        return None;
    }
    Some((level, state == 2))
}

fn rapoo_bb_name(pid: u16) -> Option<&'static str> {
    match pid {
        0x1200 => Some("雷柏 VT9 Air"),
        0x1205 | 0x1211 | 0x1601 | 0x185A | 0x4405 => Some("雷柏 VT9 Pro"),
        0x1214 | 0x1244 => Some("雷柏无线鼠标"),
        0x1221 => Some("雷柏 VT9 Pro 双 8K"),
        0x1851 => Some("雷柏 VT9S"),
        0x1861 => Some("雷柏 VT9 Pro Mini"),
        0x1870 => Some("雷柏 MT760"),
        0x1872 => Some("雷柏 MT560"),
        _ => None,
    }
}

fn parse_rapoo_bb(pid: u16, raw: &[u8]) -> Option<(u8, Option<bool>)> {
    if pid == 0x1861 {
        return parse_rapoo_vt9pro_bb(raw).map(|(level, charging)| (level, Some(charging)));
    }
    // MT 只确认了状态 1；其他 VT 的 1/2 是连接状态，不能推断是否充电。
    if raw.len() < 7
        || !raw.starts_with(&[0xBB, 0xB0])
        || raw[6] > 100
        || !(raw[5] == 1 || (raw[5] == 2 && !matches!(pid, 0x1870 | 0x1872)))
    {
        return None;
    }
    Some((raw[6], None))
}

fn parse_rapoo_2a(raw: &[u8], expected_len: usize) -> Option<u8> {
    (raw.len() == expected_len
        && raw.len() >= 10
        && raw[0] == 0x2A
        && raw[1..9] != [0; 8]
        && raw[9] <= 100)
        .then(|| raw[9])
}

fn rapoo_feature(receiver: &UsbReceiver, batch: &Batch) -> Option<u8> {
    // 1205、4405 的同名报告会虚高，仅双 8K 原装接收器允许 GET_FEATURE。
    if receiver.pid != 0x1221 {
        return None;
    }
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF0B, 0x0104)
    })?;
    let declared = report_bytes(col, HidP_Feature, 0x2A)?;
    if declared < 10 {
        return None;
    }
    let raw = col
        .open_read_only()?
        .get_feature(batch, 0x2A, Duration::from_millis(250))?;
    parse_rapoo_2a(&raw, declared)
}

fn rapoo_input(
    raw: &[u8],
    id: u8,
    declared: Option<usize>,
    keyboard_max: Option<usize>,
) -> Option<&[u8]> {
    let len = declared?;
    // 多 ID 键盘可能由 Windows 补到集合最大长度，解析只使用当前 ID 声明的字节。
    if raw.first() != Some(&id) || (raw.len() != len && Some(raw.len()) != keyboard_max) {
        return None;
    }
    raw.get(..len)
}

fn bb_usage(pid: u16, usage: u16) -> bool {
    match pid {
        0x1221 => usage == 0xE,
        0x1861 | 0x1872 => matches!(usage, 2 | 0xE),
        _ => usage == 2 && rapoo_bb_name(pid).is_some(),
    }
}

fn rapoo_bb_collection(receiver: &UsbReceiver) -> Option<&Collection> {
    let mut selected = None;
    let candidates = receiver
        .collections
        .iter()
        .filter(|c| c.usage_page == 0xFF00 && bb_usage(receiver.pid, c.usage));
    for c in candidates {
        if !(2..=4096).contains(&c.input_len) || (receiver.pid == 0x1861 && c.interface != Some(1))
        {
            return None;
        }
        // 同一用法常有 BB 和 BC 两个集合；无法证明兄弟集合的输入 ID 时不打开。
        if c.supports_input(0xBB) {
            if c.input_len < 7 || selected.is_some() {
                return None;
            }
            selected = Some(c);
        } else if receiver.pid == 0x1221 || !(0..=u8::MAX).any(|id| c.supports_input(id)) {
            return None;
        }
    }
    selected
}

fn rapoo_push_collection(receiver: &UsbReceiver) -> Option<&Collection> {
    let keyboard = matches!(receiver.pid, 0x1924 | 0x4824);
    let legacy = matches!(receiver.pid, 0x1413 | 0x14A9 | 0x4613);
    if keyboard || legacy {
        // V700 优先 BD；旧 VT7/VT9 Pro V2 另有仅推送 BD 的版本。
        let ids = if keyboard { [0xBD, 7] } else { [7, 0xBD] };
        let candidates = receiver.collections.iter().filter(|c| {
            c.usage_page == 0xFF00
                && (c.usage == 2 || ((keyboard || receiver.pid == 0x4613) && c.usage == 0xE))
        });
        if candidates.clone().any(|c| {
            !(2..=4096).contains(&c.input_len) || !(0..=u8::MAX).any(|id| c.supports_input(id))
        }) {
            return None;
        }
        for id in ids {
            let mut matches = candidates.clone().filter(|c| c.supports_input(id));
            if let Some(col) = matches.next() {
                return (matches.next().is_none() && report_bytes(col, HidP_Input, id)? >= 9)
                    .then_some(col);
            }
        }
        return None;
    }
    let col = unique_collection(&receiver.collections, |c| {
        (c.usage_page, c.usage) == (0xFF00, 2)
    })?;
    if receiver.pid == 0x145A
        && (col.interface != Some(1) || report_bytes(col, HidP_Input, 7)? != 19)
    {
        return None;
    }
    ((9..=4096).contains(&col.input_len) && col.supports_input(7)).then_some(col)
}

#[derive(Default)]
struct RapooListener {
    path: String,
    handle: Option<HidHandle>,
    quiet: u8,
}

// SAFETY: Windows 文件句柄可跨线程转移；只由当前批次独占读取，read_raw 返回前
// 已等待所有重叠 I/O 完成或取消。移除或重新插入时 ActivityTracker 会释放句柄。
unsafe impl Send for RapooListener {}

fn listen_passive_read_only(
    listener: &mut RapooListener,
    col: &Collection,
    batch: &Batch,
    mut parse: impl FnMut(&[u8]) -> Option<(u8, Option<bool>)>,
) -> Option<(u8, Option<bool>)> {
    // 部分型号约三秒才有一帧，保留只读句柄让 Windows 排队，后续轮询只取最新值。
    let open = listener.path != col.path
        || listener.quiet >= 5
        || listener
            .handle
            .as_ref()
            .is_none_or(|h| h.input_len() != col.input_len);
    if open {
        listener.path.clone_from(&col.path);
        listener.handle = col.open_read_only();
        listener.quiet = 0;
    }
    let handle = listener.handle.as_mut()?;
    let deadline = Instant::now() + Duration::from_millis(if open { 1500 } else { 50 });
    let mut latest = None;
    for _ in 0..64 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let wait = if open && latest.is_none() {
            remaining
        } else {
            Duration::from_millis(1)
        };
        let Some(raw) = handle.read_raw(batch, wait) else {
            break;
        };
        if col.pid == 0x145A && raw.len() == 19 && raw[0] == 7 && raw[1] & 15 == 2 {
            // 底座刚断开时，不能让同一队列里更早的电量帧刷新缓存。
            latest = None;
        } else if let Some(value) = parse(&raw) {
            latest = Some(value);
        }
    }
    listener.quiet = if latest.is_some() {
        0
    } else {
        listener.quiet + 1
    };
    latest
}

fn query_rapoo(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let pid = receiver.pid;
    if pid == 0x1871 {
        return query_rapoo_mt760_mini(receiver, batch);
    }
    let bb = rapoo_bb_name(pid);
    let (name, kind) = match pid {
        0x1924 | 0x4824 => ("雷柏 V700DIY-98", Kind::Keyboard),
        0x4613 => ("雷柏 VT7", Kind::Mouse),
        _ => (bb.or_else(|| rapoo_passive_vt_name(pid))?, Kind::Mouse),
    };
    let listener = activity.state_mut::<RapooListener>(&format!("{}#rapoo", receiver.instance));
    if let Some(level) = rapoo_feature(receiver, batch) {
        listener.handle = None;
        return Some(UsbReading::named(name, kind, level, None));
    }
    let col = if bb.is_some() {
        rapoo_bb_collection(receiver)
    } else {
        rapoo_push_collection(receiver)
    };
    let Some(col) = col else {
        listener.handle = None;
        return None;
    };
    let alternate = kind == Kind::Keyboard || matches!(pid, 0x1413 | 0x14A9 | 0x4613);
    let primary_id = if bb.is_some() { 0xBB } else { 7 };
    let primary_len = report_bytes(col, HidP_Input, primary_id);
    let bd_len = if alternate {
        report_bytes(col, HidP_Input, 0xBD)
    } else {
        None
    };
    let minimum = if bb.is_some() { 7 } else { 9 };
    if primary_len.is_none_or(|len| len < minimum) && bd_len.is_none_or(|len| len < 9) {
        listener.handle = None;
        return None;
    }
    let keyboard_max = (kind == Kind::Keyboard).then_some(col.input_len);
    let (level, charging) = listen_passive_read_only(listener, col, batch, |raw| {
        let raw = rapoo_input(raw, primary_id, primary_len, keyboard_max)
            .or_else(|| rapoo_input(raw, 0xBD, bd_len, keyboard_max))?;
        if bb.is_some() {
            return parse_rapoo_bb(pid, raw);
        }
        if kind == Kind::Keyboard || pid == 0x4613 || raw[0] == 0xBD {
            return parse_rapoo_gen2_push(raw).map(|(v, charging)| (v, Some(charging)));
        }
        parse_rapoo_passive_vt(raw)
    })?;
    Some(UsbReading::named(name, kind, level, charging))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_bytes(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).expect("valid hex byte"))
            .collect()
    }

    fn padded_hex(s: &str, len: usize) -> Vec<u8> {
        let mut v = hex_bytes(s);
        v.resize(len, 0);
        v
    }

    #[test]
    fn supports_vid_covers_all_mchose_and_rapoo_vids() {
        for vid in [
            0x05AC, 0x0BDA, 0x2023, 0x24AE, 0x291D, 0x3554, 0x3837, 0x41E4, 0x5253, 0xA8A5,
        ] {
            assert!(supports_vid(vid), "missing VID {vid:#06X}");
        }
        for other in [0x0000, 0x046D, 0x1532, 0x373B] {
            assert!(!supports_vid(other), "unexpected VID {other:#06X}");
        }
    }

    #[test]
    fn multi_report_length_needs_complete_unique_byte_arrays() {
        let v2 = [(0x11, 20), (0x12, 64)];
        assert_eq!(numbered_len(0x11, 65, v2), Some(21));
        assert_eq!(numbered_len(0x12, 65, v2), Some(65));
        assert_eq!(numbered_len(0x11, 64, v2), None);
        assert_eq!(numbered_len(0x11, 66, v2), None);
        assert_eq!(numbered_len(0x13, 65, v2), None);
        for other in [(0, 64), (0x11, 64), (0x12, 0)] {
            assert_eq!(numbered_len(0x11, 65, [v2[0], other]), None);
        }
        assert_eq!(numbered_len(0xBD, 19, [(7, 18), (0xBD, 11)]), Some(12));
    }

    #[test]
    fn mchose_m7_and_a7_v2_inverted_status_captures() {
        // M7 Ultra (5253:1020) decoded payload from HaloBattery docs, inverted on wire.
        let decoded = [0x53, 0x52, 0x31, 0, 2, 5, 7, 0, 9, 100, 0, 100];
        let mut report = m7_status_request();
        for (dst, val) in report[2..].iter_mut().zip(decoded) {
            *dst = !val;
        }
        assert_eq!(
            parse_m7_status(&report, 0x5253, 0x1020),
            Some((100, Some(false), 0x0031))
        );
        assert_eq!(parse_m7_status(&report, 0x3837, 0x100A), None);
        report[0] = 0x12;
        assert_eq!(parse_m7_status(&report, 0x5253, 0x1020), None);
        assert_eq!(parse_m7_status(&[0u8; 65], 0x5253, 0x1020), None);
        assert_eq!(parse_m7_status(&m7_status_request(), 0x5253, 0x1020), None);

        // Real hardware captures for A7 V2 Pro wireless (3837:100A) and wired (3837:4018).
        let a7_wireless =
            hex_bytes("11 f9 c8 c7 e7 bf fa d5 fd fb f6 aa ff a8 ff ff 00 00 00 00 00");
        let a7_wired = hex_bytes("11 f9 c8 c7 e7 bf fa d5 fd fb ff aa fe aa ff ff 00 00 00 00 00");
        assert_eq!(
            parse_m7_status(&a7_wireless, 0x3837, 0x100A),
            Some((85, Some(false), 0x4018))
        );
        assert_eq!(
            parse_m7_status(&a7_wired, 0x3837, 0x4018),
            Some((85, Some(true), 0x4018))
        );

        // Out-of-range battery level rejected.
        let mut invalid = a7_wireless;
        invalid[11] = !101;
        assert_eq!(parse_m7_status(&invalid, 0x3837, 0x100A), None);
    }

    #[test]
    fn mchose_k7_ultra_short_report_requires_nonzero_model_and_signature() {
        let body = hex_bytes("37 38 18 40 05 00 00 00 09 56 01");
        let mut reply = vec![0x11, 0xF9];
        reply.extend(body.iter().map(|&b| !b));
        reply.resize(21, 0);

        let (level, charging, _) =
            parse_m7_status(&reply, 0x3837, 0x1001).expect("valid K7 Ultra reply");
        assert_eq!((level, charging), (86, Some(true)));
        assert_eq!(&reply[2..4], &[0xC8, 0xC7]);

        // Zero model ID (0x0000 -> inverted FF FF) must be rejected.
        let mut zero_model = reply.clone();
        zero_model[4] = 0xFF;
        zero_model[5] = 0xFF;
        assert_eq!(parse_m7_status(&zero_model, 0x3837, 0x1001), None);
        assert_eq!(parse_m7_status(&reply[..20], 0x3837, 0x1001), None);
        reply[2..4].copy_from_slice(&[!0x53, !0x52]);
        assert_eq!(
            parse_m7_status(&reply, 0x3837, 0x1001),
            Some((86, Some(true), 0x4018))
        );
        reply[2..4].copy_from_slice(&[!0xE4, !0x41]);
        assert_eq!(parse_m7_status(&reply, 0x3837, 0x1001), None);
    }

    #[test]
    fn ultra_requires_exact_product_and_realtek_mouse_pid() {
        for (vid, pid, product) in [
            (0x3837, 0x100C, "mchose a5 v2 ultra"),
            (0x41E4, 0x1102, "mchose a5 v2 ultra"),
            (0x0BDA, 0x4762, "a5 ultra"),
            (0x0BDA, 0x4762, "g3 mouse 8k"),
            (0x0BDA, 0x4762, "mchose g3 ultra 4k"),
        ] {
            assert!(ultra_name(vid, pid, product).is_some());
            let mut status = [0xFF; 65];
            status[0..6].copy_from_slice(&[0x11, 0xF9, !1, !0, !0x62, !0x47]);
            status[11] = !67;
            assert_eq!(
                parse_m7_status(&status, vid, pid),
                Some((67, Some(false), 0x4762))
            );
            status[4] ^= 1;
            assert_eq!(parse_m7_status(&status, 0x0BDA, 0x4762), None);
            status[3] = 0;
            assert_eq!(parse_m7_status(&status, vid, pid), None);
        }
        assert_eq!(ultra_name(0x0BDA, 0x4762, "g3 mouse"), None);
        assert_eq!(ultra_name(0x41E4, 0x1101, "mchose a5 v2 ultra"), None);
        assert_eq!(ultra_name(0x3837, 0x1001, "mchose a5 v2 ultra"), None);
    }

    #[test]
    fn mchose_a5_pro_max_request_and_replies() {
        let req = a5_request();
        assert_eq!(&req[..7], &[0, 0, 0, 2, 2, 0, 0x83]);
        assert_eq!(parse_a5_reply(&req), None);

        let discharging = [0, 0xA1, 0, 0, 0, 0, 0x83, 0, 22];
        let charging = [0, 0xA1, 0, 0, 0, 0, 0x83, 1, 25];
        assert_eq!(parse_a5_reply(&discharging), Some((22, Some(false))));
        assert_eq!(parse_a5_reply(&charging), Some((25, Some(true))));
        // Unprefixed hidapi form also supported.
        assert_eq!(parse_a5_reply(&charging[1..]), Some((25, Some(true))));
        assert_eq!(parse_a5_reply(&discharging[..8]), None);

        let mut wrong_page = charging;
        wrong_page[5] = 2;
        assert_eq!(parse_a5_reply(&wrong_page), None);

        let mut over_100 = charging;
        over_100[8] = 101;
        assert_eq!(parse_a5_reply(&over_100), None);
    }

    #[test]
    fn mchose_mhub_0900_captures_for_a7_v3_k5_ultra_and_k7_v2_ultra_plus() {
        let req = mc_request();
        assert_eq!(&req[..9], &hex_bytes("4D 01 01 00 00 09 00 00 08"));
        assert_eq!(xor_u8(&req[2..8]), req[8]);

        // Issue #425 real captures for A7 V3 Ultra+ (100%) and K5 Ultra (90%).
        let a7_100 = padded_hex(
            "4D 01 01 10 00 09 00 00 37 38 26 40 04 00 00 00 00 10 02 00 64 00 08 E4 EF",
            64,
        );
        let k5_90 = padded_hex(
            "4D 01 01 10 00 09 00 00 37 38 38 40 04 00 00 00 00 10 02 00 5A 00 08 E4 CF",
            64,
        );
        assert_eq!(parse_mc_info(&a7_100), Some((100, false)));
        assert_eq!(parse_mc_info(&k5_90), Some((90, false)));

        // K7 V2 Ultra+ charging 78% frame.
        let mut k7_78 = hex_bytes("4D 01 01 0E 00 09 00 00 37 38 26 40");
        k7_78.extend_from_slice(&[0; 6]);
        k7_78.extend_from_slice(&[1, 1, 78, 0]);
        let csum = xor_u8(&k7_78[2..]);
        k7_78.push(csum);
        k7_78.resize(64, 0);
        assert_eq!(parse_mc_info(&k7_78), Some((78, true)));

        // Reject unlinked 0%, bad checksum, and non-zero trailing garbage.
        let mut zero_level = k7_78.clone();
        zero_level[20] = 0;
        zero_level[22] = xor_u8(&zero_level[2..22]);
        assert_eq!(parse_mc_info(&zero_level), None);

        let mut trailing_garbage = a7_100.clone();
        trailing_garbage[63] = 0xAA;
        assert_eq!(parse_mc_info(&trailing_garbage), None);
    }

    #[test]
    fn v3_checks_link_and_v7_pro_full_status() {
        assert_eq!(mchose_v3_mouse_name(0x1016, "mchose v7"), Some("迈从 V7"));
        assert_eq!(
            mchose_v3_mouse_name(0x1016, ""),
            Some("迈从 V3 1K 鼠标接收器")
        );
        assert_eq!(mchose_v3_mouse_name(0x101D, ""), None);
        for pid in [0x1014, 0x1018, 0x101C] {
            assert!(mchose_v3_mouse_name(pid, "").unwrap().contains("接收器"));
        }
        assert_eq!(mchose_v3_mouse_name(0x1016, "mchose v7 pro"), None);
        assert_eq!(
            mchose_v3_mouse_name(0x101D, "mchose v7 pro"),
            Some("迈从 V7 Pro")
        );
        assert_eq!(mchose_v3_mouse_name(0x1014, "unknown"), None);
        assert!(mchose_v3_mouse_name(0x1018, "mchose a7 v3-x").is_some());
        let mut frame = [0; 64];
        frame[..6].copy_from_slice(&[0x4D, 1, 1, 16, 0, 9]);
        frame[8..12].copy_from_slice(&[0x37, 0x38, 0x3E, 0x40]);
        frame[18..21].copy_from_slice(&[1, 2, 100]);
        frame[24] = xor_u8(&frame[2..24]);
        assert_eq!(parse_mc_mouse(&frame, true), Some((100, false)));
        for index in [2, 3, 6, 10, 18, 20, 24, 55] {
            let mut wrong = frame;
            wrong[index] ^= 1;
            if index < 24 {
                wrong[24] = xor_u8(&wrong[2..24]);
            }
            assert_eq!(parse_mc_mouse(&wrong, true), None, "index {index}");
        }
        frame[2] = 0;
        frame[24] = 0;
        frame[19] = 1;
        assert_eq!(parse_mc_mouse(&frame, false), Some((100, true)));
        frame[18] = 0;
        assert_eq!(parse_mc_mouse(&frame, false), None);
    }

    #[test]
    fn qhw_reply_pairs_with_the_battery_sequence() {
        let req = qhw_request(0xB5);
        assert_eq!(req[8], xor_u8(&req[2..8]));
        assert_eq!(parse_qhw_reply(&req, 0xB5), None);
        let mut raw = [0x4D, 1, 3, 2, 4, 9, 0, 0xB5, 1, 39, 0];
        assert_eq!(parse_qhw_reply(&raw, 0xB5), Some((39, true)));
        assert_eq!(parse_qhw_reply(&raw, 0xB6), None);
        assert_eq!(parse_qhw_reply(&raw[..10], 0xB5), None);
        raw[8] = 2;
        assert_eq!(parse_qhw_reply(&raw, 0xB5), Some((39, false)));
        raw[9] = 0;
        assert_eq!(parse_qhw_reply(&raw, 0xB5), None);
        raw[9] = 101;
        assert_eq!(parse_qhw_reply(&raw, 0xB5), None);
    }

    #[test]
    fn mchose_1015_v3_keyboards_handle_2023_and_g87_2029_trailing_bytes() {
        let mut frame_2023 =
            hex_bytes("4D 01 01 14 00 09 00 00 37 38 23 20 00 00 00 00 00 00 01 00 55");
        frame_2023.extend_from_slice(&[0; 7]);
        let csum = xor_u8(&frame_2023[2..]);
        frame_2023.push(csum);
        frame_2023.resize(64, 0);
        assert_eq!(
            decode_mchose_1015_keyboard(&frame_2023, false),
            Some((85, false))
        );
        assert_eq!(
            decode_mchose_1015_keyboard(&frame_2023, true),
            Some((85, false))
        );

        // Real G87 V3 0x2029 captured frames with stale trailing bytes past index 28.
        let g87_prefix = "4D 01 01 14 00 09 00 00 37 38 29 20 03 02 00 00 00 10 02 00 3B 00 0E C9 00 FF D6 FF 23";
        for tail in ["00 00 23 00 00", "00 00 23 DA 00"] {
            let sample = padded_hex(&format!("{g87_prefix} {tail}"), 64);
            assert_eq!(
                decode_mchose_1015_keyboard(&sample, true),
                Some((59, false))
            );
            // Non-G87 V3 models must reject 0x2029 frames, and generic parse_mc_info rejects non-zero tail.
            assert_eq!(decode_mchose_1015_keyboard(&sample, false), None);
            assert_eq!(parse_mc_info(&sample), None);
        }

        // Offline keyboard (payload[10] == 0 at byte 18) must be rejected.
        let mut offline = padded_hex(&format!("{g87_prefix} 00 00 23 DA 00"), 64);
        offline[18] = 0;
        offline[28] = xor_u8(&offline[2..28]);
        assert_eq!(decode_mchose_1015_keyboard(&offline, true), None);
    }

    #[test]
    fn mchose_kb_41e4_request_and_captured_g98_k87_replies() {
        let req = by_request(KB_41E4_CMD_BATTERY);
        assert_eq!(req[0], 0x13);
        assert_eq!(req[1], 0x4A);
        assert_eq!(req[2], 0x01);
        assert_eq!(req[19], 0x5E);
        assert_eq!(parse_by_battery(&req, false), None);

        // Daozai #267 real G98 V2 57% capture.
        let g98_v2 = hex_bytes("13 4A 01 00 02 39 00 00 00 00 00 00 00 00 00 00 00 00 00 99");
        assert_eq!(parse_by_battery(&g98_v2, false), Some((57, Some(false))));

        // HaloBattery K87 100% full on battery (low nibble 0x01 is fullStatus, NOT charging!).
        let k87_full = hex_bytes("13 4A 01 00 02 64 01 00 00 00 00 00 00 00 00 00 00 00 00 C5");
        assert_eq!(parse_by_battery(&k87_full, false), Some((100, Some(false))));

        // HaloBattery #378 G98 Pro 50% charging on cable (high nibble 0x10).
        let mut charging = g98_v2.clone();
        charging[5] = 50;
        charging[6] = 0x10;
        charging[19] = sum_u8(&charging[..19]);
        assert_eq!(parse_by_battery(&charging, false), Some((50, Some(true))));

        // 充电标志未知不能丢掉有效的百分比，损坏的 4A 仍要拒绝。
        let mut unknown_charge = charging.clone();
        unknown_charge[6] = 0x20;
        unknown_charge[19] = sum_u8(&unknown_charge[..19]);
        assert_eq!(parse_by_battery(&unknown_charge, false), Some((50, None)));
        assert_eq!(parse_by_battery(&unknown_charge, true), Some((50, None)));
        unknown_charge[19] = 0;
        assert_eq!(parse_by_battery(&unknown_charge, false), None);

        // Corrupt checksum / bad length / >100% rejected.
        let mut bad_crc = g98_v2.clone();
        bad_crc[19] ^= 1;
        assert_eq!(parse_by_battery(&bad_crc, false), None);
        assert_eq!(parse_by_battery(&g98_v2[..19], false), None);

        let mut bad_level = g98_v2;
        bad_level[5] = 101;
        bad_level[19] = sum_u8(&bad_level[..19]);
        assert_eq!(parse_by_battery(&bad_level, false), None);
    }

    #[test]
    fn fa09_uses_the_online_query_when_by_cannot_identify_the_keyboard() {
        use KeyboardQuery::*;
        let product = "2.4g wireless receiver";
        let legacy = Some(Online { try_identity: true });
        for name in ["", "other keyboard"] {
            assert_eq!(
                keyboard_query(0xFA09, 0xFF02, Some(1), name, true, || panic!()),
                legacy
            );
        }
        assert_eq!(
            keyboard_query(0xFA09, 0xFF02, None, product, false, || panic!()),
            legacy
        );
        assert_eq!(
            keyboard_query(0xFA09, 0xFF02, None, product, true, || None),
            Some(Online {
                try_identity: false
            })
        );
        for page in [0xFF02, 0xFF04] {
            assert_eq!(
                keyboard_query(0xFA09, page, None, product, true, || by_identity(
                    0xFA09,
                    [3, 0, 0, 0, 1, 0xDF]
                )),
                Some(Battery {
                    name: "迈从 K99 V2",
                    generic: false
                })
            );
        }
        assert_eq!(
            keyboard_query(0xFA09, 0xFF04, None, product, true, || None),
            None
        );
        assert_eq!(
            keyboard_query(0x024F, 0xFF02, None, product, true, || None),
            None
        );
    }

    #[test]
    fn legacy_41e4_reads_battery_without_a_model_reply() {
        for pid in [0x2001, 0x2004] {
            assert!(matches!(
                keyboard_query(pid, 0xFF02, Some(1), "2.4g wireless receiver", true, || {
                    None
                }),
                Some(KeyboardQuery::Battery { generic: false, .. })
            ));
        }
        assert_eq!(
            keyboard_query(0x2001, 0xFF02, Some(2), "", false, || panic!()),
            None
        );
    }

    #[test]
    fn by_shared_keyboard_identity_and_notifications() {
        assert!(by_receiver_product("2.4g wireless receiver"));
        assert!(!by_receiver_product("apple keyboard"));
        let mut raw = by_request(5);
        assert_eq!(raw[19], 0x19);
        assert_eq!(by_payload(&raw, 5), None);
        raw[5..11].copy_from_slice(&[3, 0, 0, 0, 1, 0xDF]);
        raw[19] = 0;
        let code = by_payload(&raw, 5).unwrap()[..6].try_into().unwrap();
        assert_eq!(by_identity(0x024F, code), Some(("迈从 K99 V2", false)));
        assert_eq!(
            by_identity(0x201B, [10, 0, 0, 0, 0, 0x34]),
            Some(("迈从 G87 V2", false))
        );
        let unknown = [3, 1, 0, 0, 1, 0xDF];
        for pid in [0x2001, 0x2004, 0x201B, 0x024F] {
            assert_eq!(by_identity(pid, unknown), None);
        }
        assert!(matches!(by_identity(0xFA09, unknown), Some((_, true))));
        raw[1] = 0x0A;
        raw[5..8].copy_from_slice(&[5, 73, 0x10]);
        assert_eq!(parse_by_battery(&raw, false), Some((73, Some(true))));
        assert_eq!(parse_by_battery(&raw, true), None);
        raw[6] = 0;
        assert_eq!(parse_by_battery(&raw, false), None);
        raw[1] = 0x4A;
        raw[5..7].copy_from_slice(&[100, 0x11]);
        assert_eq!(parse_by_battery(&raw, false), Some((100, Some(false))));
        assert_eq!(parse_by_battery(&raw, true), Some((100, None)));
    }

    #[test]
    fn mchose_k99_v3_glw_request_and_reply() {
        let req = glw_request(5, 0, 56).unwrap();
        assert_eq!(
            &req[..9],
            &[0x00, 0x55, 0x05, 0x00, 0x38, 0x38, 0x00, 0x00, 0x00]
        );
        assert_eq!(glw_block(&req, 0, &req, true), None);
        assert!(glw_request(3, 0, 56).is_none());
        assert!(glw_request(5, 64, 8).is_none());
        let mut base = [0; 56];
        base[0] = 1;
        assert_eq!(glw_slot(&base), Some(1));
        base[2..6].copy_from_slice(&[1, 3, 0, 2]);
        assert_eq!(glw_slot(&base), Some(3));
        base[0] = 4;
        assert_eq!(glw_slot(&base), None);
        let first = glw_request(5, 192, 56).unwrap();
        let tail = glw_request(5, 248, 8).unwrap();
        assert_eq!(&tail[4..7], &[0, 8, 248]);
        let mut reply = first;
        reply[1] = 0xAA;
        reply[9 + 32] = 0x80 | 57;
        reply[4] = sum_u8(&reply[5..]);
        assert_eq!(
            glw_block(&reply, 0, &first, true).and_then(glw_battery),
            Some((57, true))
        );
        for other in [req, tail, glw_request(4, 0, 56).unwrap()] {
            assert_eq!(glw_block(&reply, 0, &other, true), None);
        }
        assert_eq!(glw_block(&reply[..64], 0, &first, true), None);
        assert_eq!(glw_block(&reply, 7, &first, true), None);
        reply[4] ^= 1;
        assert_eq!(glw_block(&reply, 0, &first, true), None);
        reply[0] = 7;
        assert_eq!(
            glw_block(&reply, 7, &first, false).and_then(glw_battery),
            Some((57, true))
        );
        assert_eq!(glw_block(&reply, 7, &tail, false), None);
        reply[9 + 32] = 0;
        assert_eq!(
            glw_block(&reply, 7, &first, false).and_then(glw_battery),
            None
        );
        reply[9 + 32] = 0xFF;
        assert_eq!(
            glw_block(&reply, 7, &first, false).and_then(glw_battery),
            None
        );
        let mut last = tail;
        last[1] = 0xAA;
        assert_eq!(glw_block(&last, 0, &tail, true), Some(&[0; 8][..]));
        assert!(glw_model("mchose k87s 2.4g", Some(1), 0).is_some());
        assert_eq!(glw_model("mchose k87s 2.4g", Some(2), 0), None);
        assert_eq!(glw_model("mchose k99 v3 2.4g", Some(1), 9), None);
        assert!(glw_model("mchose g75 v2 2.4g", Some(1), 9).is_some());
        assert_eq!(glw_model("mchose g87 v2", Some(1), 0), None);
    }

    #[test]
    fn mchose_yjx_g7_and_gated_g3_parsers_and_smoother() {
        // Issue #8 real G7 captures (wireless 46% discharging & cabled 46% charging).
        let g7_wireless = padded_hex("AA 30 A5 0B 0A 01 01 01 2E 00 00 00", 64);
        let g7_charging = padded_hex("AA 30 A5 3C 0A 01 01 01 2E 01 00 00", 64);
        assert_eq!(parse_yjx_g7(&g7_wireless), Some((46, false)));
        assert_eq!(parse_yjx_g7(&g7_charging), Some((46, true)));
        assert_eq!(
            parse_yjx_gated_battery(&g7_wireless),
            Some((46, Some(false)))
        );
        assert_eq!(
            parse_yjx_gated_battery(&g7_charging),
            Some((46, Some(true)))
        );

        // Gated G3 A / G3 V2 parser rejects 0% sentinel while G7 smoother handles startup 80s & spikes.
        let zero = padded_hex("AA 30 00 00 00 00 00 00 00 00", 64);
        assert_eq!(parse_yjx_gated_battery(&zero), None);
        assert_eq!(parse_yjx_g7(&zero), None);
        assert_eq!(parse_g3_4245(&zero), None);
        assert!(yjx_model(0x3837, "mchose g3 v2 pro").is_some());
        assert!(yjx_model(0x3837, "mchose g3 a").is_some());
        assert!(yjx_model(0xA8A5, "mchose g3 v2 pro").is_none());
        let mut body = zero;
        for (raw, level) in [(1, 10), (24, 20), (25, 30), (95, 100)] {
            body[8] = raw;
            assert_eq!(parse_g3_4245(&body), Some((level, false)));
        }
        body[9] = 5;
        assert_eq!(parse_g3_4245(&body), None);

        let mut smoother = G7Smoother::default();
        let t0 = Instant::now();
        for step in 0..4 {
            assert_eq!(
                smoother.smooth(80, false, t0 + Duration::from_secs(step * 6)),
                None
            );
        }
        assert_eq!(
            smoother.smooth(80, false, t0 + Duration::from_secs(24)),
            Some(80)
        );
        // Reset and verify single >20% drop spike is held until confirmed.
        let mut s2 = G7Smoother::default();
        assert_eq!(s2.smooth(90, false, t0), Some(90));
        assert_eq!(s2.smooth(90, false, t0 + Duration::from_secs(6)), Some(90));
        assert_eq!(s2.smooth(40, false, t0 + Duration::from_secs(12)), Some(90));
        assert_eq!(s2.smooth(42, false, t0 + Duration::from_secs(18)), Some(41));
    }

    #[test]
    fn yjx_online_gate_distinguishes_receivers_with_the_same_name() {
        let mut status = [0; 64];
        status[..2].copy_from_slice(&[0xAA, 0xED]);
        for (state, new, old) in [
            (0, true, false),
            (1, false, false),
            (2, true, true),
            (3, false, false),
        ] {
            status[8] = state;
            assert_eq!(yjx_online(0x3837, &status), new);
            assert_eq!(yjx_online(0xA8A5, &status), old);
            assert!(!yjx_online(0x3837, &status[..63]));
        }
        status[8] = 2;
        status[1] = 0x30;
        assert!(!yjx_online(0x3837, &status));
        assert!(!yjx_online(0xA8A5, &status));
    }

    #[test]
    fn eweadn_scheme_a_skips_echo_and_shared_static_models() {
        assert_eq!(yjx_model(0xA8A5, "eweadn e11"), None);
        assert_eq!(yjx_model(0xA8A5, "eweadn x23 pro"), None);
        assert!(yjx_model(0xA8A5, "eweadn x23se").is_some());
        let mut reply = [0; 64];
        reply[1..9].copy_from_slice(&[0xF0, 0x30, 1, 11, 46, 1, 1, 1]);
        reply[9] = 61;
        assert_eq!(parse_eweadn_freq_a(&reply), None);
        reply[4] = 42;
        assert_eq!(parse_eweadn_freq_a(&reply), Some((61, false)));
        reply.rotate_left(1);
        reply[0] = 0xAA;
        reply[9] = 1;
        assert_eq!(parse_eweadn_freq_a(&reply), Some((61, true)));
        assert_eq!(parse_eweadn_freq_a(&reply[..63]), None);
    }

    #[test]
    fn mchose_headsets_v9_turbo_plus_x9_v9_pro2_and_v9_pro() {
        // V9 Turbo+ (#193: 55 65 64 02 -> 100%) and X9 (#458: 55 65 28 02 -> 40% discharging).
        let turbo_100 = padded_hex("55 65 64 02", 64);
        let x9_40 = padded_hex("55 65 28 02", 64);
        let x9_charging = padded_hex("55 65 28 03", 64);
        let x9_asleep = padded_hex("55 65 28 1A", 64);
        assert_eq!(parse_status_55(&turbo_100, false), Some((Some(100), false)));
        assert_eq!(parse_status_55(&x9_40, false), Some((Some(40), false)));
        assert_eq!(parse_status_55(&x9_charging, false), Some((None, true)));
        assert_eq!(parse_status_55(&x9_asleep, false), None);
        assert_eq!(parse_status_55(&status_55_request(), true), None);
        let full = padded_hex("55 65 64 04", 64);
        assert_eq!(parse_status_55(&full, true), Some((Some(100), false)));
        assert_eq!(parse_status_55(&full, false), None);
        assert_eq!(parse_status_55(&full[..4], true), None);
        assert_eq!(
            parse_status_55(&padded_hex("55 65 3B 04", 64), true),
            Some((None, false))
        );

        // V9 Pro 2 (3837:6011): echoes V9_QUERY ignored, offline byte 8 == 0 rejected, 0xD0 -> 80%.
        let req = v9_pro2_request();
        assert!(!matches_v9_pro2_frame(&req));
        let v9_pro2_online = padded_hex("55 AA 01 00 03 00 01 0B 01 D0", 64);
        let v9_pro2_offline = padded_hex("55 AA 01 00 03 00 01 0B 00 50", 64);
        assert_eq!(parse_v9_pro2_reply(&v9_pro2_online), Some((80, true)));
        assert_eq!(parse_v9_pro2_reply(&v9_pro2_offline), None);

        // V9 Pro (291D:385D): status 0x00 = charging, 0x02 = discharging.
        assert_eq!(
            parse_status_55(&padded_hex("55 65 3C 00", 64), true),
            Some((None, true))
        );
        assert_eq!(
            parse_status_55(&padded_hex("55 65 14 02", 64), true),
            Some((Some(20), false))
        );
    }

    #[test]
    fn blk_model_firmware_and_r9_push_validation() {
        for model in ["mchose g9", "mchose v9", "mchose s9 pro"] {
            assert_eq!(blk_model(0x385D, model), None);
        }
        assert!(blk_model(0x385D, "mchose g9 pro").is_some());
        assert_eq!(blk_model(0x6045, "mchose x9 pro"), None);
        assert!(blk_model(0x600D, "mchose v9 turbo").is_some());
        assert_eq!(blk_model(0xB011, "valkyrie vk s1"), Some("Valkyrie VK S1"));
        assert_eq!(blk_model(0xB011, "s9 gaming headset"), None);
        assert_eq!(blk_model(0xB011, ""), None);
        let mut fw = [0; 64];
        fw[..3].copy_from_slice(&[0xAA, 1, 1]);
        assert_eq!(blk_firmware_ok(&fw, 8), None);
        fw[2] = 0;
        fw[5] = 6;
        assert_eq!(blk_firmware_ok(&fw, 8), Some(false));
        assert_eq!(blk_firmware_ok(&fw, 6), Some(true));
        let mut r9 = [0; 64];
        r9[..10].copy_from_slice(&[0x55, 0xAA, 1, 1, 3, 0, 4, 0x22, 1, 33]);
        r9[10] = xor_u8(&r9[3..10]);
        assert_eq!(parse_v9_pro2_reply(&r9), Some((33, false)));
        r9[10] ^= 1;
        assert_eq!(parse_v9_pro2_reply(&r9), None);
        r9[4] = 57;
        assert_eq!(parse_v9_pro2_reply(&r9), None);
    }

    #[test]
    fn rapoo_active_ba_and_passive_bb_bd_07_captures() {
        // MT760mini 的 0xBA 报告。
        assert_eq!(
            parse_rapoo_ba(&padded_hex("01 01 5E", 31)),
            Some((94, false))
        );
        assert_eq!(
            parse_rapoo_ba(&padded_hex("BA 01 01 2D", 32)),
            Some((45, false))
        );
        assert_eq!(parse_rapoo_ba(&hex_bytes("BA 01 02 00")), Some((0, true)));
        assert_eq!(parse_rapoo_ba(&hex_bytes("01 01 65")), None);
        assert_eq!(parse_rapoo_ba(&hex_bytes("00 01 5E")), None);
        assert_eq!(parse_rapoo_ba(&hex_bytes("01 00 5E")), None);

        // Passive VT9 Pro / VT9 Pro Mini 0xBB Wireshark capture (#109).
        let vt9_pro_100 = hex_bytes("BB B0 42 20 03 01 64");
        let vt9_mini_78 = padded_hex("BB B0 42 20 03 01 4E", 32);
        let vt9_charging = padded_hex("BB B0 42 20 03 02 55", 32);
        assert_eq!(parse_rapoo_vt9pro_bb(&vt9_pro_100), Some((100, false)));
        assert_eq!(parse_rapoo_vt9pro_bb(&vt9_mini_78), Some((78, false)));
        assert_eq!(parse_rapoo_vt9pro_bb(&vt9_charging), Some((85, true)));
        let mut trailing_nonzero = vt9_mini_78;
        trailing_nonzero[12] = 1;
        assert_eq!(parse_rapoo_vt9pro_bb(&trailing_nonzero), None);

        // Passive V700DIY-98 0xBD real capture (#193: 84% on battery).
        let v700_bd = padded_hex("BD 01 00 07 00 46 00 01 54", 32);
        assert_eq!(parse_rapoo_gen2_push(&v700_bd), Some((84, false)));

        // Passive PASSIVE_VT report 0x07 captures (VT6 Max 83%, VT3S USB vs 2.4G frames).
        let vt6_max = hex_bytes("07 20 00 D6 06 D6 06 01 53 00 04 84 00 52 46 00 02 03 AE");
        assert_eq!(parse_rapoo_passive_vt(&vt6_max), Some((83, Some(false))));

        let vt3s_usb_mode = padded_hex("07 12 00 00 00 00 00 01 50", 19);
        let vt3s_24g_full = padded_hex("07 10 00 00 00 00 00 03 5E", 19);
        assert_eq!(parse_rapoo_passive_vt(&vt3s_usb_mode), None);
        assert_eq!(
            parse_rapoo_passive_vt(&vt3s_24g_full),
            Some((94, Some(true)))
        );
        assert_eq!(parse_rapoo_gen2_push(&vt3s_24g_full), Some((94, true)));

        // 69 个 VT 无线 PID、转发底座及原有 1B20、1B21。
        let count = (0x1400u16..=0x1B30)
            .filter(|&pid| rapoo_passive_vt_name(pid).is_some())
            .count();
        assert_eq!(count, 72);
    }

    #[test]
    fn passive_vt_requires_matching_input_and_live_dock() {
        for pid in [0x1410, 0x145A, 0x146D, 0x1478, 0x14A9, 0x14AA] {
            assert!(rapoo_passive_vt_name(pid).is_some());
        }
        for pid in [0x1419, 0x1461, 0x1472, 0x14A3, 0x1601, 0x1B16] {
            assert!(rapoo_passive_vt_name(pid).is_none());
        }
        let mut raw = [7, 0x20, 0, 1, 2, 3, 4, 0, 63];
        assert_eq!(parse_rapoo_passive_vt(&raw), Some((63, None)));
        assert_eq!(parse_rapoo_passive_vt(&raw[..8]), None);
        raw[7] = 2;
        raw[1] = 0x22;
        assert_eq!(parse_rapoo_passive_vt(&raw), None);
        raw[0] = 0xBD;
        raw[1] = 1;
        raw[7] = 3;
        assert_eq!(parse_rapoo_gen2_push(&raw), None);
    }

    #[test]
    fn rapoo_mixed_reports_require_their_own_declared_size() {
        let mut raw = [0; 32];
        raw[0] = 0xBD;
        raw[1] = 1;
        raw[7..9].copy_from_slice(&[2, 34]);
        assert_eq!(
            rapoo_input(&raw, 0xBD, Some(12), Some(32)).and_then(parse_rapoo_gen2_push),
            Some((34, true))
        );
        assert_eq!(rapoo_input(&raw, 0xBD, Some(12), None), None);
        assert_eq!(rapoo_input(&raw, 0xBD, None, Some(32)), None);
        assert_eq!(rapoo_input(&raw, 0x07, Some(32), Some(32)), None);
        assert_eq!(rapoo_input(&raw[..11], 0xBD, Some(12), Some(32)), None);
        assert_eq!(
            rapoo_input(&raw, 0xBD, Some(8), Some(32)).and_then(parse_rapoo_gen2_push),
            None
        );
        raw[0] = 7;
        raw[7] = 3;
        assert_eq!(
            rapoo_input(&raw[..9], 7, Some(9), Some(32)).and_then(parse_rapoo_gen2_push),
            Some((34, true))
        );
    }

    #[test]
    fn rapoo_mt_and_vt_bb_routes_and_dual_8k_feature() {
        let mut raw = [0xBB, 0xB0, 0, 2, 7, 1, 43];
        for pid in [
            0x1200, 0x1205, 0x1211, 0x1214, 0x1244, 0x1601, 0x1851, 0x185A, 0x1870, 0x4405,
        ] {
            assert!(bb_usage(pid, 2));
            assert!(!bb_usage(pid, 0xE));
            assert_eq!(parse_rapoo_bb(pid, &raw), Some((43, None)));
        }
        assert!(!bb_usage(0x1849, 2));
        assert!(!bb_usage(0x1221, 2));
        assert!(bb_usage(0x1221, 0xE));
        assert!(bb_usage(0x1872, 2) && bb_usage(0x1872, 0xE));
        raw[5] = 2;
        assert_eq!(parse_rapoo_bb(0x1872, &raw), None);
        assert_eq!(parse_rapoo_bb(0x1200, &raw), Some((43, None)));
        raw[0] = 0xBC;
        assert_eq!(parse_rapoo_bb(0x1200, &raw), None);
        let mut status = [0; 61];
        status[0] = 0x2A;
        status[9] = 54;
        assert_eq!(parse_rapoo_2a(&status, 61), None);
        status[4] = 3;
        assert_eq!(parse_rapoo_2a(&status, 61), Some(54));
        assert_eq!(parse_rapoo_2a(&status[..60], 61), None);
        status[9] = 101;
        assert_eq!(parse_rapoo_2a(&status, 61), None);
    }
}
