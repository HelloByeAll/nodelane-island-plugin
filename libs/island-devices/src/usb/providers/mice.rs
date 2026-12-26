//! 仅补充现有接收器协议未覆盖的型号和报告布局。

mod dareu;
mod fa6x;
mod feature;
mod iton;
mod passive;
mod race;

use super::reports;
use std::time::{Duration, Instant};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_REPORT_TYPE, HidP_Feature as FEATURE, HidP_Input as INPUT, HidP_Output as OUTPUT,
};

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{Collection, HidHandle, process_running},
        topology::parse_root_usb_instance,
    },
};

const IO: Duration = Duration::from_millis(300);

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x04F3
            | 0x093A
            | 0x0E8D
            | 0x1D57
            | 0x248A
            | 0x248D
            | 0x249A
            | 0x258A
            | 0x260D
            | 0x320F
            | 0x35BB
            | 0x369B
            | 0x372E
            | 0x374A
            | 0x7768
            | 0xB6A4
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
    batch.remaining()?;
    let (_, vid, pid) = parse_root_usb_instance(&receiver.instance)?;
    if (vid, pid) != (receiver.vid, receiver.pid) {
        return None;
    }
    let reading = match (vid, pid) {
        (0x04F3, 0x026F) => passive::gm5(receiver, batch),
        (0x093A, 0x522C | 0x622C) => passive::incott(receiver, activity, batch),
        (0x0E8D, 0x0703) => race::infinity97(receiver, batch),
        (0x1D57, 0xFA60 | 0xFA65 | 0xFA2A) => fa6x::query(receiver, activity, batch),
        (0x248A, 0xFF30) => darmoshark(receiver, batch),
        (0x248A, 0xFF4C | 0xFF4E) => feature::l7_mix(receiver, batch),
        (0x248A, 0x5D2E) | (0x249A, 0x5C2F) => sc360(receiver, batch),
        (0x248D, 0x5B5E | 0x5B5F) => feature::sc580(receiver, activity, batch),
        (0x258A, 0x0138) => feature::gaming_ms(receiver, batch),
        (0x260D, 0x1016 | 0x1026 | 0x1074 | 0x1090 | 0x1125) => dareu::em901(receiver, batch),
        (0x260D, 0x1131 | 0x1148 | 0x0037 | 0x0042 | 0x0046 | 0x0211) => dareu::hs(receiver, batch),
        (0x320F, 0x22BA) => v9_pro(receiver, batch),
        (0x35BB, _) => hecate(receiver, batch),
        (0x369B, _) => iton::query(receiver, batch),
        (0x372E | 0x374A, _) => feature::bytech(receiver, batch),
        (0x7768, 0x6426 | 0x6D2C) => passive::nearlink(receiver, batch),
        (0x7768, 0x642E) => aj179_nlp(receiver, batch),
        (0xB6A4, 0x40C1 | 0x4101 | 0x4000 | 0x4001) => feature::m8(receiver, activity, batch),
        _ => None,
    }?;
    Some(vec![reading])
}

fn unique(r: &UsbReceiver, matches: impl Fn(&Collection) -> bool) -> Option<&Collection> {
    let c = super::unique_collection(r, matches)?;
    (!c.path.is_empty() && !c.path.contains('\0')).then_some(c)
}

// Collection 只保存各方向的最大长度。多报告集合还须证明目标 ID 的字节数组长度，
// 不能把另一个 ID 的最大长度当成目标长度。
fn report_len(c: &Collection, kind: HIDP_REPORT_TYPE, id: u8) -> Option<usize> {
    let (max, supports): (usize, fn(&Collection, u8) -> bool) = match kind {
        INPUT => (c.input_len, Collection::supports_input),
        OUTPUT => (c.output_len, Collection::supports_output),
        FEATURE => (c.feature_len, Collection::supports_feature),
        _ => return None,
    };
    if !(2..=4096).contains(&max) || !supports(c, id) {
        return None;
    }
    if !(0..=255).any(|other| other != id && supports(c, other)) {
        return Some(max);
    }
    if id == 0 || supports(c, 0) {
        return None;
    }
    let (n @ 1..=256, 0) = reports::counts(c, kind)? else {
        return None;
    };
    reports::array_len(&reports::values(c, kind, n)?, id).filter(|&len| len <= max)
}

