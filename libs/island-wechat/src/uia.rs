//! 微信 4.x（Weixin.exe / Qt mmui）纯 UIA 窗口发现、批量会话采样与无焦点直达。

use crate::{
    avatar::{AvatarCache, AvatarRow},
    detector::{Batch, SessionDetector},
    gate::Gate,
    parser::{ParsedSession, is_non_chat, parse_session, session_key_from_element},
};
use std::{
    collections::HashMap,
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::ScreenToClient,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            SystemInformation::GetLocalTime,
            Threading::{
                AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
            Variant::{VARIANT, VT_BOOL},
        },
        UI::{
            Accessibility::{
                AccessibleObjectFromWindow, CUIAutomation8, IAccessible, IUIAutomation2,
                IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement,
                IUIAutomationElementArray, IUIAutomationScrollItemPattern,
                IUIAutomationSelectionItemPattern, TreeScope, TreeScope_Children,
                TreeScope_Descendants, TreeScope_Element, UIA_AutomationIdPropertyId,
                UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId,
                UIA_ControlTypePropertyId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
                UIA_NamePropertyId, UIA_ScrollItemPatternId, UIA_SelectionItemIsSelectedPropertyId,
                UIA_SelectionItemPatternId,
            },
            Shell::{NIN_SELECT, ShellExecuteW},
            WindowsAndMessaging::{
                BringWindowToTop, EnumWindows, FindWindowExW, GetClassNameW, GetClientRect,
                GetForegroundWindow, GetWindowPlacement, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, OBJID_CLIENT,
                PostMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_RESTORE, SW_SHOWNORMAL,
                SendMessageTimeoutW, SetForegroundWindow, ShowWindowAsync, WINDOWPLACEMENT, WM_APP,
                WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL,
            },
        },
    },
    core::{BOOL, BSTR, Interface, Owned, PWSTR, Result, Type, w},
};

const WINDOW_SEARCH_COOLDOWN: Duration = Duration::from_secs(2);
const WEIXIN_EXE: &str = "weixin.exe";

pub struct Apartment;

impl Apartment {
    pub fn new() -> Result<Self> {
        // SAFETY: 仅在模块新建且不拥有窗口的工作线程上进入 MTA。
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: 同一线程成功初始化过一次，所有 UIA 引用均在此前释放。
        unsafe { CoUninitialize() }
    }
}

pub struct UiaContext {
    pub uia: IUIAutomation2,
    row_cache: IUIAutomationCacheRequest,
    page_cond: IUIAutomationCondition,
    list_or_item: IUIAutomationCondition,
}

impl UiaContext {
    pub fn new() -> Result<Self> {
        // SAFETY: 本线程已初始化 COM MTA。限制单次跨进程超时，防止目标窗口无响应拖住卸载。
        unsafe {
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            // 微信收到消息刷新 Qt 控件时短暂繁忙；放宽到 1.5 秒避免瞬时超时把真实会话误判为空而落到兜底消息。
            uia.SetConnectionTimeout(1500)?;
            uia.SetTransactionTimeout(1500)?;

            let row_cache = uia.CreateCacheRequest()?;
            row_cache.AddProperty(UIA_NamePropertyId)?;
            row_cache.AddProperty(UIA_AutomationIdPropertyId)?;
            row_cache.AddProperty(UIA_ClassNamePropertyId)?;
            row_cache.AddProperty(UIA_ControlTypePropertyId)?;
            row_cache.AddProperty(UIA_SelectionItemIsSelectedPropertyId)?;
            row_cache.AddProperty(UIA_BoundingRectanglePropertyId)?;

            let list_cond = uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ListControlTypeId.0),
            )?;
            let item_cond = uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ListItemControlTypeId.0),
            )?;
            let list_or_item = uia.CreateOrCondition(&list_cond, &item_cond)?;
            // 微信 4.2.1 在主窗口内展示「发现」。优先在页面容器处停下，旧版则在 sns_list 停下。
            let discover = uia.CreatePropertyCondition(
                UIA_ClassNamePropertyId,
                &VARIANT::from("mmui::DiscoverPage"),
            )?;
            let chats = uia.CreatePropertyCondition(
                UIA_AutomationIdPropertyId,
                &VARIANT::from("session_list"),
            )?;
            let moments = uia
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from("sns_list"))?;
            let named = uia.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("会话"))?;
            let pages = uia.CreateOrCondition(&chats, &moments)?;
            let lists =
                uia.CreateAndCondition(&list_cond, &uia.CreateOrCondition(&pages, &named)?)?;
            let page_cond = uia.CreateOrCondition(&discover, &lists)?;

            Ok(Self {
                uia,
                row_cache,
                page_cond,
                list_or_item,
            })
        }
    }
}

#[derive(Clone, Copy)]
pub enum TargetFilter {
    Weixin,
    #[cfg(test)]
    Window(HWND),
}

pub struct Monitor {
    filter: TargetFilter,
    detector: SessionDetector,
    avatars: AvatarCache,
    main_window: Option<HWND>,
    main_pid: u32,
    session_list: Option<IUIAutomationElement>,
    last_search: Option<Instant>,
    gate: Gate,
    stop: Option<Arc<AtomicBool>>,
}

impl Monitor {
    pub fn new(filter: TargetFilter) -> Self {
        Self {
            filter,
            detector: SessionDetector::new(),
            avatars: AvatarCache::default(),
            main_window: None,
            main_pid: 0,
            session_list: None,
            last_search: None,
            gate: Gate::default(),
            stop: None,
        }
    }

    pub fn set_stop(&mut self, stop: Arc<AtomicBool>) {
        self.gate.set_stop(stop.clone());
        self.stop = Some(stop);
    }

