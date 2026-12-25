//! 在现有电量采集线程上临时打开已配对耳机的串口服务。只发一次查询，不保持连接。
use super::{BtDeviceOverride, Decoder};
use crate::{
    apartment::{Event, dispatch_until},
    battery::Batch,
};
use std::{
    mem::size_of,
    os::windows::io::{FromRawSocket, OwnedSocket},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::Bluetooth::{
            AF_BTH, BLUETOOTH_DEVICE_INFO, BTHPROTO_RFCOMM, BluetoothGetDeviceInfo, SO_BTH_ENCRYPT,
            SOCKADDR_BTH, SOL_RFCOMM,
        },
        Networking::WinSock::*,
    },
    core::GUID,
};

const SPP: GUID = GUID::from_u128(0x00001101_0000_1000_8000_00805f9b34fb);
const QUERY: &[u8] = &[0x5a, 0, 9, 0, 1, 8, 1, 0, 2, 0, 3, 0, 0xfb, 0xb9];

#[test]
fn read_request_checksum() {
    assert_eq!(super::xmodem(QUERY), 0);
}

struct Winsock;
impl Drop for Winsock {
    fn drop(&mut self) {
        // SAFETY: 仅在本次 WSAStartup 成功后创建，套接字已先关闭。
        unsafe {
            WSACleanup();
        }
    }
}

struct Channel<'a> {
    socket: SOCKET,
    ready: &'a Event,
    batch: &'a Batch,
    deadline: Instant,
}

impl Channel<'_> {
    fn wait(&self, wanted: u32) -> Option<()> {
        loop {
            let ms = self
                .deadline
                .checked_duration_since(Instant::now())?
                .as_millis() as u32;
            if ms == 0
                || dispatch_until(&[self.batch.stop.handle(), self.ready.handle()], ms).ok()? != 1
            {
                return None;
            }
            let mut events = WSANETWORKEVENTS::default();
            // SAFETY: 套接字和手动复位事件均由本次查询持有，枚举同时复位事件。
            if unsafe {
                WSAEnumNetworkEvents(
                    self.socket,
                    WSAEVENT(self.ready.handle().0 as isize),
                    &mut events,
                )
            } != 0
            {
                return None;
            }
            let flags = events.lNetworkEvents as u32;
            if flags & wanted != 0 {
                return (events.iErrorCode[wanted.trailing_zeros() as usize] == 0).then_some(());
            }
            if flags & FD_CLOSE != 0 {
                return None;
            }
        }
    }

    fn transfer(&self, event: u32, mut io: impl FnMut() -> i32) -> Option<usize> {
        loop {
            if self.batch.stopped() || Instant::now() >= self.deadline {
                return None;
            }
            match io() {
                n if n > 0 => return Some(n as usize),
                // SAFETY: 紧接着本线程的 send 或 recv 读取错误码。
                SOCKET_ERROR if unsafe { WSAGetLastError() } == WSAEWOULDBLOCK => {
                    self.wait(event)?
                }
                _ => return None,
            }
        }
    }
}

pub(super) fn read(
    address: u64,
    batch: &Batch,
    opened: &mut Option<Instant>,
) -> Option<BtDeviceOverride> {
    // 设备变化后异步队列里可能还有旧的 watch 快照。只核对本机连接，不搜索或唤醒耳机。
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    info.Address.Anonymous.ullLong = address;
    // SAFETY: 传入按系统结构大小初始化的独占缓冲区，地址仅来自配对的经典蓝牙端点。
    if unsafe { BluetoothGetDeviceInfo(None, &mut info) } != 0
        || !info.fConnected.as_bool()
        || !info.fAuthenticated.as_bool()
        || batch.remaining().is_none()
    {
        return None;
    }
    let deadline = batch.deadline.min(Instant::now() + Duration::from_secs(3));
    let ready = Event::new().ok()?;
    // SAFETY: 提供有效的 WSADATA 缓冲区，每次成功启动都由 Winsock 守卫配对释放。
    if unsafe { WSAStartup(0x202, &mut WSADATA::default()) } != 0 {
        return None;
    }
    let _winsock = Winsock;
    // SAFETY: 仅创建经典蓝牙 RFCOMM 流套接字，所有权立即交给 OwnedSocket。
    let sock = unsafe { socket(AF_BTH.into(), SOCK_STREAM, BTHPROTO_RFCOMM as i32) }.ok()?;
    // SAFETY: sock 是本线程新建的唯一有效套接字，守卫活到最后一次操作结束。
    let _owned = unsafe { OwnedSocket::from_raw_socket(sock.0 as _) };
    let link = Channel {
        socket: sock,
        ready: &ready,
        batch,
        deadline,
    };
    let remote = SOCKADDR_BTH {
        addressFamily: AF_BTH,
        btAddr: address,
        serviceClassId: SPP,
        port: 0,
    };
    // SAFETY: 使用已配对设备的加密链路。WSAEventSelect 在 connect 前启用非阻塞模式。
    unsafe {
        if setsockopt(
            sock,
            SOL_RFCOMM as i32,
            SO_BTH_ENCRYPT as i32,
            Some(&1u32.to_ne_bytes()),
        ) != 0
            || WSAEventSelect(
                sock,
                Some(WSAEVENT(ready.handle().0 as isize)),
                (FD_CONNECT | FD_WRITE | FD_READ | FD_CLOSE) as i32,
            ) != 0
        {
            return None;
        }
        // 端口为零时系统按服务 UUID 解析，不猜频道，也不向任意串口写入。
        if connect(
            sock,
            (&raw const remote).cast(),
            size_of::<SOCKADDR_BTH>() as i32,
        ) != 0
        {
            if WSAGetLastError() != WSAEWOULDBLOCK {
                return None;
            }
            link.wait(FD_CONNECT)?;
        }
    }
    *opened = Some(Instant::now());
    let mut remaining = QUERY;
    while !remaining.is_empty() {
        // SAFETY: 非阻塞 send 只在调用期间读取当前剩余字节。
        let n = link.transfer(FD_WRITE, || unsafe {
            send(sock, remaining, SEND_RECV_FLAGS(0))
        })?;
        remaining = &remaining[n..];
    }
    let mut decoder = Decoder::default();
    let mut buf = [0; 1024];
    // 即使对端一直上报无关事件也限制每轮解析量。
    let mut budget: usize = 16384;
    while budget > 0 {
        // SAFETY: 非阻塞 recv 只向本线程独占的切片写入，返回实际长度。
        let n = link.transfer(FD_READ, || unsafe {
            recv(sock, &mut buf, SEND_RECV_FLAGS(0))
        })?;
        if let Some(value) = decoder.feed(&buf[..n]) {
            return Some(value);
        }
        budget = budget.saturating_sub(n);
    }
    None
}
