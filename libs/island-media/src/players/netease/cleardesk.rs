//! 移植自 ClearDesk v2.4.6（MIT，Copyright (c) 2026 visual-life）。
//! https://github.com/visual-life/ClearDesk/tree/v2.4.6/src
//! 对应 MusicAccessibility.cs、NetEaseMusic.cs 和 WindowPeek.PostClick。
use crate::{
    media::Command,
    players::Like,
    players::accessible::{children, document, msaa_number, name, role},
    players::window::{
        self, Dpi, alive, can_locate_bar, owner, owns, prepare_click, process, same_path,
    },
    runtime::Apartment,
    timeline::{TICKS_PER_SECOND, now, utc_ticks},
};
use std::{
    os::windows::io::OwnedHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::{
            Com::{COINIT_APARTMENTTHREADED, IDispatch},
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
        },
        UI::{
            Accessibility::{
                IAccessible, ROLE_SYSTEM_BUTTONMENU, ROLE_SYSTEM_GROUPING, ROLE_SYSTEM_PUSHBUTTON,
                ROLE_SYSTEM_STATICTEXT, WindowFromAccessibleObject,
            },
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                CWP_SKIPINVISIBLE, ChildWindowFromPointEx, EnumChildWindows, FindWindowExW,
                GWL_EXSTYLE, GetClassNameW, GetClientRect, GetWindowLongPtrW, IsChild,
                IsHungAppWindow, IsIconic, LWA_ALPHA, PostMessageW, SW_SHOWMINNOACTIVE,
                SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, SetWindowLongPtrW, ShowWindow,
                WM_MOUSEMOVE, WS_EX_LAYERED,
            },
        },
    },
    core::{BOOL, HSTRING, Interface, Owned, w},
};

const SEEK_BAR: &str = "播放进度调节";

fn unique<'a, T: 'a>(
    buttons: impl IntoIterator<Item = &'a (Command, T)>,
    command: Command,
) -> Option<&'a T> {
    let mut matches = buttons.into_iter().filter(|(action, _)| *action == command);
    let (_, button) = matches.next()?;
    matches.next().is_none().then_some(button)
}

fn playback_group<T>(buttons: &[(Command, T)]) -> bool {
    [Command::Previous, Command::Toggle, Command::Next]
        .into_iter()
        .all(|action| unique(buttons, action).is_some())
}

fn action(label: &str) -> Option<Command> {
    Some(match label {
        "pre" => Command::Previous,
        "play" | "pause" => Command::Toggle,
        "next" => Command::Next,
        "like" => Command::Like,
        _ => return None,
    })
}

// 计数按钮可无数字，或带一个空格和 123、999+、10w+ 等计数；保留原全名供投递前复核。
fn numbered(label: &str, key: &str) -> bool {
    let Some((name, count)) = label.split_once(' ') else {
        return label == key;
    };
    let count = count.strip_suffix('+').unwrap_or(count);
    let count = count.strip_suffix('w').unwrap_or(count);
    name == key && !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit())
}

// 只有新版按钮名区分点亮状态；旧版 like、焦点和计数都不能说明是否喜欢。
fn liked(label: &str) -> Option<bool> {
    if numbered(label, "like_number") {
        Some(false)
    } else {
        numbered(label, "likenumber_red").then_some(true)
    }
}

// 3.1.45 歌曲信息组内喜欢和评论并列。评论仅作定位，不把评论或收藏到歌单当成喜欢。
fn song_likes<T>(
    buttons: impl IntoIterator<Item = T>,
    label: impl Fn(&T) -> &str,
) -> Vec<(Command, T)> {
    let mut likes = Vec::new();
    let mut has_comment = false;
    for button in buttons {
        let name = label(&button);
        if liked(name).is_some() {
            likes.push((Command::Like, button));
        } else if numbered(name, "comment_number") {
            has_comment = true;
        }
    }
    if !has_comment {
        likes.clear();
    }
    likes
}

#[derive(Clone)]
struct Button {
    node: IAccessible,
    label: String,
    role: u32,
}

#[derive(Clone, Copy)]
struct Search {
    host: HWND,
    view: HWND,
    started: Instant,
    visited: usize,
}

impl Search {
    fn expired(&self) -> bool {
        self.visited > 1800 || self.started.elapsed() > Duration::from_millis(1100)
    }

    fn valid(&self, pid: u32) -> bool {
        // SAFETY: 文档可能来自子窗，查找期间若 CEF 重建了视图，不向失效的对象发送动作。
        !self.expired()
            && owns(self.host, pid)
            && unsafe {
                (self.view == self.host
                    || owns(self.view, pid) && IsChild(self.host, self.view).as_bool())
                    && IsWindowEnabled(self.host).as_bool()
                    && !IsHungAppWindow(self.host).as_bool()
            }
    }