    pub fn attached_pid(&self) -> u32 {
        self.main_pid
    }

    pub fn is_attached(&self) -> bool {
        self.main_window.is_some()
    }

    pub fn poll(
        &mut self,
        ctx: &UiaContext,
        now: Instant,
        flash_pid: Option<u32>,
    ) -> (Batch, bool) {
        // 允许附着关闭到系统托盘的主窗口，以便提前挂载进程级 SHOW/NAMECHANGE 钩子并保持会话检测。
        let Some(hwnd) = self.ensure_main_window(ctx, now, None) else {
            return (Batch::default(), false);
        };
        let rect_before = current_window_rect(hwnd);
        let Some((list, sessions, rects)) = self.read_sessions(ctx, hwnd) else {
            return (Batch::default(), false);
        };
        let rect_after = current_window_rect(hwnd);

        let is_foreground = self.is_target_foreground(hwnd);
        let mut batch = self.detector.update(
            &sessions,
            now,
            local_clock_minutes(),
            is_foreground,
            flash_pid == Some(self.main_pid),
        );

        let mut need_retry = false;
        let window_drawable =
            unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
        if window_drawable
            && let Some(win_rect) = rect_after
            && rect_before == Some(win_rect)
        {
            let urgent = batch
                .added
                .iter()
                .chain(batch.updated.iter())
                .any(|item| self.avatars.get(&item.id).is_none());
            let rows: Vec<AvatarRow<'_>> = sessions
                .iter()
                .zip(rects.iter())
                .map(|(s, &rect)| AvatarRow {
                    key: &s.key,
                    rect,
                    // 免打扰或刚触发未读的红点行可能无数字计数，不能误标为 clean 固化红点角标。
                    clean: s.unread_count() == 0 && !s.mention && !self.detector.is_active(&s.key),
                })
                .collect();
            if self.avatars.has_candidates(&rows, now, urgent) {
                let list_rect = unsafe { list.CurrentBoundingRectangle() }.unwrap_or_default();
                need_retry = self
                    .avatars
                    .refresh_from_window(hwnd, win_rect, list_rect, &rows, now);
            }
        }

        for item in batch.added.iter_mut().chain(batch.updated.iter_mut()) {
            item.avatar = self.avatars.get(&item.id);
            // UIA 和头像缓存使用原始会话键；对外的提醒、更新与撤回须区分不同微信进程。
            item.id = format!("session:{}:{}", self.main_pid, item.id);
        }
        for id in &mut batch.removed {
            *id = format!("session:{}:{id}", self.main_pid);
        }
        (batch, need_retry)
    }

    pub fn activate(&mut self, ctx: &UiaContext, pid: u32, session_key: &str) -> bool {
        // 闪烁可能来自另一实例。临时查找它的主窗，不能切走当前监听或复用另一账号的列表。
        let mut other;
        let target = if self.main_pid == pid {
            self
        } else {
            other = Self::new(self.filter);
            other.stop.clone_from(&self.stop);
            &mut other
        };
        let Some(hwnd) = target.ensure_main_window(ctx, Instant::now(), Some(pid)) else {
            // 部分版本收起到托盘时会销毁主窗口，只能由该实例的托盘回调重建。
            return target.main_window.is_none() && !target.cancelled() && restore_from_tray(pid);
        };
        target.activate_window(ctx, hwnd, session_key)
    }

    fn activate_window(&mut self, ctx: &UiaContext, hwnd: HWND, session_key: &str) -> bool {
        if self.cancelled() {
            return false;
        }
        if !session_key.is_empty()
            && let Some(chat_hwnd) = self.find_open_standalone_session(ctx, hwnd, session_key)
        {
            // 目标会话已作为独立小窗存在时，仅置前该独立聊天窗，不再同时唤醒主窗口。
            if !self.wake_window(chat_hwnd) {
                return false;
            }
            self.detector.clear_active(session_key);
            return true;
        }
        let was_restored = unsafe { !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() };
        // 可见窗口也可能被其他实例遮挡，仍需明确置前。
        if !self.wake_window(hwnd) {
            return false;
        }
        if !session_key.is_empty() {
            let _ = self.try_select_visible_session(ctx, hwnd, session_key, was_restored);
            self.detector.clear_active(session_key);
        }
        true
    }

