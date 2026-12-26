//! 仅在已知型号的唯一厂商集合读取电量。长度和偏移均包含 Windows 的报告 ID。

use std::time::{Duration, Instant};
use windows::Win32::Devices::HumanInterfaceDevice::HidP_Input;

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{Collection, any_keyboard_key_pressed, compx_checksum, process_running, sum_u8},
    },
};

mod descriptor;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Protocol {
    Aw610m,
    K63,
    M50,
    Mx2,
    Mx3,
    EweadnUsb,
    Falchion,
    Rog,
    Cd28s,
    EposRx,
    EposUsb,
    Delux,
    Y95,
    Dareu,
    K330,
    Ht6,
    Akko,
    Hechi,
    X7,
    Beiyin,
    Ipi,
    G9,
    AulaAudio,
    AulaMouse,
}
use Protocol::*;

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x0461
            | 0x046A
            | 0x088D
            | 0x0B05
            | 0x12D1
            | 0x1395
            | 0x248A
            | 0x258A
            | 0x260D
            | 0x2F68
            | 0x3142
            | 0x320F
            | 0x363C
            | 0x36F9
            | 0x372E
            | 0x38A6
            | 0x38EE
            | 0x4C4A
    )
}

fn model(vid: u16, pid: u16) -> Option<(Protocol, Kind, &'static str)> {
    use Kind::{Headphones, Keyboard, Mouse};
    Some(match (vid, pid) {
        (0x0461, 0x4E9D | 0x4EC0) => (Aw610m, Mouse, "Alienware AW610M"),
        (0x046A, 0x0144) => (K63, Keyboard, "CHERRY XTRFY K63W Pro"),
        (0x046A, 0x01D3) => (M50, Mouse, "CHERRY XTRFY M50 Wireless"),
        (0x046A, 0x01AC) => (Mx2, Keyboard, "CHERRY MX 2.0S Wireless"),
        (0x046A, 0x00E3 | 0x00EA) => (Mx3, Keyboard, "CHERRY MX 3.0S Wireless"),
        (0x046A, 0x01C3) => (Mx3, Keyboard, "CHERRY MX 8.2 Xaga"),
        (0x046A, 0x01CF) => (Mx3, Keyboard, "CHERRY MX 3.0S Pokémon"),
        (0x046A, 0x01DA | 0x01DB) => (Mx3, Keyboard, "CHERRY MX 8.3"),
        (0x088D, 0x062E) => (EweadnUsb, Mouse, "前行者有线鼠标"),
        (0x0B05, 0x193C) => (Falchion, Keyboard, "ROG Falchion"),
        (0x0B05, 0x1B04) => (Falchion, Keyboard, "ROG Falchion RX Low Profile"),
        (0x0B05, 0x196B) => (Rog, Keyboard, "ROG Claymore II"),
        (0x0B05, 0x1A83) => (Rog, Keyboard, "ROG Azoth"),
        (0x0B05, 0x1C24 | 0x1C25) => (Rog, Keyboard, "ROG Azoth X"),
        (0x0B05, 0x1C10) => (Rog, Keyboard, "ROG Azoth 96 HE"),
        (0x0B05, 0x1B3F) => (Rog, Keyboard, "ROG Azoth Extreme"),
        (0x0B05, 0x1CEF) => (Rog, Keyboard, "ROG Azoth Extreme SE"),
        (0x0B05, 0x1AAE) => (Rog, Keyboard, "ROG Strix Scope II 96 Wireless"),
        (0x0B05, 0x1B78) => (Rog, Keyboard, "ROG Strix Scope II 96 RX Wireless"),
        (0x0B05, 0x1A07) => (Rog, Keyboard, "ROG Strix Scope RX TKL Wireless"),
        (0x12D1, 0x10DB) => (Cd28s, Mouse, "华为星跃鼠标 GT 竞技版（CD28S）"),
        (0x1395, 0x0303) => (EposRx, Headphones, "EPOS H3PRO Hybrid"),
        (0x1395, 0x0101) => (EposUsb, Headphones, "EPOS H3PRO Hybrid"),
        // 这两个 ID 由多家鼠标共用，不能据此指定品牌。
        (0x248A, 0x5B2E | 0x5B2F) => (Delux, Mouse, "2.4G 无线鼠标（248A）"),
        (0x258A, 0x019D) => (Y95, Keyboard, "银雕 YD-Y95"),
        (0x260D, 0x1114 | 0x1156 | 0x1257) => (Dareu, Mouse, "达尔优 2.4G 鼠标"),
        (0x260D, 0x1175) => (Dareu, Mouse, "达尔优 A950 Air"),
        (0x260D, 0x1261) => (Dareu, Mouse, "达尔优 TM290"),
        (0x2F68, 0x8041) => (K330, Keyboard, "DURGOD K330W"),
        (0x3142, 0x00C3) => (Ht6, Headphones, "FIFINE HT6 Wireless"),
        (0x320F, 0x50C3) => (Akko, Keyboard, "AJAZZ AK992"),
        (0x320F, 0x2260) => (Akko, Mouse, "Delux M900 Pro 4K"),
        (0x363C, _) => (Hechi, Mouse, hechi_name(pid)?),
        (0x36F9, 0xAA20) => (X7, Mouse, "CROCIRIS X7"),
        (
            0x372E,
            0x1027 | 0x1029 | 0x103D | 0x105E | 0x106E | 0x107B | 0x107C | 0x108A | 0x108D,
        ) => (Beiyin, Mouse, "前行者鼠标"),
        (0x372E, 0x10F8 | 0x10F9) => (Ipi, Mouse, "IPI 雾"),
        (0x38A6, 0x0021 | 0x0030) => (G9, Headphones, "AULA G9"),
        (0x38A6, 0x0001) => (AulaAudio, Headphones, "AULA A7 Pro"),
        (0x38A6, 0x001A) => (AulaAudio, Headphones, "AULA G7 Pro V2 / A7 Max"),
        (0x38A6, 0x0025) => (AulaAudio, Headphones, "AULA G7 V2"),
        (0x38A6, 0x0027) => (AulaAudio, Headphones, "AULA G7 Max"),
        (0x38A6, 0x0029) => (AulaAudio, Headphones, "AULA G7L"),
        (0x38A6, 0x28F9) => (AulaMouse, Mouse, "狼蛛 X5"),
        (0x38A6, 0x28FD) => (AulaMouse, Mouse, "狼蛛 L9"),
        (0x38A6, 0x2F1A) => (AulaMouse, Mouse, "狼蛛昆仑 L5 / L5 Ultra"),
        (0x38EE, 0x0024) => (Akko, Mouse, "Akko V9 MAX"),
        (0x38EE, 0x000F) => (Akko, Mouse, "Akko / Wobkey 2.4G"),
        (0x4C4A, 0x4155) => (AulaAudio, Headphones, "AULA G7 Pro"),
        _ => return None,
    })
}

