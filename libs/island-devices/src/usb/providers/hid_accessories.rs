//! 仅在同一 USB 父设备下有唯一匹配的厂商集合时读取电量。

mod blackshark;
mod raigor;
mod rongyuan;

use std::time::{Duration, Instant};

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{Collection, HidHandle, any_keyboard_key_pressed, process_running},
    },
};

const IO_TIMEOUT: Duration = Duration::from_millis(300);

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x046A
            | 0x093A
            | 0x0DB0
            | 0x145F
            | 0x14A5
            | 0x1532
            | 0x1A2C
            | 0x1EA7
            | 0x248A
            | 0x258A
            | 0x25AA
            | 0x3151
            | 0x320F
            | 0x32C2
            | 0x342D
            | 0x3434
            | 0x347A
            | 0x374A
            | 0x379A
            | 0x38A9
            | 0x38EE
            | 0x391D
            | 0x39A5
    )
}

// FF14 耳机不走通用雷蛇查询；同号的 MonsGeek 与 VGN 不能互相套用型号。
pub(super) fn exclusive(r: &UsbReceiver) -> bool {
    match (r.vid, r.pid) {
        (0x1532, pid) => blackshark::handles(pid),
        (0x3151, 0x5038) => r
            .collections
            .iter()
            .any(|c| super::super::catalog::is_monsgeek_5038(&c.product_lower())),
        _ => false,
    }
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    batch.remaining()?;
    let reading = match (receiver.vid, receiver.pid) {
        (0x093A, 0xE010) => sora(receiver, batch),
        (0x1532, _) => blackshark::query(receiver, activity, batch),
        (0x1A2C, 0x8FFF | 0xA034 | 0xA036 | 0xA071) => semico(receiver, batch),
        (0x1EA7 | 0x32C2, 0x0064 | 0x0066) => raigor::query(receiver, batch),
        (0x248A, 0x5B4A) => gm5_se(receiver, batch),
        (0x258A, 0x002F) => m690(receiver, batch),
        (0x320F, 0x226F) => l7_air(receiver, batch),
        (0x32C2, 0x0027) => hs6219(receiver, batch),
        (0x3434, 0x0440) => nape_pro(receiver, batch),
        (0x39A5, 0x3D21) => aries_pro(receiver, batch),
        _ => rongyuan::query(receiver, batch),
    }?;
    Some(vec![reading])
}

fn unique(
    receiver: &UsbReceiver,
    page: u16,
    usage: u16,
    matches: impl Fn(&Collection) -> bool,
) -> Option<&Collection> {
    super::unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (page, usage) && matches(c)
    })
}

fn pair(c: &Collection, id: u8, len: usize) -> bool {
    (c.input_len, c.output_len) == (len, len) && c.supports_pair(id, id)
}

fn product<'a>(c: &'a Collection, fallback: &'a str) -> &'a str {
    match c.product.trim() {
        "" => fallback,
        name => name,
    }
}

fn echo(frame: &[u8], request: &[u8]) -> bool {
    frame
        .strip_prefix(request)
        .is_some_and(|tail| tail.iter().all(|&v| v == 0))
}

