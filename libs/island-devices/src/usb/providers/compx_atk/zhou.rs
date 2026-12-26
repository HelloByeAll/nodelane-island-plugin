//! VGN ZHOU 的控制集合没有中断 OUT，电量请求必须走控制传输。

use super::*;

fn parse(raw: &[u8]) -> Option<u8> {
    if !(3..=64).contains(&raw.len())
        || !raw.starts_with(&[0x55, 0x65])
        || raw[2] > 100
        || (raw[2] == 1 && raw[3..].iter().all(|&b| b == 0))
    {
        return None;
    }
    Some(raw[2])
}

pub(super) fn query(r: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    // 同一设备另有媒体键 000C:0001；只打开唯一能证明 55 输入和 64 字节输出的控制集合。
    let (c, len) = unique_mapped_collection(&r.collections, |c| {
        if (c.vid, c.pid) != (0x372E, 0x10BB) || (c.usage_page, c.usage) != (0x0C, 1) {
            return None;
        }
        bolutek_input_len(c, 3)
    })?;
    hid_path_suffix(&c.path, 0x372E, 0x10BB)?;
    let mut input = c.open_read_only()?;
    if !input.flush_queue()
        || !c.open_write_only()?.set_output_report(
            batch,
            &atk_n9_v2_request(),
            Duration::from_millis(400),
        )
    {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(800);
    for _ in 0..24 {
        let raw = input.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
        if let Some(level) = report_data(&raw, len, c.input_len).and_then(parse) {
            return Some(vec![UsbReading::named(
                "VGN ZHOU",
                Kind::Headphones,
                level,
                None,
            )]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zhou_rejects_media_reports_and_padded_echo() {
        let control = r"\\?\HID#VID_372E&PID_10BB&MI_03&COL02#7&abc";
        assert!(hid_path_suffix(control, 0x372E, 0x10BB).is_some());
        assert!(hid_path_suffix(control, 0x372E, 0x10BA).is_none());
        assert!(hid_path_suffix(&control.replace("10BB", "10BB0"), 0x372E, 0x10BB).is_none());
        assert_eq!(parse(&[0x55, 0x65, 40]), Some(40));
        assert_eq!(parse(&[0x55, 0x65, 1, 2]), Some(1));
        assert_eq!(parse(&[0x55, 0x65, 101]), None);
        assert_eq!(parse(&[0x55, 0x65]), None);
        assert_eq!(parse(&[1, 0x65, 44]), None);
        assert_eq!(parse(&atk_n9_v2_request()), None);
    }
}
