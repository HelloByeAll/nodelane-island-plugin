//! 按 Windows 蓝牙容器补充电量。手柄只消费已在投递的输入；罗技仅查蓝牙 HID++ 长报告。

use std::collections::BTreeMap;
use windows::{
    Win32::{
        Devices::{
            Bluetooth::{BLUETOOTH_DEVICE_INFO, BluetoothGetDeviceInfo},
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CM_Get_Device_IDW, CM_Get_Device_Interface_PropertyW,
                CM_Get_Parent, CR_SUCCESS, MAX_DEVICE_ID_LEN,
            },
            HumanInterfaceDevice::{HidP_Input, HidP_Output},
            Properties::{
                DEVPKEY_Device_ContainerId, DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstanceId,
                DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING,
                DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE,
            },
        },
        Foundation::DEVPROPKEY,
    },
    core::{GUID, PCWSTR},
};

use super::gamepads::{dinput_level, listen, report_bytes, sony_usb, switch_level};
use crate::{
    battery::Batch,
    bt_ext::Overrides,
    model::{Device, Kind, physical_id},
    usb::{
        UsbReceiver,
        activity::ActivityTracker,
        all_hid_paths,
        io::{Collection, bluetooth_hid_path},
        topology::locate_devnode,
    },
};

fn hex4(s: &str) -> Option<u16> {
    if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(s, 16).ok()
}

// 只认蓝牙 HID 服务中的 USB-IF 厂商号，不能把 SIG 公司编号或路径尾部的字符串当成 VID。
fn identity(instance: &str) -> Option<(u16, u16, bool)> {
    let (hw, tail) = instance.strip_prefix("HID\\")?.split_once('\\')?;
    if tail.is_empty() || tail.contains('\\') || hw.contains("&IG_") {
        return None;
    }
    let (ids, le) =
        if let Some(ids) = hw.strip_prefix("{00001124-0000-1000-8000-00805F9B34FB}_VID&0002") {
            (ids, false)
        } else {
            (
                hw.strip_prefix("{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02")?,
                true,
            )
        };
    let (vid, tail) = ids.split_once("_PID&")?;
    if tail.contains("_PID&") || tail.contains("_VID&") {
        return None;
    }
    let vid = hex4(vid)?;
    let pid = hex4(tail.split(['&', '_']).next()?)?;
    match (vid, pid, le) {
        (0x054C, 0x0CE6 | 0x0DF2 | 0x05C4 | 0x09CC, false)
        | (0x057E, 0x2006 | 0x2007 | 0x2009, false)
        | (0x2DC8, 0x6011 | 0x6012 | 0x202F, _)
        | (0x046D, 0xB000..=0xBFFF, _) => Some((vid, pid, le)),
        _ => None,
    }
}

struct Interface {
    node: u32,
    instance: String,
    path: String,
}

fn hid_node(path: String) -> Option<Interface> {
    let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut id = [0u16; MAX_DEVICE_ID_LEN as usize];
    let mut len = size_of_val(&id) as u32;
    let mut ty = DEVPROPTYPE::default();
    // SAFETY: 以零结尾的接口路径来自本轮枚举；属性缓冲区长度按字节传入。
    let status = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(wide.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut ty,
            Some(id.as_mut_ptr().cast()),
            &mut len,
            0,
        )
    };
    if status != CR_SUCCESS || ty != DEVPROP_TYPE_STRING || !len.is_multiple_of(2) {
        return None;
    }
    let instance = String::from_utf16(id.get(..len as usize / 2)?.strip_suffix(&[0])?).ok()?;
    Some(Interface {
        node: locate_devnode(&instance)?,
        instance: instance.to_ascii_uppercase(),
        path,
    })
}

fn property<'a>(
    node: u32,
    key: &DEVPROPKEY,
    expected: DEVPROPTYPE,
    buf: &'a mut [u8],
) -> Option<&'a [u8]> {
    let mut len = buf.len() as u32;
    let mut ty = DEVPROPTYPE::default();
    // SAFETY: 仅查询本机 PnP 属性，系统最多写入 buf.len() 字节。
    let status = unsafe {
        CM_Get_DevNode_PropertyW(node, key, &mut ty, Some(buf.as_mut_ptr()), &mut len, 0)
    };
    if status != CR_SUCCESS || ty != expected {
        return None;
    }
    buf.get(..len as usize)
}

