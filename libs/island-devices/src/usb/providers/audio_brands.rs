//! 无线耳机、基站和同系列外设的电量查询及只读推送。
//! 原有 HyperX / SteelSeries 协议依据 MIT 授权的 xiaotang-daozai、HaloBattery 和 HyperHeadset 资料。

mod control;
mod headsets;
mod passive;
pub(in crate::usb) use passive::handles as push_only;
mod zhuaudio;

use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_BUTTON_CAPS, HIDP_REPORT_TYPE, HIDP_VALUE_CAPS, HidP_Feature, HidP_GetButtonCaps,
    HidP_Input, HidP_Output,
};

use crate::{
    battery::Batch,
    model::{DeviceParts, Kind, PartBattery},
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{Collection, HidHandle, strip_zero_report_id},
    },
};

const HP_VID: u16 = 0x03F0;
const KINGSTON_VID: u16 = 0x0951;
const STEELSERIES_VID: u16 = 0x1038;

const ERROR_INVALID_FUNCTION: u32 = 1;

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        HP_VID
            | KINGSTON_VID
            | STEELSERIES_VID
            | 0x054C
            | 0x0ECB
            | 0x1532
            | 0x260D
            | 0x2D99
            | 0x3206
            | 0x3329
            | 0x35BB
            | 0x35D8
            | 0x3654
            | 0x373B
            | 0x38B1
            | 0x39A5
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if !supports_vid(receiver.vid) {
        return None;
    }
    let (_, vid, pid) = crate::usb::topology::parse_root_usb_instance(&receiver.instance)?;
    if (vid, pid) != (receiver.vid, receiver.pid) {
        return None;
    }
    let reading = match (vid, pid) {
        _ if push_only(vid, pid) => passive::query(receiver, activity)?,
        (HP_VID | KINGSTON_VID, _) => return query_hyperx(receiver, activity, batch),
        (STEELSERIES_VID, _) => return query_steelseries(receiver, activity, batch),
        (0x3654, 0x5055) => zhuaudio::query(receiver, activity, batch)?,
        (0x3206, 0x7015) | (0x39A5, 0x3FF1) => control::misiom(receiver, batch)?,
        (0x054C, 0x0E53) => control::inzone_h9(receiver, batch)?,
        (0x373B, 0x11CA | 0x11CB) => control::n9(receiver, batch, "ATK N9 Pro")?,
        (0x373B, 0x1203 | 0x1204) => control::n9(receiver, batch, "ATK N9 Ultra")?,
        _ => headsets::query(receiver, activity, batch)?,
    };
    Some(vec![reading])
}

// 先校验同一 USB 父设备下集合的唯一性，再检查报告；不能靠过滤掉描述符异常的副本消除歧义。
fn unique_collection(receiver: &UsbReceiver, page: u16, usage: u16) -> Option<&Collection> {
    let col = pick_preferred_collection(&receiver.collections, None, |c| {
        (c.usage_page, c.usage) == (page, usage)
    })?;
    ((col.vid, col.pid) == (receiver.vid, receiver.pid)).then_some(col)
}

// Windows 的报告长度是集合最大值。仅接受每个 ID 恰好一个完整字节数组，且能解释最大值。
fn value_lengths(fields: &[HIDP_VALUE_CAPS], max: usize) -> Option<BTreeMap<u8, usize>> {
    let mut lengths = BTreeMap::new();
    for field in fields {
        let len = usize::from(field.ReportCount) + 1;
        if field.IsAlias
            || field.BitSize != 8
            || len < 2
            || lengths.insert(field.ReportID, len).is_some()
        {
            return None;
        }
    }
    // 同一方向不能混用无编号报告和显式 ID。
    (lengths.values().max() == Some(&max) && (lengths.len() == 1 || !lengths.contains_key(&0)))
        .then_some(lengths)
}

fn byte_reports(col: &Collection, kind: HIDP_REPORT_TYPE) -> Option<BTreeMap<u8, usize>> {
    use crate::usb::io::HIDP_STATUS_SUCCESS;
    let data = col.preparsed();
    let (values, buttons) = super::reports::counts(col, kind)?;
    let max = if kind == HidP_Input {
        col.input_len
    } else if kind == HidP_Output {
        col.output_len
    } else {
        col.feature_len
    };
    if !(2..=4096).contains(&max) {
        return None;
    }
    if (values, buttons) == (0, 1) {
        // ZG4 等固定 Usage 的 Data,Array 会被 Windows 列成单个 Button Cap。
        let mut item = HIDP_BUTTON_CAPS::default();
        let mut count = 1;
        // SAFETY: count 限定为一个元素。
        if unsafe { HidP_GetButtonCaps(kind, &mut item, &mut count, data) }.0 != HIDP_STATUS_SUCCESS
            || count != 1
            || item.IsAlias
            || item.BitField & 3 != 0
        {
            return None;
        }
        let byte_array = if item.IsRange {
            // SAFETY: IsRange 为真时可取 Range。
            let range = unsafe { item.Anonymous.Range };
            (range.UsageMin, range.UsageMax) == (0, 255)
        } else {
            // SAFETY: 固定 Usage 时使用 NotRange 视图，两个 Usage 槽必须相同。
            let fixed = unsafe { item.Anonymous.NotRange };
            fixed.Usage == fixed.Reserved1 && usize::from(item.ReportCount) + 1 == max
        };
        return byte_array.then(|| BTreeMap::from([(item.ReportID, max)]));
    }
    if buttons != 0 || !(1..=32).contains(&values) {
        return None;
    }
    value_lengths(&super::reports::values(col, kind, values)?, max)
}

fn byte_report_len(col: &Collection, kind: HIDP_REPORT_TYPE, id: u8) -> Option<usize> {
    let len = *byte_reports(col, kind)?.get(&id)?;
    let supported = if kind == HidP_Input {
        col.supports_input(id)
    } else if kind == HidP_Output {
        col.supports_output(id)
    } else {
        col.supports_feature(id)
    };
    supported.then_some(len)
}

fn sole_pair(col: &Collection, input: u8, output: u8, len: usize) -> bool {
    (col.input_len, col.output_len) == (len, len)
        && col.supports_pair(input, output)
        && byte_reports(col, HidP_Input) == Some(BTreeMap::from([(input, len)]))
        && byte_reports(col, HidP_Output) == Some(BTreeMap::from([(output, len)]))
}

fn build_reading(
    receiver: &UsbReceiver,
    model_name: &str,
    kind: Kind,
    battery: Option<u8>,
    charging: Option<bool>,
    approximate: bool,
    parts: Option<DeviceParts>,
) -> UsbReading {
    // Keep the localized catalog display name stable when the receiver is already in CATALOG;
    // supply the exact model name for upstream PIDs outside the static catalog.
    let name = if receiver.catalog_name.is_some() {
        None
    } else {
        Some(model_name.to_owned())
    };
    UsbReading {
        sub_key: String::new(),
        name,
        kind: Some(kind),
        battery,
        charging,
        approximate,
        parts,
    }
}

fn report_with_prefix<const LEN: usize>(prefix: &[u8]) -> [u8; LEN] {
    let mut report = [0u8; LEN];
    report[..prefix.len()].copy_from_slice(prefix);
    report
}

fn pick_preferred_collection(
    collections: &[Collection],
    preferred_interface: Option<u8>,
    mut predicate: impl FnMut(&Collection) -> bool,
) -> Option<&Collection> {
    let matched: Vec<&Collection> = collections.iter().filter(|c| predicate(c)).collect();
    if let [only] = matched.as_slice() {
        return Some(*only);
    }
    if let Some(iface) = preferred_interface {
        let on_iface: Vec<&Collection> = matched
            .into_iter()
            .filter(|c| c.interface == Some(iface))
            .collect();
        if let [only] = on_iface.as_slice() {
            return Some(*only);
        }
    }
    None
}

// =============================================================================
// HyperX Protocol Family (HP 0x03F0 & Kingston 0x0951)
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HyperXProto {
    Cloud2Hp,
    Cloud2Kingston,
    CloudFlightS,
    CloudAlpha2,
    CloudAlphaWireless,
    Cloud3,
    Cloud3S,
    CloudCore,
    StingerCore,
    CloudFlight,
    Ngenuity,
}

fn hyperx_model(vid: u16, pid: u16) -> Option<(HyperXProto, &'static str, Kind)> {
    match (vid, pid) {
        // Cloud II Wireless (HP dongle revisions)
        (HP_VID, 0x0696 | 0x018B) => Some((
            HyperXProto::Cloud2Hp,
            "HyperX Cloud II Wireless",
            Kind::Headphones,
        )),
        (HP_VID, 0x0C8C) => Some((
            HyperXProto::Cloud2Hp,
            "HyperX Cloud Flight (PlayStation)",
            Kind::Headphones,
        )),
        (HP_VID, 0x0D93) => Some((
            HyperXProto::Cloud2Hp,
            "HyperX Cloud Stinger 2 Wireless",
            Kind::Headphones,
        )),
        (KINGSTON_VID, 0x16EA) => Some((
            HyperXProto::CloudFlightS,
            "HyperX Cloud Flight S",
            Kind::Headphones,
        )),
        // Cloud II Wireless (Kingston dongle revision)
        (KINGSTON_VID, 0x1718) => Some((
            HyperXProto::Cloud2Kingston,
            "HyperX Cloud II Wireless",
            Kind::Headphones,
        )),
        // Cloud Alpha 2 Wireless Base Station (0x08BE Controller; 0x0ABE is Chat audio-only)
        (HP_VID, 0x08BE) => Some((
            HyperXProto::CloudAlpha2,
            "HyperX Cloud Alpha 2",
            Kind::Headphones,
        )),
        // Cloud Alpha Wireless (300h)
        (HP_VID, 0x098D) => Some((
            HyperXProto::CloudAlphaWireless,
            "HyperX Cloud Alpha Wireless",
            Kind::Headphones,
        )),
        // Cloud III Wireless & Cloud II Core Wireless (shared 0x66 / FF13:0001 protocol)
        (HP_VID, 0x05B7 | 0x0FCC | 0x0C9D) => Some((
            HyperXProto::Cloud3,
            "HyperX Cloud III Wireless",
            Kind::Headphones,
        )),
        (HP_VID, 0x069F | 0x0795 | 0x0995) => Some((
            HyperXProto::Cloud3,
            "HyperX Cloud II Core Wireless",
            Kind::Headphones,
        )),
        // Cloud III S Wireless
        (HP_VID, 0x02CC | 0x06BE) => Some((
            HyperXProto::Cloud3S,
            "HyperX Cloud III S Wireless",
            Kind::Headphones,
        )),
        // Cloud Core Wireless (Kingston & HP IDs)
        (KINGSTON_VID | HP_VID, 0x173F | 0x1740) => Some((
            HyperXProto::CloudCore,
            "HyperX Cloud Core Wireless",
            Kind::Headphones,
        )),
        // Cloud Stinger Core Wireless
        (HP_VID, 0x0A8E | 0x0A93 | 0x0B93) | (KINGSTON_VID, 0x170B | 0x1713) => Some((
            HyperXProto::StingerCore,
            "HyperX Cloud Stinger Core Wireless",
            Kind::Headphones,
        )),
        // Cloud Flight Wireless
        (KINGSTON_VID, 0x16C4 | 0x1723 | 0x1749) | (HP_VID, 0x0E90) => Some((
            HyperXProto::CloudFlight,
            "HyperX Cloud Flight Wireless",
            Kind::Headphones,
        )),
        // NGENUITY universal wireless protocol (Pulsefire Haste 2 Wireless)
        (HP_VID, 0x0D97 | 0x0F98) => Some((
            HyperXProto::Ngenuity,
            "HyperX Pulsefire Haste 2 Wireless",
            Kind::Mouse,
        )),
        _ => None,
    }
}

// 这些接收器在热插拔和高频轮询时会断音。按实例推迟首次查询，失败时延长间隔；
// 未到时间返回 None，由外层 USB 缓存保留上次读数。
#[derive(Default)]
struct AudioGate {
    next: Option<Instant>,
    interval: u64,
}

impl AudioGate {
    fn ready(&mut self, now: Instant) -> bool {
        now >= *self.next.get_or_insert(now + Duration::from_secs(15))
    }

    fn finish(&mut self, now: Instant, success: bool) {
        self.interval = if success {
            60
        } else {
            (self.interval * 2).clamp(120, 300)
        };
        self.next = Some(now + Duration::from_secs(self.interval));
    }
}

fn query_hyperx(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let (proto, name, kind) = hyperx_model(receiver.vid, receiver.pid)?;
    let gated = matches!(proto, HyperXProto::StingerCore | HyperXProto::CloudCore)
        || matches!(receiver.pid, 0x0C8C | 0x0D93);
    let key = gated.then(|| format!("{}#hyperx_interval", receiver.instance));
    if let Some(key) = &key
        && !activity.state_mut::<AudioGate>(key).ready(Instant::now())
    {
        return None;
    }
    let reading = read_hyperx(receiver, activity, batch, proto);
    if let Some(key) = &key {
        activity
            .state_mut::<AudioGate>(key)
            .finish(Instant::now(), reading.is_some());
    }
    let (battery, charging, approximate) = reading?;
    if battery.is_none() && charging != Some(true) {
        return None;
    }
    Some(vec![build_reading(
        receiver,
        name,
        kind,
        battery,
        charging,
        approximate,
        None,
    )])
}

fn read_hyperx(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
    proto: HyperXProto,
) -> Option<(Option<u8>, Option<bool>, bool)> {
    let (battery, charging, approximate) = match proto {
        HyperXProto::Cloud2Hp => {
            let (lvl, chg) = read_hyperx_cloud2_hp(receiver, batch)?;
            (Some(lvl), chg, false)
        }
        HyperXProto::Cloud2Kingston | HyperXProto::CloudFlightS => {
            let lvl = read_hyperx_kingston(receiver, batch)?;
            (Some(lvl), None, false)
        }
        HyperXProto::CloudAlpha2 => {
            let (lvl, chg) = read_hyperx_alpha2(receiver, batch)?;
            (Some(lvl), chg, false)
        }
        HyperXProto::CloudAlphaWireless => {
            let (lvl, chg) = read_hyperx_alpha_wireless(receiver, batch)?;
            (lvl, chg, false)
        }
        HyperXProto::Cloud3 => {
            let (lvl, chg) = read_hyperx_cloud3(receiver, batch)?;
            (Some(lvl), chg, false)
        }
        HyperXProto::Cloud3S => {
            let (lvl, chg) = read_hyperx_cloud3s(receiver, activity, batch)?;
            (Some(lvl), chg, false)
        }
        HyperXProto::CloudCore => {
            let (lvl, chg) = read_hyperx_cloud_core(receiver, activity, batch)?;
            (Some(lvl), chg, true)
        }
        HyperXProto::StingerCore => {
            let (lvl, chg) = read_hyperx_stinger_core(receiver, batch)?;
            (Some(lvl), Some(chg), true)
        }
        HyperXProto::CloudFlight => {
            let (lvl, chg) = read_hyperx_cloud_flight(receiver, batch)?;
            (lvl, Some(chg), true)
        }
        HyperXProto::Ngenuity => {
            let (lvl, chg) = read_hyperx_ngenuity(receiver, batch)?;
            (Some(lvl), chg, false)
        }
    };
    Some((battery, charging, approximate))
}

