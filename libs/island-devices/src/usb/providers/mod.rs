//! Multi-vendor 2.4G USB receiver battery provider registry.

pub(crate) mod asus_corsair;
pub(crate) mod audio_brands;
pub(crate) mod bluetooth;
pub(crate) mod cn_peripherals;
pub(crate) mod compx_atk;
pub(crate) mod gamepads;
pub(crate) mod global_misc;
mod hid_accessories;
mod hid_models;
mod hid_receivers;
pub(super) mod keyboards;
pub(crate) mod logitech;
pub(crate) mod mchose_rapoo;
mod mice;
pub(crate) mod razer;
mod reports;
pub(crate) mod special_io;
mod targeted;

use super::{UsbReading, UsbReceiver, activity::ActivityTracker, io::Collection};
use crate::battery::Batch;

// 复合 USB 设备可能包含其他 VID/PID，多个集合同时匹配时不能猜测写入目标。
fn unique_collection(
    receiver: &UsbReceiver,
    predicate: impl Fn(&Collection) -> bool,
) -> Option<&Collection> {
    let mut iter = receiver
        .collections
        .iter()
        .filter(|c| (c.vid, c.pid) == (receiver.vid, receiver.pid) && predicate(c));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

type QueryFn = fn(&UsbReceiver, &mut ActivityTracker, &Batch) -> Option<Vec<UsbReading>>;
type SupportsVid = fn(u16) -> bool;

// 厂商预筛选和实际查询共用一份列表。优先使用有明确设备或接口限制的协议。
const PROVIDERS: &[(SupportsVid, QueryFn)] = &[
    (targeted::supports_vid, targeted::query),
    (special_io::supports_vid, special_io::query),
    (hid_accessories::supports_vid, hid_accessories::query),
    (razer::supports_vid, razer::query),
    (logitech::supports_vid, logitech::query),
    (asus_corsair::supports_vid, asus_corsair::query),
    (audio_brands::supports_vid, audio_brands::query),
    (mchose_rapoo::supports_vid, mchose_rapoo::query),
    (hid_receivers::supports_vid, hid_receivers::query),
    (keyboards::supports_vid, keyboards::query),
    (mice::supports_vid, mice::query),
    (compx_atk::supports_vid, compx_atk::query),
    (cn_peripherals::supports_vid, cn_peripherals::query),
    (gamepads::supports_vid, gamepads::query),
    (global_misc::supports_vid, global_misc::query),
];

/// Fast VID pre-filter allowing battery probing even for devices not listed in `catalog_data.rs`.
pub(crate) fn may_support_vid(vid: u16) -> bool {
    hid_models::supports_vid(vid) || PROVIDERS.iter().any(|(supports, _)| supports(vid))
}

/// Dispatch battery query across all registered vendor protocol families.
/// Returns the first non-empty reading set matched by descriptor-verified protocol rules.
pub(crate) fn query_receiver(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    batch.remaining()?;
    let id = (receiver.vid, receiver.pid);
    if audio_brands::push_only(receiver.vid, receiver.pid) {
        return audio_brands::query(receiver, activity, batch);
    }
    // VGN F1 与 Fantech 共用 FA7C，缺少另一个接口时也不能改发 Fantech 命令。
    if id == (0x25A7, 0xFA7C)
        && receiver
            .collections
            .iter()
            .any(|c| compx_atk::vgn_f1_identity(&c.manufacturer, &c.product))
    {
        return compx_atk::query(receiver, activity, batch);
    }
    // BY 的 FF04 标记也见于 FA09 和 024F。协议识别、键盘忙或退避失败时不能转查 CompX。
    if matches!(id, (0x3554, 0xFA09) | (0x05AC, 0x024F))
        && receiver
            .collections
            .iter()
            .any(|c| (c.usage_page, c.usage) == (0xFF04, 2))
    {
        return mchose_rapoo::query(receiver, activity, batch);
    }
    // 专用协议包含在线检查。离线或驱动占用时也要阻止通用协议重复查询。
    if hid_models::handles(receiver.vid, receiver.pid) {
        return hid_models::query(receiver, activity, batch);
    }
    if hid_accessories::exclusive(receiver) {
        return hid_accessories::query(receiver, activity, batch);
    }
    // SC360 和 AJ179 的查询码相同，睡眠帧语义不同，不得按另一款重发。
    if matches!(id, (0x248A, 0x5D2E) | (0x249A, 0x5C2F))
        && receiver.collections.iter().any(|c| {
            c.interface == Some(2)
                && matches!((c.usage_page, c.usage), (0xFF01, 0x10) | (1, 0))
                && !c.product_lower().contains("aj179")
        })
    {
        return mice::query(receiver, activity, batch);
    }
    if matches!(id, (0x3537, 0x0575 | 0x100B) | (0x2DC8, 0x310B)) {
        return gamepads::query(receiver, activity, batch);
    }
    // 不能对 Veekos 的只读 Feature 接口发送同 PID 的 MonsGeek 状态请求。
    if id == (0x3151, 0x5026)
        && receiver
            .collections
            .iter()
            .any(|c| c.product == "Veekos 2.4G Wireless Keyboard")
    {
        return keyboards::query(receiver, activity, batch);
    }
    // FB35 的电压版和多型号接收器必须确认身份，查询失败也不能再套用通用百分比协议。
    if id == (0x3554, 0xFB35)
        && receiver
            .collections
            .iter()
            .any(|c| matches!(c.product.as_str(), "Reload" | "2.4G Wireless 8K Receiver"))
    {
        return targeted::query(receiver, activity, batch);
    }
    for (_, provider) in PROVIDERS {
        batch.remaining()?;
        if let Some(readings) = provider(receiver, activity, batch)
            && !readings.is_empty()
        {
            return Some(readings);
        }
    }
    None
}
