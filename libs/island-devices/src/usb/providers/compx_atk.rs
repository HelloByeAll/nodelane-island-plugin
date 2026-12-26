//! CompX, ATK, VGN, and VXE 2.4G wireless peripheral battery protocols.
//!
//! Clean-room pure-Rust implementation covering:
//! - CompX 17-byte report `0x08` (`0xFF02:0x0002` / `0xFF04:0x0002` interrupt & `0xFF04:0x0001` feature),
//!   including ATK 8K Nano-L (`373B:11FE`), ATK 8K Nano-M (`373B:12E9`), VGN F1 MOBA (`3554:F503`),
//!   IPI Qi Pro (`3554:FB4F`), IO Aurora (`3554:FB08`/`FB09`), and Pulsar XS-1 `ReadCIDMID` (`0x10`)
//! - CompX 20-byte report `0x13` keyboards (`3554:FA09`/`FA0A`, `258A:0150`/`01BB`, X98 `258A:0233`)
//! - VGN Beiying N75 V2 / V108 / V87 V2 / V98 Pro V3: `0x13` receiver, `0x09` wired feature
//! - ATK BitMouse / Nano (`0xFF05:0x0001`), NearLink X1 / F1 / A9, HECHI、Holtek 和 HFD 键盘
//! - ATK N9 V2 Ultimate / Pro / Ultra 耳机：`0xFF90:0x0001` 报告 `0x55`；初代在 special_io
//! - ATK Mercury、VGN Siren V2 和 ZHOU 耳机
//! - Evision `0x04`/`0x1A` keyboards on `0xFF1C:0x0092`: ATK Z87 Pro / ATK Keyboards (`0x373B`),
//!   ATK V75X & VGN V98 Pro V2 (`320F:5088` / `320F:5055`), VGN N75 PRO / S99 & VXE V87 (`320F:5088`)
//! - VGN Neon75 feature report `0x00` (`3151:5038` on `0xFFFF:0x0002`)
//! - VGN Falcon 3 report `0xA0` (`391D:1A2A` on `0xFFA0:0x0002`, 33B & 64B variants)
//! - VGN Dragonfly YJX `0x30`, ryMs `0xF7`/`0x8A`, KC2 `0xB3`->`0xB4`, F1 `25A7:FA7C` 双集合
//! - VGN Dragonfly F2 Turbo+ (`391D:1A31`) Y2 `col05` online + battery reports
//! - Bytech 键盘：V87 Pro V2、V98 Pro V4、ATK BYKB 与 GravaStar Mercury K98 Pro
//! - EWEADN X98 8K: Bytech `0x87` (`258A:02D7`) and Wireless8K `0x66` (`372E:106C`)

use std::time::{Duration, Instant};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_REPORT_TYPE, HIDP_VALUE_CAPS, HidP_Feature,
    HidP_GetButtonCaps, HidP_GetCaps, HidP_GetValueCaps, HidP_Input, HidP_Output,
};

mod dedicated;
mod zhou;

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        catalog::{
            VGN_V98_PRO_V2, atk_n9_v2_receiver, is_vgn_v98_pro_v2, vgn_beiying_product,
            vgn_beiying_receiver, x98_receiver_name,
        },
        io::{
            Collection, HIDP_STATUS_SUCCESS, HidHandle, any_keyboard_key_pressed, compx_checksum,
            strip_zero_report_id, sum_u8,
        },
        topology::parse_root_usb_instance,
    },
};

const ATK_VID: u16 = 0x373B;
const COMPX_VID: u16 = 0x3554;
const EVISION_VID: u16 = 0x320F;
const VGN_NEW_VID: u16 = 0x391D;
const YICHIP_VID: u16 = 0x3151;
const SINOWEALTH_VID: u16 = 0x258A;
const PULSAR_VID: u16 = 0x3710;

const COMPX_LEN: usize = 17;
const COMPX_REPORT_ID: u8 = 0x08;
const COMPX_CMD_ONLINE: u8 = 0x03;
const COMPX_CMD_POWER: u8 = 0x04;
const COMPX_CMD_MODEL: u8 = 0x10;

const COMPX_KB_LEN: usize = 20;
const COMPX_KB_REPORT_ID: u8 = 0x13;
const COMPX_KB_CMD_IDENTITY: u8 = 0x05;
const COMPX_KB_CMD_ONLINE: u8 = 0x07;
const COMPX_KB_CMD_BATTERY: u8 = 0x4A;

const BITMOUSE_LEN: usize = 64;
const BITMOUSE_REPORT_ID: u8 = 0x08;
const BITMOUSE_MARKER: u8 = 0x72;
const BITMOUSE_CMD_BATTERY: u8 = 0x07;
const BITMOUSE_CMD_CHARGING: u8 = 0x0F;

const ATK_KB_REFRESH: Duration = Duration::from_secs(300);
const ATK_KB_RETRY: Duration = Duration::from_secs(30);
const MOUSE_SLEEP_RETRY: Duration = Duration::from_secs(30);
const MOUSE_ACTIVITY_WINDOW: Duration = Duration::from_millis(25);

const V87_PRODUCTS: &[&str] = &[
    "vxe v87",
    "vxe v87 rgb",
    "vxe v87 2.4g dongle",
    "vgn v87",
    "vgn v87 2.4g dongle",
];

const ATK_Z87_PRO: [u16; 2] = [0x1012, 0x1013];
const ATK_KEYBOARDS: [u16; 9] = [
    0x1023, 0x1029, 0x10DA, 0x118D, 0x118F, 0x11FB, 0x305F, 0x3060, 0x4288,
];

// Nano 只查接收器，按描述符选择输入 ID；即使失败也不能退到通用 BitMouse 或 CompX。
const ATK_NANO: &[u16] = &[
    0x1155, 0x11DC, 0x1216, 0x124F, 0x1290, 0x1291, 0x12CD, 0x12D1, 0x12EA, 0x12F5, 0x1302, 0x1315,
    0x1332, 0x133E, 0x133F, 0x1346, 0x1347, 0x1348, 0x134B, 0x1375,
];

const BIT_MOUSE: &[u16] = &[
    0x1154, 0x11DB, 0x1211, 0x1213, 0x1214, 0x1215, 0x1222, 0x1223, 0x1224, 0x123A, 0x124C, 0x124D,
    0x1251, 0x1263, 0x1264, 0x1268, 0x1273, 0x127B, 0x1287, 0x1288, 0x128F, 0x1299, 0x129A, 0x129E,
    0x12AF, 0x12B1, 0x12CE, 0x12D0, 0x12D2, 0x12D9, 0x12DC, 0x12DE, 0x12E1, 0x12E3, 0x12EC, 0x12F1,
    0x1300, 0x1301, 0x1304, 0x1305, 0x1306, 0x1307, 0x1308, 0x130E, 0x130F, 0x1310, 0x1311, 0x1312,
    0x1314, 0x1319, 0x1337, 0x1338,
];

/// Hardware-verified CompX 17-byte `0xFF02:0x0002` models (never fall through to other vendor frames).
const COMPX_FRAMED: &[(u16, u16)] = &[
    (0x373B, 0x12DA),
    (0x373B, 0x101B),
    (0x373B, 0x101A),
    (0x373B, 0x1303),
    (0x373B, 0x11D9),
    (0x373B, 0x11E4),
    (0x373B, 0x1278),
    (0x373B, 0x1015),
    (0x373B, 0x12A9),
    (0x373B, 0x1293),
    (0x373B, 0x10C9),
    (0x373B, 0x10C7),
    (0x373B, 0x1085),
    (0x373B, 0x1031),
    (0x373B, 0x102E),
    (0x373B, 0x11B6),
    (0x373B, 0x104D),
    (0x373B, 0x103F),
    (0x373B, 0x1040),
    (0x373B, 0x104C),
    (0x373B, 0x11D8),
    (0x373B, 0x12E9),
    (0x3554, 0xF508),
    (0x3554, 0xF507),
    (0x3554, 0xF58A),
    (0x3554, 0xF58C),
    (0x3554, 0xF58E),
    (0x3554, 0xF58F),
    (0x3554, 0xFB56),
    (0x3554, 0xFB57),
    (0x3554, 0xF503),
    (0x3554, 0xF502),
    (0x3554, 0xFB3E),
    (0x3554, 0xFB3D),
    (0x3554, 0xF524),
    (0x3554, 0xF526),
    (0x3554, 0xF5F7),
    (0x3554, 0xF5F6),
    (0x3554, 0xF5DF),
    (0x3554, 0xF5DE),
    (0x3554, 0xF5DC),
    (0x3554, 0xF505),
    (0x3554, 0xF506),
    (0x3554, 0xF5D5),
    (0x3554, 0xF55E),
    (0x3554, 0xF523),
    (0x3554, 0xF510),
    (0x3554, 0xF50F),
    (0x3554, 0xF517),
    (0x3554, 0xF50D),
    (0x3710, 0x5406),
    (0x3710, 0x3414),
    (0x3770, 0x0200),
    (0x3770, 0x0100),
    (0x35BB, 0xD3FB),
    (0x35BB, 0xD3FD),
    (0x35BB, 0xD3FA),
    (0x35BB, 0xD3FC),
    (0x260D, 0x1175),
    (0x260D, 0x1193),
    (0x260D, 0x1154),
    (0x260D, 0x1196),
    (0x1B1C, 0x2B2A),
    (0x1B1C, 0x2B34),
    (0x1B1C, 0x2B35),
];

/// Official driver CompX models (sorted by `(vid, pid)` for binary search).
const COMPX_OFFICIAL: &[(u16, u16)] = &[
    (0x260D, 0x1108),
    (0x260D, 0x1114),
    (0x260D, 0x1115),
    (0x260D, 0x1135),
    (0x260D, 0x1156),
    (0x260D, 0x1163),
    (0x260D, 0x1219),
    (0x260D, 0x1227),
    (0x260D, 0x1238),
    (0x260D, 0x1246),
    (0x260D, 0x1257),
    (0x260D, 0x1258),
    (0x260D, 0x1261),
    (0x260D, 0x1288),
    (0x260D, 0x1333),
    (0x3554, 0xF50A),
    (0x3554, 0xF50B),
    (0x3554, 0xF50E),
    (0x3554, 0xF511),
    (0x3554, 0xF515),
    (0x3554, 0xF516),
    (0x3554, 0xF545),
    (0x3554, 0xF546),
    (0x3554, 0xF548),
    (0x3554, 0xF549),
    (0x3554, 0xF54B),
    (0x3554, 0xF54C),
    (0x3554, 0xF54D),
    (0x3554, 0xF54F),
    (0x3554, 0xF564),
    (0x3554, 0xF566),
    (0x3554, 0xF567),
    (0x3554, 0xF575),
    (0x3554, 0xF576),
    (0x3554, 0xF577),
    (0x3554, 0xF58D),
    (0x3554, 0xF59F),
    (0x3554, 0xF5A0),
    (0x3554, 0xF5B2),
    (0x3554, 0xF5B3),
    (0x3554, 0xF5B5),
    (0x3554, 0xF5F4),
    (0x3554, 0xF809),
    (0x3554, 0xFB12),
    (0x3554, 0xFB1D),
    (0x3554, 0xFB1E),
    (0x3554, 0xFB23),
    (0x3554, 0xFB25),
    (0x3554, 0xFB26),
    (0x3554, 0xFB35),
    (0x3554, 0xFB36),
    (0x3554, 0xFB43),
    (0x3554, 0xFB44),
    (0x3554, 0xFB45),
    (0x3554, 0xFB47),
    (0x3554, 0xFB48),
    (0x3554, 0xFB49),
    (0x3554, 0xFB4A),
    (0x3554, 0xFB4B),
    (0x3554, 0xFB50),
    (0x3554, 0xFB51),
    (0x3554, 0xFB52),
    (0x3554, 0xFB53),
    (0x3554, 0xFB54),
    (0x3554, 0xFB55),
    (0x3554, 0xFB58),
    (0x3554, 0xFB59),
    (0x3554, 0xFB5E),
    (0x3554, 0xFB5F),
    (0x3710, 0x3415),
    (0x3710, 0x3501),
    (0x3710, 0x3502),
    (0x3710, 0x3503),
    (0x3710, 0x3504),
    (0x3710, 0x3505),
    (0x3710, 0x3506),
    (0x3710, 0x3507),
    (0x3710, 0x3508),
    (0x3710, 0x3509),
    (0x3710, 0x3510),
    (0x3710, 0x3511),
    (0x3710, 0x3512),
    (0x3710, 0x3513),
    (0x3710, 0x3514),
    (0x3710, 0x3515),
    (0x3710, 0x3516),
    (0x3710, 0x3517),
    (0x3710, 0x3518),
    (0x3710, 0x3519),
    (0x3710, 0x3520),
    (0x3710, 0x3521),
    (0x3710, 0x3522),
    (0x3710, 0x3523),
    (0x3710, 0x3524),
    (0x3710, 0x3525),
    (0x3710, 0x3526),
    (0x3710, 0x3527),
    (0x3710, 0x3528),
    (0x3710, 0x3529),
    (0x3710, 0x3601),
    (0x3710, 0x3603),
    (0x3710, 0x3604),
    (0x3710, 0x3605),
    (0x3710, 0x3606),
    (0x3710, 0x3607),
    (0x3710, 0x3608),
    (0x3710, 0x3609),
    (0x3710, 0x3610),
    (0x3710, 0x3611),
    (0x3710, 0x3612),
    (0x3710, 0x3613),
    (0x3710, 0x3614),
    (0x3710, 0x3615),
    (0x3710, 0x3618),
    (0x3710, 0x3619),
    (0x3710, 0x5407),
    (0x3710, 0x5501),
    (0x3710, 0x5502),
    (0x3710, 0x5503),
    (0x3710, 0x5504),
    (0x3710, 0x5601),
    (0x3710, 0x5603),
    (0x3710, 0x7501),
    (0x3710, 0x7502),
    (0x3710, 0x7503),
    (0x3710, 0x7504),
    (0x3710, 0x7505),
    (0x3710, 0x7506),
    (0x3710, 0x7507),
    (0x3710, 0x7508),
    (0x3710, 0x7509),
    (0x3710, 0x7510),
    (0x3710, 0x7601),
    (0x3710, 0x7602),
    (0x3710, 0x7603),
    (0x3710, 0x7604),
    (0x3710, 0x7605),
    (0x3710, 0x9502),
    (0x3710, 0x9503),
    (0x3710, 0x9601),
    (0x373B, 0x1014),
    (0x373B, 0x1016),
    (0x373B, 0x1017),
    (0x373B, 0x1018),
    (0x373B, 0x1019),
    (0x373B, 0x102F),
    (0x373B, 0x1030),
    (0x373B, 0x103C),
    (0x373B, 0x103D),
    (0x373B, 0x103E),
    (0x373B, 0x1045),
    (0x373B, 0x104A),
    (0x373B, 0x104B),
    (0x373B, 0x105B),
    (0x373B, 0x1065),
    (0x373B, 0x1066),
    (0x373B, 0x1067),
    (0x373B, 0x1068),
    (0x373B, 0x1069),
    (0x373B, 0x106A),
    (0x373B, 0x1084),
    (0x373B, 0x1086),
    (0x373B, 0x1087),
    (0x373B, 0x10AC),
    (0x373B, 0x10C8),
    (0x373B, 0x10CA),
    (0x373B, 0x10CB),
    (0x373B, 0x10CC),
    (0x373B, 0x10E7),
    (0x373B, 0x10E8),
    (0x373B, 0x10E9),
    (0x373B, 0x10FD),
    (0x373B, 0x1106),
    (0x373B, 0x1107),
    (0x373B, 0x110D),
    (0x373B, 0x110E),
    (0x373B, 0x1115),
    (0x373B, 0x1116),
    (0x373B, 0x1117),
    (0x373B, 0x111B),
    (0x373B, 0x1135),
    (0x373B, 0x113E),
    (0x373B, 0x113F),
    (0x373B, 0x1149),
    (0x373B, 0x114A),
    (0x373B, 0x114B),
    (0x373B, 0x114C),
    (0x373B, 0x1157),
    (0x373B, 0x1158),
    (0x373B, 0x1159),
    (0x373B, 0x115B),
    (0x373B, 0x115C),
    (0x373B, 0x115D),
    (0x373B, 0x115E),
    (0x373B, 0x11A0),
    (0x373B, 0x11A6),
    (0x373B, 0x11A7),
    (0x373B, 0x11A9),
    (0x373B, 0x11AA),
    (0x373B, 0x11AB),
    (0x373B, 0x11B3),
    (0x373B, 0x11C8),
    (0x373B, 0x11CC),
    (0x373B, 0x11CD),
    (0x373B, 0x11CE),
    (0x373B, 0x11CF),
    (0x373B, 0x11D2),
    (0x373B, 0x11DD),
    (0x373B, 0x11E3),
    (0x373B, 0x11E5),
    (0x373B, 0x11E7),
    (0x373B, 0x11EC),
    (0x373B, 0x11ED),
    (0x373B, 0x11F0),
    (0x373B, 0x11F2),
    (0x373B, 0x11F3),
    (0x373B, 0x11F4),
    (0x373B, 0x11F5),
    (0x373B, 0x11F6),
    (0x373B, 0x11F7),
    (0x373B, 0x11F9),
    (0x373B, 0x11FD),
    (0x373B, 0x11FE),
    (0x373B, 0x1201),
    (0x373B, 0x120A),
    (0x373B, 0x120B),
    (0x373B, 0x120D),
    (0x373B, 0x120E),
    (0x373B, 0x121F),
    (0x373B, 0x1230),
    (0x373B, 0x1245),
    (0x373B, 0x1246),
    (0x373B, 0x1248),
    (0x373B, 0x1249),
    (0x373B, 0x124A),
    (0x373B, 0x124E),
    (0x373B, 0x1256),
    (0x373B, 0x125A),
    (0x373B, 0x1266),
    (0x373B, 0x1269),
    (0x373B, 0x126C),
    (0x373B, 0x126D),
    (0x373B, 0x126E),
    (0x373B, 0x126F),
    (0x373B, 0x1270),
    (0x373B, 0x1271),
    (0x373B, 0x1272),
    (0x373B, 0x1273),
    (0x373B, 0x1274),
    (0x373B, 0x1279),
    (0x373B, 0x127A),
    (0x373B, 0x127C),
    (0x373B, 0x127E),
    (0x373B, 0x127F),
    (0x373B, 0x1285),
    (0x373B, 0x1286),
    (0x373B, 0x1289),
    (0x373B, 0x128A),
    (0x373B, 0x128B),
    (0x373B, 0x128C),
    (0x373B, 0x128D),
    (0x373B, 0x128E),
    (0x373B, 0x1292),
    (0x373B, 0x1296),
    (0x373B, 0x129B),
    (0x373B, 0x129C),
    (0x373B, 0x129D),
    (0x373B, 0x12A2),
    (0x373B, 0x12A7),
    (0x373B, 0x12A8),
    (0x373B, 0x12AB),
    (0x373B, 0x12AF),
    (0x373B, 0x12B0),
    (0x373B, 0x12B3),
    (0x373B, 0x12B4),
    (0x373B, 0x12BF),
    (0x373B, 0x12C6),
    (0x373B, 0x12CC),
    (0x373B, 0x12D7),
    (0x373B, 0x12F7),
    (0x373B, 0x12F9),
    (0x373B, 0x12FA),
    (0x373B, 0x12FB),
    (0x373B, 0x12FF),
    (0x373B, 0x1316),
    (0x373B, 0x131A),
    (0x373B, 0x132A),
    (0x373B, 0x132B),
    (0x373B, 0x133B),
    (0x373B, 0x1340),
    (0x373B, 0x1341),
    (0x373B, 0x1342),
    (0x373B, 0x1358),
    (0x373B, 0x1359),
    (0x373B, 0x1363),
    (0x391D, 0x1005),
    (0x391D, 0x101D),
    (0x391D, 0x102D),
    (0x391D, 0x1032),
    (0x391D, 0x1034),
    (0x391D, 0x1035),
    (0x391D, 0x1036),
    (0x391D, 0x1038),
    (0x391D, 0x1039),
    (0x391D, 0x1A05),
    (0x391D, 0x1A1A),
    (0x391D, 0x1A2F),
    (0x391D, 0x1A30),
    (0x391D, 0x1A31),
    (0x391D, 0x1A32),
    (0x391D, 0x1A33),
];

