//! QQ 音乐底栏定位参考 Melos 的 QQMusicProgress.cs、QQMusicFooterReader.cs。
//! 参考 ClearDesk 的 QQMusicSeek.cs（MIT，Copyright (c) 2026 visual-life）。
//! https://github.com/visual-life/ClearDesk/blob/main/src/QQMusicSeek.cs
use crate::players::window::{Dpi, can_locate_bar, owns, prepare_click};
use crate::runtime::Event;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    UI::{
        Accessibility::{
            CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
            IUIAutomationElement, IUIAutomationInvokePattern,
            IUIAutomationLegacyIAccessiblePattern, TreeScope_Children, TreeScope_Descendants,
            UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId as BUTTON, UIA_CONTROLTYPE_ID,
            UIA_ControlTypePropertyId, UIA_CustomControlTypeId as CUSTOM,
            UIA_GroupControlTypeId as GROUP, UIA_InvokePatternId, UIA_IsEnabledPropertyId,
            UIA_IsInvokePatternAvailablePropertyId,
            UIA_IsLegacyIAccessiblePatternAvailablePropertyId, UIA_IsOffscreenPropertyId,
            UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_PaneControlTypeId as PANE,
            UIA_ProcessIdPropertyId, UIA_SliderControlTypeId as SLIDER,
            UIA_TextControlTypeId as TEXT, UIA_WindowControlTypeId as WINDOW,
        },
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            CWP_SKIPINVISIBLE, ChildWindowFromPointEx, GetClientRect, IsWindowVisible,
            SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_NULL,
        },
    },
};

fn clock(text: &str) -> Option<u32> {
    fn number(s: &str, max: u32) -> Option<u32> {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok().filter(|&n| n <= max)
    }
    let (prefix, seconds) = text.trim().rsplit_once(':')?;
    if seconds.len() != 2 {
        return None;
    }
    // 长音频也可能只显示累计分钟；有小时字段时分钟不能进位。
    let minutes = match prefix.split_once(':') {
        Some((h, m)) => number(h, 24)? * 60 + number(m, 59)?,
        None => number(prefix, 1440)?,
    };
    Some(minutes * 60 + number(seconds, 59)?)
}

fn matches_duration(text: &str, duration: f64) -> bool {
    // 不同版本按截断或四舍五入显示整秒，不能笼统放宽到前后各一秒。
    duration.is_finite()
        && duration > 0.
        && clock(text)
            .is_some_and(|s| f64::from(s) == duration.floor() || f64::from(s) == duration.round())
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    origin: POINT,
    width: i32,
    height: i32,
    dpi: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    point: POINT,
    pub step: f64,
    pub landing: f64,
}

impl Layout {
    fn read(host: HWND, pid: u32) -> Option<Self> {
        let mut origin = POINT::default();
        let mut rect = RECT::default();
        // SAFETY: 在 TXGui 的 DPI 上下文读取客户区，移动、缩放、隐藏或更换窗口都使旧坐标失效。
        unsafe {
            if !owns(host, pid) || !IsWindowVisible(host).as_bool() || !can_locate_bar(host) {
                return None;
            }
            GetClientRect(host, &mut rect).ok()?;
            let dpi = GetDpiForWindow(host);
            (rect.right > 0
                && rect.bottom > 0
                && dpi > 0
                && ClientToScreen(host, &mut origin).as_bool())
            .then_some(Self {
                origin,
                width: rect.right,
                height: rect.bottom,
                dpi,
            })
        }
    }

    fn client(&self, r: RECT) -> Option<RECT> {
        // UIA 返回屏幕坐标，副屏原点可为负。异常的提供方矩形不能回绕到客户区内。
        Some(RECT {
            left: r.left.checked_sub(self.origin.x)?,
            top: r.top.checked_sub(self.origin.y)?,
            right: r.right.checked_sub(self.origin.x)?,
            bottom: r.bottom.checked_sub(self.origin.y)?,
        })
    }

    fn dock(&self, r: RECT) -> bool {
        // 只向下查覆盖底部的宽容器，排除侧栏和底栏上方的歌曲列表。
        let w = f64::from(r.right) - f64::from(r.left);
        let h = f64::from(r.bottom) - f64::from(r.top);
        w >= 100.
            && h > 5.
            && f64::from(r.bottom) >= f64::from(self.height) * 0.9
            && r.top < self.height
            && (h < f64::from(self.height) * 0.5 || w >= f64::from(self.width) * 0.35)
    }

