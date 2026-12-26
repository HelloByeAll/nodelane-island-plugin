//! Misiom 音频驱动、INZONE H9 和初代 ATK N9 串口。

use super::*;
use crate::{
    apartment::Event,
    usb::{io::sum_u8, topology::parent_usb_instance_from_hid_path},
};
use std::mem::size_of;
use windows::{
    Win32::{
        Devices::{
            Communication::{
                COMMTIMEOUTS, DCB, GetCommState, GetCommTimeouts, NOPARITY, ONESTOPBIT,
                PURGE_RXCLEAR, PurgeComm, SetCommState, SetCommTimeouts,
            },
            DeviceAndDriverInstallation::{
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
                CM_Get_Device_Interface_ListW, CR_SUCCESS,
            },
        },
        Foundation::{
            CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            OPEN_EXISTING, ReadFile, WriteFile,
        },
        System::{
            IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
            Threading::WaitForMultipleObjects,
        },
    },
    core::{GUID, HRESULT, PCWSTR},
};

const AUDIO: GUID = GUID::from_u128(0x6994ad04_93ef_11d0_a3cc_00a0c9223196);
const MISIOM: GUID = GUID::from_u128(0x50894fa4_9206_4a91_8728_cf6f268f271d);
const SERIAL: GUID = GUID::from_u128(0x86e0d1e0_8089_11d0_9ce4_08003e301f73);

fn matches_interface(vid: u16, pid: u16, path: &str, suffix: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let prefix = format!(r"\\?\usb#vid_{vid:04x}&pid_{pid:04x}");
    let Some((interface, tail)) = path.strip_prefix(&prefix).and_then(|s| s.split_once('#')) else {
        return false;
    };
    let Some((id, class)) = tail.split_once("#{") else {
        return false;
    };
    if id.is_empty()
        || id.contains(['#', '\\', '\0'])
        || id.chars().any(char::is_whitespace)
        || !class.ends_with(suffix)
    {
        return false;
    }
    if vid == 0x373B && suffix == "}" {
        // N9 只认 MI_05 的串口接口，后续还要用 PnP 树核对 USB 根实例。
        return !class.contains('\\')
            && is_n9_instance(
                &format!(r"USB\VID_{vid:04x}&PID_{pid:04x}{interface}\{id}"),
                pid,
                "&MI_05",
            );
    }
    if suffix == "}" {
        // H9 串口可直接位于 USB 根实例，也可由其某个复合接口提供。
        !class.contains('\\')
            && (interface.is_empty()
                || interface
                    .strip_prefix("&mi_")
                    .is_some_and(|mi| mi.len() == 2 && mi.bytes().all(|b| b.is_ascii_hexdigit())))
    } else {
        interface == "&mi_00" && class.matches('\\').count() == 1
    }
}

// 只在系统枚举返回的设备接口内选择，路径的 MI 和 PnP 物理父设备必须同时吻合。
fn interface(receiver: &UsbReceiver, class: &GUID, suffix: &str) -> Option<Option<String>> {
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let mut count = 0;
    // SAFETY: 只查询当前接口列表所需的 UTF-16 单元数。
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut count, class, PCWSTR::null(), flags) }
        != CR_SUCCESS
        || !(1..=65536).contains(&count)
    {
        return None;
    }
    let mut buf = vec![0; count as usize];
    // SAFETY: 缓冲区按上一步返回的长度分配；列表变化或截断时放弃。
    if unsafe { CM_Get_Device_Interface_ListW(class, PCWSTR::null(), &mut buf, flags) }
        != CR_SUCCESS
    {
        return None;
    }
    let mut found = None;
    for entry in buf.split(|&w| w == 0).take_while(|s| !s.is_empty()) {
        let path = String::from_utf16(entry).ok()?;
        if !matches_interface(receiver.vid, receiver.pid, &path, suffix) {
            continue;
        }
        let instance = path
            .strip_prefix(r"\\?\")?
            .split_once("#{")?
            .0
            .replace('#', "\\");
        if !instance.eq_ignore_ascii_case(&receiver.instance)
            && !parent_usb_instance_from_hid_path(&path)?.eq_ignore_ascii_case(&receiver.instance)
        {
            continue;
        }
        if found.replace(path).is_some() {
            return None;
        }
    }
    Some(found)
}

