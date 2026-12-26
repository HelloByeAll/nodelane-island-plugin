//! 键盘和键鼠接收器；共享 VID/PID 的端点须在打开前核对产品和报告。

mod feature;
mod rdr;
pub(in crate::usb) mod sonix;
mod wireless8k;

use std::time::{Duration, Instant};

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        io::{Collection, HidHandle, any_keyboard_key_pressed, sum_u8},
        topology::parse_root_usb_instance,
    },
};

const FF60: (u16, u16) = (0xFF60, 0x0061);
const WRITE: Duration = Duration::from_millis(300);
const READ: Duration = Duration::from_millis(600);

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x05AC
            | 0x088D
            | 0x0C45
            | 0x19F5
            | 0x1A81
            | 0x25A7
            | 0x3151
            | 0x342D
            | 0x36B0
            | 0x372E
            | 0xA8A6
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if !supports_vid(receiver.vid) {
        return None;
    }
    let (_, vid, pid) = parse_root_usb_instance(&receiver.instance)?;
    if (vid, pid) != (receiver.vid, receiver.pid) {
        return None;
    }
    batch.remaining()?;
    let reading = match (vid, pid) {
        (0x088D, 0x052F) | (0x1A81, 0x1202) | (0x3151, 0x5026) => feature::read(receiver, batch),
        (0x36B0, 0x3071 | 0x3075) => rdr::rainy(receiver, activity, batch),
        (0x05AC, 0x024F)
        | (0x0C45, 0x8039 | 0xFEF9 | 0xFEFA | 0xFEFC | 0xFEFE)
        | (0x342D, 0xE487) => sonix::query(receiver, batch),
        (0x19F5, 0x1037 | 0x2620 | 0x8F01 | 0x8F0B | 0x8F17 | 0xA011) => nuphy(receiver, batch),
        (0x25A7, 0x2420) => feature::yzw(receiver, batch),
        (0x36B0, 0x2003 | 0x2018 | 0x3002 | 0x3004 | 0x3009 | 0x3012 | 0x302B) => {
            rdr::pmo(receiver, batch)
        }
        (0x372E, 0x106C | 0x10B0 | 0x10D5) => wireless8k::query(receiver, activity, batch),
        (0xA8A6, 0x3351..=0x3353) => return acer(receiver, batch),
        _ => None,
    }?;
    Some(vec![reading])
}

// 先检查同一物理设备上的集合是否唯一，再查产品和报告大小，防止有歧义的端点通过筛选。
fn unique<'a>(
    receiver: &'a UsbReceiver,
    usage: (u16, u16),
    interfaces: &[u8],
) -> Option<&'a Collection> {
    let mut cols = receiver.collections.iter().filter(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && (c.usage_page, c.usage) == usage
            && (interfaces.is_empty() || c.interface.is_some_and(|i| interfaces.contains(&i)))
    });
    let col = cols.next()?;
    (cols.next().is_none() && hid_path(&col.path, col.vid, col.pid, col.interface)).then_some(col)
}

// MI 必须来自 HID 硬件标识段，不能把实例序列号里的同名片段当作接口号。
fn hid_path(path: &str, vid: u16, pid: u16, interface: Option<u8>) -> bool {
    let lower = path.to_ascii_lowercase();
    let Some((hw, instance)) = lower
        .strip_prefix(r"\\?\hid#")
        .and_then(|s| s.split_once('#'))
    else {
        return false;
    };
    let mut parts = hw.split('&');
    parts.next() == Some(format!("vid_{vid:04x}").as_str())
        && parts.next() == Some(format!("pid_{pid:04x}").as_str())
        && !instance.is_empty()
        && !path.contains('\0')
        && parts
            .filter_map(|s| s.strip_prefix("mi_"))
            .eq(interface.map(|i| format!("{i:02x}")))
}

fn unnumbered(col: &Collection, bytes: usize) -> bool {
    (col.input_len, col.output_len) == (bytes, bytes) && col.supports_pair(0, 0)
}

fn payload(report: &[u8], bytes: usize) -> Option<&[u8]> {
    (report.len() == bytes)
        .then_some(report)?
        .strip_prefix(&[0])
}

