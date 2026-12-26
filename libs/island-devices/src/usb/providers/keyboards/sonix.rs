use super::*;

// HidHandle::write 按描述符补零。末尾的 01 是设备信息传输的结束标记。
const FIRST: &[u8] = &[0, 0xAA, 0x10, 0x18];
const INFO48: &[u8] = &[0, 0xAA, 0x10, 0x30, 0, 0, 0, 1];
const INFO56: &[u8] = &[0, 0xAA, 0x10, 0x38, 0, 0, 0, 1];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Protocol {
    Status,
    StatusOrInfo,
    FirstPage,
    F87,
    F99,
    Ak980(u8),
    X87,
    Nut,
    GenericFef9,
}

// 发现阶段只按明确的无线产品串命名。双接口才能识别的通用名称留到查电量时判断。
pub(in crate::usb) fn receiver_name(pid: u16, product: &str) -> Option<&'static str> {
    model(pid, product, Some(3), 33, false).map(|(name, _)| name)
}

fn model(
    pid: u16,
    product: &str,
    iface: Option<u8>,
    size: usize,
    dual: bool,
) -> Option<(&'static str, Protocol)> {
    use Protocol::*;
    // 05AC:024F 同时用于有线键盘。INFI100 和通用 Dongle 的备用查询要额外证明 MI_04。
    let entry = match (pid, iface, size) {
        (0x024F, Some(3), 33) => match product {
            "F99 MAX Dongle" => ("狼蛛 F99 MAX", F99),
            "GS3108T-PRO 2.4G" => ("GANSS GS3108T Pro", StatusOrInfo),
            "GS3075T 2.4G" => ("GANSS GS3075T", StatusOrInfo),
            "VK99Pro Wireless Receiver" => ("瓦尔基里 VK99 Pro", Status),
            "VK 75 Wireless Receiver" => ("瓦尔基里 VK75", StatusOrInfo),
            "VK-87 Wireless Receiver" => ("瓦尔基里 VK-87", StatusOrInfo),
            "LT95PRO-2.4G" => ("狼途 LT95 Pro", StatusOrInfo),
            "LT75PRO-2.4G" => ("狼途 LT75 Pro", StatusOrInfo),
            "PD100M 2.4G" => ("PD100M", StatusOrInfo),
            "T88-2.4G" => ("狼途 T88", StatusOrInfo),
            "KB98 Dongle" => ("狼蛛 F-NB98", StatusOrInfo),
            "2.4G Wireless Keyboard" | "2.4G Dongle" if dual => {
                ("Sonix 2.4G 无线键盘", StatusOrInfo)
            }
            "2.4G Dongle" => ("Sonix 2.4G 无线键盘", Status),
            _ => return None,
        },
        (0xE487, Some(1 | 2), 33) if product == "RK2.4G Dongle" => ("RK R87", Status),
        (0x8039, Some(2), 65) if product == "AK980 PRO" => ("黑爵 AK980 PRO", Ak980(0)),
        (0xFEFE, Some(3), 33 | 65) => match product {
            "AJAZZ AK980 PRO 2.4G" => ("黑爵 AK980 PRO", Ak980(2)),
            "2.4G Dongle" => ("前行者 X87", X87),
            s if size == 33 && s.eq_ignore_ascii_case("MINI 60 HE PRO Dongle") => {
                ("狼蛛 MINI 60 HE PRO", FirstPage)
            }
            s if size == 33 && s.eq_ignore_ascii_case("Langtu T87-2.4G") => ("狼途 T87", FirstPage),
            _ => return None,
        },
        (0xFEFC, Some(2 | 3), 33) => match product.to_ascii_lowercase().as_str() {
            s if s.starts_with("aula f87prov2") && s.ends_with(" dongle") => {
                ("狼蛛 F87 Pro V2", F87)
            }
            "mini60he max dongle" => ("狼蛛 MINI60HE MAX", FirstPage),
            "aula nova98 dongle" if iface == Some(3) => ("狼蛛 NOVA98", FirstPage),
            "t87ultra-2.4g" if iface == Some(3) => ("狼途 T87 Ultra", FirstPage),
            _ => return None,
        },
        (0xFEFA, Some(3), 65) if product == "NUT21 2.4G Wireless" => ("WEIKAV NUT21", Nut),
        (0xFEF9, Some(3), 33 | 65) if product == "2.4G Dongle" => {
            ("Sonix 2.4G 无线键盘", GenericFef9)
        }
        (0xFEF9, _, 65) => match product {
            "NUT75 2.4G" => ("WEIKAV NUT75", Nut),
            "NUT87 2.4G" => ("WEIKAV NUT87", Nut),
            "JZ990 Pro" => ("京造 JZ990 Pro", Nut),
            "VEGA108 2.4G" => ("VEGA108", Nut),
            "T87Ultra-2.4G" | "T87UItra-2.4G" => ("狼途 T87 Ultra", Nut),
            _ => return None,
        },
        _ => return None,
    };
    Some(entry)
}

fn status_request() -> [u8; 33] {
    let mut request = [0; 33];
    request[1..3].copy_from_slice(&[0x20, 1]);
    request[32] = 0x21;
    request
}