fn hechi_name(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0xED1C | 0xFC1C => "AJAZZ AJ200P",
        0xED00 | 0xED05 | 0xED08 | 0xED0A | 0xED0C | 0xED1E | 0xED26 | 0xFC08 | 0xFC0A | 0xFC0C
        | 0xFC1E | 0xFC26 => "AJAZZ AJ200",
        0xEA00 | 0xEA01 => "AUSDOM M06 Pro",
        0xEA03 => "AUSDOM M05 Pro",
        0xFD01 | 0xFD02 => "AUSDOM G03 SE",
        0xFD05 | 0xFD06 => "AUSDOM G03 GT",
        0xFD07 | 0xFD08 => "AUSDOM G02",
        0xFD09 | 0xFD0A => "AUSDOM G02 Max",
        0xFF92 => "AUSDOM G04 AIR NearLink",
        0xFF93 => "AUSDOM G04 AIR",
        0xFF94 | 0xFF95 => "AUSDOM G03 AIR",
        0xFF98 | 0xFF99 => "AUSDOM G03 Pro",
        0xFF9A | 0xFF9B => "AUSDOM G04 Pro",
        0xFF9C | 0xFF9D => "AUSDOM G04 Ultra",
        0xFF9E | 0xFF9F => "AUSDOM G03 Ultra",
        _ => return None,
    })
}

