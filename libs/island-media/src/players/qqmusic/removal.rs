//! QQ 取消喜欢的专用确认框。只在本次派发后的短窗口内操作，等待用户时不阻塞播控。
use super::{footer, main_window, matches_caption, window};
use crate::{
    media::State,
    players::accessible::{document, msaa_number},
    runtime::Event,
};
use std::{
    os::windows::io::OwnedHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, HWND, POINT, RECT},
        System::{Com::IDispatch, Variant::VARIANT},
        UI::{
            Accessibility::{
                AccessibleChildren, IAccessible, ROLE_SYSTEM_PUSHBUTTON, ROLE_SYSTEM_STATICTEXT,
            },
            Input::KeyboardAndMouse::{GetLastInputInfo, IsWindowEnabled, LASTINPUTINFO},
            WindowsAndMessaging::{
                FindWindowExW, GW_OWNER, GetClientRect, GetCursorPos, GetForegroundWindow,
                GetWindow, IsWindowVisible, WindowFromPoint,
            },
        },
    },
    core::{Interface, w},
};

const PROMPT: &str =
    "确定删除歌单歌曲？若由于误操作删除歌曲，可以通过右键点击【恢复歌单】按钮进行恢复。";
const SCAN: Duration = Duration::from_millis(90);

// 只传递窗口编号，实际操作前重新枚举归属。隐藏的旧弹窗也不能算作本次新建。
fn dialogs(host: HWND, pid: u32) -> Option<Vec<isize>> {
    let mut found = Vec::new();
    let mut last = None;
    for _ in 0..64 {
        // SAFETY: 只枚举 QQ 自绘顶层窗口，忽略遮罩和其他实例的模态框。
        unsafe {
            let Ok(hwnd) = FindWindowExW(None, last, w!("TXGuiFoundation"), w!("QQ音乐")) else {
                return Some(found);
            };
            last = Some(hwnd);
            if window::owns(hwnd, pid) && GetWindow(hwnd, GW_OWNER).ok() == Some(host) {
                found.push(hwnd.0 as isize);
            }
        }
    }
    None
}

fn input_time() -> Option<u32> {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 仅读取当前桌面最后一次输入的时间戳。
    unsafe { GetLastInputInfo(&mut input) }
        .as_bool()
        .then_some(input.dwTime)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Scanning,
    Found(isize),
    Waiting,
}

pub(crate) struct Removal {
    pid: u32,
    process: OwnedHandle,
    host: isize,
    caption: String,
    previous: Vec<isize>,
    input: Option<u32>,
    phase: Phase,
    pub next: Instant,
    pub deadline: Instant,
}

impl Removal {
    pub(super) fn arm(target: &window::Target, host: HWND, caption: &str) -> Option<Self> {
        let previous = dialogs(host, target.pid)?;
        // SAFETY: 已有可见对话框或主窗已被禁用时不接管。
        if previous
            .iter()
            .any(|&h| unsafe { IsWindowVisible(HWND(h as _)) }.as_bool())
            || !unsafe { IsWindowEnabled(host) }.as_bool()
        {
            return None;
        }
        let now = Instant::now();
        Some(Self {
            pid: target.pid,
            process: target.process.try_clone().ok()?,
            host: host.0 as isize,
            caption: caption.into(),
            previous,
            input: input_time(),
            phase: Phase::Scanning,
            next: now + SCAN,
            deadline: now + Duration::from_secs(2),
        })
    }

    fn uninterrupted(&mut self) -> bool {
        let Some(last) = self.input.take() else {
            return false;
        };
        let Some(now) = input_time() else {
            return false;
        };
        if now != last {
            let mut point = POINT::default();
            // SAFETY: 用户开始在 QQ 操作，或无法判定输入归属时，本次永久转为只读。
            unsafe {
                if window::owns(GetForegroundWindow(), self.pid)
                    || GetCursorPos(&mut point).is_err()
                    || window::owns(WindowFromPoint(point), self.pid)
                {
                    return false;
                }
            }
        }
        self.input = Some(now);
        true
    }

    // None 结束观察；Some(true) 要求在确认前重新读取选中的 SMTC 会话。
    pub(crate) fn tick(&mut self, now: Instant) -> Option<bool> {
        let host = HWND(self.host as _);
        if now >= self.deadline || !window::alive(&self.process) || !window::owns(host, self.pid) {
            return None;
        }
        self.next = self.deadline.min(now + SCAN);
        // SAFETY: 最小化会隐藏弹窗，只有主窗恢复启用才表示用户完成了操作。
        let enabled = unsafe { IsWindowEnabled(host) }.as_bool();
        if self.phase == Phase::Waiting {
            self.next = self.deadline.min(now + SCAN * 2);
            return (!enabled).then_some(false);
        }
        self.uninterrupted();
        if enabled {
            return (self.phase == Phase::Scanning).then_some(false);
        }
        // 主窗可能比对话框先禁用。首次发现就锁定句柄，异步回读期间不能改认别的弹窗。
        if self.phase == Phase::Scanning {
            self.phase = candidate(dialogs(host, self.pid)?, &self.previous);
            if self.phase == Phase::Waiting {
                self.deadline = now + Duration::from_secs(30);
            }
        }
        Some(self.phase != Phase::Scanning)
    }

