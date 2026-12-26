//! ZhuAudio ZG4：FF05 上先确认无线链路，再读耳机的 07 属性。

use super::*;
use std::collections::BTreeSet;

const STATUS: [u8; 9] = [0xCD, 7, 0xAA, 0x5A, 0xCC, 0x80, 0x51, 1, 2];

fn crc16(data: &[u8]) -> u16 {
    // 链路帧用 CRC-16/ARC，低字节在前；耳机的 FF 内帧不带此校验。
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0xA001 };
        }
    }
    crc
}

fn connected(payload: &[u8]) -> Option<bool> {
    let data = match payload {
        [0xAA, 0xCC, ..] => payload,
        [total, 0xAA, 0xCC, _, len, ..] if len.checked_add(7) == Some(*total) => &payload[1..],
        _ => return None,
    };
    let &[_, _, _, length @ 1..=57, lo, hi, 2, status, ..] = data else {
        return None;
    };
    // 两种固件的 length 是否包含命令字不同，只有一种校验范围吻合才可信。
    let len = usize::from(length);
    let valid = [len, len + 1]
        .into_iter()
        .filter(|&size| {
            size >= 2
                && 6 + size <= data.len()
                && data[6 + size..].iter().all(|&b| b == 0)
                && crc16(&data[6..6 + size]) == u16::from_le_bytes([lo, hi])
        })
        .count();
    (valid == 1).then_some(status == 1)
}

#[derive(Default)]
struct Sequences {
    last: u8,
    pending: BTreeSet<u8>,
}

impl Sequences {
    // 超时不能证明设备取消了命令；同一实例里只释放收到有效电量的序号。
    fn reserve(&mut self) -> Option<u8> {
        for _ in 0..256 {
            self.last = self.last.wrapping_add(1);
            if self.pending.insert(self.last) {
                return Some(self.last);
            }
        }
        None
    }
}

#[derive(Default)]
struct Fragments {
    frame: Vec<u8>,
    marker: u8,
    total: usize,
}

impl Fragments {
    // 外层 None 表示分片链损坏，立即结束本次查询，禁止从下一段重启拼包。
    fn push(&mut self, data: &[u8]) -> Option<Option<Vec<u8>>> {
        if data.len() != 63 {
            return None;
        }
        match data[0] {
            0xFF if self.frame.is_empty() => {
                let end = usize::from(data[2]) + 4;
                let (body, pad) = data.split_at_checked(end)?;
                pad.iter().all(|&b| b == 0).then(|| Some(body.to_vec()))
            }
            0xEE | 0xEA => {
                let declared = usize::from(u16::from_le_bytes([data[3], data[4]]));
                if self.frame.is_empty() {
                    if !(5..=1024).contains(&declared) {
                        return None;
                    }
                    self.marker = data[0];
                    self.total = declared;
                } else if declared != 0 || data[0] != self.marker {
                    return None;
                }
                let left = self.total.checked_sub(self.frame.len())?;
                let count = left.min(58);
                if data[2] != 0
                    || usize::from(data[1] & 0x7F) != self.frame.len() / 58
                    || (data[1] & 0x80 != 0) != (left <= 58)
                    || data[5 + count..].iter().any(|&b| b != 0)
                {
                    return None;
                }
                self.frame.extend_from_slice(&data[5..5 + count]);
                Some((left <= 58).then(|| std::mem::take(&mut self.frame)))
            }
            0xFF => None,
            _ => Some(None),
        }
    }
}

fn battery(frame: &[u8], seq: u8) -> Option<(u8, bool)> {
    let [0xFF, actual, len, body @ .., 0xAA] = frame else {
        return None;
    };
    if *actual != seq || usize::from(*len) != body.len() {
        return None;
    }
    let [7, value, _, _, ..] = body.strip_prefix(&[0xFE]).unwrap_or(body) else {
        return None;
    };
    let percent = value & 0x7F;
    (1..=100)
        .contains(&percent)
        .then_some((percent, value & 0x80 != 0))
}

