use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
                TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_NamePropertyId,
                UIA_TextControlTypeId,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                FindWindowExW, GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, GetWindowRect,
                GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, WS_CAPTION,
                WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{Owned, PWSTR, Result, w},
};

fn is_popup(hwnd: HWND) -> bool {
    // 先排除主窗和隐藏预加载窗，再查进程。只对飞书候选窗请求 UIA。
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & (WS_POPUP.0 | WS_CAPTION.0) != WS_POPUP.0
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
            || !IsWindowVisible(hwnd).as_bool()
            || GetWindowTextLengthW(hwnd) != 0
        {
            return false;
        }
        let mut rect = RECT::default();
        let dpi = GetDpiForWindow(hwnd) as i64;
        if dpi == 0 || GetWindowRect(hwnd, &mut rect).is_err() {
            return false;
        }
        // 飞书常见弹窗约 360×80 逻辑像素；不同屏幕缩放下按窗口自身 DPI 换算。
        let width = (rect.right - rect.left) as i64 * 96 / dpi;
        let height = (rect.bottom - rect.top) as i64 * 96 / dpi;
        if !(200..=600).contains(&width) || !(50..=300).contains(&height) {
            return false;
        }
        // 排除聊天区内的悬浮卡片和菜单。用所在屏幕的工作区，兼容副屏与侧边任务栏。
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
        .as_bool()
        {
            return false;
        }
        let margin = rect
            .left
            .abs_diff(monitor.rcWork.left)
            .min(rect.right.abs_diff(monitor.rcWork.right));
        if i64::from(margin) * 96 > 64 * dpi {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let process = Owned::new(handle);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
            && String::from_utf16_lossy(&buf[..len as usize])
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("Feishu.exe"))
    }
}

struct Reader {
    uia: IUIAutomation2,
    text: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
}

impl Reader {
    fn new() -> Result<Self> {
        // 工作线程已初始化 MTA。限制失去响应的窗口阻塞卸载的时间。
        unsafe {
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            uia.SetConnectionTimeout(350)?;
            uia.SetTransactionTimeout(350)?;
            let text = uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_TextControlTypeId.0),
            )?;
            let cache = uia.CreateCacheRequest()?;
            cache.AddProperty(UIA_NamePropertyId)?;
            Ok(Self { uia, text, cache })
        }
    }

    fn read(&self, hwnd: HWND) -> Result<String> {
        // 移植 FlaUI UIA3 的 FromHandle、FindAll 缓存分支及数组遍历，见随包 NOTICE。
        // 一次跨进程查询取出所有文本，按控件顺序排列。NUL 分隔各段，不把换行当字段。
        unsafe {
            let root = self.uia.ElementFromHandle(hwnd)?;
            let nodes = root.FindAllBuildCache(TreeScope_Descendants, &self.text, &self.cache)?;
            let mut lines = Vec::new();
            for i in 0..nodes.Length()?.min(8) {
                let name = nodes.GetElement(i)?.CachedName()?.to_string();
                let line = name.trim();
                if !line.is_empty() {
                    lines.push(
                        line.chars()
                            .filter(|&c| c != '\0')
                            .take(512)
                            .collect::<String>(),
                    );
                }
            }
            Ok(lines.join("\0"))
        }
    }
}

#[derive(Default)]
struct Popup {
    last: Option<String>,
    attempts: u8,
}

impl Popup {
    fn observe(&mut self, text: String) -> Option<&str> {
        // Chromium 先显示空窗再挂载文本；连续读不到完整内容才降级，不能把单段正文当标题。
        if !text.contains('\0') && (self.last.is_some() || self.attempts < 3) {
            self.attempts = self.attempts.saturating_add(1);
            return None;
        }
        if self.last.as_ref() == Some(&text) {
            return None;
        }
        self.last = Some(text);
        self.last.as_deref()
    }
}

fn monitor(stop: Receiver<()>, mut notify: impl FnMut(&str)) -> Result<()> {
    let reader = Reader::new()?;
    let mut previous = HashMap::<_, Popup>::new();
    loop {
        let mut current = HashMap::new();
        let mut after = None;
        // 仅在小窗可见时采样 UIA。窗口消失即丢弃指纹，下次相同内容也应提醒。
        while let Ok(hwnd) = unsafe { FindWindowExW(None, after, w!("Chrome_WidgetWin_1"), None) } {
            after = Some(hwnd);
            if stop.try_recv() != Err(std::sync::mpsc::TryRecvError::Empty) {
                return Ok(());
            }
            if !is_popup(hwnd) {
                continue;
            }
            let mut popup = previous.remove(&hwnd.0).unwrap_or_default();
            if let Some(message) = popup.observe(reader.read(hwnd).unwrap_or_default()) {
                notify(message);
            }
            current.insert(hwnd.0, popup);
        }
        previous = current;
        let delay = if previous.is_empty() { 500 } else { 200 };
        if stop.recv_timeout(Duration::from_millis(delay)) != Err(RecvTimeoutError::Timeout) {
            return Ok(());
        }
    }
}

pub fn run(stop: Receiver<()>, notify: impl FnMut(&str)) -> Result<()> {
    // 仅修改独立工作线程的 DPI 上下文；释放全部 UIA 对象后再退出 COM。
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = monitor(stop, notify);
        CoUninitialize();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn uia_reads_text_in_order_and_filter_rejects_offscreen_windows() {
        let (tx, rx) = std::sync::mpsc::channel();
        // 用屏幕外的无焦点测试窗验证真实 UIA 查询，不依赖用户的飞书或聊天内容。
        let ui = std::thread::spawn(move || unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!(""),
                WS_VISIBLE | WS_POPUP,
                -16000,
                -16000,
                360,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            for (y, text) in [(0, w!("项目组")), (30, w!("小林：你好"))] {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    text,
                    WS_VISIBLE | WS_CHILD,
                    0,
                    y,
                    300,
                    25,
                    Some(hwnd),
                    None,
                    None,
                    None,
                )
                .unwrap();
            }
            tx.send(hwnd.0 as usize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 && msg.message != WM_CLOSE {
                DispatchMessageW(&msg);
            }
            DestroyWindow(hwnd).unwrap();
        });
        let hwnd = HWND(rx.recv().unwrap() as _);
        let accepted = is_popup(hwnd);
        let text = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let text = Reader::new().and_then(|r| r.read(hwnd));
            CoUninitialize();
            PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default()).unwrap();
            text
        };
        ui.join().unwrap();
        assert!(!accepted);
        assert_eq!(text.unwrap(), "项目组\0小林：你好");
    }

    #[test]
    fn waits_for_content_and_distinguishes_reused_windows() {
        let mut popup = Popup::default();
        for partial in ["", "小林", ""] {
            assert_eq!(popup.observe(partial.into()), None);
        }
        let first = "小林\0你好";
        assert_eq!(popup.observe(first.into()), Some(first));
        assert_eq!(popup.observe(String::new()), None);
        assert_eq!(popup.observe(first.into()), None);
        assert_eq!(popup.observe("小林\0再见".into()), Some("小林\0再见"));
        let mut hidden = Popup::default();
        assert_eq!(
            (0..8)
                .filter(|_| hidden.observe(String::new()).is_some())
                .count(),
            1
        );
    }
}