    fn cancelled(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|s| s.load(Ordering::Relaxed))
    }

    fn wake_window(&self, hwnd: HWND) -> bool {
        if self.cancelled()
            || window_pid(hwnd) != self.main_pid
            || unsafe { IsHungAppWindow(hwnd).as_bool() }
        {
            return false;
        }
        // 托盘隐藏的 Qt 窗口直接 ShowWindow 会白屏；最小化则可异步还原，最大化不改尺寸。
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                if !restore_from_tray(self.main_pid) {
                    return false;
                }
            } else if IsIconic(hwnd).as_bool() && !ShowWindowAsync(hwnd, SW_RESTORE).as_bool() {
                return false;
            }
            let deadline = Instant::now() + Duration::from_millis(1500);
            while !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                if self.cancelled()
                    || window_pid(hwnd) != self.main_pid
                    || Instant::now() >= deadline
                {
                    return false;
                }
                sleep(Duration::from_millis(40));
            }
            if self.cancelled() || window_pid(hwnd) != self.main_pid {
                return false;
            }
            let previous = GetForegroundWindow();
            if previous == hwnd {
                return true;
            }
            let _ = SetForegroundWindow(hwnd);
            // 跨线程激活是异步的。等微信处理过本次请求，再判断是否需要重试。
            if GetForegroundWindow() != hwnd && !window_responds(hwnd) {
                return false;
            }
            // 检查原前台响应期间也可能完成异步激活。只有原前台仍在且可响应时才补试。
            let activation =
                check_activation(hwnd, previous, || GetForegroundWindow(), window_responds);
            if self.cancelled() || window_pid(hwnd) != self.main_pid {
                return false;
            }
            match activation {
                Activation::Reached => return true,
                Activation::Stop => return false,
                Activation::Retry => {}
            }
            let worker = GetCurrentThreadId();
            let foreground = GetWindowThreadProcessId(previous, None);
            if foreground == 0
                || foreground == worker
                || !AttachThreadInput(worker, foreground, true).as_bool()
            {
                return false;
            }
            // 只在提升窗口层级期间共享前台输入队列，等待确认和 UIA 操作前必须解绑。
            if GetForegroundWindow() == previous {
                let _ = BringWindowToTop(hwnd);
            }
            let _ = AttachThreadInput(worker, foreground, false);
            GetForegroundWindow() == hwnd
                || (window_responds(hwnd) && GetForegroundWindow() == hwnd)
        }
    }

    fn reset_window(&mut self) {
        self.main_window = None;
        self.main_pid = 0;
        self.session_list = None;
        self.detector = SessionDetector::new();
        self.avatars = AvatarCache::default();
    }

    fn session_pair(
        &mut self,
        ctx: &UiaContext,
        hwnd: HWND,
        strict: bool,
    ) -> Option<(IUIAutomationElement, Vec<IUIAutomationElement>)> {
        if let Some(list) = &self.session_list
            && let Some(items) = fetch_cached_items(ctx, list, strict)
        {
            return Some((list.clone(), items));
        }
        self.session_list = None;
        // SAFETY: 本线程为 MTA，跨进程调用受 UIA 连接与事务超时保护。
        let root = unsafe { ctx.uia.ElementFromHandle(hwnd) }.ok()?;
        let list = find_session_list(ctx, &root)?;
        let items = fetch_cached_items(ctx, &list, strict)?;
        self.session_list = Some(list.clone());
        Some((list, items))
    }

    fn is_target_foreground(&self, main_hwnd: HWND) -> bool {
        // SAFETY: 仅比较前台窗口句柄或缓存的微信进程号，不发起 OpenProcess 系统调用。
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() {
            return false;
        }
        if fg == main_hwnd {
            return true;
        }
        match self.filter {
            TargetFilter::Weixin => window_pid(fg) == self.main_pid,
            #[cfg(test)]
            TargetFilter::Window(target) => fg == target,
        }
    }

    fn ensure_main_window(
        &mut self,
        ctx: &UiaContext,
        now: Instant,
        target_pid: Option<u32>,
    ) -> Option<HWND> {
        if let Some(hwnd) = self.main_window {
            // HWND 销毁后可能被其他进程复用，不能仅检查 IsWindow。
            if window_pid(hwnd) == self.main_pid {
                // 切页可能复用窗口；采样和点击直达都不能访问已挂起的窗口或朋友圈。
                if unsafe { IsHungAppWindow(hwnd).as_bool() } || is_moments_window(hwnd) {
                    self.session_list = None;
                    return None;
                }
                return Some(hwnd);
            }
            self.reset_window();
        }

        if target_pid.is_none()
            && self
                .last_search
                .is_some_and(|t| now.saturating_duration_since(t) < WINDOW_SEARCH_COOLDOWN)
        {
            return None;
        }
        self.last_search = Some(now);

        match self.filter {
            #[cfg(test)]
            TargetFilter::Window(hwnd) => {
                let pid = window_pid(hwnd);
                if pid != 0 && target_pid.is_none_or(|wanted| wanted == pid) {
                    self.main_window = Some(hwnd);
                    self.main_pid = pid;
                    return Some(hwnd);
                }
                None
            }
            TargetFilter::Weixin => {
                let (hwnd, pid, list) = discover_weixin_main_window(ctx, target_pid)?;
                self.main_window = Some(hwnd);
                self.main_pid = pid;
                self.session_list = list;
                Some(hwnd)
            }
        }
    }

    fn read_sessions(
        &mut self,
        ctx: &UiaContext,
        hwnd: HWND,
    ) -> Option<(IUIAutomationElement, Vec<ParsedSession>, Vec<RECT>)> {
        let strict = matches!(self.filter, TargetFilter::Weixin);
        let (list, items) = self.session_pair(ctx, hwnd, strict).or_else(|| {
            if tree_open(ctx, hwnd) || !self.gate.open(self.main_pid, &|| tree_open(ctx, hwnd)) {
                return None;
            }
            self.session_pair(ctx, hwnd, strict)
        })?;
        let (sessions, rects) = parse_cached_items(&items);
        Some((list, sessions, rects))
    }

    fn find_open_standalone_session(
        &mut self,
        ctx: &UiaContext,
        hwnd: HWND,
        target_key: &str,
    ) -> Option<HWND> {
        let qt_only = matches!(self.filter, TargetFilter::Weixin);
        if let Some(existing) = find_peer_window_by_title(self.main_pid, hwnd, target_key, qt_only)
        {
            return Some(existing);
        }
        let strict = matches!(self.filter, TargetFilter::Weixin);
        let (_, items) = self.session_pair(ctx, hwnd, strict)?;
        for item in items {
            let name = bstr(unsafe { item.CachedName() });
            let auto_id = bstr(unsafe { item.CachedAutomationId() });
            let auto_opt = (!auto_id.is_empty()).then_some(auto_id.as_str());
            if session_key_from_element(&name, auto_opt).as_deref() != Some(target_key) {
                continue;
            }
            if let Some(parsed) = parse_session(&name, 0, auto_opt)
                && !parsed.title.is_empty()
                && parsed.title != target_key
            {
                return find_peer_window_by_title(self.main_pid, hwnd, &parsed.title, qt_only);
            }
            break;
        }
        None
    }

    fn try_select_visible_session(
        &mut self,
        ctx: &UiaContext,
        hwnd: HWND,
        target_key: &str,
        wait_for_restore: bool,
    ) -> bool {
        let strict = matches!(self.filter, TargetFilter::Weixin);
        let deadline = Instant::now()
            + if wait_for_restore {
                Duration::from_millis(2000)
            } else {
                Duration::ZERO
            };
        loop {
            // 恢复后等列表绘制期间若已切走，不在后台点开会话并误标已读。
            if self.cancelled()
                || window_pid(hwnd) != self.main_pid
                || unsafe { GetForegroundWindow() != hwnd }
            {
                return false;
            }
            // SAFETY: 只查询目标窗口的可见与最小化状态；最小化窗口收不到行点击。
            let drawable = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
            if drawable && let Some((list, items)) = self.session_pair(ctx, hwnd, strict) {
                let list_rect = unsafe { list.CurrentBoundingRectangle() }.unwrap_or_default();
                for item in items {
                    let name = bstr(unsafe { item.CachedName() });
                    let auto_id = bstr(unsafe { item.CachedAutomationId() });
                    let Some(key) = session_key_from_element(
                        &name,
                        (!auto_id.is_empty()).then_some(auto_id.as_str()),
                    ) else {
                        continue;
                    };
                    if key != target_key {
                        continue;
                    }
                    // 微信 4.x 不响应 SelectionItem 模式，直接向目标行中心投递异步点击消息；合成控件测试保留模式路径。
                    if !strict && select_element_via_pattern(&item) {
                        return true;
                    }
                    let item_rect = unsafe { item.CachedBoundingRectangle() }.unwrap_or_default();
                    if window_pid(hwnd) == self.main_pid
                        && click_session_cell_client(hwnd, list_rect, item_rect)
                    {
                        return true;
                    }
                    break;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(60));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Activation {
    Reached,
    Retry,
    Stop,
}

fn check_activation(
    target: HWND,
    previous: HWND,
    mut foreground: impl FnMut() -> HWND,
    responds: impl FnOnce(HWND) -> bool,
) -> Activation {
    let mut current = foreground();
    if current == previous && !previous.is_invalid() {
        let responsive = responds(previous);
        current = foreground();
        if responsive && current == previous {
            return Activation::Retry;
        }
    }
    if current == target {
        Activation::Reached
    } else {
        // 前台已切到第三个窗口或无法确认，不能抢回输入焦点。
        Activation::Stop
    }
}

fn window_responds(hwnd: HWND) -> bool {
    // 用有时限的空消息确认窗口能处理输入，避免与无响应的线程共享输入队列。
    let flags = SMTO_ABORTIFHUNG | SMTO_BLOCK;
    unsafe { SendMessageTimeoutW(hwnd, WM_NULL, WPARAM(0), LPARAM(0), flags, 100, None).0 != 0 }
}

pub(crate) fn window_pid(hwnd: HWND) -> u32 {
    if hwnd.is_invalid() {
        return 0;
    }
    let mut pid = 0;
    // SAFETY: 无效或已销毁的窗口返回 0。
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// 无来源且尚未附着时，允许用户手动启动默认微信。
pub fn open_weixin_uri() -> bool {
    // SAFETY: 固定常量地址与操作名均为 NUL 结尾的静态宽字符串。
    let result =
        unsafe { ShellExecuteW(None, w!("open"), w!("weixin://"), None, None, SW_SHOWNORMAL) };
    result.0 as isize > 32
}

fn select_element_via_pattern(element: &IUIAutomationElement) -> bool {
    // SAFETY: 所有 Pattern 调用均在绑定了跨进程超时的 MTA 内执行，不调用「双击」DefaultAction 以免弹出第二个独立窗。
    unsafe {
        if let Ok(scroll) =
            element.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
        {
            let _ = scroll.ScrollIntoView();
        }
        if let Ok(sel) = element
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        {
            if sel.CurrentIsSelected().is_ok_and(|v| v.as_bool()) {
                return true;
            }
            if sel.Select().is_ok() && sel.CurrentIsSelected().is_ok_and(|v| v.as_bool()) {
                return true;
            }
        }
    }
    false
}

fn click_session_cell_client(hwnd: HWND, list_rect: RECT, item_rect: RECT) -> bool {
    // 将点击严格钳制在 session_list 与目标行交集中心，不动系统物理鼠标光标，也不触发任何列表外的控件。
    let left = item_rect.left.max(list_rect.left);
    let right = item_rect.right.min(list_rect.right);
    let top = item_rect.top.max(list_rect.top);
    let bottom = item_rect.bottom.min(list_rect.bottom);
    if right - left < 8 || bottom - top < 8 {
        return false;
    }
    let mut pt = POINT {
        x: left + (right - left) / 2,
        y: top + (bottom - top) / 2,
    };
    // SAFETY: 工作线程已启用 Per-Monitor-V2 DPI 感知，与 UIA 物理屏幕坐标一致；
    // 以 PostMessage 异步投递客户区点击消息，不像 SendMessage 那样阻塞自身或目标窗口。
    unsafe {
        if GetForegroundWindow() != hwnd
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
        {
            return false;
        }
        if !ScreenToClient(hwnd, &mut pt).as_bool() {
            return false;
        }
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err()
            || pt.x < 0
            || pt.y < 0
            || pt.x >= client.right
            || pt.y >= client.bottom
        {
            return false;
        }
        let (Ok(x), Ok(y)) = (u16::try_from(pt.x), u16::try_from(pt.y)) else {
            return false;
        };
        let lparam = LPARAM(((usize::from(y) << 16) | usize::from(x)) as isize);
        let post =
            |msg: u32, wparam: usize| PostMessageW(Some(hwnd), msg, WPARAM(wparam), lparam).is_ok();
        post(WM_MOUSEMOVE, 0) && post(WM_LBUTTONDOWN, 1) && post(WM_LBUTTONUP, 0)
    }
}

fn restore_from_tray(pid: u32) -> bool {
    // 微信 4.2.1.57 自定义了托盘回调，给它发原生 Qt 消息会投递成功但被忽略。
    // shortcut: 仅支持这两种托盘消息窗，客户端更换回调时需重新核对。
    for (title, callback) in [
        (w!("WxTrayIconMessageWindow"), WM_APP + 901),
        (w!("QTrayIconMessageWindow"), WM_APP + 101),
    ] {
        let mut last = None;
        while let Ok(tray) = unsafe { FindWindowExW(None, last, None, title) } {
            last = Some(tray);
            if window_pid(tray) != pid || unsafe { IsWindowVisible(tray).as_bool() } {
                continue;
            }
            // Qt 收到双击后会忽略紧随的 NIN_SELECT，补上它以免吞掉用户下次单击。
            let post = |event: u32| unsafe {
                PostMessageW(Some(tray), callback, WPARAM(0), LPARAM(event as isize)).is_ok()
            };
            return post(WM_LBUTTONDBLCLK) && post(NIN_SELECT);
        }
    }
    false
}

fn list_peer_windows(pid: u32, main_hwnd: HWND, qt_only: bool) -> Vec<HWND> {
    if pid == 0 {
        return Vec::new();
    }
    struct PeerScan {
        pid: u32,
        main_hwnd: HWND,
        qt_only: bool,
        windows: Vec<HWND>,
    }

    unsafe extern "system" fn enum_peer(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam 指向当前栈帧上的 PeerScan，仅收集同进程非主窗的可见或最小化顶层窗口。
        let scan = unsafe { &mut *(lparam.0 as *mut PeerScan) };
        if hwnd == scan.main_hwnd {
            return BOOL(1);
        }
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
        }
        if scan.qt_only && !window_looks_like_qt_or_mmui(hwnd) {
            return BOOL(1);
        }
        if window_pid(hwnd) == scan.pid && !is_window_cloaked(hwnd) {
            scan.windows.push(hwnd);
        }
        BOOL(1)
    }

    let mut scan = PeerScan {
        pid,
        main_hwnd,
        qt_only,
        windows: Vec::new(),
    };
    let _ = unsafe { EnumWindows(Some(enum_peer), LPARAM((&raw mut scan) as isize)) };
    scan.windows
}

fn find_peer_window_by_title(
    pid: u32,
    main_hwnd: HWND,
    expected_title: &str,
    qt_only: bool,
) -> Option<HWND> {
    if is_moments_title(expected_title) {
        return None;
    }
    list_peer_windows(pid, main_hwnd, qt_only)
        .into_iter()
        .find(|&h| window_title(h) == expected_title)
}

fn is_moments_title(title: &str) -> bool {
    title.contains("朋友圈") || title.eq_ignore_ascii_case("Moments")
}

pub(crate) fn is_moments_window(hwnd: HWND) -> bool {
    is_moments_title(&window_title(hwnd))
}

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: 读取窗口标题至固定栈缓冲区。
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn tree_open(ctx: &UiaContext, hwnd: HWND) -> bool {
    // SAFETY: 只读取顶层窗口控件的类名，受 UIA 超时保护。
    unsafe {
        let Ok(root) = ctx.uia.ElementFromHandle(hwnd) else {
            return false;
        };
        bstr(root.CurrentClassName()).starts_with("mmui::")
    }
}

fn poke_qt_accessibility(hwnd: HWND) {
    let mut obj: *mut c_void = ptr::null_mut();
    // SAFETY: 标准 MSAA OBJID_CLIENT 查询，用于触发 Qt 无障碍桥暴露 mmui 控件树，立即释放接口。
    unsafe {
        if !IsHungAppWindow(hwnd).as_bool()
            && AccessibleObjectFromWindow(hwnd, OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut obj)
                .is_ok()
            && !obj.is_null()
        {
            let _ = IAccessible::from_abi(obj);
        }
    }
}

fn fetch_cached_items(
    ctx: &UiaContext,
    list: &IUIAutomationElement,
    strict: bool,
) -> Option<Vec<IUIAutomationElement>> {
    // 切页可能复用控件，每次同批核对列表和直接子项。即使列表曾是会话，也不能放行整页未知行。
    unsafe {
        let array = list
            .FindAllBuildCache(
                TreeScope(TreeScope_Element.0 | TreeScope_Children.0),
                &ctx.list_or_item,
                &ctx.row_cache,
            )
            .ok()?;
        let mut items = collect_elements(&array)?;
        let header = items.first()?;
        if !is_session_list(header) {
            return None;
        }
        items.retain(|item| {
            item.CachedControlType().ok() == Some(UIA_ListItemControlTypeId)
                && (!strict
                    || chat_session_cell(
                        &bstr(item.CachedClassName()),
                        &bstr(item.CachedAutomationId()),
                    ))
        });
        (!items.is_empty()).then_some(items)
    }
}

fn collect_elements(array: &IUIAutomationElementArray) -> Option<Vec<IUIAutomationElement>> {
    // SAFETY: 先读取数组长度并限制上限，再逐项复制同一 MTA 内的元素引用。
    unsafe {
        let len = array.Length().ok()?.clamp(0, 200);
        let mut out = Vec::with_capacity(len as usize);
        for i in 0..len {
            if let Ok(el) = array.GetElement(i) {
                out.push(el);
            }
        }
        Some(out)
    }
}

fn chat_session_cell(class: &str, auto_id: &str) -> bool {
    class == "mmui::ChatSessionCell" || (class.is_empty() && auto_id.starts_with("session_item_"))
}

fn is_session_list(list: &IUIAutomationElement) -> bool {
    // 微信 4.2.1 主列表和折叠页共用 session_list；没有 ID 的旧控件只按「会话」识别。
    unsafe {
        let id = bstr(list.CachedAutomationId());
        let name = bstr(list.CachedName());
        list.CachedControlType().ok() == Some(UIA_ListControlTypeId)
            && ((id == "session_list" && !is_non_chat(name.trim()))
                || (id.is_empty() && name == "会话"))
    }
}

fn find_session_list(
    ctx: &UiaContext,
    root: &IUIAutomationElement,
) -> Option<IUIAutomationElement> {
    // 只取首个匹配节点自身，发现页及朋友圈列表都不请求子项。
    let list =
        unsafe { root.FindFirstBuildCache(TreeScope_Descendants, &ctx.page_cond, &ctx.row_cache) }
            .ok()?;
    is_session_list(&list).then_some(list)
}

fn parse_cached_items(items: &[IUIAutomationElement]) -> (Vec<ParsedSession>, Vec<RECT>) {
    let mut sessions = Vec::with_capacity(items.len());
    let mut rects = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let name = bstr(unsafe { item.CachedName() });
        if name.is_empty() {
            continue;
        }
        let auto_id = bstr(unsafe { item.CachedAutomationId() });
        let Some(mut parsed) = parse_session(
            &name,
            idx,
            (!auto_id.is_empty()).then_some(auto_id.as_str()),
        ) else {
            continue;
        };
        parsed.is_selected = cached_is_selected(item);
        let rect = unsafe { item.CachedBoundingRectangle() }.unwrap_or_default();
        sessions.push(parsed);
        rects.push(rect);
    }
    (sessions, rects)
}

fn current_window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: 读取当前窗口物理屏幕矩形，用于检测 UIA 采样期间窗口是否被拖动或缩放。
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

fn cached_is_selected(item: &IUIAutomationElement) -> bool {
    // SAFETY: 读取预先通过 CacheRequest 拉回本地的布尔属性。
    unsafe { item.GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId) }
        .ok()
        .is_some_and(|v| v.vt() == VT_BOOL && bool::try_from(&v) == Ok(true))
}

pub fn window_looks_like_qt_or_mmui(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    // SAFETY: 栈上读取类名，零堆分配匹配 Qt / mmui 前缀或子串，同时排除隐藏托盘消息窗与悬浮工具浮层。
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return false;
    }
    let slice = &buf[..len as usize];
    if contains_ascii_ignore_case_u16(slice, b"trayicon")
        || contains_ascii_ignore_case_u16(slice, b"messagewindow")
        || contains_ascii_ignore_case_u16(slice, b"toolsavebits")
    {
        return false;
    }
    contains_ascii_ignore_case_u16(slice, b"qt") || contains_ascii_ignore_case_u16(slice, b"mmui")
}

