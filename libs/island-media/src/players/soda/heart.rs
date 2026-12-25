//! 汽水 4.0：从 Chromium 当前播放区读取歌曲和红心，操作只走按钮自身的默认动作。
use crate::{
    media::{SystemControl, Track, changed},
    players::{
        Like,
        accessible::{document, msaa_number, name, read_children, role},
        window,
    },
    runtime::Event,
};
use std::{
    cell::OnceCell,
    ffi::c_void,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            CreateBitmap, CreateCompatibleDC, DeleteDC, GetPixel, MONITOR_DEFAULTTONULL,
            MonitorFromWindow, SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        System::Com::IServiceProvider,
        UI::{
            Accessibility::{
                IAccessible, IAccessible_Vtbl, ROLE_SYSTEM_DOCUMENT, ROLE_SYSTEM_LINK,
                ROLE_SYSTEM_PANE, ROLE_SYSTEM_STATICTEXT,
            },
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                FindWindowExW, GetForegroundWindow, GetWindowRect, IsHungAppWindow, IsWindowVisible,
            },
        },
    },
    core::{BSTR, GUID, HRESULT, IUnknown, Interface, Owned, Result, w},
};

// Windows SDK 未投影 IAccessible2。按官方 IDL 保留 IAccessible 基表及 attributes 前的 17 项。
#[repr(C)]
struct Ia2Vtable {
    base: IAccessible_Vtbl,
    unused: [usize; 17],
    attributes: unsafe extern "system" fn(*mut c_void, *mut BSTR) -> HRESULT,
}

#[repr(transparent)]
#[derive(Clone)]
struct Ia2(IUnknown);

// SAFETY: IID、继承关系与 IAccessible2::get_attributes 的 COM ABI 一致。
unsafe impl Interface for Ia2 {
    type Vtable = Ia2Vtable;
    const IID: GUID = GUID::from_u128(0xe89f726e_c4f4_4c19_bb19_b647d7fa8478);
}

fn classes(node: &IAccessible) -> Option<String> {
    // SAFETY: 只对 QueryService 返回的指定接口调用，BSTR 和 COM 引用在读取线程释放。
    let mut text = BSTR::default();
    unsafe {
        let service = node.cast::<IServiceProvider>().ok()?;
        let ia2: Ia2 = service.QueryService(&IAccessible::IID).ok()?;
        (ia2.vtable().attributes)(ia2.as_raw(), &mut text)
            .ok()
            .ok()?;
    }
    let attributes = text.to_string();
    Some(
        attributes
            .split(';')
            .find_map(|s| s.strip_prefix("class:"))
            .unwrap_or_default()
            .to_owned(),
    )
}

struct Scan<'a> {
    deadline: Instant,
    stop: Option<&'a Event>,
}

impl Scan<'_> {
    fn check(&self) -> Option<()> {
        (Instant::now() < self.deadline && !self.stop.is_some_and(Event::signaled)).then_some(())
    }
}

struct Node<'a> {
    acc: IAccessible,
    css: OnceCell<Option<String>>,
    scan: &'a Scan<'a>,
    items: OnceCell<Option<Vec<Node<'a>>>>,
}

fn unique<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

impl<'a> Node<'a> {
    fn new(acc: IAccessible, scan: &'a Scan) -> Option<Self> {
        scan.check()?;
        Some(Self {
            css: OnceCell::new(),
            acc,
            scan,
            items: OnceCell::new(),
        })
    }

    fn checked_has(&self, class: &str) -> Option<bool> {
        // 原生包装层、文本节点不一定支持 IA2；只有按类名查找时才跨进程读属性。
        let css = self
            .css
            .get_or_init(|| {
                self.scan.check()?;
                classes(&self.acc)
            })
            .as_ref()?;
        Some(css.split_ascii_whitespace().any(|s| s == class))
    }

    fn has(&self, class: &str) -> bool {
        self.checked_has(class).unwrap_or(false)
    }

    fn children(&self) -> Option<&[Self]> {
        self.scan.check()?;
        self.items
            .get_or_init(|| {
                // SAFETY: 只枚举当前层。不能跳过坏节点，否则图标顺序、按钮唯一性都不可信。
                let count = unsafe { self.acc.accChildCount() }.ok()?;
                if !(0..=32).contains(&count) {
                    return None;
                }
                let nodes = read_children(&self.acc, count as usize);
                if nodes.len() != count as usize {
                    return None;
                }
                nodes
                    .into_iter()
                    .map(|acc| Self::new(acc, self.scan))
                    .collect()
            })
            .as_deref()
    }