fn receive<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    timeout: Duration,
    limit: usize,
    mut parse: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    let end = Instant::now() + timeout;
    for _ in 0..limit {
        let raw = handle.read_raw(batch, end.checked_duration_since(Instant::now())?)?;
        if let Some(result) = parse(&raw) {
            return Some(result);
        }
    }
    None
}

// 多报告集合的 ReadFile 可能按集合最大长度补零；拒绝截断帧、异常长度或非零尾部。
fn input_data(raw: &[u8], expected: usize, maximum: usize) -> Option<&[u8]> {
    let (data, tail) = raw.split_at_checked(expected)?;
    (expected <= maximum
        && (tail.is_empty() || raw.len() == maximum && tail.iter().all(|&b| b == 0)))
    .then_some(data)
}

fn percent(raw: u8) -> Option<u8> {
    (1..=100).contains(&raw).then_some(raw)
}

fn charging_only(name: &str) -> UsbReading {
    UsbReading {
        sub_key: String::new(),
        name: Some(name.to_owned()),
        kind: Some(Kind::Mouse),
        battery: None,
        charging: Some(true),
        approximate: false,
        parts: None,
    }
}

fn only_pair(c: &Collection, id: u8, size: usize) -> bool {
    (c.input_len, c.output_len) == (size, size)
        && c.unique_input_id() == Some(id)
        && c.unique_output_id() == Some(id)
        && !c.supports_output(0)
}

fn parse_v9(raw: &[u8]) -> Option<UsbReading> {
    if raw.len() != 64 || !raw.starts_with(&[4, 0, 0, 0x1A]) || raw[9] > 1 {
        return None;
    }
    Some(UsbReading::named(
        "AULA V9Pro+",
        Kind::Mouse,
        percent(raw[8])?,
        Some(raw[9] == 1),
    ))
}

fn v9_pro(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = unique(r, |c| (c.usage_page, c.usage) == (0xFF1C, 0x92))?;
    if c.interface != Some(1) || c.product.trim() != "AULA-V9Pro+" || !only_pair(c, 4, 64) {
        return None;
    }
    c.open_read_write()?.write_read_until(
        batch,
        &[4, 0, 0, 0x1A],
        Duration::from_millis(500),
        parse_v9,
    )
}

fn hecate_model(pid: u16) -> Option<(u8, &'static str)> {
    // A00B 已由 cn_peripherals 处理；不发送 ED 唤醒指令。
    Some(match pid {
        0xA226 => (0xD0, "HECATE G3 Max"),
        0xA228 => (0xD0, "HECATE G5 Max 底座版"),
        0xA22B => (0xD0, "HECATE G3 Max 底座版"),
        0xA22D => (0xD0, "HECATE G4 Max 底座版"),
        0xA23F => (0xD0, "HECATE G5 Max V2"),
        0xA211 => (0xE0, "HECATE G5 Max"),
        0xA229 => (0xE0, "HECATE G5 Max 底座版"),
        0xA22C => (0xE0, "HECATE G4 Max 底座版"),
        0xA23E => (0xE0, "HECATE G5 Max V2"),
        _ => return None,
    })
}

fn hecate_reply(raw: &[u8], id: u8) -> Option<Option<(u8, Option<bool>)>> {
    if raw.len() < 8
        || !raw.starts_with(&[id, 0x35, 0xBB])
        || raw[4] != 0
        || !(3..=raw.len() - 4).contains(&usize::from(raw[3]))
    {
        return None;
    }
    // 只有无线版用第 5 字节指示耳机在线，离线立即终止本轮。
    if id == 0xD0 && raw[5] != 1 {
        return Some(None);
    }
    let charging = (raw[3] >= 4 && raw[7] <= 2).then_some(raw[7] == 1);
    Some(Some((percent(raw[6])?, charging)))
}