fn percent_after(r: &[u8], header: &[u8]) -> Option<u8> {
    let &value = r.strip_prefix(header)?.first()?;
    (1..=100).contains(&value).then_some(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Miss {
    Silent,
    Rejected,
}

// 原始输入保留 Windows 的 00 报告号。跳过无关事件，所有帧共用一次超时。
fn receive<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    timeout_ms: u64,
    limit: usize,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Result<T, Miss> {
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    for n in 0..limit {
        let wait = end
            .checked_duration_since(Instant::now())
            .ok_or(Miss::Rejected)?;
        let Some(frame) = handle.read_raw(batch, wait) else {
            // read_raw 不区分错误与超时，且 Win32 等待向下取整到毫秒。
            // 只有首读等满时限、批次仍有效时才能切换传输方式。
            if n == 0
                && end.saturating_duration_since(Instant::now()).as_millis() == 0
                && batch.remaining().is_some()
            {
                return Err(Miss::Silent);
            }
            break;
        };
        if frame.len() == handle.input_len()
            && let Some(value) = parse(&frame)
        {
            return Ok(value);
        }
    }
    Err(Miss::Rejected)
}

fn output<T>(
    col: &Collection,
    batch: &Batch,
    request: &[u8],
    timeout_ms: u64,
    limit: usize,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    handle.write(batch, request, IO_TIMEOUT).then_some(())?;
    receive(&mut handle, batch, timeout_ms, limit, |r| {
        if echo(r, request) { None } else { parse(r) }
    })
    .ok()
}

// 每种查询只下发一次；部分固件准备数据前，GetFeature 会先返回回显或旧帧。
fn feature<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    requests: &[&[u8]],
    delay_ms: u64,
    attempts: usize,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    for &request in requests {
        handle
            .set_feature(batch, request, IO_TIMEOUT)
            .then_some(())?;
        for _ in 0..attempts {
            if delay_ms > 0 && !batch.sleep(Duration::from_millis(delay_ms)) {
                return None;
            }
            if let Some(r) = handle.get_feature(batch, request[0], IO_TIMEOUT)
                && !echo(&r, request)
                && let Some(value) = parse(&r)
            {
                return Some(value);
            }
        }
    }
    None
}

fn hs6219(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFF0F, 1, |c| {
        c.interface == Some(2)
            && (c.input_len, c.output_len, c.feature_len) == (32, 16, 0)
            && c.supports_pair(0x0E, 0x0E)
    })?;
    let (level, charging) = output(col, batch, &[0x0E, 0x20], 500, 8, hs6219_status)?;
    Some(UsbReading::named(
        "HS6219 无线鼠标",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

fn hs6219_status(r: &[u8]) -> Option<(u8, bool)> {
    // 离线时接收器仍可能返回上次的 100%；刚上线的 00 80 也是无效读数。
    if r.len() != 32 || !r.starts_with(&[0x0E, 0x20]) || r[9] & 0x80 == 0 {
        return None;
    }
    let pct = r[8] & 0x7F;
    (1..=100).contains(&pct).then_some((pct, r[8] & 0x80 != 0))
}

fn nape_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFF60, 0x61, |c| pair(c, 0, 33))?;
    let request = [0, 0xA7, 0x31];
    let (level, charging) = output(col, batch, &request, 500, 8, |r| {
        Some((percent_after(r, &request)?, r[4] == 1))
    })?;
    Some(UsbReading::named(
        "Keychron Nape Pro",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

fn semico(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    // 8FFF 另有只推送 8 字节的键盘，不对它发包。回复的连接模式不代表充电。
    let col = unique(receiver, 0xFF02, 2, |c| pair(c, 0, 65))?;
    if any_keyboard_key_pressed() {
        return None;
    }
    let request = [0, 0xAA, 0x55, 0xCC, 0x33, 0x0E];
    let level = output(col, batch, &request, 800, 8, semico_level)?;
    let fallback = match receiver.pid {
        0xA034 => "Attack Shark X98",
        0xA036 => "AJAZZ AK820 Max Plus",
        0xA071 => "LANGTU T75",
        _ => "2.4G 无线键盘",
    };
    Some(UsbReading::named(
        product(col, fallback),
        Kind::Keyboard,
        level,
        None,
    ))
}

fn semico_level(r: &[u8]) -> Option<u8> {
    match r {
        [0, 0xAA, 0x55, 0xCC, 0x33, 0x0E | 0xFD, level @ 1..=100, ..] if r.len() == 65 => {
            Some(*level)
        }
        _ => None,
    }
}

fn gm5_se(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFF05, 1, |c| {
        c.interface == Some(2) && c.input_len == 9 && c.supports_input(9)
    })?;
    let level = receive(&mut col.open_read_only()?, batch, 600, 32, |r| {
        percent_after(r, &[9])
    })
    .ok()?;
    Some(UsbReading::named("LEOBOG GM5 SE", Kind::Mouse, level, None))
}

fn aries_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    // Constant 输出没有可验证的报告号，必须先排除同一设备的其他 FF90 集合。
    let col = unique(receiver, 0xFF90, 1, |_| true)?;
    if !col.product.trim().eq_ignore_ascii_case("Misiom-Aries Pro")
        || (col.input_len, col.output_len) != (64, 64)
    {
        return None;
    }
    let reports_match = if col.has_constant_only_output() {
        col.unique_input_id() == Some(0x55)
    } else {
        col.supports_pair(0x55, 0x55)
    };
    if !reports_match || process_running("O HUB.exe") || process_running("OHUB.exe") {
        return None;
    }
    let request = [0x55, 0x70];
    let level = output(col, batch, &request, 1500, 32, |r| {
        percent_after(r, &request)
    })?;
    Some(UsbReading::named(
        "Misiom-Aries Pro",
        Kind::Headphones,
        level,
        None,
    ))
}

fn sora(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFF01, 1, |c| {
        c.feature_len == 16 && c.supports_feature(6)
    })?;
    let level = feature(
        &mut col.open_read_write()?,
        batch,
        &[&[6, 0x12, 0, 0, 1]],
        30,
        4,
        sora_level,
    )?;
    Some(UsbReading::named(
        "Ninjutso Sora V3",
        Kind::Mouse,
        level,
        None,
    ))
}

fn sora_level(r: &[u8]) -> Option<u8> {
    (r.len() == 16 && r.starts_with(&[6, 0x12]) && (1..=100).contains(&r[8])).then(|| r[8])
}

fn m690(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFF00, 1, |c| {
        c.interface == Some(1) && c.feature_len == 8 && c.supports_feature(5)
    })?;
    let mut handle = col.open_read_write()?;
    if !feature(&mut handle, batch, &[&[5, 0x80]], 30, 3, m690_online)? {
        return None;
    }
    let level = feature(&mut handle, batch, &[&[5, 0x90]], 30, 3, |r| {
        (r.len() == 8).then_some(())?;
        percent_after(r, &[5, 0x90, 0x11])
    })?;
    Some(UsbReading::named(
        product(col, "Redragon M690 PRO"),
        Kind::Mouse,
        level,
        None,
    ))
}