pub(super) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = unique_collection(receiver, 0xFF05, 1)?;
    if col.interface != Some(4) || col.product != "ZhuAudio ZG4" || !sole_pair(col, 0xCE, 0xCD, 64)
    {
        return None;
    }
    let sequences = activity.state_mut::<Sequences>(&format!("{}#zg4", receiver.instance));
    if sequences.pending.len() == 256 {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    // 状态和属性共用一次预算，状态超时不占用耳机序号。
    let deadline = batch.deadline.min(Instant::now() + Duration::from_secs(2));
    if !handle.write(batch, &STATUS, Duration::from_millis(400)) {
        return None;
    }
    let mut fragments = Fragments::default();
    let mut current = None;
    for n in 0..32 {
        let raw = handle.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
        if Instant::now() >= deadline {
            return None;
        }
        if raw.len() != 64 || raw[0] != 0xCE {
            continue;
        }
        let data = &raw[1..];
        match connected(data) {
            Some(false) => return None,
            Some(true) if current.is_none() && n < 31 => {
                let remaining = deadline.checked_duration_since(Instant::now())?;
                batch.remaining()?;
                let seq = sequences.reserve()?;
                let request = [0xCD, 0xEE, 0x80, 0, 6, 0, 0xFF, seq, 2, 0xFE, 7, 0xAA];
                if !handle.write(batch, &request, remaining.min(Duration::from_millis(400))) {
                    return None;
                }
                current = Some(seq);
            }
            _ => {}
        }
        if let Some(seq) = current
            && let Some(frame) = fragments.push(data)?
            && let Some((level, charging)) = battery(&frame, seq)
        {
            sequences.pending.remove(&seq);
            return Some(build_reading(
                receiver,
                "ZhuAudio ZG4",
                Kind::Headphones,
                Some(level),
                Some(charging),
                false,
                None,
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_crc_prefix_and_padding_are_all_required() {
        assert_eq!(crc16(&STATUS[7..]), 0x5180);
        let mut status = report_with_prefix::<63>(&[9, 0xAA, 0xCC, 7, 2, 0xC0, 0xA0, 2, 1]);
        assert_eq!(connected(&status), Some(true));
        status[0] = 10;
        assert_eq!(connected(&status), None);
        status[0] = 9;
        status[8] = 0;
        assert_eq!(connected(&status), None);
        let crc = crc16(&[2, 0]);
        status[5..7].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(connected(&status), Some(false));
        status[62] = 1;
        assert_eq!(connected(&status), None);
    }

    #[test]
    fn rejects_echo_and_late_or_invalid_levels() {
        let frame = [0xFF, 33, 5, 0xFE, 7, 0x80 | 26, 9, 4, 0xAA];
        assert_eq!(battery(&frame, 33), Some((26, true)));
        assert_eq!(battery(&frame, 32), None);
        assert_eq!(battery(&[0xFF, 33, 2, 0xFE, 7, 0xAA], 33), None);
        assert_eq!(battery(&[0xFF, 33, 4, 7, 0x80, 2, 4, 0xAA], 33), None);
        assert_eq!(battery(&[0xFF, 33, 4, 7, 101, 2, 4, 0xAA], 33), None);
        assert_eq!(
            battery(&[0xFF, 33, 4, 7, 32, 2, 4, 0xAA], 33),
            Some((32, false))
        );
        let mut data = report_with_prefix::<63>(&frame);
        assert_eq!(Fragments::default().push(&data), Some(Some(frame.to_vec())));
        data[56] = 4;
        assert_eq!(Fragments::default().push(&data), None);
    }

    #[test]
    fn reassembly_requires_same_chain_contiguous_index_and_exact_tail() {
        let first = report_with_prefix::<63>(&[0xEA, 0, 0, 60, 0, 0xFF, 9, 56, 7, 44, 2, 1]);
        let mut last = report_with_prefix::<63>(&[0xEA, 0x81, 0, 0, 0, 3, 0xAA]);
        let assemble = |last: &[u8]| {
            let mut fragments = Fragments::default();
            assert_eq!(fragments.push(&first), Some(None));
            fragments.push(last)
        };
        assert_eq!(
            battery(&assemble(&last).unwrap().unwrap(), 9),
            Some((44, false))
        );
        last[0] = 0xEE;
        assert_eq!(assemble(&last), None);
        last[0] = 0xEA;
        last[1] = 0x82;
        assert_eq!(assemble(&last), None);
        assert_eq!(assemble(&first), None);
    }

    #[test]
    fn timeout_reservations_survive_wrap() {
        let mut seq = Sequences::default();
        assert_eq!(seq.reserve(), Some(1));
        for _ in 0..510 {
            let n = seq.reserve().unwrap();
            assert_ne!(n, 1);
            seq.pending.remove(&n);
        }
        for _ in 0..255 {
            assert!(seq.reserve().is_some());
        }
        assert_eq!(seq.reserve(), None);
    }
}
