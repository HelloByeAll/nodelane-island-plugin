use super::{
    Batch, Duration, FEATURE, INPUT, IO, Kind, UsbReading, UsbReceiver, input_data, percent,
    receive, report_len, unique,
};
use crate::usb::io::{any_keyboard_key_pressed, compx_checksum, sum_u8};

fn em901_reply(raw: &[u8], split: bool) -> Option<(u8, bool)> {
    if raw.len() < 8
        || !raw.starts_with(&[9, 4, 0])
        || (split && (raw.len() != 17 || sum_u8(raw) != 0x55))
    {
        return None;
    }
    let charging = raw[7] != 0;
    (raw[6] <= 100 && (raw[6] != 0 || charging)).then_some((raw[6], charging))
}

pub(super) fn em901(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let tx = unique(r, |c| (c.usage_page, c.usage) == (0xFF02, 2))?;
    if tx.feature_len != 17 || report_len(tx, FEATURE, 8)? != 17 {
        return None;
    }
    // 先判断同集合的 09；不能在它长度不符时降级到同父设备的另一条输入路径。
    let split = !tx.supports_input(9);
    let rx = if split {
        // 1074 的双集合 A950/CM610 Pro 布局已有查询，只补同集合的 EM901。
        if r.pid == 0x1074
            || tx.input_len > 4096
            || (tx.input_len != 0 && !(0..=255).any(|id| tx.supports_input(id)))
        {
            return None;
        }
        let rx = unique(r, |c| (c.usage_page, c.usage) == (0xFF01, 0))?;
        if tx.path == rx.path || rx.input_len != 17 {
            return None;
        }
        rx
    } else {
        tx
    };
    let length = report_len(rx, INPUT, 9)?;
    if length < 8 || (split && length != 17) {
        return None;
    }
    let mut sender = tx.open_read_write()?;
    let mut listener = if split {
        Some(rx.open_read_only()?)
    } else {
        None
    };
    let mut request = [0; 17];
    request[..2].copy_from_slice(&[8, 4]);
    request[16] = compx_checksum(&request[..16]);
    if !listener.as_ref().unwrap_or(&sender).flush_queue()
        || !sender.set_feature(batch, &request, IO)
    {
        return None;
    }
    let (level, charging) = receive(
        listener.as_mut().unwrap_or(&mut sender),
        batch,
        Duration::from_millis(500),
        8,
        |raw| em901_reply(input_data(raw, length, rx.input_len)?, split),
    )?;
    let name = match r.pid {
        0x1090 => "达尔优 EM901X",
        0x1125 => "Sharkoon Skiller SGM50W",
        _ => "达尔优 EM901",
    };
    Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)))
}

fn hs_reply(raw: &[u8], id: u8, slot: u8) -> Option<u8> {
    if raw.len() != 65 || raw[0] != id || raw[1] != (slot | 2) || raw[3..5] != [7, 0x80] {
        return None;
    }
    // 有的固件直接回百分比，未声明上限；按比例报告时要核对分母和范围。
    let level = u16::from(percent(raw[8])?);
    let maximum = if raw[9] == 0 { 100 } else { u16::from(raw[9]) };
    (level <= maximum && maximum <= 100).then_some(((level * 100 + maximum / 2) / maximum) as u8)
}

pub(super) fn hs(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let (name, kind, interface, id, slot) = match r.pid {
        0x1131 => ("达尔优 A980 Pro", Kind::Mouse, Some(1), 0x0A, 0x10),
        0x1148 => ("达尔优 A980 Pro", Kind::Mouse, None, 0x0A, 0),
        0x0037 => ("达尔优 2.4G 键盘", Kind::Keyboard, Some(3), 0, 0x10),
        0x0042 => ("达尔优 EK75", Kind::Keyboard, Some(3), 0, 0x10),
        0x0046 => ("达尔优 EK75 Pro", Kind::Keyboard, None, 0x0A, 0),
        0x0211 => ("达尔优 Flex 87", Kind::Keyboard, Some(1), 0x0A, 0x10),
        _ => return None,
    };
    let c = unique(r, |c| {
        (c.usage_page, c.usage) == (0x0C, 1) && (interface.is_none() || interface == c.interface)
    })?;
    if c.feature_len != 65
        || (kind == Kind::Keyboard && any_keyboard_key_pressed())
        || (r.pid == 0x0211 && c.col != Some(9))
        || (r.pid == 0x0037
            && c.product_lower() == "usb 2.4g receiver"
            && (c.input_len, c.output_len) == (0, 0))
    {
        return None;
    }
    // EK75 MI_03 有只含常量的无编号 Feature，仅放行唯一、已核实的接收器布局。
    let ek75_constant = r.pid == 0x0042
        && c.product_lower() == "usb 2.4g receiver"
        && c.has_constant_only_feature()
        && !(1..=255).any(|n| c.supports_feature(n));
    if !ek75_constant && report_len(c, FEATURE, id)? != 65 {
        return None;
    }
    let mut h = c.open_read_write()?;
    // 接收器转发需要时间，且 A980 Pro 有线版偶尔拒收；仅对此状态请求做有限重试。
    for _ in 0..3 {
        if !h.set_feature(batch, &[id, slot, 3, 7, 0x80], IO) {
            if r.pid == 0x1148 && batch.sleep(Duration::from_millis(50)) {
                continue;
            }
            return None;
        }
        if !batch.sleep(Duration::from_millis(60)) {
            return None;
        }
        let raw = h.get_feature(batch, id, IO)?;
        if raw.len() != 65 {
            return None;
        }
        if raw[1] & 0x0F == 2 {
            return Some(UsbReading::named(
                name,
                kind,
                hs_reply(&raw, id, slot)?,
                None,
            ));
        }
        if !batch.sleep(Duration::from_millis(40)) {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn em901_split_needs_checksum_and_zero_status() {
        let mut f = [0; 17];
        f[..2].copy_from_slice(&[9, 4]);
        f[6] = 73;
        f[16] = compx_checksum(&f[..16]);
        assert_eq!(em901_reply(&f, true), Some((73, false)));
        f[6] -= 1;
        assert_eq!(em901_reply(&f, true), None);
        assert_eq!(em901_reply(&f[..8], false), Some((72, false)));
        f[2] = 1;
        assert_eq!(em901_reply(&f, false), None);
        f[2] = 0;
        f[6] = 0;
        assert!(em901_reply(&f, false).is_none());
    }

    #[test]
    fn hs_checks_report_slot_completion_and_scale() {
        let mut f = [0; 65];
        f[..5].copy_from_slice(&[10, 0x12, 3, 7, 0x80]);
        f[8..10].copy_from_slice(&[7, 10]);
        assert_eq!(hs_reply(&f, 10, 16), Some(70));
        assert_eq!(hs_reply(&f, 10, 0), None);
        assert_eq!(hs_reply(&f, 0, 16), None);
        f[9] = 0;
        assert_eq!(hs_reply(&f, 10, 16), Some(7));
        f[9] = 6;
        assert_eq!(hs_reply(&f, 10, 16), None);
        f[1] = 0x10;
        f[9] = 100;
        assert_eq!(hs_reply(&f, 10, 16), None);
        f[0] = 0;
        f[1] = 0x12;
        assert_eq!(hs_reply(&f, 0, 16), Some(7));
        assert_eq!(hs_reply(&f[..64], 0, 16), None);
    }
}