fn container(node: u32) -> Option<String> {
    let mut bytes = [0; size_of::<GUID>()];
    let raw = property(
        node,
        &DEVPKEY_Device_ContainerId,
        DEVPROP_TYPE_GUID,
        &mut bytes,
    )?;
    if raw.len() != size_of::<GUID>() {
        return None;
    }
    // SAFETY: 长度和类型已核实，字节缓冲区不保证 GUID 对齐。
    let guid = unsafe { raw.as_ptr().cast::<GUID>().read_unaligned() };
    let id = physical_id(Some(guid), "");
    (!id.is_empty()).then(|| id.to_ascii_uppercase())
}

// 先排除能确证的非手柄集合。用途未知也参与计数，防止漏掉第二个接口。
fn possible_pad(node: u32) -> bool {
    let mut buf = [0; 2048];
    let Some(ids) = property(
        node,
        &DEVPKEY_Device_HardwareIds,
        DEVPROP_TYPE_STRING_LIST,
        &mut buf,
    ) else {
        return true;
    };
    has_pad_usage(ids).unwrap_or(true)
}

fn has_pad_usage(ids: &[u8]) -> Option<bool> {
    let (words, []) = ids.as_chunks::<2>() else {
        return None;
    };
    let words: Vec<_> = words.iter().copied().map(u16::from_le_bytes).collect();
    let ids = String::from_utf16(words.strip_suffix(&[0, 0])?)
        .ok()?
        .to_ascii_uppercase();
    let mut result = None;
    for id in ids
        .split('\0')
        .filter_map(|s| s.strip_prefix("HID_DEVICE_UP:"))
    {
        let (page, usage) = id.split_once("_U:")?;
        if matches!((hex4(page)?, hex4(usage)?), (1, 4 | 5)) {
            return Some(true);
        }
        result = Some(false);
    }
    result
}

fn le_link(dev: &Device, root: &str, id: &str, link: &[u8]) -> Option<()> {
    let (mac, _) = root.strip_prefix("BTHLE\\DEV_")?.split_once('\\')?;
    (matches!(link, [1 | 0xFF])
        && id.eq_ignore_ascii_case(&dev.id)
        && dev.macs.iter().any(|m| m.eq_ignore_ascii_case(mac)))
    .then_some(())
}

fn connected(dev: &Device, mut node: u32, le: bool) -> Option<()> {
    if !le {
        // classic_address 仅来自已连接的经典蓝牙 AEP；再查本机连接表，排除排队期间的断开。
        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        info.Address.Anonymous.ullLong = dev.classic_address?;
        // SAFETY: 结构体已初始化，仅按地址读取现有记录，不搜索或发起连接。
        return (unsafe { BluetoothGetDeviceInfo(None, &mut info) } == 0
            && info.fConnected.as_bool()
            && info.fAuthenticated.as_bool())
        .then_some(());
    }

    // 聚合的 connected 可能来自别的端点。LE 还要同容器的蓝牙根节点明确报告在线。
    const LINK: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
        pid: 15,
    };
    for _ in 0..4 {
        let mut parent = 0;
        let mut id = [0u16; MAX_DEVICE_ID_LEN as usize];
        // SAFETY: 只沿枚举所得节点向上读取父节点和实例 ID，输出缓冲区独占。
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS
            || unsafe { CM_Get_Device_IDW(parent, &mut id, 0) } != CR_SUCCESS
        {
            return None;
        }
        node = parent;
        let id = String::from_utf16(&id[..id.iter().position(|&u| u == 0)?])
            .ok()?
            .to_ascii_uppercase();
        if id.starts_with("BTHLE\\DEV_") {
            return le_link(
                dev,
                &id,
                &container(node)?,
                property(node, &LINK, DEVPROP_TYPE_BOOLEAN, &mut [0])?,
            );
        }
    }
    None
}

fn sony(pid: u16, raw: &[u8]) -> Option<(u8, bool)> {
    if !(78..=4096).contains(&raw.len()) || raw[78..].iter().any(|&b| b != 0) {
        return None;
    }
    let extra = match (pid, raw[0]) {
        (0x0CE6 | 0x0DF2, 0x31) => 1,
        (0x05C4 | 0x09CC, 0x11) => 2,
        _ => return None,
    };
    // IEEE CRC32 含蓝牙输入前缀 A1；末四字节为小端校验值，Windows 补零不参与。
    let mut crc = u32::MAX;
    for b in std::iter::once(0xA1).chain(raw[..74].iter().copied()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0xEDB8_8320 };
        }
    }
    if (!crc).to_le_bytes() != raw[74..78] {
        return None;
    }
    // 仅在内存中对齐两代手柄的公共输入区，复用 USB 的电量档位、充满和错误状态判定。
    let mut report: [u8; 64] = raw[extra..extra + 64].try_into().ok()?;
    report[0] = 1;
    sony_usb(pid, &report)
}

