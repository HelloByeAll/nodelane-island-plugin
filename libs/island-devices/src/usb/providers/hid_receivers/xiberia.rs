use super::{Batch, Duration, Instant, Kind, UsbReading, UsbReceiver, process_running, unique};

const LEGACY: [u8; 3] = [0x55, 0x65, 0];
const POWER: [u8; 3] = [0x55, 0x65, 1];
const STATUS: [u8; 3] = [0x55, 0x10, 1];
const ACTIONS: &[[u8; 3]] = &[LEGACY, POWER, STATUS];

fn commands(vid: u16, pid: u16, product: &str) -> Option<(&'static str, &'static [[u8; 3]])> {
    // C001 和 10D6:4801 由多款设备共用；只按 HID 集合自身的完整产品串分流。
    match (vid, pid, product) {
        (0x36F9, 0xF001, "xiberia t10 wireless") => Some(("XIBERIA T10", &[STATUS, LEGACY])),
        (0x36F9, 0xF002, "xiberia k06s wireless") => Some(("XIBERIA K06S", &[LEGACY])),
        (0x36F9, 0xF008, _) => Some(("XIBERIA T7", &[LEGACY])),
        (0x36F9, 0xF016, "xiberia k03s") => Some(("XIBERIA K03S", &[LEGACY, POWER])),
        (0x36F9, 0xC001, "xiberia k03s wireless 7.1") => Some(("XIBERIA K03S", &[POWER])),
        (0x36F9, 0xC001, "k02s pro") => Some(("XIBERIA K02S Pro", &[POWER])),
        (0x36F9, 0xC001, "k05s") => Some(("XIBERIA K05S", &[POWER])),
        (0x36F9, 0xC001, "xiberia s21 wireless 7.1") => Some(("XIBERIA S21", &[POWER])),
        (0x36F9, 0xF039, "s21gs") => Some(("XIBERIA S21GS", ACTIONS)),
        (0x36F9, 0xF009, "crociris t7 gt") => Some(("CROCIRIS T7 GT", ACTIONS)),
        (0x36F9, 0xC009, "xiberia k03s") | (0x10D6, 0x4801, "xiberia k03s") => {
            Some(("XIBERIA K03S", ACTIONS))
        }
        _ => None,
    }
}

fn decode(pid: u16, command: [u8; 3], raw: &[u8]) -> Option<(u8, Option<bool>)> {
    if raw.len() != 64 || (raw.starts_with(&command) && raw[3..].iter().all(|&b| b == 0)) {
        return None;
    }
    match command {
        STATUS if raw.starts_with(&STATUS) && raw[4] == 1 => {
            // 仅无线在线状态携带有效电量；高位没有充电含义。
            let level = raw[7] & 0x7F;
            (level <= 100).then_some((level, None))
        }
        LEGACY if raw.starts_with(&LEGACY) => {
            let level = raw[3];
            // T7 / K06S 有恒回 64 的固件；兼容 POWER 的接收器还可能报 00 1A（休眠）。
            if (level == 100 && matches!(pid, 0xF008 | 0xF002))
                || (level == 0x1A && matches!(pid, 0xF016 | 0xF039 | 0xF009 | 0xC009 | 0x4801))
            {
                return None;
            }
            (1..=100).contains(&level).then_some((level, None))
        }
        POWER if raw.starts_with(&[0x55, 0x65]) && (1..=100).contains(&raw[2]) => {
            // C001 接外电时 00/03 不带电量。04 只接受设备明确上报的 100%。
            let charging = match raw[3] {
                2 => Some(false),
                0 | 3 if pid != 0xC001 => Some(true),
                4 if raw[2] == 100 => (pid != 0xC001).then_some(true),
                _ => return None,
            };
            Some((raw[2], charging))
        }
        _ => None,
    }
}

