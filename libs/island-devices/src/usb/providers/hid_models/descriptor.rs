use super::{Collection, Protocol, Protocol::*, UsbReceiver};
use crate::usb::providers::reports;
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_REPORT_TYPE, HIDP_VALUE_CAPS, HidP_Feature as FEATURE, HidP_Input as INPUT,
    HidP_Output as OUTPUT,
};

impl Protocol {
    // Windows 无编号报告比载荷多一个 00；Feature 走独立的报告长度。
    pub(super) fn report_len(self) -> usize {
        match self {
            EweadnUsb | Delux => 33,
            Aw610m | Falchion | Rog | X7 | K330 => 65,
            EposRx | EposUsb => 107,
            Dareu => 17,
            Y95 => 520,
            _ => 64,
        }
    }

    pub(super) fn collection(self, receiver: &UsbReceiver) -> Option<&Collection> {
        let mut candidates = receiver
            .collections
            .iter()
            .filter(|c| (c.vid, c.pid) == (receiver.vid, receiver.pid) && self.matches(c));
        let col = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        // 集线器和仅声明常量输出的设备必须排除连描述符都不完整的第二个同用途集合。
        if (self == K330 || (self == AulaAudio && col.has_constant_only_output()))
            && receiver
                .collections
                .iter()
                .filter(|c| {
                    (c.vid, c.pid, c.usage_page, c.usage)
                        == (col.vid, col.pid, col.usage_page, col.usage)
                })
                .count()
                != 1
        {
            return None;
        }
        if self == K330 && col.version != 0x0111 {
            return None;
        }
        Some(col)
    }

    fn matches(self, c: &Collection) -> bool {
        let usage = (c.usage_page, c.usage);
        let len = self.report_len();
        let pair = |input, output| report(c, INPUT, input, len) && report(c, OUTPUT, output, len);
        if !product_matches(c.vid, c.pid, &c.product) {
            return false;
        }
        match self {
            Aw610m => {
                c.interface == Some(2)
                    && usage == (0xFF00, 1)
                    && (c.feature_len == 0 || (c.pid == 0x4EC0 && c.feature_len == 65))
                    && pair(0, 0)
            }
            Akko | Mx2 | Mx3 | K63 => usage == (0xFF1C, 0x92) && pair(4, 4),
            M50 => usage == (0xFFA0, 2) && pair(0xA1, 0xA0),
            EweadnUsb => usage == (0xFF02, 0) && pair(0, 0),
            Falchion | Rog => usage == (0xFF00, 1) && pair(0, 0),
            // CD28S 的值字段短于报告，只有双向各一个 ID 才能用集合上限确认长度。
            Cd28s => {
                c.interface == Some(1)
                    && usage == (0xFFB3, 1)
                    && c.feature_len == 0
                    && (c.input_len, c.output_len) == (64, 64)
                    && c.unique_input_id() == Some(5)
                    && c.unique_output_id() == Some(5)
            }
            EposRx | EposUsb => c.interface == Some(3) && usage == (0xFFFF, 1) && pair(1, 1),
            X7 => usage == (0xFF0A, 1) && pair(0, 0),
            Delux => usage == (0xFF00, 1) && report(c, FEATURE, 0x0C, len),
            Y95 => {
                c.interface == Some(1)
                    && usage == (0xFF02, 2)
                    && report(c, INPUT, 9, 8)
                    && report(c, FEATURE, 9, len)
            }
            Dareu => usage == (0xFF02, 2) && pair(8, 8),
            K330 => {
                c.interface == Some(2)
                    && usage == (0xFFC2, 2)
                    && c.manufacturer == "Hoksi Technology"
                    && c.input_len == len
                    && c.unique_input_id() == Some(0)
            }
            Ht6 => usage == (0xFF90, 1) && pair(0x55, 0x55),
            Hechi => {
                usage == (0xFFA0, 2)
                    && match c.output_len {
                        64 => {
                            report(c, OUTPUT, 0x0B, 64)
                                && (report(c, INPUT, 0x0A, 64) || report(c, INPUT, 0x0B, 64))
                        }
                        128 | 256 => report(c, INPUT, 0x0A, 64) && hechi_output(c),
                        _ => false,
                    }
            }
            Beiyin => usage == (0xFF00, 1) && report(c, FEATURE, 3, len),
            Ipi => c.interface == Some(3) && usage == (0xFF04, 1) && pair(8, 8),
            G9 => usage == (0xFFAB, 0) && report(c, INPUT, 0xAB, len),
            // 部分 C-Media 固件把 55 标为 Constant，HidP 不提供输出值字段。
            AulaAudio if c.has_constant_only_output() => {
                usage == (0xFF90, 1)
                    && (c.input_len, c.output_len) == (64, 64)
                    && c.unique_input_id() == Some(0x55)
                    && !(0..=255).any(|id| id != 0x55 && c.supports_output(id))
            }
            AulaAudio => usage == (0xFF90, 1) && pair(0x55, 0x55),
            AulaMouse => usage == (0xFFA8, 2) && pair(0x0A, 0x0B),
        }
    }
}

