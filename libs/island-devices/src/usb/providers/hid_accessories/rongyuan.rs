//! 容源 F7 接收器状态；不同固件对校验字节和配对槽的约定不同。

use super::{
    Batch, Kind, UsbReading, UsbReceiver, any_keyboard_key_pressed, feature, product, unique,
};

const PLAIN: &[u8] = &[0, 0xF7];
const CHECKED: &[u8] = &[0, 0xF7, 0, 0, 0, 0, 0, 0, 0x08];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Auto,
    Plain,
    Checked,
    Mouse,
    Gs01,
}

fn mode(vid: u16, pid: u16) -> Option<Mode> {
    Some(match (vid, pid) {
        // 5006、5038、A329 的带校验版本及 4011 已有专用读取器。
        (0x3151, 0x5006) => Mode::Plain,
        (0x3151, 0x5038) => Mode::Auto,
        (0x3151, 0x502B | 0x502F | 0x5055) | (0x391D, 0x2A05 | 0x2A07) => Mode::Checked,
        (0x3151, 0x5020 | 0x504B) | (0x374A, 0xA329) | (0x391D, 0x1A0E) => Mode::Mouse,
        (0x3151, 0x5031) => Mode::Gs01,
        (
            0x3151,
            0x4014 | 0x4017 | 0x4021 | 0x4027 | 0x4038 | 0x5008 | 0x502D | 0x5037 | 0x503D | 0x503F
            | 0x5040 | 0x5042 | 0x5045 | 0x504E | 0x5050 | 0x5052 | 0x505A | 0x5072,
        )
        | (0x342D, 0xE3E0..=0xE3E2 | 0xE3E6..=0xE3E8 | 0xE3F5..=0xE3F7 | 0xE3FB..=0xE3FD)
        | (
            0x374A,
            0xA205 | 0xA217 | 0xA220 | 0xA223 | 0xA226 | 0xA229 | 0xA234 | 0xA237 | 0xA251 | 0xA263
            | 0xA268 | 0xA272 | 0xA281 | 0xA311 | 0xA314 | 0xA319 | 0xA322 | 0xA355 | 0xA364,
        )
        | (0x38EE, 0 | 2 | 4 | 0x0039)
        | (0x347A, 0xA302 | 0xA305)
        | (0x379A, 0x1804 | 0x1807)
        | (0x38A9, 2)
        | (0x25AA, 0x2008 | 0x4008 | 0x4018)
        | (0x0DB0, 0x197E | 0x8E9A)
        | (0x145F, 0x0376 | 0x038D | 0x03B5 | 0x03B6)
        | (0x14A5, 0xC045)
        | (0x046A, 0x012F) => Mode::Auto,
        _ => return None,
    })
}

fn matches_device(vid: u16, pid: u16, interface: Option<u8>, name: &str) -> bool {
    // 部分 ID 还分配给使用其他指令的 EPOMAKER / VGN 设备。
    match (vid, pid) {
        (0x3151, 0x502F) => interface == Some(2) && name == "zap68",
        (0x3151, 0x5038) => crate::usb::catalog::is_monsgeek_5038(name),
        (0x3151, 0x5045) => {
            interface == Some(2) && matches!(name, "2.4g wireless mouse" | "zero1 pro")
        }
        (0x374A, 0xA272 | 0xA281) => interface == Some(2),
        _ => true,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Invalid,
    Offline,
    Level(Kind, u8),
}

impl Mode {
    fn requests(self) -> &'static [&'static [u8]] {
        match self {
            Self::Auto => &[PLAIN, CHECKED],
            Self::Checked => &[CHECKED],
            _ => &[PLAIN],
        }
    }

    fn mouse(self) -> bool {
        matches!(self, Self::Mouse | Self::Gs01)
    }

    fn decode(self, r: &[u8]) -> Status {
        if r.len() != 65 || r[0] != 0 || r[1] > 1 {
            return Status::Invalid;
        }
        // 通常表示无线固件正在更新，此时停止查询。仅 GS01 实测该位可置位。
        if r[9] & 1 != 0 && self != Self::Gs01 {
            return Status::Offline;
        }
        let (kind, level, offline) = if self.mouse() {
            // 单槽鼠标可省略配对位，但必须同时没有键盘电量。
            if r[7] & 2 == 0 && !(r[7] == 0 && r[2] == 0) {
                return Status::Invalid;
            }
            (Kind::Mouse, r[3], r[5])
        } else {
            match r[7] {
                1 | 3 => (Kind::Keyboard, r[2], r[4]),
                2 => (Kind::Mouse, r[3], r[5]),
                _ => return Status::Invalid,
            }
        };
        match (offline, level) {
            (1, _) => Status::Offline,
            (0, 1..=100) => Status::Level(kind, level),
            _ => Status::Invalid,
        }
    }
}

