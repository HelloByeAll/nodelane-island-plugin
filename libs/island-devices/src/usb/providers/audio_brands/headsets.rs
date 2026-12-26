//! 独立音频接收器的 HID 状态查询。

use super::*;
use crate::usb::io::sum_u8;

pub(super) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let (name, battery, charging) = match (receiver.vid, receiver.pid) {
        (0x054C, 0x0EBF | 0x0FA8 | 0x0EC2) => return inzone(receiver, activity, batch),
        (0x2D99, 0xE048 | 0xE049) => {
            let (level, charging) = halo(receiver, batch)?;
            let name = if receiver.pid == 0xE048 {
                "花再 Halo Space"
            } else {
                "花再 Halo Space D1"
            };
            (name, level, charging)
        }
        (0x35BB, 0xA217) => {
            let col = unique_collection(receiver, 0xFF02, 2)?;
            let (mut handle, input_len) = edifier_pair(col, 0xD0, 0xD0, 8, 5)?;
            let parts = handle.write_read_until(
                batch,
                &[0xD0, 0x35, 0xBB, 1, 0],
                Duration::from_millis(450),
                |r| parse_hecate(r.get(..input_len)?),
            )?;
            return earbuds("HECATE GX03 Ultra", parts);
        }
        (0x38B1, 0x3412 | 0x3419 | 0x341A) => {
            let name = match receiver.pid {
                0x3419 => "iKF-V11 Pro 2.0 / Pro+",
                0x341A => "iKF-V11 Turbo",
                _ => "iKF LinkCodec",
            };
            let col = unique_collection(receiver, 0xFF00, 1)?;
            let mut handle = fixed_pair(col, 3, 2)?;
            let level =
                handle.write_read_until(batch, &IKF_BATTERY, Duration::from_secs(1), parse_ikf)?;
            (name, level, None)
        }
        (0x35D8, 0x0133) => ("MOONDROP GM01 Pro", moondrop(receiver, batch)?, None),
        // 仅 4B1A 已有 USB-C 实测；4B1E 只有推测，不能据此发送查询。
        (0x3329, 0x4B1A) => ("Audeze Maxwell", maxwell_usb(receiver, batch)?, Some(true)),
        _ => return None,
    };
    Some(build_reading(
        receiver,
        name,
        Kind::Headphones,
        Some(battery),
        charging,
        false,
        None,
    ))
}

fn fixed_pair(col: &Collection, input: u8, output: u8) -> Option<HidHandle> {
    if byte_report_len(col, HidP_Input, input)? != 64
        || byte_report_len(col, HidP_Output, output)? != 64
    {
        return None;
    }
    col.open_read_write()
}

// 漫步者的两个系列可声明不同长度。按 ID 取真实长度，避免把同集合长报告的补零当作数据。
fn edifier_pair(
    col: &Collection,
    input: u8,
    output: u8,
    min_in: usize,
    min_out: usize,
) -> Option<(HidHandle, usize)> {
    let len = byte_report_len(col, HidP_Input, input)?;
    if len < min_in
        || byte_report_len(col, HidP_Output, output)? < min_out
        || col.input_len > 512
        || col.output_len > 512
    {
        return None;
    }
    Some((col.open_read_write()?, len))
}

// 总电量取在线耳机较低值，只有耳机都不可用时才显示充电盒。
fn earbuds(name: &str, parts: DeviceParts) -> Option<UsbReading> {
    let buds = [parts.left, parts.right].into_iter().flatten();
    let battery = buds
        .clone()
        .map(|p| p.battery)
        .min()
        .or_else(|| parts.case.map(|p| p.battery))?;
    let charging = buds.filter_map(|p| p.charging).reduce(|a, b| a || b);
    Some(UsbReading::named(name, Kind::Headphones, battery, charging).with_parts(parts))
}

