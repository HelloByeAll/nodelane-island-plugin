//! 雷蛇 FF14 耳机的电量推送与限频查询。已由 razer 处理的 PID 不走此处。

use super::{
    ActivityTracker, Batch, Duration, IO_TIMEOUT, Instant, Kind, Miss, UsbReading, UsbReceiver,
    pair, receive, unique,
};
use crate::usb::io::xor_u8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Model {
    Barracuda,
    KrakenUsb,
    ProPs,
    Xbox,
    V3Usb,
}

fn identify(pid: u16) -> Option<(Model, &'static str)> {
    Some(match pid {
        0x0574 => (Model::Barracuda, "Razer Barracuda X Chroma"),
        0x0567 => (Model::KrakenUsb, "Razer Kraken V4 Pro"),
        0x101B => (Model::ProPs, "Razer BlackShark V3 Pro PS"),
        0x0A55 => (Model::Xbox, "Razer BlackShark V3 Pro Xbox"),
        0x0A58 => (Model::Xbox, "Razer BlackShark V3 Xbox"),
        0x0576 => (Model::V3Usb, "Razer BlackShark V3 Pro"),
        0x0579 => (Model::V3Usb, "Razer BlackShark V3"),
        0x0A51 => (Model::V3Usb, "Razer BlackShark V3 Xbox"),
        _ => return None,
    })
}

pub(super) fn handles(pid: u16) -> bool {
    identify(pid).is_some()
}

fn request(route: u8) -> [u8; 64] {
    let mut r = [0; 64];
    r[0] = 2;
    r[2] = 0x60;
    r[6] = 4;
    r[9] = route;
    r[10] = 0x21;
    r[62] = xor_u8(&r[..62]);
    r
}

impl Model {
    fn legacy(self) -> bool {
        matches!(self, Self::Barracuda | Self::KrakenUsb)
    }

    fn routes(self) -> &'static [u8] {
        match self {
            Self::KrakenUsb => &[0],
            Self::V3Usb => &[0, 0x80],
            _ => &[0x80],
        }
    }

    fn level(self, r: &[u8], route: Option<u8>) -> Option<u8> {
        if r.len() != 64 || r[0] != 2 || r[10] != 0x21 || r[13] > 100 {
            return None;
        }
        // USB 路由 00 也可能收到 80；接收器主动查询只接受 80。
        if !matches!(r[9], 0 | 0x80)
            || ((route == Some(0x80) || self == Self::Barracuda) && r[9] != 0x80)
        {
            return None;
        }
        // 有线与旧款固件可能从报告号之后开始计算异或。
        let xor = xor_u8(&r[..63]);
        if xor != 0 && !(xor == 2 && (self.legacy() || self == Self::V3Usb)) {
            return None;
        }
        if self.legacy() {
            let mask = if route.is_some() { 0x1F } else { 0xE0 };
            if r[2] & mask != 0x60 & mask {
                return None;
            }
        } else if r[1..3] != [2, 0x60] {
            return None;
        }
        if self == Self::Xbox {
            // Xbox 的长度含三个命令字节，允许真实的 0%；FF 才是离线。
            return (4..=0x34).contains(&r[6]).then_some(r[13]);
        }
        let max = if self.legacy() { 48 } else { 49 };
        (matches!(r[11], 1 | 2) && (1..=max).contains(&r[12]) && r[13] != 0).then_some(r[13])
    }
}

fn reserve(next: &mut Option<Instant>, now: Instant) -> bool {
    if next.is_some_and(|time| time > now) {
        return false;
    }
    // 高频查询会中断无线音频；发送失败或超时也不能立即重试。
    *next = Some(now + Duration::from_secs(60));
    true
}