fn m690_online(r: &[u8]) -> Option<bool> {
    (r.len() == 8 && r.starts_with(&[5, 0x80])).then(|| r[2] == 1)
}

const L7_POWER: &[u8] = &[4, 0x1C, 0, 0x1A, 2];

fn l7_air(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFF1C, 0x92, |c| {
        c.product
            .trim()
            .eq_ignore_ascii_case("2.4G Wireless Receiver")
            && pair(c, 4, 64)
    })?;
    if process_running("Machenike L7 Air 1K Gaming Mouse.exe") {
        return None;
    }
    // 只收一帧链路状态；未明确在线就结束，避免把请求回显当作 0%。
    let mut h = col.open_read_write()?;
    let timeout = Duration::from_millis(800);
    if !h.write_read_until(batch, &[4, 0xAA, 0, 0xAA], timeout, |r| Some(l7_online(r)))? {
        return None;
    }
    let (level, charging) =
        h.write_read_until(batch, L7_POWER, timeout, |r| Some(l7_power(r)))??;
    Some(UsbReading::named(
        "机械师 L7 Air 1K",
        Kind::Mouse,
        level,
        charging,
    ))
}

fn l7_online(r: &[u8]) -> bool {
    r.len() == 64 && r[0] == 4 && r[3] == 0xAA && r[7] == 0 && r[8] == 0xFF
}