/// 额外确认使用 FF02:0002 双向 17 字节报告 08 的设备，含有线型号。
const COMPX_EXTRA: &[(u16, u16)] = &[
    (0x33E4, 0x3854),
    (0x3554, 0xF500),
    (0x3554, 0xF520),
    (0x3554, 0xF522),
    (0x3554, 0xF527),
    (0x3554, 0xF55D),
    (0x3554, 0xF5A2),
    (0x3554, 0xF5A9),
    (0x3554, 0xF5AC),
    (0x3554, 0xF5BB),
    (0x3554, 0xF5E1),
    (0x3554, 0xFB29),
    (0x3554, 0xFB2A),
    (0x3554, 0xFB63),
    (0x35BB, 0xD017),
    (0x3770, 0x0300),
];

#[derive(Default)]
struct MousePollState {
    asleep: bool,
    last_probe: Option<Instant>,
}

#[derive(Default)]
struct PulsarModelState {
    queried: bool,
    name: Option<&'static str>,
}

#[derive(Default)]
struct AtkKeyboardState {
    sequence: u16,
    label: String,
    path: String,
    cached: Option<(u8, bool)>,
    fresh_at: Option<Instant>,
    tried_at: Option<Instant>,
}

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x1B1C
            | 0x25A7
            | SINOWEALTH_VID
            | 0x260D
            | YICHIP_VID
            | EVISION_VID
            | 0x33E4
            | COMPX_VID
            | 0x35BB
            | PULSAR_VID
            | 0x372E
            | ATK_VID
            | 0x3770
            | VGN_NEW_VID
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if !supports_vid(receiver.vid) {
        return None;
    }
    let (vid, pid) = (receiver.vid, receiver.pid);
    let (_, parent_vid, parent_pid) = parse_root_usb_instance(&receiver.instance)?;
    if (parent_vid, parent_pid) != (vid, pid) {
        return None;
    }
    if let Some((_, name)) = atk_n9_v2_receiver(vid, pid) {
        return query_atk_n9_v2(receiver, batch, name);
    }
    if let Some((dongle, name)) = vgn_beiying_receiver(vid, pid) {
        return query_vgn_beiying(receiver, batch, name, pid != dongle);
    }

    match (vid, pid) {
        // Dedicated descriptor-verified ATK / VGN / VXE / CompX receivers
        (ATK_VID, 0x107C) => return dedicated::mercury(receiver, activity, batch),
        (ATK_VID, 0x111F | 0x114E) => return dedicated::hfd(receiver, batch),
        (ATK_VID, 0x1196 | 0x1148) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "hechi", |r, _, b| {
                dedicated::hechi(r, b)
            });
        }
        (ATK_VID, 0x100F | 0x10D8 | 0x10F0 | 0x10F1 | 0x1178) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "holtek", |r, _, b| {
                dedicated::holtek(r, b)
            });
        }
        (0x25A7, 0xFA7C)
            if receiver
                .collections
                .iter()
                .any(|c| vgn_f1_identity(&c.manufacturer, &c.product)) =>
        {
            return with_mouse_sleep_gate(receiver, activity, batch, "vgn_f1", |r, _, b| {
                dedicated::vgn_f1(r, b)
            });
        }
        (0x372E, 0x10BB) => return zhou::query(receiver, batch),
        (VGN_NEW_VID, 0x0010 | 0x0003) => return dedicated::siren(receiver, batch),
        (VGN_NEW_VID, _) if dedicated::ry_ms_model(pid).is_some() => {
            return with_mouse_sleep_gate(receiver, activity, batch, "ry_ms", |r, _, b| {
                dedicated::ry_ms(r, b)
            });
        }
        (ATK_VID, 0x11FE) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "atk_nano_l", |r, _, b| {
                query_atk_nano_receiver(r, b)
            });
        }
        (ATK_VID, 0x12E9) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "atk_nano_m", |r, _, b| {
                query_atk_nano_m(r, b)
            });
        }
        (ATK_VID, 0x108C | 0x108B | 0x1179 | 0x1156 | 0x11B5) => {
            return with_mouse_sleep_gate(
                receiver,
                activity,
                batch,
                "atk_nearlink",
                query_atk_nearlink,
            );
        }
        (ATK_VID, 0x1119 | 0x111A) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "compx_feat", |r, _, b| {
                query_compx_feature(r, b)
            });
        }
        (ATK_VID, _) if ATK_NANO.contains(&pid) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "bitmouse_nano", |r, _, b| {
                query_atk_nano_bitmouse(r, b)
            });
        }
        (ATK_VID, _) if is_atk_evision_keyboard_pid(pid) => {
            return query_atk_evision_06_keyboard(receiver, activity, batch);
        }
        (YICHIP_VID, 0x5038) => return query_vgn_neon75(receiver, batch),
        (EVISION_VID, 0x5088 | 0x5055) => {
            return query_shared_320f_keyboard(receiver, activity, batch);
        }
        (COMPX_VID, 0xFA09 | 0xFA0A) | (SINOWEALTH_VID, 0x0150 | 0x01BB | 0x0233) => {
            return query_compx_keyboard_13(receiver, batch);
        }
        (SINOWEALTH_VID, 0x02D7) | (0x372E, 0x106C) => {
            return query_x98_8k(receiver, activity, batch);
        }
        (COMPX_VID, 0xFB4F) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "ipi_qi_pro", |r, _, b| {
                query_ipi_qi_pro(r, b)
            });
        }
        (COMPX_VID, 0xFB08 | 0xFB09) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "io_aurora", |r, _, b| {
                query_io_aurora(r, b)
            });
        }
        (VGN_NEW_VID, 0x1A01 | 0x1A03 | 0x1A09) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "vgn_yjx", |r, _, b| {
                query_vgn_dragonfly_3(r, b)
            });
        }
        (VGN_NEW_VID, _) if kc2_model(pid).is_some() => {
            return with_mouse_sleep_gate(receiver, activity, batch, "vgn_kc2", |r, _, b| {
                query_vgn_turbo_plus_kc2(r, b)
            });
        }
        (VGN_NEW_VID, 0x1A2A) => {
            return with_mouse_sleep_gate(receiver, activity, batch, "vgn_falcon3", |r, _, b| {
                query_vgn_falcon3(r, b)
            });
        }
        (VGN_NEW_VID, 0x1A31)
            if receiver
                .collections
                .iter()
                .any(is_vgn_f2_turbo_plus_collection) =>
        {
            return with_mouse_sleep_gate(receiver, activity, batch, "vgn_f2_tp", |r, _, b| {
                query_vgn_f2_turbo_plus(r, b)
            });
        }
        (VGN_NEW_VID, 0x2A06) => return query_vgn_v87_pro_v2(receiver, batch),
        (VGN_NEW_VID, 0x2A03 | 0x2A04 | 0x2A0A | 0x200B | 0x200C | 0x201C)
        | (ATK_VID, 0x1242 | 0x1244 | 0x124B | 0x1255)
        | (0x372E, 0x10E5 | 0x10FE) => return query_bytech_v4(receiver, activity, batch),
        _ => {}
    }

    // `3554:F503` is VGN F1 MOBA when the receiver identifies as `"VGN Mouse 2.4G Receiver"`;
    // otherwise only falls back to `COMPX_FRAMED` if no VGN F1 MOBA product string is present.
    if (vid, pid) == (COMPX_VID, 0xF503)
        && receiver
            .collections
            .iter()
            .any(|c| c.product_lower() == "vgn mouse 2.4g receiver")
    {
        return with_mouse_sleep_gate(receiver, activity, batch, "vgn_f1_moba", |r, _, b| {
            query_vgn_f1_moba(r, b)
        });
    }

    // Hardware-measured COMPX_FRAMED models never fall into BitMouse or other vendor protocols.
    if is_compx_framed(vid, pid) {
        return with_mouse_sleep_gate(receiver, activity, batch, "compx_framed", |r, a, b| {
            query_compx_framed_mouse(r, a, b)
        });
    }

    if is_compx_official_or_extra(vid, pid) && has_compx_framed_collection(&receiver.collections) {
        return with_mouse_sleep_gate(receiver, activity, batch, "compx_official", |r, a, b| {
            query_compx_framed_mouse(r, a, b)
        });
    }

    if vid == ATK_VID && is_bit_mouse_pid(pid) {
        return with_mouse_sleep_gate(receiver, activity, batch, "bitmouse_std", |r, _, b| {
            query_atk_bitmouse_standard(r, b)
        });
    }

    None
}

fn is_compx_framed(vid: u16, pid: u16) -> bool {
    COMPX_FRAMED.contains(&(vid, pid))
}

fn is_compx_official_or_extra(vid: u16, pid: u16) -> bool {
    COMPX_OFFICIAL.binary_search(&(vid, pid)).is_ok() || COMPX_EXTRA.contains(&(vid, pid))
}

fn is_bit_mouse_pid(pid: u16) -> bool {
    BIT_MOUSE.binary_search(&pid).is_ok()
}

fn is_atk_evision_keyboard_pid(pid: u16) -> bool {
    ATK_Z87_PRO.contains(&pid) || ATK_KEYBOARDS.contains(&pid)
}

pub(crate) fn vgn_f1_identity(manufacturer: &str, product: &str) -> bool {
    manufacturer == "Compx" && product == "VGN F1"
}

fn unique_collection(
    collections: &[Collection],
    mut pred: impl FnMut(&Collection) -> bool,
) -> Option<&Collection> {
    let mut iter = collections.iter().filter(|c| pred(c));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

// 先按物理设备、厂商用途检查唯一性，不能靠报告长度筛掉同用途的歧义集合。
fn endpoint(receiver: &UsbReceiver, usage: (u16, u16)) -> Option<&Collection> {
    unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid) && (c.usage_page, c.usage) == usage
    })
}

// 只在 HID 路径的硬件 ID 段核对接口；序列号里的 MI、Col 字样不能用来选择集合。
fn hid_path_suffix(path: &str, vid: u16, pid: u16) -> Option<String> {
    let (kind, rest) = path.split_once('#')?;
    let (hardware, instance) = rest.split_once('#')?;
    if !kind.eq_ignore_ascii_case(r"\\?\hid")
        || instance.is_empty()
        || instance.contains(['\\', '/', '\0'])
        || instance.contains(char::is_whitespace)
    {
        return None;
    }
    let hardware = hardware.to_ascii_uppercase();
    let mut suffix = hardware.strip_prefix(&format!("VID_{vid:04X}&PID_{pid:04X}"))?;
    if let Some(rev) = suffix.strip_prefix("&REV_") {
        if !rev.get(..4)?.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        suffix = &rev[4..];
    }
    (suffix.is_empty()
        || (suffix.starts_with('&')
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'&' | b'_'))))
    .then(|| suffix.to_owned())
}

// 集合长度只是各报告的最大值。每个 ID 必须能独立证明为一个完整的字节数组。
fn byte_layout(values: &[HIDP_VALUE_CAPS], id: u8, max: usize) -> Option<usize> {
    let mut lengths = [0usize; 256];
    let mut longest = 0;
    for v in values {
        let len = &mut lengths[usize::from(v.ReportID)];
        if v.IsAlias || v.BitSize != 8 || v.ReportCount == 0 || *len != 0 {
            return None;
        }
        *len = usize::from(v.ReportCount) + 1;
        longest = longest.max(*len);
    }
    let len = lengths[usize::from(id)];
    (len > 0 && longest == max && (lengths[0] == 0 || values.len() == 1)).then_some(len)
}

// Windows 会将部分厂商 Data,Array 归为按钮。仅允许单个 0..255 选择器数组或计数吻合的固定用法。
fn button_array(field: &HIDP_BUTTON_CAPS, id: u8, max: usize) -> bool {
    if field.IsAlias || field.ReportID != id || field.BitField & 3 != 0 {
        return false;
    }
    if field.IsRange {
        // SAFETY: IsRange 决定联合体的有效成员。
        let usage = unsafe { field.Anonymous.Range };
        (usage.UsageMin, usage.UsageMax) == (0, 255)
    } else {
        // SAFETY: 固定用法用 NotRange 视图，两个用法槽位应相同。
        let usage = unsafe { field.Anonymous.NotRange };
        usage.Usage == usage.Reserved1 && usize::from(field.ReportCount) + 1 == max
    }
}

fn report_len(c: &Collection, kind: HIDP_REPORT_TYPE, id: u8) -> Option<usize> {
    let data = c.preparsed();
    let (max, values, buttons) = if kind == HidP_Input {
        let mut caps = HIDP_CAPS::default();
        // SAFETY: Collection 只缓存了输出和 Feature 计数，输入计数从其持有的预解析数据读取。
        if unsafe { HidP_GetCaps(data, &mut caps) }.0 != HIDP_STATUS_SUCCESS {
            return None;
        }
        (
            c.input_len,
            caps.NumberInputValueCaps,
            caps.NumberInputButtonCaps,
        )
    } else if kind == HidP_Output {
        (
            c.output_len,
            c.number_output_value_caps,
            c.number_output_button_caps,
        )
    } else if kind == HidP_Feature {
        (
            c.feature_len,
            c.number_feature_value_caps,
            c.number_feature_button_caps,
        )
    } else {
        return None;
    };
    if !(2..=4096).contains(&max) {
        return None;
    }
    if (values, buttons) == (0, 1) {
        let mut field = HIDP_BUTTON_CAPS::default();
        let mut n = 1;
        // SAFETY: 缓冲区只容纳一个按钮数组，成功后还要核对返回数量。
        let status = unsafe { HidP_GetButtonCaps(kind, &mut field, &mut n, data) };
        return (status.0 == HIDP_STATUS_SUCCESS && n == 1 && button_array(&field, id, max))
            .then_some(max);
    }
    if buttons != 0 || !(1..=64).contains(&values) {
        return None;
    }
    let mut fields = vec![HIDP_VALUE_CAPS::default(); usize::from(values)];
    let mut n = values;
    // SAFETY: n 为已分配的条目数，调用后检查实际数量。
    if unsafe { HidP_GetValueCaps(kind, fields.as_mut_ptr(), &mut n, data) }.0
        != HIDP_STATUS_SUCCESS
        || n != values
    {
        return None;
    }
    // 两款 Nano 将同一段 63 字节输入声明两次，限 Windows 确认唯一 08/64 的情况。
    if kind == HidP_Input
        && c.vid == ATK_VID
        && matches!(c.pid, 0x1216 | 0x11DC)
        && id == 8
        && max == 64
        && fields.len() == 2
        && fields
            .iter()
            .all(|v| !v.IsAlias && v.ReportID == 8 && v.BitSize == 8 && v.ReportCount == 63)
        && c.unique_input_id() == Some(8)
    {
        return Some(64);
    }
    byte_layout(&fields, id, max)
}

fn report_pair(c: &Collection, input: u8, output: u8, len: usize) -> bool {
    report_len(c, HidP_Input, input) == Some(len)
        && report_len(c, HidP_Output, output) == Some(len)
        && c.supports_pair(input, output)
}

// 同集合有更长的报告时，Windows 可能把短报告补到集合最大长度。只接受完整报告或完整补零。
fn report_data(raw: &[u8], len: usize, max: usize) -> Option<&[u8]> {
    let data = raw.get(..len)?;
    (raw.len() == len || (raw.len() == max && raw[len..].iter().all(|&b| b == 0))).then_some(data)
}

fn sole_pair(c: &Collection, id: u8, len: usize) -> bool {
    (c.input_len, c.output_len) == (len, len)
        && report_pair(c, id, id, len)
        && c.unique_input_id() == Some(id)
        && c.unique_output_id() == Some(id)
}

fn bolutek_input_len(c: &Collection, min_input: usize) -> Option<usize> {
    // 部分 C-Media 固件将 64 字节输出全标为 Constant；输入仍须独立证明为报告 55。
    if !(min_input..=64).contains(&c.input_len) || c.output_len != 64 || !c.supports_input(0x55) {
        return None;
    }
    if !c.has_constant_only_output()
        && !(c.supports_output(0x55) && report_len(c, HidP_Output, 0x55) == Some(64))
    {
        return None;
    }
    report_len(c, HidP_Input, 0x55).filter(|n| *n >= min_input)
}