    pub(crate) fn observe(&mut self, state: &State, stop: &Event) {
        let Phase::Found(id) = self.phase else {
            return;
        };
        let host = HWND(self.host as _);
        let hwnd = HWND(id as _);
        // 无论核验和执行结果如何，都只等主窗解禁，绝不再点第二次。
        self.phase = Phase::Waiting;
        if !state.is_video
            && matches!(state.status, "playing" | "paused")
            && matches_caption(&self.caption, &state.track)
        {
            let pid = self.pid;
            let mut valid = || {
                // SAFETY: 每次跨进程读取后复核原进程、唯一主窗、曲目和弹窗，不能复用失效句柄。
                window::alive(&self.process)
                    && main_window(pid).is_some_and(|(w, text)| w == host && text == self.caption)
                    && !unsafe { IsWindowEnabled(host) }.as_bool()
                    && dialogs(host, pid)
                        .is_some_and(|list| candidate(list, &self.previous) == Phase::Found(id))
                    && window::can_locate_bar(hwnd)
                    && self.uninterrupted()
                    && !stop.signaled()
                    && Instant::now() < self.deadline
            };
            if valid()
                && let Some(buttons) = Buttons::find(hwnd)
            {
                buttons.invoke(hwnd, pid, valid);
            }
        }
        self.deadline = Instant::now() + Duration::from_secs(30);
    }
}

fn candidate(mut dialogs: Vec<isize>, previous: &[isize]) -> Phase {
    dialogs.retain(|id| !previous.contains(id));
    match dialogs.as_slice() {
        [] => Phase::Scanning,
        [id] => Phase::Found(*id),
        _ => Phase::Waiting,
    }
}

#[derive(Clone)]
struct Element(IAccessible, i32);

impl Element {
    fn bounds(&self) -> Option<RECT> {
        let (mut left, mut top, mut width, mut height) = (0, 0, 0, 0);
        // SAFETY: QQ 的简单子元素需要在父对象上用子 ID 查位置。
        unsafe {
            self.0
                .accLocation(&mut left, &mut top, &mut width, &mut height, &self.1.into())
        }
        .ok()?;
        (width > 0 && height > 0).then_some(RECT {
            left,
            top,
            right: left.checked_add(width)?,
            bottom: top.checked_add(height)?,
        })
    }
}

struct Buttons {
    root: Element,
    confirm: Element,
    cancel: Element,
}

impl Buttons {
    fn find(hwnd: HWND) -> Option<Self> {
        let root = Element(document(hwnd)?, 0);
        let mut stack = vec![(root.clone(), None, 0)];
        let (mut prompt, mut confirm, mut cancel) = (false, None, None);
        // QQ 22.92 的「确定」是简单子 ID，「取消」是匿名按钮内的文本。必须遍历完整棵小树判重。
        for _ in 0..256 {
            let Some((element, mut button, depth)) = stack.pop() else {
                return prompt.then_some(Self {
                    root,
                    confirm: confirm?,
                    cancel: cancel?,
                });
            };
            if depth > 16 {
                return None;
            }
            let Element(node, id) = &element;
            let child = VARIANT::from(*id);
            // SAFETY: 所有对象仅在当前 COM 线程使用，VARIANT 和接口随作用域释放。
            unsafe {
                let role = msaa_number(&node.get_accRole(&child).ok()?)?;
                if role == ROLE_SYSTEM_PUSHBUTTON {
                    button = Some(element.clone());
                }
                if matches!(role, ROLE_SYSTEM_PUSHBUTTON | ROLE_SYSTEM_STATICTEXT) {
                    let name = match node.get_accName(&child) {
                        Ok(name) => name.to_string(),
                        Err(e) if e.code() == E_NOTIMPL => String::new(),
                        Err(_) => return None,
                    };
                    // 不能用隐藏的旧提示或禁用按钮确认另一个操作。
                    if matches!(name.as_str(), PROMPT | "确定" | "取消")
                        && msaa_number(&node.get_accState(&child).ok()?)? & 0x8001 != 0
                    {
                        return None;
                    }
                    match (role, name.as_str()) {
                        (ROLE_SYSTEM_STATICTEXT, PROMPT) if !prompt => prompt = true,
                        (ROLE_SYSTEM_PUSHBUTTON, "确定") if confirm.is_none() => {
                            confirm = Some(element.clone())
                        }
                        (_, "取消") if cancel.is_none() => cancel = Some(button.clone()?),
                        (_, PROMPT | "确定" | "取消") => return None,
                        _ => {}
                    }
                }
                if *id != 0 {
                    continue;
                }
                let n = node.accChildCount().ok()?;
                if n == 0 {
                    continue;
                }
                if !(1..=64).contains(&n) {
                    return None;
                }
                let mut children = vec![VARIANT::default(); n as usize];
                let mut count = 0;
                AccessibleChildren(node, 0, &mut children, &mut count).ok()?;
                if count != n {
                    return None;
                }
                for c in &children {
                    let item = match msaa_number(c) {
                        Some(id) if id > 0 => Element(node.clone(), id as i32),
                        _ => Element(IDispatch::try_from(c).ok()?.cast().ok()?, 0),
                    };
                    stack.push((item, button.clone(), depth + 1));
                }
            }
        }
        None
    }

