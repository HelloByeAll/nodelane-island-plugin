use super::*;

// HidP 的 FeatureReportByteLength 是集合最大值，只有一个报告时才可直接当作该 ID 的长度。
fn sole_feature(col: &Collection, id: u8, size: usize) -> bool {
    col.feature_len == size
        && col.supports_feature(id)
        && (0..=u8::MAX).all(|other| other == id || !col.supports_feature(other))
}

fn lingbao(report: &[u8]) -> Option<u8> {
    // 充电时 flag=1 携带占位值；02/00 表示接收器已长时间没有收到鼠标上报。
    (report.len() == 33
        && report[0] == 0x0F
        && &report[7..11] == b"M536"
        && &report[13..15] == b"LX"
        && (report[3], report[21]) != (2, 0)
        && report[19] == 0
        && (1..=100).contains(&report[18]))
    .then(|| report[18])
}

fn ikbc(report: &[u8]) -> Option<u8> {
    match report {
        // 接收器缓存的是原始电量，新电池可能超过 100；高位为 1 的值无效。
        [0 | 6, 0, 0, 0, 0, 0, 0, level @ 1..=127] => Some((*level).min(100)),
        _ => None,
    }
}

fn shine(report: &[u8], id: u8) -> Option<u8> {
    match report {
        [echo, 0, level @ 0..=100, 100, ..] if report.len() == 65 && *echo == id => Some(*level),
        _ => None,
    }
}

pub(super) fn read(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let (name, kind, level) = match receiver.vid {
        0x088D => {
            let c = unique(receiver, (0xFF00, 1), &[])?;
            if c.interface != Some(1)
                || c.product != "Wireless-Receiver"
                || !sole_feature(c, 0x0F, 33)
            {
                return None;
            }
            let report = c.open_metadata()?.get_feature(batch, 0x0F, WRITE)?;
            ("Lingbao M1 Pro", Kind::Mouse, lingbao(&report)?)
        }
        0x1A81 => {
            let c = unique(receiver, (0xFF02, 2), &[])?;
            if c.interface != Some(1)
                || (c.input_len, c.output_len) != (0, 0)
                || !sole_feature(c, 6, 8)
            {
                return None;
            }
            let report = c.open_metadata()?.get_feature(batch, 6, WRITE)?;
            ("iKBC W200 / W210", Kind::Keyboard, ikbc(&report)?)
        }
        0x3151 => {
            let c = unique(receiver, (0xFFFF, 2), &[])?;
            if c.interface != Some(2)
                || c.product != "Veekos 2.4G Wireless Keyboard"
                || (c.input_len, c.output_len, c.feature_len) != (0, 0, 65)
            {
                return None;
            }
            // 与 MonsGeek 共用 PID。只读描述符列出的状态页，不试探其他 ID。
            let id = if sole_feature(c, 0x83, 65) {
                0x83
            } else if sole_feature(c, 0, 65) {
                0
            } else {
                return None;
            };
            let report = c.open_metadata()?.get_feature(batch, id, WRITE)?;
            ("Veekos Shine 60", Kind::Keyboard, shine(&report, id)?)
        }
        _ => return None,
    };
    Some(UsbReading::named(name, kind, level, None))
}

const YC300: [u8; 9] = [0, 0x83, 0, 0, 0, 0, 0, 0, 0x7C];

#[derive(Debug, PartialEq)]
enum Yzw {
    Waiting,
    Online(u8, Option<bool>),
}

fn yc300(report: &[u8]) -> Option<Yzw> {
    let data = payload(report, 65)?;
    // 只有完整的全零页或请求回显允许继续等待；休眠页可能仍保留上次电量。
    if data.iter().all(|&b| b == 0)
        || report
            .strip_prefix(&YC300)
            .is_some_and(|rest| rest.iter().all(|&b| b == 0))
    {
        return Some(Yzw::Waiting);
    }
    match data {
        [_, level @ 1..=100, charge, 1, 0, 1, ..] => Some(Yzw::Online(*level, Some(*charge != 0))),
        _ => None,
    }
}

fn legacy(report: &[u8]) -> Option<Yzw> {
    match payload(report, 65)? {
        // 旧版只有读就绪和写完成标志。DK67 可能仅置后者，离线位必须清零。
        [ready @ 0..=1, level @ 1..=100, 0, done @ 0..=1, ..] if ready | done != 0 => {
            Some(Yzw::Online(*level, None))
        }
        _ => None,
    }
}