    // MusicAccessibility.Walk：倒序找同时包含上一首、播放、下一首的同一组，跳过歌单里的播放按钮。
    fn walk(&mut self, node: &IAccessible, depth: usize) -> Option<Controls> {
        self.visited += 1;
        if depth > 12 || self.expired() {
            return None;
        }
        let mut groups = Vec::new();
        let mut buttons = Vec::new();
        let mut counts = Vec::new();
        for child in children(node) {
            if self.expired() {
                return None;
            }
            // 上游把未知角色当作容器继续查找，不因单个控件失效跳过整组。
            match role(&child).unwrap_or_default() {
                // 网易云 3.1.45 把播放按钮从普通按钮改成了菜单按钮。
                role @ (ROLE_SYSTEM_PUSHBUTTON | ROLE_SYSTEM_BUTTONMENU) => {
                    let label = name(&child);
                    if let Some(command) = action(&label) {
                        buttons.push((
                            command,
                            Button {
                                node: child,
                                label,
                                role,
                            },
                        ));
                    } else if liked(&label).is_some() || numbered(&label, "comment_number") {
                        // 歌曲详情页把喜欢/评论计数直接挂在播控组下，喜欢不再有 like 名称。
                        counts.push(Button {
                            node: child,
                            label,
                            role,
                        });
                    }
                }
                ROLE_SYSTEM_STATICTEXT => {}
                role => groups.push((role, child)),
            }
        }
        // 三个主按钮都必须唯一。复用已读角色，只保留首个直属分组，查喜欢时再看其子按钮。
        if playback_group(&buttons) {
            return Some(Controls {
                buttons,
                counts,
                group: node.clone(),
                song_info: groups
                    .into_iter()
                    .find_map(|(role, child)| (role == ROLE_SYSTEM_GROUPING).then_some(child)),
                search: *self,
                restore: false,
                layered: None,
            });
        }
        groups
            .iter()
            .rev()
            .find_map(|(_, child)| self.walk(child, depth + 1))
    }

    fn find_playback(&mut self, pid: u32) -> Option<Controls> {
        let host = self.host;
        if let Some(group) = document(host).and_then(|root| self.walk(&root, 0)) {
            return Some(group);
        }
        // CEF 可能只向子窗口公开文档，按上游顺序最多检查同一进程的 32 个子窗口。
        unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> BOOL {
            // SAFETY: EnumChildWindows 在本线程同步回调，data 指向下方仍存活的独占变量。
            let (pid, windows) = unsafe { &mut *(data.0 as *mut (u32, Vec<HWND>)) };
            if owns(window, *pid) {
                windows.push(window);
            }
            (windows.len() < 32).into()
        }
        let mut data = (pid, Vec::<HWND>::new());
        // SAFETY: 回调期间 data 地址固定，调用结束后不保留指针。
        unsafe {
            let _ = EnumChildWindows(Some(host), Some(collect), LPARAM(&raw mut data as isize));
        }
        for window in data.1 {
            if self.expired() {
                break;
            }
            self.view = window;
            if self.valid(pid)
                && let Some(group) = document(window).and_then(|root| self.walk(&root, 0))
            {
                return Some(group);
            }
        }
        None
    }

    fn seek_bar(&mut self, region: &IAccessible, depth: u32) -> Option<IAccessible> {
        for child in children(region) {
            self.visited += 1;
            if self.expired() {
                return None;
            }
            // 只接受网易云的具名进度条，避免上游通用 Slider 规则误选音量。
            if name(&child) == SEEK_BAR {
                return Some(child);
            }
            if depth > 0
                && let Some(found) = self.seek_bar(&child, depth - 1)
            {
                return Some(found);
            }
        }
        None
    }
}

pub(super) fn window() -> Option<HWND> {
    // SAFETY: 托盘中的网易云主窗也可以通过窗口类名找到。
    unsafe { FindWindowExW(None, None, w!("OrpheusBrowserHost"), None).ok() }
}

pub(super) fn caption(host: HWND) -> Option<(String, String)> {
    // 按 NetEaseMusic.ParseTitle 从最后一个分隔符切分。
    let text = window::caption(host)?;
    let (title, artist) = text.rsplit_once(" - ")?;
    let (title, artist) = (title.trim(), artist.trim());
    (!title.is_empty() && !artist.is_empty()).then(|| (title.into(), artist.into()))
}