struct Port(HANDLE, Option<(DCB, COMMTIMEOUTS)>);

impl Drop for Port {
    fn drop(&mut self) {
        // SAFETY: 挂起请求已回收。即使中途超时或取消，也在关闭前恢复独占串口原来的参数。
        unsafe {
            if let Some((dcb, timeouts)) = &self.1 {
                let _ = SetCommTimeouts(self.0, timeouts);
                let _ = SetCommState(self.0, dcb);
            }
            let _ = CloseHandle(self.0);
        }
    }
}

enum Op<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    Battery(&'a mut [u8; 128], &'a mut [u8; 128]),
}

impl Port {
    fn open(path: &str, exclusive: bool) -> Option<Self> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let share = if exclusive {
            FILE_SHARE_NONE
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        };
        // SAFETY: 仅使用已验证的设备接口路径，串口被占用时直接失败。
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                share,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        Some(Self(handle, None))
    }

    fn transfer(&self, batch: &Batch, op: Op<'_>, timeout: Duration) -> Option<usize> {
        let ms = batch.remaining()?.min(timeout).as_millis() as u32;
        let event = Event::new().ok()?;
        let mut ov = OVERLAPPED {
            hEvent: event.handle(),
            ..Default::default()
        };
        // SAFETY: 每次独立分配 OVERLAPPED。Misiom 使用 METHOD_NEITHER，输入输出均为
        // 独立可写缓冲区，直至完成或取消并回收后才能释放。
        let result = unsafe {
            match op {
                Op::Read(buf) => ReadFile(self.0, Some(buf), None, Some(&mut ov)),
                Op::Write(buf) => WriteFile(self.0, Some(buf), None, Some(&mut ov)),
                Op::Battery(req, reply) => DeviceIoControl(
                    self.0,
                    0x2214D3,
                    Some(req.as_mut_ptr().cast()),
                    128,
                    Some(reply.as_mut_ptr().cast()),
                    128,
                    None,
                    Some(&mut ov),
                ),
            }
        };
        let mut size = 0;
        if let Err(err) = result {
            if err.code() != HRESULT::from_win32(ERROR_IO_PENDING.0) {
                return None;
            }
            let events = [batch.stop.handle(), event.handle()];
            // SAFETY: 等待期间持有两个事件；超时或停止时同步回收仍在访问栈缓冲区的请求。
            if unsafe { WaitForMultipleObjects(&events, false, ms) }.0 != WAIT_OBJECT_0.0 + 1 {
                unsafe {
                    let _ = CancelIoEx(self.0, Some(&ov));
                    let _ = GetOverlappedResult(self.0, &ov, &mut size, true);
                }
                return None;
            }
        }
        // SAFETY: 对应请求已完成，句柄与 ov 仍有效。
        unsafe { GetOverlappedResult(self.0, &ov, &mut size, true) }.ok()?;
        Some(size as usize)
    }
}

fn misiom_request() -> [u8; 128] {
    // O HUB 电量请求为七个小端 DWORD，末项是读取标志。
    let mut request = [0; 128];
    for (word, field) in [0x17u32, 0x43, 0x17, 0x87, 0, 0, 1]
        .into_iter()
        .zip(request.as_chunks_mut::<4>().0)
    {
        field.copy_from_slice(&word.to_le_bytes());
    }
    request
}

fn misiom_level(raw: &[u8]) -> Option<u8> {
    match raw {
        &[0x87, level @ 1..=100, ..] => Some(level),
        _ => None,
    }
}