    fn inside(&self, r: RECT) -> bool {
        0 <= r.left
            && r.left < r.right
            && r.right <= self.width
            && 0 <= r.top
            && r.top < r.bottom
            && r.bottom <= self.height
    }

    fn song_row(&self, row: [RECT; 4]) -> bool {
        let [cover, heart, comment, more] = row;
        let p = center(heart);
        // 只认底栏左侧封面旁的同排三键。QQ 的按钮边缘略有交叠，但不能盖住相邻中心。
        row.iter()
            .all(|&r| self.inside(r) && (r.top..r.bottom).contains(&p.y))
            && cover.top < heart.top
            && [comment, more]
                .iter()
                .all(|r| r.top == heart.top && r.bottom == heart.bottom)
            && row.windows(2).all(|pair| {
                let (left, right) = (pair[0], pair[1]);
                center(left).x < right.left
                    && left.right <= center(right).x
                    && right.left - left.right <= (left.right - left.left) / 2
            })
            && p.x < self.width / 2
            && f64::from(p.y) >= f64::from(self.height) * 0.9
            && p.x <= i32::from(i16::MAX)
            && p.y <= i32::from(i16::MAX)
    }

    fn brackets(&self, first: RECT, last: RECT) -> bool {
        self.inside(first)
            && self.inside(last)
            && last.left - first.right >= 100
            && first.top.max(last.top) < first.bottom.min(last.bottom)
            && f64::from(last.bottom) >= f64::from(self.height) * 0.75
    }

    // QQ 22.92 实测按逻辑像素命中：两端各留 5 DIP，首尾圆心都算一个刻度。
    // 例如 150% 下 288 像素宽的条实际只有 181 个间隔，先量化再换回客户区坐标。
    fn steps(&self, width: i32) -> f64 {
        (f64::from(width) * 96. / f64::from(self.dpi)).round() - 11.
    }

    fn point(&self, first: RECT, bar: RECT, last: RECT, ratio: f64, duration: f64) -> Option<Hit> {
        let row = (f64::from(bar.top) + f64::from(bar.bottom)) * 0.5;
        if !self.brackets(first, last)
            || !self.inside(bar)
            || !(0.0..=1.0).contains(&ratio)
            || bar.left < first.right
            || bar.right > last.left
            || row < f64::from(self.height) * 0.75
            || row < f64::from(first.top.max(last.top))
            || row > f64::from(first.bottom.min(last.bottom))
        {
            return None;
        }
        let width = bar.right - bar.left;
        let steps = self.steps(width);
        if width < 100 || f64::from(width) <= f64::from(last.left - first.right) * 0.6 || steps < 1.
        {
            return None;
        }
        // 半刻度时换算顺序会影响取整。点击坐标与回执判定必须用同一格。
        let tick = (ratio * steps).round();
        let step = duration / steps;
        let dip = 5. + tick;
        let x = bar
            .left
            .checked_add((dip * f64::from(self.dpi) / 96.).round() as i32)?;
        let y = (row.round_ties_even() as i32).min(bar.bottom - 1);
        (x <= i32::from(i16::MAX) && y <= i32::from(i16::MAX)).then_some(Hit {
            point: POINT { x, y },
            step,
            landing: step * tick,
        })
    }
}

#[derive(Clone)]
struct Node {
    element: IUIAutomationElement,
    kind: UIA_CONTROLTYPE_ID,
    rect: RECT,
}

fn center(r: RECT) -> POINT {
    POINT {
        x: r.left.midpoint(r.right),
        y: r.top.midpoint(r.bottom),
    }
}

pub(super) fn packed(point: POINT) -> LPARAM {
    LPARAM(((point.y << 16) | point.x) as isize)
}

fn liked(action: &str) -> Option<bool> {
    // QQ 暴露的是下一步动作，而非当前状态。
    match action {
        "我喜欢" => Some(false),
        "取消喜欢" => Some(true),
        _ => None,
    }
}

fn comments(name: &str) -> bool {
    // 允许「评论」「评论123」「评论1w+」，不能把评论管理等菜单项当作底栏锚点。
    name.strip_prefix("评论").is_some_and(|suffix| {
        let count = suffix.strip_suffix('+').unwrap_or(suffix);
        let count = count.strip_suffix('w').unwrap_or(count);
        suffix.is_empty() || !count.is_empty() && count.bytes().all(|c| c.is_ascii_digit())
    })
}