    fn child(&self, class: &str) -> Option<&Self> {
        unique(self.children()?.iter().filter(|n| n.has(class)))
    }

    fn path(&self, classes: &[&str]) -> Option<&Self> {
        classes
            .iter()
            .try_fold(self, |parent, class| parent.child(class))
    }

    fn icons(&self) -> Option<bool> {
        let [solid, outline] = self.children()? else {
            return None;
        };
        if !solid.has("icon") || !outline.has("icon") {
            return None;
        }
        icon_state(solid.has("show"), outline.has("show"))
    }
}

fn icon_state(solid: bool, outline: bool) -> Option<bool> {
    // 两个 SVG 同时显示或隐藏是动画中间帧。
    (solid != outline).then_some(solid)
}

pub(in crate::players) fn host() -> Option<HWND> {
    // SAFETY: 同名多主窗无法确定 SMTC 所属实例，不任选其中一个。
    unsafe {
        let first = FindWindowExW(None, None, w!("Chrome_WidgetWin_1"), w!("汽水音乐")).ok()?;
        FindWindowExW(None, Some(first), w!("Chrome_WidgetWin_1"), w!("汽水音乐"))
            .is_err()
            .then_some(first)
    }
}

pub(in crate::players) fn foreground(pid: u32) -> bool {
    // SAFETY: 仅核对前台窗口归属，不切换焦点。
    window::owns(unsafe { GetForegroundWindow() }, pid)
}

fn renderer(host: HWND, pid: u32) -> Option<HWND> {
    // SAFETY: 只访问同进程唯一的文档窗口，登录弹窗或重建期间不投递。
    unsafe {
        let class = w!("Chrome_RenderWidgetHostHWND");
        if !window::owns(host, pid)
            || !IsWindowEnabled(host).as_bool()
            || IsHungAppWindow(host).as_bool()
        {
            return None;
        }
        // 汽水 4.0 有时只留下 D3D 子窗，网页仍在主窗自己的无障碍树中。
        let Ok(view) = FindWindowExW(Some(host), None, class, None) else {
            return Some(host);
        };
        (window::owns(view, pid)
            && !IsHungAppWindow(view).as_bool()
            && FindWindowExW(Some(host), Some(view), class, None).is_err())
        .then_some(view)
    }
}

fn mini_state(pid: u32, track: &Track, scan: &Scan) -> Option<Option<bool>> {
    let caption = format!("{}-{}", track.title.trim(), track.artist.trim());
    let mut last = None;
    let mut found = None;
    for _ in 0..128 {
        scan.check()?;
        // SAFETY: 在查询文档前检查进程，跳过有标题的主窗。
        let Ok(h) = (unsafe { FindWindowExW(None, last, w!("Chrome_WidgetWin_1"), w!("")) }) else {
            return Some(found);
        };
        last = Some(h);
        // 4.0 会把浮窗移到屏幕下方，WS_VISIBLE 仍为真，SVG 却不再更新。
        // SAFETY: 在播放器的 DPI 上下文核对实际显示器，兼容负坐标的副屏。
        if !window::owns(h, pid) || !window::can_locate_bar(h) {
            continue;
        }
        let _dpi = window::Dpi::enter(h)?;
        if !unsafe { IsWindowVisible(h) }.as_bool()
            || unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONULL) }.is_invalid()
        {
            continue;
        }
        let Some(view) = renderer(h, pid) else {
            continue;
        };
        let Some(root) = document(view).and_then(|n| Node::new(n, scan)) else {
            continue;
        };
        let Some(container) = root
            .web_document()
            .and_then(|n| n.children()?.first()?.child("container"))
        else {
            continue;
        };
        let Some(title) = container.path(&["main-wrapper", "title"]) else {
            continue;
        };
        let [text] = title.children()? else { continue };
        if name(&text.acc).trim() == caption {
            if found.is_some() {
                return None;
            }
            found = Some(container.child("collect-button")?.icons()?);
        }
    }
    None
}

