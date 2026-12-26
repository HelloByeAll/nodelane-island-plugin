use super::{
    ActivityTracker, Batch, Duration, FEATURE, HidHandle, IO, Kind, UsbReading, UsbReceiver,
    charging_only, hid_path, percent, report_len, unique,
};
use crate::usb::io::sum_u8;

fn next_sequence(r: &UsbReceiver, activity: &mut ActivityTracker) -> u8 {
    let seq = activity.state_mut::<u8>(&format!("{}#mice_seq", r.instance));
    *seq = seq.wrapping_add(1).max(1);
    *seq
}

fn bytech_model(vid: u16, pid: u16) -> Option<(&'static str, u8)> {
    // 372E:1026 和 374A:A329 已有专用路径。其余型号只查询 4F:81 基础状态。
    Some(match (vid, pid) {
        (0x372E, 0x1033 | 0x1055) => ("前行者无线鼠标", 0),
        (0x372E, 0x1014) => ("IPI PIAO", 0),
        (0x372E, 0x1019 | 0x102A) => ("RK M3", 2),
        (0x372E, 0x101F | 0x1020 | 0x104F) => ("机械师 L9 X1", 2),
        (0x374A, 0xA301 | 0xA302) => ("瓦尔基里 VK M1 PRO", 2),
        (0x374A, 0xA304 | 0xA305) => ("瓦尔基里 VK M2", 2),
        (0x374A, 0xA307 | 0xA308) => ("瓦尔基里 VK M2 Pro", 2),
        (0x374A, 0xA312 | 0xA313) => ("瓦尔基里 VK M3", 2),
        (0x374A, 0xA315 | 0xA316) => ("瓦尔基里 VK M3 PRO", 2),
        (0x374A, 0xA324 | 0xA325 | 0xA327) => ("瓦尔基里 VK M5 PRO", 2),
        _ => return None,
    })
}

fn bytech_reply(raw: &[u8], vid: u16, pid: u16, seq: u8) -> Option<(u8, bool)> {
    if !matches!(raw.len(), 16 | 64) || raw[0] != 3 || raw[2] != 0 {
        return None;
    }
    let byte = if vid == 0x374A {
        // VK 必须返回电池块 02，其他块（例如 DPI）也可能有合法的百分比字节。
        if raw[1] != 0x50 || raw[4] != 2 || usize::from(raw[3]) != raw.len() - 5 {
            return None;
        }
        raw[6]
    } else if raw.len() == 16 {
        if raw[1] != 0x50 || raw[5] != 1 {
            return None;
        }
        raw[6]
    } else {
        // 长帧允许设备回传序号或固定回零；4F 回显把电量向后推一字节。
        if raw[4] != 0 && raw[4] != seq {
            return None;
        }
        match (raw[1], raw[3], raw[5]) {
            (0x50, 1..=58, 0x4F) => raw[7],
            (0x50, 1..=6, 0x81 | 1 | 0) if pid == 0x1014 => raw[6],
            (_, 7..=58, _) => raw[6],
            _ => return None,
        }
    };
    let charging = byte & 0x80 != 0;
    let pct = byte & 0x7F;
    if vid == 0x374A && pct == 0 && charging {
        return Some((0, true));
    }
    Some((percent(pct)?, charging))
}

pub(super) fn bytech(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let (name, seq) = bytech_model(r.vid, r.pid)?;
    let c = unique(r, |c| {
        matches!((c.usage_page, c.usage), (0xFF00 | 0xFF06, 1))
            && report_len(c, FEATURE, 3) == Some(64)
    })?;
    let mut h = c.open_read_write()?;
    let mut request = [3, 0, 0x50, 0, seq, 0x4F, 0x81];
    request[1] = sum_u8(&request[2..]);
    if !h.set_feature(batch, &request, IO) {
        return None;
    }
    let reads = if r.pid == 0x1014 { 4 } else { 1 };
    for _ in 0..reads {
        if !batch.sleep(Duration::from_millis(100)) {
            return None;
        }
        let raw = h.get_feature(batch, 3, IO)?;
        if let Some((level, charging)) = bytech_reply(&raw, r.vid, r.pid, seq) {
            return Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)));
        }
    }
    None
}