pub(super) fn report(c: &Collection, kind: HIDP_REPORT_TYPE, id: u8, len: usize) -> bool {
    let (max, supported): (_, fn(&Collection, u8) -> bool) = match kind {
        INPUT => (c.input_len, Collection::supports_input),
        OUTPUT => (c.output_len, Collection::supports_output),
        FEATURE => (c.feature_len, Collection::supports_feature),
        _ => return false,
    };
    if max != len || !supported(c, id) {
        return false;
    }
    // 集合长度只代表最长报告；多 ID 时须确认目标本身占满载荷。无编号报告不能混用 ID。
    if !(0..=255).any(|other| other != id && supported(c, other)) {
        return true;
    }
    if id == 0 {
        return false;
    }
    let count = match kind {
        INPUT => c.number_input_value_caps,
        OUTPUT => c.number_output_value_caps,
        _ => c.number_feature_value_caps,
    };
    count <= 32
        && reports::values(c, kind, count).is_some_and(|fields| byte_field(&fields, id, len))
}

pub(super) fn byte_field(fields: &[HIDP_VALUE_CAPS], id: u8, len: usize) -> bool {
    reports::array_len(fields, id) == Some(len)
}

// 共用 ID 必须核对集合本身的完整产品名，尤其 4C4A:4155 还可能是 ZhuAudio ZG2。
pub(super) fn product_matches(vid: u16, pid: u16, product: &str) -> bool {
    let expected = match (vid, pid) {
        (0x260D, 0x1114 | 0x1156) => "2.4G Wireless Receiver",
        (0x260D, 0x1175 | 0x1257 | 0x1261) => "DAREU Receiver",
        (0x2F68, 0x8041) => "DURGOD Infinite Link",
        (0x320F, 0x50C3) => "2.4G Receiver",
        (0x320F, 0x2260) => "DELUX 4K Receive",
        (0x38A6, 0x28FD | 0x2F1A) => "AULA Receiver",
        (0x4C4A, 0x4155) => "AULA-G7Pro",
        _ => return true,
    };
    product.trim().eq_ignore_ascii_case(expected)
}

fn hechi_output(c: &Collection) -> bool {
    // G04 Pro 的 OTA 报告拉高集合上限；必须独立证明 0B 仍是 63 字节载荷，绝不发送 OTA。
    if c.number_output_button_caps != 0
        || c.number_output_value_caps != 2
        || !c.supports_output(0x0B)
    {
        return false;
    }
    reports::values(c, OUTPUT, 2).is_some_and(|caps| hechi_caps(&caps, c.output_len))
}

pub(super) fn hechi_caps(caps: &[HIDP_VALUE_CAPS], len: usize) -> bool {
    byte_field(caps, 0x0B, 64) && byte_field(caps, 0xA2, len)
}