fn parent_pid(pid: u32) -> Option<u32> {
    // SAFETY: 快照只在绑定新日志进程时创建一次，由 Owned 在所有返回路径关闭。
    unsafe {
        let snapshot = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        Process32FirstW(*snapshot, &mut entry).ok()?;
        while entry.th32ProcessID != pid {
            Process32NextW(*snapshot, &mut entry).ok()?;
        }
        Some(entry.th32ParentProcessID)
    }
}

fn unique_window(
    windows: impl Iterator<Item = (HWND, u32)>,
    pid: u32,
    parent: Option<u32>,
) -> Option<(HWND, u32)> {
    let mut found = None;
    for (i, (window, owner)) in windows.enumerate() {
        if i >= 64 {
            return None;
        }
        if owner != 0 && (owner == pid || Some(owner) == parent) {
            if found.is_some() {
                return None;
            }
            found = Some((window, owner));
        }
    }
    found
}

#[derive(Debug)]
pub(super) struct Client {
    pid: u32,
    log: OwnedHandle,
    image: HSTRING,
    started: f64,
    parent: Option<u32>,
    ui: Option<OwnedHandle>,
}

impl Client {
    pub(super) fn open(pid: u32, image: Option<&[u16]>) -> Option<Self> {
        let (log, created, path) = process(pid, super::APP, image)?;
        // 仅便携版允许日志进程的直接父进程持有主窗。父 PID 可能已被复用，须同路径且先创建。
        let parent = if image.is_some() {
            Some(parent_pid(pid)?)
        } else {
            None
        };
        let ui = parent.and_then(|id| {
            let (process, start, _) = process(id, super::APP, image)?;
            (start <= created).then_some(process)
        });
        let started = now() - (utc_ticks() - created) as f64 / TICKS_PER_SECOND;
        Some(Self {
            pid,
            log,
            image: path,
            started,
            parent,
            ui,
        })
    }

    pub(super) fn matches(&self, pid: u32, loaded: f64) -> bool {
        // 冷读旧日志同样要防 PID 复用；两种时钟的采样和取整允许相差 100 毫秒。
        self.pid == pid && self.started <= loaded + 0.1 && self.running()
    }

    pub(super) fn running(&self) -> bool {
        alive(&self.log)
    }

    pub(super) fn portable(&self) -> bool {
        self.parent.is_some()
    }

    pub(super) fn matches_path(&self, app_id: &str) -> bool {
        same_path(&self.image, &HSTRING::from(app_id.replace('/', "\\")))
    }

    pub(super) fn host(&self) -> Option<(HWND, u32)> {
        // SAFETY: 每次操作重新枚举同类主窗，不跨线程缓存 HWND。
        let windows = std::iter::successors(window(), |&last| unsafe {
            FindWindowExW(None, Some(last), w!("OrpheusBrowserHost"), None).ok()
        });
        let (host, pid) = unique_window(windows.map(|h| (h, owner(h))), self.pid, self.parent)?;
        (self.running() && (pid == self.pid || self.ui.as_ref().is_some_and(alive)))
            .then_some((host, pid))
    }
}

// CEF 会原地复用控件；查询状态和默认动作之后再比对角色与完整名称。
fn can_invoke(button: &Button) -> bool {
    // SAFETY: 所有操作都针对当前线程持有的按钮自身，状态的最低位为 STATE_SYSTEM_UNAVAILABLE。
    unsafe {
        button
            .node
            .get_accState(&0.into())
            .is_ok_and(|state| msaa_number(&state).is_some_and(|s| s & 1 == 0))
            && button
                .node
                .get_accDefaultAction(&0.into())
                .is_ok_and(|action| !action.to_string().trim().is_empty())
            && role(&button.node) == Some(button.role)
            && name(&button.node) == button.label
    }
}

fn warm_node(node: &IAccessible, depth: usize, visited: &mut usize) {
    if depth > 18 || *visited >= 1200 {
        return;
    }
    *visited += 1;
    let _ = role(node);
    let _ = name(node);
    for child in children(node) {
        warm_node(&child, depth + 1, visited);
    }
}

fn warm_accessibility(host: HWND) {
    let host_addr = host.0 as usize;
    if let Ok(handle) = std::thread::Builder::new()
        .name("island-media-warm".into())
        .spawn(move || {
            let host = HWND(host_addr as *mut _);
            let Ok(_apartment) = Apartment::init(COINIT_APARTMENTTHREADED) else {
                return;
            };
            let mut visited = 0;
            if let Some(root) = document(host) {
                warm_node(&root, 0, &mut visited);
            }
        })
    {
        let _ = handle.join();
    }
}

