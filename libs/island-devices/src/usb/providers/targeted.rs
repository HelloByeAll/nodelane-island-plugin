//! 厂商专用电量查询。每台设备先锁定唯一接口和一种封装，失败后不试探其他命令。

mod compx;
mod endpoints;
mod headsets;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{HidHandle, any_keyboard_key_pressed, sum_u8},
    },
};

use Protocol::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Cherry,
    F98,
    V5,
    Gladius,
    Gladius03,
    Ikf,
    Taidu,
    AmCase,
    N9,
    AiMouse,
    Hi87,
    ClearW,
    Nut108,
    Reload,
    Shared8k,
    G2Max,
    G4,
    Tr50,
    King,
    Glw,
    G75,
    F1Se,
    F1Pro,
    Scyrox,
    G87,
    Ajazz,
}

type Power = (u8, Option<bool>);
const WRITE: Duration = Duration::from_millis(300);
const READ: Duration = Duration::from_millis(350);

pub(crate) fn supports_vid(vid: u16) -> bool {
    endpoints::MODELS.iter().any(|m| m.id.0 == vid)
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    _activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let (col, model) = endpoints::select(receiver)?;
    batch.remaining()?;
    if model.kind == Kind::Keyboard && any_keyboard_key_pressed() {
        return None;
    }
    let (level, charging) = model.protocol.read(&mut col.open_read_write()?, batch)?;
    let reading = UsbReading::named(model.name, model.kind, level, charging)
        .with_approximate(model.protocol == Reload);
    Some(vec![reading])
}

// 使用 Win32 原始报告；无编号报告的首字节 00 也计入长度和偏移。
const fn frame<const N: usize>(prefix: &[u8], tail: &[u8]) -> [u8; N] {
    let mut bytes = [0; N];
    bytes.split_at_mut(prefix.len()).0.copy_from_slice(prefix);
    bytes.split_at_mut(N - tail.len()).1.copy_from_slice(tail);
    bytes
}

fn power(level: u8, charging: Option<bool>) -> Option<Power> {
    (1..=100).contains(&level).then_some((level, charging))
}

