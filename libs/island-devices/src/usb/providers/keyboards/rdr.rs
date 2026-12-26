use super::*;

fn notification(report: &[u8]) -> Option<(u8, bool)> {
    let data = payload(report, 257)?;
    // 00 也表示六字节短帧，ED 结束符位于有效数据末尾，后面是 HID 填充。
    let end = match data[2] {
        0 | 6 => 5,
        10 => 9,
        14 => 13,
        _ => return None,
    };
    (data.starts_with(&[0xBE, 0xBB]) && data[end] == 0xED && data[3] <= 100 && data[4] <= 2)
        .then_some((data[3], data[4] == 2))
}

pub(super) fn rainy(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = unique(receiver, FF60, &[])?;
    if col.input_len != 257 || col.unique_input_id() != Some(0) {
        return None;
    }
    let slot = session(receiver, col, activity);
    // 主动推送间隔约 5 秒。仅首次短暂等待，后续从同一只读句柄取最新帧。
    let mut wait = Duration::from_millis(1);
    if slot.is_none() {
        *slot = Some(Session {
            path: col.path.clone(),
            handle: col.open_read_only()?,
            sync: 0,
        });
        wait = Duration::from_millis(1500);
    }
    let handle = &mut slot.as_mut()?.handle;
    let mut newest = None;
    let deadline = Instant::now() + wait;
    for _ in 0..64 {
        let window = if newest.is_some() {
            Duration::from_millis(1)
        } else {
            deadline.saturating_duration_since(Instant::now())
        };
        let Some(raw) = handle.read_raw(batch, window) else {
            break;
        };
        if let Some(value) = notification(&raw) {
            newest = Some(value);
        }
    }
    let (level, charging) = newest?;
    Some(UsbReading::named(
        "WOB Rainy75 V2",
        Kind::Keyboard,
        level,
        Some(charging),
    ))
}

fn wired_model(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0x3004 => "PMO Aurora 80",
        0x302B => "PMO P75",
        0x3009 => "PMO Wave75",
        0x3012 => "PMO 80",
        _ => return None,
    })
}

fn paired_model(data: &[u8]) -> Option<&'static str> {
    // 部分接收器的 keyboardType 是 0 或 2，改核对 AA BB 后回显的键盘 VID/PID。
    match *data.get(19)? {
        101 => wired_model(0x3004),
        102 => wired_model(0x302B),
        103 => wired_model(0x3009),
        151 => wired_model(0x3012),
        _ if data[8..12] == [0xAA, 0xBB, 0xB0, 0x36] => {
            wired_model(u16::from_le_bytes([data[12], data[13]]))
        }
        _ => None,
    }
}

fn reply(raw: &[u8], size: usize, cmd: u8) -> Option<&[u8]> {
    let d = payload(raw, size)?;
    (matches!(size, 33 | 65) && d.starts_with(&[0xAA, cmd, 0, 0]) && d[7] == 0x55).then_some(d)
}

fn battery(raw: &[u8], size: usize, name: &str, moon: bool) -> Option<UsbReading> {
    let r = reply(raw, size, 0x30)?;
    if !(1..=100).contains(&r[8]) || r[9] > 1 {
        return None;
    }
    // P75 未插线时也会返回 1，目前仅 Moon75 的充电位已确认。
    Some(UsbReading::named(
        name,
        Kind::Keyboard,
        r[8],
        moon.then_some(r[9] == 1),
    ))
}

const BATTERY: &[u8] = &[0, 0xAA, 0x30, 0, 0, 24];

fn moon75(handle: &mut HidHandle, batch: &Batch) -> Option<UsbReading> {
    let size = handle.input_len();
    for _ in 0..2 {
        // MR HUB 91683 用零长度握手，可能无 ACK。只有电量返回 0F 时重做一次握手。
        if !handle.write(batch, &[0, 0xAA, 0x10], WRITE) {
            return None;
        }
        let _ = handle.read_raw(batch, Duration::from_millis(280));
        let raw = handle.write_read_until(batch, BATTERY, READ, |r| {
            let d = payload(r, size)?;
            (d.starts_with(&[0xAA, 0x30, 0, 0]) && matches!(d[7], 0x0F | 0x55)).then(|| r.to_vec())
        })?;
        if raw[8] == 0x55 {
            return battery(&raw, size, "Moon75", true);
        }
    }
    None
}

