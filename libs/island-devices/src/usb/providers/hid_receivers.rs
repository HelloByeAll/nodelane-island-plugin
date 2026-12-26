//! 厂商 HID 电量查询及 Sony 耳机的只读监听。

use std::time::{Duration, Instant};

use super::unique_collection as unique;
use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{Collection, any_keyboard_key_pressed, process_running},
    },
};

#[cfg(test)]
mod tests;
mod xiberia;

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x054C | 0x10D6 | 0x12BA | 0x362D | 0x36F9 | 0x38C4 | 0x391D
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    _: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let reading = match (receiver.vid, receiver.pid) {
        (0x054C, 0x0D5E) => sony(receiver, batch, "Sony PULSE 3D"),
        (0x12BA, 0x0035) => sony(receiver, batch, "Sony Gold"),
        (0x12BA, 0x0050) => sony(receiver, batch, "Sony Platinum"),
        (0x10D6, 0x4801) | (0x36F9, _) => xiberia::query(receiver, batch),
        (0x38C4, _) => savage(receiver, batch),
        (0x391D, 0x101B | 0x1A18) => ldms(receiver, batch, "VGN 蜻蜓 F1 V2 Extreme"),
        (0x391D, 0x102E | 0x1A2A) => ldms(receiver, batch, "VGN 猎鹰 3 Extreme"),
        (0x391D, 0x1037 | 0x1A29) => ldms(receiver, batch, "VGN 猎鹰 3 Extreme+"),
        (0x362D | 0x391D, _) => skn(receiver, batch),
        _ => None,
    }?;
    Some(vec![reading])
}

fn pair(c: &Collection, usage: (u16, u16), len: usize, input: u8, output: u8) -> bool {
    (c.usage_page, c.usage) == usage
        && (c.input_len, c.output_len) == (len, len)
        && c.supports_pair(input, output)
}

fn sony_level(raw: &[u8]) -> Option<u8> {
    // 未连接时可能残留旧值；0x80 只表示正在充电，没有百分比。
    match raw {
        [0xB0, _, _, level @ 1..=100, flags, _, _, _] if flags & 8 != 0 => Some(*level),
        _ => None,
    }
}

fn sony(receiver: &UsbReceiver, batch: &Batch, name: &str) -> Option<UsbReading> {
    let col = unique(receiver, |c| {
        (c.usage_page, c.usage, c.input_len) == (0xFF01, 0x20, 8) && c.supports_input(0xB0)
    })?;
    let mut handle = col.open_read_only()?;
    let end = Instant::now() + Duration::from_millis(600);
    for _ in 0..8 {
        let raw = handle.read_raw(batch, end.checked_duration_since(Instant::now())?)?;
        if let Some(level) = sony_level(&raw) {
            return Some(UsbReading::named(name, Kind::Headphones, level, None));
        }
    }
    None
}

fn savage_level(raw: &[u8]) -> Option<u8> {
    match raw {
        [0, 0x8B, level @ 1..=100, ..] if raw.len() == 65 => Some(*level),
        _ => None,
    }
}

fn savage(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let model = match receiver.pid {
        0xC795 => "SAVAGE SG5 / SG6 / SG7 Pro",
        0xC746 => "SAVAGE SG5 Pro",
        0xC747 => "SAVAGE SG6 Pro",
        0xC748 => "SAVAGE SG7 Pro",
        0xC750 => "SAVAGE SG5 Ultra Dock",
        _ => return None,
    };
    let col = unique(receiver, |c| {
        (c.pid != 0xC795 || c.interface == Some(2)) && pair(c, (0xFF02, 1), 65, 0, 0)
    })?;
    if process_running("savage.exe") || process_running("savage_wireless_8km_esport.exe") {
        return None;
    }
    // Windows 无编号报告保留首字节 0，第 8 个载荷字节使前 8 字节之和为 FF。
    let level = col.open_read_write()?.write_read_until(
        batch,
        &[0, 0x8B, 0, 0, 0, 0, 0, 0, 0x74],
        Duration::from_millis(600),
        savage_level,
    )?;
    let name = if col.product.is_empty() {
        model
    } else {
        &col.product
    };
    Some(UsbReading::named(name, Kind::Mouse, level, None))
}