fn parse_hecate(raw: &[u8]) -> Option<DeviceParts> {
    let &[
        0xD0,
        0x35,
        0xBB,
        len @ 3..=255,
        0 | 1,
        mask,
        left,
        right,
        ..,
    ] = raw
    else {
        return None;
    };
    if 5 + usize::from(len) > raw.len() {
        return None;
    }
    let bud = |bit: u8, value: u8| {
        let battery = value & 0x7F;
        (mask & bit != 0 && battery <= 100).then_some(PartBattery {
            battery,
            charging: Some(value & 0x80 != 0),
        })
    };
    // 两耳均断开时结束本次查询，不能继续采用旧帧。
    let parts = DeviceParts {
        left: bud(1, left),
        right: bud(2, right),
        case: None,
    };
    (mask & 3 == 0 || parts.left.is_some() || parts.right.is_some()).then_some(parts)
}

const IKF_BATTERY: [u8; 12] = [2, 0x55, 0x80, 0, 6, 0, 0xFF, 0, 2, 0xFA, 0x0C, 0xAA];

fn parse_ikf(raw: &[u8]) -> Option<u8> {
    let &[3, 0x55, 0x80, 0, len @ 5..=58, 0, ..] = raw.get(..64)? else {
        return None;
    };
    // 55 末片中可以有多个 FF 应用帧，只取属性 0C，拒绝只有属性号的查询回显。
    let mut payload = &raw[6..6 + usize::from(len)];
    while let Some(start) = payload.iter().position(|&b| b == 0xFF) {
        payload = &payload[start..];
        let (frame, next) = payload.split_at_checked(usize::from(*payload.get(2)?) + 4)?;
        payload = next;
        if frame.last() != Some(&0xAA) {
            return None;
        }
        let body = &frame[3..frame.len() - 1];
        let body = body.strip_prefix(&[0xFA]).unwrap_or(body);
        match *body {
            [0x0C, left @ 1..=100, _, _, ..] => return Some(left),
            [0x0C, 0, right @ 1..=100, _, ..] => return Some(right),
            _ => {}
        }
    }
    None
}

fn ec_request(cmd: u8) -> [u8; 7] {
    let mut req = [0x2E, 0xAA, 0xEC, cmd, 0, 0, 0];
    req[6] = sum_u8(&req[1..6]);
    req
}

fn ec_payload(raw: &[u8], cmd: u8) -> Option<&[u8]> {
    let &[0x2F, 0xBB, 0xEC, op, 0, len @ 1..=57, ..] = raw.get(..64)? else {
        return None;
    };
    let end = 6 + usize::from(len);
    (op == cmd && sum_u8(&raw[1..end]) == raw[end]).then_some(&raw[6..end])
}

fn ec_battery(raw: &[u8], cmd: u8, mode: u8) -> Option<(u8, Option<bool>)> {
    let bytes = ec_payload(raw, cmd)?;
    let mask = match mode {
        0 => 0,
        0x10 => 0xA5,
        0x30 => 0xFF,
        _ => return None,
    };
    let (level, charging) = match (cmd, bytes) {
        (0xF2, &[_, _, _, pct, flag, ..]) => (pct ^ mask, hyperx_charging_state(flag ^ mask)),
        (0xD0, &[pct, ..]) => (pct ^ mask, None),
        _ => return None,
    };
    (level <= 100).then_some((level, charging))
}

fn halo(receiver: &UsbReceiver, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let col = unique_collection(receiver, 0xFF14, 1)?;
    let (mut handle, input_len) = edifier_pair(col, 0x2F, 0x2E, 64, 64)?;
    // 65 读取编码方式，旧固件不回答时采用已知默认值。F2 含充电状态，D0 仅有电量。
    let mode = handle
        .write_read_until(
            batch,
            &ec_request(0x65),
            Duration::from_millis(150),
            |raw| ec_payload(raw.get(..input_len)?, 0x65)?.get(1).copied(),
        )
        .unwrap_or(0x10);
    if !matches!(mode, 0 | 0x10 | 0x30) {
        return None;
    }
    [0xF2, 0xD0].into_iter().find_map(|cmd| {
        handle.write_read_until(batch, &ec_request(cmd), Duration::from_millis(450), |raw| {
            ec_battery(raw.get(..input_len)?, cmd, mode)
        })
    })
}