fn unique_mapped_collection<'a, T>(
    collections: &'a [Collection],
    mut map: impl FnMut(&'a Collection) -> Option<T>,
) -> Option<(&'a Collection, T)> {
    let mut iter = collections.iter().filter_map(|c| map(c).map(|v| (c, v)));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn with_mouse_sleep_gate(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
    tag: &str,
    probe: impl FnOnce(&UsbReceiver, &mut ActivityTracker, &Batch) -> Option<Vec<UsbReading>>,
) -> Option<Vec<UsbReading>> {
    let key = format!("{}#mouse:{tag}", receiver.instance);
    let asleep_and_recent = {
        let state = activity.state_mut::<MousePollState>(&key);
        state.asleep
            && state
                .last_probe
                .is_some_and(|t| t.elapsed() < MOUSE_SLEEP_RETRY)
    };
    if asleep_and_recent && !activity.wait_mouse_activity(receiver, batch, MOUSE_ACTIVITY_WINDOW) {
        return None;
    }
    let result = probe(receiver, activity, batch);
    let state = activity.state_mut::<MousePollState>(&key);
    state.last_probe = Some(Instant::now());
    state.asleep = result.as_ref().is_none_or(Vec::is_empty);
    result
}

/// Shared interrupt write-then-read exchange mirroring HaloBattery's `_read_interrupt_battery`.
#[allow(clippy::too_many_arguments)]
fn read_interrupt_battery<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    request: &[u8],
    input_len: usize,
    drain_reports: usize,
    max_reports: usize,
    timeout: Duration,
    mut decode: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    let _ = handle.flush_queue();
    if drain_reports > 0 {
        let mut drained_all = true;
        for _ in 0..drain_reports {
            if handle
                .read_hidapi(batch, input_len, Duration::from_millis(8))
                .is_none()
            {
                drained_all = false;
                break;
            }
        }
        if drained_all {
            return None;
        }
    }
    if !handle.write(batch, request, Duration::from_millis(500)) {
        return None;
    }
    let deadline = Instant::now() + timeout;
    for _ in 0..max_reports {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let reply = handle.read_hidapi(batch, input_len, remaining)?;
        if let Some(sample) = decode(&reply) {
            return Some(sample);
        }
    }
    None
}

// =============================================================================
// 1. CompX 17-byte Report 0x08 Family (Framed, Official, Feature, Nano-L/M, etc.)
// =============================================================================

fn compx_request_cmd(cmd: u8) -> [u8; COMPX_LEN] {
    let mut frame = [0u8; COMPX_LEN];
    frame[0] = COMPX_REPORT_ID;
    frame[1] = cmd;
    frame[16] = compx_checksum(&frame[..16]);
    frame
}

fn compx_request() -> [u8; COMPX_LEN] {
    compx_request_cmd(COMPX_CMD_POWER)
}

fn parse_compx_general(report: &[u8], vendor: u16) -> Option<(u8, Option<bool>)> {
    if report.len() != COMPX_LEN
        || report[0] != COMPX_REPORT_ID
        || report[1] != COMPX_CMD_POWER
        || report[6] > 100
    {
        return None;
    }
    if report[2] == 0xFF || (vendor == PULSAR_VID && report[2] != 0) {
        return None;
    }
    if report[16] != compx_checksum(&report[..16]) {
        return None;
    }
    // Reject echoed request frame (`[08, 04, 0..0, 49]`).
    if report[2..16].iter().all(|&b| b == 0) {
        return None;
    }
    Some((report[6], Some(report[7] != 0)))
}

fn compx_mi01(vid: u16, pid: u16) -> bool {
    matches!(
        (vid, pid),
        (
            COMPX_VID,
            0xF502
                | 0xF54F
                | 0xF5A2
                | 0xF5A9
                | 0xF5AC
                | 0xF5D5
                | 0xF5E1
                | 0xFB29
                | 0xFB2A
                | 0xFB3E
                | 0xFB49..=0xFB4B | 0xFB50 | 0xFB52 | 0xFB54 | 0xFB58 | 0xFB63
        ) | (
            VGN_NEW_VID,
            0x1005 | 0x102D | 0x1039 | 0x1A05 | 0x1A1A | 0x1A2F..=0x1A32
        ) | (0x35BB, 0xD017 | 0xD3FB)
    )
}

// VGN HUB 和前行者 8K 的电压曲线。相邻等斜率的 5% 区间合并后插值，最低档和 3540mV 有单独修正。
fn voltage_percent(mv: u16, charging: bool) -> Option<u8> {
    let (base, pct, step) = match mv {
        2500..=3050 => return Some(1),
        3051..=3419 => (3050, 0, 370),
        3540 => return Some(16),
        3420..=3719 => (3420, 5, 60),
        3720..=3919 => (3720, 30, 40),
        3920..=4079 => (3920, 55, 20),
        4080..=4109 => (4080, 95, 30),
        4110..=4500 => return Some(if charging { 99 } else { 100 }),
        _ => return None,
    };
    Some((pct + ((mv - base) * 5 + step / 2) / step).max(1) as u8)
}

fn parse_compx_device(raw: &[u8], vid: u16, pid: u16, product: &str) -> Option<(u8, Option<bool>)> {
    let (mut level, mut charging) = parse_compx_general(raw, vid)?;
    let mv = u16::from_be_bytes([raw[8], raw[9]]);
    if compx_mi01(vid, pid) {
        if raw[2..5] != [0; 3] || !matches!(raw[5], 2 | 4) {
            return None;
        }
        // 只有下列三条链路有插拔充电对照；其他固件的同一字节不能推断充电。
        let known = matches!(
            (vid, pid),
            (COMPX_VID, 0xF5AC | 0xFB50) | (VGN_NEW_VID, 0x1005)
        );
        if (known
            || matches!(
                (vid, pid),
                (COMPX_VID, 0xFB3E | 0xFB2A | 0xF5E1) | (VGN_NEW_VID, 0x1A1A) | (0x35BB, _)
            ))
            && raw[5] != 2
        {
            return None;
        }
        if (known && raw[7] > 1) || (level == 0 && !(known && raw[7] == 1)) {
            return None;
        }
        charging = known.then_some(raw[7] == 1);
    }
    match (vid, pid) {
        // A9 Air+ 原生接收器的充电字段是布尔值，不能沿用非零即充电的通用规则。
        (ATK_VID, 0x1278) if raw[7] > 1 => return None,
        (PULSAR_VID, 0x5501) => charging = Some(raw[7] == 1),
        // Noir、Teevolution 和 GravaStar 的电量查询相同，充电位没有对应型号的插拔对照。
        (COMPX_VID, 0xF500 | 0xF522 | 0xF54B | 0xF5BB) => {
            if raw[2] != 0 {
                return None;
            }
            charging = None;
        }
        (VGN_NEW_VID, 0x1005 | 0x1A05) if !(raw[7] == 1 && level == 100) => {
            level = voltage_percent(mv, raw[7] == 1).unwrap_or(level);
        }
        // F517 还用于 Scyrox，不能仅凭 PID 换算。
        (COMPX_VID, 0xF517) if product.trim() == "EWEADN 8K" => {
            level = voltage_percent(mv, false).unwrap_or(level);
        }
        _ => {}
    }
    Some((level, charging))
}

fn parse_compx_strict_01(report: &[u8]) -> Option<(u8, Option<bool>)> {
    if report.len() != COMPX_LEN
        || report[..3] != [COMPX_REPORT_ID, COMPX_CMD_POWER, 0x00]
        || report == compx_request()
        || report[16] != compx_checksum(&report[..16])
        || report[6] > 100
    {
        return None;
    }
    let charging = match report[7] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some((report[6], charging))
}

fn parse_compx_model(report: &[u8]) -> Option<(u8, u8)> {
    let frame = report.get(..COMPX_LEN)?;
    if frame[0] != COMPX_REPORT_ID
        || frame[1] != COMPX_CMD_MODEL
        || frame[16] != compx_checksum(&frame[..16])
        || frame[2] != 0
        || frame[5] < 2
    {
        return None;
    }
    Some((frame[6], frame[7]))
}

fn pulsar_xs1_model_name(cid: u8, mid: u8) -> Option<&'static str> {
    if cid != 87 {
        return None;
    }
    Some(match mid {
        1..=6 | 9 | 10 | 12..=16 | 43 | 44 | 82 | 85 | 86 | 95 | 96 | 130..=132 => {
            "Pulsar X2 CrazyLight Mini"
        }
        27 | 70 | 79..=81 | 83 | 84 | 87..=90 | 109 => "Pulsar X2 CrazyLight Medium",
        41 => "Pulsar X2 CrazyLight 5th Anniversary Edition",
        42 => "Pulsar X2 CrazyLight WildScape Desert Edition",
        139 | 146 => "Pulsar X2 CrazyLight 2 Mini",
        140 | 147 => "Pulsar X2 CrazyLight 2 Medium",
        23 | 24 | 97 | 117 => "Pulsar X2H CrazyLight Mini",
        29 | 76 | 98 | 119 => "Pulsar X2H CrazyLight Medium",
        25 | 26 | 105 => "Pulsar X2N CrazyLight Mini",
        77 | 78 | 106 => "Pulsar X2N CrazyLight Medium",
        137 => "Pulsar X2N CrazyLight 2 Mini",
        138 | 150 | 151 => "Pulsar X2N CrazyLight 2 Medium",
        126 => "Pulsar X2F CrazyLight",
        19 | 20 | 102 => "Pulsar X3 CrazyLight Mini",
        72 | 73 | 103 => "Pulsar X3 CrazyLight Medium",
        21 | 22 => "Pulsar X3 LHD CrazyLight Mini",
        74 | 75 | 104 => "Pulsar X3 LHD CrazyLight Medium",
        17 | 18 | 116 => "Pulsar Xlite CrazyLight Mini",
        34 | 71 | 118 => "Pulsar Xlite CrazyLight Medium",
        28 => "Pulsar X2 Mini By You XS-1",
        30 => "Pulsar X2H Medium By You XS-1",
        31 => "Pulsar X2A Medium By You XS-1",
        32 => "Pulsar X2A Mini By You XS-1",
        33 => "Pulsar Xlite Mini By You XS-1",
        35 => "Pulsar Xlite Large By You XS-1",
        36 | 67 => "Pulsar Lab. X2F",
        91 | 127..=129 => "Pulsar eS FS-1",
        101 => "Pulsar Feinmann F01",
        7 | 8 | 37 | 40 => "Pulsar TenZ",
        107 | 123 => "Pulsar TenZ 2.0",
        110 | 122 => "Pulsar TenZ Signature Edition 2.0",
        68 | 69 | 100 => "Pulsar ZywOo The Chosen Mouse Gen.2",
        133..=136 => "Pulsar ZywOo The Chosen Mouse Gen.3",
        38 => "Pulsar JV-X",
        39 => "Pulsar Susanto-X",
        112 | 120 | 124 | 125 => "Pulsar Susanto-X 2.0",
        92 => "Pulsar BUZZ-X",
        93 => "Pulsar STA-X",
        94 => "Pulsar CARPE-X",
        99 => "Pulsar Jinggg-X",
        11 | 45..=66 => "Pulsar X VSPO!",
        _ => return None,
    })
}

fn is_compx_framed_collection(col: &Collection) -> bool {
    (col.usage_page, col.usage) == (0xFF02, 0x0002)
        && col.input_len == COMPX_LEN
        && col.output_len == COMPX_LEN
        && col.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
}

fn has_compx_framed_collection(collections: &[Collection]) -> bool {
    unique_collection(collections, is_compx_framed_collection).is_some()
}

pub(in crate::usb) const R1_SE_PLUS: &str = "ATK VXE R1 SE+";

fn compx_dynamic_name(receiver: &UsbReceiver) -> Option<String> {
    match (receiver.vid, receiver.pid) {
        // F58F 和 1085 都有多个型号，只认明确标出 SE+ 的产品名；通用 1K 接收器保留独立读数。
        (COMPX_VID, 0xF58F) | (ATK_VID, 0x1085) => {
            let product = receiver.product_lower();
            let model = product.strip_prefix("atk ").unwrap_or(&product);
            matches!(model, "vxe r1 se+" | "vxe r1 se+ 2.4g dongle").then(|| R1_SE_PLUS.to_owned())
        }
        (ATK_VID, 0x101A) if receiver.product_lower() == "atk mouse 1k dongle" => {
            Some("ATK 1K 接收器".to_owned())
        }
        (COMPX_VID, 0xFB29 | 0xFB2A) => Some("Akko Pulse01".to_owned()),
        (COMPX_VID, 0xF5A2 | 0xF5A9) => Some("玄熊猫 P1".to_owned()),
        (COMPX_VID, 0xF5AC) => Some("玄熊猫 Ultra 4K".to_owned()),
        (COMPX_VID, 0xF5E1) => Some("IROK HE3".to_owned()),
        (COMPX_VID, 0xFB5F | 0xFB63) => Some("EXX Alpha 6".to_owned()),
        (VGN_NEW_VID, 0x1005 | 0x1A05) => Some("VGN 蜻蜓 3 Master+".to_owned()),
        (COMPX_VID, 0xF510) => {
            for col in &receiver.collections {
                let trimmed = col.product.trim();
                let upper = trimmed.to_ascii_uppercase();
                if upper.starts_with("LAMZU THORN") || upper.starts_with("LAMZU ATLANTIS") {
                    return Some(trimmed.to_owned());
                }
            }
            None
        }
        (COMPX_VID, 0xF50F) => {
            for col in &receiver.collections {
                let trimmed = col.product.trim();
                if trimmed.to_ascii_uppercase().contains("ATLANTIS") {
                    return Some(trimmed.to_owned());
                }
            }
            Some("LAMZU Thorn".to_owned())
        }
        (COMPX_VID, 0xF5D5) => {
            if receiver.product_lower().contains("tsg") {
                Some("Taidu TSG808".to_owned())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn query_compx_framed_mouse(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let col = endpoint(receiver, (0xFF02, 2))?;
    let mi01 = compx_mi01(receiver.vid, receiver.pid);
    let strict = mi01
        || matches!(
            (receiver.vid, receiver.pid),
            (PULSAR_VID, 0x5501) | (COMPX_VID, 0xF500 | 0xF522 | 0xF54B | 0xF5BB)
        );
    if (mi01 && col.interface != Some(1))
        || !is_compx_framed_collection(col)
        || (strict && !sole_pair(col, 8, COMPX_LEN))
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let req = compx_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        COMPX_LEN,
        4,
        6,
        Duration::from_millis(650),
        |reply| parse_compx_device(reply, receiver.vid, receiver.pid, &col.product),
    )?;

    let mut reading = UsbReading::single(level, charging).with_kind(Kind::Mouse);
    if receiver.vid == PULSAR_VID && matches!(receiver.pid, 0x5406 | 0x3510) {
        let model_key = format!("{}#pulsar_model", receiver.instance);
        let already = {
            let st = activity.state_mut::<PulsarModelState>(&model_key);
            (st.queried, st.name)
        };
        let resolved = if already.0 {
            already.1
        } else {
            let model_req = compx_request_cmd(COMPX_CMD_MODEL);
            let queried_name = read_interrupt_battery(
                &mut handle,
                batch,
                &model_req,
                COMPX_LEN,
                4,
                4,
                Duration::from_millis(300),
                |reply| {
                    parse_compx_model(reply).and_then(|(cid, mid)| pulsar_xs1_model_name(cid, mid))
                },
            );
            let st = activity.state_mut::<PulsarModelState>(&model_key);
            st.queried = true;
            st.name = queried_name;
            queried_name
        };
        if let Some(model) = resolved {
            reading = reading.with_name(model);
        }
    } else if let Some(name) = compx_dynamic_name(receiver) {
        reading = reading.with_name(name);
    }

    Some(vec![reading])
}

/// `CompxFeature`: `373B:1119` and `373B:111A` on `0xFF04:0x0001` (`feat == 17, in == 17`).
fn query_compx_feature(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = endpoint(receiver, (0xFF04, 1))?;
    if col.feature_len != COMPX_LEN
        || col.input_len != COMPX_LEN
        || !col.supports_feature(COMPX_REPORT_ID)
        || !col.supports_input(COMPX_REPORT_ID)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();
    let req = compx_request();
    if !handle.set_feature(batch, &req, Duration::from_millis(500)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(700);
    for _ in 0..8 {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let report = handle.read_raw(batch, remaining)?;
        if let Some((level, charging)) = parse_compx_general(&report, receiver.vid) {
            return Some(vec![
                UsbReading::single(level, charging).with_kind(Kind::Mouse),
            ]);
        }
    }
    None
}

/// `AtkNanoReceiverProvider` (`373B:11FE` — ATK 8K Nano-L).
fn is_atk_nano_l_collection(col: &Collection) -> bool {
    (col.vid, col.pid) == (ATK_VID, 0x11FE)
        && col.interface == Some(1)
        && matches!(
            (col.usage_page, col.usage),
            (0xFF02, 0x0002) | (0xFF04, 0x0002)
        )
        && (col.input_len, col.output_len) == (COMPX_LEN, COMPX_LEN)
        && col.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
}

fn query_atk_nano_receiver(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, is_atk_nano_l_collection)?;
    let mut handle = col.open_read_write()?;
    let req = compx_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        COMPX_LEN,
        4,
        4,
        Duration::from_millis(600),
        parse_compx_strict_01,
    )?;
    Some(vec![UsbReading::named(
        "ATK 8K Nano-L",
        Kind::Mouse,
        level,
        charging,
    )])
}

/// `AtkNanoMProvider` (`373B:12E9` — ATK 8K Nano-M).
fn is_atk_nano_m_collection(col: &Collection) -> bool {
    (col.vid, col.pid) == (ATK_VID, 0x12E9)
        && matches!(
            (col.usage_page, col.usage),
            (0xFF02, 0x0002) | (0xFF04, 0x0002)
        )
        && (col.input_len, col.output_len) == (COMPX_LEN, COMPX_LEN)
        && col.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
}

fn query_atk_nano_m(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, is_atk_nano_m_collection)?;
    let mut handle = col.open_read_write()?;
    let req = compx_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        COMPX_LEN,
        4,
        8,
        Duration::from_millis(400),
        parse_compx_strict_01,
    )?;
    Some(vec![UsbReading::named(
        "ATK 8K Nano-M",
        Kind::Mouse,
        level,
        charging,
    )])
}