fn reports(c: &Collection) -> Option<(Vec<u8>, u64)> {
    let (ids, timeout) = match c.vid {
        0x054C if (78..=4096).contains(&c.input_len) => {
            let id = if matches!(c.pid, 0x0CE6 | 0x0DF2) {
                0x31
            } else {
                0x11
            };
            if !c.supports_input(id) || report_bytes(c, HidP_Input, id)? != 78 {
                return None;
            }
            (vec![id], 250)
        }
        // 只在内存中核对 01 的描述符，绝不请求设备信息。
        0x057E
            if (3..=512).contains(&c.input_len)
                && (11..=512).contains(&c.output_len)
                && c.supports_output(1)
                && report_bytes(c, HidP_Output, 1)? >= 11 =>
        {
            let ids = [0x21, 0x30]
                .into_iter()
                .filter(|&id| {
                    c.supports_input(id) && report_bytes(c, HidP_Input, id).is_some_and(|n| n >= 3)
                })
                .collect();
            (ids, 80)
        }
        0x2DC8 if (15..=128).contains(&c.input_len) => (
            [1, 3, 4]
                .into_iter()
                .filter(|&id| c.supports_input(id))
                .collect(),
            180,
        ),
        _ => return None,
    };
    (!ids.is_empty()).then_some((ids, timeout))
}

fn frame(vid: u16, pid: u16, ids: &[u8], raw: &[u8]) -> Option<(u8, bool)> {
    if !ids.contains(raw.first()?) {
        return None;
    }
    match vid {
        0x054C => sony(pid, raw),
        0x057E => switch_level(raw),
        0x2DC8 => dinput_level(ids, raw),
        _ => None,
    }
}

fn read(dev: &Device, ports: &[Interface], batch: &Batch) -> Option<(u8, Option<bool>, bool)> {
    let (vid, pid, le) = identity(&ports.first()?.instance)?;
    if vid == 0x046D {
        // 同一容器内可能有键盘、鼠标和厂商接口。收齐所有 HID++ 候选再由罗技协议验证唯一性。
        let mut collections = Vec::new();
        for port in ports {
            batch.remaining()?;
            if identity(&port.instance)? != (vid, pid, le)
                || !container(port.node)?.eq_ignore_ascii_case(&dev.id)
            {
                return None;
            }
            connected(dev, port.node, le)?;
            let c = Collection::from_path(&port.path, None)?;
            if (c.vid, c.pid) != (vid, pid) {
                return None;
            }
            collections.push(c);
        }
        let receiver = UsbReceiver {
            instance: dev.id.clone(),
            vid,
            pid,
            usb_product: None,
            catalog_name: None,
            collections,
        };
        let result = super::logitech::query(&receiver, &mut ActivityTracker::default(), batch)?;
        let [item] = result.as_slice() else {
            return None;
        };
        connected(dev, ports[0].node, le)?;
        return Some((item.battery?, item.charging, item.approximate));
    }
    if !matches!(dev.kind, Kind::Gamepad | Kind::Bluetooth) {
        return None;
    }
    let [port] = ports else { return None };
    // 枚举、取描述符和收帧之间都可能断开或重插。
    let verify = || {
        batch.remaining()?;
        connected(dev, port.node, le)?;
        container(port.node)?
            .eq_ignore_ascii_case(&dev.id)
            .then_some(())?;
        batch.remaining()
    };
    verify()?;
    let c = Collection::from_path(&port.path, None)?;
    if (c.vid, c.pid, c.usage_page) != (vid, pid, 1)
        || !(c.usage == 5 || (c.usage == 4 && vid != 0x054C))
    {
        return None;
    }
    let (ids, timeout) = reports(&c)?;
    verify()?;
    let (level, charging) = listen(&mut c.open_read_only()?, batch, timeout, 16, |raw| {
        frame(vid, pid, &ids, raw)
    })?;
    verify()?;
    Some((level, Some(charging), vid != 0x2DC8))
}