    fn point(&self, hwnd: HWND) -> Option<POINT> {
        let mut client = RECT::default();
        // SAFETY: 从弹窗本身获取客户区大小，不依赖屏幕绝对坐标。
        unsafe { GetClientRect(hwnd, &mut client) }.ok()?;
        client_point(
            self.root.bounds()?,
            self.confirm.bounds()?,
            self.cancel.bounds()?,
            client,
        )
    }

    fn invoke(&self, hwnd: HWND, pid: u32, mut valid: impl FnMut() -> bool) {
        if !valid() {
            return;
        }
        // SAFETY: 只有明确的 E_NOTIMPL 表示未执行。超时、成功或其他错误一律不再点击。
        let result = unsafe { self.confirm.0.accDoDefaultAction(&self.confirm.1.into()) };
        if result.is_err_and(|err| err.code() == E_NOTIMPL)
            && let Some(_dpi) = window::Dpi::enter(hwnd)
            && let Some(point) = self.point(hwnd)
            && valid()
            && let Some(click) = window::prepare_click(pid, (hwnd, footer::packed(point)))
            && self.point(hwnd) == Some(point)
            && valid()
        {
            click();
        }
    }
}

fn client_point(root: RECT, yes: RECT, no: RECT, client: RECT) -> Option<POINT> {
    let inside = |r: RECT| {
        root.left <= r.left
            && r.left < r.right
            && r.right <= root.right
            && root.top <= r.top
            && r.top < r.bottom
            && r.bottom <= root.bottom
    };
    let (w, h) = (client.right, client.bottom);
    if !inside(yes)
        || !inside(no)
        || !(1..=32767).contains(&w)
        || !(1..=32767).contains(&h)
        || yes.left < no.right && no.left < yes.right && yes.top < no.bottom && no.top < yes.bottom
    {
        return None;
    }
    // 无障碍坐标可能是物理像素，两个方向的缩放必须一致，允许两条边各有 1 像素取整误差。
    let width = f64::from(root.right.checked_sub(root.left)?);
    let height = f64::from(root.bottom.checked_sub(root.top)?);
    if (f64::from(w) * height / width - f64::from(h)).abs() > 2. {
        return None;
    }
    let scale = |a: i32, b: i32, origin: i32, length: i32, size: f64| {
        ((f64::from(a - origin) + f64::from(b - origin)) * 0.5 * f64::from(length) / size).round()
            as i32
    };
    let x = scale(yes.left, yes.right, root.left, w, width);
    let y = scale(yes.top, yes.bottom, root.top, h, height);
    ((0..w).contains(&x) && (0..h).contains(&y)).then_some(POINT { x, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_new_dialog_can_be_confirmed() {
        let old = [8, 9];
        assert_eq!(candidate(vec![9], &old), Phase::Scanning);
        assert_eq!(candidate(vec![9, 10], &old), Phase::Found(10));
        assert_eq!(candidate(vec![10, 11], &old), Phase::Waiting);
    }

    #[test]
    fn confirmation_requires_separate_buttons_at_the_same_scale() {
        let rect = |left, top, width, height| RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let root = rect(-2679, 1393, 805, 396);
        let yes = rect(-2234, 1696, 151, 49);
        let no = rect(-2068, 1696, 151, 49);
        let client = rect(0, 0, 460, 226);
        assert_eq!(
            client_point(root, yes, no, client),
            Some(POINT { x: 297, y: 187 })
        );
        assert_eq!(client_point(root, yes, yes, client), None);
        assert_eq!(client_point(root, yes, no, rect(0, 0, 460, 396)), None);
        assert_eq!(
            client_point(root, yes, rect(-1910, 1696, 151, 49), client),
            None
        );
    }
}