/// `VgnF1MobaProvider` (`3554:F503` with `"VGN Mouse 2.4G Receiver"` on `MI_01`).
fn is_vgn_f1_moba_collection(col: &Collection) -> bool {
    (col.vid, col.pid) == (COMPX_VID, 0xF503)
        && col.interface == Some(1)
        && (col.usage_page, col.usage) == (0xFF02, 0x0002)
        && (col.input_len, col.output_len) == (COMPX_LEN, COMPX_LEN)
        && col.product_lower() == "vgn mouse 2.4g receiver"
        && col.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
}

fn query_vgn_f1_moba(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, is_vgn_f1_moba_collection)?;
    let mut handle = col.open_read_write()?;
    let req = compx_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        COMPX_LEN,
        4,
        4,
        Duration::from_millis(600),
        parse_compx_strict_01,
    )?;
    Some(vec![UsbReading::named(
        "VGN 蜻蜓 F1 MOBA",
        Kind::Mouse,
        level,
        charging,
    )])
}

/// `IpiQiProProvider` (`3554:FB4F` — checks online `08 03`, then power `08 04`).
fn parse_ipi_qi_pro_online(reply: &[u8]) -> Option<bool> {
    if reply.len() != COMPX_LEN
        || !reply.starts_with(&[COMPX_REPORT_ID, COMPX_CMD_ONLINE, 0x00])
        || !matches!(reply[6], 0 | 1)
        || !reply[3..16].iter().any(|&b| b != 0)
        || reply[16] != compx_checksum(&reply[..16])
    {
        return None;
    }
    Some(reply[6] == 1)
}

fn query_ipi_qi_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (COMPX_VID, 0xFB4F)
            && c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && (c.input_len, c.output_len) == (COMPX_LEN, COMPX_LEN)
            && c.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
    })?;
    let mut handle = col.open_read_write()?;
    let online_req = compx_request_cmd(COMPX_CMD_ONLINE);
    if read_interrupt_battery(
        &mut handle,
        batch,
        &online_req,
        COMPX_LEN,
        4,
        8,
        Duration::from_millis(300),
        parse_ipi_qi_pro_online,
    ) != Some(true)
    {
        return None;
    }
    let power_req = compx_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &power_req,
        COMPX_LEN,
        4,
        8,
        Duration::from_millis(300),
        parse_compx_strict_01,
    )?;
    Some(vec![UsbReading::named(
        "IPI 奇 Pro",
        Kind::Mouse,
        level,
        charging,
    )])
}

/// `IoAuroraProvider` (`3554:FB08` receiver & `3554:FB09` wired).
fn parse_io_aurora_power(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let frame = report.get(..COMPX_LEN)?;
    if frame[0] != COMPX_REPORT_ID
        || frame[1] != COMPX_CMD_POWER
        || frame[16] != compx_checksum(&frame[..16])
        || frame[2..16].iter().all(|&b| b == 0)
        || frame[6] > 100
        || frame[7] > 3
    {
        return None;
    }
    let charging = match frame[7] {
        0 => Some(false),
        1 | 2 => Some(true),
        3 => None,
        _ => return None,
    };
    Some((frame[6], charging))
}

fn query_io_aurora(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let expected_product = match receiver.pid {
        0xFB08 => "io aurora receiver",
        0xFB09 => "io aurora",
        _ => return None,
    };
    let col = unique_collection(&receiver.collections, |c| {
        c.vid == COMPX_VID
            && c.pid == receiver.pid
            && c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.product_lower() == expected_product
            && c.input_len >= COMPX_LEN
            && c.output_len >= COMPX_LEN
            && c.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
    })?;
    let mut handle = col.open_read_write()?;
    let req = compx_request();
    if let Some((level, charging)) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        COMPX_LEN,
        4,
        4,
        Duration::from_millis(600),
        parse_io_aurora_power,
    ) {
        return Some(vec![UsbReading::named(
            "IO Aurora",
            Kind::Mouse,
            level,
            charging,
        )]);
    }
    if col.feature_len >= COMPX_LEN
        && col.supports_feature(COMPX_REPORT_ID)
        && let Some(feature) =
            handle.get_feature(batch, COMPX_REPORT_ID, Duration::from_millis(250))
        && let Some((level, charging)) = parse_io_aurora_power(&feature)
    {
        return Some(vec![UsbReading::named(
            "IO Aurora",
            Kind::Mouse,
            level,
            charging,
        )]);
    }
    None
}

// =============================================================================
// 2. CompX 20-byte Report 0x13 Keyboard Protocol (`compx_keyboard.rs`)
// =============================================================================

fn compx_kb_request(command: u8) -> [u8; COMPX_KB_LEN] {
    let mut frame = [0u8; COMPX_KB_LEN];
    frame[0] = COMPX_KB_REPORT_ID;
    frame[1] = command;
    frame[2] = 0x01;
    frame[19] = sum_u8(&frame[..19]);
    frame
}

fn valid_compx_kb_frame(report: &[u8], command: u8) -> Option<&[u8]> {
    let frame = report.get(..COMPX_KB_LEN)?;
    if report[COMPX_KB_LEN..].iter().any(|&b| b != 0) {
        return None;
    }
    if frame[0] != COMPX_KB_REPORT_ID
        || (frame[1] & 0x7F) != command
        || (frame[2] & 0x80) != 0
        || !(1..=14).contains(&(frame[4] & 0x0F))
        || frame[19] != sum_u8(&frame[..19])
    {
        return None;
    }
    Some(frame)
}

fn parse_compx_kb_online(report: &[u8]) -> Option<bool> {
    let frame = valid_compx_kb_frame(report, COMPX_KB_CMD_ONLINE)?;
    Some(frame[5] != 0)
}

fn parse_compx_kb_shared_identity(report: &[u8]) -> Option<()> {
    let frame = valid_compx_kb_frame(report, COMPX_KB_CMD_IDENTITY)?;
    (frame[1..4] == [COMPX_KB_CMD_IDENTITY, 1, 0]
        && (frame[4] & 0x0F) >= 6
        && matches!(&frame[5..11], [3, 0, 0, 0, 0, 0x65] | [0x0A, 0, 0, 0, 0, 1]))
    .then_some(())
}

fn parse_compx_kb_battery(report: &[u8]) -> Option<(u8, Option<bool>)> {
    let frame = valid_compx_kb_frame(report, COMPX_KB_CMD_BATTERY)?;
    let payload_len = frame[4] & 0x0F;
    let level = frame[5];
    if !(1..=100).contains(&level) {
        return None;
    }
    let charging = if payload_len >= 2 {
        match frame[6] {
            0x01 => Some(false),
            0x02 | 0x10 => Some(true),
            _ => None,
        }
    } else {
        None
    };
    Some((level, charging))
}

fn query_compx_kb_command<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    command: u8,
    timeout: Duration,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let req = compx_kb_request(command);
    handle.write_read_until(batch, &req, timeout, parse)
}

fn is_compx_keyboard_13(c: &Collection) -> bool {
    (c.usage_page, c.usage) == (0xFF02, 0x0002)
        && c.input_len == COMPX_KB_LEN
        && c.output_len == COMPX_KB_LEN
        && c.supports_pair(COMPX_KB_REPORT_ID, COMPX_KB_REPORT_ID)
}

fn query_compx_keyboard_13(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    // 带 FF04 标记的 FA09 由前序迈从读取器消歧；休眠或识别失败都不能再发一轮通用查询。
    if (receiver.vid, receiver.pid) == (COMPX_VID, 0xFA09)
        && receiver
            .collections
            .iter()
            .any(|c| (c.usage_page, c.usage) == (0xFF04, 2))
    {
        return None;
    }
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = endpoint(receiver, (0xFF02, 2))?;
    if !is_compx_keyboard_13(col) {
        return None;
    }
    if receiver.vid == SINOWEALTH_VID && !sole_pair(col, 0x13, COMPX_KB_LEN) {
        return None;
    }
    let name = match (receiver.vid, receiver.pid) {
        (SINOWEALTH_VID, 0x0150) => Some("2.4G 无线键盘（258A:0150）"),
        (SINOWEALTH_VID, 0x01BB) => Some("2.4G 无线键盘（258A:01BB）"),
        (SINOWEALTH_VID, 0x0233) => {
            if col.interface != Some(1) {
                return None;
            }
            Some(x98_receiver_name(col.vid, col.pid, &col.product_lower())?)
        }
        _ => None,
    };
    let mut handle = col.open_read_write()?;
    let mut charging_verified = receiver.vid == COMPX_VID;
    if receiver.vid == COMPX_VID {
        match query_compx_kb_command(
            &mut handle,
            batch,
            COMPX_KB_CMD_ONLINE,
            Duration::from_millis(400),
            parse_compx_kb_online,
        ) {
            Some(true) => {}
            None if (receiver.vid, receiver.pid) == (COMPX_VID, 0xFA09)
                && !any_keyboard_key_pressed() =>
            {
                query_compx_kb_command(
                    &mut handle,
                    batch,
                    COMPX_KB_CMD_IDENTITY,
                    Duration::from_millis(400),
                    parse_compx_kb_shared_identity,
                )?;
                charging_verified = false;
            }
            _ => return None,
        }
    }
    // Re-check right before `0x4A` so simultaneous key-release packets are never dropped.
    if any_keyboard_key_pressed() {
        return None;
    }
    let (level, charging) = query_compx_kb_command(
        &mut handle,
        batch,
        COMPX_KB_CMD_BATTERY,
        Duration::from_millis(if receiver.vid == SINOWEALTH_VID {
            2500
        } else {
            800
        }),
        |raw| {
            if receiver.vid == SINOWEALTH_VID {
                parse_vgn_dongle_battery(raw, receiver.pid)
            } else {
                parse_compx_kb_battery(raw)
            }
        },
    )?;
    let mut reading =
        UsbReading::single(level, charging.filter(|_| charging_verified)).with_kind(Kind::Keyboard);
    reading.name = name.map(str::to_owned);
    Some(vec![reading])
}

const VGN_WIRED_LEN: usize = 520;
const VGN_WIRED_BATTERY: [u8; 8] = [0x09, 0x87, 0, 0, 1, 0, 2, 0];

fn parse_vgn_wired_battery(report: &[u8]) -> Option<(u8, Option<bool>)> {
    // 空回显和休眠时的零值不是低电量；状态只允许充电位和低两位。
    if report.len() != VGN_WIRED_LEN
        || !report.starts_with(&VGN_WIRED_BATTERY)
        || !(1..=100).contains(&report[8])
        || report[9] & 0xEC != 0
    {
        return None;
    }
    Some((report[8], Some(report[9] & 0x10 != 0)))
}

fn parse_vgn_dongle_battery(report: &[u8], pid: u16) -> Option<(u8, Option<bool>)> {
    // 只有 0150 的 1K 固件允许尾校验和为零，也只有它要求第 4 字节必须是 02。
    if report.len() != COMPX_KB_LEN
        || !report.starts_with(&[COMPX_KB_REPORT_ID, COMPX_KB_CMD_BATTERY, 1, 0])
        || (pid == 0x0150 && report[4] != 2)
        || !(1..=100).contains(&report[5])
        || (report[19] != sum_u8(&report[..19]) && !(pid == 0x0150 && report[19] == 0))
    {
        return None;
    }
    // 只有 V98 Pro V3 (024F) 和 V108 有同电量插拔充电线的对照抓包。
    let charging = match (pid, report[6]) {
        (0x024F, flags) => Some(flags & 0x10 != 0),
        (0x2A02, 0 | 1) => Some(false),
        (0x2A02, 0x10) => Some(true),
        _ => None,
    };
    Some((report[5], charging))
}

fn query_vgn_beiying(
    receiver: &UsbReceiver,
    batch: &Batch,
    name: &str,
    wired: bool,
) -> Option<Vec<UsbReading>> {
    let col = if wired {
        // Windows 下 N75 V2 的 Feature 09 在 FF02:0002；不能误用同接口的 6/1032 字节报告。
        unique_collection(&receiver.collections, |c| {
            (c.vid, c.pid) == (receiver.vid, receiver.pid)
                && c.interface == Some(1)
                && matches!((c.usage_page, c.usage), (0xFF02, 1 | 2) | (0xFF00, 1))
                && c.feature_len == VGN_WIRED_LEN
                && c.supports_feature(VGN_WIRED_BATTERY[0])
        })?
    } else {
        let c = endpoint(receiver, (0xFF02, 2))?;
        if c.interface != Some(1) || !sole_pair(c, COMPX_KB_REPORT_ID, COMPX_KB_LEN) {
            return None;
        }
        c
    };
    let product = if col.product.is_empty() {
        receiver.product_lower()
    } else {
        col.product_lower()
    };
    if !vgn_beiying_product(name, &product, wired) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    if any_keyboard_key_pressed() {
        return None;
    }
    let (level, charging) = if wired {
        let timeout = Duration::from_millis(300);
        if !handle.set_feature(batch, &VGN_WIRED_BATTERY, timeout)
            || !batch.sleep(Duration::from_millis(30))
        {
            return None;
        }
        parse_vgn_wired_battery(&handle.get_feature(batch, VGN_WIRED_BATTERY[0], timeout)?)?
    } else {
        // V HUB 直接查 4A，不能先发共用 CompX 接收器的在线或型号查询。
        query_compx_kb_command(
            &mut handle,
            batch,
            COMPX_KB_CMD_BATTERY,
            Duration::from_millis(2500),
            |report| parse_vgn_dongle_battery(report, receiver.pid),
        )?
    };
    Some(vec![UsbReading::named(
        name,
        Kind::Keyboard,
        level,
        charging,
    )])
}

// =============================================================================
// 3. ATK BitMouse Protocol (`original_hid.rs` BIT_MOUSE + `atk_bitmouse.py` 1216)
// =============================================================================

fn bit_mouse_request(command: u8, target: u8) -> [u8; BITMOUSE_LEN] {
    let mut frame = [0u8; BITMOUSE_LEN];
    frame[0] = BITMOUSE_REPORT_ID;
    frame[2] = BITMOUSE_MARKER;
    frame[3] = 0x02;
    frame[5] = target;
    frame[6] = command;
    frame[7] = 0x01;
    frame[1] = sum_u8(&frame[2..]);
    frame
}

fn parse_bit_mouse_standard(reply: &[u8]) -> Option<u8> {
    if reply.len() != BITMOUSE_LEN
        || reply[0] != BITMOUSE_REPORT_ID
        || reply[1] != BITMOUSE_MARKER
        || reply[2] != 0
        || reply[5] != BITMOUSE_CMD_BATTERY
    {
        return None;
    }
    let percent = reply[7];
    let millivolts = u16::from_le_bytes([reply[8], reply[9]]);
    if percent > 100 || (percent == 0 && millivolts < 2000) {
        return None;
    }
    Some(percent)
}

fn parse_nano_value(reply: &[u8], input_id: u8, command: u8) -> Option<u8> {
    // Nano 的首个载荷字节随固件而变；必须核对成功状态、命令和声明的数据长度。
    if !(8..=64).contains(&reply.len())
        || reply[0] != input_id
        || reply[2] != 0
        || reply[5] != command
        || !(1..=reply.len() - 7).contains(&usize::from(reply[6]))
    {
        return None;
    }
    match (command, reply[7]) {
        (BITMOUSE_CMD_BATTERY, 0..=100) | (BITMOUSE_CMD_CHARGING, 0 | 1) => Some(reply[7]),
        _ => None,
    }
}

fn is_bitmouse_collection(col: &Collection) -> bool {
    (col.usage_page, col.usage) == (0xFF05, 0x0001)
        && (col.input_len, col.output_len) == (BITMOUSE_LEN, BITMOUSE_LEN)
        && col.supports_pair(BITMOUSE_REPORT_ID, BITMOUSE_REPORT_ID)
}

fn query_atk_nano_bitmouse(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = endpoint(receiver, (0xFF05, 1))?;
    if !(8..=BITMOUSE_LEN).contains(&col.input_len)
        || col.output_len != BITMOUSE_LEN
        || col.unique_output_id() != Some(BITMOUSE_REPORT_ID)
    {
        return None;
    }
    let id = col.unique_input_id()?;
    if report_len(col, HidP_Output, 8) != Some(BITMOUSE_LEN)
        || report_len(col, HidP_Input, id) != Some(col.input_len)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let mut read = |cmd, ms| {
        handle.write_read_until(
            batch,
            &bit_mouse_request(cmd, 1),
            Duration::from_millis(ms),
            |r| {
                (r.len() == col.input_len)
                    .then(|| parse_nano_value(r, id, cmd))
                    .flatten()
            },
        )
    };
    let level = read(BITMOUSE_CMD_BATTERY, 700)?;
    let charging = read(BITMOUSE_CMD_CHARGING, 250).map(|v| v == 1);
    Some(vec![
        UsbReading::single(level, charging).with_kind(Kind::Mouse),
    ])
}

fn query_atk_bitmouse_standard(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, is_bitmouse_collection)?;
    let mut handle = col.open_read_write()?;
    for target in [1u8, 0u8] {
        let req = bit_mouse_request(BITMOUSE_CMD_BATTERY, target);
        if let Some(percent) = handle.write_read_until(
            batch,
            &req,
            Duration::from_millis(500),
            parse_bit_mouse_standard,
        ) {
            let chg_req = bit_mouse_request(BITMOUSE_CMD_CHARGING, target);
            let charging = handle
                .write_read_until(batch, &chg_req, Duration::from_millis(250), |r| {
                    if r.len() != BITMOUSE_LEN || r[1] != BITMOUSE_MARKER {
                        return None;
                    }
                    parse_nano_value(r, BITMOUSE_REPORT_ID, BITMOUSE_CMD_CHARGING)
                })
                .map(|v| v == 1);
            return Some(vec![
                UsbReading::single(percent, charging).with_kind(Kind::Mouse),
            ]);
        }
    }
    None
}

// =============================================================================
// 4. ATK NearLink X1 / F1 / A9 Ultimate
// =============================================================================

fn atk_nearlink_request(request_code: u8, report_id: u8) -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = report_id;
    frame[1] = request_code;
    frame[3] = 0x1A;
    frame
}

fn parse_atk_nearlink_power(
    reply: &[u8],
    report_id: u8,
    sequence: u8,
) -> Option<(u8, Option<bool>)> {
    // 部分固件成功时把命令清零。只接受本次序号，拒绝回显、断联和 FF 错误帧。
    if reply.len() != 64
        || reply[..3] != [report_id, sequence, 0]
        || !matches!(reply[3], 0 | 0x1A)
        || !(1..=100).contains(&reply[8])
        || reply[9] > 1
    {
        return None;
    }
    Some((reply[8], Some(reply[9] != 0)))
}