fn eligible(dev: &Device) -> bool {
    dev.connected
        && dev.bluetooth
        && matches!(
            dev.kind,
            Kind::Gamepad | Kind::Bluetooth | Kind::Mouse | Kind::Keyboard
        )
        && (dev.battery.is_none() || dev.charging.is_none())
        && GUID::try_from(dev.id.as_str()).is_ok_and(|id| !physical_id(Some(id), "").is_empty())
}

fn target<'a>(rows: &'a [Device], id: &str) -> Option<&'a Device> {
    let mut matches = rows.iter().filter(|d| id.eq_ignore_ascii_case(&d.id));
    let dev = matches.next()?;
    (matches.next().is_none() && eligible(dev)).then_some(dev)
}

fn supplement(
    dev: &Device,
    out: &mut Overrides,
    sample: impl FnOnce() -> Option<(u8, Option<bool>, bool)>,
) {
    // by_id 优先于 by_mac，不能让新增的充电位遮掉系统或 BAS 已有的电量。
    let id = dev.id.to_ascii_uppercase();
    let mut value = out
        .by_id
        .get(&id)
        .or_else(|| dev.macs.iter().find_map(|m| out.by_mac.get(m)))
        .cloned()
        .unwrap_or_default();
    let level = value.battery.or(dev.battery).is_none();
    let charging = value.charging.or(dev.charging).is_none();
    if (level || charging)
        && let Some((percent, active, approximate)) = sample()
    {
        if level {
            value.battery = Some(percent);
            value.approximate = approximate;
        }
        if charging {
            value.charging = active;
        }
        out.by_id.insert(id, value);
    }
}