fn sprite_color(rgb: u32) -> Option<bool> {
    let [r, g, b, _] = rgb.to_le_bytes();
    // 兼容客户端的亮红和合成后的深红（#E0214F），仍须通过双瓣、中心和背景校验。
    if r >= 220 && g <= 45 && (75..=115).contains(&b) {
        Some(true)
    } else if r >= 245 && g >= 245 && b >= 245 && rgb != u32::MAX {
        Some(false)
    } else {
        None
    }
}

fn sprite(host: HWND, button: &IAccessible) -> Option<bool> {
    // SAFETY: 隐藏和最小化时没有可靠的窗口像素。
    if !unsafe { IsWindowVisible(host) }.as_bool() || !window::can_locate_bar(host) {
        return None;
    }
    let _dpi = window::Dpi::enter(host)?;
    let mut rect = RECT::default();
    let (mut x, mut y, mut width, mut height) = (0, 0, 0, 0);
    // SAFETY: 展开页红心是精灵图，只采样已定位的按钮，不从桌面或遮住播放器的窗口取色。
    unsafe {
        button
            .accLocation(&mut x, &mut y, &mut width, &mut height, &0.into())
            .ok()?;
        GetWindowRect(host, &mut rect).ok()?;
        if !(12..=256).contains(&width)
            || !(12..=256).contains(&height)
            || x < rect.left
            || y < rect.top
            || x.checked_add(width)? > rect.right
            || y.checked_add(height)? > rect.bottom
        {
            return None;
        }
        x = x.checked_sub(rect.left)?;
        y = y.checked_sub(rect.top)?;
        let (w, h) = (x.checked_add(width)?, y.checked_add(height)?);
        if i64::from(w) * i64::from(h) > 12_000_000 {
            return None;
        }
        let bitmap = Owned::new(CreateBitmap(w, h, 1, 32, None));
        if bitmap.is_invalid() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let old = SelectObject(dc, (*bitmap).into());
        let pixels = (!old.is_invalid() && PrintWindow(host, dc, PRINT_WINDOW_FLAGS(2)).as_bool())
            .then(|| {
                [(31, 37), (50, 50), (69, 37), (10, 88), (90, 88)].map(|(i, j)| {
                    sprite_color(GetPixel(dc, x + width * i / 100, y + height * j / 100).0)
                })
            });
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let [left, center, right, a, b] = pixels?;
        // 双瓣与中心必须同色，两角排除纯色背景和遮罩。
        (left == center && right == center && a != center && b != center).then_some(center?)
    }
}

struct Heart {
    button: IAccessible,
    host: HWND,
    view: HWND,
    liked: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SodaReceipt {
    Before(bool),
    Stale(bool),
    Waiting(bool),
    Confirmed,
}

impl SodaReceipt {
    fn observe(&mut self, toast: Option<bool>) {
        // 4.0 隐藏提示后仍保留文案。点击前已存在的目标提示必须先消失，再出现才算本次回执。
        *self = match *self {
            Self::Before(target) if toast == Some(target) => Self::Stale(target),
            Self::Before(target) => Self::Waiting(target),
            Self::Stale(target) if toast != Some(target) => Self::Waiting(target),
            Self::Waiting(target) if toast == Some(target) => Self::Confirmed,
            phase => phase,
        };
    }
}

fn actionable(button: &IAccessible) -> bool {
    // SAFETY: 只接受控件本身的 click，不能把子项的 click ancestor 当成按钮。
    unsafe {
        button
            .get_accState(&0.into())
            .is_ok_and(|v| msaa_number(&v).is_some_and(|s| s & 1 == 0))
            && button
                .get_accDefaultAction(&0.into())
                .is_ok_and(|v| v == "click")
    }
}

fn matches_artists(expected: &str, credits: &[String]) -> bool {
    !credits.is_empty()
        && credits.iter().all(|s| !s.trim().is_empty())
        && (expected.trim() == credits.join(", ")
            || expected
                .split(['/', '、', ',', '，', '&'])
                .map(str::trim)
                .eq(credits.iter().map(String::as_str)))
}

impl Node<'_> {
    fn web_document(&self) -> Option<&Self> {
        // 原生 View 下 WebView 与网页文档是兄弟节点，不沿首子项盲走，也不进入页面内容。
        let mut pending = vec![self];
        let mut found = None;
        for _ in 0..32 {
            let Some(node) = pending.pop() else {
                return found;
            };
            match role(&node.acc)? {
                ROLE_SYSTEM_PANE => pending.extend(node.children()?),
                ROLE_SYSTEM_DOCUMENT if found.is_none() => found = Some(node),
                ROLE_SYSTEM_DOCUMENT => return None,
                _ => {}
            }
        }
        None
    }

