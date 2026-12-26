//! 黑鲨 JoyBuds Plus：只处理已匹配接收器的被动厂商广播，绝不按广播地址连接。

use std::{
    hash::{BuildHasher, RandomState},
    time::{Duration, Instant},
};

use super::BtDeviceOverride;
use crate::{
    model::{Device, DeviceParts, Kind, PartBattery},
    usb::topology::parse_root_usb_instance,
};

pub(super) const COMPANY: u16 = 0x05d6;
const FRESH: Duration = Duration::from_secs(90);
const DROP_AFTER: Duration = Duration::from_secs(300);

pub(crate) fn is_receiver(instance: &str, product: &str) -> bool {
    // 戴灵 G3/G4 也使用 3654:4255，缺少明确型号时不能启用监听。
    matches!(parse_root_usb_instance(instance), Some((_, 0x3654, 0x4255)))
        && matches!(
            product
                .trim()
                .to_ascii_lowercase()
                .replace([' ', '-'], "")
                .as_str(),
            "blacksharkjoybudsplus" | "joybudsplus" | "黑鲨joybudsplus"
        )
}

pub(crate) fn receiver_id<'a>(receivers: &'a [String], base: &[Device]) -> Option<&'a str> {
    let [id] = receivers else { return None };
    base.iter()
        .any(|dev| {
            dev.connected
                && !dev.bluetooth
                && dev.id.eq_ignore_ascii_case(id)
                && matches!(
                    dev.kind,
                    Kind::Headphones | Kind::Speaker | Kind::Microphone
                )
        })
        .then_some(id)
}

fn decode(data: &[u8]) -> Option<DeviceParts> {
    if !(16..=64).contains(&data.len())
        || !data.starts_with(&[0, 1, 0, 0, 0x19, 0x20])
        || data[12] != 2
        || data[6..12] == [0; 6]
        || data[6..12] == [0xff; 6]
        || data[13..16].iter().any(|b| b & 0x7f > 100)
    {
        return None;
    }
    // 两版固件均使用低七位百分比，零表示该槽未知；新版另在最高位标示充电。
    let part = |raw: u8| {
        let battery = raw & 0x7f;
        (battery != 0).then_some(PartBattery {
            battery,
            charging: Some(raw & 0x80 != 0),
        })
    };
    let parts = DeviceParts {
        left: part(data[13]),
        right: part(data[14]),
        case: part(data[15]),
    };
    (!parts.is_empty()).then_some(parts)
}

struct Sample {
    source: u64,
    rssi: i16,
    at: Instant,
    parts: DeviceParts,
    confirmed: bool,
}

#[derive(Default)]
pub(super) struct Nearby {
    // 广播地址可轮换。六字节标识仅作本次监听内的随机散列比较，不保存原值或对外输出。
    seed: RandomState,
    sample: Option<Sample>,
    blocked_until: Option<Instant>,
}

impl Nearby {
    pub(super) fn observe(&mut self, data: &[u8], rssi: i16, now: Instant) {
        if !(-75..0).contains(&rssi) || self.blocked_until.is_some_and(|t| now < t) {
            return;
        }
        let Some(parts) = decode(data) else { return };
        let source = self.seed.hash_one(&data[6..12]);
        let mut confirmed = false;
        if let Some(prev) = &self.sample {
            let age = now.saturating_duration_since(prev.at);
            if prev.source == source {
                // 至少两次独立近场广播，不能靠同一帧内重复的厂商段确认。
                if age < Duration::from_millis(200) {
                    return;
                }
                confirmed = age <= Duration::from_secs(10) && prev.rssi >= -65 && rssi >= -65;
            } else if age <= DROP_AFTER {
                if rssi < prev.rssi - 15 {
                    return;
                }
                // shortcut: 信号强度不能证明归属，候选相近或已确认后换源就暂停，待有接收器身份协议再放宽。
                if prev.confirmed || rssi <= prev.rssi + 15 {
                    self.sample = None;
                    self.blocked_until = Some(now + FRESH);
                    return;
                }
            }
        }
        self.sample = Some(Sample {
            source,
            rssi,
            at: now,
            parts,
            confirmed,
        });
    }

