//! 由 Windows 完成 DNS、证书和主机名验证。连接、收发都能在卸载时取消。
#[cfg(test)]
#[path = "proxy_tests.rs"]
mod proxy_tests;

use schannel::{
    schannel_cred::{Direction, Protocol, SchannelCred},
    tls_stream::{Builder, TlsStream},
};
use std::{
    cell::Cell,
    collections::VecDeque,
    io::{self, BufRead, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Foundation::Uri,
    Networking::{Connectivity::NetworkInformation, EndpointPair, HostName, Sockets::StreamSocket},
    Storage::Streams::{DataReader, DataWriter, InputStreamOptions},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, Interface},
};
use windows_future::{AsyncStatus, IAsyncInfo};

pub struct Runtime;

impl Runtime {
    pub fn start() -> windows::core::Result<Self> {
        // SAFETY: 仅在新建的收信线程初始化，所有 WinRT 对象先于本守卫析构。
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: 在初始化成功的同一线程成对释放。
        unsafe { RoUninitialize() }
    }
}

#[derive(Clone, Copy)]
enum Poll {
    Interactive,
    IdleRead,
}

pub struct Budget<'a> {
    stop: &'a AtomicBool,
    deadline: Cell<Instant>,
    remaining: Cell<usize>,
}

impl<'a> Budget<'a> {
    pub fn new(stop: &'a AtomicBool) -> Self {
        Self {
            stop,
            deadline: Cell::new(Instant::now()),
            remaining: Cell::new(0),
        }
    }

    pub fn reset(&self, timeout: Duration) {
        self.deadline.set(Instant::now() + timeout);
        // 即使对端忽略分段 FETCH 或不停发未请求的响应，也要限制整轮读取。
        self.remaining.set(2 * 1024 * 1024);
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline.get()
    }

    fn next_poll(&self, mode: Poll, start: Instant, now: Instant) -> Option<Duration> {
        let deadline = self.deadline.get();
        if self.stop.load(Ordering::Acquire) || now >= deadline {
            return None;
        }
        let fast = Duration::from_millis(10);
        let interval = match mode {
            Poll::Interactive => fast,
            // 每次读取先快速检查几次，只有持续等待服务器推送才逐步放宽间隔。
            Poll::IdleRead => ((now - start) / 4).clamp(fast, Duration::from_millis(200)),
        };
        Some(interval.min(deadline - now))
    }

    fn wait(&self, operation: &impl Interface, mode: Poll) -> io::Result<()> {
        // 不注册 Completed：系统异步回调可能在宿主卸载 DLL 之后才执行。
        let info = operation.cast::<IAsyncInfo>()?;
        let start = Instant::now();
        while let Some(delay) = self.next_poll(mode, start, Instant::now()) {
            if info.Status()? != AsyncStatus::Started {
                return Ok(());
            }
            thread::park_timeout(delay);
        }
        let _ = info.Cancel();
        Err(io::ErrorKind::TimedOut.into())
    }
}

pub struct Socket<'a> {
    socket: StreamSocket,
    input: DataReader,
    read_poll: Poll,
    output: DataWriter,
    pending: VecDeque<u8>,
    budget: &'a Budget<'a>,
}

