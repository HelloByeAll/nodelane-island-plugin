//! 只用已枚举的同一 USB 父节点下的集合。验证完成之前不打开读写句柄。

use windows::Win32::Devices::{
    DeviceAndDriverInstallation::{CM_Get_DevNode_PropertyW, CR_SUCCESS},
    HumanInterfaceDevice::{HidP_Feature, HidP_Input, HidP_Output},
    Properties::{DEVPKEY_Device_HardwareIds, DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE},
};

use super::{Kind, Protocol, Protocol::*, UsbReceiver};
use crate::usb::{
    io::Collection,
    providers::reports::full_array,
    topology::{locate_devnode, parse_root_usb_instance},
};
use Kind::{Headphones, Keyboard, Mouse};

#[derive(Clone, Copy)]
pub(super) struct Model {
    pub id: (u16, u16),
    pub kind: Kind,
    pub name: &'static str,
    pub protocol: Protocol,
    product: Option<&'static str>,
    interface: Option<u8>,
    usage: (u16, u16),
}

const fn model(
    id: (u16, u16),
    kind: Kind,
    name: &'static str,
    product: Option<&'static str>,
    interface: Option<u8>,
    usage: (u16, u16),
    protocol: Protocol,
) -> Model {
    Model {
        id,
        kind,
        name,
        product,
        interface,
        usage,
        protocol,
    }
}

// 258A:02D7 的 X98 和 391D:2A06 的 V87 Pro V2 仍由 compx_atk 查询。
#[rustfmt::skip]
pub(super) const MODELS: &[Model] = &[
    model((0x046A, 0x00EC), Keyboard, "CHERRY MX 8.2 TKL Wireless", None, Some(0), (0xFF1C, 0x92), Cherry),
    model((0x046A, 0x01E8), Keyboard, "CHERRY PIXIU98", None, Some(1), (0xFF1C, 0x92), Cherry),
    model((0x05AC, 0x024F), Keyboard, "狼蛛 F98Pro V3", Some("F98Pro V3 Dongle"), Some(3), (0xFF60, 0x61), F98),
    model((0x0738, 0xA0AF), Mouse, "狼蛛 V5Pro", Some("AULA-V5Pro"), Some(2), (0xFF00, 0xFF00), V5),
    model((0x0B05, 0x1DB0), Mouse, "ROG Gladius IV Ace USB", Some("ROG GLADIUS IV ACE"), None, (0xFF01, 1), Gladius),
    model((0x0D8C, 0x0334), Headphones, "iKF-V11 Max", Some("iKF-V11 Max"), Some(3), (0xFF02, 2), Ikf),
    model((0x0D8C, 0x035B), Headphones, "钛度 THS326", None, None, (0xFF02, 2), Taidu),
    model((0x0E8D, 0x0101), Headphones, "怒喵 AM 充电盒", None, None, (0xFFA0, 1), AmCase),
    model((0x0ECB, 0x20D9), Headphones, "AKG N9 Hybrid", Some("AKG N9 Hybrid"), Some(3), (0xFF13, 1), N9),
    model((0x248A, 0x60AB), Mouse, "MicLink AiMouse", Some("AiMouse"), Some(2), (0xFF91, 0), AiMouse),
    model((0x258A, 0x02D7), Keyboard, "LEOBOG Hi87 Pro", Some("LB Hi87 Pro"), Some(3), (0xFF60, 0x61), Hi87),
    model((0x2B0D, 0x0168), Headphones, "雷魔人 Lomz Clear W", Some("Lomz Clear W"), None, (0xFF22, 0), ClearW),
    model((0x342D, 0xE554), Keyboard, "维咖 NUT108 2.4G", Some("NUT108 2.4G WIRELESS"), Some(2), (0xFF60, 0x61), Nut108),
    model((0x3554, 0xFB35), Mouse, "Ulu Games Reload", Some("Reload"), Some(1), (0xFF02, 2), Reload),
    model((0x35BB, 0xA239), Headphones, "HECATE G2 MAX 无线版", Some("HECATE G2 MAX无线版"), Some(3), (0xFF02, 2), G2Max),
    model((0x3654, 0x4255), Headphones, "戴灵 G4", Some("DaiLingG4"), Some(3), (0xFF02, 2), G4),
    model((0x36EB, 0x1074), Headphones, "SAVAGE TR50", Some("SAVAGE TR50"), Some(3), (0x008C, 1), Tr50),
    model((0x372E, 0x10AD), Mouse, "VGN 蜻蜓王", Some("VGN Dragonfly King"), Some(2), (0xFF10, 0x10), King),
    model((0x3837, 0x200E), Keyboard, "迈从 K87S 有线", Some("MCHOSE K87S"), Some(1), (1, 0), Glw),
    model((0x3837, 0x2020), Keyboard, "迈从 K99 V3 有线", Some("MCHOSE K99 V3"), None, (1, 0), Glw),
    model((0x3837, 0x3016), Keyboard, "迈从 G75 V2 有线", Some("MCHOSE G75 V2"), None, (0xFF00, 1), G75),
    model((0x391D, 0x1A2E), Mouse, "VGN 蜻蜓 F1 V2 SE+", None, Some(1), (0xFF04, 1), F1Se),
    model((0x391D, 0x1A37), Mouse, "VGN 蜻蜓 F1 V2 Pro+", None, Some(1), (0xFF04, 1), F1Pro),
    model((0x395A, 0x0004), Mouse, "Scyrox V12L", Some("V12L RECEIVER"), None, (0xFF00, 2), Scyrox),
    model((0x395A, 0x000A), Mouse, "Scyrox V12M Ultra", Some("V12M Ultra RECEIVER"), None, (0xFF00, 2), Scyrox),
    model((0x41E4, 0x2201), Keyboard, "迈从 G87 有线", Some("MCHOSE G87"), Some(1), (0xFF00, 1), G87),
    model((0x997C, 0x7003), Mouse, "黑爵 AJAZZ 8K", None, Some(2), (0xFF10, 0x10), Ajazz),
];

