//! Ninjutso Sora V2：同一集合同时声明长短两种 Feature 报告。

use super::{
    Batch, Collection, Duration, HidHandle, Kind, SORA_SPRIME_STATUS, UsbReading, UsbReceiver,
    reports, vendor_collection,
};
use windows::Win32::Devices::HumanInterfaceDevice::{HIDP_VALUE_CAPS, HidP_Feature};

const PROFILE: [u8; 8] = [5, 0x0D, 0, 0, 1, 0, 0, 0x16];

fn feature_sizes(caps: &[HIDP_VALUE_CAPS], length: usize) -> bool {
    // 最大长度只能说明长报告大小。分别核对 04 和 05 的数据位；缺字段、别名或其他 ID 均不推测。
    let mut bits = [0u64; 2];
    for cap in caps {
        if cap.IsAlias || !matches!(cap.ReportID, 4 | 5) {
            return false;
        }
        bits[usize::from(cap.ReportID - 4)] += u64::from(cap.BitSize) * u64::from(cap.ReportCount);
    }
    matches!(length, 74 | 704) && bits == [8 * (length as u64 - 1), 8 * 31]
}

fn proven_features(col: &Collection, length: usize) -> bool {
    if col.feature_len != length
        || col.number_feature_button_caps != 0
        || !col.supports_feature(4)
        || !col.supports_feature(5)
    {
        return false;
    }
    reports::values(col, HidP_Feature, col.number_feature_value_caps)
        .is_some_and(|fields| feature_sizes(&fields, length))
}

fn status(frame: &[u8], cable: bool) -> Option<(u8, bool)> {
    if frame.len() != 32
        || !frame.starts_with(&SORA_SPRIME_STATUS[..2])
        || frame[12] > 1
        || (!cable && frame[12] == 0)
        || frame[10] > 1
    {
        return None;
    }
    // 无线端必须在线。有线端在线位可为 0，但两者都要满电标记才能解释占位零值。
    match (frame[9], frame[11]) {
        (0 | 100, 1) => Some((100, false)),
        (level @ 1..=100, 0) => Some((level, frame[10] == 1)),
        _ => None,
    }
}

fn block_power(frame: &[u8], length: usize) -> Option<(u8, bool)> {
    if !matches!(length, 74 | 704)
        || frame.len() != length
        || frame[0] != 4
        || !(1..=100).contains(&frame[16])
        || frame[17] > 1
    {
        return None;
    }
    // 最后三字节依次为保留位和小端校验和；溢出时拒绝，不能取低 16 位。
    let sum: u32 = frame[..length - 3].iter().map(|&b| u32::from(b)).sum();
    let expected = u16::from_le_bytes([frame[length - 2], frame[length - 1]]);
    (sum == u32::from(expected)).then_some((frame[16], frame[17] == 1))
}

fn read_feature(
    handle: &mut HidHandle,
    batch: &Batch,
    request: &[u8],
    maximum: usize,
) -> Option<Vec<u8>> {
    // Win32 要求传入集合最大长度，HidHandle 会补零。仅在已逐 ID 验证后裁掉 05 的系统填充。
    let id = request[0];
    let timeout = Duration::from_millis(300);
    if !handle.set_feature(batch, request, timeout)
        || !batch.sleep(Duration::from_millis(if id == 5 { 15 } else { 90 }))
    {
        return None;
    }
    let mut frame = handle.get_feature(batch, id, timeout)?;
    if id == 5 {
        if frame.len() == maximum && frame[32..].iter().all(|&b| b == 0) {
            frame.truncate(32);
        }
        if frame.len() != 32 {
            return None;
        }
    }
    Some(frame)
}

pub(super) fn query(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let (name, length) = match receiver.pid {
        0xAE8A | 0xAE8C => ("Ninjutso Sora V2 8K", 74),
        0xAE11..=0xAE16 | 0xAE1C => ("Ninjutso Sora V2", 704),
        _ => return None,
    };
    let col = vendor_collection(receiver, 0xFFA0, 1)?;
    if col.product != name || !proven_features(col, length) {
        return None;
    }
    let (level, charging) = if matches!(receiver.pid, 0xAE1C | 0xAE11) {
        // 这一对只发 05/15，失败后不能转读配置块。
        if (col.interface, col.col, col.input_len, col.output_len) != (Some(1), Some(4), 0, 0)
            || !col.path.to_ascii_lowercase().starts_with(&format!(
                r"\\?\hid#vid_1915&pid_{:04x}&mi_01&col04#",
                receiver.pid
            ))
        {
            return None;
        }
        let frame = read_feature(
            &mut col.open_read_write()?,
            batch,
            &SORA_SPRIME_STATUS,
            length,
        )?;
        status(&frame, receiver.pid == 0xAE11)?
    } else {
        // 只读当前配置编号和对应块中的电量；仅完整的零编号回复可重试一次。
        let mut handle = col.open_read_write()?;
        let mut profile = read_feature(&mut handle, batch, &PROFILE, length)?[9];
        if profile == 0 {
            profile = read_feature(&mut handle, batch, &PROFILE, length)?[9];
            if profile == 0 {
                return None;
            }
        }
        let request = [4, 0x26, 0, 0, 1, 0, profile];
        block_power(&read_feature(&mut handle, batch, &request, length)?, length)?
    };
    Some(vec![UsbReading::named(
        name,
        Kind::Mouse,
        level,
        Some(charging),
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_proves_both_ids_independently() {
        let mut caps = [HIDP_VALUE_CAPS::default(); 2];
        caps[0].ReportID = 5;
        caps[0].BitSize = 8;
        caps[0].ReportCount = 31;
        caps[1].ReportID = 4;
        caps[1].BitSize = 8;
        caps[1].ReportCount = 73;
        assert!(feature_sizes(&caps, 74));
        assert!(!feature_sizes(&caps, 704));
        caps[1].ReportCount = 703;
        assert!(feature_sizes(&caps, 704));
        caps[0].ReportCount = 2;
        assert!(!feature_sizes(&caps, 704));
        assert!(!feature_sizes(&caps[1..], 704));
    }

    #[test]
    fn status_needs_link_and_explicit_full_flag() {
        let mut reply = [0; 32];
        reply[..5].copy_from_slice(&SORA_SPRIME_STATUS);
        assert_eq!(status(&reply, true), None);
        reply[9] = 64;
        reply[10] = 1;
        assert_eq!(status(&reply, true), Some((64, true)));
        assert_eq!(status(&reply, false), None);
        reply[12] = 1;
        assert_eq!(status(&reply, false), Some((64, true)));
        reply[9] = 0;
        assert_eq!(status(&reply, false), None);
        reply[11] = 1;
        assert_eq!(status(&reply, false), Some((100, false)));
        assert_eq!(status(&reply[..31], false), None);
        reply[9] = 17;
        assert_eq!(status(&reply, false), None);
    }

    #[test]
    fn both_block_formats_exclude_padding_and_reject_corruption() {
        for len in [74, 704] {
            let mut block = vec![0; len];
            block[0] = 4;
            block[16] = 31;
            block[17] = 1;
            block[len - 3] = 0xFE;
            block[len - 2] = 36;
            assert_eq!(block_power(&block, len), Some((31, true)));
            assert_eq!(block_power(&block[..len - 1], len), None);
            block[15] = 1;
            assert_eq!(block_power(&block, len), None);
        }
    }
}
