//! 使用独立厂商通道的 ATK / VGN 设备。只在父模块分派到确切型号后打开设备。

use super::*;

fn parse_hechi(raw: &[u8]) -> Option<(u8, bool)> {
    // 接收器离线也可能回报上次电量；同时检查在线、充电和充满标记。
    if raw.len() != 64
        || !raw.starts_with(&[0x0B, 0x13])
        || raw[20] != 1
        || raw[17] > 1
        || raw[19] > 1
        || !(1..=100).contains(&raw[18])
    {
        return None;
    }
    Some((raw[18], raw[17] == 1))
}

pub(super) fn hechi(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let c = endpoint(r, (0xFFA0, 2))?;
    if !report_pair(c, 0x0B, 0x0B, 64) {
        return None;
    }
    let name = if r.pid == 0x1196 {
        "ATK A9 Pro Max 8K"
    } else {
        "ATK HECHI 1K"
    };
    let (level, charging) = c.open_read_write()?.write_read_until(
        batch,
        &[0x0B, 0x13],
        Duration::from_secs(1),
        |r| {
            let r = report_data(r, 64, c.input_len)?;
            // 先跳过完全相同的查询回显；带离线状态的正式应答则终止本轮。
            (r.starts_with(&[0x0B, 0x13]) && r[2..].iter().any(|&b| b != 0)).then(|| parse_hechi(r))
        },
    )??;
    Some(vec![UsbReading::named(
        name,
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

const HFD_QUERY: [u8; 4] = [0, 2, 0x96, 0x24];

fn parse_hfd(raw: &[u8]) -> Option<UsbReading> {
    if raw.len() != 33 || !raw.starts_with(&HFD_QUERY) {
        return None;
    }
    // 充电时百分比没有意义；保留充电状态，避免把占位值显示成满电。
    match raw[5] {
        0 if (1..=100).contains(&raw[4]) => Some(UsbReading::single(raw[4], Some(false))),
        1 => Some(UsbReading {
            battery: None,
            ..UsbReading::single(raw[4], Some(true))
        }),
        _ => None,
    }
}

pub(super) fn hfd(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let c = endpoint(r, (0xFF60, 0x61))?;
    if !report_pair(c, 0, 0, 33) || any_keyboard_key_pressed() {
        return None;
    }
    let name = if r.pid == 0x111F {
        "ATK A87 Pro"
    } else {
        "ATK A98"
    };
    let reading = c.open_read_write()?.write_read_until(
        batch,
        &HFD_QUERY,
        Duration::from_millis(1500),
        parse_hfd,
    )?;
    Some(vec![reading.with_kind(Kind::Keyboard).with_name(name)])
}

fn parse_holtek(raw: &[u8]) -> Option<(u8, bool)> {
    // Win32 在无编号载荷前保留 00；长版回包的下一字节是连接状态。
    if raw.len() < 10 || !raw.starts_with(&[0, 0x82]) || raw.get(10) == Some(&0) {
        return None;
    }
    let level = raw[9] & 0x7F;
    (1..=100)
        .contains(&level)
        .then_some((level, raw[9] & 0x80 != 0))
}

pub(super) fn holtek(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let c = endpoint(r, (0xFF10, 1))?;
    if c.feature_len != 9
        || !c.supports_feature(0)
        || report_len(c, HidP_Feature, 0) != Some(9)
        || !(10..=4096).contains(&c.input_len)
        || !c.supports_input(0)
        || report_len(c, HidP_Input, 0) != Some(c.input_len)
    {
        return None;
    }
    let mut handle = c.open_read_write()?;
    if !handle.flush_queue() || !handle.set_feature(batch, &[0, 0x82], Duration::from_millis(300)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(1200);
    for _ in 0..2048 {
        let raw = handle.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
        if raw.len() == c.input_len
            && raw.starts_with(&[0, 0x82])
            && raw[2..].iter().any(|&b| b != 0)
        {
            // 离线回包立即结束本轮，不能再采信队列中的旧读数。
            let (level, charging) = parse_holtek(&raw)?;
            return Some(vec![
                UsbReading::single(level, Some(charging)).with_kind(Kind::Mouse),
            ]);
        }
    }
    None
}

fn parse_mercury_value(raw: &[u8]) -> Option<u32> {
    if raw.len() != 64 || !raw.starts_with(&[0xAA, 3, 4]) {
        return None;
    }
    Some(u32::from_le_bytes(raw[3..7].try_into().ok()?))
}

fn mercury_level(
    firmware: &mut Option<bool>,
    mut exchange: impl FnMut(&[u8]) -> Option<Vec<u8>>,
) -> Option<u8> {
    // 仅 0007 固件的这两个只读字段已知。固件判定按接收器缓存，未响应时下轮重试。
    if firmware.is_none() {
        let reply = exchange(&[0xAA, 1])?;
        if reply.len() != 64 || !reply.starts_with(&[0xAA, 1]) || reply[2..].iter().all(|&b| b == 0)
        {
            return None;
        }
        *firmware = Some(reply[2..6] == [0, 0, 0, 7]);
    }
    if *firmware != Some(true) {
        return None;
    }
    // 查询地址为大端，返回值为小端。电源结构不匹配时停止，不跟随任意指针。
    let pointer = exchange(&[0xAA, 3, 0, 1, 4, 1, 0, 0xFE, 0x94])?;
    if parse_mercury_value(&pointer)? != 0x0100_FE5C {
        return None;
    }
    let capacity = exchange(&[0xAA, 3, 0, 1, 4, 1, 0, 0xFE, 0x78])?;
    let value = parse_mercury_value(&capacity)?;
    (value <= 100).then_some(value as u8)
}

pub(super) fn mercury(
    r: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let c = endpoint(r, (0xFF22, 1))?;
    if c.interface != Some(0)
        || c.feature_len != 64
        || !c.supports_feature(0xAA)
        || report_len(c, HidP_Feature, 0xAA) != Some(64)
    {
        return None;
    }
    let fw = activity.state_mut::<Option<bool>>(&format!("{}#mercury:{}", r.instance, c.path));
    if *fw == Some(false) {
        return None;
    }
    let mut handle = c.open_read_write()?;
    let wait = Duration::from_millis(300);
    let level = mercury_level(fw, |request| {
        if !handle.set_feature(batch, request, wait) || !batch.sleep(wait) {
            return None;
        }
        handle.get_feature(batch, 0xAA, wait)
    })?;
    Some(vec![UsbReading::named(
        "ATK Mercury I / M1",
        Kind::Headphones,
        level,
        None,
    )])
}

fn parse_siren(raw: &[u8]) -> Option<u8> {
    if raw.len() != 13 || !raw.starts_with(&[2, 0x0B, 1]) {
        return None;
    }
    // 这是十档电量，FF 与第 0 档同为最低档。
    match raw[4] {
        0xFF => Some(10),
        n @ 0..=9 => Some((n + 1) * 10),
        _ => None,
    }
}

pub(super) fn siren(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let c = endpoint(r, (0x008C, 1))?;
    if c.interface != Some(3)
        || (c.input_len, c.output_len) != (13, 65)
        || !c.supports_pair(2, 2)
        || report_len(c, HidP_Input, 2) != Some(13)
        || report_len(c, HidP_Output, 2) != Some(65)
    {
        return None;
    }
    let level = c.open_read_write()?.write_read_until(
        batch,
        &[2, 0x0B, 1],
        Duration::from_millis(800),
        parse_siren,
    )?;
    let name = if r.pid == 0x0010 {
        "VGN Siren V2 Mixer"
    } else {
        "VGN Siren V2"
    };
    Some(vec![
        UsbReading::named(name, Kind::Headphones, level, None).with_approximate(true),
    ])
}

fn parse_f1(raw: &[u8]) -> Option<(u8, bool)> {
    if raw.len() != COMPX_LEN
        || !raw.starts_with(&[9, COMPX_CMD_POWER, 0])
        || sum_u8(raw) != 0x55
        || !(1..=100).contains(&raw[6])
    {
        return None;
    }
    Some((raw[6], raw[7] != 0))
}

pub(super) fn vgn_f1(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    // FA7C 还用于其他品牌，收发两个集合都必须属于同一台 Compx VGN F1。
    let tx = endpoint(r, (0xFF02, 2))?;
    let rx = endpoint(r, (0xFF01, 0))?;
    if tx.path.eq_ignore_ascii_case(&rx.path)
        || [tx, rx]
            .iter()
            .any(|c| !vgn_f1_identity(&c.manufacturer, &c.product))
        || tx.feature_len != COMPX_LEN
        || !tx.supports_feature(8)
        || report_len(tx, HidP_Feature, 8) != Some(COMPX_LEN)
        || rx.input_len != COMPX_LEN
        || !rx.supports_input(9)
        || report_len(rx, HidP_Input, 9) != Some(COMPX_LEN)
    {
        return None;
    }
    let mut input = rx.open_read_only()?;
    let mut control = tx.open_read_write()?;
    if !input.flush_queue()
        || !control.set_feature(batch, &compx_request(), Duration::from_millis(350))
    {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(600);
    for _ in 0..16 {
        let raw = input.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
        if let Some((level, charging)) = parse_f1(&raw) {
            return Some(vec![UsbReading::named(
                "VGN F1",
                Kind::Mouse,
                level,
                Some(charging),
            )]);
        }
    }
    None
}

pub(super) fn ry_ms_model(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0x1A04 | 0x1004 => "VGN 蜻蜓 3 Pro Max",
        0x1A08 | 0x1008 => "VGN 蜻蜓 Y2 V2 Pro Max",
        0x1A13 | 0x1015 => "VGN 蜻蜓 F1 V2 Pro Max",
        0x1A25 | 0x1028 => "VGN 蜻蜓 3 Ultra",
        0x1A2B | 0x102F => "VGN 蜻蜓 F1 V5 Ultra",
        0x1A41 | 0x1048 => "VGN 蜻蜓 F2 V2 Ultra",
        _ => return None,
    })
}

fn ry_ms_port(pid: u16, interface: Option<u8>, path: &str) -> bool {
    if pid == 0x1A04 {
        return true;
    }
    let Some(suffix) = hid_path_suffix(path, VGN_NEW_VID, pid) else {
        return false;
    };
    if pid == 0x1A2B && interface == Some(2) {
        return matches!(suffix.as_str(), "&MI_02" | "&MI_02&COL01");
    }
    // 有线接口的集合号随固件变化，部分蜻蜓 3 Pro Max 为 Col02。
    interface == Some(1)
        && suffix.strip_prefix("&MI_01&COL").is_some_and(|col| {
            if pid >> 8 == 0x10 {
                col.len() == 2 && col.bytes().all(|b| b.is_ascii_hexdigit())
            } else {
                col == "01"
            }
        })
}

fn parse_ry_ms(raw: &[u8], wired: bool) -> Option<u8> {
    if raw.len() != 65 || raw[0] != 0 {
        return None;
    }
    if wired {
        return (matches!(raw[1], 0 | 0x8A) && (1..=100).contains(&raw[2])).then_some(raw[2]);
    }
    // 无线响应另有状态前缀，睡眠位非零时后面的百分比不能使用。
    (raw[1] == 0 && raw[5] == 0 && raw[3] <= 100 && raw[2..].iter().any(|&b| b != 0))
        .then_some(raw[3])
}

pub(super) fn ry_ms(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let name = ry_ms_model(r.pid)?;
    let c = endpoint(r, (0xFFFF, 2))?;
    if !ry_ms_port(r.pid, c.interface, &c.path)
        || c.feature_len != 65
        || !c.supports_feature(0)
        || report_len(c, HidP_Feature, 0) != Some(65)
    {
        return None;
    }
    let wired = r.pid >> 8 == 0x10;
    let mut request = vgn_neon75_request();
    if wired {
        request[1] = 0x8A;
        request[8] = !request[1];
    }
    let mut handle = c.open_read_write()?;
    let timeout = Duration::from_millis(300);
    if !handle.set_feature(batch, &request, timeout) || !batch.sleep(Duration::from_millis(60)) {
        return None;
    }
    let level = parse_ry_ms(&handle.get_feature(batch, 0, timeout)?, wired)?;
    Some(vec![UsbReading::named(name, Kind::Mouse, level, None)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hechi_requires_online_and_boolean_flags() {
        let mut raw = [0; 64];
        raw[..2].copy_from_slice(&[0x0B, 0x13]);
        raw[17..21].copy_from_slice(&[1, 43, 0, 1]);
        assert_eq!(parse_hechi(&raw), Some((43, true)));
        for (i, bad) in [
            (0, 0),
            (1, 2),
            (17, 2),
            (18, 0),
            (18, 101),
            (19, 2),
            (20, 0),
        ] {
            let mut wrong = raw;
            wrong[i] = bad;
            assert_eq!(parse_hechi(&wrong), None);
        }
        assert_eq!(parse_hechi(&raw[..63]), None);
    }

    #[test]
    fn hfd_keeps_the_windows_id_slot_and_hides_charge_placeholders() {
        let mut raw = [0; 33];
        raw[..4].copy_from_slice(&HFD_QUERY);
        assert_eq!(parse_hfd(&raw), None);
        raw[4] = 86;
        assert_eq!(parse_hfd(&raw).unwrap().battery, Some(86));
        assert_eq!(parse_hfd(&raw[1..]), None);
        raw[4] = 0xFF;
        assert_eq!(parse_hfd(&raw), None);
        raw[5] = 1;
        let charging = parse_hfd(&raw).unwrap();
        assert_eq!((charging.battery, charging.charging), (None, Some(true)));
        raw[5] = 2;
        assert_eq!(parse_hfd(&raw), None);
    }

    #[test]
    fn holtek_uses_the_optional_link_byte() {
        let mut raw = [0; 11];
        raw[1] = 0x82;
        raw[9] = 0x80 | 48;
        assert_eq!(parse_holtek(&raw[..10]), Some((48, true)));
        assert_eq!(parse_holtek(&raw), None);
        raw[10] = 1;
        raw[9] = 32;
        assert_eq!(parse_holtek(&raw), Some((32, false)));
        raw[9] = 0xFF;
        assert_eq!(parse_holtek(&raw), None);
        assert_eq!(parse_holtek(&raw[..9]), None);
    }

    #[test]
    fn mercury_only_reads_capacity_after_both_guards() {
        let mut fw = None;
        let mut ver = vec![0; 64];
        ver[..2].copy_from_slice(&[0xAA, 1]);
        ver[5] = 6;
        assert_eq!(mercury_level(&mut fw, |_| Some(ver.clone())), None);
        assert_eq!(
            mercury_level(&mut fw, |_| panic!("不再查询不支持的固件")),
            None
        );
        fw = None;
        ver[5] = 7;
        let mut value = vec![0; 64];
        value[..3].copy_from_slice(&[0xAA, 3, 4]);
        value[3] = 52;
        let mut replies = [ver, value.clone()].into_iter();
        assert_eq!(
            mercury_level(&mut fw, |req| {
                assert_ne!(req.last(), Some(&0x78));
                replies.next()
            }),
            None
        );
        assert_eq!(fw, Some(true));
        for (n, expected) in [(64u32, Some(64)), (256, None)] {
            assert_eq!(
                mercury_level(&mut fw, |req| {
                    let word = match req.last()? {
                        0x94 => 0x0100_FE5C,
                        0x78 => n,
                        _ => panic!("只读电源结构"),
                    };
                    value[3..7].copy_from_slice(&word.to_le_bytes());
                    Some(value.clone())
                }),
                expected
            );
        }
    }

    #[test]
    fn siren_maps_all_battery_boundaries_without_accepting_other_reports() {
        let mut raw = [0; 13];
        raw[..3].copy_from_slice(&[2, 0x0B, 1]);
        for (byte, expected) in [(0xFF, Some(10)), (0, Some(10)), (9, Some(100)), (10, None)] {
            raw[4] = byte;
            assert_eq!(parse_siren(&raw), expected);
        }
        raw[4] = 5;
        assert_eq!(parse_siren(&raw[..12]), None);
        raw[2] = 0;
        assert_eq!(parse_siren(&raw), None);
    }

    #[test]
    fn f1_split_report_accepts_only_checked_input_09() {
        assert!(vgn_f1_identity("Compx", "VGN F1"));
        assert!(!vgn_f1_identity("Areson", "VGN F1"));
        assert!(!vgn_f1_identity("Compx", "VGN F1 Pro"));
        assert!(!vgn_f1_identity("", "VGN F1"));
        let mut raw = compx_request();
        raw[0] = 9;
        raw[6] = 38;
        raw[7] = 1;
        raw[16] = compx_checksum(&raw[..16]);
        assert_eq!(parse_f1(&raw), Some((38, true)));
        raw[6] += 1;
        assert_eq!(parse_f1(&raw), None);
        for (i, v) in [(0, 8), (1, 3), (2, 1), (6, 0), (6, 101)] {
            let mut bad = raw;
            bad[i] = v;
            bad[16] = compx_checksum(&bad[..16]);
            assert_eq!(parse_f1(&bad), None);
        }
        assert_eq!(parse_f1(&raw[..16]), None);
    }

    #[test]
    fn ry_ms_checks_interfaces_and_distinct_wired_and_receiver_layouts() {
        let cable = r"\\?\hid#vid_391d&pid_102f&rev_0af0&mi_01&col02#unit";
        assert!(ry_ms_port(0x102F, Some(1), cable));
        assert!(!ry_ms_port(0x1004, Some(1), cable));
        assert!(!ry_ms_port(0x102F, Some(2), cable));
        assert!(!ry_ms_port(
            0x102F,
            Some(1),
            &cable.replace("col02", "col02a")
        ));
        assert!(!ry_ms_port(
            0x102F,
            Some(1),
            &cable.replace("&col02#", "#&col02")
        ));
        let radio = r"\\?\hid#vid_391d&pid_1a2b&mi_02#unit";
        assert!(ry_ms_port(0x1A2B, Some(2), radio));
        assert!(!ry_ms_port(0x1A41, Some(2), &radio.replace("1a2b", "1a41")));
        let col = r"\\?\hid#vid_391d&pid_1a08&mi_01&col01#unit";
        assert!(ry_ms_port(0x1A08, Some(1), col));
        assert!(!ry_ms_port(0x1A08, Some(1), &col.replace("col01", "col02")));
        assert_eq!(ry_ms_model(0x1A05), None);
        let mut raw = [0; 65];
        assert_eq!(parse_ry_ms(&raw, false), None);
        raw[3] = 71;
        assert_eq!(parse_ry_ms(&raw, false), Some(71));
        raw[5] = 1;
        assert_eq!(parse_ry_ms(&raw, false), None);
        raw[1] = 0x8A;
        assert_eq!(parse_ry_ms(&raw, true), None);
        raw[2] = 63;
        assert_eq!(parse_ry_ms(&raw, true), Some(63));
        assert_eq!(parse_ry_ms(&raw[..64], true), None);
        assert_eq!(parse_ry_ms(&vgn_neon75_request(), false), None);
    }
}