// 最小化后矩形和 IsOffscreen 不能定位鼠标，但同组的操作名称仍可供绝对命令回读。
pub(super) fn read_state(host: HWND, pid: u32, stop: Option<&Event>) -> Option<bool> {
    let valid = || owns(host, pid) && !stop.is_some_and(Event::signaled);
    if !valid() {
        return None;
    }
    // SAFETY: 只搜索已核实的主窗。结果有歧义、控件禁用或组结构变化都不猜测。
    unsafe {
        let uia: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        uia.SetConnectionTimeout(200).ok()?;
        uia.SetTransactionTimeout(300).ok()?;
        let root = uia.ElementFromHandle(host).ok()?;
        let unliked = uia
            .CreatePropertyCondition(UIA_NamePropertyId, &"我喜欢".into())
            .ok()?;
        let liked_action = uia
            .CreatePropertyCondition(UIA_NamePropertyId, &"取消喜欢".into())
            .ok()?;
        let condition = uia.CreateOrCondition(&unliked, &liked_action).ok()?;
        let matches = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        if matches.Length().ok()? != 1 || !valid() {
            return None;
        }
        let heart = matches.GetElement(0).ok()?;
        if heart.CurrentControlType().ok()? != BUTTON || !heart.CurrentIsEnabled().ok()?.as_bool() {
            return None;
        }
        let parent = uia
            .ControlViewWalker()
            .ok()?
            .GetParentElement(&heart)
            .ok()?;
        let row = parent
            .FindAll(TreeScope_Children, &uia.ControlViewCondition().ok()?)
            .ok()?;
        if row.Length().ok()? != 4 {
            return None;
        }
        let mut cover = false;
        let mut more = false;
        let mut comment = false;
        let mut state = None;
        for i in 0..4 {
            let item = row.GetElement(i).ok()?;
            if !valid() || item.CurrentProcessId().ok()? as u32 != pid {
                return None;
            }
            match item.CurrentControlType().ok()? {
                PANE => cover = true,
                BUTTON if uia.CompareElements(&item, &heart).ok()?.as_bool() => {
                    state = liked(&item.CurrentName().ok()?.to_string());
                }
                BUTTON => {
                    let name = item.CurrentName().ok()?.to_string();
                    more |= name == "更多";
                    comment |= comments(&name);
                }
                _ => return None,
            }
        }
        (cover && more && comment && valid()).then_some(state?)
    }
}

fn covers(r: RECT, p: POINT) -> bool {
    (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y)
}

// TXGui 在同一个 HWND 内绘制弹层。逆序沿父链回溯，点上只允许目标和它的祖先。
fn unobstructed(boxes: &[(Option<usize>, RECT)], mut owner: Option<usize>, p: POINT) -> bool {
    for (i, &(parent, r)) in boxes.iter().enumerate().rev() {
        let hit = covers(r, p);
        if hit != (owner == Some(i)) {
            return false;
        }
        if hit {
            owner = parent;
        }
    }
    owner.is_none()
}

fn volume(name: &str) -> bool {
    name.contains("音量") || name.to_ascii_lowercase().contains("volume")
}

enum Candidate<T> {
    Skip,
    Found(POINT, T),
}

struct Reader<'a> {
    uia: IUIAutomation2,
    view: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
    host: HWND,
    pid: u32,
    layout: Layout,
    deadline: Instant,
    stop: Option<&'a Event>,
}

impl<'a> Reader<'a> {
    fn open(host: HWND, pid: u32, stop: Option<&'a Event>) -> Option<Self> {
        if stop.is_some_and(Event::signaled) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(1500);
        let layout = Layout::read(host, pid)?;
        // SAFETY: 调用线程已初始化 COM，引用仅在本次手势内使用。TXGui 无响应时不进入 UIA。
        unsafe {
            let response = SendMessageTimeoutW(
                host,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                120,
                None,
            );
            if response.0 == 0 || !owns(host, pid) || stop.is_some_and(Event::signaled) {
                return None;
            }
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            let view = uia.ControlViewCondition().ok()?;
            let cache = uia.CreateCacheRequest().ok()?;
            for property in [
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsEnabledPropertyId,
                UIA_ProcessIdPropertyId,
            ] {
                cache.AddProperty(property).ok()?;
            }
            Some(Self {
                uia,
                view,
                cache,
                host,
                pid,
                layout,
                deadline,
                stop,
            })
        }
    }