fn contains_ascii_ignore_case_u16(haystack: &[u16], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|win| {
        win.iter()
            .zip(needle.iter())
            .all(|(&c, &n)| u8::try_from(c).is_ok_and(|b| b.eq_ignore_ascii_case(&n)))
    })
}

fn discover_weixin_main_window(
    ctx: &UiaContext,
    target_pid: Option<u32>,
) -> Option<(HWND, u32, Option<IUIAutomationElement>)> {
    struct ScanContext {
        target_pid: Option<u32>,
        pids: HashMap<u32, bool>,
        candidates: Vec<(HWND, u32)>,
    }

    unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam 指向当前栈帧上的 ScanContext。先过滤类名，最后才调用 OpenProcess。
        let scan = unsafe { &mut *(lparam.0 as *mut ScanContext) };
        if !window_looks_like_qt_or_mmui(hwnd) {
            return BOOL(1);
        }
        let pid = window_pid(hwnd);
        if pid != 0
            && scan.target_pid.is_none_or(|wanted| pid == wanted)
            && *scan
                .pids
                .entry(pid)
                .or_insert_with(|| is_weixin_process(pid))
        {
            scan.candidates.push((hwnd, pid));
        }
        BOOL(1)
    }

    let mut scan = ScanContext {
        target_pid,
        pids: HashMap::new(),
        candidates: Vec::new(),
    };
    // SAFETY: 同步枚举顶层窗口。
    let _ = unsafe { EnumWindows(Some(enum_window), LPARAM((&raw mut scan) as isize)) };

    type FallbackCandidate = ((bool, bool, bool), HWND, u32, Option<IUIAutomationElement>);
    let mut fallback: Option<FallbackCandidate> = None;
    let mut main_fallback: Option<(HWND, u32, Option<IUIAutomationElement>)> = None;
    let mut consider_fallback =
        |rank: (bool, bool, bool), hwnd: HWND, pid: u32, list: Option<IUIAutomationElement>| {
            if fallback.as_ref().is_none_or(|(best, ..)| rank > *best) {
                fallback = Some((rank, hwnd, pid, list));
            }
        };
    for (hwnd, pid) in scan.candidates {
        if is_window_cloaked(hwnd)
            || unsafe { IsHungAppWindow(hwnd).as_bool() }
            || is_moments_window(hwnd)
        {
            continue;
        }
        let visible_or_iconic =
            unsafe { IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() };
        let large_shell = normal_window_size(hwnd).is_some_and(|(w, h)| w >= 500 && h >= 350);

        if visible_or_iconic || large_shell {
            poke_qt_accessibility(hwnd);
            if let Ok(root) = unsafe { ctx.uia.ElementFromHandle(hwnd) } {
                let uia_class = bstr(unsafe { root.CurrentClassName() });
                if uia_class.starts_with("mmui::") && uia_class != "mmui::MainWindow" {
                    continue;
                }
                let list = find_session_list(ctx, &root);
                if uia_class == "mmui::MainWindow" {
                    if list.is_some() {
                        return Some((hwnd, pid, list));
                    }
                    if main_fallback.is_none() {
                        main_fallback = Some((hwnd, pid, list));
                    }
                    continue;
                }
                if large_shell || list.is_some() {
                    consider_fallback(
                        (list.is_some(), visible_or_iconic, large_shell),
                        hwnd,
                        pid,
                        list,
                    );
                }
            } else if large_shell {
                consider_fallback((false, visible_or_iconic, true), hwnd, pid, None);
            }
        }
    }
    if let Some(main) = main_fallback {
        return Some(main);
    }
    fallback.map(|(_, hwnd, pid, list)| (hwnd, pid, list))
}