pub(super) fn misiom(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let scorpio = receiver.vid == 0x3206;
    if !receiver.collections.iter().any(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && (!scorpio || c.product.trim().eq_ignore_ascii_case("Misiom-Scorpio"))
    }) {
        return None;
    }
    let path = match interface(receiver, &AUDIO, r"}\xmosctl")? {
        Some(path) => path,
        None => interface(receiver, &MISIOM, r"}\control")??,
    };
    batch.remaining()?;
    let port = Port::open(&path, false)?;
    let mut reply = [0; 128];
    let mut request = misiom_request();
    let len = port.transfer(
        batch,
        Op::Battery(&mut request, &mut reply),
        Duration::from_millis(500),
    )?;
    // 该驱动即使成功填入回复也可能返回 0 字节，仍要校验操作码和有效电量。
    let level = misiom_level(if len == 0 { &reply } else { reply.get(..len)? })?;
    let name = if scorpio {
        "Misiom Scorpio"
    } else {
        "Misiom Alpha Pro"
    };
    Some(build_reading(
        receiver,
        name,
        Kind::Headphones,
        Some(level),
        None,
        false,
        None,
    ))
}

fn configure(port: &mut Port, baud: u32) -> Option<()> {
    let mut dcb = DCB {
        DCBlength: size_of::<DCB>() as u32,
        ..Default::default()
    };
    // SAFETY: 已独占打开目标串口，结构长度正确。仅设置本地串口参数 8N1、DTR 和 RTS。
    unsafe {
        GetCommState(port.0, &mut dcb).ok()?;
        if port.1.is_none() {
            let mut timeouts = COMMTIMEOUTS::default();
            GetCommTimeouts(port.0, &mut timeouts).ok()?;
            port.1 = Some((dcb, timeouts));
        }
    }
    dcb.BaudRate = baud;
    dcb.ByteSize = 8;
    dcb.StopBits = ONESTOPBIT;
    dcb.Parity = NOPARITY;
    dcb._bitfield = 1 | (1 << 4) | (1 << 12);
    let timeouts = COMMTIMEOUTS {
        ReadIntervalTimeout: 20,
        ReadTotalTimeoutConstant: 80,
        WriteTotalTimeoutConstant: 150,
        ..Default::default()
    };
    // SAFETY: 串口和参数在调用期间有效，仅清理旧接收数据。
    unsafe {
        SetCommState(port.0, &dcb).ok()?;
        SetCommTimeouts(port.0, &timeouts).ok()?;
        PurgeComm(port.0, PURGE_RXCLEAR).ok()
    }
}

#[derive(Clone, Copy)]
enum Get {
    Link,
    Status,
    Battery(u8),
}

impl Get {
    fn request(self) -> [u8; 12] {
        let (group, id, tid) = match self {
            Self::Link => (0x21, 1, 1),
            Self::Status => (0x41, 2, 1),
            Self::Battery(tid) => (0x41, 4, tid),
        };
        let mut req = [1, 0, 0xFC, 8, 0x96, 0xC3, group, id, 1, tid, 0, 0];
        req[11] = sum_u8(&req[4..11]);
        req
    }

    fn response(self, data: &[u8]) -> Option<[u8; 2]> {
        let (event, id, size) = match self {
            Self::Link => (0x12, 1, 13),
            Self::Status => (0x14, 2, 18),
            Self::Battery(_) => (0x14, 4, 14),
        };
        let tid = self.request()[9];
        for frame in data.windows(size) {
            if !frame.starts_with(&[4, 0xFF, size as u8 - 3, 0, 0x96, 0xC3, event, id])
                || sum_u8(&frame[4..size - 1]) != frame[size - 1]
            {
                continue;
            }
            // 14 04 A0 为设备主动推送；重试时也可能先收到事务 1 的有效回复。
            let answer = frame[8] == 0x10 && (frame[9] == 1 || frame[9] == tid) && frame[10] == 0;
            if (answer || (id == 4 && frame[8] == 0xA0))
                && (id == 2 || frame[11] <= 1)
                && (id != 4 || frame[12] <= 100)
            {
                return Some([frame[11], frame[12]]);
            }
        }
        None
    }

