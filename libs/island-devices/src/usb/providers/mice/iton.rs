use super::{
    Batch, Duration, INPUT, IO, Kind, OUTPUT, UsbReading, UsbReceiver, charging_only, input_data,
    percent, receive, report_len, unique,
};

// A1 50 的外层 03 指定整个字段区长度；逐项跳过未知字段，不能在字段值中搜索 02 25。
fn status(raw: &[u8]) -> Option<u8> {
    if raw[2] == 0 {
        return Some(0);
    }
    if raw[3] != 3 {
        return None;
    }
    let mut data = raw.get(5..5 + usize::from(raw[4]))?;
    let mut battery = None;
    // L8 Air 的字段区可在完整 TLV 后多一个尾字节；已读出长度的字段仍须完整。
    while data.len() >= 2 {
        let (&tag, tail) = data.split_first()?;
        let (&size, tail) = tail.split_first()?;
        let (value, rest) = tail.split_at_checked(usize::from(size))?;
        if let (2, [0x25, level, ..]) = (tag, value)
            && battery.replace(*level).is_some()
        {
            return None;
        }
        data = rest;
    }
    battery
}

// A1 02 设备信息的字段长度由类型决定；尾部只允许零填充。
fn info_fields(mut data: &[u8]) -> Option<u8> {
    let mut battery = None;
    while !data.is_empty() {
        let size = match data {
            [0, ..] if data.iter().all(|&b| b == 0) => break,
            [2, 0x11, ..] => 6,
            [2, 0x13, ..] => 8,
            [2, 0x26, ..] => 3,
            [2, 0x25, level, ..] if battery.is_none() => {
                battery = Some(*level);
                3
            }
            _ => return None,
        };
        data = data.get(size..)?;
    }
    battery
}

// 旧版 L8 Max 的字符串长度可变，必须核对嵌入的硬件 ID。
fn parse_machenike_l8_max_reply(reply: &[u8]) -> Option<u8> {
    if reply.len() != 64 || !reply.starts_with(&[0xA1, 0x02, 0x04, 0x01, 0x00, 0x38]) {
        return None;
    }
    let payload = &reply[6..];
    let mut offset = 0usize;
    let mut identified = false;
    let mut level: Option<u8> = None;

    while offset + 2 <= payload.len() {
        let marker = [payload[offset], payload[offset + 1]];
        offset += 2;
        match marker {
            [0x02, 0x11] => {
                if identified || payload.get(offset..offset + 4) != Some(&[0x43, 0x00, 0x9B, 0x36])
                {
                    return None;
                }
                identified = true;
                offset += 4;
            }
            [0x02, 0x13] => {
                let start = offset;
                while offset < payload.len() && (0x20..=0x7E).contains(&payload[offset]) {
                    offset += 1;
                }
                if start == offset {
                    return None;
                }
                if offset < payload.len() && payload[offset] == 0 {
                    offset += 1;
                }
            }
            [0x02, 0x25 | 0x26] => {
                let &val = payload.get(offset)?;
                if marker[1] == 0x25 {
                    if level.is_some() || val > 100 {
                        return None;
                    }
                    level = Some(val);
                }
                offset += 1;
            }
            _ => break,
        }
    }
    level.filter(|_| identified)
}

fn reply(raw: &[u8], cmd: u8) -> Option<u8> {
    if raw == [0; 64] {
        return Some(0);
    }
    if raw.len() != 64 || raw[..2] != [0xA1, cmd] {
        return None;
    }
    let b = match (cmd, raw[2]) {
        (0x50, _) => status(raw)?,
        (2, 0x25) if raw[4..].iter().all(|&b| b == 0) => raw[3],
        (2, 4) if raw[3..8] == [1, 0, 0x38, 2, 0x11] => parse_machenike_l8_max_reply(raw)?,
        // 固件版本占两或三个字节。
        (2, 4) => info_fields(&raw[5..]).or_else(|| info_fields(&raw[6..]))?,
        _ => return None,
    };
    matches!(b, 0..=100 | 0xBC | 0xBD).then_some(b)
}

fn reading(name: &str, byte: u8) -> Option<UsbReading> {
    Some(match byte {
        0xBC => charging_only(name),
        0xBD => UsbReading::named(name, Kind::Mouse, 100, Some(false)),
        _ => UsbReading::named(name, Kind::Mouse, percent(byte)?, None),
    })
}

