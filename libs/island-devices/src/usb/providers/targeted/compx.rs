//! 3554:FB35：Reload 的电压曲线不能用于同 PID 的通用 8K 接收器。

use super::{Power, Shared8k, frame, power, sum_u8};
use crate::usb::io::compx_checksum;
use windows::core::GUID;

pub(super) fn reload(r: &[u8]) -> Option<Power> {
    if r[1..3] != [4, 0] || r[7] > 1 || sum_u8(r) != 0x55 {
        return None;
    }
    let charging = r[7] == 1;
    let mv = u16::from_be_bytes([r[8], r[9]]);
    // 厂商每 5% 的毫伏标定点，区间内四舍五入。只有没报电压时才看百分比。
    const MV: [u16; 21] = [
        3050, 3420, 3480, 3540, 3600, 3660, 3720, 3760, 3800, 3840, 3880, 3920, 3940, 3960, 3980,
        4000, 4020, 4040, 4060, 4080, 4110,
    ];
    let level = match mv {
        0 => r[6],
        3050..=4109 => {
            let i = MV.partition_point(|&v| v <= mv) - 1;
            let step = MV[i + 1] - MV[i];
            let delta = ((mv - MV[i]) * 5 + step / 2) / step;
            (i as u8 * 5 + delta as u8).max(1)
        }
        4110..=4350 => 100 - u8::from(charging),
        _ => return None,
    };
    power(level, Some(charging))
}

fn identity() -> Option<[u8; 17]> {
    // 仅查询配对型号。两次查询各用独立随机数，不能沿用上次的请求或回包。
    let mut packet = frame::<17>(&[8, 1, 0, 0, 0, 8], &[]);
    packet[6..10].copy_from_slice(&GUID::new().ok()?.data1.to_le_bytes());
    packet[16] = compx_checksum(&packet[..16]);
    Some(packet)
}

pub(super) fn paired(mut exchange: impl FnMut(&[u8]) -> Option<Vec<u8>>) -> Option<Power> {
    let mut read = |request: &[u8]| {
        let r = exchange(request)?;
        (r.len() == 17
            && r[..3] == request[..3]
            && r != request
            && (1..=10).contains(&r[5])
            && sum_u8(&r) == 0x55)
            .then_some(r)
    };
    let model = read(&identity()?)?;
    if model[5] < 7 || !matches!(model[10..13], [41, 13 | 19 | 20 | 23, 5]) {
        return None;
    }
    let online = read(&frame::<17>(&[8, 3], &[0x4A]))?;
    if online[6] != 1 {
        return None;
    }
    let status = read(Shared8k.request())?;
    if status[5] < 2 || status[7] > 1 {
        return None;
    }
    let result = power(status[6], Some(status[7] == 1))?;
    // 读电量期间切换配对时丢弃本轮结果，不推断零售型号。
    let after = read(&identity()?)?;
    (after[5] >= 7 && after[10..13] == model[10..13]).then_some(result)
}
