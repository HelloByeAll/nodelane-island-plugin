//! 窗口类只用于初筛。Electron 和 Office 分别与浏览器、WPS 共用窗口类，需再核对进程名。
pub(super) mod browser;
mod wps;

use crate::intersection;
use windows::Win32::{Foundation::RECT, UI::Accessibility::*};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Adapter {
    #[default]
    Windows,
    Browser,
    Wps,
}

#[derive(Clone, Copy)]
pub(super) struct Enabled {
    pub browser: bool,
    pub wps: bool,
}

pub(super) enum Visit {
    Skip,
    Children,
    Watch,
    TabItem,
    Button,
    Caption,
    Region,
    Toolbar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Button {
    Caption,
    TabClose,
    NewTab,
}

impl Button {
    pub fn identify(self, value: &str) -> Option<Self> {
        let value = value.trim();
        if self == Self::Caption {
            let close = ["Close", "CloseButton", "WindowCloseButton", "Close window"]
                .iter()
                .any(|s| value.eq_ignore_ascii_case(s))
                || matches!(value, "关闭" | "关闭窗口" | "關閉" | "關閉視窗");
            if close {
                return Some(self);
            }
        }
        browser::identify(self, value)
    }
}

impl Adapter {
    pub fn candidate(class: &[u16]) -> Self {
        let is = |s: &str| class.iter().copied().eq(s.encode_utf16());
        if is("Chrome_WidgetWin_1") {
            Self::Browser
        } else if is("OpusApp") || is("XLMAIN") || is("PP12FrameClass") || is("KPromeMainWindow") {
            Self::Wps
        } else {
            Self::Windows
        }
    }

    pub fn scan_extras(self, options: Enabled) -> bool {
        match self {
            Self::Windows => false,
            Self::Browser => options.browser,
            Self::Wps => options.wps,
        }
    }

    pub fn matches(self, exe: &str) -> bool {
        let names: &[&str] = match self {
            Self::Windows => &[],
            Self::Browser => &[
                "chrome.exe",
                "msedge.exe",
                "360chromex.exe",
                "360chrome.exe",
                "360se.exe",
            ],
            Self::Wps => &["wps.exe", "et.exe", "wpp.exe", "wpspdf.exe"],
        };
        names.iter().any(|name| exe.eq_ignore_ascii_case(name))
    }

    pub fn id(self) -> &'static [u8] {
        match self {
            Self::Windows => b"windows",
            Self::Browser => b"browser",
            Self::Wps => b"wps",
        }
    }

    pub fn visit(
        self,
        kind: UIA_CONTROLTYPE_ID,
        class: &str,
        bounds: RECT,
        caption: Option<RECT>,
    ) -> Visit {
        match self {
            // 关闭应用适配后，自绘标题栏仍属于通用避让范围。
            Self::Windows if class == wps::CAPTION => Visit::Caption,
            Self::Windows => standard(kind),
            Self::Browser => browser::visit(kind, bounds, caption),
            Self::Wps => wps::visit(class),
        }
    }

    // 先限定层级和位置，再读候选按钮的标识。自绘关闭键与窗口边缘的距离按按钮高度判断。
    pub fn button(self, band: RECT, r: RECT, tab: Option<RECT>) -> Option<Button> {
        if intersection(band, r) != Some(r) {
            return None;
        }
        let w = r.right.saturating_sub(r.left);
        let h = r.bottom.saturating_sub(r.top);
        let first_row = r.top.saturating_sub(band.top) <= h;
        if tab.is_none()
            && first_row
            && band.right.saturating_sub(r.right) <= h
            && w <= h.saturating_mul(3)
        {
            return Some(Button::Caption);
        }
        match self {
            Self::Browser => browser::tab_button(r, tab, first_row),
            _ => None,
        }
    }
}

// 只沿常见布局容器下钻，不进入网页或文档内容。
fn standard(kind: UIA_CONTROLTYPE_ID) -> Visit {
    if kind == UIA_ButtonControlTypeId {
        Visit::Button
    } else if [
        UIA_PaneControlTypeId,
        UIA_GroupControlTypeId,
        UIA_CustomControlTypeId,
        UIA_TitleBarControlTypeId,
        UIA_ToolBarControlTypeId,
        UIA_WindowControlTypeId,
    ]
    .contains(&kind)
    {
        Visit::Children
    } else {
        Visit::Skip
    }
}