    fn receipt(&self, depth: u8) -> Option<bool> {
        if role(&self.acc) == Some(ROLE_SYSTEM_STATICTEXT) {
            return match name(&self.acc).trim() {
                "已添加到“我喜欢的音乐”" => Some(true),
                "已取消喜欢" => Some(false),
                _ => None,
            };
        }
        let next = depth.checked_sub(1)?;
        unique(self.children()?.iter().filter_map(|n| n.receipt(next)))
    }

    fn layout(&self) -> Option<&Self> {
        let mut layout = self.web_document()?;
        // 只沿文档包装层进入播放区，不遍历歌曲列表、推荐和滚动歌词。
        for _ in 0..6 {
            if layout.child("bottom-player").is_some() {
                return Some(layout);
            }
            layout = layout.children()?.first()?;
        }
        None
    }

    fn song(&self) -> Option<(&Self, String, Vec<String>)> {
        let footer = self.child("bottom-player")?;
        let first = self.children()?.first()?;
        // 登录遮罩和歌曲按钮必须能完整判定，不能把读取失败当作不存在。
        for node in self.children()?.iter().chain(first.children()?) {
            if node.checked_has("douyin_login_new_class")? {
                return None;
            }
        }
        let expanded = footer.has("is-player");
        let holder = if expanded {
            self.path(&[
                "page",
                "page-content",
                "fullscreen-player",
                "player-box",
                "container",
            ])?
        } else {
            footer.child("track")?
        };
        let row = holder.path(&["marquee", "content"])?;
        let (title, artists) = if expanded {
            (
                unique(
                    row.children()?
                        .iter()
                        .filter(|n| role(&n.acc) == Some(ROLE_SYSTEM_STATICTEXT)),
                )?,
                holder.child("artists")?,
            )
        } else {
            (row.child("title")?, row.child("desc")?)
        };
        let credits = artists
            .children()?
            .iter()
            .filter(|n| n.has("artist-link"))
            .map(|n| {
                (role(&n.acc) == Some(ROLE_SYSTEM_LINK)).then(|| name(&n.acc).trim().to_owned())
            })
            .collect::<Option<Vec<_>>>()?;
        Some((holder, name(&title.acc).trim().to_owned(), credits))
    }
}

impl Heart {
    fn find(
        pid: u32,
        track: &Track,
        stop: Option<&Event>,
        receipt: Option<&mut SodaReceipt>,
    ) -> Option<Self> {
        if track.title.trim().is_empty() || track.artist.trim().is_empty() {
            return None;
        }
        let scan = Scan {
            // 4.0 可能需要跨两个无障碍文档；高负载下单个文档就可能耗尽原来的 900 ms。
            deadline: Instant::now() + Duration::from_millis(1800),
            stop,
        };
        let host = host()?;
        let view = renderer(host, pid)?;
        let root = Node::new(document(view)?, &scan)?;
        let layout = root.layout()?;
        let (holder, title, credits) = layout.song()?;
        if title != track.title.trim() || !matches_artists(&track.artist, &credits) {
            return None;
        }
        // 歌手关注是 collect-artist，不能用 collect 前缀或任意红色图标定位。
        let mut button = None;
        for group in holder.children()? {
            if !group.checked_has("button")? {
                continue;
            }
            for n in group.children()? {
                if n.checked_has("collect-root")? && button.replace(n).is_some() {
                    return None;
                }
            }
        }
        let heart = button?;
        // 普通刷新不读提示区。等待网络回执时跳过截图，避免把乐观动画当成已成功。
        let mut read_icon = true;
        if let Some(phase) = receipt
            && *phase != SodaReceipt::Confirmed
        {
            let before = matches!(phase, SodaReceipt::Before(_));
            phase.observe(unique(
                layout
                    .children()?
                    .iter()
                    .filter(|n| n.has("toast") || n.has("toast-container"))
                    // 被遮挡时退出动画会长时间停住，这时出现的文案仍属于上一次操作。
                    .filter(|n| !n.has("list-leave-active"))
                    .filter_map(|n| n.receipt(3)),
            ));
            read_icon = before || *phase == SodaReceipt::Confirmed;
        }
        let liked = if !read_icon {
            None
        } else if let Some(icons) = heart.child("container") {
            icons.icons()
        } else {
            heart.path(&["collect-container", "collect-heart"])?;
            // 前台主窗渲染实时；切到后台后精灵图可能冻结，此时先读屏幕上的同曲浮窗。
            // SAFETY: 只比对前台句柄，不切换焦点。图标过渡中或多窗冲突时等下一轮。
            if unsafe { GetForegroundWindow() } == host {
                sprite(host, &heart.acc)
            } else {
                mini_state(pid, track, &scan)?.or_else(|| sprite(host, &heart.acc))
            }
        };
        scan.check()?;
        Some(Self {
            button: heart.acc.clone(),
            host,
            view,
            liked,
        })
    }