use crate::usb::catalog::m8_product;

fn m8_request(pid: u16, seq: u8) -> [u8; 9] {
    let mut prefix = [6, 0, 0, 0x81, seq, 0, 0, 0, 0];
    if pid != 0x40C1 {
        prefix[8] = 3;
        prefix[2] = u8::from(pid == 0x4101);
    }
    prefix
}

fn m8_reply(raw: &[u8], pid: u16, seq: u8) -> Option<(u8, Option<bool>)> {
    if raw.len() != 41 || raw[0] != 6 || raw[3] != 0x81 {
        return None;
    }
    let flag = raw[10] & 0x80 != 0;
    let charging = match pid {
        0x4101 if raw[2] == 1 && raw[4] == seq && raw[8..10] == [3, 1] => Some(flag),
        0x4001 if raw[9] != 0 => Some(flag),
        0x4000 => Some(true),
        0x40C1 => None,
        _ => return None,
    };
    Some((percent(raw[10] & 0x7F)?, charging))
}

pub(super) fn m8(
    r: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let c = unique(r, |c| (c.usage_page, c.usage) == (0xFF01, 1))?;
    if c.feature_len != 41 || report_len(c, FEATURE, 6)? != 41 {
        return None;
    }
    let (name, settle, reads) = match r.pid {
        0x40C1 => ("狼途 M8LED PRO", 300, 2),
        0x4101 => ("SXS W910", 50, 4),
        0x4000 => ("凌豹 M8", 80, 4),
        0x4001 if m8_product(&c.product) => ("凌豹 M8", 80, 4),
        _ => return None,
    };
    let mut h = c.open_read_write()?;
    if r.pid == 0x40C1 {
        // 狼途固件先读一次同步状态，丢弃该读数。
        let _ = h.get_feature(batch, 6, IO);
    }
    let seq = next_sequence(r, activity);
    if !h.set_feature(batch, &m8_request(r.pid, seq), IO) {
        return None;
    }
    for i in 0..reads {
        if !batch.sleep(Duration::from_millis(if i == 0 { settle } else { 50 })) {
            return None;
        }
        let raw = h.get_feature(batch, 6, IO)?;
        if let Some((level, charging)) = m8_reply(&raw, r.pid, seq) {
            return Some(UsbReading::named(name, Kind::Mouse, level, charging));
        }
    }
    None
}

fn sc580_reply(raw: &[u8], seq: Option<u8>) -> Option<UsbReading> {
    if !(22..=33).contains(&raw.len())
        || raw[0] != 0x0C
        || raw[2..4] != [0x20, 0]
        || raw[6] == 0
        || raw[19] > 2
        || raw[21] == 0
    {
        return None;
    }
    // 0212 唤醒时可能回送上一轮电量，且新序号并不代表链路已经恢复。
    if let Some(seq) = seq
        && (raw.len() != 33 || raw[..8] != [0x0C, 1, 0x20, 0, seq, 1, 16, 0] || raw[21] != 1)
    {
        return None;
    }
    let level = percent(raw[18])?;
    let name = match &raw[8..12] {
        // M057 在充电过程中上报的 100 是占位值，状态 2 才表示充满。
        b"M057" if raw[19] == 1 && level == 100 => return Some(charging_only("AULA SC580SE")),
        b"M057" if raw[19] == 2 && level != 100 => return None,
        b"M057" => "AULA SC580SE",
        b"M137" => "AULA SC580",
        // 早期固件只确认 M 系列格式，不能据此认定一个具体型号。
        [b'M', tag @ ..] if seq.is_none() && tag.iter().all(u8::is_ascii_alphanumeric) => {
            "XC TECH M 系列鼠标"
        }
        _ => return None,
    };
    Some(UsbReading::named(
        name,
        Kind::Mouse,
        level,
        Some(raw[19] == 1),
    ))
}