impl<'a> Socket<'a> {
    pub fn connect(
        host: &str,
        port: u16,
        budget: &'a Budget<'a>,
    ) -> Result<TlsStream<Self>, &'static str> {
        // WinRT 内置 TLS 有时读不到紧跟握手的 QQ 邮箱问候。保留可取消的 TCP，
        // 由 Schannel 保管握手后多读的密文；证书和主机名验证成功后才交给协议层。
        Self::connect_plain(host, port, budget)?.start_tls(host)
    }

    pub fn connect_plain(
        host: &str,
        port: u16,
        budget: &'a Budget<'a>,
    ) -> Result<Self, &'static str> {
        // 直接 TLS 和 SMTP STARTTLS 都要先按同一套系统规则建连。
        match Self::system_tunnel(host, port, budget) {
            Ok(Some(tunnel)) => Ok(tunnel),
            Ok(None) => Self::tcp(host, port, budget).map_err(|_| "network"),
            Err(_) => Err("proxy"),
        }
    }

    fn system_tunnel(host: &str, port: u16, budget: &'a Budget<'a>) -> io::Result<Option<Self>> {
        // 绑定本地地址会禁用 StreamSocket 自动代理。用目标域名和实际端口查询 Windows
        // 的 HTTPS 代理和绕过规则；走代理时由代理解析邮箱域名。
        let target = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let uri = Uri::CreateUri(&HSTRING::from(format!("https://{target}/")))?;
        let query = NetworkInformation::GetProxyConfigurationAsync(&uri)?;
        budget.wait(&query, Poll::Interactive)?;
        let config = query.GetResults()?;
        let proxies = config.ProxyUris()?;
        for i in 0..proxies.Size()? {
            if budget.stop.load(Ordering::Relaxed) || budget.expired() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let proxy = proxies.GetAt(i)?;
            if proxy.SchemeName()? != "http" {
                continue;
            }
            let name = proxy.Host()?.to_string_lossy();
            let Ok(port @ 1..) = u16::try_from(proxy.Port()?) else {
                continue;
            };
            // 和宿主一样，只在连接代理失败时尝试下一条路由，不能绕过代理的明确拒绝。
            if let Ok(mut socket) = Self::tcp(name.trim_matches(['[', ']']), port, budget) {
                socket.pending = http_connect(&mut socket, &target)?;
                return Ok(Some(socket));
            }
        }
        if config.CanConnectDirectly()? {
            Ok(None)
        } else {
            Err(io::ErrorKind::NotConnected.into())
        }
    }

    pub fn start_tls(self, host: &str) -> Result<TlsStream<Self>, &'static str> {
        let cred = SchannelCred::builder()
            .enabled_protocols(&[Protocol::Tls12, Protocol::Tls13])
            .acquire(Direction::Outbound)
            .map_err(|_| "tls")?;
        Builder::new()
            .domain(host)
            .connect(cred, self)
            .map_err(|_| "tls")
    }

    fn tcp(host: &str, port: u16, budget: &'a Budget<'a>) -> io::Result<Self> {
        let socket = StreamSocket::new()?;
        // WinRT 的 ConnectAsync(HostName, port) 在多网卡机器上按主机名列表顺序挑本地地址，
        // 可能选到没有默认路由的网卡；显式用路由决定的源地址建立 EndpointPair。
        let connect = match local_address(host, port) {
            Ok(local) => {
                let pair = EndpointPair::CreateEndpointPair(
                    &HostName::CreateHostName(&HSTRING::from(local.to_string()))?,
                    &HSTRING::from("0"),
                    &HostName::CreateHostName(&HSTRING::from(host))?,
                    &HSTRING::from(port.to_string()),
                )?;
                socket.ConnectWithEndpointPairAsync(&pair)?
            }
            Err(_) => socket.ConnectAsync(
                &HostName::CreateHostName(&HSTRING::from(host))?,
                &HSTRING::from(port.to_string()),
            )?,
        };
        budget.wait(&connect, Poll::Interactive)?;
        connect.GetResults()?;
        let input = DataReader::CreateDataReader(&socket.InputStream()?)?;
        input.SetInputStreamOptions(InputStreamOptions::Partial)?;
        let output = DataWriter::CreateDataWriter(&socket.OutputStream()?)?;
        Ok(Self {
            socket,
            input,
            read_poll: Poll::Interactive,
            output,
            pending: VecDeque::new(),
            budget,
        })
    }
}