// 沿用本库充电语义：2 表示已充满，只有 1 表示正在充电。
fn hyperx_charging_state(state: u8) -> Option<bool> {
    match state {
        0 | 2 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

// ---- 1. Cloud II Wireless、Cloud Flight PS、Cloud Stinger 2 -----------------

const CLOUD2_HP_PACKET_LEN: usize = 52;
const CLOUD2_HP_REPORT_ID: u8 = 0x06;
const CLOUD2_CMD_LEVEL: u8 = 0x02;
const CLOUD2_CMD_CHARGING: u8 = 0x03;

fn cloud2_hp_request(cmd: u8) -> [u8; CLOUD2_HP_PACKET_LEN] {
    report_with_prefix::<CLOUD2_HP_PACKET_LEN>(&[CLOUD2_HP_REPORT_ID, 0xFF, 0xBB, cmd, 0x00])
}

fn parse_cloud2_hp_level(report: &[u8]) -> Option<u8> {
    if report.len() <= 7 || report[..4] != [CLOUD2_HP_REPORT_ID, 0xFF, 0xBB, CLOUD2_CMD_LEVEL] {
        return None;
    }
    // 请求回显的电压和电量都为零。
    (report[7] <= 100 && report[5..8] != [0; 3]).then_some(report[7])
}

fn parse_cloud2_hp_charging(report: &[u8]) -> Option<bool> {
    if report.len() <= 4 || report[..4] != [CLOUD2_HP_REPORT_ID, 0xFF, 0xBB, CLOUD2_CMD_CHARGING] {
        return None;
    }
    hyperx_charging_state(report[4])
}

fn query_cloud2_hp_cmd<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    cmd: u8,
    parse: fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let _ = handle.flush_queue();
    // 仅传命令前缀，HidHandle 按已验证的 Windows 输出长度补零。
    if !handle.write(
        batch,
        &cloud2_hp_request(cmd)[..4],
        Duration::from_millis(500),
    ) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(100)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_hidapi(batch, 20, remaining)?;
        if let Some(val) = parse(&reply) {
            return Some(val);
        }
    }
}

fn read_hyperx_cloud2_hp(receiver: &UsbReceiver, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let col = unique_collection(receiver, 0xFF90, 0x0303)?;
    let valid_len = if matches!(receiver.pid, 0x0C8C | 0x0D93) {
        (20..=64).contains(&col.input_len) && (20..=64).contains(&col.output_len)
    } else {
        (20..=64).contains(&col.input_len) && (CLOUD2_HP_PACKET_LEN..=64).contains(&col.output_len)
    };
    if !valid_len || !col.supports_pair(CLOUD2_HP_REPORT_ID, CLOUD2_HP_REPORT_ID) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let level = query_cloud2_hp_cmd(&mut handle, batch, CLOUD2_CMD_LEVEL, parse_cloud2_hp_level)?;
    let charging = query_cloud2_hp_cmd(
        &mut handle,
        batch,
        CLOUD2_CMD_CHARGING,
        parse_cloud2_hp_charging,
    );
    Some((level, charging))
}

// ---- 2. HyperX Cloud II Wireless / Flight S (Kingston 0951:1718 / 16EA) -----

// 两款仅确认了 BB 02 电量查询，不额外发 BB 03 猜测充电状态。
const KINGSTON_LEVEL: [u8; 16] = [
    0x06, 0, 2, 0, 0x9A, 0, 0, 0x68, 0x4A, 0x8E, 0x0A, 0, 0, 0, 0xBB, 2,
];

fn parse_cloud2_kingston_level(report: &[u8]) -> Option<u8> {
    match report {
        &[0x0B, _, 0xBB, 2, _, _, _, level @ 1..=100, ..] => Some(level),
        _ => None,
    }
}

fn parse_flight_s_level(report: &[u8]) -> Option<u8> {
    let &[0x0B | 0x06, _, _, 0x02, _, high, low, level @ 0..=100, ..] = report else {
        return None;
    };
    // 开机瞬间有电压但百分比尚未就绪；低电压下的真实 0% 仍须保留。
    let mv = u16::from_be_bytes([high, low]);
    (mv != 0 && (level != 0 || mv < 3500)).then_some(level)
}

fn read_hyperx_kingston(receiver: &UsbReceiver, batch: &Batch) -> Option<u8> {
    let col = unique_collection(receiver, 0xFF13, 1)?;
    let cloud2 = (col.vid, col.pid) == (KINGSTON_VID, 0x1718);
    let inputs = byte_reports(col, HidP_Input)?;
    let input = |id| {
        inputs
            .get(&id)
            .copied()
            .filter(|&len| len >= 8 && col.supports_input(id))
    };
    let (input_b, input_6) = (input(0x0B), input(6));
    if (input_b.is_none() && (cloud2 || input_6.is_none()))
        || byte_report_len(col, HidP_Output, 0x06)? < KINGSTON_LEVEL.len()
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    // 只有 1718 需要预读，并允许中断写失败后用同一包走一次控制传输。
    if cloud2 && inputs.contains_key(&0x06) && col.supports_input(0x06) {
        let _ = handle.get_input_report(batch, 0x06, Duration::from_millis(200));
    }
    if !handle.write(batch, &KINGSTON_LEVEL, Duration::from_millis(500)) {
        if !cloud2 || !(KINGSTON_LEVEL.len()..=4096).contains(&col.output_len) {
            return None;
        }
        let mut request = vec![0; col.output_len];
        request[..KINGSTON_LEVEL.len()].copy_from_slice(&KINGSTON_LEVEL);
        if !handle.set_output_report(batch, &request, Duration::from_millis(400)) {
            return None;
        }
    }
    if cloud2 && !batch.sleep(Duration::from_millis(100)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    for _ in 0..32 {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_raw(batch, remaining)?;
        if matches!(reply.as_slice(), [0x06 | 0x0B, _, _, 1, 3, ..]) {
            return None; // 关机事件，不能继续采用缓冲区里的旧电量。
        }
        let length = match reply.first()? {
            0x0B => input_b,
            0x06 if !cloud2 => input_6,
            _ => None,
        };
        if !length.is_some_and(|len| reply.len() == len || reply.len() == col.input_len) {
            continue;
        }
        if let Some(level) = if cloud2 {
            parse_cloud2_kingston_level(&reply)
        } else {
            parse_flight_s_level(&reply)
        } {
            return Some(level);
        }
    }
    None
}

// ---- 3. HyperX Cloud Alpha 2 Wireless Base Station (03F0:08BE) --------------

const ALPHA2_REPORT_LEN: usize = 64;
const ALPHA2_QUERY: [u8; 2] = [0x50, 0x02];
const ALPHA2_REPLY: [u8; 2] = [0x51, 0x02];

fn alpha2_request() -> [u8; ALPHA2_REPORT_LEN] {
    report_with_prefix::<ALPHA2_REPORT_LEN>(&ALPHA2_QUERY)
}

fn parse_cloud_alpha_2(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let report = report.get(..ALPHA2_REPORT_LEN)?;
    if !report.starts_with(&ALPHA2_REPLY) || report[2] > 100 {
        return None;
    }
    Some((report[2], Some(report[6] & 0x80 != 0)))
}

fn read_hyperx_alpha2(receiver: &UsbReceiver, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let col = pick_preferred_collection(&receiver.collections, Some(2), |c| {
        (c.usage_page, c.usage) == (0xFF13, 0xFF00)
            && c.output_len >= ALPHA2_REPORT_LEN
            && c.input_len >= ALPHA2_REPORT_LEN
            && c.supports_output(ALPHA2_QUERY[0])
            && c.supports_input(ALPHA2_REPLY[0])
    })?;
    let mut handle = col.open_read_write()?;
    // Drain stale housekeeping reports (`ff 01`, `44`/`45`) when NGENUITY is running alongside.
    let _ = handle.flush_queue();
    handle.drain_inputs(batch, 64);
    let req = alpha2_request();
    if !handle.write(batch, &req, Duration::from_millis(500)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        batch.remaining()?;
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let step = remaining.min(Duration::from_millis(200));
        if let Some(report) = handle.read_raw(batch, step)
            && let Some(parsed) = parse_cloud_alpha_2(&report)
        {
            return Some(parsed);
        }
    }
}

// ---- 4. HyperX Cloud Alpha Wireless 300h (03F0:098D) ------------------------

const ALPHA_WL_PACKET_LEN: usize = 31;
const ALPHA_WL_REPORT_ID: u8 = 0x21;
const ALPHA_WL_MARKER: u8 = 0xBB;
const ALPHA_WL_SEL_CONNECTION: u8 = 0x03;
const ALPHA_WL_SEL_LEVEL: u8 = 0x0B;
const ALPHA_WL_SEL_CHARGING: u8 = 0x0C;

fn alpha_wireless_request(selector: u8) -> [u8; ALPHA_WL_PACKET_LEN] {
    report_with_prefix::<ALPHA_WL_PACKET_LEN>(&[ALPHA_WL_REPORT_ID, ALPHA_WL_MARKER, selector])
}

#[derive(Default)]
struct AlphaReading {
    connected: bool,
    level: Option<u8>,
    charging: Option<bool>,
}

impl AlphaReading {
    // 24/25/26 是同一通道上的异步通知，其余只收当前命令的回答。
    // 返回 true 表示已得到目标状态或耳机已关机，应停止本次等待。
    fn receive(&mut self, selector: u8, report: &[u8]) -> bool {
        let &[ALPHA_WL_REPORT_ID, ALPHA_WL_MARKER, op, value, ..] = report else {
            return false;
        };
        if report.len() != ALPHA_WL_PACKET_LEN {
            return false;
        }
        let field = match op {
            0x24 => ALPHA_WL_SEL_CONNECTION,
            0x25 => ALPHA_WL_SEL_LEVEL,
            0x26 => ALPHA_WL_SEL_CHARGING,
            _ if op == selector => op,
            _ => return false,
        };
        match field {
            ALPHA_WL_SEL_CONNECTION if value == 1 => {
                *self = Self::default();
                return true;
            }
            ALPHA_WL_SEL_CONNECTION if value == 2 => self.connected = true,
            ALPHA_WL_SEL_LEVEL if self.connected && value <= 100 => {
                // 全零电量回复与请求回显无法区分；仍接收明确的 25 / 0% 通知。
                if op == ALPHA_WL_SEL_LEVEL && report[3..].iter().all(|&b| b == 0) {
                    return false;
                }
                self.level = Some(value);
            }
            ALPHA_WL_SEL_CHARGING if self.connected && value <= 1 => {
                self.charging = Some(value == 1)
            }
            _ => return false,
        }
        selector == field
    }
}

fn read_hyperx_alpha_wireless(
    receiver: &UsbReceiver,
    batch: &Batch,
) -> Option<(Option<u8>, Option<bool>)> {
    let col = unique_collection(receiver, 0xFF43, 0x0202)?;
    if col.interface != Some(3)
        || col.col != Some(1)
        || col.feature_len != 0
        || (col.input_len, col.output_len) != (ALPHA_WL_PACKET_LEN, ALPHA_WL_PACKET_LEN)
        || !col.supports_pair(ALPHA_WL_REPORT_ID, ALPHA_WL_REPORT_ID)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    let mut state = AlphaReading::default();
    for selector in [
        ALPHA_WL_SEL_CONNECTION,
        ALPHA_WL_SEL_LEVEL,
        ALPHA_WL_SEL_CHARGING,
    ] {
        let deadline = Instant::now() + Duration::from_millis(750);
        if !handle.write(
            batch,
            &alpha_wireless_request(selector),
            Duration::from_millis(200),
        ) {
            break;
        }
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let Some(reply) = handle.read_raw(batch, remaining) else {
                break;
            };
            if state.receive(selector, &reply) {
                break;
            }
        }
        if !state.connected {
            return None;
        }
    }
    state.connected.then_some((state.level, state.charging))
}

// ---- 5. HyperX Cloud III Wireless & Cloud II Core (03F0: 05B7/0FCC/0C9D/069F/0795/0995)

const CLOUD3_REPORT_LEN: usize = 62;
const CLOUD3_REPORT_ID: u8 = 0x66;
const CLOUD3_CMD_BATTERY: u8 = 0x89;
const CLOUD3_RESP_BATTERY: u8 = 0x0D;
const CLOUD3_CMD_CHARGING: u8 = 0x8A;
const CLOUD3_RESP_CHARGING: u8 = 0x0C;

fn cloud3_request(cmd: u8) -> [u8; CLOUD3_REPORT_LEN] {
    report_with_prefix::<CLOUD3_REPORT_LEN>(&[CLOUD3_REPORT_ID, cmd])
}

fn parse_cloud3_percent(report: &[u8]) -> Option<u8> {
    match report {
        [
            CLOUD3_REPORT_ID,
            CLOUD3_CMD_BATTERY | CLOUD3_RESP_BATTERY,
            state_high,
            state_low,
            level,
            ..,
        ] if (*state_high != 0 || *state_low != 0) && *level <= 100 => Some(*level),
        _ => None,
    }
}

fn parse_cloud3_charge_state(report: &[u8]) -> Option<u8> {
    match report {
        [
            CLOUD3_REPORT_ID,
            CLOUD3_CMD_CHARGING | CLOUD3_RESP_CHARGING,
            state,
            ..,
        ] => Some(*state),
        _ => None,
    }
}

fn send_cloud3_request(col: &Collection, handle: &mut HidHandle, batch: &Batch, cmd: u8) -> bool {
    let req = cloud3_request(cmd);
    let can_output = col.output_len == CLOUD3_REPORT_LEN && col.supports_output(CLOUD3_REPORT_ID);
    let can_feature =
        col.feature_len == CLOUD3_REPORT_LEN && col.supports_feature(CLOUD3_REPORT_ID);
    if can_output {
        match handle.write_with_error(batch, &req, Duration::from_millis(500)) {
            Ok(()) => return true,
            // Some Windows Cloud III dongles reject WriteFile with ERROR_INVALID_FUNCTION (1)
            // and require HidD_SetFeature / IOCTL_HID_SET_FEATURE instead.
            Err(ERROR_INVALID_FUNCTION) if can_feature => {
                return handle.set_feature(batch, &req, Duration::from_millis(500));
            }
            Err(_) => return false,
        }
    }
    can_feature && handle.set_feature(batch, &req, Duration::from_millis(500))
}

fn query_cloud3_cmd<T>(
    col: &Collection,
    handle: &mut HidHandle,
    batch: &Batch,
    cmd: u8,
    parse: fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let _ = handle.flush_queue();
    if !send_cloud3_request(col, handle, batch, cmd) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        batch.remaining()?;
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let step = remaining.min(Duration::from_millis(200));
        if let Some(reply) = handle.read_hidapi(batch, 64, step)
            && let Some(val) = parse(&reply)
        {
            return Some(val);
        }
    }
}