pub(super) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let (model, name) = identify(receiver.pid)?;
    let col = unique(receiver, 0xFF14, 1, |c| {
        (model.legacy() || c.interface == Some(5)) && pair(c, 2, 64)
    })?;
    let reading = |level| UsbReading::named(name, Kind::Headphones, level, None);
    match receive(&mut col.open_read_only()?, batch, 200, 8, |r| {
        model.level(r, None)
    }) {
        Ok(level) => return Some(reading(level)),
        Err(Miss::Rejected) => return None,
        Err(Miss::Silent) => {}
    }

    let key = format!("{}#ff14_battery", receiver.instance);
    let next = activity.state_mut::<[Option<Instant>; 2]>(&key);
    let (timeout, limit) = if model.legacy() { (600, 12) } else { (500, 8) };
    for (slot, &route) in model.routes().iter().enumerate() {
        batch.remaining()?;
        if !reserve(&mut next[slot], Instant::now()) {
            return None;
        }
        let mut h = col.open_read_write()?;
        if !h.write(batch, &request(route), IO_TIMEOUT) {
            return None;
        }
        // 只有有线 V3 的 00 路由静默时才回退；收到休眠或异常电量帧就停止。
        match receive(&mut h, batch, timeout, limit, |r| {
            model.level(r, Some(route))
        }) {
            Ok(level) => return Some(reading(level)),
            Err(Miss::Rejected) => return None,
            Err(Miss::Silent) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(level: u8, route: u8) -> [u8; 64] {
        let mut r = [0; 64];
        r[..3].copy_from_slice(&[2, 2, 0x60]);
        r[9..14].copy_from_slice(&[route, 0x21, 2, 1, level]);
        r[62] = xor_u8(&r[..62]);
        r
    }

    #[test]
    fn exact_routes_and_cooldown() {
        assert!(identify(0x0577).is_none());
        assert!(identify(0x057A).is_none());
        assert_eq!(identify(0x0A51).unwrap().0.routes(), &[0, 0x80]);
        assert_eq!(identify(0x0A58).unwrap().0.routes(), &[0x80]);
        assert_eq!(identify(0x0567).unwrap().0.routes(), &[0]);
        assert_eq!(request(0)[62], 0x47);
        assert_eq!(request(0x80)[62], 0xC7);
        let now = Instant::now();
        let mut next = None;
        assert!(reserve(&mut next, now));
        assert!(!reserve(&mut next, now + Duration::from_secs(59)));
        assert!(reserve(&mut next, now + Duration::from_secs(60)));
    }

    #[test]
    fn xbox_uses_its_own_payload_size_and_offline_value() {
        let mut r = frame(0, 0x80);
        r[6] = 4;
        r[11..13].fill(0);
        r[62] = xor_u8(&r[..62]);
        assert_eq!(Model::Xbox.level(&r, None), Some(0));
        assert_eq!(Model::ProPs.level(&r, None), None);
        r[13] = 58;
        r[62] = xor_u8(&r[..62]);
        assert_eq!(Model::Xbox.level(&r, Some(0x80)), Some(58));
        for (idx, bad) in [(6, 3), (6, 53), (1, 0), (13, 0xFF)] {
            let mut d = r;
            d[idx] = bad;
            d[62] = xor_u8(&d[..62]);
            assert_eq!(Model::Xbox.level(&d, None), None);
        }
    }

    #[test]
    fn status_domains_sequence_and_checksum() {
        let mut r = frame(42, 0x80);
        assert_eq!(Model::ProPs.level(&r, Some(0x80)), Some(42));
        assert_eq!(Model::V3Usb.level(&r, Some(0)), Some(42));
        assert_eq!(Model::V3Usb.level(&frame(0, 0), None), None);
        assert_eq!(Model::V3Usb.level(&frame(42, 0), Some(0x80)), None);
        assert_eq!(Model::ProPs.level(&r[..63], None), None);
        r[62] ^= 2;
        assert_eq!(Model::V3Usb.level(&r, None), Some(42));
        assert_eq!(Model::ProPs.level(&r, None), None);
        r[2] ^= 5;
        r[62] ^= 5;
        assert_eq!(Model::Barracuda.level(&r, None), Some(42));
        assert_eq!(Model::Barracuda.level(&r, Some(0x80)), None);
        r[62] ^= 1;
        assert_eq!(Model::Barracuda.level(&r, None), None);
        assert_eq!(Model::KrakenUsb.level(&request(0), Some(0)), None);
    }
}
