//! 华为真无线耳机的只读电量查询。协议依据 EZBuds 的 FreeClip 2 抓包和
//! BrimDeck 的 HuaweiBuds / BudsLinkBatteries，参考链接见 docs/modules/system.md。
mod spp;
use super::{BtDeviceOverride, Overrides};
use crate::{
    battery::Batch,
    model::{Device, DeviceParts, Kind, PartBattery},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

// 复用设备面板已有的刷新，不增加唤醒。失败后退避，连续失败三次等重新连接。
const INTERVAL: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(120);
const FRESH: Duration = Duration::from_secs(180);

fn supported(name: &str) -> bool {
    let name = name.trim();
    let name = name
        .rsplit_once('(')
        .filter(|(_, s)| {
            s.len() == 5 && s.ends_with(')') && s.as_bytes()[..4].iter().all(u8::is_ascii_hexdigit)
        })
        .map_or(name, |(prefix, _)| prefix);
    let model: String = name
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let model = model
        .strip_prefix("HUAWEI")
        .or_else(|| model.strip_prefix("华为"))
        .unwrap_or(&model);
    // 共享 SPP 的设备很多，只匹配已知完整型号。5i 需要额外能力协商，不发送此请求。
    matches!(
        model,
        "FREECLIP"
            | "FREECLIP2"
            | "FREECLIP2典藏版"
            | "FREEARC"
            | "FREEBUDSCLIP2"
            | "FREEBUDS3"
            | "FREEBUDS3I"
            | "FREEBUDS4E"
            | "FREEBUDS4I"
            | "FREEBUDS5"
            | "FREEBUDS6"
            | "FREEBUDS6I"
            | "FREEBUDS7"
            | "FREEBUDS7I"
            | "FREEBUDSPRO"
            | "FREEBUDSPRO2"
            | "FREEBUDSPRO3"
            | "FREEBUDSPRO4"
            | "FREEBUDSPRO5"
            | "FREEBUDSSE"
            | "FREEBUDSSE2"
            | "FREEBUDSSE4"
            | "FREEBUDSSE4ANC"
    )
}

fn target(device: &Device) -> Option<u64> {
    let address = device.classic_address?;
    (device.bluetooth
        && device.connected
        && device.kind == Kind::Headphones
        && supported(&device.name))
    .then_some(address)
}

#[derive(Default)]
struct Entry {
    last_try: Option<Instant>,
    opened: Option<Instant>,
    failures: u8,
    reading: Option<(Instant, BtDeviceOverride)>,
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: BTreeMap<u64, Entry>,
    disabled: BTreeSet<u64>,
}
impl Cache {
    pub fn collect(&mut self, devices: &[Device], out: &mut Overrides, batch: &Batch) {
        self.collect_with(devices, out, batch, Instant::now(), spp::read);
    }
    fn collect_with(
        &mut self,
        devices: &[Device],
        out: &mut Overrides,
        batch: &Batch,
        now: Instant,
        mut read: impl FnMut(u64, &Batch, &mut Option<Instant>) -> Option<BtDeviceOverride>,
    ) {
        let current: BTreeSet<_> = devices.iter().filter_map(target).collect();
        self.entries.retain(|address, entry| {
            if current.contains(address) {
                return true;
            }
            // 刚打开控制通道就断开的耳机可能不兼容，本次加载不再尝试，避免重连循环。
            if entry
                .opened
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(10))
            {
                self.disabled.insert(*address);
            }
            false
        });
        for address in current {
            if self.disabled.contains(&address) {
                continue;
            }
            let entry = self.entries.entry(address).or_default();
            let interval = if entry.failures > 0 { RETRY } else { INTERVAL };
            if entry.failures < 3
                && entry
                    .last_try
                    .is_none_or(|at| now.duration_since(at) >= interval)
                && batch
                    .remaining()
                    .is_some_and(|left| left >= Duration::from_secs(1))
            {
                entry.last_try = Some(now);
                if let Some(value) = read(address, batch, &mut entry.opened) {
                    entry.reading = Some((now, value));
                    entry.failures = 0;
                } else if batch
                    .remaining()
                    .is_some_and(|time| time >= Duration::from_millis(1))
                {
                    // 只有完整的失败才计入退避。即使批次到期，也保留本次尝试时间以限频。
                    entry.failures += 1;
                }
            }
            if let Some((at, value)) = &entry.reading
                && now.duration_since(*at) < FRESH
            {
                out.by_classic.insert(address, value.clone());
            }
        }
    }
}

fn xmodem(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    crc
}

// RFCOMM 是字节流。仅消费完整且校验通过的 0108 应答或 0127 变化通知。
#[derive(Default)]
struct Decoder(Vec<u8>);
impl Decoder {
    fn feed(&mut self, data: &[u8]) -> Option<BtDeviceOverride> {
        self.0.extend_from_slice(data);
        let mut rest = self.0.as_slice();
        while let Some(start) = rest.iter().position(|&c| c == 0x5a) {
            rest = &rest[start..];
            if rest.len() < 6 {
                break;
            }
            let len = usize::from(u16::from_be_bytes([rest[1], rest[2]]));
            if !(3..=4099).contains(&len) || !matches!(&rest[3..6], [0, 1, 8 | 0x27]) {
                rest = &rest[1..];
                continue;
            }
            let Some(frame) = rest.get(..len + 5) else {
                break;
            };
            if xmodem(frame) != 0 {
                rest = &rest[1..];
                continue;
            }
            if let Some(value) = decode_fields(&frame[6..len + 3]) {
                return Some(value);
            }
            rest = &rest[frame.len()..];
        }
        let pending = if rest.first() == Some(&0x5a) {
            rest.len()
        } else {
            0
        };
        self.0.drain(..self.0.len() - pending);
        None
    }
}

fn decode_fields(mut fields: &[u8]) -> Option<BtDeviceOverride> {
    let mut overall = None;
    let mut levels = &[][..];
    let mut flags = &[][..];
    while !fields.is_empty() {
        let [tag, len, body @ ..] = fields else {
            return None;
        };
        let (value, tail) = body.split_at_checked(usize::from(*len))?;
        fields = tail;
        match *tag {
            1 if value.len() == 1 && value[0] <= 100 => overall = Some(value[0]),
            2 => levels = value,
            3 => flags = value,
            0x7f => return None,
            _ => {}
        }
    }
    if !matches!(levels.len(), 2 | 3) {
        return None;
    }
    let part = |index: usize| {
        let battery = *levels.get(index).filter(|&&v| v <= 100)?;
        let charging = match (flags.len(), flags.get(index)) {
            (2 | 3, Some(0)) => Some(false),
            (2 | 3, Some(1)) => Some(true),
            _ => None,
        };
        Some(PartBattery { battery, charging })
    };
    let parts = DeviceParts {
        left: part(0),
        right: part(1),
        case: part(2),
    };
    if parts.is_empty() {
        return None;
    }
    let (buds, charging) = match (parts.left, parts.right) {
        (Some(l), Some(r)) => (
            Some(l.battery.min(r.battery)),
            l.charging.zip(r.charging).map(|(l, r)| l && r),
        ),
        (Some(one), None) | (None, Some(one)) => (Some(one.battery), one.charging),
        (None, None) => (None, None),
    };
    Some(BtDeviceOverride {
        battery: overall.or(buds),
        charging,
        parts: Some(parts),
        approximate: false,
    })
}

#[cfg(test)]
mod tests;