fn read_hyperx_cloud3(receiver: &UsbReceiver, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let col = unique_collection(receiver, 0xFF13, 1)?;
    if col.input_len != CLOUD3_REPORT_LEN || !col.supports_input(CLOUD3_REPORT_ID) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let percent = query_cloud3_cmd(
        col,
        &mut handle,
        batch,
        CLOUD3_CMD_BATTERY,
        parse_cloud3_percent,
    )?;
    let charging = query_cloud3_cmd(
        col,
        &mut handle,
        batch,
        CLOUD3_CMD_CHARGING,
        parse_cloud3_charge_state,
    )
    .and_then(hyperx_charging_state);
    Some((percent, charging))
}

// ---- 6. HyperX Cloud III S Wireless (03F0: 02CC / 06BE) ---------------------

const CLOUD3S_REPORT_LEN: usize = 64;
const CLOUD3S_REPORT_ID: u8 = 0x0C;
const CLOUD3S_NOTE_ID: u8 = 0x0D;
const CLOUD3S_CMD_BATTERY: u8 = 0x06;
const CLOUD3S_CMD_CHARGING: u8 = 0x48;

#[derive(Default)]
struct CachedWriterPath {
    path: Option<String>,
}

struct OpenChannel {
    path: String,
    writes: bool,
    reads: bool,
    handle: HidHandle,
}

fn cloud3s_request(cmd: u8) -> [u8; CLOUD3S_REPORT_LEN] {
    report_with_prefix::<CLOUD3S_REPORT_LEN>(&[CLOUD3S_REPORT_ID, 0x02, 0x03, 0x01, 0x00, cmd])
}

fn parse_cloud3s_report(report: &[u8], command: u8) -> Option<u8> {
    if report.len() < 7 || (command == CLOUD3S_CMD_BATTERY && report == cloud3s_request(command)) {
        return None;
    }
    match report {
        [CLOUD3S_REPORT_ID, _, _, _, _, actual, state, ..]
            if *actual == command && (command != CLOUD3S_CMD_BATTERY || *state <= 100) =>
        {
            Some(*state)
        }
        [CLOUD3S_NOTE_ID, _, _, _, 1, level, ..]
            if command == CLOUD3S_CMD_BATTERY && *level <= 100 =>
        {
            Some(*level)
        }
        [CLOUD3S_NOTE_ID, _, _, _, 10, state, ..] if command == CLOUD3S_CMD_CHARGING => {
            Some(*state)
        }
        _ => None,
    }
}

fn query_cloud3s_command(
    channels: &mut [OpenChannel],
    cached_writer: &mut Option<String>,
    batch: &Batch,
    command: u8,
) -> Option<u8> {
    let request = cloud3s_request(command);
    let mut sent = false;
    if let Some(cached) = cached_writer.as_deref()
        && let Some(ch) = channels
            .iter_mut()
            .find(|ch| ch.writes && ch.path == cached)
    {
        if ch.handle.write(batch, &request, Duration::from_millis(400)) {
            sent = true;
        } else {
            *cached_writer = None;
        }
    }
    if !sent {
        for ch in channels.iter_mut() {
            if !ch.writes {
                continue;
            }
            if ch.handle.write(batch, &request, Duration::from_millis(400)) {
                *cached_writer = Some(ch.path.clone());
                sent = true;
                break;
            }
        }
    }
    if !sent {
        return None;
    }

    let reader_count = channels.iter().filter(|ch| ch.reads).count();
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        batch.remaining()?;
        let mut got_any = false;
        for ch in channels.iter_mut() {
            if !ch.reads {
                continue;
            }
            let rem = deadline.checked_duration_since(Instant::now())?;
            let wait = if reader_count == 1 {
                rem
            } else {
                rem.min(Duration::from_millis(25))
            };
            match ch.handle.read_hidapi(batch, 64, wait) {
                Some(report) => {
                    got_any = true;
                    if let Some(val) = parse_cloud3s_report(&report, command) {
                        return Some(val);
                    }
                }
                None if reader_count == 1 => return None,
                None => {}
            }
        }
        if !got_any && reader_count > 1 && !batch.sleep(Duration::from_millis(5)) {
            return None;
        }
    }
    None
}

fn read_hyperx_cloud3s(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<(u8, Option<bool>)> {
    let mut candidates: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            c.interface == Some(3)
                && (c.usage_page >= 0xFF00
                    || matches!(
                        (c.usage_page, c.usage),
                        (0xFF13, 0x0001) | (0xFFC0, 0x0202) | (0x01C0, 0x0001)
                    ))
        })
        .collect();
    // Order vendor pages (>= 0xFF00) ahead of 0x01C0 so writer probing prefers vendor endpoints.
    candidates.sort_by_key(|c| (c.usage_page < 0xFF00, c.usage_page));

    let mut channels: Vec<OpenChannel> = Vec::new();
    for col in candidates {
        let reads = col.input_len >= 7
            && (col.supports_input(CLOUD3S_REPORT_ID) || col.supports_input(CLOUD3S_NOTE_ID));
        let writes = (col.usage_page, col.usage) != (0x01C0, 0x0001)
            && col.output_len >= CLOUD3S_REPORT_LEN
            && col.supports_output(CLOUD3S_REPORT_ID);
        if !reads && !writes {
            continue;
        }
        let handle = if writes {
            col.open_read_write()
        } else {
            col.open_read_only()
        };
        let Some(handle) = handle else {
            continue;
        };
        let _ = handle.flush_queue();
        channels.push(OpenChannel {
            path: col.path.clone(),
            writes,
            reads,
            handle,
        });
    }
    if !channels.iter().any(|ch| ch.writes) || !channels.iter().any(|ch| ch.reads) {
        return None;
    }

    let state_key = format!("{}#cloud3s_writer", receiver.instance);
    let mut cached = activity
        .state_mut::<CachedWriterPath>(&state_key)
        .path
        .clone();
    let percent = query_cloud3s_command(&mut channels, &mut cached, batch, CLOUD3S_CMD_BATTERY)
        .filter(|&p| p <= 100)?;
    let charging = query_cloud3s_command(&mut channels, &mut cached, batch, CLOUD3S_CMD_CHARGING)
        .and_then(hyperx_charging_state);
    activity.state_mut::<CachedWriterPath>(&state_key).path = cached;
    Some((percent, charging))
}

// ---- 7. HyperX Cloud Core Wireless (0951 / 03F0: 173F / 1740) ---------------

const CLOUD_CORE_AVG_WINDOW: usize = 20;

const CLOUD_CORE_THRESHOLDS: [u16; 20] = [
    3328, 3584, 3674, 3704, 3732, 3744, 3754, 3764, 3774, 3784, 3794, 3804, 3824, 3840, 3860, 3890,
    3910, 3940, 3960, 3970,
];
const CLOUD_CORE_PERCENTAGES: [u8; 20] = [
    5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100,
];

#[derive(Default)]
struct CloudCoreVoltageState {
    samples: VecDeque<u16>,
}

fn cloud_core_voltage_to_percent(voltage: u16) -> u8 {
    if voltage <= CLOUD_CORE_THRESHOLDS[0] {
        return CLOUD_CORE_PERCENTAGES[0];
    }
    let idx = CLOUD_CORE_THRESHOLDS.partition_point(|&t| t <= voltage) - 1;
    CLOUD_CORE_PERCENTAGES[idx]
}

fn parse_cloud_core_response(reply: &[u8]) -> Option<(u16, Option<bool>)> {
    if reply.len() < 13 || reply[0] != STINGER_REPORT_ID || reply[1] != 0x12 {
        return None;
    }
    let voltage = u16::from_le_bytes([reply[11], reply[12]]);
    if !(2500..=4500).contains(&voltage) {
        return None;
    }
    let charging = match reply[9] {
        0x05 => Some(true),
        0x03 => Some(false),
        _ => None,
    };
    Some((voltage, charging))
}

// Kingston 的 FF 12 .. FE 回复只证实了电压。零电压明确表示离线，不能再采纳缓存的旧帧。
fn kingston_core_level(reply: &[u8]) -> Option<Option<u8>> {
    let [0xFF, 0x12, _, 0xFE, ..] = reply else {
        return None;
    };
    match u16::from_le_bytes(reply.get(11..13)?.try_into().ok()?) {
        0 => Some(None),
        mv @ 2500..=5000 => Some(Some(stinger_percent(mv, false))),
        _ => None,
    }
}

fn read_hyperx_cloud_core(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<(u8, Option<bool>)> {
    let col = stinger_collection(receiver)?;
    if receiver.vid == KINGSTON_VID {
        let mut handle = col.open_read_write()?;
        let level = query_stinger_feature(
            &mut handle,
            batch,
            col.feature_len,
            &STINGER_BATTERY_CMD,
            4,
            kingston_core_level,
        )??;
        return Some((level, None));
    }
    // 保留原 HP 版的 64 字节报文、充电位和滑动平均，不对其尝试 Kingston 的短报告。
    if col.feature_len != 64 {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let (voltage, charging) = query_stinger_feature(
        &mut handle,
        batch,
        col.feature_len,
        &STINGER_BATTERY_CMD,
        10,
        parse_cloud_core_response,
    )?;
    let key = format!("{}#cloud_core", receiver.instance);
    let state = activity.state_mut::<CloudCoreVoltageState>(&key);
    if state.samples.len() >= CLOUD_CORE_AVG_WINDOW {
        state.samples.pop_front();
    }
    state.samples.push_back(voltage);
    let sum: u32 = state.samples.iter().map(|&v| u32::from(v)).sum();
    let avg = (sum / state.samples.len() as u32) as u16;
    Some((cloud_core_voltage_to_percent(avg), charging))
}

// ---- 8. HyperX Cloud Stinger Core Wireless -----------------------------------

const STINGER_REPORT_ID: u8 = 0xFF;
const STINGER_CONNECTION_CMD: [u8; 20] = [
    0xFF, 0x07, 0x00, 0xFD, 0x04, 0x00, 0x00, 0x02, 0x82, 0x03, 0x05, 0x29, 0x0F, 0x00, 0x00, 0x03,
    0x68, 0x10, 0x00, 0x00,
];
const STINGER_BATTERY_CMD: [u8; 12] = [
    0xFF, 0x07, 0x00, 0xFD, 0x04, 0x0C, 0xF1, 0x02, 0x01, 0x04, 0xF0, 0x0C,
];

const STINGER_DISCHARGE_MV: [f64; 11] = [
    3517.4, 3650.8, 3699.8, 3738.1, 3763.3, 3784.7, 3838.1, 3905.2, 3954.2, 4042.3, 4120.5,
];
const STINGER_CHARGE_MV: [f64; 11] = [
    3400.0, 3830.9, 3870.7, 3916.2, 3929.9, 3945.6, 3967.4, 4000.0, 4049.7, 4090.0, 4130.0,
];

fn stinger_core_request(prefix: &[u8], feature_len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; feature_len];
    buf[..prefix.len()].copy_from_slice(prefix);
    buf
}

fn decode_stinger_connection(reply: &[u8]) -> Option<bool> {
    if reply.len() < 20
        || reply[0] != STINGER_REPORT_ID
        || matches!(&reply[1..3], [0x01, 0x00] | [0x12, 0x05])
        || reply[1..].iter().all(|&b| b == 0)
        || reply.starts_with(&STINGER_CONNECTION_CMD)
    {
        return None;
    }
    match reply[11] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn decode_stinger_battery(reply: &[u8], original: bool) -> Option<(u8, bool)> {
    // 170B 老固件没有 12 05 标记，仍须排除忙帧、查询回显和无效电压。
    if reply.len() < 13
        || reply[0] != STINGER_REPORT_ID
        || (!original && reply[1..3] != [0x12, 0x05])
        || reply[1..3] == [1, 0]
        || reply.starts_with(&STINGER_BATTERY_CMD)
        || reply.starts_with(&STINGER_CONNECTION_CMD)
    {
        return None;
    }
    let state = reply[9];
    if state == 6 {
        return Some((100, false));
    }
    let mv = u16::from_le_bytes([reply[11], reply[12]]);
    if !matches!(state, 3 | 5) || !(2500..=5000).contains(&mv) {
        return None;
    }
    let charging = state == 5;
    Some((stinger_percent(mv, charging), charging))
}

fn stinger_percent(mv: u16, charging: bool) -> u8 {
    let curve = if charging {
        &STINGER_CHARGE_MV
    } else {
        &STINGER_DISCHARGE_MV
    };
    let mv_f = f64::from(mv);
    if mv_f <= curve[0] {
        return 0;
    }
    for (tier, window) in curve.windows(2).enumerate() {
        let (low, high) = (window[0], window[1]);
        if mv_f <= high {
            return (10.0 * (tier as f64 + (mv_f - low) / (high - low))).clamp(0.0, 100.0) as u8;
        }
    }
    100
}

fn query_stinger_feature<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    feature_len: usize,
    command: &[u8],
    max_reads: usize,
    decode: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let req = stinger_core_request(command, feature_len);
    if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..max_reads {
        if !batch.sleep(Duration::from_millis(20)) {
            return None;
        }
        let reply = handle.get_feature(batch, STINGER_REPORT_ID, Duration::from_millis(200))?;
        if reply.len() == feature_len
            && let Some(val) = decode(&reply)
        {
            return Some(val);
        }
    }
    None
}

fn stinger_collection(receiver: &UsbReceiver) -> Option<&Collection> {
    let col = unique_collection(receiver, 0xFF00, 1)?;
    ((32..=128).contains(&col.feature_len)
        && byte_report_len(col, HidP_Feature, STINGER_REPORT_ID) == Some(col.feature_len))
    .then_some(col)
}

fn read_hyperx_stinger_core(receiver: &UsbReceiver, batch: &Batch) -> Option<(u8, bool)> {
    let col = stinger_collection(receiver)?;
    let original = receiver.pid == 0x170B;
    let max_reads = if original { 6 } else { 10 };
    let mut handle = col.open_read_write()?;
    if query_stinger_feature(
        &mut handle,
        batch,
        col.feature_len,
        &STINGER_CONNECTION_CMD,
        max_reads,
        decode_stinger_connection,
    ) != Some(true)
    {
        return None;
    }
    query_stinger_feature(
        &mut handle,
        batch,
        col.feature_len,
        &STINGER_BATTERY_CMD,
        max_reads,
        |reply| decode_stinger_battery(reply, original),
    )
}

// ---- 9. HyperX Cloud Flight Wireless (0951:16C4/1723/1749, 03F0:0E90) ------

const CLOUD_FLIGHT_REQ_LEN: usize = 20;
const CLOUD_FLIGHT_REPORT_ID: u8 = 0x21;
const CLOUD_FLIGHT_CHARGING_MV: u16 = 0x100B;

fn cloud_flight_request() -> [u8; CLOUD_FLIGHT_REQ_LEN] {
    report_with_prefix::<CLOUD_FLIGHT_REQ_LEN>(&[CLOUD_FLIGHT_REPORT_ID, 0xFF, 0x05])
}

fn estimate_cloud_flight_level(voltage: u16) -> u8 {
    let v = f64::from(voltage);
    let pct = if voltage <= 3648 {
        (0.00125 * v).round_ties_even()
    } else if voltage > 3975 {
        100.0
    } else {
        (0.000_000_025_475_05 * v.powi(4) - 0.000_390_029_9 * v.powi(3) + 2.238_321 * v.powi(2)
            - 5706.256 * v
            + 5_452_299.0)
            .round_ties_even()
    };
    pct.clamp(0.0, 100.0) as u8
}

fn parse_cloud_flight_reply(reply: &[u8]) -> Option<(Option<u8>, bool)> {
    if !matches!(reply.len(), 15 | 20) || !reply.starts_with(&[CLOUD_FLIGHT_REPORT_ID, 0xFF, 0x05])
    {
        return None;
    }
    let voltage = u16::from_be_bytes([reply[3], reply[4]]);
    if !(2500..=5000).contains(&voltage) {
        return None;
    }
    if voltage > CLOUD_FLIGHT_CHARGING_MV {
        return Some((None, true));
    }
    Some((Some(estimate_cloud_flight_level(voltage)), false))
}

fn read_hyperx_cloud_flight(receiver: &UsbReceiver, batch: &Batch) -> Option<(Option<u8>, bool)> {
    let col = pick_preferred_collection(&receiver.collections, None, |c| {
        c.usage == 0x0303 && matches!(c.usage_page, 0xFF53 | 0xFF90)
    })?;
    if (col.vid, col.pid) != (receiver.vid, receiver.pid)
        || !sole_pair(
            col,
            CLOUD_FLIGHT_REPORT_ID,
            CLOUD_FLIGHT_REPORT_ID,
            CLOUD_FLIGHT_REQ_LEN,
        )
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    let req = cloud_flight_request();
    if !handle.write(batch, &req, Duration::from_millis(500)) {
        return None;
    }
    let until = Instant::now() + Duration::from_secs(2);
    for _ in 0..32 {
        let reply = handle.read_raw(batch, until.checked_duration_since(Instant::now())?)?;
        if let Some(value) = parse_cloud_flight_reply(&reply) {
            return Some(value);
        }
    }
    None
}

// ---- 10. HyperX NGENUITY Universal Wireless (Pulsefire Haste 2: 03F0:0D97/0F98)

const NGENUITY_REPORT_LEN: usize = 64;
const NGENUITY_CMD_BATTERY: u8 = 0x50;
const NGENUITY_SUB_BATTERY: u8 = 0x02;
const NGENUITY_REPLY_BATTERY: u8 = 0x51;
const NGENUITY_CMD_LINK: u8 = 0x52;
const NGENUITY_SUB_LINK: u8 = 0x01;
const NGENUITY_REPLY_LINK: u8 = 0x53;

fn ngenuity_request(cmd: u8, sub: u8) -> [u8; NGENUITY_REPORT_LEN] {
    report_with_prefix::<NGENUITY_REPORT_LEN>(&[cmd, sub])
}

fn parse_ngenuity_link(report: &[u8]) -> Option<bool> {
    if report.len() < 3 || report[0] != NGENUITY_REPLY_LINK || report[1] != NGENUITY_SUB_LINK {
        return None;
    }
    Some(report[2] != 0)
}

fn parse_ngenuity_battery(report: &[u8]) -> Option<(u8, Option<bool>)> {
    if report.len() < 10
        || report[0] != NGENUITY_REPLY_BATTERY
        || report[1] != NGENUITY_SUB_BATTERY
        || report[2] > 100
    {
        return None;
    }
    let charging = match report[3] {
        0x00 => Some(false),
        0x01 | 0x02 => Some(true),
        _ => None,
    };
    Some((report[2], charging))
}

fn ask_ngenuity(
    handle: &mut HidHandle,
    batch: &Batch,
    cmd: u8,
    sub: u8,
    reply_id: u8,
) -> Option<Vec<u8>> {
    let req = ngenuity_request(cmd, sub);
    if !handle.write(batch, &req, Duration::from_millis(400)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(10)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(400);
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let step = remaining.min(Duration::from_millis(50));
        if let Some(reply) = handle.read_hidapi(batch, NGENUITY_REPORT_LEN, step)
            && reply.len() >= 2
            && reply[0] == reply_id
            && reply[1] == sub
        {
            return Some(reply);
        }
    }
}

fn read_hyperx_ngenuity(receiver: &UsbReceiver, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let mut vendor: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            c.usage_page == 0xFF00
                && c.input_len >= NGENUITY_REPORT_LEN
                && c.output_len >= NGENUITY_REPORT_LEN
                && c.supports_output(NGENUITY_CMD_BATTERY)
                && c.supports_input(NGENUITY_REPLY_BATTERY)
        })
        .collect();
    vendor.sort_by_key(|c| (c.interface != Some(2), c.usage != 0x0001));
    let col = *vendor.first()?;
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    if col.supports_output(NGENUITY_CMD_LINK)
        && col.supports_input(NGENUITY_REPLY_LINK)
        && let Some(link_reply) = ask_ngenuity(
            &mut handle,
            batch,
            NGENUITY_CMD_LINK,
            NGENUITY_SUB_LINK,
            NGENUITY_REPLY_LINK,
        )
        && parse_ngenuity_link(&link_reply) == Some(false)
    {
        return None;
    }
    let reply = ask_ngenuity(
        &mut handle,
        batch,
        NGENUITY_CMD_BATTERY,
        NGENUITY_SUB_BATTERY,
        NGENUITY_REPLY_BATTERY,
    )?;
    parse_ngenuity_battery(&reply)
}