/// 播放页的底部播控条是悬停显隐：指针不在窗口上时，整条 bar 连可访问树都不在，
/// 只有 pre/next/play 起来也没得点。向 CEF 视图投递一次客户区中心的 WM_MOUSEMOVE，
/// 让页面自己把 bar 显示出来；不移动真实光标、不按键，也不依赖前台窗口。
fn reveal_controls(host: HWND, pid: u32) {
    unsafe extern "system" fn post(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumChildWindows 在本线程同步回调，data 指向下方仍存活的独占变量。
        let pid = unsafe { *(data.0 as *const u32) };
        if !owns(window, pid) {
            return true.into();
        }
        let mut class = [0u16; 64];
        // SAFETY: 64 个 UTF-16 单元足够容纳 "Chrome_RenderWidgetHostHWND"（27 个单元）。
        let len = unsafe { GetClassNameW(window, &mut class) }.clamp(0, 64) as usize;
        let expected = w!("Chrome_RenderWidgetHostHWND");
        // SAFETY: w! 字面量以 NUL 结尾，as_wide 读到该 NUL 为止。
        if unsafe { expected.as_wide() } != &class[..len] {
            return true.into();
        }
        let mut rect = RECT::default();
        // SAFETY: 只读该控件的客户区尺寸，取中心作为页面里的悬停点。
        if unsafe { GetClientRect(window, &mut rect) }.is_err()
            || rect.right <= 0
            || rect.bottom <= 0
        {
            return true.into();
        }
        let x = (rect.right / 2).min(0x7fff) as usize;
        let y = (rect.bottom / 2).min(0x7fff) as usize;
        // SAFETY: 只投递 WM_MOUSEMOVE，不含按下/抬起；CEF 在下一帧按悬停状态显示播控条。
        let _ = unsafe {
            PostMessageW(
                Some(window),
                WM_MOUSEMOVE,
                WPARAM(0),
                LPARAM(((y << 16) | x) as isize),
            )
        };
        true.into()
    }
    // SAFETY: 回调期间 pid 地址固定，调用结束后不保留指针。
    unsafe {
        let _ = EnumChildWindows(Some(host), Some(post), LPARAM(&raw const pid as isize));
    }
}

pub(super) struct Controls {
    search: Search,
    group: IAccessible,
    song_info: Option<IAccessible>,
    buttons: Vec<(Command, Button)>,
    counts: Vec<Button>,
    restore: bool,
    layered: Option<isize>,
}

impl Drop for Controls {
    fn drop(&mut self) {
        // 临时还原窗口只为让 CEF 重新建立可访问树；控件释放后恢复最小化，不激活窗口。
        if self.restore {
            // SAFETY: host 在查找时校验过归属，这里只改变显示状态。
            let _ = unsafe { ShowWindow(self.search.host, SW_SHOWMINNOACTIVE) };
            if let Some(style) = self.layered {
                // SAFETY: 复原查找前保存的扩展样式，移除临时加的 WS_EX_LAYERED。
                let _ = unsafe { SetWindowLongPtrW(self.search.host, GWL_EXSTYLE, style) };
            }
        }
    }
}

