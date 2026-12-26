//! 仅处理 20B 无线端的连续分片版本。产品串 X98 的逐片等待版本仍由 compx_atk 处理。

use super::*;

fn fragments(sync: &mut u8) -> [[u8; 20]; 5] {
    let mut query = [0; 64];
    query[..5].copy_from_slice(&[9, 0x87, 0, 0, 1]);
    query[63] = !sum_u8(&query[..63]);
    let mut packets = [[0; 20]; 5];
    for (index, chunk) in query.chunks(14).enumerate() {
        // 三个计数字段的最高位组成滚动同步号；片校验不含外层报告 ID。
        *sync = sync.wrapping_add(1) & 7;
        let p = &mut packets[index];
        p[0..5].copy_from_slice(&[
            9,
            0x66,
            5 | ((*sync & 4) << 5),
            (index as u8 + 1) | ((*sync & 2) << 6),
            chunk.len() as u8 | ((*sync & 1) << 7),
        ]);
        let end = chunk.len() + 5;
        p[5..end].copy_from_slice(chunk);
        p[end] = sum_u8(&p[1..end]);
    }
    packets
}

fn decode(data: &[u8]) -> Option<(u8, bool)> {
    // 直回的 20B 报告没有整包校验。重组的 63B 帧虽省略 ID，求和仍须计入 09。
    let data = match data {
        [0xFE, 5, ..] => data,
        [9, body @ ..] if data.len() == 20 || (data.len() == 64 && sum_u8(data) == 255) => body,
        [0x87, ..] if data.len() == 63 && sum_u8(data).wrapping_add(9) == 255 => data,
        _ => return None,
    };
    let (level, flags) = match data {
        [0xFE, 5, level, flags, ..] => (level, flags),
        [0x87, 0, 0, 1, 0, 2..=56, level, flags, ..] => (level, flags),
        _ => return None,
    };
    (1..=100)
        .contains(level)
        .then_some((*level, flags & 0xF0 != 0))
}

fn append(packet: &[u8], body: &mut Vec<u8>) -> Option<[u8; 6]> {
    if packet.len() != 20 || !packet.starts_with(&[9, 0x66]) {
        return None;
    }
    let count = packet[2] & 127;
    let part = packet[3] & 127;
    let len = usize::from(packet[4] & 127);
    // 仅接受单片电量推送或五片状态回复，不确认来源不明的分片或空 ACK。
    if !matches!(
        (count, part, len),
        (1, 1, 4..=14) | (5, 1..=4, 14) | (5, 5, 7 | 8)
    ) || sum_u8(&packet[1..5 + len]) != packet[5 + len]
    {
        return None;
    }
    let data = &packet[5..5 + len];
    if part == 1 {
        if !data.starts_with(&[0xFE, 5])
            && !(count == 5 && matches!(data, [0x87, 0, ..] | [9, 0x87, 0, ..]))
        {
            return None;
        }
        body.clear();
    }
    let offset = usize::from(part - 1) * 14;
    if offset == body.len() {
        body.extend_from_slice(data);
    } else if body.get(offset..) != Some(data) {
        return None;
    }
    // 重传片只补 ACK。清除长度、保留同步位，否则固件将一直重发。
    let mut ack = [9, 0x66, packet[2], packet[3], packet[4] & 128, 0];
    ack[5] = sum_u8(&ack[1..5]);
    Some(ack)
}

fn transact(session: &mut Session, batch: &Batch) -> Option<(u8, bool)> {
    let handle = &mut session.handle;
    let mut body = Vec::with_capacity(64);
    // 两轮之间也会收到推送；旧查询的剩余片只确认，不能当作这轮的应答。
    let mut push = None;
    for _ in 0..64 {
        let Some(packet) = handle.read_raw(batch, Duration::from_millis(1)) else {
            break;
        };
        let Some(ack) = append(&packet, &mut body) else {
            continue;
        };
        if !handle.write(batch, &ack, WRITE) {
            return None;
        }
        if packet[2] & 127 == packet[3] & 127 && body.starts_with(&[0xFE, 5]) {
            push = Some(decode(&body));
        }
    }
    if let Some(value) = push {
        return value;
    }
    body.clear();
    for request in fragments(&mut session.sync) {
        if !handle.write(batch, &request, WRITE) || !batch.sleep(Duration::from_millis(8)) {
            return None;
        }
    }
    let deadline = Instant::now() + Duration::from_millis(1800);
    for _ in 0..64 {
        let packet = handle.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
        if packet.len() == 20 && packet.starts_with(&[9, 0x87]) {
            return decode(&packet);
        }
        let Some(ack) = append(&packet, &mut body) else {
            continue;
        };
        if !handle.write(batch, &ack, WRITE) {
            return None;
        }
        if packet[2] & 127 == packet[3] & 127 {
            return decode(&body);
        }
    }
    None
}