impl Model {
    pub(super) fn endpoint(
        self,
        mi: Option<u8>,
        col: Option<u8>,
        usage: (u16, u16),
        lengths: (usize, usize, usize),
    ) -> bool {
        if self.interface.is_some() && mi != self.interface {
            return false;
        }
        match self.protocol {
            ClearW => return matches!(usage.0, 0xFF22 | 0xFF82 | 0xFF90),
            F1Pro if usage == (0xFF00, 1) => return col == Some(1),
            _ if usage != self.usage => return false,
            _ => {}
        }
        match self.protocol {
            Tr50 | N9 | G2Max => col == Some(2),
            King => col == Some(4),
            G87 => col == Some(6),
            G4 | Nut108 => col.is_none(),
            // 三个同用途集合中只有 8/0/520 的接口提供电量 Feature。
            G75 => mi.is_some() && G75.accepts_lengths(lengths),
            _ => true,
        }
    }

    pub(super) fn resolve(mut self, product: &str, output_len: usize) -> Option<Self> {
        const GENERIC: &str = "2.4G Wireless 8K Receiver";
        if self.protocol == Reload && product == GENERIC {
            self.protocol = Shared8k;
            self.name = GENERIC;
        } else if self.product.is_some_and(|expected| product != expected) {
            return None;
        } else if self.protocol == Gladius && output_len == 64 {
            self.protocol = Gladius03;
        }
        Some(self)
    }
}

fn valid_path(c: &Collection) -> bool {
    let mut prefix = format!(r"\\?\hid#vid_{:04x}&pid_{:04x}", c.vid, c.pid);
    if let Some(mi) = c.interface {
        prefix.push_str(&format!("&mi_{mi:02x}"));
    }
    if let Some(col) = c.col {
        prefix.push_str(&format!("&col{col:02x}"));
    }
    prefix.push('#');
    c.path
        .get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(&prefix))
        && c.path.len() > prefix.len()
        && !c.path.contains('\0')
}

fn revision(receiver: &UsbReceiver) -> Option<u16> {
    // 同一复合设备的接口共享 bcdDevice；查 USB 父节点的硬件 ID，无需打开旁证接口。
    let node = locate_devnode(&receiver.instance)?;
    let mut kind = DEVPROPTYPE::default();
    let mut ids = [0u16; 512];
    let mut bytes = size_of_val(&ids) as u32;
    // SAFETY: ids 为可写 UTF-16 缓冲区，长度按字节传入，读取前检查返回类型和长度。
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_HardwareIds,
            &mut kind,
            Some(ids.as_mut_ptr().cast()),
            &mut bytes,
            0,
        )
    };
    if status != CR_SUCCESS || kind != DEVPROP_TYPE_STRING_LIST || !bytes.is_multiple_of(2) {
        return None;
    }
    let ids = String::from_utf16(ids.get(..bytes as usize / 2)?)
        .ok()?
        .to_ascii_uppercase();
    let prefix = format!(
        r"USB\VID_{:04X}&PID_{:04X}&REV_",
        receiver.vid, receiver.pid
    );
    let mut revisions = ids.split('\0').filter_map(|id| id.strip_prefix(&prefix));
    let rev = revisions.next()?;
    if rev.len() != 4 || revisions.next().is_some() {
        return None;
    }
    u16::from_str_radix(rev, 16).ok()
}

impl Protocol {
    pub(super) fn accepts_lengths(self, (input, output, feature): (usize, usize, usize)) -> bool {
        let len = self.request().len();
        match self {
            G75 => (input, output, feature) == (8, 0, len),
            G87 => feature == len,
            N9 | King | G2Max | G4 | Tr50 | Nut108 => (input, output, feature) == (len, len, 0),
            _ => (input, output) == (len, len),
        }
    }
}