// =============================================================================
// SteelSeries Protocol Family (0x1038)
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum B0Variant {
    Nova7,
    Nova7Discrete,
    Nova5,
    Arctis7Plus,
    GameBuds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseVariant {
    Rival3,
    Rival650,
    RivalPro,
    Aerox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassicVariant {
    Arctis1,
    Arctis7_2018,
    Arctis7,
    Arctis9,
    ArctisProWireless,
    NovaProWireless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SteelSeriesProto {
    B0Headset(B0Variant),
    NovaElite,
    Mouse(MouseVariant),
    Classic(ClassicVariant),
}

fn steelseries_model(pid: u16) -> Option<(SteelSeriesProto, &'static str, Kind)> {
    use B0Variant::{Arctis7Plus, GameBuds, Nova5, Nova7, Nova7Discrete};
    use ClassicVariant::{
        Arctis1, Arctis7, Arctis7_2018, Arctis9, ArctisProWireless, NovaProWireless,
    };
    use MouseVariant::{Aerox, Rival3, Rival650, RivalPro};
    use SteelSeriesProto::{B0Headset, Classic, Mouse, NovaElite};

    match pid {
        // ---- Arctis Nova 7 / 7x / 7X / 7P continuous percentage (0..100%) ----
        0x22A1 => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7",
            Kind::Headphones,
        )),
        0x227E => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7 Gen 2",
            Kind::Headphones,
        )),
        0x2258 | 0x229E | 0x22AD => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7x",
            Kind::Headphones,
        )),
        0x22A5 => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7X",
            Kind::Headphones,
        )),
        0x22A9 => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7 Diablo IV",
            Kind::Headphones,
        )),
        0x22AB => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7 WoW Edition",
            Kind::Headphones,
        )),
        0x22A7 | 0x2298 => Some((
            B0Headset(Nova7),
            "SteelSeries Arctis Nova 7P",
            Kind::Headphones,
        )),

        // ---- Arctis Nova 7 discrete 0..4 step firmware (approximate = true) ----
        0x2202 => Some((
            B0Headset(Nova7Discrete),
            "SteelSeries Arctis Nova 7",
            Kind::Headphones,
        )),
        0x2206 => Some((
            B0Headset(Nova7Discrete),
            "SteelSeries Arctis Nova 7x",
            Kind::Headphones,
        )),
        0x22A4 => Some((
            B0Headset(Nova7Discrete),
            "SteelSeries Arctis Nova 7X",
            Kind::Headphones,
        )),
        0x223A => Some((
            B0Headset(Nova7Discrete),
            "SteelSeries Arctis Nova 7 Diablo IV",
            Kind::Headphones,
        )),
        0x227A => Some((
            B0Headset(Nova7Discrete),
            "SteelSeries Arctis Nova 7 WoW Edition",
            Kind::Headphones,
        )),
        0x220A => Some((
            B0Headset(Nova7Discrete),
            "SteelSeries Arctis Nova 7P",
            Kind::Headphones,
        )),

        // ---- Arctis Nova 5 / Nova 3P / Nova 3X Wireless (0..100%) ----
        0x2232 => Some((
            B0Headset(Nova5),
            "SteelSeries Arctis Nova 5",
            Kind::Headphones,
        )),
        0x2253 => Some((
            B0Headset(Nova5),
            "SteelSeries Arctis Nova 5X",
            Kind::Headphones,
        )),
        0x2269 => Some((
            B0Headset(Nova5),
            "SteelSeries Arctis Nova 3P Wireless",
            Kind::Headphones,
        )),
        0x226D => Some((
            B0Headset(Nova5),
            "SteelSeries Arctis Nova 3X Wireless",
            Kind::Headphones,
        )),

        // ---- Arctis 7+ discrete 0..4 step family (approximate = true) ----
        0x220E => Some((
            B0Headset(Arctis7Plus),
            "SteelSeries Arctis 7+",
            Kind::Headphones,
        )),
        0x2212 => Some((
            B0Headset(Arctis7Plus),
            "SteelSeries Arctis 7+ PS5",
            Kind::Headphones,
        )),
        0x2216 => Some((
            B0Headset(Arctis7Plus),
            "SteelSeries Arctis 7+ Xbox",
            Kind::Headphones,
        )),
        0x2236 => Some((
            B0Headset(Arctis7Plus),
            "SteelSeries Arctis 7+ Destiny",
            Kind::Headphones,
        )),

        // ---- Arctis GameBuds / GameBuds X ----
        0x230A => Some((
            B0Headset(GameBuds),
            "SteelSeries Arctis GameBuds",
            Kind::Headphones,
        )),
        0x2317 => Some((
            B0Headset(GameBuds),
            "SteelSeries Arctis GameBuds X",
            Kind::Headphones,
        )),

        // ---- Arctis Nova Elite Base Station ----
        0x2244 => Some((NovaElite, "SteelSeries Arctis Nova Elite", Kind::Headphones)),

        // ---- Wireless Mice ----
        0x1726 | 0x172B => Some((
            Mouse(Rival650),
            "SteelSeries Rival 650 Wireless",
            Kind::Mouse,
        )),
        0x1880 => Some((
            Mouse(RivalPro),
            "SteelSeries Sensei Pro / Rival Pro",
            Kind::Mouse,
        )),
        0x1830 => Some((Mouse(Rival3), "SteelSeries Rival 3 Wireless", Kind::Mouse)),
        0x1872 => Some((
            Mouse(Rival3),
            "SteelSeries Rival 3 Wireless Gen 2",
            Kind::Mouse,
        )),
        0x1838 => Some((Mouse(Aerox), "SteelSeries Aerox 3 Wireless", Kind::Mouse)),
        0x1878 => Some((
            Mouse(Aerox),
            "SteelSeries Aerox 3 Wireless CS2 Dragon Lore",
            Kind::Mouse,
        )),
        0x1852 => Some((Mouse(Aerox), "SteelSeries Aerox 5 Wireless", Kind::Mouse)),
        0x185C => Some((
            Mouse(Aerox),
            "SteelSeries Aerox 5 Wireless Destiny 2 Edition",
            Kind::Mouse,
        )),
        0x1860 => Some((
            Mouse(Aerox),
            "SteelSeries Aerox 5 Wireless Diablo IV Edition",
            Kind::Mouse,
        )),
        0x1858 => Some((Mouse(Aerox), "SteelSeries Aerox 9 Wireless", Kind::Mouse)),
        0x1874 => Some((
            Mouse(Aerox),
            "SteelSeries Aerox 9 Wireless WOW Edition",
            Kind::Mouse,
        )),

        // ---- Classic Arctis & Nova Pro Wireless Base Stations ----
        0x12B3 => Some((
            Classic(Arctis1),
            "SteelSeries Arctis 1 Wireless",
            Kind::Headphones,
        )),
        0x12B6 => Some((
            Classic(Arctis1),
            "SteelSeries Arctis 1 Wireless Xbox",
            Kind::Headphones,
        )),
        0x12D7 => Some((Classic(Arctis1), "SteelSeries Arctis 7X", Kind::Headphones)),
        0x12D5 => Some((Classic(Arctis1), "SteelSeries Arctis 7P", Kind::Headphones)),
        0x12AD => Some((
            Classic(Arctis7_2018),
            "SteelSeries Arctis 7",
            Kind::Headphones,
        )),
        0x1260 => Some((Classic(Arctis7), "SteelSeries Arctis 7", Kind::Headphones)),
        0x1252 => Some((
            Classic(Arctis7),
            "SteelSeries Arctis Pro Wireless 2019",
            Kind::Headphones,
        )),
        0x12C2 => Some((Classic(Arctis9), "SteelSeries Arctis 9", Kind::Headphones)),
        0x1290 => Some((
            Classic(ArctisProWireless),
            "SteelSeries Arctis Pro Wireless",
            Kind::Headphones,
        )),
        0x12E0 => Some((
            Classic(NovaProWireless),
            "SteelSeries Arctis Nova Pro Wireless",
            Kind::Headphones,
        )),
        0x12E5 => Some((
            Classic(NovaProWireless),
            "SteelSeries Arctis Nova Pro Wireless X",
            Kind::Headphones,
        )),
        _ => None,
    }
}

fn query_steelseries(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let (proto, name, kind) = steelseries_model(receiver.pid)?;
    let (battery, charging, approximate, parts) = match proto {
        SteelSeriesProto::B0Headset(variant) => read_steelseries_b0(receiver, batch, variant)?,
        SteelSeriesProto::NovaElite => {
            let (lvl, chg) = read_steelseries_nova_elite(receiver, activity, batch)?;
            (lvl, chg, false, None)
        }
        SteelSeriesProto::Mouse(variant) => {
            let (lvl, chg) = read_steelseries_mouse(receiver, batch, variant)?;
            (lvl, chg, false, None)
        }
        SteelSeriesProto::Classic(variant) => {
            let (lvl, chg, approx) = read_steelseries_classic(receiver, activity, batch, variant)?;
            (lvl, chg, approx, None)
        }
    };
    Some(vec![build_reading(
        receiver,
        name,
        kind,
        Some(battery),
        charging,
        approximate,
        parts,
    )])
}

// ---- 11. SteelSeries 0xB0 Headset Family ------------------------------------

const SS_VENDOR_USAGE_PAGE: u16 = 0xFFC0;
const SS_CMD_B0: u8 = 0xB0;

fn parse_ss_nova7(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let &[SS_CMD_B0, 0x03, level, state, ..] = strip_zero_report_id(report) else {
        return None;
    };
    let charging = match state {
        0x01 | 0x02 => true,
        0x03 => false,
        _ => return None,
    };
    (level <= 100).then_some((level, Some(charging)))
}