    fn exchange(self, port: &Port, batch: &Batch) -> Option<Option<[u8; 2]>> {
        let request = self.request();
        if port.transfer(batch, Op::Write(&request), Duration::from_millis(200))? != request.len() {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(650);
        let mut data = Vec::with_capacity(146);
        let mut block = [0; 128];
        for _ in 0..32 {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let n = port.transfer(batch, Op::Read(&mut block), rem + Duration::from_millis(80))?;
            data.extend_from_slice(block.get(..n)?);
            if let Some(frame) = self.response(&data) {
                return Some(Some(frame));
            }
            // 最大回复为 18 字节，只保留未收齐的尾部。
            data.drain(..data.len().saturating_sub(17));
        }
        Some(None)
    }
}

pub(super) fn inzone_h9(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let path = interface(receiver, &SERIAL, "}")??;
    batch.remaining()?;
    let mut port = Port::open(&path, true)?;
    for baud in [115_200, 460_800] {
        configure(&mut port, baud)?;
        if !batch.sleep(Duration::from_millis(250)) {
            return None;
        }
        // 只有链路查询静默才换波特率；明确离线或 I/O 失败立即停止。
        match Get::Link.exchange(&port, batch)? {
            None => continue,
            Some([0, _]) => return None,
            Some(_) => {}
        }
        Get::Status.exchange(&port, batch)?;
        for tid in [1, 2] {
            if let Some([charge, level]) = Get::Battery(tid).exchange(&port, batch)? {
                return Some(UsbReading::named(
                    "Sony INZONE H9",
                    Kind::Headphones,
                    level,
                    Some(charge == 1),
                ));
            }
        }
        break;
    }
    None
}

fn is_n9_instance(instance: &str, pid: u16, suffix: &str) -> bool {
    let upper = instance.to_ascii_uppercase();
    let Some((hardware, tail)) = upper.rsplit_once('\\') else {
        return false;
    };
    // 部分固件在 PID 和接口号之间带四位修订号。父节点和 MI_05 子节点必须分别精确匹配。
    let Some(revision) = hardware
        .strip_prefix(&format!(r"USB\VID_373B&PID_{pid:04X}"))
        .and_then(|s| s.strip_suffix(suffix))
    else {
        return false;
    };
    !tail.is_empty()
        && !tail.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        && (revision.is_empty()
            || revision
                .strip_prefix("&REV_")
                .is_some_and(|v| v.len() == 4 && v.bytes().all(|b| b.is_ascii_hexdigit())))
}

#[derive(Clone, Copy)]
enum N9Query {
    Online = 4,
    Battery = 3,
}

impl N9Query {
    fn parse(self, frame: &[u8]) -> Option<u8> {
        if frame.len() != 64 || !frame.starts_with(&[4, 0, self as u8, 0]) {
            return None;
        }
        match self {
            Self::Online => (frame[4] <= 1).then_some(frame[4]),
            Self::Battery => {
                // 最高位的充电含义尚未实测，不能据此显示充电状态。
                let level = frame[4] & 0x7F;
                (1..=100).contains(&level).then_some(level)
            }
        }
    }