pub(super) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let col = unique(receiver, FF60, &[])?;
    let name = match receiver.pid {
        // 106C 的通用产品串也用于 IPI 极光65 Pro，不能仅凭这个 PID 指定具体型号。
        0x106C if col.product_lower() == "8k wireless receiver" => "8K 无线键盘",
        0x10B0 => "前行者 X98 Pro",
        0x10D5 => "前行者 ES98",
        _ => return None,
    };
    if col.interface != Some(2)
        || (col.input_len, col.output_len) != (20, 20)
        || col.unique_input_id() != Some(9)
        || col.unique_output_id() != Some(9)
        || col.supports_output(0)
        || any_keyboard_key_pressed()
    {
        return None;
    }
    let slot = session(receiver, col, activity);
    if slot.is_none() {
        *slot = Some(Session {
            path: col.path.clone(),
            handle: col.open_read_write()?,
            sync: 0,
        });
    }
    let Some((level, charging)) = transact(slot.as_mut()?, batch) else {
        *slot = None;
        return None;
    };
    Some(UsbReading::named(
        name,
        Kind::Keyboard,
        level,
        Some(charging),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireless_query_carries_sync_and_two_checksums() {
        let mut sync = 6;
        let packets = fragments(&mut sync);
        assert_eq!(sync, 3);
        assert_eq!(packets[0][..5], [9, 0x66, 0x85, 0x81, 0x8E]);
        assert_eq!(packets[1][..5], [9, 0x66, 5, 2, 14]);
        let mut data = Vec::new();
        for packet in packets {
            let end = 5 + usize::from(packet[4] & 127);
            assert_eq!(sum_u8(&packet[1..end]), packet[end]);
            data.extend_from_slice(&packet[5..end]);
        }
        assert_eq!(data.len(), 64);
        assert_eq!(&data[..5], &[9, 0x87, 0, 0, 1]);
        assert_eq!(sum_u8(&data), 255);
        assert_eq!(decode(&data[1..]), None);
    }

    #[test]
    fn push_ack_drops_length_and_ignores_invalid_levels() {
        let mut packet = [0; 20];
        packet[..9].copy_from_slice(&[9, 0x66, 1, 0x81, 0x84, 0xFE, 5, 69, 0x20]);
        packet[9] = sum_u8(&packet[1..9]);
        let mut body = Vec::new();
        let ack = append(&packet, &mut body).unwrap();
        assert_eq!(ack[4], 0x80);
        assert_eq!(ack[5], sum_u8(&ack[1..5]));
        assert_eq!(decode(&body), Some((69, true)));
        packet[9] ^= 1;
        assert!(append(&packet, &mut body).is_none());
        assert_eq!(decode(&[0xFE, 5, 0, 0]), None);
        let mut direct = [0; 20];
        direct[..9].copy_from_slice(&[9, 0x87, 0, 0, 1, 0, 2, 46, 0]);
        assert_eq!(decode(&direct), Some((46, false)));
        assert_eq!(decode(&direct[..9]), None);
        direct[7] = 255;
        assert_eq!(decode(&direct), None);
    }

    #[test]
    fn fragmented_status_checks_order_retransmission_and_whole_sum() {
        let mut reply = [0; 63];
        reply[..8].copy_from_slice(&[0x87, 0, 0, 1, 0, 2, 39, 0x10]);
        reply[62] = !sum_u8(&reply[..62]).wrapping_add(9);
        let mut body = Vec::new();
        for (index, data) in reply.chunks(14).enumerate() {
            let mut packet = [0; 20];
            packet[..5].copy_from_slice(&[9, 0x66, 5, index as u8 + 1, data.len() as u8]);
            let end = 5 + data.len();
            packet[5..end].copy_from_slice(data);
            packet[end] = sum_u8(&packet[1..end]);
            if index == 2 {
                assert!(append(&packet, &mut Vec::new()).is_none());
            }
            let ack = append(&packet, &mut body).unwrap();
            assert_eq!(append(&packet, &mut body), Some(ack));
        }
        assert_eq!(body, reply);
        assert_eq!(decode(&body), Some((39, true)));
        body[6] += 1;
        assert_eq!(decode(&body), None);
    }
}