    fn budget(&self) -> Option<()> {
        // 定位和发前复核共用截止时间；同步调用只占剩余预算，不另起可能滞留的线程。
        let ms = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(300) as u32;
        // 卸载只等正在进行的那次查询，不再发起后续跨进程调用。
        if ms == 0 || self.stop.is_some_and(Event::signaled) {
            return None;
        }
        // SAFETY: 超时只作用于本次创建的 UIA 客户端。
        unsafe {
            self.uia.SetConnectionTimeout(ms).ok()?;
            self.uia.SetTransactionTimeout(ms).ok()
        }
    }

    fn children(&self, parent: &IUIAutomationElement, remaining: &mut usize) -> Option<Vec<Node>> {
        self.budget()?;
        // SAFETY: 只批量缓存同级控件，按实际返回数量扣减。截断或枚举失败时无法证明唯一性。
        unsafe {
            let items = parent
                .FindAllBuildCache(TreeScope_Children, &self.view, &self.cache)
                .ok()?;
            let count = items.Length().ok()?;
            *remaining = remaining.checked_sub(usize::try_from(count).ok()?)?;
            (0..count)
                .map(|i| {
                    let element = items.GetElement(i).ok()?;
                    let kind = element.CachedControlType().ok()?;
                    // 保留隐藏节点的顺序，不把原本不相邻的两个时钟拼成一排。
                    let rect = if element.CachedIsOffscreen().ok()?.as_bool() {
                        RECT::default()
                    } else {
                        self.layout
                            .client(element.CachedBoundingRectangle().ok()?)?
                    };
                    Some(Node {
                        element,
                        kind,
                        rect,
                    })
                })
                .collect()
        }
    }

    fn name(&self, node: &Node) -> Option<String> {
        self.budget()?;
        // SAFETY: 只向几何结构匹配的同进程控件请求名字，避免逐个跨进程查询整棵树。
        unsafe {
            if node.element.CachedProcessId().ok()? as u32 != self.pid
                || !node.element.CachedIsEnabled().ok()?.as_bool()
            {
                return None;
            }
            String::from_utf16(&node.element.CurrentName().ok()?).ok()
        }
    }

    fn slider(&self, group: &Node, remaining: &mut usize) -> Option<Node> {
        // 新版直接公开 Slider，旧版 Pane 下才是实际控件；不从多个子控件中择一。
        if volume(&self.name(group)?) {
            return None;
        }
        if group.kind == SLIDER {
            return Some(group.clone());
        }
        let children = self.children(&group.element, remaining)?;
        let [control] = children.as_slice() else {
            return None;
        };
        let label = self.name(control)?;
        match control.kind {
            PANE if label.is_empty() => Some(control.clone()),
            SLIDER if !volume(&label) => Some(control.clone()),
            _ => None,
        }
    }

    fn walk<T>(
        &self,
        in_scope: impl Fn(RECT) -> bool,
        candidate: impl Fn(&[Node], usize, &mut usize) -> Option<Candidate<T>>,
    ) -> Option<T> {
        if Layout::read(self.host, self.pid)? != self.layout {
            return None;
        }
        self.budget()?;
        // SAFETY: 从已核实归属的窗口开始，绝不查询前台或桌面命中的其他应用。
        let root = unsafe { self.uia.ElementFromHandle(self.host) }.ok()?;
        let mut stack = vec![(root, None)];
        let mut remaining = 450;
        let mut boxes = Vec::new();
        let mut found = None;
        while let Some((parent, owner)) = stack.pop() {
            let children = self.children(&parent, &mut remaining)?;
            for (i, node) in children.iter().enumerate() {
                if !in_scope(node.rect) {
                    continue;
                }
                let id = Some(boxes.len());
                boxes.push((owner, node.rect));
                if let Candidate::Found(point, item) = candidate(&children, i, &mut remaining)? {
                    if found.replace((id, point, item)).is_some() {
                        return None;
                    }
                } else if matches!(node.kind, PANE | GROUP | CUSTOM | WINDOW)
                    && self.layout.dock(node.rect)
                {
                    stack.push((node.element.clone(), id));
                }
            }
        }
        let (owner, point, item) = found?;
        unobstructed(&boxes, owner, point).then_some(item)
    }