    fn read(self, batch: &Batch, port: &Port) -> Option<u8> {
        batch.remaining()?;
        // SAFETY: 只清理刚刚独占打开的目标串口，避免使用上轮残留的应答。
        unsafe { PurgeComm(port.0, PURGE_RXCLEAR) }.ok()?;
        let mut request = [0; 64];
        request[..3].copy_from_slice(&[2, 0, self as u8]);
        if port.transfer(batch, Op::Write(&request), Duration::from_millis(300))? != request.len() {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(1200);
        self.receive(|buf| {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            port.transfer(batch, Op::Read(buf), remaining)
        })
    }

    fn receive(self, mut read: impl FnMut(&mut [u8]) -> Option<usize>) -> Option<u8> {
        let mut frame = [0; 64];
        let mut empty = 0;
        // 9600 波特时 ReadFile 可能一次只给一个字节。按完整帧跳过 82 事件，禁止在载荷中搜帧头。
        for _ in 0..16 {
            let mut used = 0;
            while used < frame.len() {
                let n = read(&mut frame[used..])?;
                // 串口单次超时会返回 0；异常驱动若立即返回，也必须在有限次数内停止。
                if n == 0 {
                    empty += 1;
                    if empty == 16 {
                        return None;
                    }
                }
                used += n;
            }
            if frame.starts_with(&[4, 0, self as u8]) {
                return self.parse(&frame);
            }
            if frame.starts_with(&[4, 0, 4, 0, 0]) {
                return None;
            }
        }
        None
    }
}

pub(super) fn n9(receiver: &UsbReceiver, batch: &Batch, name: &str) -> Option<UsbReading> {
    if !is_n9_instance(&receiver.instance, receiver.pid, "") {
        return None;
    }
    let path = interface(receiver, &SERIAL, "}")??;
    batch.remaining()?;
    let mut port = Port::open(&path, true)?;
    configure(&mut port, 9600)?;
    if N9Query::Online.read(batch, &port)? != 1 {
        return None;
    }
    let level = N9Query::Battery.read(batch, &port)?;
    Some(UsbReading::named(name, Kind::Headphones, level, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn n9_serial_preserves_frame_boundaries_and_stops_on_disconnect() {
        assert_eq!(N9Query::Online.receive(|_| Some(0)), None);
        let mut input = [0; 192];
        input[..3].copy_from_slice(&[4, 0, 0x82]);
        input[13..18].copy_from_slice(&[4, 0, 4, 0, 1]);
        input[64..69].copy_from_slice(&[4, 0, 4, 0, 0]);
        input[128..133].copy_from_slice(&[4, 0, 4, 0, 1]);
        let mut iter = input.into_iter();
        let mut read = |buf: &mut [u8]| {
            buf[0] = iter.next()?;
            Some(1)
        };
        assert_eq!(N9Query::Online.receive(&mut read), Some(0));
        assert_eq!(N9Query::Online.receive(&mut read), Some(1));
        assert_eq!(N9Query::Battery.receive(&mut read), None);
        let mut input = [0; 128];
        input[..3].copy_from_slice(&[4, 0, 4]);
        input[64..69].copy_from_slice(&[4, 0, 3, 0, 75]);
        let mut chunks = input.chunks(64);
        assert_eq!(
            N9Query::Battery.receive(|buf| {
                buf.copy_from_slice(chunks.next()?);
                Some(64)
            }),
            None
        );
        assert_eq!(chunks.len(), 1);
    }

    #[test]
    fn n9_serial_requires_the_right_interface_and_aligned_status_and_power() {
        let port = r"USB\VID_373B&PID_11CB&MI_05\7&1&0&0005";
        let is_port = |s: &str| is_n9_instance(s, 0x11CB, "&MI_05");
        assert!(is_port(port));
        assert!(is_port(&port.replace("&MI", "&rev_03af&MI")));
        assert!(!is_port(&port.replace("&MI", "&REV_000G&MI")));
        assert!(!is_port(&port.replace("&MI", "&REV_12345&MI")));
        assert!(!is_port(&port.replace("&MI", "&COL01&MI")));
        assert!(!is_port(&port.replace("11CB", "11CA")));
        assert!(!is_port(&port.replace("05", "06")));
        assert!(!is_port(&format!(r"{port}\extra")));
        assert!(!is_port(&format!("{port}\0COM1")));
        assert!(!is_n9_instance(port, 0x11CB, ""));
        assert!(is_n9_instance(
            r"usb\vid_373b&pid_11cb&rev_00a1\A",
            0x11CB,
            ""
        ));
        let mut r = [0; 64];
        r[..5].copy_from_slice(&[4, 0, 0x82, 0, 1]);
        assert_eq!(N9Query::Online.parse(&r), None);
        r[2] = 4;
        assert_eq!(N9Query::Online.parse(&r), Some(1));
        assert_eq!(N9Query::Battery.parse(&r), None);
        r[4] = 0;
        assert_eq!(N9Query::Online.parse(&r), Some(0));
        r[2] = 3;
        for (raw, expected) in [(0, None), (0x80, None), (0xFF, None), (0xA8, Some(40))] {
            r[4] = raw;
            assert_eq!(N9Query::Battery.parse(&r), expected);
        }
        assert_eq!(N9Query::Battery.parse(&r[..63]), None);
        r[3] = 1;
        assert_eq!(N9Query::Battery.parse(&r), None);
    }

    #[test]
    fn misiom_checks_exact_interface_and_refuses_offline() {
        let matches = |path| matches_interface(0x39A5, 0x3FF1, path, r"}\control");
        assert!(matches(r"\\?\USB#VID_39A5&PID_3FF1&MI_00#X#{guid}\Control"));
        assert!(!matches(
            r"\\?\usb#vid_39a5&pid_3ff1&mi_01#X#{guid}\control"
        ));
        assert!(!matches(
            r"\\?\usb#vid_39a5&pid_3d21&mi_00#X#{guid}\control"
        ));
        assert!(!matches(
            r"\\?\usb#vid_39a5&pid_3ff1&mi_00#X#{guid}\xmosctl"
        ));
        let req = misiom_request();
        assert_eq!(req[12], 0x87);
        assert_eq!(req[24], 1);
        assert!(req[25..].iter().all(|&b| b == 0));
        assert_eq!(misiom_level(&[0x87, 64]), Some(64));
        for r in [[0x87, 0], [0x87, 101], [0, 0], [0x88, 100]] {
            assert_eq!(misiom_level(&r), None);
        }
    }

    #[test]
    fn h9_validates_serial_events_before_accepting_charge() {
        let matches = |path| matches_interface(0x054C, 0x0E53, path, "}");
        assert!(matches(r"\\?\USB#VID_054C&PID_0E53#A#{guid}"));
        assert!(matches(r"\\?\USB#VID_054C&PID_0E53&MI_03#A#{guid}"));
        assert!(!matches(r"\\?\USB#VID_054C&PID_0E53&MI_003#A#{guid}"));
        assert!(!matches(r"\\?\USB#VID_054C&PID_0E53A#A#{guid}"));
        assert!(!matches(
            r"\\?\USB#VID_054C&PID_0E53&MI_01#A#{guid}\Control"
        ));
        let mut r = [4, 0xFF, 11, 0, 0x96, 0xC3, 0x14, 4, 0x10, 2, 0, 1, 27, 0];
        r[13] = sum_u8(&r[4..13]);
        assert_eq!(Get::Battery(1).response(&r), None);
        assert_eq!(Get::Battery(2).response(&r), Some([1, 27]));
        assert_eq!(Get::Link.response(&r), None);
        r[8] = 0xA0;
        assert_eq!(Get::Battery(2).response(&r), None);
        r[13] = sum_u8(&r[4..13]);
        assert_eq!(Get::Battery(1).response(&r), Some([1, 27]));
        r[12] = 0xFF;
        r[13] = sum_u8(&r[4..13]);
        assert_eq!(Get::Battery(2).response(&r), None);
        let mut link = [4, 0xFF, 10, 0, 0x96, 0xC3, 0x12, 1, 0x10, 1, 0, 0, 0];
        link[12] = sum_u8(&link[4..12]);
        assert_eq!(Get::Link.response(&link).unwrap()[0], 0);
    }
}
