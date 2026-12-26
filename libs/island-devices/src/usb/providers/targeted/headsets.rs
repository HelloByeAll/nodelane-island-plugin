//! 充电盒和 N9 的电量都跨报告传输，每次查询独立组包。

use super::{AmCase, Batch, Duration, HidHandle, Instant, N9, Power, WRITE, drain, frame, power};

pub(super) fn case(handle: &mut HidHandle, batch: &Batch) -> Option<Power> {
    // FACT-CMD 3 只读充电盒；13 字节一片。固件可能省略确认，但不能接受其他命令的确认。
    for (i, chunk) in br#"{"FACT-CMD":3}"#.chunks(13).enumerate() {
        let mut request = frame::<21>(&[2, 0xEE, 0xEE, i as u8, 2], &[0xEF, 0xEF]);
        request[5..5 + chunk.len()].copy_from_slice(chunk);
        if !handle.write(batch, &request, WRITE) {
            return None;
        }
        if let Some(ack) = handle.read_raw(batch, Duration::from_millis(100))
            && (ack.len() != 21
                || !ack.starts_with(&[2, 0x55, 0x55, i as u8])
                || !ack.ends_with(&[0x5F, 0x5F]))
        {
            return None;
        }
    }
    drain(handle, batch)?;
    if !batch.sleep(Duration::from_secs(1)) || !handle.write(batch, AmCase.request(), WRITE) {
        return None;
    }
    case_status(|timeout| handle.read_raw(batch, timeout))
}

pub(super) fn case_status(mut next: impl FnMut(Duration) -> Option<Vec<u8>>) -> Option<Power> {
    let mut payload = Vec::new();
    let mut total = 0;
    for index in 0..16 {
        let r = next(Duration::from_millis(if index == 0 { 100 } else { 15 }))?;
        if r.len() != 21
            || !r.starts_with(&[2, 0xEE, 0xEE, index])
            || !r.ends_with(&[0, 0xEF, 0xEF])
        {
            return None;
        }
        if index == 0 {
            total = r[4];
        }
        if !(1..=16).contains(&total) || r[4] != total {
            return None;
        }
        payload.extend_from_slice(&r[5..18]);
        if index + 1 == total {
            break;
        }
    }
    // 只认平铺的 ASCII 状态字段（固件也会返回未加引号的 on/off）。
    // shortcut: 拒绝嵌套结构和转义字符串，若新固件确有这些字段再引入完整 JSON 解析。
    let text = std::str::from_utf8(&payload)
        .ok()?
        .trim_end_matches('\0')
        .trim_ascii();
    if !text.is_ascii() {
        return None;
    }
    let mut level = None;
    for field in text.strip_prefix('{')?.strip_suffix('}')?.split(',') {
        let (key, value) = field.split_once(':')?;
        let key = quoted(key.trim_ascii())?;
        let value = value.trim_ascii();
        let number = !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_digit())
            && (value.len() == 1 || !value.starts_with('0'));
        if key == "UPDATE-BAT-CHA" {
            if level.is_some() || !number {
                return None;
            }
            level = Some(value.parse().ok()?);
        } else if !number
            && !matches!(value, "on" | "off" | "true" | "false" | "null")
            && quoted(value).is_none()
        {
            return None;
        }
    }
    power(level?, None)
}

fn quoted(value: &str) -> Option<&str> {
    let s = value.strip_prefix('"')?.strip_suffix('"')?;
    (!s.contains(['\\', '"']) && !s.bytes().any(|b| b.is_ascii_control())).then_some(s)
}

pub(super) fn akg(handle: &mut HidHandle, batch: &Batch) -> Option<Power> {
    // 07 必须走控制读取。首次打开常积压十余片，先等约 1 秒内的空闲快照，再单次查询。
    let interval = Duration::from_millis(50);
    let mut sent = false;
    let mut left = 20;
    let mut stream = Race::default();
    while left > 0 {
        batch.remaining()?;
        left -= 1;
        let start = Instant::now();
        if let Some(raw) = handle.get_input_report(batch, 7, interval)
            && raw.len() == 62
        {
            let data = fragment(&raw)?;
            if !sent {
                if data.is_empty() {
                    handle.write(batch, N9.request(), WRITE).then_some(())?;
                    sent = true;
                    left = 60;
                }
            } else if let Some(level) = stream.push(data).ok()? {
                return power(level, None);
            }
        }
        if !batch.sleep(interval.saturating_sub(start.elapsed())) {
            return None;
        }
    }
    None
}

pub(super) fn fragment(r: &[u8]) -> Option<&[u8]> {
    // 长度之后可能残留上一次的电量和确认，空闲也只看长度。
    if r.len() != 62 || r[0] != 7 || (r[1] != 0 && r[2] != 0x80) {
        return None;
    }
    r.get(3..3 + usize::from(r[1]))
}

#[derive(Default)]
pub(super) struct Race {
    pending: Vec<u8>,
    last: Vec<u8>,
    acknowledged: bool,
}

impl Race {
    pub(super) fn push(&mut self, data: &[u8]) -> Result<Option<u8>, ()> {
        if data.is_empty() {
            self.last.clear();
            return Ok(None);
        }
        if self.last == data {
            return Ok(None);
        }
        self.last.clear();
        self.last.extend_from_slice(data);
        self.pending.extend_from_slice(data);
        let mut level = None;
        // 一片可能装多条 RACE 消息，一条消息也可能跨片。只取本轮 D6 0C 成功确认之后的结果。
        while self.pending.len() >= 4 {
            let r = &self.pending;
            let len = 4 + usize::from(u16::from_le_bytes([r[2], r[3]]));
            if r[0] != 5 || !matches!(r[1], 0x5B..=0x5D) || !(6..=1024).contains(&len) {
                return Err(());
            }
            let Some(message) = r.get(..len) else {
                return Ok(None);
            };
            if message[4..6] == [0xD6, 0x0C] {
                match (message[1], &message[6..]) {
                    (0x5B, [0]) => {
                        self.acknowledged = true;
                        level = None;
                    }
                    (0x5B, _) => return Err(()),
                    (0x5D, [0, 0, pct @ 1..=100]) if self.acknowledged => level = Some(*pct),
                    (0x5D, _) if self.acknowledged => return Err(()),
                    _ => {}
                }
            }
            self.pending.drain(..len);
        }
        Ok(level.filter(|_| self.pending.is_empty()))
    }
}