fn sony_request(tid: u16) -> [u8; 14] {
    let mut req = [2, 12, 1, 0, 0xFC, 8, 0x96, 0xC3, 0x41, 4, 1, 0, 0, 0];
    req[11..13].copy_from_slice(&tid.to_le_bytes());
    req[13] = sum_u8(&req[6..13]);
    req
}

fn sony_parts(raw: &[u8], tid: u16, buds: bool) -> Option<DeviceParts> {
    let &[
        2,
        size @ 14..=62,
        4,
        0xFF,
        inner,
        0,
        0x96,
        0xC3,
        0x14,
        4,
        0x10 | 0xA0,
        lo,
        hi,
        ..,
    ] = raw
    else {
        return None;
    };
    let end = usize::from(size) + 1;
    if raw.len() != 64
        || inner != size - 3
        || u16::from_le_bytes([lo, hi]) != tid
        || sum_u8(&raw[5..end]) != raw[end]
        || (buds && size < 18)
    {
        return None;
    }
    let part = |index: usize| {
        let battery = raw[index + 1];
        let charging = match raw[index] {
            // 充电盒的首字节未证实是充电位。
            0 | 1 if index != 17 => Some(raw[index] == 1),
            _ => None,
        };
        (battery <= 100).then_some(PartBattery { battery, charging })
    };
    Some(DeviceParts {
        left: part(13),
        right: if buds { part(15) } else { None },
        case: if buds { part(17) } else { None },
    })
}

fn inzone(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = pick_preferred_collection(&receiver.collections, None, |c| {
        c.usage_page == 0xFF04
            && match receiver.pid {
                0x0EBF => matches!(c.usage, 1 | 2),
                0x0FA8 => c.usage == 1 && c.interface == Some(5),
                0x0EC2 => c.usage == 1,
                _ => false,
            }
    })?;
    if (col.vid, col.pid) != (receiver.vid, receiver.pid)
        || (col.input_len, col.output_len) != (64, 64)
    {
        return None;
    }
    let mut handle = fixed_pair(col, 2, 2)?;
    // 事务 1 也用于主动推送，GET 从 2 开始循环，拒绝上一轮迟到的包。
    let tid = activity.state_mut::<u16>(&format!("{}#inzone", receiver.instance));
    *tid = tid.wrapping_add(1).max(2);
    let buds = receiver.pid == 0x0EC2;
    let parts = handle.write_read_until(
        batch,
        &sony_request(*tid),
        Duration::from_millis(800),
        |r| sony_parts(r, *tid, buds),
    )?;
    if buds {
        return earbuds("Sony INZONE Buds", parts);
    }
    let item = parts.left?;
    let name = if receiver.pid == 0x0EBF {
        "Sony INZONE H5"
    } else {
        "Sony INZONE H9 II"
    };
    Some(UsbReading::named(
        name,
        Kind::Headphones,
        item.battery,
        item.charging,
    ))
}

fn moondrop_level(raw: &[u8]) -> Option<Option<u8>> {
    let &[
        0x4B,
        _,
        0x27,
        length @ 6..=255,
        _,
        _,
        _,
        _,
        valid,
        level,
        ..,
    ] = raw
    else {
        return None;
    };
    if usize::from(length) + 4 > raw.len() || (valid != 0 && level > 100) {
        return None;
    }
    Some((valid != 0).then_some(level))
}