fn parse_ss_nova7_discrete(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let (steps, charging) = parse_ss_nova7(report)?;
    (steps <= 4).then(|| (steps * 25, charging))
}

fn parse_ss_nova5(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = strip_zero_report_id(report);
    if payload.len() < 5
        || payload[0] != SS_CMD_B0
        || payload[1] == 0x02
        || payload[3] > 100
        || payload[1..].iter().all(|&b| b == 0)
    {
        return None;
    }
    Some((payload[3], Some(payload[4] == 0x01)))
}

fn parse_ss_arctis7_plus(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = strip_zero_report_id(report);
    if payload.len() < 4
        || payload[0] != SS_CMD_B0
        || payload[1] == 0x01
        || payload[2] > 4
        || payload[1..].iter().all(|&b| b == 0)
    {
        return None;
    }
    Some((payload[2] * 25, Some(payload[3] == 0x01)))
}

fn parse_ss_gamebuds(report: &[u8]) -> Option<(u8, Option<bool>, DeviceParts)> {
    let payload = strip_zero_report_id(report);
    if payload.len() < 7 || payload[0] != SS_CMD_B0 {
        return None;
    }
    let left = if payload[3] == 0x03 {
        if payload[5] > 100 {
            return None;
        }
        Some(PartBattery {
            battery: payload[5],
            charging: Some(false),
        })
    } else {
        None
    };
    let right = if payload[4] == 0x03 {
        if payload[6] > 100 {
            return None;
        }
        Some(PartBattery {
            battery: payload[6],
            charging: Some(false),
        })
    } else {
        None
    };
    let level = match (left, right) {
        (Some(l), Some(r)) => l.battery.min(r.battery),
        (Some(l), None) => l.battery,
        (None, Some(r)) => r.battery,
        (None, None) => return None,
    };
    Some((
        level,
        Some(false),
        DeviceParts {
            left,
            right,
            case: None,
        },
    ))
}

fn pick_ss_ffc0_collection(
    collections: &[Collection],
    min_input_len: usize,
    min_output_len: usize,
) -> Option<&Collection> {
    let matched: Vec<&Collection> = collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (SS_VENDOR_USAGE_PAGE, 0x0001)
                && c.input_len >= min_input_len
                && c.output_len >= min_output_len
                && c.supports_output(0)
                && (c.supports_input(0) || c.supports_input(SS_CMD_B0))
        })
        .collect();
    let on_iface3: Vec<&Collection> = matched
        .iter()
        .copied()
        .filter(|c| c.interface == Some(3))
        .collect();
    if !on_iface3.is_empty() {
        return match on_iface3.as_slice() {
            [only] => Some(*only),
            _ => None,
        };
    }
    match matched.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

fn read_steelseries_b0(
    receiver: &UsbReceiver,
    batch: &Batch,
    variant: B0Variant,
) -> Option<(u8, Option<bool>, bool, Option<DeviceParts>)> {
    let min_reply = match variant {
        B0Variant::Nova7 | B0Variant::Nova7Discrete | B0Variant::Arctis7Plus => 4,
        B0Variant::Nova5 => 5,
        B0Variant::GameBuds => 7,
    };
    let col = if receiver.pid == 0x22AB {
        ss_unnumbered(receiver, Some(3))?
    } else {
        pick_ss_ffc0_collection(&receiver.collections, min_reply, 2)?
    };
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    if !handle.write(batch, &[0x00, SS_CMD_B0], Duration::from_millis(500)) {
        return None;
    }

    let deadline = Instant::now() + Duration::from_millis(800);
    let mut raw_reply = None;
    let mut first_other = None;
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        batch.remaining()?;
        let step = rem.min(Duration::from_millis(120));
        let Some(report) = handle.read_raw(batch, step) else {
            continue;
        };
        if strip_zero_report_id(&report).first() == Some(&SS_CMD_B0) {
            raw_reply = Some(report);
            break;
        }
        if first_other.is_none() {
            first_other = Some(report);
        }
    }
    let reply = raw_reply.or(first_other)?;

    match variant {
        B0Variant::Nova7 => {
            let (lvl, chg) = parse_ss_nova7(&reply)?;
            Some((lvl, chg, false, None))
        }
        B0Variant::Nova7Discrete => {
            let (lvl, chg) = parse_ss_nova7_discrete(&reply)?;
            Some((lvl, chg, true, None))
        }
        B0Variant::Nova5 => {
            let (lvl, chg) = parse_ss_nova5(&reply)?;
            Some((lvl, chg, false, None))
        }
        B0Variant::Arctis7Plus => {
            let (lvl, chg) = parse_ss_arctis7_plus(&reply)?;
            Some((lvl, chg, true, None))
        }
        B0Variant::GameBuds => {
            let (lvl, chg, parts) = parse_ss_gamebuds(&reply)?;
            Some((lvl, chg, false, Some(parts)))
        }
    }
}

// ---- 12. SteelSeries Arctis Nova Elite Base Station (1038:2244) -------------

const NOVA_ELITE_REQ_ID: u8 = 0x01;
const NOVA_ELITE_FRAME_ID: u8 = 0x07;
const NOVA_ELITE_BATTERY_SUB: u8 = 0xB7;
const NOVA_ELITE_POWER_SUB: u8 = 0xB5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NovaEliteDirect {
    Online(u8, Option<bool>),
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NovaEliteFrame {
    Battery(u8, Option<bool>),
    Power(u8),
}

fn parse_nova_elite_direct(report: &[u8]) -> Option<NovaEliteDirect> {
    if report.len() < 16 || !report.starts_with(&[NOVA_ELITE_REQ_ID, SS_CMD_B0]) {
        return None;
    }
    let level = report[6];
    let power = report[14];
    // Switched-off headset returns power state 0x04 and level 0; 0x01 is offline.
    // Only powered/connected states (0x02 cable charging, 0x08 wireless online) carry a live reading.
    if !matches!(power, 0x02 | 0x08) {
        return Some(NovaEliteDirect::Offline);
    }
    if level > 100 {
        return None;
    }
    let charging = match report[15] {
        0x02 => Some(true),
        0x08 => Some(false),
        _ => None,
    };
    Some(NovaEliteDirect::Online(level, charging))
}

#[cfg(test)]
fn parse_nova_elite(report: &[u8]) -> Option<(u8, Option<bool>)> {
    match parse_nova_elite_direct(report)? {
        NovaEliteDirect::Online(level, charging) => Some((level, charging)),
        NovaEliteDirect::Offline => None,
    }
}

fn parse_nova_elite_frame(report: &[u8]) -> Option<NovaEliteFrame> {
    if report.len() < 5 || report[0] != NOVA_ELITE_FRAME_ID {
        return None;
    }
    match report[1] {
        NOVA_ELITE_BATTERY_SUB if report[2] <= 100 => {
            let charging = match report[4] {
                0x02 => Some(true),
                0x08 => Some(false),
                _ => None,
            };
            Some(NovaEliteFrame::Battery(report[2], charging))
        }
        NOVA_ELITE_POWER_SUB => Some(NovaEliteFrame::Power(report[4])),
        _ => None,
    }
}

fn merge_nova_elite_frames(battery: (u8, Option<bool>), power: u8) -> Option<(u8, Option<bool>)> {
    if !matches!(power, 0x02 | 0x08) {
        return None;
    }
    let (lvl, chg) = battery;
    let merged_chg = if power == 0x02 { Some(true) } else { chg };
    Some((lvl, merged_chg))
}

fn read_steelseries_nova_elite(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<(u8, Option<bool>)> {
    let mut iface3: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| c.interface == Some(3))
        .collect();
    iface3.sort_by_key(|c| {
        (
            c.usage_page != SS_VENDOR_USAGE_PAGE,
            c.usage_page < 0xFF00,
            c.usage_page,
        )
    });
    if iface3.is_empty() {
        return None;
    }

    let mut channels: Vec<OpenChannel> = Vec::new();
    for col in iface3 {
        let writes = col.usage_page >= 0xFF00
            && col.output_len >= 2
            && col.supports_output(NOVA_ELITE_REQ_ID);
        let reads = (col.input_len >= 16 && col.supports_input(NOVA_ELITE_REQ_ID))
            || (col.input_len >= 5 && col.supports_input(NOVA_ELITE_FRAME_ID));
        if !writes && !reads {
            continue;
        }
        let handle = if writes {
            col.open_read_write()
        } else {
            col.open_read_only()
        };
        let Some(handle) = handle else {
            continue;
        };
        let _ = handle.flush_queue();
        channels.push(OpenChannel {
            path: col.path.clone(),
            writes,
            reads,
            handle,
        });
    }
    if channels.is_empty() || !channels.iter().any(|ch| ch.reads) {
        return None;
    }

    let state_key = format!("{}#nova_elite_writer", receiver.instance);
    let mut cached = activity
        .state_mut::<CachedWriterPath>(&state_key)
        .path
        .clone();
    let request = [NOVA_ELITE_REQ_ID, SS_CMD_B0];
    let mut sent = false;
    if let Some(path) = cached.as_deref()
        && let Some(ch) = channels.iter_mut().find(|ch| ch.writes && ch.path == path)
    {
        if ch.handle.write(batch, &request, Duration::from_millis(400)) {
            sent = true;
        } else {
            cached = None;
        }
    }
    if !sent {
        for ch in channels.iter_mut() {
            if ch.writes && ch.handle.write(batch, &request, Duration::from_millis(400)) {
                cached = Some(ch.path.clone());
                break;
            }
        }
    }
    activity.state_mut::<CachedWriterPath>(&state_key).path = cached;

    let reader_count = channels.iter().filter(|ch| ch.reads).count();
    let deadline = Instant::now() + Duration::from_millis(800);
    let mut frame_battery: Option<(u8, Option<bool>)> = None;
    let mut frame_power: Option<u8> = None;

    while Instant::now() < deadline {
        batch.remaining()?;
        let mut got_any = false;
        for ch in channels.iter_mut() {
            if !ch.reads {
                continue;
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let wait = if reader_count == 1 {
                rem
            } else {
                rem.min(Duration::from_millis(25))
            };
            match ch.handle.read_hidapi(batch, 64, wait) {
                Some(report) => {
                    got_any = true;
                    if let Some(direct) = parse_nova_elite_direct(&report) {
                        return match direct {
                            NovaEliteDirect::Online(lvl, chg) => Some((lvl, chg)),
                            NovaEliteDirect::Offline => None,
                        };
                    }
                    if let Some(frame) = parse_nova_elite_frame(&report) {
                        match frame {
                            NovaEliteFrame::Battery(lvl, chg) => frame_battery = Some((lvl, chg)),
                            NovaEliteFrame::Power(pwr) => {
                                if !matches!(pwr, 0x02 | 0x08) {
                                    return None;
                                }
                                frame_power = Some(pwr);
                            }
                        }
                        if let (Some(bat), Some(pwr)) = (frame_battery, frame_power) {
                            return merge_nova_elite_frames(bat, pwr);
                        }
                    }
                }
                None if reader_count == 1 => break,
                None => {}
            }
        }
        if !got_any && reader_count > 1 && !batch.sleep(Duration::from_millis(5)) {
            return None;
        }
    }
    None
}

// ---- 13. SteelSeries Wireless Mice ------------------------------------------

fn ss_unnumbered(receiver: &UsbReceiver, interface: Option<u8>) -> Option<&Collection> {
    let col = unique_collection(receiver, SS_VENDOR_USAGE_PAGE, 1)?;
    (interface.is_none_or(|i| col.interface == Some(i))
        && (col.input_len, col.output_len) == (65, 65)
        && col.supports_pair(0, 0))
    .then_some(col)
}

fn parse_rival_pro(raw: &[u8]) -> Option<(u8, Option<bool>)> {
    // 基站只在第二字节为 0 时报告鼠标电量；后面的备用电池字段不能替代休眠鼠标。
    match strip_zero_report_id(raw) {
        &[0x92, 0, percent @ 1..=100, ..] => Some((percent, None)),
        _ => None,
    }
}

const SS_MOUSE_RIVAL_REQ: [u8; 3] = [0x00, 0xAA, 0x01];
const SS_MOUSE_RIVAL_ECHO: u8 = 0xAA;
const SS_MOUSE_AEROX_REQ: [u8; 2] = [0x00, 0xD2];
const SS_MOUSE_AEROX_ECHO: u8 = 0xD2;
const SS_AEROX_STEPS: u8 = 21;
const SS_AEROX_CHARGING_BIT: u8 = 0x80;

fn parse_ss_rival3(report: &[u8]) -> Option<(u8, Option<bool>)> {
    if report.is_empty() {
        return None;
    }
    let s = if report.len() > 1 && report[0] == 0x00 {
        &report[1..]
    } else {
        report
    };
    if s.len() >= 4 && s[0] == SS_MOUSE_RIVAL_ECHO {
        let level = s[1];
        return (1..=100)
            .contains(&level)
            .then_some((level, Some(s[3] != 0)));
    }
    if s.len() >= 3 {
        let (level, chg) = (s[0], s[2]);
        if (1..=100).contains(&level) && matches!(chg, 0 | 1) {
            return Some((level, Some(chg == 1)));
        }
    }
    None
}

fn parse_ss_aerox3(report: &[u8]) -> Option<(u8, Option<bool>)> {
    if report.is_empty() {
        return None;
    }
    let s = if report.len() > 1 && report[0] == 0x00 {
        &report[1..]
    } else {
        report
    };
    if s.len() < 2 || s[0] != SS_MOUSE_AEROX_ECHO {
        return None;
    }
    let b = s[1];
    let v = b & !SS_AEROX_CHARGING_BIT;
    if !(1..=100).contains(&v) {
        return None;
    }
    let level = if v > SS_AEROX_STEPS { v } else { (v - 1) * 5 };
    Some((level, Some((b & SS_AEROX_CHARGING_BIT) != 0)))
}

type MouseParser = fn(&[u8]) -> Option<(u8, Option<bool>)>;

fn read_steelseries_mouse(
    receiver: &UsbReceiver,
    batch: &Batch,
    variant: MouseVariant,
) -> Option<(u8, Option<bool>)> {
    if matches!(variant, MouseVariant::Rival650 | MouseVariant::RivalPro) {
        let pro = variant == MouseVariant::RivalPro;
        let interface = if pro {
            Some(2)
        } else {
            (receiver.pid == 0x1726).then_some(0)
        };
        let col = ss_unnumbered(receiver, interface)?;
        let mut handle = col.open_read_write()?;
        let request: &[u8] = if pro { &[0, 0x92] } else { &SS_MOUSE_RIVAL_REQ };
        return handle.write_read_until(batch, request, Duration::from_millis(600), |raw| {
            if raw.len() != 65
                || raw[0] != 0
                || (raw.starts_with(request) && raw[request.len()..].iter().all(|&b| b == 0))
            {
                return None;
            }
            if pro {
                parse_rival_pro(raw)
            } else {
                parse_ss_rival3(raw)
            }
        });
    }
    let (request, echo, min_in, parse): (&[u8], u8, usize, MouseParser) = match variant {
        MouseVariant::Rival3 => (&SS_MOUSE_RIVAL_REQ, SS_MOUSE_RIVAL_ECHO, 3, parse_ss_rival3),
        MouseVariant::Aerox => (&SS_MOUSE_AEROX_REQ, SS_MOUSE_AEROX_ECHO, 2, parse_ss_aerox3),
        MouseVariant::Rival650 | MouseVariant::RivalPro => unreachable!(),
    };
    let candidates: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (SS_VENDOR_USAGE_PAGE, 0x0001)
                && c.output_len >= request.len()
                && c.input_len >= min_in
                && c.supports_output(0)
        })
        .collect();
    let col = candidates
        .iter()
        .copied()
        .find(|c| c.interface == Some(3))
        .or_else(|| candidates.first().copied())?;

    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    for _ in 0..3 {
        if !handle.write(batch, request, Duration::from_millis(300)) {
            continue;
        }
        for _ in 0..6 {
            let Some(reply) = handle.read_hidapi(batch, 64, Duration::from_millis(100)) else {
                continue;
            };
            if reply.is_empty() {
                continue;
            }
            let has_echo =
                reply[0] == echo || (reply[0] == 0x00 && reply.len() > 1 && reply[1] == echo);
            if has_echo {
                return parse(&reply);
            }
            if let Some(parsed) = parse(&reply) {
                return Some(parsed);
            }
            break;
        }
    }
    None
}