fn pmo_status(handle: &mut HidHandle, batch: &Batch, pid: u16, len: u8) -> Option<UsbReading> {
    let size = handle.input_len();
    // 3002 为多品牌接收器，必须先取得可识别的键盘身份，才能继续查询电量。
    let name = if pid == 0x3002 {
        handle.write_read_until(batch, &[0, 0xAA, 0x12, 0, 0, len], READ, |r| {
            paired_model(reply(r, size, 0x12)?)
        })?
    } else {
        wired_model(pid)?
    };
    handle.write_read_until(batch, BATTERY, READ, |r| battery(r, size, name, false))
}

fn eligible(pid: u16, product: &str) -> bool {
    match pid {
        0x2003 => product.contains("moon75"),
        0x2018 => true,
        // 排除同号 URX Core75、EVO75 和基线已有特定握手的 WAVE75-2.4G。
        0x3002 => product == "wireless 2.4g dongle",
        _ => wired_model(pid).is_some(),
    }
}

pub(super) fn pmo(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, FF60, &[])?;
    let size = col.input_len;
    if !eligible(receiver.pid, &col.product_lower())
        || !matches!(size, 33 | 65)
        || !unnumbered(col, size)
        || any_keyboard_key_pressed()
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let moon = matches!(receiver.pid, 0x2003 | 0x2018);
    let len = if moon {
        0
    } else if size == 33 {
        26
    } else {
        56
    };
    let result = if moon {
        moon75(&mut handle, batch)
    } else {
        handle.write_read_until(batch, &[0, 0xAA, 0x10, 0, 0, len], READ, |r| {
            reply(r, size, 0x10).map(|_| ())
        })?;
        pmo_status(&mut handle, batch, receiver.pid, len)
    };
    // PMO 收到握手后即使解析失败也要结束。Moon75 仅有线端确认电量后使用结束包。
    if !moon || (receiver.pid == 0x2018 && result.is_some()) {
        let _ = handle.write(batch, &[0, 0xAA, 0x11, 0, 0, len], WRITE);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rainy_accepts_only_complete_notifications() {
        let mut r = [0; 257];
        r[1..6].copy_from_slice(&[0xBE, 0xBB, 10, 68, 2]);
        assert_eq!(notification(&r), None);
        r[10] = 0xED;
        assert_eq!(notification(&r), Some((68, true)));
        r[3] = 0;
        r[6] = 0xED;
        r[5] = 1;
        assert_eq!(notification(&r), Some((68, false)));
        assert_eq!(notification(&r[..256]), None);
        r[3] = 7;
        assert_eq!(notification(&r), None);
    }

    #[test]
    fn shared_pmo_needs_proven_identity() {
        assert!(eligible(0x3002, "wireless 2.4g dongle"));
        assert!(!eligible(0x3002, "evo75 2.4g"));
        assert!(!eligible(0x3002, "urx core75 wireless"));
        assert!(!eligible(0x3002, "wave75-2.4g"));
        assert!(!eligible(0x2003, "wireless 2.4g dongle"));
        assert!(eligible(0x2003, "moon75 2.4g"));
        let mut data = [0; 32];
        data[19] = 101;
        assert_eq!(paired_model(&data), Some("PMO Aurora 80"));
        data[19] = 2;
        assert_eq!(paired_model(&data), None);
        data[8..14].copy_from_slice(&[0xAA, 0xBB, 0xB0, 0x36, 0x2B, 0x30]);
        assert_eq!(paired_model(&data), Some("PMO P75"));
        data[10] ^= 1;
        assert_eq!(paired_model(&data), None);
    }

    #[test]
    fn only_moon75_confirms_charge() {
        let mut r = [0; 33];
        r[1..3].copy_from_slice(&[0xAA, 0x30]);
        r[8..11].copy_from_slice(&[0x55, 44, 1]);
        assert_eq!(battery(&r, 33, "P75", false).unwrap().charging, None);
        assert_eq!(
            battery(&r, 33, "Moon75", true).unwrap().charging,
            Some(true)
        );
        r[8] = 0x0F;
        assert!(battery(&r, 33, "Moon75", true).is_none());
        r[8] = 0x55;
        r[9] = 0;
        assert!(battery(&r, 33, "P75", false).is_none());
    }
}