pub(super) fn query(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let mode = mode(receiver.vid, receiver.pid)?;
    let col = unique(receiver, 0xFFFF, 2, |c| {
        c.feature_len == 65
            && c.supports_feature(0)
            && matches_device(c.vid, c.pid, c.interface, &c.product_lower())
    })?;
    let mouse = matches!((col.vid, col.pid), (0x3151, 0x5045) | (0x374A, 0xA322));
    if !mode.mouse() && !mouse && any_keyboard_key_pressed() {
        return None;
    }
    let mut h = col.open_read_write()?;
    let (delay, attempts) = if mode.mouse() { (20, 4) } else { (0, 1) };
    // 裸 F7 没有可用回复时才尝试校验版；收到明确离线状态就停止。
    let reply = feature(&mut h, batch, mode.requests(), delay, attempts, |r| {
        let status = mode.decode(r);
        (status != Status::Invalid).then_some(status)
    })?;
    let Status::Level(kind, level) = reply else {
        return None;
    };
    let kind = if mouse { Kind::Mouse } else { kind };
    let fallback = receiver
        .catalog_name
        .as_deref()
        .unwrap_or(if kind == Kind::Mouse {
            "2.4G 无线鼠标"
        } else {
            "2.4G 无线键盘"
        });
    Some(UsbReading::named(product(col, fallback), kind, level, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_receiver_variants() {
        assert_eq!(mode(0x3151, 0x4017).unwrap().requests(), &[PLAIN, CHECKED]);
        assert_eq!(mode(0x391D, 0x2A05).unwrap().requests(), &[CHECKED]);
        assert_eq!(mode(0x3151, 0x5038).unwrap().requests(), &[PLAIN, CHECKED]);
        assert_eq!(mode(0x3151, 0x4011), None);
        assert_eq!(mode(0x342D, 0xE3E3), None);
        assert_eq!(mode(0x374A, 0xA280), None);
        assert_eq!(mode(0x38EE, 0), Some(Mode::Auto));
        assert!(matches_device(0x3151, 0x502F, Some(2), "zap68"));
        assert!(!matches_device(0x3151, 0x502F, Some(2), "irok mg68 max"));
        assert!(!matches_device(0x3151, 0x502F, Some(1), "zap68"));
        assert!(matches_device(0x3151, 0x5038, Some(2), "monsgeek m2 v5 he"));
        assert!(!matches_device(
            0x3151,
            0x5038,
            Some(2),
            "2.4g wireless keyboard"
        ));
        assert!(!matches_device(0x3151, 0x5038, Some(2), "vgn neon75"));
        assert!(matches_device(
            0x3151,
            0x5045,
            Some(2),
            "2.4g wireless mouse"
        ));
        assert!(!matches_device(
            0x3151,
            0x5045,
            Some(2),
            "2.4g wireless keyboard"
        ));
        assert!(!matches_device(0x374A, 0xA281, Some(1), "vk 99 max v2"));
    }

    #[test]
    fn paired_slots_do_not_borrow_charge_or_online_state() {
        let mut r = [0; 65];
        r[2] = 33;
        r[3] = 84;
        r[7] = 3;
        assert_eq!(Mode::Auto.decode(&r), Status::Level(Kind::Keyboard, 33));
        assert_eq!(Mode::Mouse.decode(&r), Status::Level(Kind::Mouse, 84));
        r[4] = 1;
        assert_eq!(Mode::Checked.decode(&r), Status::Offline);
        r[7] = 2;
        assert_eq!(Mode::Auto.decode(&r), Status::Level(Kind::Mouse, 84));
        r[5] = 1;
        assert_eq!(Mode::Auto.decode(&r), Status::Offline);
        r[5] = 0;
        r[7] = 1;
        assert_eq!(Mode::Gs01.decode(&r), Status::Invalid);
        r[7] = 0;
        assert_eq!(Mode::Mouse.decode(&r), Status::Invalid);
        r[2] = 0;
        r[9] = 1;
        assert_eq!(Mode::Mouse.decode(&r), Status::Offline);
        assert_eq!(Mode::Gs01.decode(&r), Status::Level(Kind::Mouse, 84));
        r[3] = 0;
        assert_eq!(Mode::Gs01.decode(&r), Status::Invalid);
        r[1] = 0xF7;
        assert_eq!(Mode::Auto.decode(&r), Status::Invalid);
        assert_eq!(Mode::Mouse.decode(&r[..64]), Status::Invalid);
    }
}
