//! HID 集合的最大长度不一定属于待查询的报告。

use super::Collection;
use crate::usb::io::HIDP_STATUS_SUCCESS;
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_BUTTON_CAPS, HIDP_REPORT_TYPE, HIDP_VALUE_CAPS, HidP_Feature as FEATURE,
    HidP_GetButtonCaps, HidP_GetValueCaps, HidP_Input as INPUT, HidP_Output as OUTPUT,
};

pub(super) fn values(
    col: &Collection,
    kind: HIDP_REPORT_TYPE,
    mut count: u16,
) -> Option<Vec<HIDP_VALUE_CAPS>> {
    let mut fields = vec![HIDP_VALUE_CAPS::default(); usize::from(count)];
    // SAFETY: 缓冲区与集合声明的条目数一致；部分返回不能证明报告布局。
    if count > 0
        && (unsafe { HidP_GetValueCaps(kind, fields.as_mut_ptr(), &mut count, col.preparsed()) }.0
            != HIDP_STATUS_SUCCESS
            || usize::from(count) != fields.len())
    {
        return None;
    }
    Some(fields)
}

pub(super) fn counts(col: &Collection, kind: HIDP_REPORT_TYPE) -> Option<(u16, u16)> {
    match kind {
        INPUT => Some((col.number_input_value_caps, col.number_input_button_caps)),
        OUTPUT => Some((col.number_output_value_caps, col.number_output_button_caps)),
        FEATURE => Some((
            col.number_feature_value_caps,
            col.number_feature_button_caps,
        )),
        _ => None,
    }
}

// 报告号占 Windows 缓冲区的第一个字节；只用唯一、无别名的字节数组推断长度。
pub(super) fn array_len(fields: &[HIDP_VALUE_CAPS], id: u8) -> Option<usize> {
    let mut matching = fields.iter().filter(|f| f.ReportID == id);
    let field = matching.next()?;
    (matching.next().is_none() && !field.IsAlias && field.BitSize == 8 && field.ReportCount > 0)
        .then_some(usize::from(field.ReportCount) + 1)
}

pub(super) fn full_array(col: &Collection, kind: HIDP_REPORT_TYPE, id: u8, len: usize) -> bool {
    let Some((n @ 1..=32, 0)) = counts(col, kind) else {
        return false;
    };
    values(col, kind, n).is_some_and(|fields| array_len(&fields, id) == Some(len))
}

fn owns_maximum(
    fields: &[HIDP_VALUE_CAPS],
    buttons: &[HIDP_BUTTON_CAPS],
    id: u8,
    bytes: usize,
    only: bool,
) -> bool {
    // 只有一个 ID 时，包含常量填充的集合最大长度就是该报告长度。
    if fields.iter().all(|f| f.ReportID == id) && buttons.iter().all(|b| b.ReportID == id) {
        return !fields.is_empty() || !buttons.is_empty();
    }
    // 多 ID 仅接受目标自身的数据位已占满报告的情况，不能借用另一个 ID 的长度。
    if only || buttons.iter().any(|b| b.ReportID == id) {
        return false;
    }
    let mut bits = 0u64;
    for f in fields.iter().filter(|f| f.ReportID == id) {
        if f.IsAlias {
            return false;
        }
        bits += u64::from(f.BitSize) * u64::from(f.ReportCount);
    }
    bits > 0 && bits + 8 == bytes as u64 * 8
}

pub(super) fn full(
    col: &Collection,
    kind: HIDP_REPORT_TYPE,
    id: u8,
    bytes: usize,
    only: bool,
) -> bool {
    let matches = match kind {
        INPUT => col.input_len == bytes && col.supports_input(id),
        OUTPUT => col.output_len == bytes && col.supports_output(id),
        FEATURE => col.feature_len == bytes && col.supports_feature(id),
        _ => return false,
    };
    let Some((values_count, mut count)) = counts(col, kind).filter(|_| matches) else {
        return false;
    };
    let Some(fields) = values(col, kind, values_count) else {
        return false;
    };
    let mut buttons = vec![HIDP_BUTTON_CAPS::default(); usize::from(count)];
    // SAFETY: 即使只有按钮字段也要核对所有 ID，读取失败或数量不符时不发送查询。
    if count > 0
        && (unsafe { HidP_GetButtonCaps(kind, buttons.as_mut_ptr(), &mut count, col.preparsed()) }
            .0
            != HIDP_STATUS_SUCCESS
            || usize::from(count) != buttons.len())
    {
        return false;
    }
    owns_maximum(&fields, &buttons, id, bytes, only)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_belongs_to_the_requested_id() {
        let mut fields = [HIDP_VALUE_CAPS::default(); 2];
        fields[0].ReportID = 4;
        fields[0].BitSize = 8;
        fields[0].ReportCount = 63;
        let mut button = HIDP_BUTTON_CAPS {
            ReportID: 4,
            ..Default::default()
        };
        assert!(owns_maximum(&fields[..1], &[button], 4, 64, true));
        button.ReportID = 6;
        assert!(!owns_maximum(&fields[..1], &[button], 4, 64, true));
        assert!(!owns_maximum(&[], &[], 4, 64, true));
        fields[1].ReportID = 5;
        assert!(owns_maximum(&fields, &[], 4, 64, false));
        assert!(!owns_maximum(&fields, &[], 4, 64, true));
        fields[0].ReportCount = 8;
        assert!(!owns_maximum(&fields, &[], 4, 64, false));
    }
}