    fn find(&self, duration: f64, ratio: f64, verify: Option<POINT>) -> Option<(Node, Hit)> {
        // 跳转复核只沿原落点查控件和遮挡，缩短发前窗口。
        let in_scope = |r| verify.is_none_or(|p| covers(r, p));
        self.walk(in_scope, |children, i, remaining| {
            let node = &children[i];
            if matches!(node.kind, PANE | SLIDER)
                && i > 0
                && let Some([first, _, last]) = children.get(i - 1..=i + 1)
                && first.kind == TEXT
                && last.kind == TEXT
                && self.layout.brackets(first.rect, last.rect)
                && matches_duration(&self.name(last)?, duration)
                && clock(&self.name(first)?).is_some_and(|s| f64::from(s) <= duration.ceil())
            {
                let bar = self.slider(node, remaining)?;
                let hit = self
                    .layout
                    .point(first.rect, bar.rect, last.rect, ratio, duration)?;
                return Some(Candidate::Found(hit.point, (bar, hit)));
            }
            Some(Candidate::Skip)
        })
    }

    fn heart(&self) -> Option<(Node, bool)> {
        // 两次都对整个候选区判重，右半区的分支不可能遮住红心。
        let left = |r: RECT| r.left < self.layout.width / 2;
        self.walk(left, |children, i, _| {
            if children.len() != 4 || children[i].kind != BUTTON {
                return Some(Candidate::Skip);
            }
            // UIA 枚举顺序不是屏幕顺序。先按几何结构筛选，只跨进程读这一组的名字。
            let mut order = [0, 1, 2, 3];
            order.sort_unstable_by_key(|&j| children[j].rect.left);
            let [cover, heart, comment, more] = order.map(|j| &children[j]);
            if i != order[1]
                || cover.kind != PANE
                || comment.kind != BUTTON
                || more.kind != BUTTON
                || !self
                    .layout
                    .song_row([cover.rect, heart.rect, comment.rect, more.rect])
                || self.name(more)? != "更多"
                || !comments(&self.name(comment)?)
            {
                return Some(Candidate::Skip);
            }
            let state = liked(&self.name(heart)?)?;
            Some(Candidate::Found(center(heart.rect), (heart.clone(), state)))
        })
    }

    fn same(&self, first: &Node, now: &Node) -> bool {
        // SAFETY: 同一 UIA 客户端内比较两次命中的控件身份。
        first.rect == now.rect
            && first.kind == now.kind
            && self.budget().is_some()
            && unsafe { self.uia.CompareElements(&first.element, &now.element) }
                .is_ok_and(|same| same.as_bool())
    }

    fn can_invoke(&self, element: &IUIAutomationElement) -> Option<bool> {
        // SAFETY: QQ 22.92 的 MSAA 按钮虽有 Invoke，默认动作却为空。查询失败不能当成不支持。
        unsafe {
            let available = |property| {
                self.budget()?;
                bool::try_from(&element.GetCurrentPropertyValue(property).ok()?).ok()
            };
            if !available(UIA_IsInvokePatternAvailablePropertyId)? {
                return Some(false);
            }
            if !available(UIA_IsLegacyIAccessiblePatternAvailablePropertyId)? {
                return Some(true);
            }
            self.budget()?;
            let legacy: IUIAutomationLegacyIAccessiblePattern = element
                .GetCurrentPatternAs(UIA_LegacyIAccessiblePatternId)
                .ok()?;
            self.budget()?;
            Some(!legacy.CurrentDefaultAction().ok()?.is_empty())
        }
    }

    fn current(&self, point: POINT) -> bool {
        // SAFETY: 向 TXGui 主窗投递。只要可见子窗覆盖该点就放弃，不受其他应用遮住主窗影响。
        Layout::read(self.host, self.pid) == Some(self.layout)
            && unsafe { ChildWindowFromPointEx(self.host, point, CWP_SKIPINVISIBLE) == self.host }
            && Instant::now() < self.deadline
    }
}

// 与本次探测的 UIA 客户端和 DPI 上下文同寿命，只能在原线程执行一次。
pub(super) struct Heart<'a> {
    pub liked: bool,
    button: Node,
    reader: Reader<'a>,
    _dpi: Dpi,
}