fn hecate(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let (id, name) = hecate_model(r.pid)?;
    // 同一接口还可能在相同用途页暴露 02 和 ED 集合，按双向报告 ID 消歧。
    let c = unique(r, |c| {
        (c.usage_page, c.usage) == (0xFF02, 2)
            && (8..=512).contains(&c.input_len)
            && (5..=512).contains(&c.output_len)
            && matches!(report_len(c, INPUT, id), Some(8..=512))
            && matches!(report_len(c, OUTPUT, id), Some(5..=512))
    })?;
    let length = report_len(c, INPUT, id)?;
    let (pct, charging) = c.open_read_write()?.write_read_until(
        batch,
        &[id, 0x35, 0xBB, 1, 0],
        Duration::from_millis(400),
        |raw| hecate_reply(input_data(raw, length, c.input_len)?, id),
    )??;
    Some(UsbReading::named(name, Kind::Headphones, pct, charging))
}

fn m3_reply(raw: &[u8]) -> Option<Option<u8>> {
    // E4 是空页；E3 明确报 0 时不再采用后续旧帧。
    if !matches!(raw.len(), 21 | 33) || !raw.starts_with(&[0x54, 0xE3]) || raw[5] > 100 {
        return None;
    }
    Some(percent(raw[5]))
}

fn darmoshark(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = unique(r, |c| {
        (c.interface, c.usage_page, c.usage) == (Some(1), 0x8C, 1)
    })?;
    let length = report_len(c, INPUT, 0x54)?;
    if c.product_lower() != "rf dongle"
        || !(c.manufacturer.is_empty() || c.manufacturer.eq_ignore_ascii_case("darmoshark"))
        || c.input_len != 33
        || !matches!(length, 21 | 33)
        || report_len(c, FEATURE, 0x51)? != 21
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    if !h.flush_queue() || !h.set_feature(batch, &[0x51, 0x0C, 2], IO) {
        return None;
    }
    let level = receive(&mut h, batch, Duration::from_secs(2), 32, |raw| {
        m3_reply(input_data(raw, length, c.input_len)?)
    })??;
    Some(UsbReading::named(
        "达摩鲨 M3 / M3S / N3",
        Kind::Mouse,
        level,
        None,
    ))
}

fn aj179_frame(raw: &[u8], pending: &mut Option<(u8, bool)>) -> Option<Option<(u8, bool)>> {
    if raw.len() != 64 || raw[0] != 6 {
        return None;
    }
    // FA 推送可先于 05 状态到达；有固件号的离线状态优先于暂存的电量。
    match raw[1] {
        5 if raw[9] != 0 || raw[10] != 0 => {
            if raw[12] == 0 {
                return Some(None);
            }
            (raw[13] <= 100 && raw[14] <= 1).then_some(Some((raw[13], raw[14] == 1)))
        }
        0xFA if raw[5] == 3 && raw[7] <= 1 => {
            *pending = Some((percent(raw[6])?, raw[7] == 1));
            None
        }
        _ => None,
    }
}

fn hid_path(path: &str, vid: u16, pid: u16, interface: Option<u8>) -> bool {
    // 只检查 HID 硬件段，不能让序列号中的 MI 或另一个 PID 冒充目标接口。
    let upper = path.to_ascii_uppercase();
    let Some((hardware, instance)) = upper
        .strip_prefix(r"\\?\HID#")
        .and_then(|p| p.split_once('#'))
    else {
        return false;
    };
    let Some(rest) = hardware.strip_prefix(&format!("VID_{vid:04X}&PID_{pid:04X}")) else {
        return false;
    };
    if instance.is_empty() || instance.starts_with('#') || path.chars().any(char::is_control) {
        return false;
    }
    let Some(mi) = interface else {
        return rest.is_empty() || rest.starts_with('&');
    };
    let hex = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    let Some((revision, collection)) = rest.split_once(&format!("&MI_{mi:02X}")) else {
        return false;
    };
    (revision.is_empty() || revision.strip_prefix("&REV_").is_some_and(|v| hex(v, 4)))
        && (collection.is_empty() || collection.strip_prefix("&COL").is_some_and(|v| hex(v, 2)))
}