// 先按型号分派，已确认离线或集合不符时不能再由宽泛的旧路径发起查询。
pub(super) fn handles(vid: u16, pid: u16) -> bool {
    model(vid, pid).is_some()
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let (protocol, kind, mut name) = model(receiver.vid, receiver.pid)?;
    batch.remaining()?;
    let col = protocol.collection(receiver)?;
    // 不带 Feature 的接收器仍走已有 AW610M 路径；另两种描述符仅用中断读写。
    if protocol == Aw610m && col.pid == 0x4EC0 && col.feature_len == 0 {
        return super::global_misc::query(receiver, activity, batch);
    }
    if (kind == Kind::Keyboard && protocol != K330 && any_keyboard_key_pressed())
        || (matches!(protocol, G9 | AulaAudio)
            && (process_running("aula-headset-driver.exe") || process_running("aula headset.exe")))
    {
        return None;
    }
    if matches!(protocol, G9 | AulaAudio | Beiyin | EweadnUsb | Y95)
        && !col.product.trim().is_empty()
    {
        name = col.product.trim();
    }
    let (level, charging) = match protocol {
        G9 | K330 => protocol.listen(col, batch),
        Delux => {
            let seq = activity.state_mut::<u8>(&format!("{}#248a", receiver.instance));
            // 序号 0 保留，每个实体独立循环 1..255。
            *seq = seq.wrapping_add(1).max(1);
            protocol.feature(col, batch, &[0x0C, 1, 0x20, 0, *seq], 50, 4)
        }
        Beiyin => protocol.feature(col, batch, &[3, 0x22, 0x50, 0, 2, 0x4F, 0x81], 100, 4),
        Y95 => protocol.feature(col, batch, Y95_BATTERY, 25, 3),
        _ => protocol.interrupt(col, batch),
    }?;
    Some(vec![UsbReading::named(name, kind, level, charging)])
}

type Power = (u8, Option<bool>);
const Y95_BATTERY: &[u8] = &[9, 0x87, 0, 0, 1, 0, 2];
const TELINK: &[u8] = &[4, 0x20, 0, 0x1A, 6];

impl Protocol {
    fn listen(self, col: &Collection, batch: &Batch) -> Option<Power> {
        // G9 的主动 06 指令会改音效；Infinite Link 也只接收自发状态。
        let (window, packets) = match self {
            G9 => (3000, 32),
            K330 => (650, 12),
            _ => return None,
        };
        let mut dev = col.open_read_only()?;
        let end = Instant::now() + Duration::from_millis(window);
        for _ in 0..packets {
            let report = dev.read_raw(batch, end.checked_duration_since(Instant::now())?)?;
            if let Some(power) = self.parse(&report) {
                return Some(power);
            }
        }
        None
    }

    fn feature(
        self,
        col: &Collection,
        batch: &Batch,
        request: &[u8],
        wait: u64,
        attempts: usize,
    ) -> Option<Power> {
        let mut dev = col.open_read_write()?;
        let timeout = Duration::from_millis(300);
        if !dev.set_feature(batch, request, timeout) {
            return None;
        }
        // 设备更新 Feature 有延时；只补读，不重复发送请求。
        for _ in 0..attempts {
            if !batch.sleep(Duration::from_millis(wait)) {
                break;
            }
            if let Some(r) = dev.get_feature(batch, request[0], timeout)
                && let Some(power) = self.parse(&r)
            {
                return Some(power);
            }
        }
        None
    }

