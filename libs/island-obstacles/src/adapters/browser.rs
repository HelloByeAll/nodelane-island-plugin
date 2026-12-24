use super::{Button, RECT, Visit, intersection};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

// 360 极速 X 等自绘浏览器没有 UIA 标签树。只在工作线程询问窗口自身，避免被胶囊或悬浮窗干扰。
pub(crate) fn native_row(hwnd: HWND, window: RECT, title: RECT) -> Option<Vec<RECT>> {
    let deadline = Instant::now() + Duration::from_millis(50);
    let hit = |x: i32, y: i32| {
        // WM_NCHITTEST 使用两个有符号 16 位屏幕坐标；越界、超时均丢弃本轮，保留前一次快照。
        let x = i16::try_from(x).ok()? as u16;
        let y = i16::try_from(y).ok()? as u16;
        let point = LPARAM((x as isize) | ((y as isize) << 16));
        let mut result = 0;
        if Instant::now() >= deadline {
            return None;
        }
        // SAFETY: 消息只携带坐标值，输出写入本地变量，不向目标进程传递指针或模拟点击。
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_NCHITTEST,
                WPARAM(0),
                point,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
                15,
                Some(&mut result),
            )
        };
        (sent.0 != 0).then_some(result as u32)
    };
    row_regions(window, title, hit)
}

fn row_regions(
    window: RECT,
    title: RECT,
    hit: impl Fn(i32, i32) -> Option<u32>,
) -> Option<Vec<RECT>> {
    // 按标题栏尺度横向探测，超宽屏也最多取 256 点。相邻命中合并，给两侧各留一段采样误差。
    let height = title.bottom - title.top;
    let y = title.top + height / 2;
    let width = window.right - window.left;
    let step = (height / 2).max((width + 255) / 256).max(1);
    let mut regions: Vec<RECT> = Vec::new();
    let mut gap = None;
    let mut longest = 0;
    let mut run = 0;
    for x in (window.left..window.right).step_by(step as usize) {
        let kind = hit(x, y)?;
        if kind == HTCAPTION {
            run += 1;
            if run > longest {
                longest = run;
                gap = Some(x - (run / 2) * step);
            }
        } else {
            run = 0;
        }
        if kind == HTCLIENT {
            let left = (x - step).max(window.left);
            let right = (x + step).min(window.right);
            if let Some(last) = regions.last_mut().filter(|r| r.right >= left) {
                last.right = right;
            } else {
                regions.push(RECT {
                    left,
                    top: title.top,
                    right,
                    bottom: y,
                });
            }
        }
    }
    // 没有可拖动的标题栏时不能把网页当作标签。沿最宽空白二分查找工具栏起点。
    let Some(x) = gap else { return Some(vec![]) };
    let (mut low, mut high) = (y, (y + 2 * height).min(window.bottom));
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if hit(x, mid)? == HTCAPTION {
            low = mid;
        } else {
            high = mid;
        }
    }
    for r in &mut regions {
        r.bottom = high;
    }
    Some(regions)
}

pub(super) fn visit(kind: UIA_CONTROLTYPE_ID, bounds: RECT, caption: Option<RECT>) -> Visit {
    // 地址栏、书签和侧栏可能排在标签之前。按实测窗口按钮下沿剪枝，不截短跨行的标签和加号。
    if bounds != RECT::default() && caption.is_some_and(|r| bounds.top >= r.bottom)
        || bounds == RECT::default() && kind == UIA_ToolBarControlTypeId
    {
        Visit::Skip
    } else if kind == UIA_TabControlTypeId {
        Visit::Watch
    } else if kind == UIA_TabItemControlTypeId {
        Visit::TabItem
    } else {
        super::standard(kind)
    }
}

pub(super) fn tab_button(r: RECT, tab: Option<RECT>, first_row: bool) -> Option<Button> {
    let w = r.right.saturating_sub(r.left);
    let h = r.bottom.saturating_sub(r.top);
    if w > h.saturating_mul(2) || h > w.saturating_mul(2) {
        return None;
    }
    match tab {
        Some(t) if t != r && intersection(t, r) == Some(r) => Some(Button::TabClose),
        // Chrome 的加号在 Tab 容器外，Edge 的在容器内，两者都不属于 TabItem。
        None if first_row => Some(Button::NewTab),
        _ => None,
    }
}

