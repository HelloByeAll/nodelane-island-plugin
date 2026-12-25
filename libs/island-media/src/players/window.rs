//! 播放器进程校验和后台点击。点击逻辑移植自 ClearDesk v2.4.6
//! WindowPeek.PostClick（MIT，Copyright (c) 2026 visual-life）。
use super::{Check, Identity, Like, LocalControl, SodaReceipt, WindowControls, qqmusic, soda};
use crate::{
    media::{Command, Track, changed},
    runtime::Event,
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Arc,
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM},
        Globalization::{CSTR_EQUAL, CompareStringOrdinal},
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
                SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
            },
        },
    },
    core::{HSTRING, PWSTR, Result},
};

#[derive(Debug, Clone, Copy)]
pub(super) enum Player {
    Qq,
    Soda,
}

#[derive(Debug)]
pub(super) struct Target {
    pub player: Player,
    pub pid: u32,
    pub process: OwnedHandle,
    pub created: i64,
    pub duration: f64,
}

impl Player {
    fn target(self, track: &Track, duration: f64) -> Option<Target> {
        let (host, exe) = match self {
            Self::Qq => (qqmusic::daemon()?, "QQMusic.exe"),
            Self::Soda => (soda::host()?, "SodaMusic.exe"),
        };
        let pid = owner(host);
        let (process, created, path) = process(pid, exe, None)?;
        // SMTC 报完整路径时还要核对安装目录，不能跨实例借用同名窗口。
        if track.app_id.contains(['\\', '/'])
            && !same_path(&path, &HSTRING::from(track.app_id.replace('/', "\\")))
        {
            return None;
        }
        Some(Target {
            player: self,
            pid,
            process,
            created,
            duration,
        })
    }

    pub(super) fn bind(
        self,
        track: &Track,
        duration: f64,
        stop: Option<&Event>,
        receipt: Option<&mut SodaReceipt>,
    ) -> WindowControls {
        let mut controls = WindowControls {
            duration,
            like: Like::Unavailable,
            ..Default::default()
        };
        let Some(target) = self.target(track, duration) else {
            return controls;
        };
        controls.pid = Some(target.pid);
        let (like, seek) = match self {
            Self::Qq => qqmusic::probe(target.pid, track, stop),
            Self::Soda => (soda::probe(target.pid, track, stop, receipt), false),
        };
        // 只传递进程身份，不缓存窗口和无障碍对象。任一能力可用即可绑定。
        if (seek || matches!(like, Like::Toggle(_) | Like::Pending(_))) && alive(&target.process) {
            controls.target = Some(Arc::new(target));
            controls.like = like;
            controls.seek = seek;
        }
        controls
    }
}

impl LocalControl for Target {
    fn identity(&self) -> Identity {
        Identity::Window {
            pid: self.pid,
            created: self.created,
            duration: self.duration,
        }
    }

    fn control(&self, command: Command, check: Check<'_>) -> Result<bool> {
        let Check::System(system) = check else {
            return Ok(false);
        };
        if !alive(&self.process) {
            return Err(changed());
        }
        match (self.player, command) {
            (Player::Qq, Command::Seek(_) | Command::Like) => self.control_qq(command, system),
            (Player::Soda, Command::Like) => soda::toggle(self, system),
            _ => Ok(false),
        }
    }
}

pub(super) fn owner(window: HWND) -> u32 {
    let mut owner = 0;
    // SAFETY: 不解引用窗口句柄，失效时系统返回 0。
    unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
    owner
}

pub(super) fn owns(window: HWND, pid: u32) -> bool {
    pid != 0 && owner(window) == pid
}

pub(super) fn caption(host: HWND) -> Option<String> {
    let mut buf = [0; 512];
    // SAFETY: GetWindowTextW 最多写入 buf 容量；可能截断的标题不能证明同曲。
    let len = unsafe { GetWindowTextW(host, &mut buf) } as usize;
    (0 < len && len < buf.len() - 1).then(|| String::from_utf16(&buf[..len]).ok())?
}

pub(super) fn alive(process: &OwnedHandle) -> bool {
    // SAFETY: 零等待原进程句柄；即使系统复用了 PID，旧句柄也不会重新变成运行中。
    unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) == WAIT_TIMEOUT }
}

pub(super) fn same_path(path: &[u16], expected: &[u16]) -> bool {
    // SAFETY: 按 Windows 不区分大小写的完整 UTF-16 路径比较，不能只匹配文件名。
    unsafe { CompareStringOrdinal(path, expected, true) == CSTR_EQUAL }
}

pub(super) fn process(
    pid: u32,
    app: &str,
    image: Option<&[u16]>,
) -> Option<(OwnedHandle, i64, HSTRING)> {
    let mut path = vec![0; 32768];
    let mut len = path.len() as u32;
    let mut created = FILETIME::default();
    // SAFETY: 只查询映像和创建时间，接管本次打开的句柄，保留到绑定失效或命令结束。
    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
        .ok()?;
        let process = OwnedHandle::from_raw_handle(handle.0);
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
        let path = &path[..len as usize];
        if let Some(expected) = image {
            if !same_path(path, expected) {
                return None;
            }
        } else {
            let name = path.rsplit(|&c| c == b'\\' as u16).next()?;
            if !String::from_utf16_lossy(name).eq_ignore_ascii_case(app) {
                return None;
            }
        }
        GetProcessTimes(
            handle,
            &mut created,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut FILETIME::default(),
        )
        .ok()?;
        let start = (i64::from(created.dwHighDateTime) << 32) | i64::from(created.dwLowDateTime);
        alive(&process).then(|| (process, start, HSTRING::from_wide(path)))
    }
}

pub(super) fn can_locate_bar(host: HWND) -> bool {
    // SAFETY: 最小化时没有可靠的坐标，按钮的无障碍动作仍可单独判断。
    unsafe {
        !IsIconic(host).as_bool()
            && IsWindowEnabled(host).as_bool()
            && !IsHungAppWindow(host).as_bool()
    }
}

pub(super) struct Dpi(DPI_AWARENESS_CONTEXT);

impl Dpi {
    pub(super) fn enter(host: HWND) -> Option<Self> {
        // SAFETY: 换算和发送鼠标消息都必须处于播放器的 DPI 上下文。
        let previous = unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(host)) };
        (!previous.0.is_null()).then(|| Self(previous))
    }
}

impl Drop for Dpi {
    fn drop(&mut self) {
        // SAFETY: 不跨线程，无论命中失败、曲目变化还是发送完成，都恢复原来的 DPI。
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

pub(super) fn prepare_click(
    pid: u32,
    (target, at): (HWND, LPARAM),
) -> Option<impl FnOnce() -> bool> {
    // SAFETY: 发送前逐次确认目标窗口仍属于同一进程。
    let send = move |msg, keys| {
        if !owns(target, pid) {
            return false;
        }
        unsafe { SendMessageTimeoutW(target, msg, keys, at, SMTO_ABORTIFHUNG, 500, None).0 != 0 }
    };
    if !send(WM_MOUSEMOVE, WPARAM(0)) {
        return None;
    }
    // 悬停可能引起弹层或隐藏，调用方复核后才能按下。即使按下超时也尝试原窗释放。
    Some(move || {
        let down = send(WM_LBUTTONDOWN, WPARAM(1));
        send(WM_LBUTTONUP, WPARAM(0)) && down
    })
}