fn status(raw: &[u8]) -> Option<u8> {
    let data = payload(raw, 33)?;
    (data.starts_with(&[0x20, 1, 0])
        && (1..=100).contains(&data[3])
        && sum_u8(&data[..31]) == data[31])
        .then_some(data[3])
}

fn info_level(raw: &[u8], size: usize, protocol: Protocol) -> Option<u8> {
    let data = payload(raw, size)?;
    if !matches!(size, 33 | 65)
        || !data.starts_with(&[0x55, 0x10])
        || data[3..5] != [0, 0]
        || !(1..=100).contains(&data[25])
    {
        return None;
    }
    let id = &data[12..16];
    let valid = match protocol {
        // X87 的长度位也可能是类型，必须核对厂商 2、型号 5 和无线模式。
        Protocol::X87 => data[20..25] == [2, 0, 5, 0, 2],
        // 同一固件的有线口和无线口分别报告 workMode 0 和 2。
        Protocol::Ak980(mode) => id == [0x45, 0x0C, 0x39, 0x80] && data[24] == mode,
        Protocol::F87 => data[2] == 24 && matches!(id, [0xA6, 0x38, 0x12 | 0x38 | 0x47, 0x27]),
        Protocol::F99 => data[2] == 24 && id == [0x45, 0x0C, 0x0A, 0x80] && data[26] <= 1,
        // 部分 65B 固件只返回命令头和数据，不回显请求长度。
        Protocol::Nut | Protocol::GenericFef9 if size == 65 => matches!(data[2], 0 | 48 | 56),
        _ => data[2] == 24,
    };
    valid.then_some(data[25])
}

fn final_page(raw: &[u8], length: u8, offset: u8, end: u8) -> bool {
    payload(raw, 33).is_some_and(|data| data.starts_with(&[0x55, 0x10, length, offset, 0, 0, end]))
}

fn fef9_end(raw: &[u8]) -> bool {
    // 末段可能只重复上一段的确认；电量始终来自已核实的首段。
    final_page(raw, 8, 48, 1) || final_page(raw, 24, 24, 0)
}

fn x87_fallback(raw: Option<&[u8]>, size: usize) -> bool {
    size == 33
        && raw.is_none_or(|r| {
            payload(r, 33).is_some_and(|d| {
                d.starts_with(&[0x55, 0x10]) && d[3..5] == [0, 0] && d[20..25] == [0; 5]
            })
        })
}