fn http_connect(stream: &mut (impl Read + Write), target: &str) -> io::Result<VecDeque<u8>> {
    // 隧道建立前只发目标地址，邮箱凭据等通过原主机名的 TLS 校验后才发送。
    stream.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())?;
    let mut reader = io::BufReader::new(stream.take(16 * 1024));
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if reader.read_until(b'\n', &mut head)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    let status = head.split(|&c| c == b'\r').next().unwrap_or_default();
    let mut fields = status.split(|&c| c == b' ');
    match (fields.next(), fields.next()) {
        // STARTTLS 的 220 问候可能和代理响应同包，不能随临时读缓冲区一起丢弃。
        (Some(b"HTTP/1.0" | b"HTTP/1.1"), Some([b'2', b'0'..=b'9', b'0'..=b'9'])) => {
            Ok(reader.buffer().to_vec().into())
        }
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// 取系统路由表在连接 `host:port` 时会使用的本地地址（UDP connect 只做路由选择，不发包）。
fn local_address(host: &str, port: u16) -> io::Result<std::net::IpAddr> {
    use std::net::{ToSocketAddrs, UdpSocket};

    let addrs: Vec<_> = (host, port).to_socket_addrs()?.collect();
    let remote = addrs
        .iter()
        .find(|addr| addr.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "host has no address"))?;
    let probe = UdpSocket::bind(if remote.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })?;
    probe.connect(remote)?;
    Ok(probe.local_addr()?.ip())
}

impl Read for Socket<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.pending.is_empty() {
            return self.pending.read(buf);
        }
        let left = self.budget.remaining.get();
        if left == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let load = self.input.LoadAsync(left.min(buf.len()) as u32)?;
        self.budget.wait(&load, self.read_poll)?;
        let n = load.GetResults()? as usize;
        self.input.ReadBytes(&mut buf[..n])?;
        self.budget.remaining.set(left - n);
        Ok(n)
    }
}

impl Write for Socket<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.WriteBytes(buf)?;
        let store = self.output.StoreAsync()?;
        self.budget.wait(&store, Poll::Interactive)?;
        Ok(store.GetResults()? as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct IdleStream<'a>(pub TlsStream<Socket<'a>>, pub Duration);

impl Read for IdleStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for IdleStream<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl imap::extensions::idle::SetReadTimeout for IdleStream<'_> {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> imap::Result<()> {
        // imap 在发 DONE 前清除 IDLE 超时；恢复账号时限，避免断网时一直等不到应答。
        let socket = self.0.get_mut();
        socket.read_poll = if timeout.is_some() {
            Poll::IdleRead
        } else {
            Poll::Interactive
        };
        socket.budget.reset(timeout.unwrap_or(self.1));
        Ok(())
    }
}

impl Drop for Socket<'_> {
    fn drop(&mut self) {
        let _ = self.socket.Close();
    }
}

#[test]
fn idle_reads_slow_down_without_delaying_commands_or_exceeding_the_budget() {
    let stop = AtomicBool::new(false);
    let budget = Budget::new(&stop);
    let start = Instant::now();
    let deadline = start + Duration::from_secs(60);
    budget.deadline.set(deadline);
    let tick = Duration::from_millis(10);
    let mut now = start;
    let mut polls = 0;
    while let Some(delay) = budget.next_poll(Poll::IdleRead, start, now) {
        if polls < 4 {
            assert_eq!(delay, tick);
        }
        assert!(delay > Duration::ZERO && delay <= Duration::from_millis(200));
        now += delay;
        polls += 1;
    }
    assert_eq!(now, deadline);
    assert!((300..=320).contains(&polls));
    let late = start + Duration::from_secs(30);
    assert_eq!(budget.next_poll(Poll::Interactive, start, late), Some(tick));
    assert_eq!(budget.next_poll(Poll::IdleRead, late, late), Some(tick));
    let tail = Duration::from_millis(2);
    assert_eq!(
        budget.next_poll(Poll::IdleRead, start, deadline - tail),
        Some(tail)
    );
    stop.store(true, Ordering::Release);
    assert_eq!(budget.next_poll(Poll::IdleRead, start, late), None);
    assert_eq!(budget.next_poll(Poll::Interactive, start, late), None);
}

#[test]
#[ignore = "手动验证 QQ 邮箱的 TLS 首包和连续收发，不登录、不读取邮件"]
fn qq_greeting_and_capability() {
    let _runtime = Runtime::start().unwrap();
    let stop = AtomicBool::new(false);
    let budget = Budget::new(&stop);
    budget.reset(Duration::from_secs(15));
    let socket = Socket::connect("imap.qq.com", 993, &budget).unwrap();
    let mut client = imap::Client::new(socket);
    assert!(client.read_greeting().unwrap().starts_with(b"* OK "));
    assert!(client.capabilities().unwrap().has_str("IMAP4rev1"));
}