impl Controls {
    pub(super) fn find(host: HWND, pid: u32) -> Option<Self> {
        let mut search = Search {
            host,
            view: host,
            started: Instant::now(),
            visited: 0,
        };
        if !search.valid(pid) {
            return None;
        }
        if let Some(result) = search.find_playback(pid).filter(|c| c.search.valid(pid)) {
            return Some(result);
        }
        // 最小化后 CEF 不再刷新可访问树，悬停消息也显示不出播控条。先无激活地还原窗口，
        // 拿到控件后由 Controls 的 Drop 恢复最小化。还原前把窗口设为全透明（WS_EX_LAYERED +
        // alpha 0），窗口短暂还原的过程在屏幕上不可见；还原后树会保留播控条，后续探测不必再还。
        let restore = unsafe { IsIconic(host).as_bool() };
        let mut layered = None;
        if restore {
            // SAFETY: 只改扩展样式和显示状态，不激活也不移动窗口；原样式留给 Drop/失败分支复原。
            unsafe {
                let style = GetWindowLongPtrW(host, GWL_EXSTYLE);
                if (style & WS_EX_LAYERED.0 as isize) == 0 {
                    SetWindowLongPtrW(host, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
                    if SetLayeredWindowAttributes(host, COLORREF(0), 0, LWA_ALPHA).is_ok() {
                        layered = Some(style);
                    } else {
                        SetWindowLongPtrW(host, GWL_EXSTYLE, style);
                    }
                }
                let _ = ShowWindow(host, SW_SHOWNOACTIVATE);
            }
        }
        // worker 以 MTA 运行；先让 STA 客户端访问一次，促使 Chromium 异步建立可访问树。
        warm_accessibility(host);
        // 播放页在没有指针悬停时把底部播控条从树里撤下；投递移动让页面重新显示，再轮询重找。
        reveal_controls(host, pid);
        let deadline = Instant::now() + Duration::from_millis(1600);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(120));
            let mut search = Search {
                host,
                view: host,
                started: Instant::now(),
                visited: 0,
            };
            if !search.valid(pid) {
                break;
            }
            if let Some(mut result) = search.find_playback(pid).filter(|c| c.search.valid(pid)) {
                result.restore = restore;
                result.layered = layered;
                return Some(result);
            }
        }
        if restore {
            // SAFETY: 没有找到控件，立即把窗口恢复为最小化并复原扩展样式，不留在还原/透明状态。
            let _ = unsafe { ShowWindow(host, SW_SHOWMINNOACTIVE) };
            if let Some(style) = layered {
                let _ = unsafe { SetWindowLongPtrW(host, GWL_EXSTYLE, style) };
            }
        }
        None
    }

    fn button(&self, command: Command) -> Option<Button> {
        let mut likes = Vec::new();
        if command == Command::Like
            && let Some(info) = &self.song_info
            && role(&self.group) == Some(ROLE_SYSTEM_GROUPING)
        {
            // 只枚举信息组直属的普通按钮；沿用本轮上限，超时不能拿部分结果判重。
            let mut search = self.search;
            if search.expired() {
                return None;
            }
            let buttons = children(info)
                .into_iter()
                .take_while(|_| {
                    search.visited += 1;
                    !search.expired()
                })
                .filter_map(|node| {
                    let role = role(&node)?;
                    (role == ROLE_SYSTEM_PUSHBUTTON).then(|| Button {
                        label: name(&node),
                        node,
                        role,
                    })
                });
            likes = song_likes(buttons, |b| &b.label);
            if search.expired() {
                return None;
            }
        }
        if command == Command::Like {
            // 歌曲详情页的喜欢计数与 pre/pause/next 同组，没有 song_info 这一层。
            likes.extend(song_likes(self.counts.iter().cloned(), |b| &b.label));
        }
        // 新旧布局的喜欢一起判重，不能在多个候选中择一投递。
        let button = unique(self.buttons.iter().chain(&likes), command)?;
        can_invoke(button).then(|| button.clone())
    }

    pub(super) fn can(&self, command: Command) -> bool {
        self.button(command).is_some()
    }

    pub(super) fn like_state(&self) -> Like {
        self.button(Command::Like)
            .map_or(Like::Unavailable, |b| Like::Toggle(liked(&b.label)))
    }

    pub(super) fn prepare_button(
        &self,
        pid: u32,
        command: Command,
        playing: bool,
        expected_like: Option<bool>,
    ) -> Option<impl FnOnce() -> bool> {
        let button = self.button(command)?;
        // NetEaseMusic.CommandAsync：只执行同一播控组的默认动作，不发送全局媒体键。
        // 只接受与原快照含义一致的动作；旧版 like 两侧的状态都应为未知。
        if command == Command::Toggle && button.label != if playing { "pause" } else { "play" }
            || command == Command::Like && liked(&button.label) != expected_like
        {
            return None;
        }
        Some(move || {
            // SAFETY: 补读日志后再次核对按钮与窗口，只投递一次，不重试。
            can_invoke(&button)
                && self.search.valid(pid)
                && unsafe { button.node.accDoDefaultAction(&0.into()).is_ok() }
        })
    }

    // 能力探测只取命中结果；实际跳转要等调用方复核曲目和会话后，才能执行一次。
    pub(super) fn prepare_seek(mut self, pid: u32, ratio: f64) -> Option<impl FnOnce() -> bool> {
        // 与按钮查找共用同一轮遍历上限和超时。
        let host = self.search.host;
        if !can_locate_bar(host) {
            return None;
        }
        // NetEaseMusic.Find：在播控组及其上三级祖先中分别向下查找三层。
        // SAFETY: 仅查询本次查找持有的无障碍对象；控件失效即放弃。
        let bar = std::iter::successors(Some(self.group.clone()), |node| unsafe {
            node.accParent().ok()?.cast().ok()
        })
        .take(4)
        .find_map(|region| self.search.seek_bar(&region, 3))?;
        let dpi = Dpi::enter(host)?;
        let point = Bounds::read(&bar)?.point(ratio)?;
        let mut view = HWND::default();
        // SAFETY: 从具名进度条取得所属 CEF 视图，命中时另行核对进程和子窗。
        unsafe { WindowFromAccessibleObject(&bar, Some(&mut view)).ok()? };
        let hit_test = move || locate(host, pid, view, point);
        // CEF 首次命中可能只给出整页容器。沿用 WindowPeek.Wait 的间隔补查一次，绝不重发点击。
        let hit = hit_test().or_else(|| {
            std::thread::sleep(Duration::from_millis(60));
            hit_test()
        })?;
        Some(move || {
            let _dpi = dpi;
            // 复核期间窗口可能移动或出现弹层，只向仍命中原位置的子窗投递。
            can_locate_bar(host)
                && prepare_click(pid, hit).is_some_and(|click| hit_test() == Some(hit) && click())
        })
    }
}