fn skn_level(raw: &[u8], has_status: bool) -> Option<(u8, bool)> {
    // B4 将充电标志放在百分比高位；B6 推送还要验证无线链路。
    let (level, charging) = match raw {
        [0xB4, 6, ..] if raw.len() == 64 => (raw[20] & 0x7F, raw[20] & 0x80 != 0),
        [0xB6, 0xE2, _, 1, state @ 0..=1, level, ..]
            if has_status && matches!(raw.len(), 21 | 64) =>
        {
            (*level, *state == 1)
        }
        _ => return None,
    };
    (1..=100).contains(&level).then_some((level, charging))
}

fn skn(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let name = match (receiver.vid, receiver.pid) {
        (0x362D, 0xD028) => "SKN Ultra-Link 8K",
        (0x362D, 0xD107) => "京东京造 M5",
        (0x391D, 0x1023) => "VGN 蜻蜓 3 Turbo",
        (0x391D, 0x1024) => "VGN 蜻蜓 3 Turbo+",
        (0x391D, 0x1025) => "VGN 蜻蜓 F1 V5 Turbo",
        (0x391D, 0x1026) => "VGN 蜻蜓 F1 V5 Turbo+",
        (0x391D, 0x103C) => "VGN 蜻蜓 3 MINI Turbo",
        (0x391D, 0x103D) => "VGN 蜻蜓 3 MINI Turbo+",
        (0x391D, 0x1042) => "VGN 蜻蜓 F1 V5 Air Turbo",
        (0x391D, 0x1043) => "VGN 蜻蜓 F1 V5 Air Turbo+",
        (0x391D, 0x1045) => "VGN 蜻蜓 3 RT+",
        _ => return None,
    };
    let col = unique(receiver, |c| {
        pair(c, (0xFFC1, 1), 64, 0xB4, 0xB3)
            && (c.pid != 0xD107 || c.product.eq_ignore_ascii_case("Wireless Link-KM"))
    })?;
    // Ultra-Link 也用于键盘，输入时让出控制通道。
    if receiver
        .collections
        .iter()
        .any(|c| (c.usage_page, c.usage) == (1, 6))
        && any_keyboard_key_pressed()
    {
        return None;
    }
    let has_status = col.supports_input(0xB6);
    let (level, charging) = col.open_read_write()?.write_read_until(
        batch,
        &[0xB3, 6],
        Duration::from_millis(500),
        |raw| skn_level(raw, has_status),
    )?;
    Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)))
}

fn ldms_level(raw: &[u8], len: usize, input: u8) -> Option<u8> {
    match raw {
        [id, 2, 0x25, level @ 1..=100, ..] if *id == input && raw.len() == len => Some(*level),
        _ => None,
    }
}

fn ldms(receiver: &UsbReceiver, batch: &Batch, name: &str) -> Option<UsbReading> {
    // 1A2A 的 A0 输入已由 compx_atk 处理；新版固件改用 64 字节 A1 输入。
    let (len, input) = if receiver.pid == 0x1A2A {
        (64, 0xA1)
    } else {
        (33, 0xA0)
    };
    let col = unique(receiver, |c| {
        pair(c, (0xFFA0, 2), len, input, 0xA0)
            && (input != 0xA1 || c.product.eq_ignore_ascii_case("Falcon 3 Extreme"))
    })?;
    let level = col.open_read_write()?.write_read_until(
        batch,
        &[0xA0, 2, 0x25],
        Duration::from_millis(500),
        |raw| ldms_level(raw, len, input),
    )?;
    Some(UsbReading::named(name, Kind::Mouse, level, None))
}