fn moondrop(receiver: &UsbReceiver, batch: &Batch) -> Option<u8> {
    let mut selected = None;
    // 兼容 54/64 字节的 000C 接口；若 FF02 与 000C 同时成立，优先 FF02。
    for usage in [(0xFF02, 2), (0x000C, 1)] {
        let mut count = 0;
        let mut lacks_id = true;
        for col in &receiver.collections {
            if (col.usage_page, col.usage) != usage || (col.vid, col.pid) != (0x35D8, 0x0133) {
                continue;
            }
            count += 1;
            // 多个 FF02 仅在每个集合的两个方向都能证明不含 4B 时才可跳过。
            let (Some(input), Some(output)) = (
                byte_reports(col, HidP_Input),
                byte_reports(col, HidP_Output),
            ) else {
                lacks_id = false;
                continue;
            };
            lacks_id &= !input.contains_key(&0x4B) && !output.contains_key(&0x4B);
            if (10..=4096).contains(&col.input_len)
                && (4..=4096).contains(&col.output_len)
                && input.get(&0x4B) == Some(&col.input_len)
                && output.get(&0x4B) == Some(&col.output_len)
                && col.supports_pair(0x4B, 0x4B)
                && selected.replace(col).is_some()
            {
                return None;
            }
        }
        if usage.0 == 0xFF02 && count > 1 && !lacks_id {
            return None;
        }
        if selected.is_some() {
            break;
        }
    }
    let col = selected?;
    let mut handle = col.open_read_write()?;
    handle.write_read_until(
        batch,
        &[0x4B, 0x80, 0x27, 0],
        Duration::from_millis(400),
        |r| {
            if r.len() != col.input_len {
                return None;
            }
            moondrop_level(r)
        },
    )?
}

pub(super) fn maxwell_level(raw: &[u8]) -> Option<u8> {
    if raw.len() != 62 || raw[0] != 7 {
        return None;
    }
    // 帧尾可能残留历史属性，采用本帧第一个有效值。
    raw.windows(5).find_map(|w| match w {
        &[0xD6, 0x0C, 0, 0, level @ 1..=100] => Some(level),
        _ => None,
    })
}

