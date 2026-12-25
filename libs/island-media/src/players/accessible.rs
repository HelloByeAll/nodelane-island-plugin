//! 网易云和汽水共用的 MSAA 读取，沿用 ClearDesk v2.4.6 的子节点上限。
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::IDispatch,
            Variant::{VARIANT, VT_I4},
        },
        UI::{
            Accessibility::{AccessibleChildren, AccessibleObjectFromWindow, IAccessible},
            WindowsAndMessaging::OBJID_CLIENT,
        },
    },
    core::{Interface, Type},
};

pub(super) fn document(window: HWND) -> Option<IAccessible> {
    let mut obj = std::ptr::null_mut();
    // SAFETY: 调用线程已初始化 COM。成功时接管指定 IID 的引用，不跨线程传递。
    unsafe {
        AccessibleObjectFromWindow(window, OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut obj)
            .ok()?;
        IAccessible::from_abi(obj).ok()
    }
}

pub(super) fn children(node: &IAccessible) -> Vec<IAccessible> {
    // SAFETY: 只查询当前节点，网易云允许截取长列表的前 250 项。
    let count = unsafe { node.accChildCount() }.unwrap_or(0).clamp(0, 250);
    read_children(node, count as usize)
}

pub(super) fn read_children(node: &IAccessible, count: usize) -> Vec<IAccessible> {
    // SAFETY: 只处理 CEF 返回的独立对象，VARIANT 析构释放枚举引用。
    unsafe {
        if count == 0 {
            return Vec::new();
        }
        let mut raw = vec![VARIANT::default(); count];
        let mut obtained = 0;
        if AccessibleChildren(node, 0, &mut raw, &mut obtained).is_err() {
            return Vec::new();
        }
        raw.iter()
            .take(obtained as usize)
            .filter_map(|v| IDispatch::try_from(v).ok()?.cast().ok())
            .collect()
    }
}

pub(super) fn role(node: &IAccessible) -> Option<u32> {
    // SAFETY: CHILDID_SELF = 0，读取节点自身的角色。
    msaa_number(&unsafe { node.get_accRole(&0.into()) }.ok()?)
}

pub(super) fn msaa_number(value: &VARIANT) -> Option<u32> {
    // 空 VARIANT 和字符串也可能被系统强转为整数，不能把未知状态当作可用按钮。
    if value.vt() != VT_I4 {
        return None;
    }
    u32::try_from(i32::try_from(value).ok()?).ok()
}

pub(super) fn name(node: &IAccessible) -> String {
    // SAFETY: 仅查询目标进程控件自身的无障碍名称。
    unsafe { node.get_accName(&0.into()) }
        .unwrap_or_default()
        .to_string()
}