// 只有完整发送后确实等到超时（Some(None)）才允许备用查询。提前读失败或取消直接终止。
fn ask(handle: &mut HidHandle, batch: &Batch, cmd: &[u8]) -> Option<Option<Vec<u8>>> {
    if !handle.flush_queue() || !handle.write(batch, cmd, WRITE) {
        return None;
    }
    let start = Instant::now();
    let reply = handle.read_raw(batch, READ);
    batch.remaining()?;
    // Windows 等待以整毫秒计，给截止时间的向下取整留出余量。
    (reply.is_some() || start.elapsed() + Duration::from_millis(2) >= READ).then_some(reply)
}

// Rainy 的定期推送和 Wireless8K 的分片应答都依赖同一个打开的句柄。拔出时随 ActivityTracker 回收。
struct Session {
    path: String,
    handle: HidHandle,
    sync: u8,
}

// SAFETY: 内核文件句柄可以在线程间移动；所有 I/O 在返回前已完成或取消，句柄始终独占。
unsafe impl Send for Session {}

fn session<'a>(
    receiver: &UsbReceiver,
    col: &Collection,
    activity: &'a mut ActivityTracker,
) -> &'a mut Option<Session> {
    let slot = activity.state_mut::<Option<Session>>(&format!("{}#keyboard", receiver.instance));
    if slot.as_ref().is_some_and(|s| s.path != col.path) {
        *slot = None;
    }
    slot
}

// NuPhy IO 2.2.7 在传输值上异或 key，累加和则按解码前的整段数据计算。
fn nuphy_value(report: &[u8], cmd: u8, offset: u16) -> Option<u8> {
    let r = payload(report, 65)?;
    if !r.starts_with(&[0xAA, cmd]) || r[5..7] != offset.to_le_bytes() {
        return None;
    }
    if (cmd == 5 || r[2] != 0) && sum_u8(&r[4..]) != r[3] {
        return None;
    }
    let value = r[8] ^ r[2];
    match cmd {
        4 if value <= 7 => Some(value),
        5 if r[4] == 1 && r[7] == 0 && (1..=100).contains(&(value & 0x7F)) => Some(value),
        _ => None,
    }
}