pub(super) fn identify(button: Button, value: &str) -> Option<Button> {
    // 最小化和最大化也在首行，与加号同级，按控件类归入标题栏。
    if button != Button::TabClose
        && matches!(value, "WindowsCaptionButton" | "EdgeWindowsCaptionButton")
    {
        return Some(Button::Caption);
    }
    let one_of = |names: &[&str]| names.iter().any(|s| value.eq_ignore_ascii_case(s));
    let hit = match button {
        Button::Caption => false,
        Button::TabClose => {
            one_of(&[
                "TabCloseButton",
                "EdgeTabCloseButton",
                "Close",
                "Close tab",
                "CloseTab",
            ]) || matches!(
                value,
                "关闭" | "关闭标签页" | "关闭选项卡" | "關閉" | "關閉分頁" | "關閉索引標籤"
            )
        }
        Button::NewTab => {
            one_of(&[
                "TabStripControlButton",
                "EdgeNewTabButton",
                "NewTabButton",
                "New tab",
                "NewTab",
            ]) || matches!(
                value,
                "新标签页" | "新建标签页" | "新建选项卡" | "新分頁" | "新增分頁" | "新增索引標籤"
            )
        }
    };
    hit.then_some(button)
}

#[test]
fn custom_tab_row_keeps_draggable_space_and_stops_at_toolbar() {
    let window = RECT {
        left: -1930,
        top: -1090,
        right: 10,
        bottom: 10,
    };
    let title = RECT {
        left: -1900,
        top: -1080,
        right: 0,
        bottom: -1057,
    };
    // 副屏最大化：客户区内只有标签、加号和右上角操作区可点击。下方工具栏整行都可点击。
    let row = row_regions(window, title, |x, y| {
        Some(
            if y >= -1048 || (-1870..-1260).contains(&x) || (-1250..-1226).contains(&x) || x >= -200
            {
                HTCLIENT
            } else {
                HTCAPTION
            },
        )
    })
    .unwrap();
    let covered = |x| row.iter().any(|r| r.left <= x && x < r.right);
    assert!(covered(-1300) && covered(-1240) && covered(-50));
    assert!(!covered(-900));
    assert!(row.iter().all(|r| r.top == -1080 && r.bottom == -1048));
    assert!(
        row_regions(window, title, |_, _| Some(HTCLIENT))
            .unwrap()
            .is_empty()
    );
    assert!(row_regions(window, title, |x, _| (x < -900).then_some(HTCLIENT)).is_none());
}

#[test]
fn only_browsers_get_tab_buttons_and_window_close_is_corner_scoped() {
    use super::Adapter;
    let rect = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    let band = rect(0, 0, 1800, 256);
    let tab = Some(rect(53, 0, 438, 62));
    let caption = Some(rect(1590, 0, 1800, 60));
    assert!(matches!(
        visit(UIA_ToolBarControlTypeId, rect(0, 60, 1800, 120), caption),
        Visit::Skip
    ));
    assert!(matches!(
        visit(UIA_TabControlTypeId, rect(0, 0, 1590, 62), caption),
        Visit::Watch
    ));
    let detect = |exe, r, parent, label| {
        let adapter = if Adapter::Browser.matches(exe) {
            Adapter::Browser
        } else {
            Adapter::Windows
        };
        adapter.button(band, r, parent)?.identify(label)
    };
    for (exe, close, plus) in [
        ("CHROME.EXE", "TabCloseButton", "TabStripControlButton"),
        ("msedge.exe", "EdgeTabCloseButton", "EdgeNewTabButton"),
        ("360ChromeX.exe", "关闭标签页", "新建标签页"),
        ("360chrome.exe", "TabCloseButton", "NewTabButton"),
        ("360se.exe", "关闭", "新标签页"),
    ] {
        assert_eq!(
            detect(exe, rect(374, 9, 417, 51), tab, close),
            Some(Button::TabClose)
        );
        assert_eq!(
            detect(exe, rect(785, 0, 828, 62), None, plus),
            Some(Button::NewTab)
        );
        assert_eq!(detect(exe, rect(20, 9, 63, 51), None, "关闭"), None);
    }
    assert_eq!(
        detect("other.chrome.exe", rect(395, 18, 419, 42), tab, "关闭"),
        None
    );
    assert!(!Adapter::Browser.matches("360sehelper.exe"));
    assert_eq!(
        detect("code.exe", rect(785, 0, 828, 62), None, "新标签页"),
        None
    );
    assert_eq!(
        detect("app.exe", rect(1721, 2, 1791, 61), None, "关闭"),
        Some(Button::Caption)
    );
    assert_eq!(
        detect("app.exe", rect(1721, 92, 1791, 151), None, "关闭"),
        None
    );
}