fn nearlink_collection(r: &UsbReceiver) -> Option<&Collection> {
    let c = unique(r, |c| (c.usage_page, c.usage) == (0xFFB2, 1))?;
    (c.interface == Some(1) && hid_path(&c.path, r.vid, r.pid, c.interface)).then_some(c)
}

fn aj179_nlp(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = nearlink_collection(r)?;
    if !only_pair(c, 6, 64) {
        return None;
    }
    let mut h = c.open_read_write()?;
    if !h.flush_queue() || !h.write(batch, &[6, 5], IO) {
        return None;
    }
    let mut pending = None;
    let status = receive(&mut h, batch, Duration::from_millis(120), 16, |raw| {
        aj179_frame(raw, &mut pending)
    });
    batch.remaining()?;
    let (pct, charging) = status.unwrap_or(pending)?;
    Some(UsbReading::named(
        "AJAZZ AJ179 NLP",
        Kind::Mouse,
        pct,
        Some(charging),
    ))
}

fn sc360_frame(raw: &[u8], queried: bool) -> Option<Option<(u8, bool)>> {
    // 未编号报告保留 Windows 的 00 槽。C0 02 和链路位 0 均表示睡眠。
    if raw.len() != 33 || raw[0] != 0 {
        return None;
    }
    let data = &raw[1..];
    let (level, charge) = match data {
        [0xC0, 1, pct, chg, ..] => (*pct, *chg),
        [0xC0, 2, ..] => return Some(None),
        [0x10, 0, ..] if queried && data[14] == 1 => (data[13], data[12]),
        [0x10, 0, ..] if queried && data[14] == 0 && data[1..].iter().any(|&b| b != 0) => {
            return Some(None);
        }
        _ => return None,
    };
    (charge <= 1).then_some(Some((percent(level)?, charge == 1)))
}