    fn current(&self, pid: u32) -> bool {
        host() == Some(self.host)
            && renderer(self.host, pid) == Some(self.view)
            && actionable(&self.button)
    }
}

pub(in crate::players) fn probe(
    pid: u32,
    track: &Track,
    stop: Option<&Event>,
    receipt: Option<&mut SodaReceipt>,
) -> Like {
    let mut next = receipt.as_deref().copied();
    let Some(heart) = Heart::find(pid, track, stop, next.as_mut()).filter(|h| h.current(pid))
    else {
        return Like::Unavailable;
    };
    // 窗口重建或读取失败时丢弃这轮结果，不能凭它清除旧提示。
    if let (Some(phase), Some(next)) = (receipt, next) {
        *phase = next;
    }
    match (heart.liked, next) {
        (Some(v), _) => Like::Toggle(Some(v)),
        (None, Some(SodaReceipt::Waiting(target) | SodaReceipt::Stale(target))) => {
            Like::Pending(Some(!target))
        }
        _ => Like::Unavailable,
    }
}

pub(in crate::players) fn toggle(
    target: &window::Target,
    system: SystemControl<'_>,
) -> Result<bool> {
    let (track, sample) = system.read_local()?;
    if sample.duration != target.duration {
        return Err(changed());
    }
    let liked = system.target.liked.ok_or_else(changed)?;
    let mut receipt = SodaReceipt::Before(!liked);
    let Some(heart) = Heart::find(target.pid, &track, system.wait.stop, Some(&mut receipt)) else {
        return Ok(false);
    };
    // 系统歌词逐句变化，不用原始标题事件取消动作；重读还原后的曲目和时间轴。
    if heart.liked != Some(liked)
        || system.read_local()?.1.duration != target.duration
        || !window::alive(&target.process)
        || !heart.current(target.pid)
    {
        return Err(changed());
    }
    system.wait.check()?;
    // SAFETY: 只操作本轮确认的同进程歌曲按钮，失败不重发。
    unsafe { heart.button.accDoDefaultAction(&0.into()) }?;
    *system.follow = crate::watch::Follow::Soda(receipt);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retained_toast_cannot_confirm_a_new_toggle() {
        for target in [true, false] {
            let mut phase = SodaReceipt::Before(target);
            phase.observe(Some(target));
            phase.observe(Some(target));
            assert_eq!(phase, SodaReceipt::Stale(target));
            phase.observe(None);
            assert_eq!(phase, SodaReceipt::Waiting(target));
            phase.observe(Some(target));
            assert_eq!(phase, SodaReceipt::Confirmed);
        }
    }

    #[test]
    fn heart_requires_a_stable_icon_and_matching_artist_credits() {
        assert_eq!(icon_state(true, false), Some(true));
        assert_eq!(icon_state(false, true), Some(false));
        assert_eq!(icon_state(false, false), None);
        assert_eq!(icon_state(true, true), None);
        assert_eq!(sprite_color(0x6400ff), Some(true));
        assert_eq!(sprite_color(0x4f21e0), Some(true));
        assert_eq!(sprite_color(0xffffff), Some(false));
        assert_eq!(sprite_color(u32::MAX), None);
        assert_eq!(sprite_color(0), None);
        let credits = ["甲".to_owned(), "乙".to_owned()];
        assert!(matches_artists("甲 / 乙", &credits));
        assert!(!matches_artists("甲", &credits));
        assert!(!matches_artists("乙, 甲", &credits));
    }
}