pub(super) fn sc580(
    r: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let c = unique(r, |c| {
        (c.usage_page, c.usage) == (0xFF00, 1)
            && c.feature_len == 33
            && report_len(c, FEATURE, 0x0C) == Some(33)
    })?;
    let seq = if r.pid == 0x5B5F {
        if c.interface != Some(1)
            || c.col != Some(4)
            || c.product_lower() != "wireless-receiver"
            || !c.manufacturer.eq_ignore_ascii_case("XC TECH")
        {
            return None;
        }
        (c.version == 0x0212).then(|| next_sequence(r, activity))
    } else {
        None
    };
    let mut h = c.open_read_write()?;
    if !h.set_feature(batch, &[0x0C, 1, 0x20, 0, seq.unwrap_or(1)], IO) {
        return None;
    }
    for _ in 0..3 {
        if !batch.sleep(Duration::from_millis(20)) {
            return None;
        }
        let raw = h.get_feature(batch, 0x0C, IO)?;
        if let Some(reading) = sc580_reply(&raw, seq) {
            return Some(reading);
        }
    }
    None
}

// 258A:0138 还用于迈从 G3。只有 Gaming MS 且型号签名已确认，才继续读链路和电量。
fn gm3_model(signature: &[u8]) -> Option<&'static str> {
    Some(match signature {
        [4, 0, 0, 0, 0, 0x1D] => "前行者 A5 Ultra",
        [4, 0, 0, 0, 0, 0x22] => "LEOBOG GM3",
        [4, 0, 0, 0, 0, 0x26] => "RK M30",
        [4, 0, 0, 0, 0, 0x2E] => "AULA SC380 Pro",
        _ => return None,
    })
}

fn gm3_payload(raw: &[u8], cmd: u8) -> Option<&[u8]> {
    let len = if cmd == 5 { 6 } else { 1 };
    // 部分固件只返回实际长度，链路查询的参数 00 会回显为 01。
    if !(8 + len..=520).contains(&raw.len())
        || raw[0] != 9
        || raw[2] != cmd
        || !(raw[3] == 1 || (cmd == 7 && raw[3] == 0))
        || raw[4..8] != [1, 0, len as u8, 0]
    {
        return None;
    }
    raw.get(8..8 + len)
}

fn gm3_read(h: &mut HidHandle, batch: &Batch, cmd: u8) -> Option<Vec<u8>> {
    let (arg, len) = match cmd {
        5 => (1, 6),
        7 => (0, 1),
        9 => (1, 1),
        _ => return None,
    };
    let mut header = [9, 0, cmd, arg, 1, 0, len, 0];
    header[1] = sum_u8(&header[2..]);
    if !h.set_feature(batch, &header, IO) || !batch.sleep(Duration::from_millis(30)) {
        return None;
    }
    let raw = h.get_feature(batch, 9, IO)?;
    Some(gm3_payload(&raw, cmd)?.to_vec())
}

pub(super) fn gaming_ms(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = unique(r, |c| {
        (c.interface, c.usage_page, c.usage) == (Some(1), 0xFF02, 2)
    })?;
    if c.product.trim() != "Gaming MS"
        || !hid_path(&c.path, r.vid, r.pid, c.interface)
        || c.feature_len != 520
        || report_len(c, FEATURE, 9)? != 520
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    if !batch.sleep(Duration::from_millis(180)) {
        return None;
    }
    let name = gm3_model(&gm3_read(&mut h, batch, 5)?)?;
    if gm3_read(&mut h, batch, 7)? != [1] {
        return None;
    }
    let level = percent(gm3_read(&mut h, batch, 9)?[0])?;
    Some(UsbReading::named(name, Kind::Mouse, level, None))
}