pub(super) fn query(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = match receiver.pid {
        0x8039 => unique(receiver, (0xFF68, 0x0061), &[]),
        0xFEFC => unique(receiver, (0xFF80, 1), &[]),
        0xE487 => unique(receiver, FF60, &[1, 2]),
        0x024F | 0xFEFE => unique(receiver, FF60, &[3]),
        _ => unique(receiver, FF60, &[]),
    }?;
    let size = col.input_len;
    if !matches!(size, 33 | 65) || !unnumbered(col, size) {
        return None;
    }
    let dual = receiver.pid == 0x024F
        && unique(receiver, FF60, &[4])
            .is_some_and(|s| s.product == col.product && unnumbered(s, 65));
    let (mut name, protocol) = model(receiver.pid, &col.product, col.interface, size, dual)?;
    if matches!(receiver.pid, 0x024F | 0xFEFE)
        && receiver.collections.iter().any(|s| {
            (s.vid, s.pid, s.usage_page, s.usage) == (col.vid, col.pid, col.usage_page, col.usage)
                && s.product != col.product
        })
    {
        return None;
    }
    if any_keyboard_key_pressed() {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let mut ask = |cmd: &[u8]| ask(&mut handle, batch, cmd);
    let level = match protocol {
        Protocol::X87 => {
            let raw = ask(&[0, 0xAA, 0x10, 24, 0, 0, 0, 1])?;
            if x87_fallback(raw.as_deref(), size) {
                name = "前行者 X87 Pro";
                status(&ask(&status_request())??)?
            } else {
                info_level(&raw?, size, protocol)?
            }
        }
        Protocol::Status | Protocol::StatusOrInfo | Protocol::Ak980(_) if size == 33 => {
            // 有回复却为休眠回显、坏校验或外来帧时终止，不能据此切换查询。
            match ask(&status_request())? {
                Some(raw) => status(&raw)?,
                None if protocol != Protocol::Status => info_level(&ask(FIRST)??, size, protocol)?,
                None => return None,
            }
        }
        _ if size == 65 => {
            let raw = match ask(INFO48)? {
                None if protocol == Protocol::GenericFef9 => ask(INFO56)??,
                other => other?,
            };
            info_level(&raw, size, protocol)?
        }
        _ => {
            let level = info_level(&ask(FIRST)??, size, protocol)?;
            // F99 必须确认第二页的终止标记；FEF9 的 56 字节信息则分为 24+24+8。
            if protocol == Protocol::F99 {
                let end = ask(&[0, 0xAA, 0x10, 24, 24, 0, 0, 1])??;
                if !final_page(&end, 24, 24, 1) {
                    return None;
                }
            } else if protocol == Protocol::GenericFef9 {
                let mid = ask(&[0, 0xAA, 0x10, 24, 24])??;
                if !final_page(&mid, 24, 24, 0) {
                    return None;
                }
                let end = ask(&[0, 0xAA, 0x10, 8, 48, 0, 0, 1])??;
                if !fef9_end(&end) {
                    return None;
                }
            }
            level
        }
    };
    Some(UsbReading::named(name, Kind::Keyboard, level, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_ids_require_product_interface_and_siblings() {
        assert!(model(0x024F, "2.4G Wireless Keyboard", Some(3), 33, false).is_none());
        assert!(model(0x024F, "2.4G Wireless Keyboard", Some(3), 33, true).is_some());
        assert_eq!(
            model(0x024F, "2.4G Dongle", Some(3), 33, false).unwrap().1,
            Protocol::Status
        );
        assert_eq!(
            model(0x024F, "2.4G Dongle", Some(3), 33, true).unwrap().1,
            Protocol::StatusOrInfo
        );
        assert!(model(0x024F, "Apple Keyboard", Some(3), 33, true).is_none());
        assert!(model(0xE487, "RK2.4G Dongle", Some(2), 33, false).is_some());
        assert!(model(0xE487, "RK2.4G Dongle", Some(4), 33, false).is_none());
        assert!(model(0xFEFA, "NUT21 2.4G Wireless", Some(3), 65, false).is_some());
        assert!(model(0xFEFA, "NUT75 2.4G", Some(3), 65, false).is_none());
        assert!(model(0xFEFC, "MINI60HE MAX Dongle", Some(2), 33, false).is_some());
        assert!(model(0xFEFC, "AULA NOVA98 Dongle", Some(2), 33, false).is_none());
        assert!(model(0xFEFE, "MINI 60 HE Pro Dongle", Some(3), 33, false).is_some());
        assert!(model(0xFEFE, "AJAZZ AK980 PRO 2.4G", Some(4), 65, false).is_none());
    }

    #[test]
    fn sonix_needs_sum_and_nonzero_level() {
        let mut r = status_request();
        assert_eq!(status(&r), None);
        r[4] = 56;
        r[30] = 220;
        r[32] = sum_u8(&r[1..32]);
        assert_eq!(status(&r), Some(56));
        r[10] = 7;
        assert_eq!(status(&r), None);
        assert_eq!(status(&r[..9]), None);
    }

    #[test]
    fn firmware_and_page_echoes_do_not_cross_models() {
        let mut r = [0; 33];
        r[1..4].copy_from_slice(&[0x55, 0x10, 24]);
        r[13..17].copy_from_slice(&[0x45, 0x0C, 0x0A, 0x80]);
        r[26] = 61;
        assert_eq!(info_level(&r, 33, Protocol::F99), Some(61));
        assert_eq!(info_level(&r, 33, Protocol::Ak980(2)), None);
        r[27] = 2;
        assert_eq!(info_level(&r, 33, Protocol::F99), None);
        r[13..17].copy_from_slice(&[0xA6, 0x38, 0x47, 0x27]);
        assert_eq!(info_level(&r, 33, Protocol::F87), Some(61));
        r[4] = 24;
        assert_eq!(info_level(&r, 33, Protocol::F87), None);
        assert!(!final_page(&r, 24, 24, 1));
        assert!(fef9_end(&r));
        r[7] = 1;
        assert!(final_page(&r, 24, 24, 1));
        assert!(!fef9_end(&r));
        r[3..5].copy_from_slice(&[8, 48]);
        assert!(fef9_end(&r));
        assert!(!final_page(&r[..15], 24, 24, 1));
    }

    #[test]
    fn ak980_checks_link_and_nut_uses_info_page() {
        let mut r = [0; 65];
        r[1..4].copy_from_slice(&[0x55, 0x10, 48]);
        r[13..17].copy_from_slice(&[0x45, 0x0C, 0x39, 0x80]);
        r[26] = 72;
        assert_eq!(info_level(&r, 65, Protocol::Ak980(0)), Some(72));
        assert_eq!(info_level(&r, 65, Protocol::Ak980(2)), None);
        r[25] = 2;
        assert_eq!(info_level(&r, 65, Protocol::Ak980(2)), Some(72));
        assert_eq!(info_level(&r, 65, Protocol::Nut), Some(72));
        r[3] = 0;
        assert_eq!(info_level(&r, 65, Protocol::Nut), Some(72));
        r[26] = 0;
        assert_eq!(info_level(&r, 65, Protocol::Nut), None);
    }

    #[test]
    fn x87_status_fallback_requires_empty_identity() {
        let mut r = [0; 33];
        r[1..4].copy_from_slice(&[0x55, 0x10, 24]);
        assert!(x87_fallback(Some(&r), 33));
        assert!(!x87_fallback(None, 65));
        r[21..27].copy_from_slice(&[2, 0, 5, 0, 2, 36]);
        assert_eq!(info_level(&r, 33, Protocol::X87), Some(36));
        r[23] = 4;
        assert!(!x87_fallback(Some(&r), 33));
        assert_eq!(info_level(&r, 33, Protocol::X87), None);
    }
}