fn query_atk_nearlink(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let (report_id, usage_page, label) = match receiver.pid {
        0x108C => (0x05, 0xFFB3, "ATK X1 NearLink"),
        0x1179 => (0x05, 0xFFB3, "ATK F1 NearLink"),
        0x108B => (0x04, 0xFFB0, "ATK X1 NearLink"),
        0x1156 => (0x04, 0xFFB0, "ATK F1 NearLink"),
        0x11B5 => (0x04, 0xFFB0, "ATK A9 Ultimate NearLink"),
        _ => return None,
    };
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (ATK_VID, receiver.pid)
            && c.usage == 1
            && (c.usage_page == usage_page || c.usage_page == 0xFFB2)
            && report_pair(c, report_id, report_id, 64)
    })?;

    let state_key = format!("{}#nearlink", receiver.instance);
    let seq = activity.state_mut::<u8>(&state_key);
    *seq = (*seq % 254) + 1;

    let mut handle = col.open_read_write()?;
    let req = atk_nearlink_request(*seq, report_id);
    let (level, charging) =
        handle.write_read_until(batch, &req, Duration::from_millis(350), |r| {
            let r = report_data(r, 64, col.input_len)?;
            if r[..3] == req[..3] && (r[3] == 0xFF || r[3..].iter().all(|&b| b == 0)) {
                return Some(None);
            }
            parse_atk_nearlink_power(r, report_id, *seq).map(Some)
        })??;
    Some(vec![UsbReading::named(label, Kind::Mouse, level, charging)])
}

// =============================================================================
// 5. ATK N9 V2 耳机（Bolutek）
// =============================================================================

fn atk_n9_v2_request() -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = 0x55;
    frame[1] = 0x65;
    frame[2] = 0x01;
    frame
}

fn parse_atk_n9_v2(reply: &[u8], expected_len: usize) -> Option<Option<(u8, bool)>> {
    if reply.len() != expected_len || !(22..=64).contains(&reply.len()) {
        return None;
    }
    match reply {
        // 断开事件和离线状态都要终止等待，避免继续采信队列中的旧电量。
        [0x55, 0x0A, 1, ..] | [0x55, 0x65, _, 0x1A, ..] => Some(None),
        // 02 放电、03 充电、04 已满。
        [0x55, 0x65, level @ 0..=100, state @ 2..=4, ..] => Some(Some((*level, *state == 3))),
        _ => None,
    }
}

fn query_atk_n9_v2(receiver: &UsbReceiver, batch: &Batch, name: &str) -> Option<Vec<UsbReading>> {
    // 只查 FF90 电量接口，避开 FF82 升级接口。
    let col = endpoint(receiver, (0xFF90, 1))?;
    let expected_len = bolutek_input_len(col, 22)?;
    if expected_len != col.input_len
        || (col.has_constant_only_output() && col.unique_input_id() != Some(0x55))
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let req = atk_n9_v2_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        expected_len,
        4,
        8,
        Duration::from_millis(300),
        |r| parse_atk_n9_v2(r, expected_len),
    )??;
    Some(vec![UsbReading::named(
        name,
        Kind::Headphones,
        level,
        Some(charging),
    )])
}

// =============================================================================
// 6. Evision `0x04 / 0x1A` Keyboards (`320F:5088`, `320F:5055`, `0x373B` Keyboards)
// =============================================================================

fn vgn_evision_06_request() -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = 0x04;
    frame[3] = 0x1A;
    frame[4] = 0x06;
    frame
}

fn atk_v75x_request(sequence: u16) -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = 0x04;
    frame[1] = (sequence & 0xFF) as u8;
    frame[2] = (sequence >> 8) as u8;
    frame[3] = 0x1A;
    frame
}

fn is_evision_04_collection(col: &Collection) -> bool {
    (col.usage_page, col.usage) == (0xFF1C, 0x0092)
        && (col.input_len, col.output_len) == (64, 64)
        && col.supports_pair(0x04, 0x04)
}

fn parse_atk_v75x_reply(report: &[u8], sequence: u16, label: &str) -> Option<(u8, bool)> {
    if report.len() != 64
        || report[0] != 0x04
        || report[1] != (sequence & 0xFF) as u8
        || report[2] != (sequence >> 8) as u8
        || report[3] != 0x1A
        || report[5] != 0
        || report[6] != 0
    {
        return None;
    }
    if matches!(report[7], 0xFE | 0xFF) || report == atk_v75x_request(sequence) {
        return None;
    }
    let level = report[8];
    let state = report[9];
    if level > 100 {
        return None;
    }
    if label == VGN_V98_PRO_V2 {
        // 接收器错误帧（第 7 字节 FF）带的是占位零；状态 02 表示已充满。
        return (report[7] == 0).then_some((level, state == 1));
    }
    (state <= 2).then_some((level, state != 0))
}

fn parse_vgn_s99_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    if reply.len() == 64
        && reply.starts_with(&[0x04, 0x00, 0x00, 0x1A, 0x06])
        && !matches!(reply[7], 0xFE | 0xFF)
        && (1..=100).contains(&reply[8])
    {
        Some((reply[8], None))
    } else {
        None
    }
}

fn parse_vxe_v87_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    if reply.len() == 64
        && reply[..4] == [0x04, 0x00, 0x00, 0x1A]
        && reply[5..7] == [0x00, 0x00]
        && !matches!(reply[7], 0xFE | 0xFF)
        && reply[8] <= 100
        && reply[9] <= 2
        && (reply[8] != 0 || reply[9] != 0)
    {
        Some((reply[8], Some(reply[9] != 0)))
    } else {
        None
    }
}

fn evision_keyboard_asleep(reply: &[u8]) -> bool {
    reply.len() == 64 && reply[..5] == [0x04, 0x00, 0x00, 0xFF, 0x06]
}

/// Returns `Some(None)` on explicit asleep sentinel `0xFF`, `Some(Some(...))` on valid battery.
fn parse_atk_evision_06_reply(reply: &[u8]) -> Option<Option<(u8, Option<bool>)>> {
    if evision_keyboard_asleep(reply) {
        return Some(None);
    }
    if reply.len() != 64
        || reply[..5] != [0x04, 0x00, 0x00, 0x1A, 0x06]
        || matches!(reply[7], 0xFE | 0xFF)
        || !(1..=100).contains(&reply[8])
        || reply == vgn_evision_06_request()
    {
        return None;
    }
    let charging = (reply[9] <= 2).then_some(reply[9] != 0);
    Some(Some((reply[8], charging)))
}

fn query_atk_evision_06_keyboard(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let state_key = format!("{}#atk_evision_06", receiver.instance);
    if any_keyboard_key_pressed() {
        let cached = activity.state_mut::<AtkKeyboardState>(&state_key).cached;
        return cached
            .map(|(lvl, chg)| vec![UsbReading::single(lvl, Some(chg)).with_kind(Kind::Keyboard)]);
    }
    {
        let st = activity.state_mut::<AtkKeyboardState>(&state_key);
        if st.fresh_at.is_some_and(|t| t.elapsed() < ATK_KB_REFRESH)
            && let Some((lvl, chg)) = st.cached
        {
            return Some(vec![
                UsbReading::single(lvl, Some(chg)).with_kind(Kind::Keyboard),
            ]);
        }
        if st.tried_at.is_some_and(|t| t.elapsed() < ATK_KB_RETRY) {
            return None;
        }
        st.tried_at = Some(Instant::now());
    }

    let col = unique_collection(&receiver.collections, is_evision_04_collection)?;
    let mut handle = col.open_read_write()?;
    let req = vgn_evision_06_request();
    let outcome = handle.write_read_until(
        batch,
        &req,
        Duration::from_millis(1200),
        parse_atk_evision_06_reply,
    )??;

    let st = activity.state_mut::<AtkKeyboardState>(&state_key);
    st.cached = outcome.1.map(|chg| (outcome.0, chg));
    st.fresh_at = Some(Instant::now());

    Some(vec![
        UsbReading::single(outcome.0, outcome.1).with_kind(Kind::Keyboard),
    ])
}

// 5055 还用于狼蛛鼠标、Rainy75、WOB 等设备，去除空白后必须完整匹配官方键盘名。
pub(crate) fn wired_320f_keyboard(product: &str) -> Option<&'static str> {
    let key: String = product.split_whitespace().collect();
    Some(match key.to_ascii_lowercase().as_str() {
        "atkv75x" => "ATK V75X",
        "vxev75x" => "VXE V75X",
        "vgnvxe75v2" => "VGN VXE75 V2",
        "vgnvxe75" => "VGN VXE75",
        "vxev87" => "VXE V87",
        "vxev87rgb" => "VXE V87 RGB",
        "kokomikeyboard108" => "Koko Mi Keyboard 108",
        "acheronkeyboard108" => "Acheron Keyboard 108",
        "acheronkeyboard87" => "Acheron Keyboard 87",
        "shenhekeyboard108" => "Shenhe Keyboard 108",
        "kafka87" => "Kafka 87",
        "kafka108" => "Kafka 108",
        "vgnv98prov2" => VGN_V98_PRO_V2,
        "vgnv98pro" => "VGN V98 Pro",
        "vxev75pro" => "VXE V75 Pro",
        "vgns99" | "s99" => "VGN S99",
        "vgnn75pro" => "VGN N75 PRO",
        _ => return None,
    })
}

fn parse_wired_320f(raw: &[u8], label: &str) -> Option<(u8, bool)> {
    // V98 Pro V2 有明确的插线、充满对照，保留专属状态解释。
    if label == VGN_V98_PRO_V2 {
        return parse_atk_v75x_reply(raw, 1, label);
    }
    if raw.len() != 64
        || !raw.starts_with(&[4, 1, 0, 0x1A])
        || matches!(raw[7], 0xFE | 0xFF)
        || raw[8] > 100
        || (raw[8] == 0 && raw[9] != 2)
    {
        return None;
    }
    Some((raw[8], raw[9] == 2))
}

fn query_shared_320f_keyboard(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    // 共用 PID 的键盘仅访问唯一的厂商通道，按产品串区分固定帧和带序号的查询。
    let col = endpoint(receiver, (0xFF1C, 0x92))?;
    if !sole_pair(col, 4, 64) {
        return None;
    }
    let product = col.product_lower();
    let fixed_label = match product.as_str() {
        "vgn s99 2.4g dongle" => Some("VGN S99"),
        "vgn v98 pro 2.4g dongle" | "vgn v98pro 2.4g dongle" => Some("VGN V98 Pro"),
        "vgn vxe75 v2 2.4g dongle" => Some("VGN VXE75 V2"),
        _ => None,
    };
    if col.pid == 0x5088 && (fixed_label.is_some() || V87_PRODUCTS.contains(&product.as_str())) {
        if any_keyboard_key_pressed() {
            return None;
        }
        let mut handle = col.open_read_write()?;
        let (level, charging) = read_interrupt_battery(
            &mut handle,
            batch,
            &vgn_evision_06_request(),
            64,
            4,
            8,
            // 接收器从睡眠恢复后，应答可能迟于一秒。
            Duration::from_millis(2500),
            |r| {
                if r.len() == 64 && r[0] == 4 && r[3] == 0xFF {
                    return Some(None);
                }
                if fixed_label.is_some() {
                    parse_vgn_s99_reply(r).map(Some)
                } else {
                    parse_vxe_v87_reply(r).map(Some)
                }
            },
        )??;
        let label = fixed_label.unwrap_or("VXE V87");
        return Some(vec![UsbReading::named(
            label,
            Kind::Keyboard,
            level,
            charging,
        )]);
    }

    let label = match (col.pid, product.as_str()) {
        (0x5055, name) => {
            let label = wired_320f_keyboard(name)?;
            if label == VGN_V98_PRO_V2 && col.interface != Some(1) {
                return None;
            }
            label
        }
        (0x5088, "atk v75x 2.4g dongle") => "ATK V75X",
        (0x5088, "vgn n75 pro 2.4g dongle") => "VGN N75 PRO",
        (pid, name) if col.interface == Some(1) && is_vgn_v98_pro_v2(pid, name) => VGN_V98_PRO_V2,
        _ => return None,
    };
    query_atk_v75x_collection(receiver, col, label, activity, batch)
}

fn query_atk_v75x_collection(
    receiver: &UsbReceiver,
    col: &Collection,
    label: &'static str,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let wired = col.pid == 0x5055;
    let reading = |(level, charging)| {
        // V98 Pro V2 的接收器即使插线充电也返回 00，只有直连能判断充电状态。
        let charging = (wired || label != VGN_V98_PRO_V2).then_some(charging);
        vec![UsbReading::named(label, Kind::Keyboard, level, charging)]
    };
    let state_key = format!("{}#atk_kb", receiver.instance);
    let sequence = {
        let st = activity.state_mut::<AtkKeyboardState>(&state_key);
        if st.label != label {
            st.cached = None;
            st.fresh_at = None;
            st.tried_at = None;
            st.label = label.to_owned();
        }
        if st.path != col.path {
            st.path.clone_from(&col.path);
            st.cached = st.cached.map(|(lvl, _)| (lvl, false));
            st.fresh_at = None;
            st.tried_at = None;
        }
        if any_keyboard_key_pressed() {
            return st.cached.map(reading);
        }
        if !wired {
            if st.fresh_at.is_some_and(|t| t.elapsed() < ATK_KB_REFRESH)
                && let Some(sample) = st.cached
            {
                return Some(reading(sample));
            }
            if st.tried_at.is_some_and(|t| t.elapsed() < ATK_KB_RETRY) {
                return None;
            }
        }
        st.tried_at = Some(Instant::now());
        st.sequence = if wired { 1 } else { (st.sequence % 0xFFFF) + 1 };
        st.sequence
    };

    let mut handle = col.open_read_write()?;
    let req = atk_v75x_request(sequence);
    let sample = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        64,
        4,
        10,
        Duration::from_millis(1000),
        |r| {
            if r.len() == 64 && r[..3] == req[..3] && r[3] == 0xFF {
                return Some(None);
            }
            if wired {
                parse_wired_320f(r, label).map(Some)
            } else {
                parse_atk_v75x_reply(r, sequence, label).map(Some)
            }
        },
    )??;

    let st = activity.state_mut::<AtkKeyboardState>(&state_key);
    st.cached = Some(sample);
    st.fresh_at = Some(Instant::now());

    Some(reading(sample))
}

// =============================================================================
// 7. VGN Neon75 (`3151:5038`), Falcon 3 (`391D:1A2A`), Dragonfly 3 / F1 / F2, Bytech
// =============================================================================

fn vgn_neon75_request() -> [u8; 65] {
    let mut query = [0u8; 65];
    query[0] = 0x00;
    query[1] = 0xF7;
    query[8] = 0x08;
    query
}

fn parse_vgn_neon75_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = if reply.len() == 65 && reply[0] == 0 {
        &reply[1..]
    } else {
        reply
    };
    if payload.len() == 64
        && payload[0] != 0
        && payload[3] == 0
        && matches!(payload[6], 1 | 3)
        && payload[1] <= 100
    {
        Some((payload[1], None))
    } else {
        None
    }
}

fn query_vgn_neon75(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (YICHIP_VID, 0x5038)
            && (c.usage_page, c.usage) == (0xFFFF, 0x0002)
            && c.feature_len == 65
            && c.supports_feature(0x00)
    })?;
    let mut handle = col.open_read_write()?;
    let req = vgn_neon75_request();
    if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(35)) {
        return None;
    }
    let reply = handle.get_feature(batch, 0x00, Duration::from_millis(300))?;
    let (level, charging) = parse_vgn_neon75_reply(&reply)?;
    Some(vec![UsbReading::named(
        "VGN Neon75",
        Kind::Keyboard,
        level,
        charging,
    )])
}

/// `VgnFalcon3Provider` (`391D:1A2A` on `0xFFA0:0x0002`, supporting both 33B and 64B report lengths).
fn vgn_falcon3_request(report_len: usize) -> Vec<u8> {
    let mut req = vec![0u8; report_len];
    req[0] = 0xA0;
    req[1] = 0x02;
    req[2] = 0x25;
    req
}

fn parse_vgn_falcon3_reply(reply: &[u8], expected_len: usize) -> Option<(u8, Option<bool>)> {
    if matches!(expected_len, 33 | 64)
        && reply.len() == expected_len
        && reply.starts_with(&[0xA0, 0x02, 0x25])
        && (1..=100).contains(&reply[3])
    {
        Some((reply[3], None))
    } else {
        None
    }
}

fn query_vgn_falcon3(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = unique_collection(&receiver.collections, |c| {
        (c.vid, c.pid) == (VGN_NEW_VID, 0x1A2A)
            && (c.usage_page, c.usage) == (0xFFA0, 0x0002)
            && matches!((c.input_len, c.output_len), (33, 33) | (64, 64))
            && c.supports_pair(0xA0, 0xA0)
    })?;
    let mut handle = col.open_read_write()?;
    let expected_len = col.input_len;
    let req = vgn_falcon3_request(col.output_len);
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        expected_len,
        4,
        8,
        Duration::from_millis(500),
        |r| parse_vgn_falcon3_reply(r, expected_len),
    )?;
    Some(vec![UsbReading::named(
        "VGN 猎鹰 3 系列",
        Kind::Mouse,
        level,
        charging,
    )])
}

/// `VgnDragonfly3ProProvider` (`391D:1A03`, manufacturer `"YJX-CHIP"`, `MI_02`, `0xFF01:0x0010`, `(65, 65, 0)`).
fn vgn_dragonfly_3_pro_request() -> [u8; 65] {
    let mut req = [0u8; 65];
    req[..6].copy_from_slice(&[0x00, 0x55, 0x30, 0xA5, 0x2E, 0x2E]);
    req
}

fn parse_vgn_dragonfly_3_pro_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = if reply.len() == 65 {
        strip_zero_report_id(reply)
    } else {
        reply
    };
    if payload.len() == 64
        && payload.starts_with(&[0xAA, 0x30, 0xA5, 0x2E])
        && (1..=100).contains(&payload[8])
        && payload[9] == 0
    {
        Some((payload[8], Some(false)))
    } else {
        None
    }
}

/// `VgnDragonfly3SeProvider` (`391D:1A01`, `MI_02`, `0xFF01:0x0010`, `(65, 65)`).
fn vgn_dragonfly_3_se_request() -> [u8; 65] {
    let mut req = [0u8; 65];
    req[..3].copy_from_slice(&[0x00, 0x55, 0x30]);
    req
}