fn l7_reply(raw: &[u8], wired: bool) -> Option<Option<(u8, bool)>> {
    if !(13..=65).contains(&raw.len())
        || raw[..2] != [0x51, 6]
        || raw[4..8] != [0x8A, 0x24, 0x4E, 0xFF]
        || raw[10] & 7 != u8::from(!wired)
    {
        return None;
    }
    if !wired && raw[10] & 8 == 0 {
        return Some(None);
    }
    (raw[12] <= 1).then_some(Some((percent(raw[11])?, raw[12] == 1)))
}

pub(super) fn l7_mix(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let wired = r.pid == 0xFF4E;
    let interface = if wired { 2 } else { 1 };
    let c = unique(r, |c| {
        (c.interface, c.usage_page, c.usage) == (Some(interface), 0x8C, 1)
    })?;
    // 旧路径要求同时存在 33 字节 IN/OUT；这里只补其他 Feature 布局。
    if (c.input_len, c.output_len) == (33, 33) && c.product.contains("L7")
        || !c.product_lower().contains("l7 mix")
        || !(21..=65).contains(&c.feature_len)
        || !(21..=65).contains(&report_len(c, FEATURE, 0x51)?)
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    if !h.set_feature(batch, &[0x51, 6], IO) {
        return None;
    }
    for _ in 0..5 {
        if !batch.sleep(Duration::from_millis(40)) {
            return None;
        }
        if let Some(reply) = l7_reply(&h.get_feature(batch, 0x51, IO)?, wired) {
            let (pct, charging) = reply?;
            return Some(UsbReading::named(
                "机械师 L7 Mix",
                Kind::Mouse,
                pct,
                Some(charging),
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytech_exact_ids_and_reply_offsets() {
        assert!(bytech_model(0x372E, 0x1026).is_none());
        assert!(bytech_model(0x372E, 0x10F9).is_none());
        assert!(bytech_model(0x374A, 0xA329).is_none());
        assert_eq!(bytech_model(0x372E, 0x101F).unwrap().1, 2);
        let mut f = [0; 64];
        f[..8].copy_from_slice(&[3, 0x50, 0, 8, 2, 1, 49, 72]);
        assert_eq!(bytech_reply(&f, 0x372E, 0x101F, 2), Some((49, false)));
        assert_eq!(bytech_reply(&f, 0x372E, 0x1033, 0), None);
        f[4] = 0;
        f[3] = 3;
        f[5] = 0x4F;
        assert_eq!(bytech_reply(&f, 0x372E, 0x1014, 0), Some((72, false)));
        f[5] = 0x81;
        f[6] |= 128;
        assert_eq!(bytech_reply(&f, 0x372E, 0x1014, 0), Some((49, true)));
        assert_eq!(bytech_reply(&f, 0x372E, 0x1055, 0), None);
        f[5] = 1;
        assert_eq!(bytech_reply(&f[..16], 0x372E, 0x1055, 0), Some((49, true)));
        f[2] = 2;
        assert!(bytech_reply(&f[..16], 0x372E, 0x1055, 0).is_none());
    }

    #[test]
    fn vk_validates_declared_block_and_sleep() {
        let mut f = [0; 64];
        f[..7].copy_from_slice(&[3, 0x50, 0, 11, 2, 1, 0x9E]);
        let parse = |data: &[u8]| bytech_reply(data, 0x374A, 0xA305, 2);
        assert_eq!(parse(&f[..16]), Some((30, true)));
        assert_eq!(parse(&f), None);
        f[3] = 59;
        assert_eq!(parse(&f), Some((30, true)));
        f[4] = 1;
        assert_eq!(parse(&f), None);
        f[4] = 2;
        f[6] = 0;
        assert_eq!(parse(&f), None);
        assert_eq!(parse(&f[..5]), None);
    }

    #[test]
    fn m8_dialects_require_their_own_link_evidence() {
        assert!(m8_product("Lingbao M8 Receiver"));
        for other in ["AULA SC630 Pro", "2.4G Receiver", "M80", "M8LED PRO"] {
            assert!(!m8_product(other));
        }
        let mut f = [0; 41];
        f[..9].copy_from_slice(&m8_request(0x4101, 8));
        f[9] = 1;
        f[10] = 0xAB;
        assert_eq!(m8_reply(&f, 0x4101, 8), Some((43, Some(true))));
        assert_eq!(m8_reply(&f, 0x4101, 9), None);
        f[..9].copy_from_slice(&m8_request(0x4001, 5));
        f[9] = 0;
        assert_eq!(m8_reply(&f, 0x4001, 5), None);
        f[10] = 16;
        assert_eq!(m8_reply(&f, 0x4000, 5), Some((16, Some(true))));
        f[..9].copy_from_slice(&m8_request(0x40C1, 9));
        assert_eq!(m8_reply(&f, 0x40C1, 9), Some((16, None)));
        f[10] = 128;
        assert_eq!(m8_reply(&f, 0x40C1, 9), None);
    }

    #[test]
    fn sc580_sequence_online_and_charge_placeholder() {
        let mut f = [0; 33];
        f[..8].copy_from_slice(&[0x0C, 1, 0x20, 0, 5, 1, 16, 0]);
        f[8..12].copy_from_slice(b"M057");
        f[18] = 100;
        f[19] = 1;
        f[21] = 1;
        let reading = sc580_reply(&f, Some(5)).unwrap();
        assert_eq!((reading.battery, reading.charging), (None, Some(true)));
        assert!(sc580_reply(&f, Some(6)).is_none());
        f[8..12].copy_from_slice(b"M137");
        f[18] = 55;
        assert_eq!(sc580_reply(&f, Some(5)).unwrap().battery, Some(55));
        f[21] = 0;
        assert!(sc580_reply(&f, Some(5)).is_none());
        f[21] = 1;
        f[8..12].copy_from_slice(b"M999");
        assert!(sc580_reply(&f, Some(5)).is_none());
        assert_eq!(sc580_reply(&f, None).unwrap().battery, Some(55));
        f[10] = b'?';
        assert!(sc580_reply(&f, None).is_none());
    }

    #[test]
    fn gaming_ms_requires_recognized_signature_and_command() {
        let mut f = [9, 0, 5, 1, 1, 0, 6, 0, 4, 0, 0, 0, 0, 0x26];
        assert_eq!(gm3_model(gm3_payload(&f, 5).unwrap()), Some("RK M30"));
        f[13] = 0x27;
        assert!(gm3_model(gm3_payload(&f, 5).unwrap()).is_none());
        assert!(gm3_payload(&f[..13], 5).is_none());
        assert!(gm3_payload(&f, 9).is_none());
        f[2] = 7;
        f[6] = 1;
        f[8] = 0;
        assert_eq!(gm3_payload(&f[..9], 7), Some([0].as_slice()));
    }

    #[test]
    fn l7_verifies_embedded_id_transport_and_link() {
        let mut f = [0; 21];
        f[..2].copy_from_slice(&[0x51, 6]);
        f[4..8].copy_from_slice(&[0x8A, 0x24, 0x4E, 0xFF]);
        f[10..13].copy_from_slice(&[9, 39, 0]);
        assert_eq!(l7_reply(&f, false), Some(Some((39, false))));
        assert!(l7_reply(&f, true).is_none());
        f[10] = 1;
        assert_eq!(l7_reply(&f, false), Some(None));
        f[10] = 0;
        assert_eq!(l7_reply(&f, true), Some(Some((39, false))));
        f[6] = 0;
        assert_eq!(l7_reply(&f, true), None);
    }
}