pub(super) fn query(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let mut ff90 = receiver.collections.iter().filter(|c| {
        (c.vid, c.pid, c.usage_page, c.usage) == (receiver.vid, receiver.pid, 0xFF90, 1)
    });
    if ff90.nth(1).is_some() {
        return None;
    }
    let col = unique(receiver, |c| {
        if (c.usage, c.input_len, c.output_len) != (1, 64, 64) {
            return false;
        }
        match c.usage_page {
            // 部分固件只声明了常量输出，此时必须能证明唯一的 55 输入。
            0xFF90 if c.has_constant_only_output() => c.unique_input_id() == Some(0x55),
            0xFF90 => c.supports_pair(0x55, 0x55),
            // 旧款只允许双向均为 55 的 FF82，绝不写入伴生的 41 接口。
            0xFF82 if matches!(c.pid, 0xF001 | 0xF008 | 0xF016) => {
                !c.has_constant_only_output()
                    && c.unique_input_id() == Some(0x55)
                    && c.unique_output_id() == Some(0x55)
            }
            _ => false,
        }
    })?;
    let (name, requests) = commands(col.vid, col.pid, &col.product_lower())?;
    if process_running("xiberia hub.exe") || process_running("xiberia x hub.exe") {
        return None;
    }
    let mut handle = col.open_read_write()?;
    // 只在前一查询完全静默时尝试另一种已知读法；离线、回显、异常均不触发唤醒。
    for &command in requests {
        let _ = handle.flush_queue();
        if !handle.write(batch, &command, Duration::from_millis(300)) {
            return None;
        }
        let end = Instant::now() + Duration::from_millis(800);
        let mut received = false;
        for _ in 0..32 {
            let Some(raw) = handle.read_raw(batch, end.checked_duration_since(Instant::now())?)
            else {
                break;
            };
            received = true;
            if let Some((level, charging)) = decode(col.pid, command, &raw) {
                return Some(UsbReading::named(name, Kind::Headphones, level, charging));
            }
        }
        if received {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_ids_require_their_own_complete_product_name() {
        assert_eq!(commands(0x10D6, 0x4801, "xiberia k03s").unwrap().1, ACTIONS);
        assert_eq!(commands(0x36F9, 0xC001, "k05s").unwrap().1, &[POWER]);
        assert_eq!(
            commands(0x36F9, 0xF001, "xiberia t10 wireless").unwrap().1,
            &[STATUS, LEGACY]
        );
        for other in ["k02bs", "s21gs", "k01s", "xiberia k03s wireless 7.1", ""] {
            assert!(commands(0x10D6, 0x4801, other).is_none());
        }
        assert!(commands(0x36F9, 0xC001, "xiberia k03s").is_none());
        assert!(commands(0x36F9, 0xAA20, "xiberia k03s").is_none());
    }

    #[test]
    fn t10_rejects_wired_and_offline_levels_and_ignores_high_bit() {
        let mut frame = [0; 64];
        frame[..3].copy_from_slice(&STATUS);
        frame[7] = 0x80 | 62;
        for link in [0, 2, 0x81] {
            frame[4] = link;
            assert_eq!(decode(0xF001, STATUS, &frame), None);
        }
        frame[4] = 1;
        assert_eq!(decode(0xF001, STATUS, &frame), Some((62, None)));
        assert_eq!(decode(0xF001, STATUS, &frame[..8]), None);
        frame[7] = 0xFF;
        assert_eq!(decode(0xF001, STATUS, &frame), None);
    }

    #[test]
    fn power_replies_depend_on_model_and_do_not_fabricate_full_charge() {
        let mut frame = [0; 64];
        frame[..3].copy_from_slice(&POWER);
        assert_eq!(decode(0xF016, POWER, &frame), None);
        frame[2] = 36;
        frame[3] = 3;
        assert_eq!(decode(0xF016, POWER, &frame), Some((36, Some(true))));
        assert_eq!(decode(0xC001, POWER, &frame), None);
        frame[3] = 2;
        assert_eq!(decode(0xC001, POWER, &frame), Some((36, Some(false))));
        frame[3] = 4;
        assert_eq!(decode(0xC001, POWER, &frame), None);
        frame[2] = 100;
        assert_eq!(decode(0xC001, POWER, &frame), Some((100, None)));
        frame[3] = 0x1A;
        assert_eq!(decode(0xC001, POWER, &frame), None);
        frame[2] = 0;
        assert_eq!(decode(0xC009, LEGACY, &frame), None);
        frame[3] = 100;
        assert_eq!(decode(0xF008, LEGACY, &frame), None);
        frame[3] = 53;
        assert_eq!(decode(0xF008, LEGACY, &frame), Some((53, None)));
    }
}