impl Protocol {
    fn request(self) -> &'static [u8] {
        match self {
            Cherry => &const { frame::<64>(&[4, 0x20, 0, 0x1A, 6], &[]) },
            F98 => &const { frame::<33>(&[0, 0x20, 1], &[0x21]) },
            V5 => &const { frame::<33>(&[0, 0x0A, 0xAA, 0xFF, 0xDD], &[0x6F]) },
            Gladius => &const { frame::<65>(&[0, 0x12, 7], &[]) },
            Gladius03 => &const { frame::<64>(&[3, 0x12, 7], &[]) },
            Ikf | Taidu | ClearW => &const { frame::<64>(&[0x55, 0x65, 1], &[]) },
            AmCase => &const { frame::<21>(&[2, 0xBB, 0xBB, 0, 1], &[0xBF, 0xBF]) },
            N9 => &const { frame::<62>(&[6, 7, 0x80, 5, 0x5A, 3, 0, 0xD6, 0x0C, 0], &[]) },
            AiMouse => &const { frame::<33>(&[0x0C, 0x4D, 4, 0x69, 0x4C], &[]) },
            Hi87 => &const { frame::<64>(&[9, 0x87, 0, 0, 1], &[0x6E]) },
            Nut108 => &const { frame::<33>(&[0, 0x2E], &[]) },
            Reload | Shared8k => &const { frame::<17>(&[8, 4], &[0x49]) },
            G2Max => &const { frame::<64>(&[0xD0, 0x35, 0xBB, 1], &[]) },
            G4 => &const { frame::<65>(&[0, 0x55, 0x65, 1], &[]) },
            // 固定状态请求，末两字节为前 62 字节的厂商 CRC。
            Tr50 => &const { frame::<64>(&[2, 0x12, 1], &[0x71, 0x12]) },
            King => &const { frame::<64>(&[0x20, 0x11, 0, 0x28, 1, 0, 1, 0, 8], &[]) },
            // GLW 只读第 0 个配置块的前 56 字节，电量位于块内偏移 32。
            Glw => &const { frame::<65>(&[0, 0x55, 5, 0, 56, 56], &[]) },
            G75 | G87 => &const { frame::<520>(&[6, 0x87, 0, 0, 1, 0, 2], &[]) },
            F1Se => &const { frame::<21>(&[8, 2, 0, 0, 0, 0xF5], &[]) },
            F1Pro => &const { frame::<64>(&[8, 2, 0, 0, 0, 0xF5], &[]) },
            Scyrox => &const { frame::<64>(&[8, 0x2E], &[0x36]) },
            Ajazz => &const { frame::<65>(&[0x20, 0x11, 0x64, 0x29, 1, 0, 1, 0, 8], &[]) },
        }
    }

    fn handshake(self) -> Option<&'static [u8]> {
        Some(match self {
            Cherry => &const { frame::<64>(&[4, 0xAA, 0, 0xAA], &[]) },
            AiMouse => &const { frame::<33>(&[0x0C, 0x4D, 4, 0x61, 0x4C], &[]) },
            Nut108 => &const { frame::<33>(&[0, 0x28], &[]) },
            F1Pro => &const { frame::<64>(&[8, 0xFD, 0, 0xFA], &[]) },
            _ => return None,
        })
    }

    fn ready(self, r: &[u8]) -> bool {
        let Some(first) = self.handshake() else {
            return false;
        };
        if r.len() != first.len() || r[0] != first[0] || r == first {
            return false;
        }
        match self {
            Cherry => r[3] == 0xAA && r[7] < 0xFE && r[8] == 0xFF,
            AiMouse => r[1] == 0x4D && r[3] == 0x61,
            // 只在 SignalRGB 固件上继续；原厂的 21 与配置命令冲突。
            Nut108 => r == frame::<33>(&[0, 0x28, 2], &[]),
            F1Pro => r[..3] == first[..3] && sum_u8(&r[..14]) == 0xFF,
            _ => false,
        }
    }

    fn decode(self, r: &[u8]) -> Option<Power> {
        let request = self.request();
        if r.len() != request.len() || r[0] != request[0] || r == request {
            return None;
        }
        match self {
            Cherry if r[3..7] == [0x1A, 6, 0, 0] && r[7] < 0xFE => power(r[8], None),
            F98 if r[1..4] == [0x20, 1, 0] && sum_u8(&r[1..32]) == r[32] => power(r[4], None),
            V5 if r[..5] == request[..5] => power(r[5], None),
            Gladius | Gladius03 if r[1..5] == [0x12, 7, 0, 0] && r[10] <= 1 => {
                power(r[5], Some(r[10] == 1))
            }
            Ikf | Taidu if r[1] == 0x65 && matches!(r[3], 2..=4) => power(r[2], Some(r[3] == 3)),
            ClearW if r[1] == 0x65 => power(r[2], None),
            AiMouse if r[1] == 0x4D && r[3..5] == [0x69, 0] => power(r[5], None),
            Hi87 if r[1..3] == [0x87, 0]
                && r[4..6] == [1, 0]
                && (2..=56).contains(&r[6])
                && sum_u8(r) == 0xFF =>
            {
                power(r[7], Some(r[8] & 0xF0 != 0))
            }
            // 无线模块启动时可能缓存 100；需同时确认链路和满电引脚。
            Nut108
                if r[1..3] == [0x2E, 0]
                    && r[4..7] == [6, 2, 2]
                    && r[7] & 0xC0 == 0
                    && (r[3] < 100 || r[7] & 2 != 0)
                    && r[8..].iter().all(|&b| b == 0) =>
            {
                power(r[3], Some(r[7] & 1 != 0))
            }
            Reload => compx::reload(r),
            G2Max if r[..3] == [0xD0, 0x35, 0xBB] && r[4..6] == [0, 1] => match r[3] {
                3 => power(r[6], None),
                4 | 10 if r[7] <= 2 => power(r[6], Some(r[7] == 1)),
                _ => None,
            },
            G4 if r[1..3] == [0x55, 0x65] && matches!(r[4], 2..=4) => power(r[3], Some(r[4] == 3)),
            Tr50 if r[1..4] == [0x12, 1, 0] => power(r[4], Some(false)),
            // 蜻蜓王的 16 号字节只反映链路模式；黑爵另有 F0 主动通知。
            King | Ajazz if r[8] == 8 => power(r[17], None),
            Ajazz if r[8] == 0xF0 && !matches!(r[9], 0x10 | 0x20 | 0x40) => {
                power(r[18], Some(r[17] == 1))
            }
            Glw if r[1..4] == [0xAA, 5, 0]
                && r[5..9] == [56, 0, 0, 0]
                && r[4] == sum_u8(&r[5..]) =>
            {
                power(r[41] & 0x7F, Some(r[41] & 0x80 != 0))
            }
            // G75 仅有 10 能证明在充电，不能由 USB 连接推断充电状态。
            G75 if r[..8] == request[..8] => power(r[8], (r[9] == 0x10).then_some(true)),
            G87 if r[1] == 0x87 => power(r[8], Some(r[8] < 100 && r[9] >> 4 == 1)),
            F1Se | F1Pro
                if r[1..3] == [2, 0]
                    && r[3] & 0x10 == 0
                    && r[4] == 4
                    && r[6] == 1
                    && sum_u8(&r[..10]) == 0xFF =>
            {
                power(r[7] & 0x7F, Some(r[7] & 0x80 != 0))
            }
            Scyrox
                if r[1] == 0x2E
                    && r[5] <= 1
                    && r[6] == 1
                    && r[62] == 0
                    && sum_u8(&r[..63]) == r[63] =>
            {
                power(r[4], Some(r[5] == 1))
            }
            _ => None,
        }
    }

    fn read(self, handle: &mut HidHandle, batch: &Batch) -> Option<Power> {
        let request = self.request();
        match self {
            G75 | G87 => {
                handle.set_feature(batch, request, WRITE).then_some(())?;
                return self.decode(&handle.get_feature(batch, 6, READ)?);
            }
            N9 => return headsets::akg(handle, batch),
            _ => {}
        }
        // 清除之前的通知；队列持续有数据时放弃本轮。
        drain(handle, batch)?;
        match self {
            Shared8k => {
                return compx::paired(|packet| {
                    handle.write(batch, packet, WRITE).then_some(())?;
                    handle.read_raw(batch, Duration::from_millis(250))
                });
            }
            AmCase => return headsets::case(handle, batch),
            _ => {}
        }
        if let Some(first) = self.handshake()
            && (!handle.write(batch, first, WRITE) || !self.ready(&handle.read_raw(batch, WRITE)?))
        {
            return None;
        }
        handle.write(batch, request, WRITE).then_some(())?;
        // 两款耳机可能先回显或推送其他通知。只发一次，首个状态帧即使离线也结束本轮。
        let (limit, wait) = match self {
            G4 => (128, Duration::from_millis(50)),
            G2Max => (6, Duration::from_millis(220)),
            _ => return self.decode(&handle.read_raw(batch, READ)?),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        for _ in 0..limit {
            batch.remaining()?;
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let Some(mut r) = handle.read_raw(batch, wait.min(remaining)) else {
                continue;
            };
            if self == G4 {
                // 部分 G4 固件省略 00 但在末尾补一个 00，保留报告总长。
                if r.len() == 65 && r.starts_with(&[0x55, 0x65]) && r[64] == 0 {
                    r.rotate_right(1);
                }
                if !r.starts_with(&[0, 0x55, 0x65]) || r == request {
                    continue;
                }
            } else if r.len() != 64 || !r.starts_with(&[0xD0, 0x35, 0xBB]) || r[3] < 3 || r[4] != 0
            {
                continue;
            }
            return self.decode(&r);
        }
        None
    }
}

fn drain(handle: &mut HidHandle, batch: &Batch) -> Option<()> {
    for _ in 0..16 {
        if handle.read_raw(batch, Duration::from_millis(1)).is_none() {
            return batch.remaining().map(|_| ());
        }
    }
    None
}