    fn interrupt(self, col: &Collection, batch: &Batch) -> Option<Power> {
        let mut dev = col.open_read_write()?;
        let timeout = Duration::from_millis(match self {
            Cd28s => 2000,
            Ht6 => 1000,
            Aw610m | AulaAudio | Ipi => 800,
            X7 => 400,
            Hechi | Rog | Falchion | AulaMouse => 500,
            _ => 600,
        });
        let gate: &[u8] = match self {
            K63 => &[4, 0xAA, 0, 0xAA],
            AulaMouse => &[0x0B, 0xD0],
            Ipi => &[8, 0xFD, 0, 0xFA],
            Dareu => &jm(3),
            EposRx => &[1, 0xEB, 0xFE, 1, 0, 4, 0, 1, 0, 4, 0, 0x7A, 0, 1, 0, 9],
            _ => &[],
        };
        if !gate.is_empty()
            && !dev.write_read_until(batch, gate, timeout, |r| {
                if echo(r, gate) {
                    return None;
                }
                self.online(r)
            })?
        {
            return None;
        }
        let request: &[u8] = match self {
            Aw610m => &[0, 0xC0, 0x0A],
            Akko => &[4, 0, 0, 0x1A, 6],
            Mx3 => &[4, 0x72, 0, 0x1A, 3, 0, 0, 0x55],
            Mx2 => TELINK,
            K63 => &[4, 0xA0, 0, 0x9A, 6],
            M50 => &[0xA0, 2],
            EweadnUsb => &[0, 0x30, 0, 1],
            Rog | Falchion => &[0, 0x12, 1],
            Cd28s => &[5, 0x20, 0, 0x1A, 6],
            EposRx | EposUsb => &[
                1,
                0xEB,
                0xFE,
                1,
                0,
                4,
                0,
                if self == EposRx { 5 } else { 1 },
                0,
                4,
                0,
                0xA5,
                0,
                0x12,
                0,
                3,
            ],
            Dareu => &jm(4),
            Ht6 | AulaAudio => &[0x55, 0x65, 1],
            Hechi => &[0x0B, 0x13],
            X7 => &[0, 0xAA, 0x12],
            Ipi => &[8, 2, 0, 0, 0, 0xF5],
            AulaMouse => &[0x0B, 0x81],
            _ => return None,
        };
        if matches!(self, Akko | Mx3) {
            // 只有首种请求无应答才试带校验的 1A；明确休眠时不再发送。
            if let Some(result) = dev.write_read_until(batch, request, timeout, |r| {
                (r.len() == 64 && r[0] == 4 && r[3] == 0x1A && !echo(r, request))
                    .then(|| self.parse(r))
            }) {
                return result;
            }
            return dev.write_read_until(batch, TELINK, timeout, |r| self.parse(r));
        }
        dev.write_read_until(batch, request, timeout, |r| {
            let power = self.parse(r)?;
            // HECHI 两种输入 ID 都有固件使用，只收当前集合声明的那一种。
            (self != Hechi || descriptor::report(col, HidP_Input, r[0], 64)).then_some(power)
        })
    }

    fn online(self, r: &[u8]) -> Option<bool> {
        match self {
            K63 if r.len() == 64 && r[0] == 4 && r[3] == 0xAA && r[7] == 0 => Some(r[8] == 0xFF),
            AulaMouse if r.len() == 64 && r.starts_with(&[0x0A, 0xD0]) && r[3] == 0 => {
                Some(r[4] == 1)
            }
            // 初始信息末尾的包长与校验同时排除回显和其他主动上报。
            Ipi if r.len() == 64 && r.starts_with(&[8, 0xFD, 0]) => {
                Some(r[12] == 64 && sum_u8(&r[..14]) == 0xFF)
            }
            Dareu if r.len() == 17 && r.starts_with(&[8, 3]) && sum_u8(r) == 0x55 => {
                Some(r[6] == 1)
            }
            EposRx if epos_response(r, 0, 1, 9) => Some(r[17] == 1),
            _ => None,
        }
    }

