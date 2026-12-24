use super::{
    adapters::{Adapter, Enabled},
    intersection,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::*,
        System::Threading::*,
        UI::{
            Controls::{STATE_SYSTEM_INVISIBLE, STATE_SYSTEM_OFFSCREEN},
            WindowsAndMessaging::*,
        },
    },
    core::{Owned, PWSTR},
};

fn shell_class(class: &[u16]) -> bool {
    [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "MultitaskingViewFrame",
    ]
    .iter()
    .any(|name| class.iter().copied().eq(name.encode_utf16()))
}

fn executable(pid: u32) -> Option<String> {
    let mut path = [0; 32768];
    let mut len = path.len() as u32;
    // SAFETY: 只读映像路径，Owned 在返回时关闭进程句柄。
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    let exe = path[..len as usize].rsplit(|&c| c == b'\\' as u16).next()?;
    String::from_utf16(exe).ok()
}

fn caption(window: RECT, local: RECT) -> Option<RECT> {
    // DWM 给出相对于含边框窗口的整组按钮。零宽锚点也可能来自无关闭键窗体，交给 UIA 核实。
    let r = RECT {
        left: window.left.checked_add(local.left)?,
        top: window.top.checked_add(local.top)?,
        right: window.left.checked_add(local.right)?,
        bottom: window.top.checked_add(local.bottom)?,
    };
    (intersection(window, r) == Some(r)).then_some(r)
}

// 分层窗口可能只画了几个像素。逐像素透明或色键镂空时，外框不能证明整块区域都被挡住。
fn uniform_alpha(hwnd: HWND, style: WINDOW_EX_STYLE) -> Option<u8> {
    if !style.contains(WS_EX_LAYERED) {
        return Some(255);
    }
    let mut alpha = 0;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS::default();
    // SAFETY: 只读窗口属性，输出缓冲区在调用期间有效。逐像素合成的窗口可能没有全局属性。
    unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }.ok()?;
    (flags.contains(LWA_ALPHA) && (alpha == 0 || !flags.contains(LWA_COLORKEY))).then_some(alpha)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Source {
    pub hwnd: usize,
    pub pid: u32,
    pub window: RECT,
    pub caption: Option<RECT>,
    opaque: bool,
    candidate: Adapter,
}

impl Source {
    #[cfg(test)]
    pub fn fixture(hwnd: usize) -> Self {
        Self {
            hwnd,
            pid: 1,
            window: RECT {
                right: 800,
                bottom: 600,
                ..Default::default()
            },
            caption: None,
            opaque: true,
            candidate: Adapter::Windows,
        }
    }

    pub fn lookup(handle: usize) -> Option<Self> {
        let hwnd = HWND(handle as *mut _);
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..Default::default()
        };
        let mut pid = 0;
        let mut class = [0; 256];
        let mut cloaked = 0u32;
        let mut local = RECT::default();
        let (len, alpha);
        // SAFETY: USER32、DWM 只写入指定大小的栈缓冲区。无系统标题栏时仍保留窗口供后台识别。
        let caption = unsafe {
            if hwnd.is_invalid()
                || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0
                || pid == 0
                || pid == std::process::id()
                || GetWindowInfo(hwnd, &mut info).is_err()
                || !info.dwStyle.contains(WS_VISIBLE)
                || (info.dwStyle & (WS_MINIMIZE | WS_CHILD)).0 != 0
                || info.dwExStyle.contains(WS_EX_LAYERED | WS_EX_TRANSPARENT)
                || GetAncestor(hwnd, GA_ROOT) != hwnd
                || hwnd == GetDesktopWindow()
                || hwnd == GetShellWindow()
            {
                return None;
            }
            len = GetClassNameW(hwnd, &mut class) as usize;
            if len == 0 || shell_class(&class[..len]) {
                return None;
            }
            alpha = uniform_alpha(hwnd, info.dwExStyle);
            if alpha == Some(0) {
                return None;
            }
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .ok()?;
            if cloaked != 0 {
                return None;
            }
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_BUTTON_BOUNDS,
                (&raw mut local).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .ok()
        .and_then(|_| caption(info.rcWindow, local));
        Some(Self {
            hwnd: handle,
            pid,
            window: info.rcWindow,
            caption,
            opaque: alpha == Some(255),
            candidate: Adapter::candidate(&class[..len]),
        })
    }