pub(crate) fn collect(rows: &[Device], out: &mut Overrides, batch: &Batch) {
    if !rows.iter().any(eligible) {
        return;
    }
    let Some(paths) = all_hid_paths(batch) else {
        return;
    };
    let mut groups = BTreeMap::new();
    for path in paths {
        if batch.remaining().is_none() {
            return;
        }
        if !bluetooth_hid_path(&path) {
            continue;
        }
        // 枚举中途接口消失时无法证明唯一性，本轮不打开任何接口。
        let Some(port) = hid_node(path) else { return };
        let Some(id) = container(port.node) else {
            if identity(&port.instance).is_some() {
                return;
            }
            continue;
        };
        if let Some(dev) = target(rows, &id)
            && (matches!(identity(&port.instance), Some((0x046D, ..))) || possible_pad(port.node))
        {
            groups
                .entry(id)
                .or_insert_with(|| (dev, Vec::new()))
                .1
                .push(port);
        }
    }
    for (dev, ports) in groups.into_values() {
        if batch.remaining().is_none() {
            return;
        }
        supplement(dev, out, || read(dev, &ports, batch));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{apartment::Event, bt_ext::BtDeviceOverride};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    const CLASSIC: &str = r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002";
    const LE: &str = r"HID\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02";
    const ID: &str = "5CF8C7A0-28C7-429F-8F2F-82C066E64831";

    fn device() -> Device {
        let mut d = Device::new(
            ID.to_ascii_lowercase(),
            "手柄".into(),
            Kind::Gamepad,
            true,
            true,
        );
        d.macs.push("102030AABBCC".into());
        d
    }

    #[test]
    fn exact_ids_and_transports_only() {
        assert_eq!(
            identity(&format!(r"{LE}046D_PID&B01C&COL02\A")),
            Some((0x046D, 0xB01C, true))
        );
        assert_eq!(identity(&format!(r"{LE}046D_PID&C54F\A")), None);
        for (vid, pids) in [
            (0x054C, &[0x05C4, 0x09CC, 0x0CE6, 0x0DF2][..]),
            (0x057E, &[0x2006, 0x2007, 0x2009]),
            (0x2DC8, &[0x202F, 0x6011, 0x6012]),
        ] {
            for &pid in pids {
                let tail = format!(r"{vid:04X}_PID&{pid:04X}&COL01\9&ABC");
                assert_eq!(
                    identity(&format!("{CLASSIC}{tail}")),
                    Some((vid, pid, false))
                );
                assert_eq!(
                    identity(&format!("{LE}{tail}")),
                    (vid == 0x2DC8).then_some((vid, pid, true))
                );
            }
        }
        for hw in [
            "2DC8_PID&310B",
            "2DC8_PID&6009",
            "054C_PID&0CE60",
            "054C_PID&0CE6_PID&2009",
            "057E_PID&2009&IG_00",
            "054C_PID&2009",
            "045E_PID&028E",
            "+54C_PID&0CE6",
        ] {
            assert_eq!(identity(&format!(r"{CLASSIC}{hw}\A")), None);
        }
        let pad = format!(r"{CLASSIC}054C_PID&0CE6\A");
        assert_eq!(identity(&pad.replace("VID&0002", "VID&0001")), None);
        assert_eq!(identity(r"HID\VID_054C&PID_0CE6\A"), None);
        assert_eq!(identity(&format!(r"{pad}\B")), None);
    }

    #[test]
    fn count_unknown_hid_usages_as_possible_duplicates() {
        let ids = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let pad = ids("HID_DEVICE\0HID_DEVICE_UP:0001_U:0004\0\0");
        assert_eq!(has_pad_usage(&pad), Some(true));
        assert_eq!(
            has_pad_usage(&ids("HID_DEVICE_UP:000C_U:0001\0\0")),
            Some(false)
        );
        assert_eq!(has_pad_usage(&ids("HID_DEVICE\0\0")), None);
        assert_eq!(has_pad_usage(&ids("HID_DEVICE_UP:0001_U:000\0\0")), None);
        assert_eq!(has_pad_usage(&pad[..pad.len() - 1]), None);
        assert_eq!(has_pad_usage(&pad[..pad.len() - 2]), None);
    }

    #[test]
    fn only_one_online_bluetooth_row_with_a_real_container() {
        let mut d = device();
        assert_eq!(target(std::slice::from_ref(&d), ID), Some(&d));
        assert!(target(&[d.clone(), d.clone()], ID).is_none());
        assert!(target(std::slice::from_ref(&d), "another").is_none());
        d.connected = false;
        assert!(!eligible(&d));
        d.connected = true;
        d.bluetooth = false;
        assert!(!eligible(&d));
        d.bluetooth = true;
        d.kind = Kind::Phone;
        assert!(!eligible(&d));
        d.kind = Kind::Bluetooth;
        assert!(eligible(&d));
        for id in [
            "Bluetooth#Bluetooth-A",
            "00000000-0000-0000-0000-000000000000",
            "00000000-0000-0000-FFFF-FFFFFFFFFFFF",
        ] {
            d.id = id.into();
            assert!(!eligible(&d));
        }
    }

    #[test]
    fn le_requires_positive_link_same_root_address_and_container() {
        let d = device();
        let root = r"BTHLE\DEV_102030AABBCC\NODE";
        assert_eq!(le_link(&d, root, ID, &[0xFF]), Some(()));
        for bad in [&[][..], &[0], &[2], &[1, 0]] {
            assert_eq!(le_link(&d, root, ID, bad), None);
        }
        assert_eq!(le_link(&d, root, "other", &[1]), None);
        assert_eq!(le_link(&d, &root.replace("CC", "CD"), ID, &[1]), None);
        assert_eq!(
            le_link(&d, &root.replace("BTHLE", "BTHENUM"), ID, &[1]),
            None
        );
    }

    #[test]
    fn ambiguous_or_cancelled_reads_stop_before_hid() {
        let batch = Batch {
            stop: Event::new().unwrap(),
            deadline: Instant::now() + Duration::from_secs(1),
        };
        let port = || Interface {
            path: String::new(),
            node: 0,
            instance: format!(r"{CLASSIC}054C_PID&0CE6\A"),
        };
        let d = device();
        assert_eq!(read(&d, &[port(), port()], &batch), None);
        assert_eq!(connected(&d, 0, false), None);
        batch.stop.signal().unwrap();
        let mut out = Overrides::default();
        collect(&[d], &mut out, &batch);
        assert!(out.by_id.is_empty());
    }

    // 人工构造输入，校验常量由独立的 zlib.crc32 计算，避免和被测算法相互印证。
    fn packet(id: u8, offset: usize, state: u8, crc: u32) -> [u8; 78] {
        let mut raw = [0; 78];
        raw[0] = id;
        raw[10] = 0x7F;
        raw[offset] = state;
        raw[74..].copy_from_slice(&crc.to_le_bytes());
        raw
    }

    #[test]
    fn sony_uses_model_specific_offsets_and_status() {
        let ds = packet(0x31, 54, 0x14, 0x66BC_6477);
        let ds4 = packet(0x11, 32, 0x1B, 0x6F9C_BB90);
        for pid in [0x0CE6, 0x0DF2] {
            assert_eq!(sony(pid, &ds), Some((45, true)));
            assert_eq!(sony(pid, &ds4), None);
            assert_eq!(
                sony(pid, &packet(0x31, 54, 0, 0xC897_240B)),
                Some((5, false))
            );
            assert_eq!(sony(pid, &packet(0x31, 54, 0xF0, 0x6CA4_3F1F)), None);
        }
        for pid in [0x05C4, 0x09CC] {
            assert_eq!(sony(pid, &ds4), Some((100, false)));
            assert_eq!(sony(pid, &ds), None);
            assert_eq!(
                sony(pid, &packet(0x11, 32, 7, 0x9C44_FF32)),
                Some((75, false))
            );
            assert_eq!(sony(pid, &packet(0x11, 32, 12, 0xADE4_40F6)), None);
        }
    }

    #[test]
    fn sony_rejects_basic_corrupt_truncated_and_dirty_padded_frames() {
        let mut raw = packet(0x31, 54, 0x14, 0x66BC_6477).to_vec();
        assert_eq!(sony(0x0CE6, &[1; 78]), None);
        assert_eq!(sony(0x0CE6, &raw[..77]), None);
        assert_eq!(frame(0x054C, 0x0CE6, &[1], &raw), None);
        raw.resize(96, 0);
        assert_eq!(frame(0x054C, 0x0CE6, &[0x31], &raw), Some((45, true)));
        for offset in [0, 1, 54, 73, 74, 77, 78, 95] {
            raw[offset] ^= 1;
            assert_eq!(sony(0x0CE6, &raw), None);
            raw[offset] ^= 1;
        }
        raw.resize(4097, 0);
        assert_eq!(sony(0x0CE6, &raw), None);
    }

    #[test]
    fn switch_and_dinput_use_only_declared_input_reports() {
        let switch = |r: &[u8]| frame(0x057E, 0x2007, &[0x30], r);
        assert_eq!(switch(&[0x30, 1, 0x70]), Some((75, true)));
        assert_eq!(switch(&[0x21, 1, 0x70]), None);
        assert_eq!(switch(&[0x30, 1, 0xC0]), None);
        assert_eq!(switch(&[0x30, 0, 0]), None);
        assert_eq!(
            frame(0x057E, 0x2009, &[0x21], &[0x21, 1, 0x80]),
            Some((100, false))
        );
        let mut r = [0; 15];
        for id in [1, 3, 4] {
            r[0] = id;
            r[14] = 0x80 | 58;
            assert_eq!(frame(0x2DC8, 0x6012, &[id], &r), Some((58, true)));
            assert_eq!(frame(0x2DC8, 0x6011, &[2], &r), None);
            assert_eq!(frame(0x2DC8, 0x202F, &[id], &r[..14]), None);
            for bad in [0, 0x80, 101, 0xFF] {
                r[14] = bad;
                assert_eq!(frame(0x2DC8, 0x6011, &[id], &r), None);
            }
        }
    }

    #[test]
    fn passive_readings_fill_gaps_without_overwriting_windows_or_bas() {
        let mut d = device();
        let mut out = Overrides::default();
        supplement(&d, &mut out, || None);
        assert!(out.by_id.is_empty());
        supplement(&d, &mut out, || Some((75, Some(false), true)));
        let rows = out.apply(Arc::new(vec![d.clone()]));
        assert_eq!(
            (rows[0].battery, rows[0].charging, rows[0].approximate),
            (Some(75), Some(false), true)
        );
        supplement(&d, &mut out, || panic!("已有完整读数"));
        out.by_id.clear();
        d.battery = Some(83);
        supplement(&d, &mut out, || Some((85, Some(true), true)));
        assert_eq!(
            out.by_id[ID],
            BtDeviceOverride {
                charging: Some(true),
                ..Default::default()
            }
        );
        out.by_id.clear();
        d.battery = None;
        out.by_mac.insert(
            d.macs[0].clone(),
            BtDeviceOverride {
                battery: Some(87),
                ..Default::default()
            },
        );
        supplement(&d, &mut out, || Some((85, Some(true), true)));
        assert_eq!(
            out.by_id[ID],
            BtDeviceOverride {
                battery: Some(87),
                charging: Some(true),
                ..Default::default()
            }
        );
    }
}