impl<'a> Heart<'a> {
    pub(super) fn find(host: HWND, pid: u32, stop: Option<&'a Event>) -> Option<Self> {
        let dpi = Dpi::enter(host)?;
        let reader = Reader::open(host, pid, stop)?;
        let (button, liked) = reader.heart()?;
        reader.current(center(button.rect)).then_some(Self {
            liked,
            button,
            reader,
            _dpi: dpi,
        })
    }

    pub(super) fn toggle(self, mut verify: impl FnMut() -> bool) -> Option<()> {
        let reader = &self.reader;
        let button = &self.button;
        let point = center(button.rect);
        // 每次 UIA 查询后再确认系统会话和主窗，悬停期间切歌或换播放器也要作废。
        let mut ready = || {
            reader.budget()?;
            // SAFETY: 悬停前和执行前都直接核对原按钮，不能沿用初查时的启用状态。
            let enabled = unsafe { button.element.CurrentIsEnabled() }.ok()?.as_bool();
            reader.budget()?;
            let rect = unsafe { button.element.CurrentBoundingRectangle() }.ok()?;
            (enabled
                && reader.layout.client(rect)? == button.rect
                && liked(&reader.name(button)?)? == self.liked
                && verify()
                && reader.current(point))
            .then_some(())
        };
        let click = if reader.can_invoke(&button.element)? {
            None
        } else {
            ready()?;
            // prepare_click 会先发悬停消息，必须等到执行时再调用，再重新定位排除弹层。
            Some(prepare_click(reader.pid, (reader.host, packed(point)))?)
        };
        let (now, current) = reader.heart()?;
        if current != self.liked || !reader.same(button, &now) {
            return None;
        }
        if let Some(click) = click {
            ready()?;
            return click().then_some(());
        }
        reader.budget()?;
        // SAFETY: 只调用复核过的原控件一次；即使超时也不能改用点击重试。
        unsafe {
            let invoke: IUIAutomationInvokePattern = button
                .element
                .GetCurrentPatternAs(UIA_InvokePatternId)
                .ok()?;
            ready()?;
            reader.budget()?;
            invoke.Invoke().ok()
        }
    }
}

