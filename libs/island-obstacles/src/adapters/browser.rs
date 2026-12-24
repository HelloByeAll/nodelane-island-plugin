use super::{Button, RECT, Visit, intersection};
use windows::Win32::UI::Accessibility::*;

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