    pub fn covers(&self, area: RECT) -> bool {
        self.opaque && intersection(self.window, area) == Some(area)
    }

    // 自绘窗口的 DWM 按钮矩形有时为空，UIA 还原后也可能缺少 TitleBar。后台向窗口查询系统按钮组。
    pub fn title_bar(self, controls: &mut super::watch::Controls) -> Result<Option<RECT>, ()> {
        let hwnd = HWND(self.hwnd as *mut _);
        let mut info = TITLEBARINFOEX {
            cbSize: size_of::<TITLEBARINFOEX>() as u32,
            ..Default::default()
        };
        // SAFETY: 目标是其他进程，USER32 对系统消息 WM_GETTITLEBARINFOEX 的缓冲区做跨进程封送。
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
            if !style.contains(WS_CAPTION | WS_SYSMENU) {
                return Ok(None);
            }
            if SendMessageTimeoutW(
                hwnd,
                WM_GETTITLEBARINFOEX,
                WPARAM(0),
                LPARAM((&raw mut info) as isize),
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
                30,
                None,
            )
            .0 == 0
            {
                // 超时不能当成进入全屏，否则会撤销标签订阅和仍有效的避让区域。
                return Err(());
            }
        }
        let visible =
            |i: usize| info.rgstate[i] & (STATE_SYSTEM_INVISIBLE.0 | STATE_SYSTEM_OFFSCREEN.0) == 0;
        let Some(bar) = intersection(info.rcTitleBar, self.window).filter(|_| visible(0)) else {
            return Ok(None);
        };
        // 0 是标题栏，1 是系统菜单，2 至 5 依次为最小化、最大化、帮助和关闭。
        for i in (2..=5).filter(|&i| visible(i)) {
            controls.caption = controls.with_caption(intersection(info.rgrect[i], self.window));
        }
        Ok(Some(bar))
    }

    pub fn needs_scan(self, enabled: Enabled) -> bool {
        self.caption.is_none() || self.candidate.scan_extras(enabled)
    }

    pub fn adapter(self, enabled: Enabled) -> Adapter {
        if self.candidate.scan_extras(enabled)
            && executable(self.pid).is_some_and(|exe| self.candidate.matches(&exe))
        {
            self.candidate
        } else {
            Adapter::Windows
        }
    }
}

#[test]
fn only_solid_windows_can_hide_the_entire_tab_row() {
    use windows::core::w;
    let mut top = Source::fixture(1);
    let button = RECT {
        left: 317,
        top: 9,
        right: 360,
        bottom: 51,
    };
    assert!(top.covers(button));
    // SAFETY: 隐藏窗口只用于验证 Windows 的分层属性；未设置全局透明度时不能推断为不透明。
    unsafe {
        let style = WS_EX_LAYERED | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(
            style,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        top.opaque = uniform_alpha(hwnd, style) == Some(255);
        assert!(!top.covers(button));
        for (flags, alpha, expected) in [
            (LWA_ALPHA, 255, Some(255)),
            (LWA_ALPHA, 128, Some(128)),
            (LWA_ALPHA | LWA_COLORKEY, 255, None),
            (LWA_ALPHA | LWA_COLORKEY, 0, Some(0)),
        ] {
            SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, flags).unwrap();
            assert_eq!(uniform_alpha(hwnd, style), expected);
        }
        DestroyWindow(hwnd).unwrap();
    }
}

#[test]
fn maximized_window_keeps_the_entire_dwm_group_and_taller_browser_buttons() {
    let rect = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    let window = rect(-11, -11, 3851, 2171);
    let group = caption(window, rect(3630, 0, 3850, 44));
    assert_eq!(group, Some(rect(3619, -11, 3839, 33)));
    let buttons = super::watch::Controls {
        caption: Some(rect(3635, 0, 3840, 60)),
        ..Default::default()
    };
    assert_eq!(buttons.with_caption(group), Some(rect(3619, -11, 3840, 60)));
    assert_eq!(caption(window, rect(3850, 0, 3850, 44)), None);
}