// ---- 14. SteelSeries Classic Headsets & Nova Pro Wireless Base Stations -----

fn parse_ss_arctis1(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    if reply.len() < 4 || reply[0] != 0x06 || reply[1] != 0x12 || reply[2] == 0x01 || reply[3] > 100
    {
        return None;
    }
    Some((reply[3], None))
}

fn parse_ss_arctis7_link(reply: &[u8]) -> Option<bool> {
    if reply.len() < 3 || reply[0] != 0x06 || reply[1] != 0x14 {
        return None;
    }
    Some(reply[2] == 0x03)
}

fn parse_ss_arctis7_2018_level(reply: &[u8]) -> Option<u8> {
    if reply.len() < 3 || reply[0] != 0x06 || reply[1] != 0x18 {
        return None;
    }
    (reply[2] <= 100).then_some(reply[2])
}

fn parse_ss_arctis7_level(reply: &[u8]) -> Option<u8> {
    if reply.len() < 3 || reply[0] != 0x06 || reply[1] != 0x18 || reply[2] == 0 || reply[2] > 100 {
        return None;
    }
    Some(reply[2])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassicReply {
    Online(u8, Option<bool>),
    Offline,
}

fn parse_ss_arctis9(reply: &[u8]) -> Option<ClassicReply> {
    let s = strip_zero_report_id(reply);
    if s.len() < 5 || !matches!(s[0], 0xAA | 0x55) {
        return None;
    }
    if s[0] != 0xAA || s[1] != 0x01 {
        return Some(ClassicReply::Offline); // Headset switched off (e.g. 0x55 no-status frame).
    }
    // 超出原始量程的占位值不能被截成空电或满电。
    if !(0x64..=0x9A).contains(&s[3]) {
        return None;
    }
    let raw = u16::from(s[3]);
    let level = ((raw - 0x64) * 100 / (0x9A - 0x64)) as u8;
    Some(ClassicReply::Online(level, Some(s[4] == 0x01)))
}

fn parse_ss_pro_wireless_state(reply: &[u8]) -> Option<bool> {
    let s = strip_zero_report_id(reply);
    match s.first().copied()? {
        0x04 => Some(true),
        0x02 => Some(false),
        _ => None,
    }
}

fn parse_ss_pro_wireless_level(reply: &[u8]) -> Option<u8> {
    let s = strip_zero_report_id(reply);
    let steps = *s.first()?;
    (steps <= 4).then(|| steps * 25)
}

fn parse_ss_nova_pro(reply: &[u8]) -> Option<ClassicReply> {
    if reply.len() < 16 || !matches!(reply[15], 0x01 | 0x02 | 0x08) {
        return None;
    }
    if reply[15] == 0x01 || reply[6] > 8 {
        return Some(ClassicReply::Offline);
    }
    let level = (u16::from(reply[6]) * 100 / 8) as u8;
    Some(ClassicReply::Online(level, Some(reply[15] == 0x02)))
}

fn ask_ss_classic(
    handle: &mut HidHandle,
    batch: &Batch,
    request: &[u8],
    mut accept: impl FnMut(&[u8]) -> bool,
) -> Option<Vec<u8>> {
    if !handle.write(batch, request, Duration::from_millis(400)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(800);
    loop {
        batch.remaining()?;
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let step = remaining.min(Duration::from_millis(100));
        if let Some(reply) = handle.read_hidapi(batch, 64, step)
            && !reply.is_empty()
            && accept(&reply)
        {
            return Some(reply);
        }
    }
}

/// Execute a classic SteelSeries exchange on one open collection handle.
/// Returns `(answered, Option<(level, charging, approximate)>)`, where `answered == true`
/// means the collection sent a recognized status/battery reply (even if the headset is off).
fn run_ss_classic_on_handle(
    handle: &mut HidHandle,
    batch: &Batch,
    variant: ClassicVariant,
    pro_zero_report_id: bool,
) -> (bool, Option<(u8, Option<bool>, bool)>) {
    let _ = handle.flush_queue();
    match variant {
        ClassicVariant::Arctis1 => {
            let Some(r) = ask_ss_classic(handle, batch, &[0x06, 0x12], |r| {
                r.len() >= 4 && r[0] == 0x06 && r[1] == 0x12
            }) else {
                return (false, None);
            };
            (
                true,
                parse_ss_arctis1(&r).map(|(lvl, chg)| (lvl, chg, false)),
            )
        }
        ClassicVariant::Arctis7_2018 => {
            let Some(link_r) = ask_ss_classic(handle, batch, &[0x06, 0x14], |r| {
                r.len() >= 4 && r[0] == 0x06 && r[1] == 0x14
            }) else {
                return (false, None);
            };
            if parse_ss_arctis7_link(&link_r) != Some(true) {
                return (true, None);
            }
            let Some(lvl_r) = ask_ss_classic(handle, batch, &[0x06, 0x18], |r| {
                r.len() >= 4 && r[0] == 0x06 && r[1] == 0x18
            }) else {
                return (true, None);
            };
            (
                true,
                parse_ss_arctis7_2018_level(&lvl_r).map(|lvl| (lvl, None, false)),
            )
        }
        ClassicVariant::Arctis7 => {
            let Some(r) = ask_ss_classic(handle, batch, &[0x06, 0x18], |r| {
                r.len() >= 4 && r[0] == 0x06 && r[1] == 0x18
            }) else {
                return (false, None);
            };
            (
                true,
                parse_ss_arctis7_level(&r).map(|lvl| (lvl, None, false)),
            )
        }
        ClassicVariant::Arctis9 => {
            let Some(r) = ask_ss_classic(handle, batch, &[0x00, 0x20], |r| {
                parse_ss_arctis9(r).is_some()
            }) else {
                return (false, None);
            };
            let reading = match parse_ss_arctis9(&r) {
                Some(ClassicReply::Online(lvl, chg)) => Some((lvl, chg, false)),
                _ => None,
            };
            (true, reading)
        }
        ClassicVariant::ArctisProWireless => {
            let state_req: &[u8] = if pro_zero_report_id {
                &[0x00, 0x41, 0xAA]
            } else {
                &[0x41, 0xAA]
            };
            let level_req: &[u8] = if pro_zero_report_id {
                &[0x00, 0x40, 0xAA]
            } else {
                &[0x40, 0xAA]
            };
            let Some(st_r) = ask_ss_classic(handle, batch, state_req, |r| {
                parse_ss_pro_wireless_state(r).is_some()
            }) else {
                return (false, None);
            };
            if parse_ss_pro_wireless_state(&st_r) != Some(true) {
                return (true, None);
            }
            let Some(lvl_r) = ask_ss_classic(handle, batch, level_req, |r| {
                parse_ss_pro_wireless_level(r).is_some()
            }) else {
                return (true, None);
            };
            (
                true,
                parse_ss_pro_wireless_level(&lvl_r).map(|lvl| (lvl, None, true)),
            )
        }
        ClassicVariant::NovaProWireless => {
            let Some(r) = ask_ss_classic(handle, batch, &[0x06, 0xB0], |r| {
                parse_ss_nova_pro(r).is_some()
            }) else {
                return (false, None);
            };
            let reading = match parse_ss_nova_pro(&r) {
                Some(ClassicReply::Online(lvl, chg)) => Some((lvl, chg, true)),
                _ => None,
            };
            (true, reading)
        }
    }
}

fn classic_collection_matches(col: &Collection, variant: ClassicVariant) -> bool {
    if col.output_len < 2 || col.input_len < 2 {
        return false;
    }
    match variant {
        ClassicVariant::Arctis1 => {
            col.interface == Some(3)
                && col.usage_page == 0xFF43
                && col.input_len >= 4
                && col.supports_output(0x06)
        }
        ClassicVariant::Arctis7_2018 | ClassicVariant::Arctis7 => {
            col.interface == Some(5)
                && col.usage_page >= 0xFF00
                && col.input_len >= 4
                && col.supports_output(0x06)
        }
        ClassicVariant::Arctis9 => {
            matches!(col.interface, Some(0) | None)
                && col.usage_page >= 0xFF00
                && col.input_len >= 5
                && col.supports_output(0x00)
        }
        ClassicVariant::ArctisProWireless => {
            matches!(col.interface, Some(0) | None)
                && col.usage_page >= 0xFF00
                && ((col.supports_output(0x41) && col.supports_output(0x40))
                    || (col.output_len >= 3 && col.supports_output(0x00)))
        }
        ClassicVariant::NovaProWireless => {
            matches!(col.interface, Some(3 | 4))
                && col.usage_page >= 0xFF00
                && col.input_len >= 16
                && col.supports_output(0x06)
        }
    }
}

fn read_steelseries_classic(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
    variant: ClassicVariant,
) -> Option<(u8, Option<bool>, bool)> {
    let candidates: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| classic_collection_matches(c, variant))
        .collect();
    if candidates.is_empty() {
        return None;
    }

    let state_key = format!("{}#ss_classic", receiver.instance);
    let cached_path = activity
        .state_mut::<CachedWriterPath>(&state_key)
        .path
        .clone();

    let ordered: Vec<&Collection> = if let Some(ref cached) = cached_path
        && let Some(&hit) = candidates.iter().find(|c| &c.path == cached)
    {
        vec![hit]
    } else {
        candidates
    };

    for col in ordered {
        batch.remaining()?;
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let (mut answered, mut result) = if variant == ClassicVariant::ArctisProWireless {
            if col.supports_output(0x41) && col.supports_output(0x40) {
                run_ss_classic_on_handle(&mut handle, batch, variant, false)
            } else {
                (false, None)
            }
        } else {
            run_ss_classic_on_handle(&mut handle, batch, variant, false)
        };

        if variant == ClassicVariant::ArctisProWireless
            && !answered
            && col.output_len >= 3
            && col.supports_output(0x00)
        {
            (answered, result) = run_ss_classic_on_handle(&mut handle, batch, variant, true);
        }

        if answered {
            activity.state_mut::<CachedWriterPath>(&state_key).path = Some(col.path.clone());
            return result;
        }
    }
    None
}

// =============================================================================
// Unit Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_audio_vids() {
        assert!(supports_vid(0x03F0));
        assert!(supports_vid(0x0951));
        assert!(supports_vid(0x1038));
        for vid in [
            0x054C, 0x0ECB, 0x260D, 0x2D99, 0x3206, 0x3329, 0x35BB, 0x35D8, 0x3654, 0x38B1, 0x39A5,
        ] {
            assert!(supports_vid(vid));
        }
        assert!(!supports_vid(0x0000));
        assert!(!supports_vid(0x046D));
        assert!(supports_vid(0x1532));
        assert!(!supports_vid(0x0B05));
    }

    #[test]
    fn per_id_lengths_reject_split_alias_bits_and_unexplained_padding() {
        let mut battery = HIDP_VALUE_CAPS {
            ReportID: 11,
            BitSize: 8,
            ReportCount: 11,
            ..Default::default()
        };
        let other = HIDP_VALUE_CAPS {
            ReportID: 6,
            ReportCount: 61,
            ..battery
        };
        let lengths = value_lengths(&[battery, other], 62).unwrap();
        assert_eq!(lengths[&11], 12);
        assert_eq!(lengths[&6], 62);
        assert!(value_lengths(&[battery], 62).is_none());
        assert!(value_lengths(&[battery, battery], 12).is_none());
        let zero = HIDP_VALUE_CAPS {
            ReportID: 0,
            ..battery
        };
        assert_eq!(value_lengths(&[zero], 12).unwrap()[&0], 12);
        assert!(value_lengths(&[zero, other], 62).is_none());
        battery.IsAlias = true;
        assert!(value_lengths(&[battery, other], 62).is_none());
        battery.IsAlias = false;
        battery.BitSize = 1;
        assert!(value_lengths(&[battery, other], 62).is_none());
    }

    #[test]
    fn sensitive_headsets_settle_back_off_and_recover() {
        let mut gate = AudioGate::default();
        let now = Instant::now();
        assert!(!gate.ready(now));
        assert!(gate.ready(now + Duration::from_secs(15)));
        for delay in [120, 240, 300, 300, 60] {
            gate.finish(now, delay == 60);
            assert!(!gate.ready(now + Duration::from_secs(delay - 1)));
            assert!(gate.ready(now + Duration::from_secs(delay)));
        }
    }

    #[test]
    fn model_registries_cover_all_verified_pids_and_reject_audio_only_or_wired() {
        // HyperX verified IDs across HP (03F0) and Kingston (0951).
        for (vid, pid, expected_proto, expected_kind) in [
            (0x03F0, 0x0696, HyperXProto::Cloud2Hp, Kind::Headphones),
            (0x03F0, 0x018B, HyperXProto::Cloud2Hp, Kind::Headphones),
            (0x03F0, 0x0C8C, HyperXProto::Cloud2Hp, Kind::Headphones),
            (0x03F0, 0x0D93, HyperXProto::Cloud2Hp, Kind::Headphones),
            (0x0951, 0x16EA, HyperXProto::CloudFlightS, Kind::Headphones),
            (0x03F0, 0x069F, HyperXProto::Cloud3, Kind::Headphones),
            (0x03F0, 0x0A8E, HyperXProto::StingerCore, Kind::Headphones),
            (0x03F0, 0x0B93, HyperXProto::StingerCore, Kind::Headphones),
            (0x0951, 0x170B, HyperXProto::StingerCore, Kind::Headphones),
            (0x0951, 0x1713, HyperXProto::StingerCore, Kind::Headphones),
            (0x0951, 0x1749, HyperXProto::CloudFlight, Kind::Headphones),
            (0x03F0, 0x0E90, HyperXProto::CloudFlight, Kind::Headphones),
            (
                0x0951,
                0x1718,
                HyperXProto::Cloud2Kingston,
                Kind::Headphones,
            ),
            (0x03F0, 0x08BE, HyperXProto::CloudAlpha2, Kind::Headphones),
            (
                0x03F0,
                0x098D,
                HyperXProto::CloudAlphaWireless,
                Kind::Headphones,
            ),
            (0x03F0, 0x05B7, HyperXProto::Cloud3, Kind::Headphones),
            (0x03F0, 0x0FCC, HyperXProto::Cloud3, Kind::Headphones),
            (0x03F0, 0x0C9D, HyperXProto::Cloud3, Kind::Headphones),
            (0x03F0, 0x0795, HyperXProto::Cloud3, Kind::Headphones),
            (0x03F0, 0x0995, HyperXProto::Cloud3, Kind::Headphones),
            (0x03F0, 0x02CC, HyperXProto::Cloud3S, Kind::Headphones),
            (0x03F0, 0x06BE, HyperXProto::Cloud3S, Kind::Headphones),
            (0x0951, 0x173F, HyperXProto::CloudCore, Kind::Headphones),
            (0x0951, 0x1740, HyperXProto::CloudCore, Kind::Headphones),
            (0x03F0, 0x173F, HyperXProto::CloudCore, Kind::Headphones),
            (0x03F0, 0x1740, HyperXProto::CloudCore, Kind::Headphones),
            (0x03F0, 0x0A93, HyperXProto::StingerCore, Kind::Headphones),
            (0x0951, 0x16C4, HyperXProto::CloudFlight, Kind::Headphones),
            (0x0951, 0x1723, HyperXProto::CloudFlight, Kind::Headphones),
            (0x03F0, 0x0D97, HyperXProto::Ngenuity, Kind::Mouse),
            (0x03F0, 0x0F98, HyperXProto::Ngenuity, Kind::Mouse),
        ] {
            let (proto, name, kind) = hyperx_model(vid, pid).expect("expected HyperX model");
            assert_eq!(proto, expected_proto, "{vid:04X}:{pid:04X}");
            assert_eq!(kind, expected_kind, "{vid:04X}:{pid:04X}");
            assert!(!name.is_empty());
        }
        // Alpha 2 Chat audio-only USB function (03F0:0ABE) must not be probed.
        assert!(hyperx_model(0x03F0, 0x0ABE).is_none());

        assert!(hyperx_model(0x03F0, 0x16EA).is_none());
        assert!(hyperx_model(0x0951, 0x0E90).is_none());
        assert_eq!(
            steelseries_model(0x22AB).unwrap().0,
            SteelSeriesProto::B0Headset(B0Variant::Nova7)
        );
        for pid in [0x1726, 0x172B] {
            assert_eq!(
                steelseries_model(pid).unwrap().0,
                SteelSeriesProto::Mouse(MouseVariant::Rival650)
            );
        }
        assert_eq!(
            steelseries_model(0x1880).unwrap().0,
            SteelSeriesProto::Mouse(MouseVariant::RivalPro)
        );
        // Wired GameDAC 1038:1280 & Xbox Nova Elite 2247 excluded.
        assert!(steelseries_model(0x22A1).is_some());
        assert!(steelseries_model(0x2244).is_some());
        assert!(steelseries_model(0x230A).is_some());
        assert!(steelseries_model(0x2317).is_some());
        assert!(steelseries_model(0x1830).is_some());
        assert!(steelseries_model(0x1838).is_some());
        assert!(steelseries_model(0x1858).is_some());
        assert!(steelseries_model(0x1290).is_some());
        assert!(steelseries_model(0x12E0).is_some());
        assert!(steelseries_model(0x12E5).is_some());
        assert!(steelseries_model(0x1280).is_none());
        assert!(steelseries_model(0x2247).is_none());
    }

    #[test]
    fn hyperx_cloud2_hp_and_kingston_packets_and_replies() {
        let hp_lvl_req = cloud2_hp_request(CLOUD2_CMD_LEVEL);
        assert_eq!(hp_lvl_req.len(), 52);
        assert_eq!(&hp_lvl_req[..5], &[0x06, 0xFF, 0xBB, 0x02, 0x00]);
        assert!(hp_lvl_req[5..].iter().all(|&b| b == 0));

        assert_eq!(
            parse_cloud2_hp_level(&[0x06, 0xFF, 0xBB, 0x02, 0x00, 0x0F, 0x10, 74, 0x00]),
            Some(74)
        );
        assert_eq!(
            parse_cloud2_hp_level(&[0x06, 0xFF, 0xBB, 0x02, 0, 0, 0, 101]),
            None
        );
        assert_eq!(
            parse_cloud2_hp_level(&[0x06, 0xFF, 0xBB, 0x03, 1, 0, 0, 74]),
            None
        );
        assert_eq!(
            parse_cloud2_hp_charging(&[0x06, 0xFF, 0xBB, 0x03, 1, 0]),
            Some(true)
        );
        assert_eq!(
            parse_cloud2_hp_charging(&[0x06, 0xFF, 0xBB, 0x03, 0, 0]),
            Some(false)
        );
        assert_eq!(parse_cloud2_hp_charging(&[6, 0xFF, 0xBB, 3, 0xFF]), None);

        let k_req = report_with_prefix::<62>(&KINGSTON_LEVEL);
        assert_eq!(k_req.len(), 62);
        assert_eq!(
            &k_req[..17],
            &[
                0x06, 0x00, 0x02, 0x00, 0x9A, 0x00, 0x00, 0x68, 0x4A, 0x8E, 0x0A, 0x00, 0x00, 0x00,
                0xBB, 0x02, 0x00
            ]
        );
        assert_eq!(
            parse_cloud2_kingston_level(&[0x0B, 0x00, 0xBB, 0x02, 0, 0, 0, 83]),
            Some(83)
        );
        assert_eq!(
            parse_cloud2_kingston_level(&[0x06, 0x00, 0xBB, 0x02, 0, 0, 0, 83]),
            None
        );
        assert_eq!(
            parse_cloud2_kingston_level(&[11, 0, 0xBB, 2, 0, 0, 0, 0]),
            None
        );
        assert_eq!(parse_cloud2_hp_level(&hp_lvl_req[..20]), None);
    }

    #[test]
    fn flight_s_rejects_boot_glitch_off_event_and_echo() {
        let mut r = report_with_prefix::<62>(&[0x0B, 1, 0, 2, 0, 0x0E, 0xD8, 62]);
        assert_eq!(parse_flight_s_level(&r), Some(62));
        r[0] = 6;
        assert_eq!(parse_flight_s_level(&r[..12]), Some(62));
        r[7] = 0;
        assert_eq!(parse_flight_s_level(&r), None);
        r[5..7].copy_from_slice(&3200u16.to_be_bytes());
        assert_eq!(parse_flight_s_level(&r), Some(0));
        r[3..5].copy_from_slice(&[1, 3]);
        assert_eq!(parse_flight_s_level(&r), None);
        assert_eq!(parse_flight_s_level(&KINGSTON_LEVEL), None);
        assert_eq!(parse_flight_s_level(&[6, 0, 0, 2, 0, 0, 0, 99]), None);
    }

    #[test]
    fn hyperx_cloud_alpha_2_matches_captured_ngenuity_frames() {
        let req = alpha2_request();
        assert_eq!(req.len(), 64);
        assert_eq!(&req[..2], &[0x50, 0x02]);

        // Two USBPcap captures from issue #26 corresponding to NGENUITY displaying 51% and 67%.
        let idle = report_with_prefix::<64>(&[0x51, 2, 0x33, 0, 0x1A, 0, 0, 0x0F]);
        let charged = report_with_prefix::<64>(&[0x51, 2, 0x43, 0, 0x1A, 0, 0x86, 0x0F]);
        assert_eq!(parse_cloud_alpha_2(&idle), Some((51, Some(false))));
        assert_eq!(parse_cloud_alpha_2(&charged), Some((67, Some(true))));
        assert_eq!(parse_cloud_alpha_2(&idle[..63]), None);

        let non_battery = report_with_prefix::<64>(&[0x61, 2, 0x5A]);
        let unavailable = report_with_prefix::<64>(&[0x51, 2, 0xFF]);
        assert_eq!(parse_cloud_alpha_2(&non_battery), None);
        assert_eq!(parse_cloud_alpha_2(&unavailable), None);
    }

    #[test]
    fn hyperx_cloud_alpha_wireless_parses_connection_level_and_charging() {
        let req = alpha_wireless_request(ALPHA_WL_SEL_LEVEL);
        assert_eq!(req.len(), 31);
        assert_eq!(&req[..4], &[0x21, 0xBB, 0x0B, 0x00]);

        let frame = |op, val| report_with_prefix::<31>(&[0x21, 0xBB, op, val]);
        let mut state = AlphaReading::default();
        assert!(!state.receive(3, &frame(0x25, 83)));
        assert!(!state.receive(3, &frame(3, 2)[..30]));
        assert!(!state.receive(3, &frame(3, 0xFF)));
        assert!(!state.receive(3, &alpha_wireless_request(3)));
        assert!(state.receive(3, &frame(3, 2)));
        assert!(!state.receive(11, &req));
        assert!(!state.receive(11, &frame(11, 101)));
        assert!(!state.receive(11, &frame(12, 1)));
        assert_eq!((state.level, state.charging), (None, None));
        assert!(state.receive(11, &frame(11, 92)));
        assert!(!state.receive(12, &frame(12, 2)));
        assert!(state.receive(12, &frame(12, 0)));
        assert_eq!((state.level, state.charging), (Some(92), Some(false)));
        assert!(!state.receive(12, &frame(0x25, 71)));
        assert!(state.receive(12, &frame(0x26, 1)));
        assert_eq!((state.level, state.charging), (Some(71), Some(true)));
        assert!(state.receive(12, &frame(0x24, 1)));
        assert!(!state.connected);
        assert_eq!((state.level, state.charging), (None, None));
    }

    #[test]
    fn hyperx_cloud3_and_cloud2_core_validate_state_words_and_reply_codes() {
        let req = cloud3_request(CLOUD3_CMD_BATTERY);
        assert_eq!(req.len(), 62);
        assert_eq!(&req[..3], &[0x66, 0x89, 0x00]);

        // Captured USBPcap from Cloud II Core Wireless (#155): 66 89 0e d7 30 -> 48%.
        assert_eq!(
            parse_cloud3_percent(&[0x66, 0x89, 0x0E, 0xD7, 48]),
            Some(48)
        );
        assert_eq!(parse_cloud3_percent(&[0x66, 0x0D, 1, 0, 0]), Some(0));
        assert_eq!(parse_cloud3_percent(&[0x66, 0x89, 0, 0, 0]), None);
        assert_eq!(parse_cloud3_percent(&[0x66, 0x89, 1, 0, 101]), None);
        assert_eq!(parse_cloud3_percent(&[0x66, 0x8A, 0x0E, 0xD7, 48]), None);

        assert_eq!(
            parse_cloud3_charge_state(&[0x66, 0x8A, 0, 0]).and_then(hyperx_charging_state),
            Some(false)
        );
        assert_eq!(
            parse_cloud3_charge_state(&[0x66, 0x0C, 1, 0]).and_then(hyperx_charging_state),
            Some(true)
        );
        assert_eq!(
            parse_cloud3_charge_state(&[0x66, 0x8A, 2, 0]).and_then(hyperx_charging_state),
            Some(false)
        );
        assert_eq!(
            parse_cloud3_charge_state(&[0x66, 0x8A, 0xFF, 0]).and_then(hyperx_charging_state),
            None
        );
    }

    #[test]
    fn hyperx_cloud3s_matches_captured_responses_and_notifications() {
        let req = cloud3s_request(CLOUD3S_CMD_BATTERY);
        assert_eq!(req.len(), 64);
        assert_eq!(&req[..6], &[0x0C, 0x02, 0x03, 0x01, 0x00, 0x06]);

        // Captured Windows response from USB interface 3 collection 01C0:0001 (#106).
        let percent = [0x0C, 2, 3, 1, 0, 0x06, 0x59, 0x0F];
        let charge = [0x0C, 2, 3, 1, 0, 0x48, 0x00, 0x00];
        assert_eq!(parse_cloud3s_report(&percent, 0x06), Some(89));
        assert_eq!(parse_cloud3s_report(&percent, 0x48), None);
        assert_eq!(
            parse_cloud3s_report(&charge, 0x48).and_then(hyperx_charging_state),
            Some(false)
        );
        assert_eq!(parse_cloud3s_report(&percent[..6], 0x06), None);
        assert_eq!(parse_cloud3s_report(&cloud3s_request(6), 6), None);

        // Input report 0x0D asynchronous push notifications.
        let note_bat = [0x0D, 0, 0, 0, 1, 77, 0];
        let note_chg = [0x0D, 0, 0, 0, 10, 1, 0];
        assert_eq!(parse_cloud3s_report(&note_bat, 0x06), Some(77));
        assert_eq!(parse_cloud3s_report(&note_bat[..6], 0x06), None);
        assert_eq!(
            parse_cloud3s_report(&note_chg, 0x48).and_then(hyperx_charging_state),
            Some(true)
        );
    }

    #[test]
    fn hyperx_cloud_core_feature_decoding_and_voltage_curve() {
        let req = stinger_core_request(&STINGER_BATTERY_CMD, 64);
        assert_eq!(req.len(), 64);
        assert_eq!(
            &req[..12],
            &[
                0xFF, 0x07, 0x00, 0xFD, 0x04, 0x0C, 0xF1, 0x02, 0x01, 0x04, 0xF0, 0x0C
            ]
        );

        let mut reply = [0u8; 64];
        reply[0] = 0xFF;
        reply[1] = 0x12;
        reply[9] = 0x03;
        let mv_bytes = 3850u16.to_le_bytes();
        reply[11] = mv_bytes[0];
        reply[12] = mv_bytes[1];
        assert_eq!(parse_cloud_core_response(&reply), Some((3850, Some(false))));
        assert_eq!(kingston_core_level(&reply), None);
        reply[3] = 0xFE;
        assert_eq!(kingston_core_level(&reply[..32]), Some(Some(61)));
        assert_eq!(kingston_core_level(&reply[..12]), None);
        let mut offline = reply;
        offline[11..13].fill(0);
        assert_eq!(kingston_core_level(&offline), Some(None));
        offline[11..13].fill(0xFF);
        assert_eq!(kingston_core_level(&offline), None);
        assert_eq!(cloud_core_voltage_to_percent(3850), 70);
        assert_eq!(cloud_core_voltage_to_percent(3328), 5);
        assert_eq!(cloud_core_voltage_to_percent(3200), 5);
        assert_eq!(cloud_core_voltage_to_percent(3584), 10);
        assert_eq!(cloud_core_voltage_to_percent(3970), 100);
        assert_eq!(cloud_core_voltage_to_percent(4150), 100);

        reply[9] = 0x05;
        assert_eq!(parse_cloud_core_response(&reply), Some((3850, Some(true))));
        reply[11..13].copy_from_slice(&5000u16.to_le_bytes());
        assert_eq!(parse_cloud_core_response(&reply), None);
    }

    #[test]
    fn hyperx_stinger_core_replays_captured_feature_vectors() {
        let conn_req = stinger_core_request(&STINGER_CONNECTION_CMD, 32);
        assert_eq!(conn_req.len(), 32);
        // Echo, offline, and busy frames from test_feedback_receivers.py:807-824.
        assert_eq!(decode_stinger_connection(&conn_req), None);
        assert_eq!(
            decode_stinger_connection(&report_with_prefix::<32>(&[0xFF, 0x05])),
            Some(false)
        );
        assert_eq!(
            decode_stinger_connection(&report_with_prefix::<32>(&[0xFF, 0x01, 0x00, 0x01])),
            None
        );
        let mut online = [0u8; 32];
        online[0] = 0xFF;
        online[1] = 0x05;
        online[11] = 0x01;
        assert_eq!(decode_stinger_connection(&online), Some(true));

        let invalid_mv =
            report_with_prefix::<32>(&[0xFF, 0x12, 0x05, 0, 0, 0, 0, 0, 0, 0x03, 0, 0xFF, 0xFF]);
        assert_eq!(decode_stinger_battery(&invalid_mv, false), None);

        let valid_discharge =
            report_with_prefix::<32>(&[0xFF, 0x12, 0x05, 0, 0, 0, 0, 0, 0, 0x03, 0, 0x42, 0x0F]);
        assert_eq!(
            decode_stinger_battery(&valid_discharge, false),
            Some((70, false))
        );
        let mut original = valid_discharge;
        original[1..3].fill(0);
        assert_eq!(decode_stinger_battery(&original, true), Some((70, false)));
        assert_eq!(decode_stinger_battery(&original, false), None);
        assert_eq!(decode_stinger_battery(&conn_req, true), None);

        let full_state = report_with_prefix::<32>(&[0xFF, 0x12, 0x05, 0, 0, 0, 0, 0, 0, 0x06]);
        assert_eq!(
            decode_stinger_battery(&full_state, false),
            Some((100, false))
        );

        let charging = report_with_prefix::<32>(&[
            0xFF, 0x12, 0x05, 0, 0, 0, 0, 0, 0, 0x05, 0, 0xA0, 0x0F, // 4000 mV -> 70%
        ]);
        assert_eq!(decode_stinger_battery(&charging, false), Some((70, true)));
    }

    #[test]
    fn hyperx_cloud_flight_voltage_curve_and_charging_sentinel() {
        let req = cloud_flight_request();
        assert_eq!(req.len(), 20);
        assert_eq!(&req[..4], &[0x21, 0xFF, 0x05, 0x00]);

        let mut reply15 = report_with_prefix::<15>(&req[..3]);
        reply15[3..5].copy_from_slice(&3800u16.to_be_bytes());
        assert_eq!(parse_cloud_flight_reply(&reply15), Some((Some(55), false)));

        let mut reply20_chg = req;
        reply20_chg[3..5].copy_from_slice(&0x100Fu16.to_be_bytes());
        assert_eq!(parse_cloud_flight_reply(&reply20_chg), Some((None, true)));

        // High-end polynomial region evaluates accurately and clamps cleanly to 100%.
        assert_eq!(estimate_cloud_flight_level(3950), 93);
        assert_eq!(estimate_cloud_flight_level(3970), 98);
        assert_eq!(estimate_cloud_flight_level(3980), 100);
        assert_eq!(estimate_cloud_flight_level(3600), 4);

        // Zero / 0xFFFF / wrong lengths rejected.
        assert_eq!(parse_cloud_flight_reply(&[0u8; 15]), None);
        assert_eq!(parse_cloud_flight_reply(&[0xFFu8; 20]), None);
        assert_eq!(parse_cloud_flight_reply(&reply15[..14]), None);
        reply15[2] = 4;
        assert_eq!(parse_cloud_flight_reply(&reply15), None);
        reply20_chg[3..5].copy_from_slice(&5001u16.to_be_bytes());
        assert_eq!(parse_cloud_flight_reply(&reply20_chg), None);
    }

    #[test]
    fn hyperx_ngenuity_parses_link_and_battery_packets() {
        let link_req = ngenuity_request(0x52, 0x01);
        assert_eq!(link_req.len(), 64);
        assert_eq!(&link_req[..3], &[0x52, 0x01, 0x00]);
        assert_eq!(parse_ngenuity_link(&[0x53, 0x01, 0x01]), Some(true));
        assert_eq!(parse_ngenuity_link(&[0x53, 0x01, 0x00]), Some(false));

        let bat_reply = [0x51, 0x02, 84, 0x01, 25, 0, 0x10, 0x0F, 1, 1];
        assert_eq!(parse_ngenuity_battery(&bat_reply), Some((84, Some(true))));
        let full_reply = [0x51, 0x02, 100, 0x02, 24, 0, 0x04, 0x10, 1, 1];
        assert_eq!(parse_ngenuity_battery(&full_reply), Some((100, Some(true))));
        let err_chg = [0x51, 0x02, 62, 0x03, 24, 0, 0xDC, 0x0E, 1, 1];
        assert_eq!(parse_ngenuity_battery(&err_chg), Some((62, None)));
        let invalid = [0x51, 0x02, 101, 0x00, 0, 0, 0, 0, 0, 0];
        assert_eq!(parse_ngenuity_battery(&invalid), None);
    }

    #[test]
    fn steelseries_b0_headsets_and_gamebuds_parts() {
        // Real hardware Nova 7 captures from steelseries.rs.
        let on_battery = [0xB0, 0x03, 0x49, 0x03, 0x1E, 0x64, 0, 0];
        let charging_with_zero_id = [0x00, 0xB0, 0x03, 0x45, 0x01, 0x22, 0x64, 0, 0];
        assert_eq!(parse_ss_nova7(&on_battery), Some((73, Some(false))));
        assert_eq!(
            parse_ss_nova7(&charging_with_zero_id),
            Some((69, Some(true)))
        );
        assert_eq!(parse_ss_nova7(&[0xB0, 0x02, 0x49, 0x03]), None);
        assert_eq!(parse_ss_nova7(&[0xB0, 0x03, 0x49, 0x00]), None);
        assert_eq!(parse_ss_nova7(&[0x01, 0x00, 0x63, 0x02]), None);

        // Discrete 0..4 Nova 7 & Arctis 7+.
        assert_eq!(
            parse_ss_nova7_discrete(&[0xB0, 0x03, 3, 0x03]),
            Some((75, Some(false)))
        );
        assert_eq!(parse_ss_nova7_discrete(&[0xB0, 0x03, 5, 0x03]), None);
        assert_eq!(parse_ss_nova7_discrete(&[0xB0, 3, 99, 3]), None);
        assert_eq!(
            parse_ss_arctis7_plus(&[0xB0, 0x00, 2, 0x01]),
            Some((50, Some(true)))
        );
        assert_eq!(parse_ss_arctis7_plus(&[0xB0, 0x01, 2, 0x00]), None);

        // Nova 5 / Nova 3P.
        assert_eq!(
            parse_ss_nova5(&[0xB0, 0x03, 0x00, 88, 0x00]),
            Some((88, Some(false)))
        );
        assert_eq!(parse_ss_nova5(&[0xB0, 0x02, 0x00, 88, 0x00]), None);
        let echo = report_with_prefix::<65>(&[0, 0xB0]);
        assert_eq!(parse_ss_nova5(&echo), None);
        assert_eq!(parse_ss_arctis7_plus(&echo), None);

        // GameBuds / GameBuds X: active buds (status 0x03) populate left/right parts; in-case ignored.
        let both_buds = [0xB0, 0x00, 0x00, 0x03, 0x03, 82, 75, 0x00];
        let (lvl, chg, parts) = parse_ss_gamebuds(&both_buds).unwrap();
        assert_eq!(lvl, 75);
        assert_eq!(chg, Some(false));
        assert_eq!(parts.left.unwrap().battery, 82);
        assert_eq!(parts.right.unwrap().battery, 75);
        assert!(parts.case.is_none());

        let right_only = [0xB0, 0x00, 0x00, 0x01, 0x03, 0, 64];
        let (lvl2, _, parts2) = parse_ss_gamebuds(&right_only).unwrap();
        assert_eq!(lvl2, 64);
        assert!(parts2.left.is_none());
        assert_eq!(parts2.right.unwrap().battery, 64);

        let both_in_case = [0xB0, 0x00, 0x00, 0x01, 0x01, 0, 0];
        assert_eq!(parse_ss_gamebuds(&both_in_case), None);
    }

    #[test]
    fn steelseries_nova_elite_handles_direct_reply_and_split_07_frames() {
        let charging = [
            0x01, 0xB0, 0, 0, 1, 0, 0x1E, 0x64, 8, 0, 2, 3, 5, 0, 8, 2, 3,
        ];
        let switched_off = [0x01, 0xB0, 0, 0, 1, 0, 0, 0x64, 8, 0, 2, 3, 5, 0, 4, 1, 3];
        assert_eq!(parse_nova_elite(&charging), Some((30, Some(true))));
        assert_eq!(parse_nova_elite(&switched_off), None);
        assert_eq!(
            parse_nova_elite_direct(&switched_off),
            Some(NovaEliteDirect::Offline)
        );
        assert_eq!(parse_nova_elite(&charging[..15]), None);

        let mut report = charging;
        report[15] = 8;
        assert_eq!(parse_nova_elite(&report), Some((30, Some(false))));
        report[6] = 31;
        report[15] = 0xFF;
        assert_eq!(parse_nova_elite(&report), Some((31, None)));

        // Split 07 B7 (battery) and 07 B5 (power) frames.
        assert_eq!(
            parse_nova_elite_frame(&[0x07, 0xB7, 65, 100, 0x02]),
            Some(NovaEliteFrame::Battery(65, Some(true)))
        );
        assert_eq!(
            parse_nova_elite_frame(&[0x07, 0xB5, 0, 1, 0x08]),
            Some(NovaEliteFrame::Power(0x08))
        );
        assert_eq!(
            merge_nova_elite_frames((65, Some(false)), 0x02),
            Some((65, Some(true)))
        );
        assert_eq!(merge_nova_elite_frames((65, Some(false)), 0x01), None);
    }

    #[test]
    fn steelseries_mice_rival3_and_aerox_parsers() {
        assert_eq!(parse_rival_pro(&[0, 0x92, 0, 34, 1, 99]), Some((34, None)));
        assert_eq!(parse_rival_pro(&[0x92, 1, 34]), None);
        assert_eq!(parse_rival_pro(&[0x92, 0, 0, 0, 95]), None);
        assert_eq!(parse_rival_pro(&[0x92, 0, 101]), None);
        assert_eq!(parse_ss_rival3(&[0; 65]), None);
        // Rival 3 with 0xAA echo (with and without leading 0x00) and rivalcfg 3-byte format.
        assert_eq!(
            parse_ss_rival3(&[0xAA, 85, 0x00, 0x01]),
            Some((85, Some(true)))
        );
        assert_eq!(
            parse_ss_rival3(&[0x00, 0xAA, 40, 0x00, 0x00]),
            Some((40, Some(false)))
        );
        assert_eq!(parse_ss_rival3(&[72, 0x00, 0x00]), Some((72, Some(false))));
        assert_eq!(parse_ss_rival3(&[72, 0x00, 0x05]), None);
        assert_eq!(parse_ss_rival3(&[0xAA, 101, 0x00, 0x00]), None);

        // Aerox 3 / 5 / 9 Wireless: 1..21 step scale ((v - 1) * 5) and >21 direct percentage.
        assert_eq!(parse_ss_aerox3(&[0xD2, 21]), Some((100, Some(false))));
        assert_eq!(parse_ss_aerox3(&[0xD2, 1]), Some((0, Some(false))));
        assert_eq!(
            parse_ss_aerox3(&[0x00, 0xD2, 0x80 | 11]),
            Some((50, Some(true)))
        );
        assert_eq!(parse_ss_aerox3(&[0xD2, 78]), Some((78, Some(false))));
        // 0 means sleeping/off, not 0%.
        assert_eq!(parse_ss_aerox3(&[0xD2, 0]), None);
        assert_eq!(parse_ss_aerox3(&[0x92, 15]), None);
    }

    #[test]
    fn steelseries_classic_headsets_and_nova_pro_parsers() {
        // Arctis 1 / 7P / 7X
        assert_eq!(parse_ss_arctis1(&[0x06, 0x12, 0x03, 81]), Some((81, None)));
        assert_eq!(parse_ss_arctis1(&[0x06, 0x12, 0x01, 81]), None);

        // Arctis 7 (2018) link + level, and Arctis 7 / Pro 2019 non-zero level
        assert_eq!(parse_ss_arctis7_link(&[0x06, 0x14, 0x03, 0]), Some(true));
        assert_eq!(parse_ss_arctis7_link(&[0x06, 0x14, 0x02, 0]), Some(false));
        assert_eq!(parse_ss_arctis7_2018_level(&[0x06, 0x18, 112, 0]), None);
        assert_eq!(parse_ss_arctis7_level(&[0x06, 0x18, 0, 0]), None);
        assert_eq!(parse_ss_arctis7_level(&[0x06, 0x18, 65, 0]), Some(65));

        // Arctis 9: raw scale 0x64..0x9A -> 0..100%, 0x55 = offline
        assert_eq!(parse_ss_arctis9(&[0xAA, 1, 0, 0xFF, 0]), None);
        assert_eq!(parse_ss_arctis9(&[0xAA, 1, 0, 0, 0]), None);
        assert_eq!(
            parse_ss_arctis9(&[0xAA, 0x01, 0x00, 0x7F, 0x01]),
            Some(ClassicReply::Online(50, Some(true)))
        );
        assert_eq!(
            parse_ss_arctis9(&[0x55, 0x00, 0x00, 0x00, 0x00]),
            Some(ClassicReply::Offline)
        );

        // Arctis Pro Wireless (1038:1290): state 0x04 online / 0x02 offline, 0..4 steps * 25
        assert_eq!(parse_ss_pro_wireless_state(&[0x00, 0x04]), Some(true));
        assert_eq!(parse_ss_pro_wireless_state(&[0x02]), Some(false));
        assert_eq!(parse_ss_pro_wireless_level(&[0x00, 0x03]), Some(75));
        assert_eq!(parse_ss_pro_wireless_level(&[0x05]), None);
        assert_eq!(parse_ss_pro_wireless_level(&[0xFF]), None);

        // Arctis Nova Pro Wireless (1038:12E0 / 12E5): 0..8 nine-step scale, state @ byte 15
        let mut nova_pro = [0u8; 16];
        nova_pro[6] = 7;
        nova_pro[15] = 0x08;
        assert_eq!(
            parse_ss_nova_pro(&nova_pro),
            Some(ClassicReply::Online(87, Some(false)))
        );
        nova_pro[15] = 0x02;
        assert_eq!(
            parse_ss_nova_pro(&nova_pro),
            Some(ClassicReply::Online(87, Some(true)))
        );
        nova_pro[15] = 0x01;
        assert_eq!(parse_ss_nova_pro(&nova_pro), Some(ClassicReply::Offline));
        nova_pro[15] = 0x00;
        assert_eq!(parse_ss_nova_pro(&nova_pro), None);
    }
}