fn maxwell_usb(receiver: &UsbReceiver, batch: &Batch) -> Option<u8> {
    let col = unique_collection(receiver, 0xFF13, 1)?;
    if (col.input_len, col.output_len) != (62, 62)
        || !col.supports_pair(7, 6)
        || !col
            .product
            .trim()
            .eq_ignore_ascii_case("Audeze Maxwell Headset")
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    // 只查询电量属性 0CD6。直接连接供电由已验证的 USB-C PID 判定。
    if !handle.write(
        batch,
        &[6, 7, 0x80, 5, 0x5A, 3, 0, 0xD6, 0x0C],
        Duration::from_millis(300),
    ) {
        return None;
    }
    let mut latest = None;
    for _ in 0..3 {
        if !batch.sleep(Duration::from_millis(60)) {
            break;
        }
        if let Some(r) = handle.get_input_report(batch, 7, Duration::from_millis(250))
            && let Some(level) = maxwell_level(&r)
        {
            latest = Some(level);
        }
    }
    latest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ikf_requires_complete_battery_attribute() {
        let mut r = report_with_prefix::<64>(&[
            3, 0x55, 0x80, 0, 9, 0, 0xFF, 2, 5, 0xFA, 12, 0, 68, 0, 0xAA,
        ]);
        assert_eq!(parse_ikf(&r), Some(68));
        r[11] = 101;
        assert_eq!(parse_ikf(&r), None);
        r[11] = 43;
        assert_eq!(parse_ikf(&r), Some(43));
        r[4] = 8;
        assert_eq!(parse_ikf(&r), None);
        assert_eq!(parse_ikf(&report_with_prefix::<64>(&IKF_BATTERY)), None);
        let alt =
            report_with_prefix::<64>(&[3, 0x55, 0x80, 0, 8, 0, 0xFF, 0, 4, 12, 79, 0, 0, 0xAA]);
        assert_eq!(parse_ikf(&alt), Some(79));
        assert_eq!(parse_ikf(&alt[..63]), None);
        let mut multi = alt;
        multi[4] = 14;
        multi[6..12].copy_from_slice(&[0xFF, 1, 1, 9, 0xAA, 0]);
        multi[12..20].copy_from_slice(&alt[6..14]);
        assert_eq!(parse_ikf(&multi), Some(79));
    }

    #[test]
    fn halo_checks_encoded_checksum_before_decoding() {
        assert_eq!(ec_request(0xD0)[6], 0x66);
        for (mode, mask) in [(0, 0), (0x10, 0xA5), (0x30, 0xFF)] {
            let mut r = report_with_prefix::<64>(&[
                0x2F,
                0xBB,
                0xEC,
                0xF2,
                0,
                5,
                mask,
                mask,
                mask,
                49 ^ mask,
                1 ^ mask,
            ]);
            r[11] = sum_u8(&r[1..11]);
            assert_eq!(ec_battery(&r, 0xF2, mode), Some((49, Some(true))));
            assert_eq!(ec_battery(&r, 0xD0, mode), None);
            r[10] ^= 1;
            assert_eq!(ec_battery(&r, 0xF2, mode), None);
        }
        let mut single = report_with_prefix::<64>(&[0x2F, 0xBB, 0xEC, 0xD0, 0, 1, 8]);
        single[7] = sum_u8(&single[1..7]);
        assert_eq!(ec_battery(&single, 0xD0, 0), Some((8, None)));
        assert_eq!(ec_battery(&single, 0xD0, 2), None);
    }

    #[test]
    fn hecate_masks_disconnected_ear() {
        let mut r = report_with_prefix::<64>(&[0xD0, 0x35, 0xBB, 3, 1, 3, 0x80 | 52, 47]);
        let reading = |r: &[u8]| earbuds("GX", parse_hecate(r)?);
        let both = reading(&r).unwrap();
        assert_eq!((both.battery, both.charging), (Some(47), Some(true)));
        assert!(parse_hecate(&r[..7]).is_none());
        assert_eq!(reading(&r[..8]).unwrap().battery, Some(47));
        r[3] = 4;
        assert!(parse_hecate(&r[..8]).is_none());
        r[5] = 2;
        assert_eq!(reading(&r).unwrap().parts.unwrap().left, None);
        r[5] = 0;
        assert!(reading(&r).is_none());
        r[3] = 1;
        assert!(parse_hecate(&r).is_none());
    }

    #[test]
    fn sony_matches_tid_lengths_and_case() {
        let tid = 0x0321;
        let req = sony_request(tid);
        assert_eq!(&req[11..13], &[0x21, 3]);
        assert_eq!(req[13], sum_u8(&req[6..13]));
        let mut r = report_with_prefix::<64>(&[
            2, 18, 4, 0xFF, 15, 0, 0x96, 0xC3, 0x14, 4, 0xA0, 0x21, 3, 1, 0xFF, 0, 74, 1, 91,
        ]);
        r[19] = sum_u8(&r[5..19]);
        let parts = sony_parts(&r, tid, true).unwrap();
        assert_eq!(parts.left, None);
        assert_eq!(parts.case.unwrap().charging, None);
        assert_eq!(earbuds("Sony", parts).unwrap().battery, Some(74));
        assert_eq!(sony_parts(&r, 1, true), None);
        r[19] ^= 1;
        assert_eq!(sony_parts(&r, tid, true), None);
        r[1] = 14;
        r[4] = 11;
        r[14] = 64;
        r[15] = sum_u8(&r[5..15]);
        assert_eq!(sony_parts(&r, tid, true), None);
        assert_eq!(
            sony_parts(&r, tid, false).unwrap().left.unwrap().battery,
            64
        );
    }

    #[test]
    fn gm01_and_maxwell_do_not_promote_placeholders() {
        let mut r = report_with_prefix::<54>(&[0x4B, 0x80, 0x27, 6, 0, 0, 0, 0, 1, 72]);
        assert_eq!(moondrop_level(&r), Some(Some(72)));
        r[9] = 101;
        assert_eq!(moondrop_level(&r), None);
        r[8] = 0;
        assert_eq!(moondrop_level(&r), Some(None));
        r[3] = 51;
        assert_eq!(moondrop_level(&r), None);
        let mut usb = report_with_prefix::<62>(&[7, 4, 3, 0xD6, 12, 0, 0, 57]);
        usb[16..21].copy_from_slice(&[0xD6, 12, 0, 0, 98]);
        assert_eq!(maxwell_level(&usb), Some(57));
        usb[16..21].fill(0);
        usb[7] = 0;
        assert_eq!(maxwell_level(&usb), None);
        usb[0] = 6;
        usb[7] = 43;
        assert_eq!(maxwell_level(&usb), None);
    }
}