pub(super) fn query(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let name = match r.pid {
        0x0043 | 0x0044 => "机械师 L8 Max",
        0x0054 => "机械师 L8 Air",
        0x0304 => "黑鲨星闪鼠标",
        0x0184 => "IQUNIX Q101",
        _ => return None,
    };
    let c = unique(r, |c| (c.usage_page, c.usage) == (0xFFA0, 2))?;
    if report_len(c, INPUT, 0xA1)? != 64 || report_len(c, OUTPUT, 0xA0)? != 64 {
        return None;
    }
    let mut h = c.open_read_write()?;
    for cmd in [0x50, 2] {
        if !h.flush_queue() || !h.write(batch, &[0xA0, cmd], IO) {
            return None;
        }
        let mut answered = false;
        if let Some(byte) = receive(&mut h, batch, Duration::from_millis(800), 12, |f| {
            answered |= f.starts_with(&[0xA1, cmd]);
            reply(input_data(f, 64, c.input_len)?, cmd)
        }) {
            // 明确离线或电量 0 也算已应答，不再向旧固件查询设备信息。
            return reading(name, byte);
        }
        // 仅无应答时回退；收到同命令的损坏应答也不能再借旧信息推断电量。
        if answered {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l8_legacy_firmware_checks_embedded_hardware_id() {
        let mut f = [0; 64];
        f[..24].copy_from_slice(&[
            0xA1, 2, 4, 1, 0, 0x38, 2, 0x11, 0x43, 0, 0x9B, 0x36, 2, 0x13, 0x41, 0x42, 0x43, 0, 2,
            0x25, 100, 2, 0x26, 1,
        ]);
        assert_eq!(reply(&f, 2), Some(100));
        f[8] = 0x42;
        assert_eq!(reply(&f, 2), None);
    }

    #[test]
    fn iton_checks_tlv_boundaries_and_stops_on_sleep() {
        let mut f = [0; 64];
        f[..13].copy_from_slice(&[0xA1, 0x50, 1, 3, 8, 4, 2, 0x25, 99, 2, 2, 0x25, 36]);
        assert_eq!(reply(&f, 0x50), Some(36));
        assert_eq!(reply(&f, 2), None);
        f[4] = 7;
        assert!(reply(&f, 0x50).is_none());
        f[4] = 8;
        f[5] = 2;
        assert!(reply(&f, 0x50).is_none());
        f[2] = 0;
        assert_eq!(reply(&f, 0x50), Some(0));
        assert_eq!(reply(&[0; 64], 0x50), Some(0));
        assert!(reading("L8", 0).is_none());
    }

    #[test]
    fn iton_status_allows_one_trailer_after_complete_fields() {
        let mut f = [0; 64];
        f[..5].copy_from_slice(&[0xA1, 0x50, 1, 3, 13]);
        f[5..9].copy_from_slice(&[7, 2, 0x19, 0x45]);
        f[9..15].copy_from_slice(&[2, 4, 0x25, 54, 0x22, 0x11]);
        f[15..18].copy_from_slice(&[1, 0, 0x48]);
        assert_eq!(reply(&f, 0x50), Some(54));
        f[16] = 2;
        assert!(reply(&f, 0x50).is_none());
        f[16] = 1;
        f[12] = 0xBC;
        assert_eq!(reply(&f, 0x50), Some(0xBC));
    }

    #[test]
    fn iton_info_distinguishes_charge_full_and_percentage() {
        let mut f = [0; 64];
        f[..4].copy_from_slice(&[0xA1, 2, 0x25, 0xBC]);
        let charging = reading("L8", reply(&f, 2).unwrap()).unwrap();
        assert_eq!((charging.battery, charging.charging), (None, Some(true)));
        f[4] = 1;
        assert_eq!(reply(&f, 2), None);
        f[2] = 4;
        f[5..14].copy_from_slice(&[2, 0x11, 4, 1, 7, 3, 2, 0x25, 0xBD]);
        let full = reading("L8", reply(&f, 2).unwrap()).unwrap();
        assert_eq!((full.battery, full.charging), (Some(100), Some(false)));
        f[13] = 68;
        assert_eq!(reading("L8", reply(&f, 2).unwrap()).unwrap().charging, None);
        f[13] = 101;
        assert!(reply(&f, 2).is_none());
        f[13..17].copy_from_slice(&[50, 2, 0x25, 39]);
        assert!(reply(&f, 2).is_none());
    }
}