fn l7_power(r: &[u8]) -> Option<(u8, Option<bool>)> {
    if r.len() != 64
        || r[0] != 4
        || r[3] != 0x1A
        || r[7] != 0
        || r[8] > 100
        || r[9] > 2
        || echo(r, L7_POWER)
    {
        return None;
    }
    // 只有状态 1 能证明正在充电；0 和 2 的含义未确认。
    Some((r[8], (r[9] == 1).then_some(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apartment::Event;

    #[test]
    fn missing_collection_cannot_trigger_a_query() {
        let mut activity = ActivityTracker::default();
        let batch = Batch {
            stop: Event::new().unwrap(),
            deadline: Instant::now() + Duration::from_secs(1),
        };
        for (vid, pid) in [
            (0x093A, 0xE010),
            (0x1532, 0x101B),
            (0x3151, 0x5045),
            (0x32C2, 0x0027),
            (0x39A5, 0x3D21),
        ] {
            assert!(supports_vid(vid));
            let receiver = UsbReceiver {
                vid,
                pid,
                instance: format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\test"),
                collections: vec![],
                usb_product: None,
                catalog_name: None,
            };
            assert_eq!(query(&receiver, &mut activity, &batch), None);
        }
        assert!(!supports_vid(0xFFFF));
    }

    #[test]
    fn hs6219_requires_live_status_and_real_percentage() {
        let mut r = [0; 32];
        r[..2].copy_from_slice(&[0x0E, 0x20]);
        r[8] = 100;
        assert_eq!(hs6219_status(&r), None);
        r[9] = 0x80;
        for (raw, expected) in [
            (0, None),
            (0x80, None),
            (100, Some((100, false))),
            (0xA9, Some((41, true))),
            (255, None),
        ] {
            r[8] = raw;
            assert_eq!(hs6219_status(&r), expected);
        }
        assert_eq!(hs6219_status(&r[..9]), None);
    }

    #[test]
    fn semico_keeps_the_zero_id_and_rejects_short_pushes() {
        let mut r = [0; 65];
        r[..8].copy_from_slice(&[0, 0xAA, 0x55, 0xCC, 0x33, 0xFD, 26, 1]);
        assert_eq!(semico_level(&r), Some(26));
        assert_eq!(semico_level(&r[1..]), None);
        assert_eq!(semico_level(&r[..9]), None);
        r[5] = 0x0E;
        r[7] = 3;
        assert_eq!(semico_level(&r), Some(26));
        r[6] = 0;
        assert_eq!(semico_level(&r), None);
    }

    #[test]
    fn battery_must_follow_the_right_command() {
        for header in [&[0, 0xA7, 0x31][..], &[9], &[0x55, 0x70], &[5, 0x90, 0x11]] {
            let mut r = header.to_vec();
            assert_eq!(percent_after(&r, header), None);
            r.push(0);
            assert_eq!(percent_after(&r, header), None);
            assert!(echo(&r, header));
            r[header.len()] = 93;
            assert_eq!(percent_after(&r, header), Some(93));
            assert!(!echo(&r, header));
            r[0] ^= 1;
            assert_eq!(percent_after(&r, header), None);
        }
        let mut gate = [0; 8];
        gate[..2].copy_from_slice(&[5, 0x80]);
        assert_eq!(m690_online(&gate), Some(false));
        gate[2] = 1;
        assert_eq!(m690_online(&gate), Some(true));
        assert_eq!(m690_online(&gate[..7]), None);
        let mut r = [0; 16];
        r[..2].copy_from_slice(&[6, 0x12]);
        r[8] = 37;
        assert_eq!(sora_level(&r), Some(37));
        r[1] = 0x11;
        assert_eq!(sora_level(&r), None);
    }

    #[test]
    fn l7_requires_gate_and_does_not_count_an_echo_as_zero() {
        let mut r = [0; 64];
        r[0] = 4;
        r[3] = 0xAA;
        assert!(!l7_online(&r));
        r[8] = 0xFF;
        assert!(l7_online(&r));
        assert!(!l7_online(&r[..63]));
        r[8] = 0;
        r[..5].copy_from_slice(L7_POWER);
        assert_eq!(l7_power(&r), None);
        r[1] = 0;
        assert_eq!(l7_power(&r), Some((0, None)));
        r[8] = 52;
        r[9] = 1;
        assert_eq!(l7_power(&r), Some((52, Some(true))));
        r[9] = 2;
        assert_eq!(l7_power(&r), Some((52, None)));
        r[9] = 3;
        assert_eq!(l7_power(&r), None);
    }
}
