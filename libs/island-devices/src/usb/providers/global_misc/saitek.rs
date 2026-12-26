//! Mad Catz R.A.T. 9：只使用系统已安装的 Saitek SST 接口。

use std::{
    ffi::OsString,
    fs::OpenOptions,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_IDW,
                CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent,
                CR_SUCCESS, MAX_DEVICE_ID_LEN,
            },
            Properties::{DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING, DEVPROPTYPE},
        },
        Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0},
        Storage::FileSystem::{FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::{
            IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
            Threading::WaitForMultipleObjects,
        },
    },
    core::{GUID, HRESULT, PCWSTR},
};

use super::{Batch, Duration, Kind, UsbReading, UsbReceiver};
use crate::{
    apartment::Event,
    usb::topology::{locate_devnode, parse_root_usb_instance},
};

const SST: GUID = GUID::from_u128(0x3b0bc249_97f2_49c7_a5b4_8af34040e48d);
const BATTERY: [u8; 5] = [0x90, 0, 0, 0xBA, 0];

fn matches_node(id: &str, prefix: &str) -> bool {
    id.split_once('\\').is_some_and(|(bus, rest)| {
        let Some((device, serial)) = rest.split_once('\\') else {
            return false;
        };
        bus.eq_ignore_ascii_case(prefix)
            && device.eq_ignore_ascii_case("VID_0738&PID_1709")
            && !serial.is_empty()
            && !serial.contains(['\\', '\0'])
    })
}

fn usb_parent(path: &[u16]) -> Option<String> {
    let mut id = [0u16; MAX_DEVICE_ID_LEN as usize];
    let mut size = size_of_val(&id) as u32;
    let mut kind = DEVPROPTYPE::default();
    // SAFETY: 仅传入系统枚举出的带终止符的接口路径，属性缓冲区长度按字节计。
    let result = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(path.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(id.as_mut_ptr().cast()),
            &mut size,
            0,
        )
    };
    if result != CR_SUCCESS || kind != DEVPROP_TYPE_STRING {
        return None;
    }
    let mut node =
        locate_devnode(&String::from_utf16(&id[..id.iter().position(|&c| c == 0)?]).ok()?)?;
    for depth in 0..12 {
        let mut parent = 0;
        // SAFETY: 配置管理器返回的节点只用于读取父节点及实例 ID。
        unsafe {
            if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS
                || CM_Get_Device_IDW(parent, &mut id, 0) != CR_SUCCESS
            {
                return None;
            }
        }
        let name = String::from_utf16(&id[..id.iter().position(|&c| c == 0)?]).ok()?;
        if depth == 0 && !matches_node(&name, "HID") {
            return None;
        }
        if let Some((root, _, _)) = parse_root_usb_instance(&name) {
            return matches_node(&root, "USB").then_some(root);
        }
        node = parent;
    }
    None
}

fn sst_path(receiver: &UsbReceiver, batch: &Batch) -> Option<OsString> {
    if !matches_node(&receiver.instance, "USB")
        || !receiver
            .collections
            .iter()
            .any(|c| (c.vid, c.pid) == (0x0738, 0x1709))
    {
        return None;
    }
    // SST 接口由多个设备共享。列表过长或同一物理设备有多条路径时拒绝打开。
    let mut names = vec![0u16; 32768];
    // SAFETY: names 是可写的 UTF-16 MULTI_SZ 缓冲区，API 按切片长度写入。
    if unsafe {
        CM_Get_Device_Interface_ListW(
            &SST,
            PCWSTR::null(),
            &mut names,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    } != CR_SUCCESS
    {
        return None;
    }
    let mut result = None;
    for path in names
        .split_inclusive(|&c| c == 0)
        .take_while(|p| p.len() > 1)
    {
        batch.remaining()?;
        let name = path.strip_suffix(&[0])?;
        if usb_parent(path).is_some_and(|usb| usb.eq_ignore_ascii_case(&receiver.instance)) {
            if result.is_some() {
                return None;
            }
            result = Some(OsString::from_wide(name));
        }
    }
    result
}

fn read_level(handle: HANDLE, batch: &Batch) -> Option<u16> {
    let timeout = batch.remaining()?.as_millis().min(500) as u32;
    let event = Event::new().ok()?;
    let mut ov = OVERLAPPED {
        hEvent: event.handle(),
        ..Default::default()
    };
    let mut reply = [0u8; 2];
    let mut size = 0;
    // SAFETY: 只向已核验的 SST 只读句柄发固定查询。取消也须等内核结束对栈上缓冲区的访问。
    unsafe {
        if let Err(e) = DeviceIoControl(
            handle,
            0x0022_2BC8,
            Some(BATTERY.as_ptr().cast()),
            BATTERY.len() as u32,
            Some(reply.as_mut_ptr().cast()),
            reply.len() as u32,
            None,
            Some(&mut ov),
        ) {
            if e.code() != HRESULT::from_win32(ERROR_IO_PENDING.0) {
                return None;
            }
            let events = [batch.stop.handle(), event.handle()];
            if WaitForMultipleObjects(&events, false, timeout).0 != WAIT_OBJECT_0.0 + 1 {
                let _ = CancelIoEx(handle, Some(&ov));
                let _ = GetOverlappedResult(handle, &ov, &mut size, true);
                return None;
            }
        }
        GetOverlappedResult(handle, &ov, &mut size, true).ok()?;
    }
    (size == 2).then(|| u16::from_le_bytes(reply))
}

fn confirmed_level(
    mut read: impl FnMut() -> Option<u16>,
    wait: impl FnOnce() -> bool,
) -> Option<u8> {
    // 首次零值可能处于唤醒期，只在这一种情况下复查一次。
    let mut level = read()?;
    if level == 0 && wait() {
        level = read()?;
    }
    (1..=100).contains(&level).then_some(level as u8)
}

pub(super) fn query(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let path = sst_path(receiver, batch)?;
    batch.remaining()?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags(FILE_FLAG_OVERLAPPED.0)
        .open(path)
        .ok()?;
    let level = confirmed_level(
        || read_level(HANDLE(file.as_raw_handle()), batch),
        || batch.sleep(Duration::from_millis(300)),
    )?;
    Some(vec![UsbReading::named(
        "Mad Catz R.A.T. 9",
        Kind::Mouse,
        level,
        None,
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_direct_hid_parent_and_physical_usb_device() {
        assert!(matches_node(r"hid\vid_0738&pid_1709\mouse", "HID"));
        assert!(!matches_node(r"USB\VID_0738&PID_1709\mouse", "HID"));
        assert!(!matches_node(r"USB\VID_0738&PID_1709&MI_00\port", "USB"));
        assert!(!matches_node(r"HID\VID_0738&PID_17090\mouse", "HID"));
        assert!(!matches_node(r"USB\VID_0738&PID_1709\", "USB"));
    }

    #[test]
    fn zero_only_retries_once_and_never_outputs_offline() {
        let mut replies = [0, 73].into_iter();
        assert_eq!(confirmed_level(|| replies.next(), || true), Some(73));
        let mut replies = [0, 0, 88].into_iter();
        assert_eq!(confirmed_level(|| replies.next(), || true), None);
        assert_eq!(replies.next(), Some(88));
        assert_eq!(confirmed_level(|| Some(0), || false), None);
        assert_eq!(confirmed_level(|| Some(0x0105), || panic!()), None);
        assert_eq!(confirmed_level(|| None, || panic!()), None);
        assert_eq!(confirmed_level(|| Some(100), || panic!()), Some(100));
    }
}
