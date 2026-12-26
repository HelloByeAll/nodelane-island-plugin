use super::{
    Batch, Duration, INPUT, IO, Instant, Kind, OUTPUT, UsbReading, UsbReceiver, hid_path,
    input_data, report_len, unique,
};

fn payload(report: &[u8], maximum: usize) -> Option<&[u8]> {
    // 中继头 07 len 80 和普通小端长度头 07 len 00 共用相同的 59 字节数据区。
    let report = input_data(report, 62, maximum)?;
    if report[0] != 7 || !matches!(report[2], 0 | 0x80) || !(1..=59).contains(&report[1]) {
        return None;
    }
    report.get(3..3 + usize::from(report[1]))
}

fn race_frames(stream: &mut Vec<u8>) -> Option<Option<(u8, bool)>> {
    let mut pos = 0;
    while stream.len() - pos >= 4 {
        let bytes = &stream[pos..];
        let size = 4 + usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        if !matches!(bytes[0], 5 | 0x15)
            || !matches!(bytes[1], 0x5B | 0x5D)
            || !(6..=4096).contains(&size)
        {
            pos += 1;
            continue;
        }
        let Some(frame) = bytes.get(..size) else {
            break;
        };
        pos += size;
        // 短 ACK、其他命令和真正的电量答复可在同一报告内，完整帧也可能跨报告。
        if frame.len() < 11 || frame[4..6] != [0xCF, 0x30] {
            continue;
        }
        if frame[10] == 0 {
            return Some(None);
        }
        if frame[7] <= 1 && frame[8] <= 100 {
            return Some(Some((frame[8], frame[7] == 1)));
        }
    }
    stream.drain(..pos);
    None
}

pub(super) fn infinity97(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = unique(r, |c| (c.usage_page, c.usage) == (0xFF13, 1))?;
    if c.product.trim() != "AM Infinity .97"
        || !hid_path(&c.path, r.vid, r.pid, None)
        || report_len(c, INPUT, 7)? != 62
        || report_len(c, OUTPUT, 6)? != 62
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    // 80 只寻址鼠标；不读底座电量，不访问另两个升级集合。
    if !h.flush_queue() || !h.write(batch, &[6, 6, 0x80, 5, 0x5A, 2, 0, 0xCF, 0x30], IO) {
        return None;
    }
    let mut last_snapshot = None;
    let mut stream = Vec::new();
    let end = Instant::now() + Duration::from_millis(1200);
    let step = Duration::from_millis(20);
    // 最多 40 × 59 字节，避免无界拼接。部分固件只响应 GET_INPUT_REPORT。
    for _ in 0..40 {
        let remaining = end.checked_duration_since(Instant::now())?;
        let interrupt = h.read_raw(batch, step.min(remaining));
        let raw = match interrupt {
            Some(raw) => raw,
            None => {
                batch.remaining()?;
                let wait = end.checked_duration_since(Instant::now())?.min(step);
                let Some(snapshot) = h.get_input_report(batch, 7, wait) else {
                    continue;
                };
                if last_snapshot.as_ref() == Some(&snapshot) {
                    continue;
                }
                last_snapshot = Some(snapshot.clone());
                snapshot
            }
        };
        let Some(chunk) = payload(&raw, c.input_len) else {
            continue;
        };
        stream.extend_from_slice(chunk);
        if let Some(answer) = race_frames(&mut stream) {
            let (level, charging) = answer?;
            return Some(UsbReading::named(
                "怒喵 AM Infinity .97",
                Kind::Mouse,
                level,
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
    fn race_reassembles_after_noise_and_ack() {
        let mut stream = vec![0xFF, 5, 0x5B, 3, 0, 0xCF, 0x30, 1, 0x15, 0x5D, 7, 0];
        assert_eq!(race_frames(&mut stream), None);
        assert_eq!(stream.len(), 4);
        stream.extend_from_slice(&[0xCF, 0x30, 0, 1, 41, 88, 1]);
        assert_eq!(race_frames(&mut stream), Some(Some((41, true))));
        stream[10] = 0;
        assert_eq!(race_frames(&mut stream), Some(None));
        stream[10] = 1;
        stream[7] = 3;
        assert_eq!(race_frames(&mut stream), None);
        assert!(stream.is_empty());
    }

    #[test]
    fn race_reports_validate_relay_and_inner_length() {
        let mut f = [0; 62];
        f[..6].copy_from_slice(&[7, 3, 0x80, 0x15, 0x5D, 7]);
        assert_eq!(payload(&f, 62), Some(&f[3..6]));
        f[2] = 0;
        assert_eq!(payload(&f, 80), Some(&f[3..6]));
        f[2] = 1;
        assert!(payload(&f, 62).is_none());
        f[2] = 0;
        f[1] = 60;
        assert!(payload(&f, 62).is_none());
        assert!(payload(&f[..2], 62).is_none());
    }
}