    pub(super) fn reading(&mut self, now: Instant) -> Option<(Instant, BtDeviceOverride)> {
        let sample = self.sample.as_ref()?;
        let age = now.saturating_duration_since(sample.at);
        if age > DROP_AFTER {
            self.sample = None;
            return None;
        }
        if !sample.confirmed || age >= FRESH {
            return None;
        }
        let parts = sample.parts;
        let level = parts
            .left
            .into_iter()
            .chain(parts.right)
            .min_by_key(|b| b.battery)
            .or(parts.case)?;
        let reading = BtDeviceOverride {
            battery: Some(level.battery),
            charging: level.charging,
            parts: Some(parts),
            approximate: true,
        };
        Some((sample.at + FRESH, reading))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(levels: [u8; 3]) -> [u8; 16] {
        let mut bytes = [0, 1, 0, 0, 25, 32, 8, 4, 9, 0, 2, 7, 2, 0, 0, 0];
        bytes[13..].copy_from_slice(&levels);
        bytes
    }

    #[test]
    fn require_one_named_root_and_matching_online_audio() {
        let instance = r"USB\VID_3654&PID_4255\A";
        assert!(is_receiver(instance, "Black Shark JoyBuds Plus"));
        for name in [
            "DaiLingG4",
            "DaiLing G3",
            "JoyBuds Plus Pro",
            "USB Audio",
            "",
        ] {
            assert!(!is_receiver(instance, name));
        }
        for other in [r"USB\VID_3654&PID_4255&MI_01\A", r"USB\VID_3654&PID_6901\A"] {
            assert!(!is_receiver(other, "JoyBuds Plus"));
        }
        let mut audio = Device::new("audio".into(), "USB".into(), Kind::Headphones, true, false);
        let ids = ["AUDIO".into()];
        assert_eq!(
            receiver_id(&ids, std::slice::from_ref(&audio)),
            Some("AUDIO")
        );
        for other in [
            vec![],
            vec!["other".into()],
            vec!["AUDIO".into(), "B".into()],
        ] {
            assert!(receiver_id(&other, std::slice::from_ref(&audio)).is_none());
        }
        audio.connected = false;
        assert!(receiver_id(&ids, &[audio]).is_none());
    }

    #[test]
    fn reject_bad_slots_or_shape_and_keep_known_parts() {
        let p = packet([31, 0x80, 0x80 | 86]);
        let parts = decode(&p).unwrap();
        assert_eq!(parts.left.unwrap().charging, Some(false));
        assert_eq!(parts.right, None);
        assert_eq!(
            parts.case,
            Some(PartBattery {
                battery: 86,
                charging: Some(true)
            })
        );
        assert!(decode(&p[..15]).is_none());
        assert!(decode(&packet([0, 0x80, 0])).is_none());
        assert!(decode(&packet([5, 0xe5, 50])).is_none());
        for offset in [4, 12] {
            let mut invalid = p;
            invalid[offset] ^= 1;
            assert!(decode(&invalid).is_none());
        }
    }

    #[test]
    fn require_consistent_nearby_source_and_expire_silent_earbuds() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut nearby = Nearby::default();
        let p = packet([0x80 | 36, 58, 11]);
        for rssi in [-127, -76, 0, 5] {
            nearby.observe(&p, rssi, start);
        }
        assert!(nearby.sample.is_none());
        nearby.observe(&p, -50, at(1));
        nearby.observe(&p, -50, at(1));
        assert!(nearby.reading(at(1)).is_none());
        nearby.observe(&p, -52, at(2));
        let (expires, result) = nearby.reading(at(2)).unwrap();
        assert_eq!(expires, at(92));
        assert_eq!((result.battery, result.charging), (Some(36), Some(true)));
        let mut neighbor = p;
        neighbor[7] ^= 1;
        nearby.observe(&neighbor, -72, at(3));
        assert_eq!(nearby.reading(at(3)), Some((expires, result)));
        nearby.observe(&neighbor, -58, at(4));
        assert!(nearby.reading(at(4)).is_none());
        nearby.observe(&p, -45, at(100));
        nearby.observe(&p, -46, at(101));
        assert!(nearby.reading(at(190)).is_some());
        assert!(nearby.reading(at(191)).is_none());
        assert!(nearby.reading(at(402)).is_none());
        assert!(nearby.sample.is_none());
    }

    #[test]
    fn case_only_reading_needs_nearby_frames_and_expires_even_without_refresh() {
        use crate::bt_ext::Overrides;
        use std::sync::Arc;

        let mut nearby = Nearby::default();
        let p = packet([0, 0x80, 57]);
        let t = Instant::now();
        for (i, rssi) in [-70, -70, -52].into_iter().enumerate() {
            let now = t + Duration::from_secs(i as u64);
            nearby.observe(&p, rssi, now);
            assert!(nearby.reading(now).is_none());
        }
        let now = t + Duration::from_secs(3);
        nearby.observe(&p, -49, now);
        let (until, reading) = nearby.reading(now).unwrap();
        let base = Arc::new(vec![Device::new(
            "usb-audio".into(),
            "USB".into(),
            Kind::Headphones,
            true,
            false,
        )]);
        let mut out = Overrides {
            joybuds: Some(("USB-AUDIO".into(), until, reading.clone())),
            ..Overrides::default()
        };
        assert_eq!(out.apply(base.clone())[0].battery, Some(57));
        out.joybuds = Some(("USB-AUDIO".into(), t, reading));
        assert_eq!(out.apply(base)[0].battery, None);
    }
}
