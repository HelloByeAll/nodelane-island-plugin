use super::{
    Source,
    adapters::{Adapter, Enabled},
    lua::Post,
    uia,
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc, Mutex, Weak,
        mpsc::{self, SyncSender},
    },
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::*,
            Threading::{CreateEventW, INFINITE, SetEvent},
        },
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::{BOOL, Owned},
};

pub(super) fn intersection(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

#[derive(Default)]
pub(super) struct Controls {
    pub adapter: Adapter,
    pub caption: Option<RECT>,
    pub regions: Vec<RECT>,
}

impl Controls {
    // 浏览器自绘的按钮可能比 DWM 报告的范围更高，保留两者覆盖的整组区域。
    pub fn with_caption(&self, other: Option<RECT>) -> Option<RECT> {
        self.caption.into_iter().chain(other).reduce(|a, b| RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
    }
}

#[derive(Default)]
pub(super) struct Mailbox {
    pub generation: u64,
    pub sources: Vec<Source>,
    pub requested: bool,
    pub settle: bool,
    recheck: bool,
    ready: Vec<(Source, Controls)>,
    posted: bool,
}

impl Mailbox {
    fn request(&mut self, sources: Vec<Source>, settle: bool) -> bool {
        if sources.is_empty() && !settle {
            // 暂停或卸载时取消尚未发出的延迟复核。
            self.settle = false;
        }
        // 只在窗口更替时退役整批结果。拖动时按完整 Source 丢弃旧坐标，保留其他窗口的扫描。
        if self.sources != sources {
            let identity = |s: &Source| (s.hwnd, s.pid);
            if !self
                .sources
                .iter()
                .map(identity)
                .eq(sources.iter().map(identity))
            {
                self.generation = self.generation.wrapping_add(1);
            }
            self.ready.retain(|(s, _)| sources.contains(s));
            self.sources = sources;
        } else if !settle {
            return false;
        }
        self.requested = true;
        self.settle |= settle;
        true
    }

    pub fn current(&self, generation: u64, source: Source) -> bool {
        self.generation == generation && self.sources.contains(&source)
    }

    // 显示、还原和焦点事件可能早于 DWM 就绪。合并窗口事件后再核对一次，结果不再触发复核。
    pub fn recheck(&mut self, post: impl FnOnce() -> bool) {
        self.recheck = true;
        self.posted = self.posted || post();
    }

    pub fn publish(
        &mut self,
        generation: u64,
        source: Source,
        controls: Controls,
        post: impl FnOnce() -> bool,
    ) {
        if self.current(generation, source) {
            self.ready.retain(|(s, _)| *s != source);
            self.ready.push((source, controls));
            self.posted = self.posted || post();
        }
    }

    fn take(&mut self) -> (bool, Vec<(Source, Controls)>) {
        self.posted = false;
        (
            std::mem::take(&mut self.recheck),
            std::mem::take(&mut self.ready),
        )
    }
}

struct Owner {
    source: Source,
    controls: Controls,
}

impl Owner {
    fn update(&mut self, now: Source) {
        let old = std::mem::replace(&mut self.source, now);
        if old.pid != now.pid {
            self.controls = Controls::default();
            return;
        }
        if old.caption.is_some() != now.caption.is_some() {
            self.controls.caption = None;
        }
        if old.window == now.window {
            return;
        }
        // 异步重测期间，标题栏按钮跟随右边缘，标签跟随左边缘。
        let dy = now.window.top.saturating_sub(old.window.top);
        let shift = |r: &mut RECT, dx: i32| {
            r.left = r.left.saturating_add(dx);
            r.right = r.right.saturating_add(dx);
            r.top = r.top.saturating_add(dy);
            r.bottom = r.bottom.saturating_add(dy);
            intersection(*r, now.window).is_some()
        };
        if let Some(r) = &mut self.controls.caption
            && !shift(r, now.window.right.saturating_sub(old.window.right))
        {
            self.controls.caption = None;
        }
        let dx = now.window.left.saturating_sub(old.window.left);
        self.controls.regions.retain_mut(|r| shift(r, dx));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Moved(usize),
    Desktop,
}

// 每代独占影子 DLL。WinEvent 只在安装钩子的桌面线程回调，同批事件只核对一次。
#[derive(Default)]
struct Events {
    owners: Vec<usize>,
    native_tabs: Vec<usize>,
    wake: Weak<SyncSender<()>>,
    pending: Option<Change>,
    active: bool,
}
static EVENTS: Mutex<Option<Events>> = Mutex::new(None);

// 仅无 UIA 标签树的可见浏览器改用窗口事件；页面内部的其他窗口不参与。
pub(super) fn observe_native_tabs(handles: impl Iterator<Item = usize>) {
    if let Some(s) = EVENTS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        s.native_tabs.clear();
        s.native_tabs.extend(handles);
    }
}

fn notify(post: Post, handle: u64) -> bool {
    post(
        handle,
        c"island.obstacles.changed".as_ptr(),
        std::ptr::null(),
        0,
    ) == 0
}

unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let mut guard = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_mut().filter(|s| s.active) {
        s.record(event, hwnd, object, child);
    }
}

impl Events {
    fn record(&mut self, event: u32, hwnd: HWND, object: i32, child: i32) {
        // 关闭后台标签不一定改变窗口标题，360 会在主窗的 OBJID_CLIENT 子项上报名称变化。
        if event == EVENT_OBJECT_NAMECHANGE {
            if (object == OBJID_CLIENT.0 || object == OBJID_WINDOW.0)
                && self.native_tabs.contains(&(hwnd.0 as usize))
                && let Some(tx) = self.wake.upgrade()
            {
                let _ = tx.try_send(());
            }
            return;
        }
        if self.pending == Some(Change::Desktop) {
            return;
        }
        // 异步回调执行时前台可能已经换人，不能用当前焦点过滤新出现的窗口。
        let handle = hwnd.0 as usize;
        let known = self.owners.contains(&handle);
        // SAFETY: 只读 USER32 窗口关系；已销毁的句柄只能通过已有记录判断。
        let change = match event {
            EVENT_SYSTEM_FOREGROUND => Change::Desktop,
            EVENT_OBJECT_REORDER if hwnd == unsafe { GetDesktopWindow() } => Change::Desktop,
            EVENT_OBJECT_REORDER => return,
            _ if object != OBJID_WINDOW.0 || child != 0 || hwnd.is_invalid() => return,
            EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_CLOAKED
            | EVENT_SYSTEM_MINIMIZESTART => {
                if !known {
                    return;
                }
                Change::Desktop
            }
            EVENT_OBJECT_LOCATIONCHANGE if known => Change::Moved(handle),
            _ if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd => return,
            EVENT_OBJECT_LOCATIONCHANGE if !unsafe { IsWindowVisible(hwnd) }.as_bool() => return,
            _ => Change::Desktop,
        };
        // 只合并通知，不能让先到的移动事件吞掉同批次的窗口增删或重排。
        if let Some(pending) = self.pending {
            if pending != change {
                self.pending = Some(Change::Desktop);
            }
        } else {
            self.pending = Some(change);
        }
    }
}

#[derive(Default)]
struct Snapshot {
    screens: Vec<RECT>,
    buttons: Vec<(RECT, Adapter)>,
    posted: bool,
    closed: bool,
}

struct Shared {
    wake: OwnedHandle,
    snapshot: Mutex<Snapshot>,
}

impl Shared {
    fn signal(&self) -> bool {
        // SAFETY: 调用方持有共享事件，自动复位事件合并屏幕变化和 UIA 回执。
        unsafe { SetEvent(HANDLE(self.wake.as_raw_handle())).is_ok() }
    }

    fn wait(&self) -> Option<bool> {
        let handles = [HANDLE(self.wake.as_raw_handle())];
        // SAFETY: 只泵送本线程的消息。限制每批数量，持续有消息时也要检查退出请求。
        unsafe {
            let result = MsgWaitForMultipleObjectsEx(
                Some(&handles),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if result == WAIT_FAILED {
                return None;
            }
            let mut msg = MSG::default();
            for _ in 0..32 {
                if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                if msg.message == WM_QUIT {
                    return None;
                }
                DispatchMessageW(&msg);
            }
            Some(result == WAIT_OBJECT_0)
        }
    }

    fn run(self: Arc<Self>, enabled: Enabled, ready: SyncSender<()>, post: Post, handle: u64) {
        let Some(mut desktop) = Desktop::start(self.clone(), enabled) else {
            return;
        };
        if ready.send(()).is_err() {
            return;
        }
        let state = || self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(signaled) = self.wait() {
            let change = EVENTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .and_then(|s| s.pending.take());
            // 名称变化等高频事件只需唤醒控件线程，不重复生成整张桌面快照。
            if !signaled && change.is_none() {
                continue;
            }
            let screens = {
                let s = state();
                if s.closed {
                    break;
                }
                s.screens.clone()
            };
            // 枚举、跨进程窗口查询和通知都不能持有 Lua 读取快照所需的锁。
            let buttons = desktop.snapshot(screens, change);
            {
                let mut s = state();
                if s.closed {
                    break;
                }
                if s.screens != desktop.screens || s.buttons == buttons {
                    continue;
                }
                s.buttons = buttons;
                if s.posted {
                    continue;
                }
                s.posted = true;
            }
            if !notify(post, handle) {
                state().posted = false;
            }
        }
    }
}

pub(super) struct Watcher {
    shared: Arc<Shared>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Watcher {
    pub fn start(post: Post, handle: u64, enabled: Enabled) -> Option<Self> {
        // SAFETY: 未命名事件仅由 OwnedHandle 关闭，两个工作线程退出后再释放。
        let wake =
            unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None).ok()?.0) };
        let shared = Arc::new(Shared {
            wake,
            snapshot: Mutex::default(),
        });
        let worker = shared.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("Island desktop".into())
            .spawn(move || worker.run(enabled, ready, post, handle))
            .ok()?;
        if started.recv().is_err() {
            let _ = thread.join();
            return None;
        }
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn snapshot(&self, screens: Vec<RECT>) -> Vec<(RECT, Adapter)> {
        let mut s = self
            .shared
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        s.posted = false;
        if s.screens != screens {
            s.screens = screens;
            s.buttons.clear();
            self.shared.signal();
        }
        s.buttons.clone()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shared
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .closed = true;
        self.shared.signal();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Desktop {
    enabled: Enabled,
    mailbox: Arc<Mutex<Mailbox>>,
    signal: Option<Arc<SyncSender<()>>>,
    worker: Option<thread::JoinHandle<()>>,
    hooks: Vec<Owned<HWINEVENTHOOK>>,
    owners: Vec<Owner>,
    screens: Vec<RECT>,
}

impl Desktop {
    fn start(output: Arc<Shared>, enabled: Enabled) -> Option<Self> {
        let mut events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
        if events.is_some() {
            return None;
        }
        let mut hooks = Vec::new();
        for event in [
            EVENT_SYSTEM_FOREGROUND,
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_REORDER,
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_SYSTEM_MOVESIZEEND,
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            EVENT_OBJECT_HIDE,
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_DESTROY,
        ] {
            if event == EVENT_OBJECT_NAMECHANGE && !enabled.browser {
                continue;
            }
            // SAFETY: 进程外事件只回到本线程，退出前在同一线程解除全部钩子。
            unsafe {
                let h = SetWinEventHook(
                    event,
                    event,
                    None,
                    Some(changed),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                if h.is_invalid() {
                    return None;
                }
                hooks.push(Owned::new(h));
            }
        }
        let mailbox = Arc::new(Mutex::new(Mailbox::default()));
        let shared = mailbox.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let tx = Arc::new(tx);
        let wake = Arc::downgrade(&tx);
        let worker = thread::Builder::new()
            .name("Island UIA".into())
            .spawn(move || {
                // SAFETY: 所有 UIA 接口只在当前 MTA 使用，释放完订阅才退出 COM。
                unsafe {
                    if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                        let _ = uia::watch(shared, wake, rx, enabled, || output.signal());
                        CoUninitialize();
                    }
                }
            })
            .ok()?;
        *events = Some(Events {
            wake: Arc::downgrade(&tx),
            ..Default::default()
        });
        Some(Self {
            enabled,
            mailbox,
            signal: Some(tx),
            worker: Some(worker),
            hooks,
            owners: Vec::new(),
            screens: Vec::new(),
        })
    }

    fn snapshot(&mut self, screens: Vec<RECT>, change: Option<Change>) -> Vec<(RECT, Adapter)> {
        let topology = self.screens != screens;
        self.screens = screens;
        let settle = topology || change == Some(Change::Desktop);
        let change = if self.receive() || topology {
            Some(Change::Desktop)
        } else {
            change
        };
        if let Some(change) = change {
            self.reconcile(change);
            self.refresh(settle);
            if let Some(s) = EVENTS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                s.active = !self.screens.is_empty();
                s.owners.clear();
                s.owners.extend(self.owners.iter().map(|o| o.source.hwnd));
            }
        }
        self.buttons().collect()
    }

    // EnumWindows 按真实 Z 序包含未激活窗口；单纯拖动则复用现有顺序。
    fn discover() -> Option<Vec<usize>> {
        unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
            // SAFETY: EnumWindows 在本次调用返回前同步访问此私有数组。
            if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                unsafe { &mut *(data.0 as *mut Vec<usize>) }.push(hwnd.0 as usize);
            }
            true.into()
        }
        let mut handles = Vec::<usize>::new();
        // SAFETY: 枚举不保留数组地址，不从回调进入 Lua。
        unsafe { EnumWindows(Some(collect), LPARAM((&raw mut handles) as isize)) }.ok()?;
        Some(handles)
    }

    fn reconcile(&mut self, change: Change) {
        if self.screens.is_empty() {
            self.owners.clear();
            return;
        }
        // 右侧停靠的胶囊也可能遇到屏幕中段的标题栏，扫描带只限制窗口内部的遍历。
        let relevant = |s: &Source| {
            self.screens
                .iter()
                .any(|&screen| intersection(screen, s.window).is_some())
        };
        if let Change::Moved(handle) = change {
            self.owners.retain_mut(|o| {
                if o.source.hwnd != handle {
                    return true;
                }
                let Some(now) = Source::lookup(handle).filter(relevant) else {
                    return false;
                };
                o.update(now);
                true
            });
            return;
        }
        let Some(handles) = Self::discover() else {
            return;
        };
        let mut previous = std::mem::take(&mut self.owners);
        for now in handles
            .into_iter()
            .filter_map(Source::lookup)
            .filter(relevant)
        {
            if let Some(i) = previous.iter().position(|o| o.source.hwnd == now.hwnd) {
                let mut owner = previous.swap_remove(i);
                owner.update(now);
                self.owners.push(owner);
            } else {
                self.owners.push(Owner {
                    source: now,
                    controls: Controls::default(),
                });
            }
        }
    }

    fn buttons(&self) -> impl Iterator<Item = (RECT, Adapter)> + '_ {
        self.owners.iter().enumerate().flat_map(move |(i, o)| {
            // 标题栏始终按通用策略处理。额外区域携带适配器标识，由 Lua 决定移动方向。
            o.controls
                .with_caption(o.source.caption)
                .into_iter()
                .map(|r| (r, Adapter::Windows))
                .chain(o.controls.regions.iter().map(|&r| (r, o.controls.adapter)))
                .filter(move |(b, _)| !self.owners[..i].iter().any(|top| top.source.covers(*b)))
        })
    }

    fn refresh(&mut self, settle: bool) {
        // 全部被上层窗口盖住的标签行暂不遍历；保留缓存，露出时重新核验。
        let sources = self
            .owners
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                if !o.source.needs_scan(self.enabled) {
                    return false;
                }
                if *i == 0 {
                    return true;
                }
                let mut band = o.source.window;
                band.bottom = band.bottom.min(band.top.saturating_add(256));
                !self.owners[..*i]
                    .iter()
                    .any(|upper| upper.source.covers(band))
            })
            .map(|(_, o)| o.source)
            .collect();
        let requested = self
            .mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .request(sources, settle && !self.screens.is_empty());
        if requested && let Some(signal) = &self.signal {
            let _ = signal.try_send(());
        }
    }

    fn receive(&mut self) -> bool {
        let (mut recheck, ready) = self
            .mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        for (source, controls) in ready {
            if Source::lookup(source.hwnd) != Some(source) {
                recheck = true;
            } else if let Some(owner) = self.owners.iter_mut().find(|o| o.source == source) {
                owner.controls = controls;
            }
        }
        recheck
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.hooks.clear();
        EVENTS.lock().unwrap_or_else(|e| e.into_inner()).take();
        // 先退役所有快照，断开发送端使 MTA 退出。禁止在 DLL 卸载后留下线程。
        self.mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .request(Vec::new(), false);
        self.signal.take();
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;

    #[test]
    fn custom_tab_events_only_wake_the_control_worker() {
        let (tx, rx) = mpsc::sync_channel(1);
        let tx = Arc::new(tx);
        let mut events = Events {
            native_tabs: vec![1],
            wake: Arc::downgrade(&tx),
            ..Default::default()
        };
        let change = |s: &mut Events, id: usize| {
            s.record(
                EVENT_OBJECT_NAMECHANGE,
                HWND(id as *mut _),
                OBJID_CLIENT.0,
                -28,
            );
        };
        change(&mut events, 2);
        assert!(rx.try_recv().is_err());
        change(&mut events, 1);
        change(&mut events, 1);
        rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        assert_eq!(events.pending, None);
    }

    #[test]
    fn snapshot_and_pause_do_not_wait_for_desktop_events() {
        extern "C" fn post(_: u64, _: *const i8, _: *const i8, _: usize) -> i32 {
            0
        }
        let watcher = Watcher::start(
            post,
            1,
            Enabled {
                browser: true,
                wps: true,
            },
        )
        .unwrap();
        let screen = Source::fixture(1).window;
        let (tx, rx) = mpsc::sync_channel(1);
        // 模拟桌面线程无法及时处理事件，插件仍须能读取快照、暂停观察；释放锁后再回收线程。
        thread::scope(|scope| {
            let blocked = EVENTS.lock().unwrap();
            scope.spawn(|| {
                assert!(watcher.snapshot(vec![screen]).is_empty());
                assert!(watcher.snapshot(vec![]).is_empty());
                tx.send(()).unwrap();
            });
            let result = rx.recv_timeout(std::time::Duration::from_millis(500));
            drop(blocked);
            result.unwrap();
        });
    }

    #[test]
    fn nonactivating_show_upgrades_a_queued_move_to_desktop_discovery() {
        // SAFETY: 隐藏的顶层测试窗不会抢占桌面焦点，仅用其真实窗口关系模拟延迟送达的事件。
        unsafe {
            let old = GetDesktopWindow();
            let new = CreateWindowExW(
                WS_EX_NOACTIVATE,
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
            let mut events = Events {
                owners: vec![old.0 as usize],
                active: true,
                ..Default::default()
            };
            events.record(EVENT_OBJECT_SHOW, new, OBJID_CLIENT.0, 0);
            assert_eq!(events.pending, None);
            events.record(EVENT_OBJECT_LOCATIONCHANGE, old, OBJID_WINDOW.0, 0);
            assert_eq!(events.pending, Some(Change::Moved(old.0 as usize)));
            events.record(EVENT_OBJECT_SHOW, new, OBJID_WINDOW.0, 0);
            assert_eq!(events.pending.take(), Some(Change::Desktop));
            events.record(EVENT_SYSTEM_MINIMIZEEND, new, OBJID_WINDOW.0, 0);
            assert_eq!(events.pending.take(), Some(Change::Desktop));
            DestroyWindow(new).unwrap();
        }
    }

    #[test]
    fn moving_one_window_preserves_other_results_but_rejects_stale_bounds() {
        let a = Source::fixture(1);
        let b = Source::fixture(2);
        let mut moved = b;
        moved.window.left = 20;
        let mut m = Mailbox::default();
        assert!(m.request(vec![a, b], true));
        let generation = m.generation;
        assert!(!m.request(vec![a, b], false));
        assert!(m.request(vec![a, moved], false));
        m.publish(generation, b, Controls::default(), || {
            panic!("旧坐标不能投递")
        });
        m.publish(generation, a, Controls::default(), || true);
        let (_, ready) = m.take();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].0.hwnd, a.hwnd);
        m.request(vec![], false);
        m.request(vec![a, b], true);
        assert!(!m.current(generation, a));
    }
}