fn nuphy(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique(receiver, (1, 0), &[])?;
    let name = match receiver.pid {
        0x1037 | 0x2620 => "NuPhy Node 100 LP",
        0x8F01 => "NuPhy WH80",
        0x8F0B if col.product == "RK T98 2.4G" => "RK T98",
        0x8F0B if col.product == "RK K99 2.4G" => "RK K99",
        0x8F17 if col.product == "EVO75s 2.4G" => "EVO75s",
        0xA011 => "NuPhy 键盘",
        _ => return None,
    };
    if !unnumbered(col, 65) || any_keyboard_key_pressed() {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let mode = match ask(&mut handle, batch, &[0, 0x55, 4, 0, 16, 16])? {
        Some(raw) => nuphy_value(&raw, 4, 0)?,
        None => 0,
    };
    // 每个模式占 64 字节；旧固件不回答模式或模式页时只读默认页 0x20。
    let offset = u16::from(mode) * 64 + 32;
    let mut read = |addr: u16| {
        let [lo, hi] = addr.to_le_bytes();
        ask(
            &mut handle,
            batch,
            &[0, 0x55, 5, 0, sum_u8(&[1, lo, hi]), 1, lo, hi],
        )
    };
    let value = match read(offset)? {
        Some(raw) => nuphy_value(&raw, 5, offset)?,
        None if mode != 0 => nuphy_value(&read(32)??, 5, 32)?,
        None => return None,
    };
    Some(UsbReading::named(
        name,
        Kind::Keyboard,
        value & 0x7F,
        Some(value & 0x80 != 0),
    ))
}

fn acer_unit(pid: u16, report: &[u8]) -> Option<UsbReading> {
    let [
        0xAA,
        0x30,
        0xA5,
        hi,
        lo,
        1,
        1,
        1,
        level @ 1..=100,
        charge @ 0..=1,
        ..,
    ] = payload(report, 65)?
    else {
        return None;
    };
    // 有线端按 PID 分角色；接收器上已知单元尾码固定。未知单元保留独立标识，不按应答顺序猜角色。
    let (key, name, kind) = match (pid, *lo) {
        (0x3351, _) | (0x3353, 0x2E) => ("keyboard".into(), "Acer OKR239 键盘", Kind::Keyboard),
        (0x3352, _) | (0x3353, 0x38) => ("mouse".into(), "Acer OKR239 鼠标", Kind::Mouse),
        (0x3353, _) => (
            format!("unit-{hi:02x}{lo:02x}"),
            "Acer OKR239",
            Kind::Wireless,
        ),
        _ => return None,
    };
    Some(UsbReading::slot(
        key,
        name,
        kind,
        *level,
        Some(*charge == 1),
    ))
}

fn acer(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique(receiver, (0xFF01, 0x0010), &[2])?;
    if !unnumbered(col, 65) || any_keyboard_key_pressed() {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    if !handle.write(batch, &[0, 0x55, 0x30, 0xA5, 0x0B, 0x2E, 1, 1, 1], WRITE) {
        return None;
    }
    let mut readings = std::collections::BTreeMap::new();
    let end = Instant::now() + Duration::from_secs(2);
    for _ in 0..8 {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let Some(report) = handle.read_raw(batch, remaining.min(Duration::from_millis(950))) else {
            break;
        };
        if let Some(unit) = acer_unit(receiver.pid, &report) {
            readings.insert(unit.sub_key.clone(), unit);
            if receiver.pid != 0x3353 || readings.len() == 2 {
                break;
            }
        }
    }
    (!readings.is_empty()).then(|| readings.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_identity_cannot_be_supplied_by_a_sibling_or_serial() {
        let is_combo = |path| hid_path(path, 0xA8A6, 0x3353, Some(2));
        assert!(is_combo(r"\\?\HID#VID_A8A6&PID_3353&MI_02&Col01#x"));
        assert!(!is_combo(r"\\?\hid#vid_a8a6&pid_3351&mi_02#x"));
        assert!(!is_combo(r"\\?\hid#vid_a8a6&pid_3353#x&mi_02"));
        assert!(!is_combo(r"\\?\hid#vid_a8a6&pid_3353&mi_02&mi_03#x"));
        assert!(!is_combo(r"\\?\hid#vid_a8a6&pid_3353&mi_020#x"));
    }

    #[test]
    fn nuphy_checks_ciphertext_and_mode_address() {
        let mut report = [0; 65];
        report[1..10].copy_from_slice(&[0xAA, 4, 0x36, 0, 16, 0, 0, 0, 6 ^ 0x36]);
        report[4] = sum_u8(&report[5..]);
        assert_eq!(nuphy_value(&report, 4, 0), Some(6));
        report[2] = 5;
        report[5..10].copy_from_slice(&[1, 0xA0, 1, 0, 0xB9 ^ 0x36]);
        report[4] = sum_u8(&report[5..]);
        assert_eq!(nuphy_value(&report, 5, 0x1A0), Some(0xB9));
        assert_eq!(nuphy_value(&report, 5, 0x20), None);
        report[10] = 1;
        assert_eq!(nuphy_value(&report, 5, 0x1A0), None);
        report[9] = 0x80 ^ 0x36;
        report[4] = sum_u8(&report[5..]);
        assert_eq!(nuphy_value(&report, 5, 0x1A0), None);
    }

    #[test]
    fn acer_distinguishes_combo_units_and_rejects_other_pages() {
        let mut report = [0; 65];
        report[1..11].copy_from_slice(&[0xAA, 0x30, 0xA5, 7, 0x38, 1, 1, 1, 49, 1]);
        let mouse = acer_unit(0x3353, &report).unwrap();
        assert_eq!(
            (mouse.kind, mouse.battery, mouse.charging),
            (Some(Kind::Mouse), Some(49), Some(true))
        );
        report[5] = 0x2E;
        let keyboard = acer_unit(0x3353, &report).unwrap();
        assert_eq!(keyboard.kind, Some(Kind::Keyboard));
        assert_ne!(keyboard.sub_key, mouse.sub_key);
        report[9] = 0;
        assert!(acer_unit(0x3353, &report).is_none());
        report[9] = 50;
        report[7] = 0;
        assert!(acer_unit(0x3353, &report).is_none());
        assert!(acer_unit(0x3353, &report[..9]).is_none());
    }
}