pub(super) fn prepare(
    host: HWND,
    pid: u32,
    duration: f64,
    ratio: f64,
) -> Option<(Hit, impl FnOnce() -> bool)> {
    if !duration.is_finite() || duration <= 0. || !(0.0..=1.0).contains(&ratio) {
        return None;
    }
    let dpi = Dpi::enter(host)?;
    let reader = Reader::open(host, pid, None)?;
    let (bar, hit) = reader.find(duration, ratio, None)?;
    let point = hit.point;
    if !reader.current(point) {
        return None;
    }
    // 即使异步读取 SMTC 和悬停期间出现同窗弹层，也只对原控件按下。
    let click = prepare_click(pid, (host, packed(point)))?;
    let (now, at) = reader.find(duration, ratio, Some(point))?;
    if at != hit || !reader.same(&bar, &now) {
        return None;
    }
    Some((hit, move || {
        let _dpi = dpi;
        reader.current(point) && click()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT: Layout = Layout {
        origin: POINT { x: -1500, y: -850 },
        width: 1200,
        height: 800,
        dpi: 120,
    };

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn only_the_two_exact_heart_actions_reveal_state() {
        assert_eq!(liked("我喜欢"), Some(false));
        assert_eq!(liked("取消喜欢"), Some(true));
        for action in ["我喜欢的音乐", "取消喜欢？", " 我喜欢", "收藏到歌单"] {
            assert_eq!(liked(action), None, "{action}");
        }
        assert!(comments("评论") && comments("评论123") && comments("评论1w+"));
        assert!(!comments("评论管理") && !comments("查看评论"));
    }

    #[test]
    fn footer_buttons_may_overlap_at_edges_but_not_centers() {
        let layout = Layout {
            width: 1650,
            height: 1110,
            dpi: 144,
            ..CLIENT
        };
        let cover = rect(369, 997, 444, 1072);
        let heart = rect(444, 1025, 507, 1078);
        let comment = rect(502, 1025, 579, 1078);
        let more = rect(574, 1025, 637, 1078);
        let row = [cover, heart, comment, more];
        assert!(layout.song_row(row));
        assert_eq!(center(heart), POINT { x: 475, y: 1051 });
        assert!(!layout.song_row([cover, heart, rect(475, 1025, 579, 1078), more]));
        assert!(!layout.song_row([cover, heart, comment, RECT { top: 1040, ..more }]));
        assert!(!layout.song_row([cover, heart, heart, more]));
        let taller = Layout {
            height: 1400,
            ..layout
        };
        assert!(!taller.song_row(row));
    }

    #[test]
    fn only_whole_clocks_matching_the_recording_are_accepted() {
        assert_eq!(clock(" 01:03:08 "), Some(3788));
        assert_eq!(clock("63:08"), Some(3788));
        assert_eq!(clock("0:00"), Some(0));
        for bad in [
            "+3:08",
            "3:8",
            "03:60",
            "1:60:00",
            "25:00:00",
            "1441:00",
            "03:08 / 04:02",
            "1::08",
            "1:2:3:04",
            "999999999999:00",
        ] {
            assert_eq!(clock(bad), None, "{bad}");
        }
        assert!(matches_duration("03:07", 187.72));
        assert!(matches_duration("3:08", 187.5));
        for duration in [187.49, 189., 0., f64::NAN, f64::INFINITY] {
            assert!(!matches_duration("3:08", duration));
        }
    }

    #[test]
    fn negative_monitor_and_fractional_dpi_use_thumb_centers() {
        let bar = CLIENT.client(rect(-1230, -105, -569, -95)).unwrap();
        let first = rect(208, 740, 260, 760);
        let last = rect(940, 740, 1000, 760);
        for (ratio, x) in [(0., 276), (0.5, 600), (1., 924)] {
            assert_eq!(
                CLIENT.point(first, bar, last, ratio, 240.).map(|h| h.point),
                Some(POINT { x, y: 750 })
            );
        }
        for ratio in [-0.1, 1.1, f64::NAN] {
            assert_eq!(CLIENT.point(first, bar, last, ratio, 240.), None);
        }
        assert!(CLIENT.client(rect(0, 0, i32::MAX, 1)).is_none());
        let scaled = Layout { dpi: 144, ..CLIENT };
        let bar = rect(270, 745, 558, 755);
        let last = rect(570, 740, 620, 760);
        assert_eq!(scaled.steps(288), 181.);
        assert_eq!(
            scaled.point(first, bar, last, 0.2, 240.).unwrap().point.x,
            332
        );
        let half = scaled.point(first, bar, last, 0.5, 728.).unwrap();
        assert_eq!(half.point.x, 414);
        assert_eq!(half.landing, 91. * half.step);
    }

    #[test]
    fn reject_sidebars_unrelated_rows_volume_and_unrepresentable_coordinates() {
        assert!(CLIENT.dock(rect(160, 705, 1100, 800)));
        assert!(!CLIENT.dock(rect(0, 0, 240, 800)));
        assert!(!CLIENT.dock(rect(0, 0, 1200, 690)));
        let first = rect(208, 740, 260, 760);
        let last = rect(940, 740, 1000, 760);
        assert!(!CLIENT.brackets(first, rect(940, 706, 1000, 726)));
        for bar in [
            rect(270, 710, 931, 720),
            rect(270, 745, 405, 755),
            rect(250, 745, 931, 755),
            rect(270, 745, 931, 810),
            rect(i32::MAX, 745, i32::MIN, 755),
        ] {
            assert_eq!(CLIENT.point(first, bar, last, 0.5, 240.), None);
        }
        assert!(volume("音量 40%") && volume("Volume"));
        let wide = Layout {
            width: 40000,
            ..CLIENT
        };
        assert_eq!(
            wide.point(
                first,
                rect(270, 745, 39000, 755),
                rect(39010, 740, 39060, 760),
                1.,
                240.
            ),
            None
        );
    }

    #[test]
    fn only_the_slider_and_its_ancestors_can_cover_the_point() {
        let mut boxes = vec![
            (None, rect(0, 0, 1200, 800)),
            (Some(0), rect(0, 0, 1200, 700)),
            (Some(0), rect(0, 710, 1200, 800)),
            (Some(2), rect(270, 745, 931, 755)),
        ];
        let point = POINT { x: 600, y: 750 };
        assert!(unobstructed(&boxes, Some(3), point));
        assert!(!unobstructed(&boxes, Some(3), POINT { x: 931, y: 750 }));
        boxes.push((Some(0), rect(550, 620, 700, 760)));
        assert!(!unobstructed(&boxes, Some(3), point));
    }
}