fn reports(c: &Collection, protocol: Protocol) -> bool {
    if !protocol.accepts_lengths((c.input_len, c.output_len, c.feature_len)) {
        return false;
    }
    let bytes = protocol.request();
    let len = bytes.len();
    let out = bytes[0];
    if matches!(protocol, G75 | G87) {
        return c.supports_feature(out)
            && ((0..=u8::MAX).all(|id| id == out || !c.supports_feature(id))
                || (protocol == G87 && full_array(c, HidP_Feature, out, len)));
    }
    let input = if protocol == N9 { 7 } else { out };
    if !c.supports_pair(input, out) {
        return false;
    }
    let strict = matches!(
        protocol,
        N9 | G2Max
            | King
            | G4
            | Nut108
            | Tr50
            | Gladius
            | Gladius03
            | Ikf
            | Glw
            | Shared8k
            | Reload
    );
    // unique_output_id 只遍历非零编号；无编号报告也须排除混用的其他 ID。
    let single_output = (0..=u8::MAX).all(|id| id == out || !c.supports_output(id));
    (single_output || (!strict && out != 0 && full_array(c, HidP_Output, out, len)))
        && (c.unique_input_id() == Some(input)
            || (!strict && input != 0 && full_array(c, HidP_Input, input, len)))
}

fn layout(receiver: &UsbReceiver, c: &Collection, protocol: Protocol) -> bool {
    match protocol {
        Nut108 => return c.manufacturer == "LEKU" && revision(receiver) == Some(0x2004),
        // 只有 0100 固件允许以双向唯一 D0 和 Windows 初始化结果补证数组长度。
        G2Max => {
            return (full_array(c, HidP_Input, 0xD0, 64) && full_array(c, HidP_Output, 0xD0, 64))
                || revision(receiver) == Some(0x0100);
        }
        Tr50 | G4 | Shared8k => {}
        _ => return true,
    }
    let peers = &receiver.collections;
    if peers.iter().enumerate().any(|(i, p)| {
        (p.vid, p.pid) != (c.vid, c.pid)
            || p.product != c.product
            || !valid_path(p)
            || peers[..i]
                .iter()
                .any(|q| q.path.eq_ignore_ascii_case(&p.path))
    }) {
        return false;
    }
    let sibling = |mi, page, usage| {
        let mut matches = peers
            .iter()
            .filter(|p| (p.interface, p.usage_page, p.usage) == (Some(mi), page, usage));
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    };
    match protocol {
        // 升级模式与正常模式共用 PID，必须看到正常的消费控制集合。
        Tr50 => {
            peers.len() == 2
                && c.manufacturer == "GTAI"
                && revision(receiver) == Some(0x0100)
                && sibling(3, 0x0C, 1).is_some_and(|p| {
                    p.manufacturer == c.manufacturer
                        && p.col == Some(1)
                        && (p.input_len, p.output_len) == (3, 0)
                })
        }
        // MI_04 只用于区分 G3/G4，不在该接口发送任何查询。
        G4 => {
            c.manufacturer == "Jieli Technology"
                && revision(receiver) == Some(0x0100)
                && sibling(4, 0xFF02, 2).is_some_and(|p| {
                    p.manufacturer == c.manufacturer && (p.input_len, p.output_len) == (64, 64)
                })
        }
        Shared8k => sibling(1, 0xFF03, 0).is_some() && sibling(1, 0xFF04, 2).is_some(),
        _ => false,
    }
}

pub(super) fn select(receiver: &UsbReceiver) -> Option<(&Collection, Model)> {
    let model = *MODELS
        .iter()
        .find(|m| m.id == (receiver.vid, receiver.pid))?;
    let (_, vid, pid) = parse_root_usb_instance(&receiver.instance)?;
    if (vid, pid) != model.id {
        return None;
    }
    // 先数端点再看名称，避免缺产品串的同用途集合掩盖冲突。
    // Clear W 的三个厂商页共存，只有双向 55/64 能区分目标。
    let mut candidates = receiver.collections.iter().filter(|c| {
        (c.vid, c.pid) == model.id
            && model.endpoint(
                c.interface,
                c.col,
                (c.usage_page, c.usage),
                (c.input_len, c.output_len, c.feature_len),
            )
            && (model.protocol != ClearW || reports(c, ClearW))
    });
    let col = candidates.next()?;
    if candidates.next().is_some() || !valid_path(col) {
        return None;
    }
    let model = model.resolve(&col.product, col.output_len)?;
    if (model.protocol != ClearW && !reports(col, model.protocol))
        || !layout(receiver, col, model.protocol)
    {
        return None;
    }
    Some((col, model))
}
