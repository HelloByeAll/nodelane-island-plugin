//! HS6209 接收器仅用 B5 01 查状态。心跳和寄存器中的 40 是连接标志。

use super::{
    Batch, IO_TIMEOUT, Kind, Miss, UsbReading, UsbReceiver, pair, product, receive, unique,
};

static STATUS: [u8; 8] = [0xB5, 1, 0, 0, 0, 0, 0, 0];

fn level(r: &[u8]) -> Option<u8> {
    let [0xB5, 1, _, raw, _, _, _, _] = r else {
        return None;
    };
    let pct = raw & 0x7F;
    (1..=100).contains(&pct).then_some(pct)
}

fn retry_control(vid: u16, pid: u16, miss: Miss) -> bool {
    // 只有 1EA7:0064 可能忽略中断 OUT，静默后重发一次同一查询。
    (vid, pid, miss) == (0x1EA7, 0x0064, Miss::Silent)
}

pub(super) fn query(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, 0xFFB5, 1, |c| pair(c, 0xB5, 8))?;
    let mut h = col.open_read_write()?;
    let _ = h.flush_queue();
    h.write(batch, &STATUS, IO_TIMEOUT).then_some(())?;
    let pct = match receive(&mut h, batch, 1500, 16, level) {
        Ok(pct) => pct,
        Err(miss) if retry_control(col.vid, col.pid, miss) => {
            h.set_output_report(batch, &STATUS, IO_TIMEOUT)
                .then_some(())?;
            receive(&mut h, batch, 1500, 16, level).ok()?
        }
        Err(_) => return None,
    };
    Some(UsbReading::named(
        product(col, "2.4G 无线鼠标"),
        Kind::Mouse,
        pct,
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_silent_0064_from_1ea7_can_use_control_output() {
        assert!(retry_control(0x1EA7, 0x0064, Miss::Silent));
        assert!(!retry_control(0x1EA7, 0x0064, Miss::Rejected));
        assert!(!retry_control(0x1EA7, 0x0066, Miss::Silent));
        assert!(!retry_control(0x32C2, 0x0064, Miss::Silent));
        assert!(!retry_control(0x32C2, 0x0066, Miss::Silent));
    }

    #[test]
    fn ignores_link_packets_echoes_and_high_bits() {
        let mut r = STATUS;
        assert_eq!(level(&r), None);
        r[3] = 0x80 | 27;
        assert_eq!(level(&r), Some(27));
        assert_eq!(level(&r[..7]), None);
        r[1] = 0x67;
        r[7] = 0x40;
        assert_eq!(level(&r), None);
        r[1] = 5;
        assert_eq!(level(&r), None);
    }
}