    fn parse(self, r: &[u8]) -> Option<Power> {
        if r.len() != self.report_len() && !(self == Y95 && (10..520).contains(&r.len())) {
            return None;
        }
        let (level, charging) = match self {
            Aw610m if r.starts_with(&[0, 0xC0, 0x0A, 4]) && r[7] <= 1 => (r[11], Some(r[7] == 1)),
            Rog | Falchion if r.starts_with(&[0, 0x12, 1]) => {
                // Falchion 的第 6 字节是粗粒度档位，精确百分比在第 11 字节。
                (r[if self == Falchion { 11 } else { 6 }], Some(r[9] == 1))
            }
            Akko | Mx3 if r[0] == 4 && r[3] == 0x1A && r[7] < 0xFE => (r[8], Some(r[9] == 1)),
            Mx2 if r.starts_with(&[4, 0x20]) && r[3] == 0x1A && r[7] == 0 && r[9] <= 1 => {
                (r[8], Some(r[9] == 1))
            }
            K63 if r[0] == 4 && r[3] == 0x9A && r[7] == 0 => (r[8], Some(r[9] == 1)),
            M50 if r.starts_with(&[0xA1, 2]) && r[20..22] == [2, 0x25] => (r[22], None),
            Cd28s if r[0] == 5 && r[3] == 0x1A && r[7] < 0xFE && r[9] <= 2 => {
                (r[8], Some(r[9] != 0))
            }
            EweadnUsb
                if r.starts_with(&[0, 0x30, 0, 1, 0x0B])
                    && r[5..9].iter().all(|b| (0x20..=0x7E).contains(b))
                    && r[13] <= 1
                    && r[15] == 1 =>
            {
                (r[14], Some(true))
            }
            Beiyin if matches!(r, [3, 0x50, 0, 0x0B, 0 | 2, 1, ..]) => packed(r[6]),
            Delux if r[0] == 0x0C && r[2] == 0x20 => (r[18], Some(r[19] == 1)),
            Y95 if r.starts_with(Y95_BATTERY) => (r[8], None),
            K330 if matches!(r, [0, 0x83, 7, 0xE3, 0 | 0x10, 0xC1, 1, 0, 1, ..]) => (r[9], None),
            EposRx | EposUsb if epos_response(r, if self == EposRx { 4 } else { 0 }, 0x12, 3) => {
                (r[17], None)
            }
            Dareu if r.starts_with(&[8, 4]) && sum_u8(r) == 0x55 && r[7] <= 2 && r != jm(4) => {
                // 已通过 08 03 在线检查，非回显的 0% 是有效值。
                return (r[6] <= 100).then_some((r[6], Some(r[7] != 0)));
            }
            Hechi if matches!(r, [0x0A | 0x0B, 0x13, _, 0, ..]) => match r[20] {
                1 => (r[18], None),
                0 => (r[18], Some(r[17] == 1)),
                _ => return None,
            },
            X7 if matches!(r, [0, 0x55, 0x12, _, 0, ..]) && r[8] & 0x0F == 1 => {
                (r[6], Some(r[5] == 1))
            }
            Ipi if r.starts_with(&[8, 2, 0])
                && r[3] & 0x10 == 0
                && r[4] == 4
                && r[6] == 1
                && sum_u8(&r[..10]) == 0xFF =>
            {
                packed(r[7])
            }
            G9 if r.starts_with(&[0xAB, 0x47, 0x4D, 0x86]) => match r[4..] {
                // G9 换电池，长帧末尾是音效与空间音频标志，不能推断充电。
                [3, 1, 1, pct, ..] | [4, 1, pct, ..] => (pct, None),
                _ => return None,
            },
            AulaAudio | Ht6 if r.starts_with(&[0x55, 0x65]) => match r[3] {
                2 | 3 => (r[2], Some(r[3] == 3)),
                // AULA 充电态 00 可能与补零后的 55 65 01 查询完全相同。
                0 if self == AulaAudio && (r[2] != 1 || r[4..].iter().any(|&b| b != 0)) => {
                    (r[2], Some(true))
                }
                4 if self == AulaAudio && r[2] == 100 => (100, Some(true)),
                _ => return None,
            },
            AulaMouse if matches!(r, [0x0A, 0x81, _, 0, ..]) && r[17] <= 1 => {
                (r[18], Some(r[17] == 1))
            }
            _ => return None,
        };
        (1..=100).contains(&level).then_some((level, charging))
    }
}

fn packed(byte: u8) -> Power {
    (byte & 0x7F, Some(byte & 0x80 != 0))
}

fn echo(report: &[u8], request: &[u8]) -> bool {
    report.starts_with(request) && report[request.len()..].iter().all(|&b| b == 0)
}

fn epos_response(r: &[u8], target: u8, group: u8, command: u8) -> bool {
    // 有线耳机和接收器本身回 0，经接收器转发的耳机电量回 4。
    r.len() == 107
        && r.starts_with(&[1, 0xEB, 0xFE, 1, 0, 4, 0, target, 0, 6, 0])
        && r[13..17] == [group, 0, command, 0]
        && r[18] == 0
}

fn jm(command: u8) -> [u8; 17] {
    let mut r = [0; 17];
    r[0..2].copy_from_slice(&[8, command]);
    r[16] = compx_checksum(&r[..16]);
    r
}
