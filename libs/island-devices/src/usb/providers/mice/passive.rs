use super::{
    ActivityTracker, Batch, Collection, Duration, INPUT, Instant, Kind, UsbReading, UsbReceiver,
    hid_path, input_data, nearlink_collection, only_pair, percent, report_len, unique,
};

// 只开读句柄。先等待推送，再用短超时排空积压，保留本轮最后一条有效消息。
pub(super) fn listen<T>(
    c: &Collection,
    length: usize,
    batch: &Batch,
    mut parse: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut h = c.open_read_only()?;
    let end = Instant::now() + Duration::from_millis(1500);
    let mut latest = None;
    for _ in 0..32 {
        let Some(mut wait) = end.checked_duration_since(Instant::now()) else {
            break;
        };
        if latest.is_some() {
            wait = wait.min(Duration::from_millis(8));
        }
        let Some(raw) = h.read_raw(batch, wait) else {
            break;
        };
        if let Some(value) = input_data(&raw, length, c.input_len).and_then(&mut parse) {
            latest = Some(value);
        }
    }
    batch.remaining()?;
    latest
}

fn gm5_level(raw: &[u8]) -> Option<u8> {
    if raw.len() != 32 || raw[0] != 4 {
        return None;
    }
    percent(raw[4])
}

pub(super) fn gm5(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = unique(r, |c| {
        (c.interface, c.usage_page, c.usage) == (Some(1), 0x0A, 0)
    })?;
    if c.product.trim() != "2.4G Wireless Receiver"
        || c.col.is_none()
        || !hid_path(&c.path, r.vid, r.pid, c.interface)
        || c.input_len != 32
        || c.unique_input_id() != Some(4)
    {
        return None;
    }
    // 通用产品名和报告只能确认布局，沿用共享接收器的中性名称。
    Some(UsbReading::single(listen(c, 32, batch, gm5_level)?, None).with_kind(Kind::Mouse))
}

fn nearlink_level(raw: &[u8]) -> Option<u8> {
    if raw.len() != 64 || !raw.starts_with(&[6, 0xFA, 3, 0, 0, 3]) || raw[7] > 1 {
        return None;
    }
    // 切换连接时会短暂上报 0；第 7 字节含义未确认。
    percent(raw[6])
}

pub(super) fn nearlink(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = nearlink_collection(r)?;
    let name = match r.pid {
        0x6426 if c.product.trim() == "AJAZZ NearLink" => "黑爵 AJ159 星闪版",
        0x6D2C => "英菲克 IN9 星闪版",
        _ => return None,
    };
    if c.input_len != 64 || report_len(c, INPUT, 6)? != 64 {
        return None;
    }
    Some(UsbReading::named(
        name,
        Kind::Mouse,
        listen(c, 64, batch, nearlink_level)?,
        None,
    ))
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Layout {
    #[default]
    Unknown,
    Separate,
    Packed,
}

fn incott_reply(raw: &[u8], layout: &mut Layout) -> Option<(u8, bool)> {
    if raw.len() != 33 || raw[0] != 9 {
        return None;
    }
    let (b, settings) = (raw[1], raw[2]);
    let separate = b <= 1 && percent(settings).is_some();
    let packed = percent(b & 0x7F).is_some() && settings >> 4 <= 5 && settings & 15 <= 6;
    // 例如 09 01 32 既可能是充电 50%，也可能是放电 1%。等待无歧义帧再锁定布局。
    if *layout == Layout::Unknown {
        *layout = match (separate, packed) {
            (true, false) => Layout::Separate,
            (false, true) => Layout::Packed,
            _ => return None,
        };
    }
    match layout {
        Layout::Separate if separate => Some((settings, b == 1)),
        Layout::Packed if packed => Some((b & 0x7F, b >= 128)),
        _ => None,
    }
}

fn pixart_pair(r: &UsbReceiver) -> Option<&Collection> {
    // 通用 Wireless Gaming Mouse 仅认 MI_02 上已知的两个同页集合，08 只作旁证。
    if r.pid != 0x522C {
        return None;
    }
    let mut pair = r
        .collections
        .iter()
        .filter(|c| (c.vid, c.pid, c.usage_page, c.usage) == (0x093A, 0x522C, 0xFF05, 1));
    let (a, b) = (pair.next()?, pair.next()?);
    if pair.next().is_some()
        || a.path == b.path
        || [a, b].iter().any(|c| {
            c.interface != Some(2)
                || c.path.is_empty()
                || c.path.contains('\0')
                || c.manufacturer != "PIXART"
                || c.product != "Wireless Gaming Mouse"
        })
    {
        return None;
    }
    let (aux, target) = if a.feature_len == 0 { (a, b) } else { (b, a) };
    (aux.feature_len == 0
        && only_pair(aux, 8, 33)
        && only_pair(target, 9, 33)
        && target.feature_len == 9
        && target.supports_feature(9)
        && !(0..=255).any(|n| n != 9 && target.supports_feature(n)))
    .then_some(target)
}

fn sc900_name(product: &str) -> Option<&'static str> {
    match product.strip_prefix("aula ").unwrap_or(product) {
        "sc900" => Some("AULA SC900"),
        "sc900 pro" | "sc900pro" => Some("AULA SC900 Pro"),
        _ => None,
    }
}