struct Bounds {
    origin: POINT,
    width: i32,
    height: i32,
}

impl Bounds {
    fn read(node: &IAccessible) -> Option<Self> {
        let (mut p, mut w, mut h) = (POINT::default(), 0, 0);
        // SAFETY: 仅查询节点自身，拒绝无布局的控件。
        unsafe { node.accLocation(&mut p.x, &mut p.y, &mut w, &mut h, &0.into()) }.ok()?;
        (w > 4 && h > 0 && p.x > -10000).then_some(Self {
            origin: p,
            width: w,
            height: h,
        })
    }

    fn point(&self, ratio: f64) -> Option<POINT> {
        // MSAA 与 CEF 取整可相差一像素，首尾取条内最近的像素。
        let offset = (ratio * f64::from(self.width - 1)).round_ties_even() as i32;
        Some(POINT {
            x: self.origin.x.checked_add(offset.clamp(1, self.width - 2))?,
            y: self.origin.y.checked_add(self.height / 2)?,
        })
    }

    fn screen(&self, point: POINT, origin: POINT, width: i32, height: i32) -> Option<POINT> {
        // 分数缩放下 CEF 和 Win32 对边界的取整可能不同。允许两像素误差，
        // 从文档原点量距离，换算后以实际客户区原点定位；仍拒绝错位或非等比重排。
        let x = point.x.checked_sub(self.origin.x)?;
        let y = point.y.checked_sub(self.origin.y)?;
        let scale = f64::from(width) / f64::from(self.width);
        if origin.x.abs_diff(self.origin.x) > 2
            || origin.y.abs_diff(self.origin.y) > 2
            || !(0..self.width).contains(&x)
            || !(0..self.height).contains(&y)
            || width <= 4
            || height <= 0
            || (scale * f64::from(self.height) - f64::from(height)).abs() > 2.
        {
            return None;
        }
        let scaled = |v| (f64::from(v) * scale).round() as i32;
        Some(POINT {
            x: origin.x.checked_add(scaled(x))?,
            y: origin.y.checked_add(scaled(y))?,
        })
    }
}

// 移植时收紧投递边界：弹层或重排可能覆盖刚刚定位的进度条，实际命中仍须属于它。
fn hits_bar(window: HWND, point: POINT) -> Option<bool> {
    // SAFETY: 命中结果必须是 CEF 控件本身或它的子节点，拒绝空值和整数子项。
    unsafe {
        let hit = document(window)?.accHitTest(point.x, point.y).ok()?;
        let node: IAccessible = IDispatch::try_from(&hit).ok()?.cast().ok()?;
        Some(name(&node) == SEEK_BAR || name(&node.accParent().ok()?.cast().ok()?) == SEEK_BAR)
    }
}