pub(crate) fn is_weixin_process(pid: u32) -> bool {
    // SAFETY: 以最低查询权限打开进程句柄，Owned 在离开作用域时关闭句柄。
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let handle = Owned::new(handle);
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        if QueryFullProcessImageNameW(
            *handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_err()
            || len == 0
        {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/'])
            .next()
            .is_some_and(|file| file.eq_ignore_ascii_case(WEIXIN_EXE))
    }
}

pub(crate) fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: 读取 DWM 4 字节整数属性。
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

fn normal_window_size(hwnd: HWND) -> Option<(i32, i32)> {
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: 读取还原态尺寸，最小化到任务栏时仍能得到主窗真实宽高。
    if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok() {
        let r = wp.rcNormalPosition;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    (w > 0 && h > 0).then_some((w, h))
}

fn local_clock_minutes() -> Option<u16> {
    // SAFETY: GetLocalTime 只向本地栈结构写入系统当前时间。
    let st = unsafe { GetLocalTime() };
    (st.wHour < 24 && st.wMinute < 60).then_some(st.wHour * 60 + st.wMinute)
}

fn bstr(res: Result<BSTR>) -> String {
    res.map(|b| b.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_chat_session_cells_are_accepted_for_weixin_lists() {
        assert!(chat_session_cell("mmui::ChatSessionCell", ""));
        assert!(chat_session_cell("", "session_item_wxid_demo"));
        assert!(!chat_session_cell("mmui::SnsFeedCell", "sns_post_1"));
        assert!(!chat_session_cell(
            "mmui::TimeLineContentCell",
            "session_item_old"
        ));
        assert!(!chat_session_cell("mmui::XTableView", ""));
    }
    use super::*;
    use std::{sync::mpsc, thread};
    use windows::{
        Win32::{
            Foundation::{LRESULT, WPARAM},
            UI::{
                HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
                WindowsAndMessaging::*,
            },
        },
        core::w,
    };

    #[test]
    fn activation_rechecks_the_foreground_after_probing_the_previous_window() {
        // 仅模拟窗口句柄的比较，不能传给系统 API。
        let [previous, target, other] = [1usize, 2, 3].map(|id| HWND(id as _));
        let check = |after, responsive| {
            let foreground = std::cell::Cell::new(previous);
            check_activation(
                target,
                previous,
                || foreground.get(),
                |h| {
                    assert_eq!(h, previous);
                    foreground.set(after);
                    responsive
                },
            )
        };
        assert_eq!(check(target, true), Activation::Reached);
        assert_eq!(check(target, false), Activation::Reached);
        assert_eq!(check(previous, true), Activation::Retry);
        assert_eq!(check(previous, false), Activation::Stop);
        assert_eq!(check(other, true), Activation::Stop);
        assert_eq!(check(HWND::default(), true), Activation::Stop);
        assert_eq!(
            check_activation(target, previous, || other, |_| unreachable!()),
            Activation::Stop
        );
    }

    fn encode_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // 按微信 4.2.1.57 和原生 Qt 各自注册的回调验收，消息投递成功不代表窗口会处理。
        if lparam.0 == WM_LBUTTONDBLCLK as isize
            && matches!(
                (msg, window_title(hwnd).as_str()),
                (0x8385, "WxTrayIconMessageWindow") | (0x8065, "QTrayIconMessageWindow")
            )
            && let Ok(main) = unsafe { GetWindow(hwnd, GW_OWNER) }
        {
            let _ = unsafe { ShowWindow(main, SW_SHOW) };
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    #[test]
    fn uia_monitor_batches_session_updates_and_selects_row_via_pattern() {
        let (tx, rx) = mpsc::channel();
        let ui_thread = thread::spawn(move || {
            // SAFETY: 仅在本测试线程内创建屏幕外的无焦点窗口和标准 LISTBOX 控件。
            unsafe {
                let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let class_name = w!("IslandWechatTestShell");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(test_wnd_proc),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);
                let shell = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class_name,
                    w!("SyntheticWeixinShell"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    -3000,
                    -3000,
                    640,
                    480,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let tray = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class_name,
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    Some(shell),
                    None,
                    None,
                    None,
                )
                .unwrap();
                // 标准 LISTBOX 的无障碍名称由前一个静态标签提供。
                let label = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("会话"),
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    280,
                    20,
                    Some(shell),
                    None,
                    None,
                    None,
                )
                .unwrap();
                let list = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("LISTBOX"),
                    w!("会话"),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(LBS_NOTIFY as u32),
                    0,
                    20,
                    280,
                    460,
                    Some(shell),
                    None,
                    None,
                    None,
                )
                .unwrap();

                let row0 = encode_wide("小林\n[1条]\n早安\n10:40");
                let row1 = encode_wide("周末骑行群\n[2条] [有人@我] 阿远: 八点集合\n10:41");
                SendMessageW(
                    list,
                    LB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(row0.as_ptr() as isize)),
                );
                SendMessageW(
                    list,
                    LB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(row1.as_ptr() as isize)),
                );

                // 异步还原需要窗口所属线程持续处理消息，独立聊天窗也由 UI 线程持有。
                let standalone = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class_name,
                    w!("小林"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MINIMIZE,
                    -3000,
                    -3000,
                    420,
                    360,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                tx.send([shell, list, label, standalone, tray].map(|h| h.0 as usize))
                    .unwrap();

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_CLOSE {
                        break;
                    }
                    DispatchMessageW(&msg);
                }
                DestroyWindow(standalone).unwrap();
                DestroyWindow(list).unwrap();
                DestroyWindow(shell).unwrap();
            }
        });

        let [shell, list, label, standalone, tray] = rx.recv().unwrap().map(|h| HWND(h as _));

        let _ = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let _apt = Apartment::new().unwrap();
        let ctx = UiaContext::new().unwrap();
        let mut monitor = Monitor::new(TargetFilter::Window(shell));
        let t0 = Instant::now();

        assert!(monitor.poll(&ctx, t0, None).0.is_empty());
        // 名为「会话」的标准列表也不能在微信严格模式下放行无会话标识的多行文本。
        assert!(fetch_cached_items(&ctx, monitor.session_list.as_ref().unwrap(), true).is_none());

        let updated = encode_wide("小林\n[2条]\n明天一起去骑车吗？\n10:42");
        unsafe {
            SendMessageW(list, LB_DELETESTRING, Some(WPARAM(0)), Some(LPARAM(0)));
            SendMessageW(
                list,
                LB_INSERTSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(updated.as_ptr() as isize)),
            );
        }
        // 同一控件切页后，缓存和重新查找都不能消费未读；回主列表仍按原基线通知。
        for (ms, page) in [(200, w!("朋友圈")), (400, w!("折叠的聊天"))] {
            unsafe { SetWindowTextW(label, page).unwrap() };
            assert!(
                monitor
                    .poll(&ctx, t0 + Duration::from_millis(ms), None)
                    .0
                    .is_empty()
            );
        }
        unsafe { SetWindowTextW(label, w!("会话")).unwrap() };
        unsafe { SetWindowTextW(shell, w!("Moments")).unwrap() };
        assert!(
            monitor
                .poll(&ctx, t0 + Duration::from_millis(600), None)
                .0
                .is_empty()
        );
        unsafe { SetWindowTextW(shell, w!("SyntheticWeixinShell")).unwrap() };
        let (b1, _) = monitor.poll(&ctx, t0 + Duration::from_secs(1), None);
        assert_eq!(b1.added.len(), 1);
        let pid = std::process::id();
        assert_eq!(b1.added[0].id, format!("session:{pid}:小林"));
        assert_eq!(b1.added[0].body, "明天一起去骑车吗？");
        assert_eq!(b1.added[0].unread, 2);

        unsafe {
            let _ = ShowWindow(shell, SW_MINIMIZE);
        }
        assert!(unsafe { IsIconic(shell).as_bool() });
        assert!(unsafe { IsIconic(standalone).as_bool() });
        // 来源已退出时，不能把当前实例的同名会话或主窗口当作替代。
        assert!(!monitor.activate(&ctx, u32::MAX, "小林"));
        assert!(!monitor.activate(&ctx, u32::MAX, ""));
        assert_eq!(monitor.attached_pid(), pid);
        assert!(unsafe { IsIconic(shell).as_bool() && IsIconic(standalone).as_bool() });
        // 独立聊天窗存在时，仅唤醒目标独立聊天窗，主窗口保持最小化不双开。
        assert!(monitor.activate(&ctx, pid, "小林"));
        assert!(unsafe { IsIconic(shell).as_bool() });
        assert!(unsafe { !IsIconic(standalone).as_bool() });
        // 目标会话没有独立聊天窗时，原地选中列表项并仅唤醒主窗口。
        assert!(monitor.activate(&ctx, pid, "周末骑行群"));
        assert!(unsafe { !IsIconic(shell).as_bool() });
        let selected =
            unsafe { SendMessageW(list, LB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(selected.0, 1);

        // 两窗都已显示且未最小化时，一次点击就应切换到目标窗口，不能只检查可见性。
        assert!(monitor.activate(&ctx, pid, "小林"));
        assert_eq!(unsafe { GetForegroundWindow() }, standalone);
        assert!(monitor.activate(&ctx, pid, ""));
        assert_eq!(unsafe { GetForegroundWindow() }, shell);

        assert!(monitor.activate(&ctx, pid, "已滚出首屏的联系人"));

        for title in [w!("WxTrayIconMessageWindow"), w!("QTrayIconMessageWindow")] {
            unsafe {
                SetWindowTextW(tray, title).unwrap();
                let _ = ShowWindow(shell, SW_HIDE);
            }
            assert!(!monitor.activate(&ctx, u32::MAX, ""));
            assert!(unsafe { !IsWindowVisible(shell).as_bool() });
            assert!(monitor.activate(&ctx, pid, ""), "{}", window_title(tray));
            assert!(unsafe { IsWindowVisible(shell).as_bool() });
        }

        unsafe {
            PostMessageW(Some(shell), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        ui_thread.join().unwrap();
    }
}