pub(super) fn incott(
    r: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let c = unique(r, |c| {
        (c.usage_page, c.usage) == (0xFF05, 1)
            && (33..=65).contains(&c.input_len)
            && report_len(c, INPUT, 9) == Some(33)
            && (c.product_lower().contains("incott") || sc900_name(&c.product_lower()).is_some())
    })
    .or_else(|| pixart_pair(r))?;
    let aula = sc900_name(&c.product_lower());
    let layout = activity.state_mut::<Layout>(&format!("{}#mice_incott", r.instance));
    if aula.is_some() {
        *layout = Layout::Packed;
    }
    let (pct, charging) = listen(c, 33, batch, |raw| incott_reply(raw, layout))?;
    let reading = UsbReading::single(pct, Some(charging)).with_kind(Kind::Mouse);
    Some(if c.product == "Wireless Gaming Mouse" {
        reading
    } else {
        reading.with_name(aula.unwrap_or(&c.product))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_ids_and_handoff_zeros() {
        let mut f = [0; 64];
        f[..8].copy_from_slice(&[6, 0xFA, 3, 0, 0, 3, 34, 1]);
        assert_eq!(nearlink_level(&f), Some(34));
        f[6] = 0;
        assert_eq!(nearlink_level(&f), None);
        f[6] = 50;
        f[7] = 2;
        assert!(nearlink_level(&f).is_none());
        f[4] = 51;
        assert!(gm5_level(&f[..32]).is_none());
        f[0] = 4;
        assert_eq!(gm5_level(&f[..32]), Some(51));
        f[4] = 0;
        assert!(gm5_level(&f[..32]).is_none());
    }

    #[test]
    fn incott_uses_layout_evidence_and_checks_dpi_fields() {
        let mut layout = Layout::Unknown;
        let mut f = [0; 33];
        f[..3].copy_from_slice(&[9, 1, 0x32]);
        assert_eq!(incott_reply(&f, &mut layout), None);
        f[1] = 0;
        assert_eq!(incott_reply(&f, &mut layout), Some((50, false)));
        f[1] = 1;
        assert_eq!(incott_reply(&f, &mut layout), Some((50, true)));
        f[1] = 0xA0;
        assert_eq!(incott_reply(&f, &mut layout), None);
        layout = Layout::Unknown;
        assert_eq!(incott_reply(&f, &mut layout), Some((32, true)));
        f[2] = 0x37;
        assert_eq!(incott_reply(&f, &mut layout), None);
        f[2] = 0x62;
        assert_eq!(incott_reply(&f, &mut layout), None);
        assert!(sc900_name("aula sc900 pro").is_some());
        assert!(sc900_name("sc900 pro lite").is_none());
    }
}