// WindowPeek.PostClick：沿播放器自身的子窗逐级命中，不依赖桌面前台窗口或移动系统鼠标。
fn locate(host: HWND, pid: u32, view: HWND, point: POINT) -> Option<(HWND, LPARAM)> {
    let mut target = host;
    // SAFETY: 每层重新验证窗口归属和客户区，窗口销毁、换布局或遮挡到其他进程时拒绝投递。
    unsafe {
        if !can_locate_bar(host) || !owns(view, pid) || !IsChild(host, view).as_bool() {
            return None;
        }
        // 渲染子窗也可能保留旧尺寸。只对齐铺满主窗的 CEF 文档，MSAA 命中仍用原坐标。
        let doc = Bounds::read(&document(view)?)?;
        let mut origin = POINT::default();
        if !ClientToScreen(host, &mut origin).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetClientRect(host, &mut rect).ok()?;
        let screen = doc.screen(point, origin, rect.right, rect.bottom)?;
        for _ in 0..8 {
            let mut pt = screen;
            if !owns(target, pid) || !ScreenToClient(target, &mut pt).as_bool() {
                return None;
            }
            // 超出客户区时返回 NULL；返回自身才表示已命中最深子窗。
            let child = ChildWindowFromPointEx(target, pt, CWP_SKIPINVISIBLE);
            if child == target {
                if target == host
                    || !(0..=32767).contains(&pt.x)
                    || !(0..=32767).contains(&pt.y)
                    || hits_bar(target, point) != Some(true)
                {
                    return None;
                }
                let at = LPARAM(((pt.y << 16) | pt.x) as isize);
                return Some((target, at));
            }
            target = child;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unambiguous_playback_group_can_offer_like() {
        let group = |labels: &[&str]| {
            labels
                .iter()
                .filter_map(|name| Some((action(name)?, ())))
                .collect::<Vec<_>>()
        };
        let buttons = group(&["pre", "pause", "next", "like"]);
        assert!(playback_group(&buttons));
        assert!(unique(&buttons, Command::Like).is_some());
        assert!(!playback_group(&group(&["pre", "play", "like"])));
        assert!(!playback_group(&group(&["pre", "play", "pause", "next"])));
        for names in [
            ["pre", "play", "next", "like", "like"],
            ["pre", "play", "next", "unlike", "liked"],
        ] {
            let buttons = group(&names);
            assert!(playback_group(&buttons));
            assert!(unique(&buttons, Command::Like).is_none());
        }
        use windows::Win32::System::Variant::VARIANT;
        assert_eq!(msaa_number(&VARIANT::from(0)), Some(0));
        for state in [VARIANT::from(-1), VARIANT::default(), VARIANT::from("0")] {
            assert!(msaa_number(&state).is_none());
        }
    }

    #[test]
    fn song_info_only_accepts_an_exact_like_counter() {
        for (like, comment, lit) in [
            ("like_number 10w+", "comment_number 1w+", false),
            ("like_number 999+", "comment_number 78", false),
            ("likenumber_red 999+", "comment_number 1w+", true),
            ("like_number 0", "comment_number", false),
            ("like_number", "comment_number 0", false),
            ("likenumber_red", "comment_number", true),
        ] {
            let matches = song_likes([like, comment, "collect", "like"], |s| s);
            assert_eq!(matches, [(Command::Like, like)]);
            assert_eq!(liked(like), Some(lit));
            assert_eq!(action(like), None);
        }
        assert!(song_likes(["like_number 999+", "collect"], |s| s).is_empty());
        for label in [
            "like",
            "collect",
            "comment_number 1w+",
            "unlike_number 2",
            "like_number_more",
            "like_number ",
            "like_number  2",
            "like_number w+",
            "like_number 1++",
            "like_number 1w+ collect",
            "likenumber_red_more",
            "likenumber_red 1w+ collect",
        ] {
            assert_eq!(liked(label), None, "{label}");
        }
        assert_eq!(action("collect"), None);
    }

    #[test]
    fn like_must_be_unique_across_both_layouts() {
        let direct = ["pre", "pause", "next", "collect"]
            .into_iter()
            .filter_map(|name| Some((action(name)?, name)))
            .collect::<Vec<_>>();
        let song = song_likes(["like_number 10w+", "comment_number 1w+"], |s| s);
        assert!(playback_group(&direct));
        assert_eq!(
            unique(direct.iter().chain(&song), Command::Like),
            Some(&"like_number 10w+")
        );
        let both = direct.iter().chain(&song).chain(&[(Command::Like, "like")]);
        assert!(unique(both.clone(), Command::Like).is_none());
        assert_eq!(unique(both, Command::Toggle), Some(&"pause"));
        let duplicate = song_likes(
            ["like_number", "comment_number 78", "likenumber_red 999+"],
            |s| s,
        );
        assert!(unique(&duplicate, Command::Like).is_none());
    }

    #[test]
    #[ignore]
    fn live_controls_minimized() {
        let _apt = Apartment::init(windows::Win32::System::Com::COINIT_MULTITHREADED).unwrap();
        let host = window().expect("netease window");
        let pid = owner(host);
        println!("iconic before: {}", unsafe { IsIconic(host).as_bool() });
        unsafe {
            let _ = ShowWindow(host, SW_SHOWMINNOACTIVE);
        }
        std::thread::sleep(Duration::from_millis(300));
        println!("iconic after min: {}", unsafe { IsIconic(host).as_bool() });
        let t = Instant::now();
        let first = Controls::find(host, pid);
        println!(
            "find took {:?}, found {}, iconic now {}",
            t.elapsed(),
            first.is_some(),
            unsafe { IsIconic(host).as_bool() }
        );
        if let Some(c) = &first {
            for cmd in [
                Command::Previous,
                Command::Toggle,
                Command::Next,
                Command::Like,
            ] {
                println!("  {:?} can={}", cmd, c.can(cmd));
            }
            println!("  like={:?}", c.like_state());
        }
        drop(first);
        println!("after drop iconic: {}", unsafe { IsIconic(host).as_bool() });
        let t = Instant::now();
        let second = Controls::find(host, pid);
        println!(
            "second find took {:?}, found {}, iconic {}",
            t.elapsed(),
            second.is_some(),
            unsafe { IsIconic(host).as_bool() }
        );
        if let Some(c) = &second {
            for cmd in [
                Command::Previous,
                Command::Toggle,
                Command::Next,
                Command::Like,
            ] {
                println!("  {:?} can={}", cmd, c.can(cmd));
            }
            println!("  like={:?}", c.like_state());
        }
        drop(second);
        let _ = unsafe { ShowWindow(host, SW_SHOWNOACTIVATE) };
    }

    #[test]
    fn portable_identity_requires_the_full_image_and_a_single_related_window() {
        let expected = HSTRING::from(r"C:\便携版\cloudmusic.exe");
        let same = HSTRING::from(r"c:\便携版\CloudMusic.EXE");
        let other = HSTRING::from(r"D:\便携版\cloudmusic.exe");
        assert!(same_path(&same, &expected));
        assert!(!same_path(&other, &expected));
        let pid = std::process::id();
        assert!(process(pid, "cloudmusic.exe", None).is_none());
        assert!(process(pid, "cloudmusic.exe", Some(&expected)).is_none());
        // 用测试自身的映像验证真实的路径、父 PID 查询和旧日志拒绝边界。
        let exe = HSTRING::from(std::env::current_exe().unwrap().as_path());
        let client = Client::open(pid, Some(&exe)).unwrap();
        assert!(client.matches_path(&exe.to_string_lossy().replace('\\', "/")));
        assert!(!client.matches_path(&other.to_string_lossy()));
        assert!(client.matches(pid, now()));
        assert!(!client.matches(pid, client.started - 1.));
        assert!(!client.matches(0, now()));
        let find = |owners: &[u32], parent| {
            unique_window(owners.iter().map(|&pid| (HWND::default(), pid)), 77, parent)
                .map(|(_, pid)| pid)
        };
        assert_eq!(find(&[66, 77], None), Some(77));
        assert_eq!(find(&[66], None), None);
        assert_eq!(find(&[99, 66], Some(66)), Some(66));
        assert_eq!(find(&[77, 66], Some(66)), None);
        assert_eq!(find(&[77, 77], Some(66)), None);
        assert_eq!(find(&[99], Some(66)), None);
    }

    #[test]
    fn seek_points_stay_in_the_bar_on_a_negative_origin_monitor() {
        let bar = Bounds {
            origin: POINT { x: -1500, y: -101 },
            width: 1001,
            height: 5,
        };
        for (ratio, x) in [(0., -1499), (0.2, -1300), (0.7, -800), (1., -501)] {
            assert_eq!(bar.point(ratio), Some(POINT { x, y: -99 }));
        }
    }

    #[test]
    fn cef_maps_the_accessible_viewport_to_window_pixels_after_a_scale_change() {
        let doc = Bounds {
            origin: POINT { x: 501, y: 102 },
            width: 705,
            height: 502,
        };
        let point = POINT { x: 853, y: 522 };
        assert_eq!(
            doc.screen(point, doc.origin, 1057, 752),
            Some(POINT { x: 1029, y: 732 })
        );
        assert_eq!(doc.screen(point, doc.origin, 705, 502), Some(point));
        assert_eq!(
            doc.screen(point, doc.origin, 1057, 502),
            None,
            "重排中不能错点"
        );
        assert_eq!(
            doc.screen(POINT { x: 500, y: 522 }, doc.origin, 705, 502),
            None
        );
    }

    #[test]
    fn fractional_dpi_rounding_keeps_the_seek_bar_aligned_to_the_client() {
        let doc = Bounds {
            origin: POINT { x: 733, y: 183 },
            width: 1587,
            height: 1128,
        };
        let point = POINT { x: 1526, y: 1188 };
        let origin = POINT { x: 734, y: 183 };
        assert_eq!(
            doc.screen(point, origin, 1586, 1128),
            Some(POINT { x: 1527, y: 1187 })
        );
        assert_eq!(
            doc.screen(point, POINT { x: 734, y: 190 }, 1586, 1128),
            None
        );
    }
}