fn poll_feature(handle: &mut HidHandle, batch: &Batch) -> Option<Vec<u8>> {
    batch.sleep(Duration::from_millis(20)).then_some(())?;
    handle.get_feature(batch, 0, WRITE)
}

fn yzw_status(handle: &mut HidHandle, batch: &Batch) -> Option<Yzw> {
    if !handle.set_feature(batch, &YC300, WRITE) {
        return None;
    }
    for _ in 0..4 {
        let status = yc300(&poll_feature(handle, batch)?)?;
        if status != Yzw::Waiting {
            return Some(status);
        }
    }
    // 四次均为零页/回显才查询旧版无线状态 FD。仅 AA 55 确认后可读 FB，绝不发 Output。
    if !handle.set_feature(batch, &[0, 0xFD], WRITE) {
        return None;
    }
    for _ in 0..4 {
        let reply = poll_feature(handle, batch)?;
        if payload(&reply, 65)?.starts_with(&[0xAA, 0x55]) {
            if !handle.set_feature(batch, &[0, 0xFB], WRITE) {
                return None;
            }
            for _ in 0..4 {
                let reply = poll_feature(handle, batch)?;
                if !reply.iter().all(|&b| b == 0) && !reply.starts_with(&[0, 0xAA, 0x55]) {
                    return legacy(&reply);
                }
            }
            return None;
        }
    }
    None
}

pub(super) fn yzw(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, (1, 6), &[0])?;
    if !sole_feature(col, 0, 65) || any_keyboard_key_pressed() {
        return None;
    }
    // 系统独占键盘的输入通道，Feature IOCTL 用零访问权限的句柄即可。
    let Yzw::Online(level, charging) = yzw_status(&mut col.open_metadata()?, batch)? else {
        return None;
    };
    Some(UsbReading::single(level, charging).with_kind(Kind::Keyboard))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lingbao_rejects_placeholder_and_foreign_firmware() {
        let mut report = [0; 33];
        report[0] = 0x0F;
        report[7..11].copy_from_slice(b"M536");
        report[13..15].copy_from_slice(b"LX");
        report[18] = 37;
        assert_eq!(lingbao(&report), Some(37));
        report[19] = 1;
        assert_eq!(lingbao(&report), None);
        report[19] = 0;
        report[3] = 2;
        assert_eq!(lingbao(&report), None);
        report[21] = 1;
        report[14] = b'Z';
        assert_eq!(lingbao(&report), None);
        assert_eq!(lingbao(&report[..15]), None);
    }

    #[test]
    fn passive_pages_check_id_markers_and_ranges() {
        let mut page = [0; 65];
        page[..4].copy_from_slice(&[0x83, 0, 17, 100]);
        assert_eq!(shine(&page, 0x83), Some(17));
        assert_eq!(shine(&page, 0), None);
        page[0] = 0;
        assert_eq!(shine(&page, 0), Some(17));
        page[2] = 0;
        assert_eq!(shine(&page, 0), Some(0));
        page[3] = 0;
        assert_eq!(shine(&page, 0), None);
        assert_eq!(ikbc(&[0, 0, 0, 0, 0, 0, 0, 43]), Some(43));
        for (raw, level) in [(0, None), (76, Some(76)), (127, Some(100)), (128, None)] {
            assert_eq!(ikbc(&[6, 0, 0, 0, 0, 0, 0, raw]), level);
        }
        assert_eq!(ikbc(&[6, 0, 0, 1, 0, 0, 0, 80]), None);
    }

    #[test]
    fn only_known_wait_pages_permit_yzw_fallback() {
        let mut r = [0; 65];
        assert_eq!(yc300(&r), Some(Yzw::Waiting));
        r[..YC300.len()].copy_from_slice(&YC300);
        assert_eq!(yc300(&r), Some(Yzw::Waiting));
        r[63] = 1;
        assert_eq!(yc300(&r), None);
        r.fill(0);
        r[2] = 74;
        assert_eq!(yc300(&r), None);
        r[4..7].copy_from_slice(&[1, 0, 1]);
        assert_eq!(yc300(&r), Some(Yzw::Online(74, Some(false))));
        assert_eq!(legacy(&r), Some(Yzw::Online(74, None)));
        r[3] = 1;
        assert_eq!(yc300(&r), Some(Yzw::Online(74, Some(true))));
        assert_eq!(legacy(&r), None);
        assert_eq!(yc300(&r[..9]), None);
    }
}