fn parse_vgn_dragonfly_3_se_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    let payload = if reply.len() == 65 {
        strip_zero_report_id(reply)
    } else {
        reply
    };
    // YJX 的首字节因固件而异，按命令和有线标志关联，拒绝原样回显。
    if payload.len() == 64
        && payload[1] == 0x30
        && payload[9] != 1
        && payload[8] <= 100
        && payload != &vgn_dragonfly_3_se_request()[1..]
    {
        Some((payload[8], None))
    } else {
        None
    }
}

fn query_vgn_dragonfly_3(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = endpoint(receiver, (0xFF01, 0x10))?;
    if !report_pair(col, 0, 0, 65) {
        return None;
    }
    let label = match receiver.pid {
        0x1A01 => "VGN 蜻蜓 3 SE",
        0x1A03 => "VGN 蜻蜓 3 Pro",
        0x1A09 => "VGN 蜻蜓 Y2 V2 Pro",
        _ => return None,
    };
    // 仅实测的 YJX-CHIP Pro 固件使用 A5 2E 参数；其他同族设备发送无参数 30，失败不切换协议。
    let pro = receiver.pid == 0x1A03
        && col.interface == Some(2)
        && col.feature_len == 0
        && col.manufacturer.trim().eq_ignore_ascii_case("yjx-chip");
    let mut handle = col.open_read_write()?;
    let req = if pro {
        vgn_dragonfly_3_pro_request()
    } else {
        vgn_dragonfly_3_se_request()
    };
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        65,
        4,
        8,
        Duration::from_millis(300),
        if pro {
            parse_vgn_dragonfly_3_pro_reply
        } else {
            parse_vgn_dragonfly_3_se_reply
        },
    )?;
    Some(vec![UsbReading::named(label, Kind::Mouse, level, charging)])
}

/// KC2 的设备信息命令，输出 B3，应答 B4。
fn vgn_turbo_plus_kc2_request() -> [u8; 64] {
    let mut req = [0u8; 64];
    req[0] = 0xB3;
    req[1] = 0x06;
    req
}

fn parse_vgn_turbo_plus_kc2_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    if reply.len() != 64 || !reply.starts_with(&[0xB4, 0x06]) {
        return None;
    }
    let level = reply[20] & 0x7F;
    (1..=100).contains(&level).then_some((level, None))
}

fn kc2_model(pid: u16) -> Option<(&'static str, u8)> {
    let label = match pid {
        0x1A20 => "VGN 蜻蜓 3 Turbo",
        0x1A21 => "VGN 蜻蜓 3 Turbo+",
        0x1A22 => "VGN 蜻蜓 F1 V5 Turbo",
        0x1A23 => "VGN 蜻蜓 F1 V5 Turbo+",
        0x1A35 => "VGN 蜻蜓 3 MINI Turbo",
        0x1A36 => "VGN 蜻蜓 3 MINI Turbo+",
        0x1A3B => "VGN 蜻蜓 F1 V5 Air Turbo",
        0x1A3C => "VGN 蜻蜓 F1 V5 Air Turbo+",
        0x1A3E => return Some(("VGN 蜻蜓 3 RT+", 2)),
        _ => return None,
    };
    Some((label, 1))
}

fn query_vgn_turbo_plus_kc2(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let (label, interface) = kc2_model(receiver.pid)?;
    let col = unique_collection(&receiver.collections, |c| {
        c.vid == VGN_NEW_VID
            && c.pid == receiver.pid
            && c.interface == Some(interface)
            && (c.usage_page, c.usage) == (0xFFC1, 0x0001)
    })?;
    if (col.input_len, col.output_len) != (64, 64) || !report_pair(col, 0xB4, 0xB3, 64) {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let req = vgn_turbo_plus_kc2_request();
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        64,
        4,
        8,
        Duration::from_millis(800),
        |r| {
            // 低七位为零表示鼠标休眠；遇到该状态就停止等候本轮电量。
            if r.len() == 64 && r.starts_with(&[0xB4, 6]) && r[20] & 0x7F == 0 {
                return Some(None);
            }
            parse_vgn_turbo_plus_kc2_reply(r).map(Some)
        },
    )??;
    Some(vec![UsbReading::named(label, Kind::Mouse, level, charging)])
}

/// `VgnF2TurboPlusProvider` (`391D:1A31`, `MI_01`, `&col05#`, `0xFF02:0x0002`, `(17, 17)`).
fn parse_vgn_f2_turbo_plus_status(
    reply: &[u8],
    command: u8,
    request: &[u8; COMPX_LEN],
) -> Option<(u8, u8)> {
    if reply.len() == COMPX_LEN
        && reply[..4] == [COMPX_REPORT_ID, command, 0x00, 0x00]
        && reply != request.as_slice()
    {
        Some((reply[6], reply[7]))
    } else {
        None
    }
}

fn is_vgn_f2_turbo_plus_collection(col: &Collection) -> bool {
    (col.vid, col.pid) == (VGN_NEW_VID, 0x1A31)
        && col.interface == Some(1)
        && col.col == Some(5)
        && col.path.to_ascii_lowercase().contains("&col05#")
        && (col.usage_page, col.usage) == (0xFF02, 0x0002)
        && (col.input_len, col.output_len) == (COMPX_LEN, COMPX_LEN)
        && col.supports_pair(COMPX_REPORT_ID, COMPX_REPORT_ID)
}

fn query_vgn_f2_turbo_plus(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let col = endpoint(receiver, (0xFF02, 2))?;
    if !sole_pair(col, COMPX_REPORT_ID, COMPX_LEN) {
        return None;
    }
    let mut handle = col.open_read_write()?;

    let online_req = compx_request_cmd(COMPX_CMD_ONLINE);
    let online = read_interrupt_battery(
        &mut handle,
        batch,
        &online_req,
        COMPX_LEN,
        4,
        8,
        Duration::from_millis(300),
        |r| parse_vgn_f2_turbo_plus_status(r, COMPX_CMD_ONLINE, &online_req),
    )?;
    if online.0 != 1 {
        return None;
    }

    let batt_req = compx_request_cmd(COMPX_CMD_POWER);
    let (level, flag) = read_interrupt_battery(
        &mut handle,
        batch,
        &batt_req,
        COMPX_LEN,
        4,
        8,
        Duration::from_millis(300),
        |r| parse_vgn_f2_turbo_plus_status(r, COMPX_CMD_POWER, &batt_req),
    )?;
    if !(1..=100).contains(&level) {
        return None;
    }
    let charging = match flag {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some(vec![UsbReading::named(
        "VGN 蜻蜓 F2 Turbo+",
        Kind::Mouse,
        level,
        charging,
    )])
}

/// 北影键盘共用的 0x87 电量查询，校验和包含报告 ID。
fn bytech_request(report_id: u8) -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = report_id;
    frame[1] = 0x87;
    frame[4] = 0x01;
    frame[63] = 0xFFu8.wrapping_sub(sum_u8(&frame[..63]));
    frame
}

fn parse_bytech_reply(
    reply: &[u8],
    report_id: u8,
    report_charging: bool,
) -> Option<(u8, Option<bool>)> {
    let level = bytech_level(reply, report_id)?;
    let charging = report_charging.then_some((reply[8] & 0xF0) != 0);
    (level != 0).then_some((level, charging))
}

// 有效电量帧里的 0 表示休眠，直查收到它后不得再走分片回退。
fn bytech_level(reply: &[u8], report_id: u8) -> Option<u8> {
    if reply.len() != 64
        || reply[..3] != [report_id, 0x87, 0x00]
        || reply[4..6] != [0x01, 0x00]
        || !(2..=56).contains(&reply[6])
        || reply[7] > 100
    {
        return None;
    }
    Some(reply[7])
}

// Wireless8K 把 64 字节查询分成 5 帧，三个字段的最高位依次携带同步号的三位。
fn x98_fragment(id: u8, index: u8, sync: u8, data: &[u8]) -> [u8; 20] {
    let mut frame = [0; 20];
    frame[0] = id;
    frame[1] = 0x66;
    frame[2] = 5 | ((sync & 4) << 5);
    frame[3] = index | ((sync & 2) << 6);
    frame[4] = data.len() as u8 | ((sync & 1) << 7);
    let end = 5 + data.len();
    frame[5..end].copy_from_slice(data);
    frame[end] = sum_u8(&frame[1..end]);
    frame
}

// ACK 只保留同步位，清空长度，否则设备会反复重发首帧。写入时由 HID 层补零。
fn x98_ack(frame: &[u8]) -> [u8; 6] {
    let mut ack = [frame[0], 0x66, frame[2], frame[3], frame[4] & 0x80, 0];
    ack[5] = sum_u8(&ack[1..5]);
    ack
}

fn append_x98_fragment(frame: &[u8], id: u8, body: &mut Vec<u8>) -> Option<[u8; 6]> {
    if !matches!(frame.len(), 20 | 64) || frame[..2] != [id, 0x66] || frame[2] & 0x7F != 5 {
        return None;
    }
    let index = frame[3] & 0x7F;
    let len = usize::from(frame[4] & 0x7F);
    if !matches!((index, len), (1..=4, 14) | (5, 7 | 8))
        || sum_u8(&frame[1..5 + len]) != frame[5 + len]
    {
        return None;
    }
    let offset = usize::from(index - 1) * 14;
    let data = &frame[5..5 + len];
    if offset == body.len() {
        body.extend_from_slice(data);
    } else if body.get(offset..) != Some(data) {
        return None;
    }
    // ACK 丢失时，重复片只补发确认，不重复拼接。
    Some(x98_ack(frame))
}

fn parse_wireless8k(mut body: Vec<u8>, id: u8, x98: bool) -> Option<(u8, Option<bool>)> {
    // 实测 63 字节回复省略了起始报告 ID，校验时仍计入该字节。
    if body.len() == 63 {
        body.insert(0, id);
    }
    if x98 && sum_u8(&body) != 0xFF {
        return None;
    }
    parse_bytech_reply(&body, id, x98)
}

fn read_wireless8k(
    handle: &mut HidHandle,
    batch: &Batch,
    sync: &mut u8,
    id: u8,
    x98: bool,
) -> Option<(u8, Option<bool>)> {
    if !handle.flush_queue() {
        return None;
    }
    let timeout = Duration::from_millis(200);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut body = Vec::with_capacity(64);
    // 最后一片的 ACK 可能晚于第一片应答；整次收发只清一次队列，同时处理两种帧。
    'send: for (i, chunk) in bytech_request(id).chunks(14).enumerate() {
        *sync = (*sync + 1) & 7;
        let frame = x98_fragment(id, i as u8 + 1, *sync, chunk);
        let ack = x98_ack(&frame);
        // V4 未收到确认时用相同同步号重传；X98 保持单发。收到最后一片回复后只读不重发。
        for _ in 0..if x98 { 1 } else { 3 } {
            let left = deadline.checked_duration_since(Instant::now())?;
            if !handle.write(batch, &frame, left.min(timeout)) {
                return None;
            }
            let mut until = deadline.min(Instant::now() + timeout);
            let mut final_ack = false;
            while let Some(wait) = until.checked_duration_since(Instant::now()) {
                let Some(r) = handle.read_raw(batch, wait) else {
                    break;
                };
                if r.len() != handle.input_len() {
                    continue;
                }
                if r.starts_with(&ack) {
                    if i < 4 {
                        continue 'send;
                    }
                } else if i == 4
                    && let Some(reply_ack) = append_x98_fragment(&r, id, &mut body)
                {
                    let left = deadline.checked_duration_since(Instant::now())?;
                    if !handle.write(batch, &reply_ack, timeout.min(left)) {
                        return None;
                    }
                    if body.len() >= 63 {
                        return parse_wireless8k(body, id, x98);
                    }
                } else {
                    continue;
                }
                final_ack = true;
                until = deadline;
            }
            if final_ack {
                return None;
            }
        }
        return None;
    }
    None
}

fn query_x98_8k(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    // 两种接收器都有 09 报告，但 20 字节的分片接口不能直发 64 字节命令。
    let (interface, len) = if receiver.vid == SINOWEALTH_VID {
        (3, 64)
    } else {
        (2, 20)
    };
    let (col, name) = unique_mapped_collection(&receiver.collections, |c| {
        if (c.vid, c.pid) != (receiver.vid, receiver.pid)
            || c.interface != Some(interface)
            || (c.usage_page, c.usage) != (0xFF60, 0x0061)
            || (c.input_len, c.output_len) != (len, len)
            || !c.supports_pair(0x09, 0x09)
        {
            return None;
        }
        x98_receiver_name(c.vid, c.pid, &c.product_lower())
    })?;
    let mut handle = col.open_read_write()?;
    let (level, charging) = if len == 20 {
        let sync = activity.state_mut::<u8>(&format!("{}#x98", receiver.instance));
        read_wireless8k(&mut handle, batch, sync, 9, true)?
    } else {
        handle.write_read_until(
            batch,
            &bytech_request(0x09),
            Duration::from_millis(800),
            |r| parse_bytech_reply(r, 0x09, true),
        )?
    };
    Some(vec![UsbReading::named(
        name,
        Kind::Keyboard,
        level,
        charging,
    )])
}