fn sc360(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = unique(r, |c| {
        c.interface == Some(2) && matches!((c.usage_page, c.usage), (0xFF01, 0x10) | (1, 0))
    })?;
    // AJ179 与 SC360 共用 ID 和查询码，但响应含义不同。带 AJ179 名称的走原路径。
    if c.product_lower().contains("aj179")
        || !hid_path(&c.path, r.vid, r.pid, c.interface)
        || (c.input_len, c.output_len) != (33, 33)
        || report_len(c, INPUT, 0)? != 33
        || report_len(c, OUTPUT, 0)? != 33
        || process_running("AULA SC360SE.exe")
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    let pushed = receive(&mut h, batch, Duration::from_millis(120), 4, |raw| {
        sc360_frame(raw, false)
    });
    let (pct, charging) = match pushed {
        Some(v) => v?,
        None => {
            if !h.write(batch, &[0, 0x10], IO) {
                return None;
            }
            receive(&mut h, batch, Duration::from_millis(600), 16, |raw| {
                sc360_frame(raw, true)
            })??
        }
    };
    Some(UsbReading::single(pct, Some(charging)).with_kind(Kind::Mouse))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_report_accepts_only_declared_size_or_windows_padding() {
        let mut raw = [0; 65];
        raw[0] = 9;
        assert_eq!(input_data(&raw, 33, 65), Some(&raw[..33]));
        assert_eq!(input_data(&raw[..33], 33, 65), Some(&raw[..33]));
        assert!(input_data(&raw[..32], 33, 65).is_none());
        assert!(input_data(&raw[..43], 33, 65).is_none());
        raw[35] = 1;
        assert!(input_data(&raw, 33, 65).is_none());
    }

    #[test]
    fn v9_requires_pro_header_and_binary_charge() {
        let mut f = [0; 64];
        f[..4].copy_from_slice(&[4, 0, 0, 0x1A]);
        assert!(parse_v9(&f).is_none());
        f[8] = 43;
        f[9] = 1;
        assert_eq!(parse_v9(&f).unwrap().battery, Some(43));
        f[9] = 2;
        assert!(parse_v9(&f).is_none());
        f[1] = 0x20;
        f[9] = 0;
        assert!(parse_v9(&f).is_none());
    }

    #[test]
    fn hecate_transport_and_link_must_agree() {
        let mut f = [0xD0, 0x35, 0xBB, 4, 0, 1, 62, 2];
        assert_eq!(hecate_reply(&f, 0xD0), Some(Some((62, Some(false)))));
        f[5] = 0;
        assert_eq!(hecate_reply(&f, 0xD0), Some(None));
        assert_eq!(hecate_reply(&f, 0xE0), None);
        f[0] = 0xE0;
        f[7] = 1;
        assert_eq!(hecate_reply(&f, 0xE0), Some(Some((62, Some(true)))));
        f[3] = 5;
        assert!(hecate_reply(&f, 0xE0).is_none());
        assert_eq!(hecate_model(0xA22C).unwrap().0, 0xE0);
        assert_eq!(hecate_model(0xA22D).unwrap().0, 0xD0);
        assert!(hecate_model(0xA00B).is_none());
        assert!(hecate_model(0xA209).is_none());
    }

    #[test]
    fn m3_empty_pages_are_not_levels() {
        let mut f = [0; 33];
        f[..6].copy_from_slice(&[0x54, 0xE3, 0, 1, 2, 38]);
        assert_eq!(m3_reply(&f), Some(Some(38)));
        assert_eq!(m3_reply(&f[..21]), Some(Some(38)));
        assert!(m3_reply(&f[..20]).is_none());
        f[1] = 0xE4;
        assert!(m3_reply(&f).is_none());
        f[1] = 0xE3;
        f[5] = 0;
        assert_eq!(m3_reply(&f), Some(None));
    }

    #[test]
    fn checks_the_hardware_path_before_open() {
        let valid = r"\\?\hid#vid_7768&pid_642e&rev_0010&mi_01&col0a#port";
        let nearlink = |path, pid| hid_path(path, 0x7768, pid, Some(1));
        assert!(nearlink(valid, 0x642E));
        assert!(!nearlink(valid, 0x6D2E));
        assert!(!nearlink(r"\\?\hid#vid_7768&pid_642e&mi_010#port", 0x642E));
        assert!(!nearlink(r"\\?\hid#other#vid_7768&pid_642e&mi_01", 0x642E));
        assert!(nearlink(r"\\?\hid#vid_7768&pid_6426&mi_01#port", 0x6426));
        assert!(!hid_path(valid, 0x7768, 0x642E, Some(2)));
        assert!(hid_path(
            r"\\?\hid#vid_0e8d&pid_0703#port",
            0x0E8D,
            0x0703,
            None
        ));
    }

    #[test]
    fn nearlink_status_overrides_earlier_notification() {
        let mut pending = None;
        let mut f = [0; 64];
        f[..8].copy_from_slice(&[6, 0xFA, 0, 0, 0, 3, 68, 1]);
        assert_eq!(aj179_frame(&f, &mut pending), None);
        assert_eq!(pending, Some((68, true)));
        f[1] = 5;
        assert_eq!(aj179_frame(&f, &mut pending), None);
        f[10] = 8;
        f[13] = 100;
        assert_eq!(aj179_frame(&f, &mut pending), Some(None));
        f[12] = 1;
        f[13] = 37;
        assert_eq!(aj179_frame(&f, &mut pending), Some(Some((37, false))));
        f[14] = 3;
        assert!(aj179_frame(&f, &mut pending).is_none());
    }

    #[test]
    fn sc360_push_and_link_gated_query() {
        let mut f = [0; 33];
        f[1..5].copy_from_slice(&[0xC0, 1, 29, 1]);
        assert_eq!(sc360_frame(&f, false), Some(Some((29, true))));
        f[2] = 2;
        assert_eq!(sc360_frame(&f, true), Some(None));
        f[1..5].copy_from_slice(&[0x10, 0, 0, 0]);
        assert!(sc360_frame(&f, true).is_none());
        f[14] = 61;
        assert_eq!(sc360_frame(&f, true), Some(None));
        f[15] = 1;
        assert!(sc360_frame(&f, false).is_none());
        assert_eq!(sc360_frame(&f, true), Some(Some((61, false))));
        assert!(sc360_frame(&f[1..], true).is_none());
    }
}