fn unique_nonzero_pair_id(col: &Collection) -> Option<u8> {
    let mut iter = (1u16..=255)
        .map(|n| n as u8)
        .filter(|&id| col.supports_pair(id, id));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn query_vgn_v87_pro_v2(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let (col, report_id) = unique_mapped_collection(&receiver.collections, |c| {
        if (c.vid, c.pid) != (VGN_NEW_VID, 0x2A06)
            || c.interface != Some(3)
            || (c.usage_page, c.usage) != (0xFF60, 0x0061)
            || (c.input_len, c.output_len) != (64, 64)
            || c.product_lower() != "vgn v87pro v2 2.4g dongle"
        {
            return None;
        }
        unique_nonzero_pair_id(c)
    })?;
    let mut handle = col.open_read_write()?;
    let req = bytech_request(report_id);
    let (level, charging) = read_interrupt_battery(
        &mut handle,
        batch,
        &req,
        64,
        4,
        8,
        Duration::from_millis(1000),
        |r| parse_bytech_reply(r, report_id, true),
    )?;
    Some(vec![UsbReading::named(
        "VGN V87 Pro V2",
        Kind::Keyboard,
        level,
        charging,
    )])
}

fn query_bytech_v4(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let label = match (receiver.vid, receiver.pid) {
        (VGN_NEW_VID, 0x2A03 | 0x2A04 | 0x200B | 0x200C) => "VGN V98 Pro V4",
        (VGN_NEW_VID, 0x2A0A | 0x201C) => "VGN V98 Pro V4 TIMI",
        (ATK_VID, 0x1242) => "ATK A87 Ultra",
        (ATK_VID, 0x1244) => "ATK A98 Ultra",
        (ATK_VID, 0x124B) => "ATK V75X Ultra",
        (ATK_VID, 0x1255) => "ATK RS8 Neo",
        (0x372E, 0x10E5 | 0x10FE) => "GravaStar Mercury K98 Pro",
        _ => return None,
    };
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = endpoint(receiver, (0xFF60, 0x61))?;
    let id = col.unique_output_id()?;
    let len = if receiver.vid == ATK_VID { 20 } else { 64 };
    if (col.input_len, col.output_len) != (len, len)
        || (len == 20 && id != 9)
        || !report_pair(col, id, id, len)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    // 有线只直查；V98 的 8K 接收器在直查静默后才回退。20 字节接口从不直发长包。
    if len == 64 {
        let wireless = matches!(receiver.pid, 0x2A03 | 0x2A04 | 0x2A0A);
        if !handle.flush_queue() {
            return None;
        }
        handle.drain_inputs(batch, 64);
        if !handle.write(batch, &bytech_request(id), Duration::from_millis(500)) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(if wireless { 400 } else { 1000 });
        for _ in 0..16 {
            let Some(r) =
                handle.read_raw(batch, deadline.saturating_duration_since(Instant::now()))
            else {
                break;
            };
            if let Some(level) = bytech_level(&r, id) {
                return (level != 0)
                    .then(|| vec![UsbReading::named(label, Kind::Keyboard, level, None)]);
            }
        }
        if !wireless {
            return None;
        }
    }
    let sync = activity.state_mut::<u8>(&format!("{}#bytech", receiver.instance));
    let (level, charging) = read_wireless8k(&mut handle, batch, sync, id, false)?;
    Some(vec![UsbReading::named(
        label,
        Kind::Keyboard,
        level,
        charging,
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_padded(hex_prefix: &str, size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(size);
        for token in hex_prefix.split_whitespace() {
            out.push(u8::from_str_radix(token, 16).expect("valid hex byte"));
        }
        out.resize(size, 0);
        out
    }

    #[test]
    fn byte_layout_checks_the_requested_id_instead_of_the_collection_maximum() {
        let report = |id, bits, count| HIDP_VALUE_CAPS {
            ReportID: id,
            BitSize: bits,
            ReportCount: count,
            ..Default::default()
        };
        let caps = [report(0xB4, 8, 63), report(4, 8, 7)];
        assert_eq!(byte_layout(&caps, 0xB4, 64), Some(64));
        assert_eq!(byte_layout(&caps, 4, 64), Some(8));
        assert_eq!(byte_layout(&caps, 0xB3, 64), None);
        assert_eq!(byte_layout(&[report(0, 8, 64)], 0, 65), Some(65));
        assert_eq!(byte_layout(&[report(0, 1, 64)], 0, 65), None);
        assert_eq!(byte_layout(&[report(8, 8, 63); 2], 8, 64), None);
        assert_eq!(byte_layout(&[report(0, 8, 32); 2], 0, 65), None);
        let mut alias = report(8, 8, 16);
        alias.IsAlias = true;
        assert_eq!(byte_layout(&[alias], 8, 17), None);
    }

    #[test]
    fn windows_button_caps_only_prove_full_byte_arrays() {
        let mut field = HIDP_BUTTON_CAPS {
            ReportID: 0x13,
            ReportCount: 19,
            ..Default::default()
        };
        assert!(button_array(&field, 0x13, 20));
        assert!(!button_array(&field, 0x13, 21));
        field.ReportID = 4;
        field.IsRange = true;
        field.Anonymous.Range.UsageMax = 255;
        assert!(button_array(&field, 4, 64));
        assert!(!button_array(&field, 5, 64));
        field.BitField = 2;
        assert!(!button_array(&field, 4, 64));
        field.BitField = 0;
        field.Anonymous.Range.UsageMin = 1;
        assert!(!button_array(&field, 4, 64));
    }

    #[test]
    fn shorter_reports_accept_only_their_own_bytes_or_windows_padding() {
        let mut raw = [0; 72];
        raw[..3].copy_from_slice(&[0x55, 0x65, 60]);
        assert_eq!(report_data(&raw[..3], 3, 64), Some(&raw[..3]));
        assert_eq!(report_data(&raw[..64], 3, 64), Some(&raw[..3]));
        assert_eq!(report_data(&raw[..4], 3, 64), None);
        assert_eq!(report_data(&raw[..2], 3, 64), None);
        raw[64] = 2;
        assert_eq!(report_data(&raw, 64, 72), None);
    }

    #[test]
    fn pid_tables_preserve_all_entries_and_sort_invariants() {
        assert_eq!(COMPX_FRAMED.len(), 65);
        assert_eq!(COMPX_OFFICIAL.len(), 311);
        assert_eq!(BIT_MOUSE.len() + ATK_NANO.len(), 72);
        assert_eq!(ATK_NANO.len(), 20);
        assert!(COMPX_OFFICIAL.windows(2).all(|w| w[0] < w[1]));
        assert!(BIT_MOUSE.windows(2).all(|w| w[0] < w[1]));
        assert!(ATK_NANO.windows(2).all(|w| w[0] < w[1]));
        assert!(ATK_NANO.iter().all(|pid| !is_bit_mouse_pid(*pid)));
        assert!(is_compx_framed(0x373B, 0x12DA));
        assert!(is_compx_framed(0x373B, 0x1278));
        assert!(is_compx_framed(0x1B1C, 0x2B2A));
        assert!(is_compx_official_or_extra(0x373B, 0x1014));
        assert!(is_compx_official_or_extra(0x3770, 0x0300));
        assert!(ATK_NANO.contains(&0x11DC) && ATK_NANO.contains(&0x1216));
        for pid in [
            0x11CA, 0x11CB, 0x1203, 0x1204, 0x1147, 0x1241, 0x1243, 0x1247, 0x1254, 0x1258,
        ] {
            assert!(!is_bit_mouse_pid(pid) && !ATK_NANO.contains(&pid));
            assert!(!is_compx_framed(ATK_VID, pid) && !is_compx_official_or_extra(ATK_VID, pid));
        }
        assert!(is_atk_evision_keyboard_pid(0x1012) && is_atk_evision_keyboard_pid(0x4288));
        assert!(!is_atk_evision_keyboard_pid(0x12DA));

        for vid in [
            0x1B1C, 0x258A, 0x25A7, 0x260D, 0x3151, 0x320F, 0x33E4, 0x3554, 0x35BB, 0x3710, 0x372E,
            0x373B, 0x3770, 0x391D,
        ] {
            assert!(supports_vid(vid), "VID {vid:04X} must be supported");
        }
        assert!(!supports_vid(0x046D));
    }

    #[test]
    fn native_atk_requires_a_valid_charge_flag_and_checksum() {
        let mut raw = compx_request();
        let parse = |r: &[u8]| parse_compx_device(r, ATK_VID, 0x1278, "");
        assert_eq!(parse(&raw), None);
        raw[5..7].copy_from_slice(&[2, 64]);
        for (flag, expected) in [
            (0, Some((64, Some(false)))),
            (1, Some((64, Some(true)))),
            (2, None),
            (0xFF, None),
        ] {
            raw[7] = flag;
            raw[16] = compx_checksum(&raw[..16]);
            assert_eq!(parse(&raw), expected);
            raw[16] ^= 1;
            assert_eq!(parse(&raw), None);
        }
    }

    #[test]
    fn compx_report_08_parses_real_captures_and_rejects_echo_or_corrupt() {
        assert_eq!(
            compx_request(),
            [0x08, 0x04, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x49]
        );
        assert_eq!(compx_request_cmd(0x03)[16], 0x4A);
        assert_eq!(compx_request_cmd(0x10)[16], 0x3D);

        // Pulsar X2 CrazyLight Mini (wireless 20%, charging 25%), VGN Dragonfly 4K (25%), ATK A9 SE (35%), VGN F1 MOBA (95%)
        let pulsar_rx = [
            0x08, 0x04, 0, 0, 0, 2, 0x14, 0, 0x0D, 0xEA, 0, 0, 0, 0, 0, 0, 0x3C,
        ];
        let pulsar_chg = [
            0x08, 0x04, 0, 0, 0, 2, 0x19, 1, 0x0E, 0x52, 0, 0, 0, 0, 0, 0, 0xCD,
        ];
        let dragonfly_4k = [
            0x08, 0x04, 0, 0, 0, 2, 0x19, 0, 0x0E, 0x46, 0, 0, 0, 0, 0, 0, 0xDA,
        ];
        let atk_a9_se = [
            0x08, 0x04, 0, 0, 0, 2, 0x23, 0, 0x0E, 0x23, 0, 0, 0, 0, 0, 0, 0xF3,
        ];
        let vgn_f1_moba = [
            0x08, 0x04, 0, 0, 0, 2, 0x5F, 0, 0x10, 0x05, 0, 0, 0, 0, 0, 0, 0xD3,
        ];

        assert_eq!(
            parse_compx_general(&pulsar_rx, 0x3710),
            Some((20, Some(false)))
        );
        assert_eq!(
            parse_compx_general(&pulsar_chg, 0x3710),
            Some((25, Some(true)))
        );
        assert_eq!(
            parse_compx_general(&dragonfly_4k, 0x3554),
            Some((25, Some(false)))
        );
        assert_eq!(
            parse_compx_general(&atk_a9_se, 0x373B),
            Some((35, Some(false)))
        );
        assert_eq!(parse_compx_strict_01(&vgn_f1_moba), Some((95, Some(false))));

        // Reject echo, short frame, bad checksum, >100%, and non-zero status byte on Pulsar (0x3710).
        assert_eq!(parse_compx_general(&compx_request(), 0x373B), None);
        assert_eq!(parse_compx_strict_01(&compx_request()), None);
        assert_eq!(parse_compx_general(&pulsar_rx[..16], 0x3710), None);

        let mut bad_crc = vgn_f1_moba;
        bad_crc[16] = 0xD4;
        assert_eq!(parse_compx_general(&bad_crc, 0x3554), None);
        assert_eq!(parse_compx_strict_01(&bad_crc), None);

        let mut zero_real = compx_request();
        zero_real[5] = 2;
        zero_real[16] = 0x47;
        assert_eq!(
            parse_compx_general(&zero_real, 0x373B),
            Some((0, Some(false)))
        );

        let mut over = zero_real;
        over[6] = 101;
        over[16] = compx_checksum(&over[..16]);
        assert_eq!(parse_compx_general(&over, 0x373B), None);

        let mut status_nonzero = vgn_f1_moba;
        status_nonzero[2] = 1;
        status_nonzero[16] = compx_checksum(&status_nonzero[..16]);
        assert_eq!(parse_compx_general(&status_nonzero, 0x3710), None);
        assert_eq!(parse_compx_strict_01(&status_nonzero), None);
        assert_eq!(
            parse_compx_general(&status_nonzero, 0x373B),
            Some((95, Some(false)))
        );

        // Pulsar X2N CrazyLight Mini ReadCIDMID hardware capture (`08 10 00 00 00 03 57 1a e4 ... e5`)
        let model_reply = [
            0x08, 0x10, 0x00, 0x00, 0x00, 0x03, 0x57, 0x1A, 0xE4, 0, 0, 0, 0, 0, 0, 0, 0xE5,
        ];
        assert_eq!(parse_compx_model(&model_reply), Some((87, 26)));
        assert_eq!(
            pulsar_xs1_model_name(87, 26),
            Some("Pulsar X2N CrazyLight Mini")
        );
    }

    #[test]
    fn ipi_qi_pro_and_io_aurora_power_variants() {
        let mut online = hex_padded("08 03 00 00 00 00 01 00 02 03", 17);
        online[16] = compx_checksum(&online[..16]);
        assert_eq!(parse_ipi_qi_pro_online(&online), Some(true));
        assert_eq!(
            parse_ipi_qi_pro_online(&compx_request_cmd(COMPX_CMD_ONLINE)),
            None
        );

        let mut pwr = hex_padded("08 04 00 00 00 00 53 01 0F B4", 17);
        pwr[16] = compx_checksum(&pwr[..16]);
        assert_eq!(parse_compx_strict_01(&pwr), Some((83, Some(true))));
        assert_eq!(parse_io_aurora_power(&pwr), Some((83, Some(true))));

        // IO Aurora power=2 (full on cable -> charging true) and power=3 (unknown charging -> None)
        pwr[7] = 2;
        pwr[16] = compx_checksum(&pwr[..16]);
        assert_eq!(parse_io_aurora_power(&pwr), Some((83, Some(true))));
        pwr[7] = 3;
        pwr[16] = compx_checksum(&pwr[..16]);
        assert_eq!(parse_io_aurora_power(&pwr), Some((83, None)));
        pwr[7] = 4;
        pwr[16] = compx_checksum(&pwr[..16]);
        assert_eq!(parse_io_aurora_power(&pwr), None);
    }

    #[test]
    fn compx_keyboard_0x13_requests_identity_and_captured_gs98_frames() {
        let req_online = compx_kb_request(COMPX_KB_CMD_ONLINE);
        assert_eq!(
            (req_online[0], req_online[1], req_online[2], req_online[19]),
            (0x13, 0x07, 0x01, 0x1B)
        );
        let req_batt = compx_kb_request(COMPX_KB_CMD_BATTERY);
        assert_eq!((req_batt[1], req_batt[19]), (0x4A, 0x5E));

        let mut id_frame = [0u8; COMPX_KB_LEN];
        id_frame[..11].copy_from_slice(&[0x13, 0x05, 1, 0, 10, 3, 0, 0, 0, 0, 0x65]);
        id_frame[19] = sum_u8(&id_frame[..19]);
        assert_eq!(parse_compx_kb_shared_identity(&id_frame), Some(()));
        assert_eq!(
            parse_compx_kb_shared_identity(&compx_kb_request(0x05)),
            None
        );

        id_frame[5..11].copy_from_slice(&[0x0A, 0, 0, 0, 0, 1]);
        id_frame[19] = sum_u8(&id_frame[..19]);
        assert_eq!(parse_compx_kb_shared_identity(&id_frame), Some(()));
        id_frame[10] = 9;
        id_frame[19] = sum_u8(&id_frame[..19]);
        assert_eq!(parse_compx_kb_shared_identity(&id_frame), None);

        let online = [
            0x13, 0x07, 0x01, 0x00, 0x01, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1D,
        ];
        let offline = [
            0x13, 0x07, 0x01, 0x00, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1C,
        ];
        let batt_95 = [
            0x13, 0x4A, 0x01, 0x00, 0x02, 0x5F, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xC0,
        ];
        let charging_100 = [
            0x13, 0x4A, 0x01, 0x00, 0x02, 0x64, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xD4,
        ];
        assert_eq!(parse_compx_kb_online(&online), Some(true));
        assert_eq!(parse_compx_kb_online(&offline), Some(false));
        assert_eq!(parse_compx_kb_battery(&batt_95), Some((95, Some(false))));
        assert_eq!(
            parse_compx_kb_battery(&charging_100),
            Some((100, Some(true)))
        );

        let mut err_bit = batt_95;
        err_bit[2] = 0x81;
        err_bit[19] = sum_u8(&err_bit[..19]);
        assert_eq!(parse_compx_kb_battery(&err_bit), None);

        let mut zero_lvl = batt_95;
        zero_lvl[5] = 0;
        zero_lvl[19] = sum_u8(&zero_lvl[..19]);
        assert_eq!(parse_compx_kb_battery(&zero_lvl), None);
    }

    #[test]
    fn vgn_beiying_checks_battery_replies_and_limits_charging_to_known_firmware() {
        // V108 插拔线对照（FerrisPulse #71），相同字节在未验证的接收器上只取电量。
        let mut radio = hex_padded("13 4A 01 00 02 5A 00", 20);
        radio[19] = 0xBA;
        assert_eq!(
            parse_vgn_dongle_battery(&radio, 0x2A02),
            Some((90, Some(false)))
        );
        radio[6] = 0x10;
        assert_eq!(parse_vgn_dongle_battery(&radio, 0x2A01), None);
        radio[19] = 0xCA;
        assert_eq!(
            parse_vgn_dongle_battery(&radio, 0x2A02),
            Some((90, Some(true)))
        );
        for pid in [0x2A01, 0x027B, 0x027F] {
            assert_eq!(parse_vgn_dongle_battery(&radio, pid), Some((90, None)));
        }
        assert_eq!(
            parse_vgn_dongle_battery(&compx_kb_request(0x4A), 0x2A01),
            None
        );
        radio[5] = 101;
        radio[19] = sum_u8(&radio[..19]);
        assert_eq!(parse_vgn_dongle_battery(&radio, 0x2A01), None);

        // V98 Pro V3 直连实测帧（BrimDeck #327），拒绝短包、回显和保留位。
        let mut wired = hex_padded("09 87 00 00 01 00 02 00 64 11", 520);
        assert_eq!(parse_vgn_wired_battery(&wired), Some((100, Some(true))));
        assert_eq!(parse_vgn_wired_battery(&wired[..10]), None);
        wired[9] = 0x80;
        assert_eq!(parse_vgn_wired_battery(&wired), None);
        wired[9] = 0;
        wired[8] = 0;
        assert_eq!(parse_vgn_wired_battery(&wired), None);
    }

    #[test]
    fn atk_bitmouse_and_nearlink_frames() {
        let req = bit_mouse_request(0x07, 1);
        assert_eq!(
            (req[0], req[1], req[2], req[3], req[5], req[6], req[7]),
            (0x08, 0x7D, 0x72, 0x02, 0x01, 0x07, 0x01)
        );
        // Captured `373B:1216` reply from `atk_bitmouse.py` (`08 72 00 05 00 07 01 5a bc 10 ...`)
        let nk_reply = hex_padded("08 72 00 05 00 07 01 5A BC 10", 64);
        assert_eq!(parse_nano_value(&nk_reply, 8, 7), Some(90));
        assert_eq!(parse_nano_value(&nk_reply, 1, 7), None);
        assert_eq!(parse_nano_value(&req, 8, 7), None);
        let mut charging = [0, 0x72, 0, 3, 0, 0x0F, 1, 1];
        assert_eq!(parse_nano_value(&charging, 0, 0x0F), Some(1));
        charging[6] = 2;
        assert_eq!(parse_nano_value(&charging, 0, 0x0F), None);
        assert_eq!(parse_bit_mouse_standard(&nk_reply), Some(90));

        let mut nk_err = nk_reply.clone();
        nk_err[2] = 0xFF;
        assert_eq!(parse_nano_value(&nk_err, 8, 7), None);
        assert_eq!(parse_bit_mouse_standard(&nk_err), None);

        let mut zero_dead = hex_padded("08 72 00 00 00 07 01 00 00 00", 64);
        assert_eq!(parse_bit_mouse_standard(&zero_dead), None);
        zero_dead[8] = 0xDC;
        zero_dead[9] = 0x0D; // 3548 mV -> valid 0%
        assert_eq!(parse_bit_mouse_standard(&zero_dead), Some(0));

        // ATK NearLink 8K (`373B:108C` report 0x05, `373B:108B` report 0x04)
        let nl_req = atk_nearlink_request(2, 0x05);
        assert_eq!(nl_req[..4], [0x05, 0x02, 0, 0x1A]);
        assert_eq!(parse_atk_nearlink_power(&nl_req, 5, 2), None);
        let mut nl_rep = hex_padded("05 02 00 1A 00 00 00 00 58 01", 64);
        assert_eq!(
            parse_atk_nearlink_power(&nl_rep, 5, 2),
            Some((88, Some(true)))
        );
        assert_eq!(parse_atk_nearlink_power(&nl_rep, 5, 3), None);
        assert_eq!(parse_atk_nearlink_power(&nl_rep, 4, 2), None);
        for (i, v) in [(2, 1), (3, 0xFF), (8, 0), (8, 101), (9, 2)] {
            let mut bad = nl_rep.clone();
            bad[i] = v;
            assert_eq!(parse_atk_nearlink_power(&bad, 5, 2), None);
        }
        nl_rep[0] = 4;
        nl_rep[3] = 0;
        assert_eq!(
            parse_atk_nearlink_power(&nl_rep, 4, 2),
            Some((88, Some(true)))
        );
    }

    #[test]
    fn atk_n9_v2_checks_length_charge_state_and_offline_reports() {
        assert_eq!(atk_n9_v2_request(), hex_padded("55 65 01", 64).as_slice());
        assert_eq!(
            parse_atk_n9_v2(&hex_padded("55 65 64 1A", 22), 22),
            Some(None)
        );
        assert_eq!(parse_atk_n9_v2(&hex_padded("55 0A 01", 64), 64), Some(None));
        assert_eq!(parse_atk_n9_v2(&hex_padded("55 0A 02", 64), 64), None);
        assert_eq!(parse_atk_n9_v2(&atk_n9_v2_request(), 64), None);
        assert_eq!(parse_atk_n9_v2(&hex_padded("55 65 4A 03", 64), 22), None);
        assert_eq!(parse_atk_n9_v2(&hex_padded("55 65 4A 03", 21), 21), None);
        assert_eq!(parse_atk_n9_v2(&hex_padded("55 65 65 02", 64), 64), None);
        assert_eq!(
            parse_atk_n9_v2(&hex_padded("55 65 49 03", 22), 22),
            Some(Some((73, true)))
        );
        assert_eq!(
            parse_atk_n9_v2(&hex_padded("55 65 64 02", 64), 64),
            Some(Some((100, false)))
        );
        assert_eq!(
            parse_atk_n9_v2(&hex_padded("55 65 63 04", 64), 64),
            Some(Some((99, false)))
        );
    }

    #[test]
    fn vgn_v98_pro_v2_replays_receiver_and_cable_reports() {
        let parse = |data: &[u8]| parse_atk_v75x_reply(data, 1, VGN_V98_PRO_V2);
        // 实测帧：2.4G 放电、直连充电、直连充满。
        for (frame, expected) in [
            ("04 01 00 1A 00 00 00 00 5B 00", (91, false)),
            ("04 01 00 1A 00 00 00 00 63 01", (99, true)),
            ("04 01 00 1A 00 00 00 00 64 02", (100, false)),
        ] {
            assert_eq!(parse(&hex_padded(frame, 64)), Some(expected));
        }
        assert_eq!(parse(&atk_v75x_request(1)), None);
        assert_eq!(
            parse(&hex_padded("04 01 00 1A 00 00 00 FF 00 00", 64)),
            None
        );
        assert_eq!(
            parse(&hex_padded("04 02 00 1A 00 00 00 00 5B 00", 64)),
            None
        );
        assert_eq!(
            parse(&hex_padded("04 01 00 1A 00 00 00 00 65 00", 64)),
            None
        );
        assert_eq!(
            parse(&hex_padded("04 01 00 1A 00 00 00 00 5B 00", 10)),
            None
        );
    }

    #[test]
    fn evision_04_keyboards_v75x_s99_v87_and_z87_pro() {
        // ATK V75X / VGN N75 PRO sequenced reply
        let v75x_req = atk_v75x_request(0x0003);
        assert_eq!(v75x_req[..4], [0x04, 0x03, 0x00, 0x1A]);
        assert_eq!(parse_atk_v75x_reply(&v75x_req, 0x0003, "ATK V75X"), None);
        let v75x_rep = hex_padded("04 03 00 1A 00 00 00 00 4E 01", 64);
        assert_eq!(
            parse_atk_v75x_reply(&v75x_rep, 0x0003, "ATK V75X"),
            Some((78, true))
        );
        assert_eq!(parse_atk_v75x_reply(&v75x_rep, 0x0004, "ATK V75X"), None);

        // VGN S99 (`test_vgn_s99_reads_only_the_s99_on_its_shared_receiver_id`)
        let s99_req = vgn_evision_06_request();
        assert_eq!(parse_vgn_s99_reply(&s99_req), None);
        let s99_rep = hex_padded("04 00 00 1A 06 00 00 00 5D", 64);
        assert_eq!(parse_vgn_s99_reply(&s99_rep), Some((93, None)));

        // VXE V87 (`test_v87_and_s99_keep_distinct_names_on_shared_receiver`)
        let v87_rep = hex_padded("04 00 00 1A 00 00 00 00 42 02", 64);
        assert_eq!(parse_vxe_v87_reply(&v87_rep), Some((66, Some(true))));
        assert_eq!(parse_vxe_v87_reply(&s99_req), None);
        let v87_err = hex_padded("04 00 00 1A 00 00 00 FF 42 02", 64);
        assert_eq!(parse_vxe_v87_reply(&v87_err), None);

        // ATK Z87 Pro / ATK Keyboards asleep sentinel
        let asleep = hex_padded("04 00 00 FF 06", 64);
        assert_eq!(parse_atk_evision_06_reply(&asleep), Some(None));
        assert_eq!(
            parse_atk_evision_06_reply(&s99_rep),
            Some(Some((93, Some(false))))
        );
    }

    #[test]
    fn x98_wireless8k_replays_fragmented_query_acks_and_81_percent_reply() {
        // 372E:106C 实机记录：请求末片 8 字节，回复末片只有 7 字节。
        let req = bytech_request(0x09);
        let first = x98_fragment(9, 1, 1, &req[..14]);
        assert_eq!(
            first,
            [
                9, 0x66, 5, 1, 0x8E, 9, 0x87, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x8B
            ]
        );
        assert_eq!(x98_ack(&first), [9, 0x66, 5, 1, 0x80, 0xEC]);
        let last = x98_fragment(9, 5, 5, &req[56..]);
        assert_eq!(
            &last[..14],
            &[9, 0x66, 0x85, 5, 0x88, 0, 0, 0, 0, 0, 0, 0, 0x6E, 0xE6]
        );
        assert_eq!(x98_ack(&last), [9, 0x66, 0x85, 5, 0x80, 0x70]);

        let mut body = Vec::new();
        let frames = [
            "09 66 85 81 0E 87 00 00 01 00 02 51 00 00 00 00 00 00 00 55",
            "09 66 85 82 8E 00 00 00 00 00 00 00 00 00 00 00 00 00 00 FB",
            "09 66 05 03 0E 00 00 00 00 00 00 00 00 00 00 00 00 00 00 7C",
            "09 66 05 04 8E 00 00 00 00 00 00 00 00 00 00 00 00 00 00 FD",
            "09 66 05 85 07 00 00 00 00 00 00 1B 12",
        ]
        .map(|s| hex_padded(s, 20));
        assert_eq!(append_x98_fragment(&frames[1], 9, &mut body), None);
        let mut bad = frames[0].clone();
        bad[11] = 0;
        assert_eq!(append_x98_fragment(&bad, 9, &mut body), None);
        bad[4] = 0xFF;
        assert_eq!(append_x98_fragment(&bad, 9, &mut body), None);
        assert!(body.is_empty());
        assert_eq!(
            append_x98_fragment(&frames[0], 9, &mut body),
            Some([9, 0x66, 0x85, 0x81, 0, 0x6C])
        );
        for frame in &frames {
            assert!(append_x98_fragment(frame, 9, &mut body).is_some());
        }
        assert_eq!(body.len(), 63);
        assert_eq!(
            parse_wireless8k(body.clone(), 9, true),
            Some((81, Some(false)))
        );
        body[6] = 60;
        assert_eq!(parse_wireless8k(body, 9, true), None);
        assert_eq!(parse_wireless8k(req.to_vec(), 9, true), None);
    }

    #[test]
    fn bytech_v4_fragments_use_the_descriptor_id_and_keep_sleep_distinct() {
        let mut raw = bytech_request(6);
        assert_eq!(bytech_level(&raw, 6), None);
        raw[6] = 2;
        assert_eq!(bytech_level(&raw, 6), Some(0));
        assert_eq!(parse_wireless8k(raw.to_vec(), 6, false), None);
        raw[7] = 67;
        raw[8] = 0x10;
        for (size, data) in [(20, &raw[1..]), (64, &raw[..])] {
            let mut body = Vec::new();
            for (i, chunk) in data.chunks(14).enumerate() {
                let mut frame = x98_fragment(6, i as u8 + 1, i as u8 + 6, chunk).to_vec();
                frame.resize(size, 0);
                assert_eq!(append_x98_fragment(&frame, 9, &mut body), None);
                assert_eq!(
                    append_x98_fragment(&frame, 6, &mut body),
                    Some(x98_ack(&frame))
                );
            }
            assert_eq!(parse_wireless8k(body, 6, false), Some((67, None)));
        }
    }

    #[test]
    fn shared_320f_and_1k_require_their_own_products_and_reply_layouts() {
        assert_eq!(wired_320f_keyboard("  vXe V87 rgb "), Some("VXE V87 RGB"));
        assert_eq!(wired_320f_keyboard("S99"), Some("VGN S99"));
        for other in [
            "",
            "WOB",
            "Rainy75",
            "VGN S99 2.4G Dongle",
            "SC900PRO",
            "VXE V87X",
        ] {
            assert_eq!(wired_320f_keyboard(other), None);
        }
        let mut raw = atk_v75x_request(1);
        assert_eq!(parse_wired_320f(&raw, "VGN S99"), None);
        raw[9] = 2;
        assert_eq!(parse_wired_320f(&raw, "VGN S99"), Some((0, true)));
        raw[8] = 90;
        raw[9] = 1;
        assert_eq!(parse_wired_320f(&raw, "VGN S99"), Some((90, false)));
        assert_eq!(parse_wired_320f(&raw, VGN_V98_PRO_V2), Some((90, true)));
        raw[3] = 0xFF;
        assert_eq!(parse_wired_320f(&raw, "VGN S99"), None);
        let mut by = compx_kb_request(0x4A);
        assert_eq!(parse_vgn_dongle_battery(&by, 0x0150), None);
        by[4..7].copy_from_slice(&[2, 51, 0x10]);
        by[19] = 0;
        assert_eq!(parse_vgn_dongle_battery(&by, 0x0150), Some((51, None)));
        assert_eq!(parse_vgn_dongle_battery(&by, 0x01BB), None);
        assert_eq!(parse_compx_kb_battery(&by), None);
        by[19] = sum_u8(&by[..19]);
        assert_eq!(parse_vgn_dongle_battery(&by, 0x0150), Some((51, None)));
        assert_eq!(
            parse_vgn_dongle_battery(&by, 0x024F),
            Some((51, Some(true)))
        );
        by[5] += 1;
        assert_eq!(parse_vgn_dongle_battery(&by, 0x0150), None);
        by[4] = 0;
        by[19] = sum_u8(&by[..19]);
        assert_eq!(parse_vgn_dongle_battery(&by, 0x0150), None);
        assert_eq!(parse_vgn_dongle_battery(&by, 0x01BB), Some((52, None)));
    }

    #[test]
    fn strict_compx_checks_status_voltage_and_product_before_interpreting_charge() {
        let mut r = compx_request();
        r[5..10].copy_from_slice(&[2, 46, 1, 0x0F, 0xAC]);
        r[16] = compx_checksum(&r[..16]);
        assert_eq!(
            parse_compx_device(&r, 0x3554, 0xF5AC, ""),
            Some((46, Some(true)))
        );
        assert_eq!(parse_compx_device(&r, 0x3554, 0xFB63, ""), Some((46, None)));
        for pid in [0xF500, 0xF522, 0xF54B, 0xF5BB] {
            assert!(is_compx_official_or_extra(COMPX_VID, pid) || is_compx_framed(COMPX_VID, pid));
            assert_eq!(parse_compx_device(&r, COMPX_VID, pid, ""), Some((46, None)));
            let mut err = r;
            err[2] = 1;
            err[16] = compx_checksum(&err[..16]);
            assert_eq!(parse_compx_device(&err, COMPX_VID, pid, ""), None);
        }
        assert_eq!(parse_compx_device(&r, 0x391D, 0x1A05, ""), Some((78, None)));
        assert_eq!(
            parse_compx_device(&r, 0x3554, 0xF517, "EWEADN 8K"),
            Some((78, Some(true)))
        );
        for product in ["Scyrox", "EWEADN 8K Receiver", ""] {
            assert_eq!(
                parse_compx_device(&r, 0x3554, 0xF517, product),
                Some((46, Some(true)))
            );
        }
        assert_eq!(voltage_percent(0, false), None);
        assert_eq!(voltage_percent(3540, false), Some(16));
        assert_eq!(voltage_percent(4200, true), Some(99));
        assert_eq!(voltage_percent(4200, false), Some(100));
        for (pos, value) in [(2, 0xFF), (5, 0), (6, 101), (7, 2)] {
            let mut damaged = r;
            damaged[pos] = value;
            damaged[16] = compx_checksum(&damaged[..16]);
            assert_eq!(parse_compx_device(&damaged, 0x3554, 0xF5AC, ""), None);
        }
        for (vid, pid) in [(0x3554, 0xF5A9), (0x35BB, 0xD017), (0x391D, 0x1005)] {
            assert!(compx_mi01(vid, pid));
            assert!(is_compx_official_or_extra(vid, pid) || is_compx_framed(vid, pid));
        }
    }

    #[test]
    fn kc2_and_yjx_reject_asleep_and_unrelated_reports() {
        assert_eq!(kc2_model(0x1A3E).unwrap().1, 2);
        assert_eq!(kc2_model(0x1A3B).unwrap().1, 1);
        assert_eq!(kc2_model(0x1A3D), None);
        let mut r = [0; 64];
        r[..2].copy_from_slice(&[0xB4, 6]);
        for (raw, level) in [(0x80, None), (0xFF, None), (0x9E, Some((30, None)))] {
            r[20] = raw;
            assert_eq!(parse_vgn_turbo_plus_kc2_reply(&r), level);
        }
        assert_eq!(parse_vgn_turbo_plus_kc2_reply(&r[..63]), None);
        let mut yjx = [0; 64];
        yjx[1] = 0x30;
        yjx[8] = 90;
        assert_eq!(parse_vgn_dragonfly_3_se_reply(&yjx), Some((90, None)));
        yjx[9] = 1;
        assert_eq!(parse_vgn_dragonfly_3_se_reply(&yjx), None);
        assert_eq!(
            parse_vgn_dragonfly_3_se_reply(&vgn_dragonfly_3_se_request()),
            None
        );
    }

    #[test]
    fn vgn_neon75_falcon3_dragonfly3_turbo_plus_and_bytech_vectors() {
        // VGN Neon75 (`3151:5038`)
        let neon_req = vgn_neon75_request();
        assert_eq!(neon_req[..9], [0x00, 0xF7, 0, 0, 0, 0, 0, 0, 0x08]);
        let neon_100 = hex_padded("00 01 64 00 00 00 00 01", 65);
        let neon_0 = hex_padded("00 01 00 00 00 00 00 03", 65);
        assert_eq!(parse_vgn_neon75_reply(&neon_100), Some((100, None)));
        assert_eq!(parse_vgn_neon75_reply(&neon_100[1..]), Some((100, None)));
        assert_eq!(parse_vgn_neon75_reply(&neon_0), Some((0, None)));
        assert_eq!(parse_vgn_neon75_reply(&neon_req), None);
        for (idx, bad) in [(1usize, 0u8), (2, 101), (4, 1), (7, 2), (7, 0)] {
            let mut wrong = neon_100.clone();
            wrong[idx] = bad;
            assert_eq!(parse_vgn_neon75_reply(&wrong), None);
        }

        // VGN Falcon 3 (`391D:1A2A`) — both 33B and 64B variants
        assert_eq!(vgn_falcon3_request(33)[..3], [0xA0, 0x02, 0x25]);
        assert_eq!(
            parse_vgn_falcon3_reply(&hex_padded("A0 02 25 3D", 33), 33),
            Some((61, None))
        );
        assert_eq!(
            parse_vgn_falcon3_reply(&hex_padded("A0 02 25 50", 64), 64),
            Some((80, None))
        );
        assert_eq!(parse_vgn_falcon3_reply(&vgn_falcon3_request(33), 33), None);
        assert_eq!(
            parse_vgn_falcon3_reply(&hex_padded("A0 02 25 3D", 64), 33),
            None
        );

        // VGN Dragonfly 3 Pro (`391D:1A03`) & Dragonfly 3 SE (`391D:1A01`)
        assert_eq!(
            vgn_dragonfly_3_pro_request()[..6],
            [0x00, 0x55, 0x30, 0xA5, 0x2E, 0x2E]
        );
        assert_eq!(vgn_dragonfly_3_se_request()[..3], [0x00, 0x55, 0x30]);
        let df_wired = hex_padded("AA 30 A5 2E 0A 00 00 00 4A 01", 64);
        let df_zero = hex_padded("AA 30 A5 2E 0A 00 00 00 00 00", 64);
        let df_74 = hex_padded("AA 30 A5 2E 0A 00 00 00 4A 00", 64);
        let df_74_raw = hex_padded("00 AA 30 A5 2E 0A 00 00 00 4A 00", 65);
        assert_eq!(parse_vgn_dragonfly_3_pro_reply(&df_wired), None);
        assert_eq!(parse_vgn_dragonfly_3_pro_reply(&df_zero), None);
        assert_eq!(
            parse_vgn_dragonfly_3_pro_reply(&df_74),
            Some((74, Some(false)))
        );
        assert_eq!(
            parse_vgn_dragonfly_3_pro_reply(&df_74_raw),
            Some((74, Some(false)))
        );
        assert_eq!(parse_vgn_dragonfly_3_se_reply(&df_wired), None);
        assert_eq!(parse_vgn_dragonfly_3_se_reply(&df_74), Some((74, None)));
        assert_eq!(parse_vgn_dragonfly_3_se_reply(&df_74_raw), Some((74, None)));

        // VGN Dragonfly 3 Turbo+ / F1 V5 Turbo+ KC2 (`391D:1A21` / `1A23`) — exact #856 capture
        assert_eq!(vgn_turbo_plus_kc2_request()[..2], [0xB3, 0x06]);
        let kc2_reply = hex_padded(
            "B4 06 00 22 22 62 90 01 78 05 40 06 08 07 00 19 91 06 04 0A 3F 10 A4 00 00 00 00 BB 00 00 01 04 04 04 04 04 04 04 04 04 04 10 A4 01 00 01 02 03 04 05 07 05 FF 01 97 01 00 00 06 00 00 DB 01 00",
            64,
        );
        assert_eq!(parse_vgn_turbo_plus_kc2_reply(&kc2_reply), Some((63, None)));

        // VGN F2 Turbo+ (`391D:1A31`)
        let f2_online_req = compx_request_cmd(0x03);
        let f2_batt_req = compx_request_cmd(0x04);
        assert_eq!(
            parse_vgn_f2_turbo_plus_status(
                &hex_padded("08 03 00 00 00 04 01", 17),
                0x03,
                &f2_online_req
            ),
            Some((1, 0))
        );
        assert_eq!(
            parse_vgn_f2_turbo_plus_status(&f2_online_req, 0x03, &f2_online_req),
            None
        );
        assert_eq!(
            parse_vgn_f2_turbo_plus_status(
                &hex_padded("08 04 00 00 00 04 45 01 0F A0", 17),
                0x04,
                &f2_batt_req
            ),
            Some((69, 1))
        );

        // VGN Bytech V3 (`391D:2A06`, `2A03`, `2A04`, `2A0A`)
        let bytech_req = bytech_request(0x09);
        assert_eq!(bytech_req[..5], [0x09, 0x87, 0x00, 0x00, 0x01]);
        assert_eq!(bytech_req[63], 0x6E);
        assert_eq!(parse_bytech_reply(&bytech_req, 0x09, true), None);
        assert_eq!(
            parse_bytech_reply(&hex_padded("09 87 00 00 01 00 02 00", 64), 0x09, false),
            None
        );
        assert_eq!(
            parse_bytech_reply(&hex_padded("09 87 00 00 01 00 02 60 10", 64), 0x09, false),
            Some((96, None))
        );
        assert_eq!(
            parse_bytech_reply(&hex_padded("09 87 00 00 01 00 02 61 10", 64), 0x09, true),
            Some((97, Some(true)))
        );
        assert_eq!(
            parse_bytech_reply(&hex_padded("04 87 00 00 01 00 02 61 10", 64), 0x09, true),
            None
        );
    }
}
