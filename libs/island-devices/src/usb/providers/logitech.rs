//! Logitech HID++ 1.0 / 2.0 multi-slot wireless bus and Logitech / Astro headset battery protocols.
//!
//! Clean-room Rust implementation of public wire protocols & MIT references:
//! - Logitech HID++ 2.0 / 1.0 (`0xFF00` / `0xFF43` / `0x000C`): Unifying, Bolt, Lightspeed,
//!   Powerplay, Nano receivers (slots `1..=6`), direct wireless/cabled devices (`0xFF`),
//!   features `0x0000` (`IRoot`), `0x0003` (`DeviceInfo`), `0x0005` (`DeviceTypeAndName`),
//!   `0x1004` (`UnifiedBattery`), `0x1000` (`BatteryUnifiedLevelStatus`),
//!   `0x1001` (`BatteryVoltage`), `0x1F20` (`ADCMeasurement`), and HID++ 1.0 registers `0x0D`/`0x07`.
//! - Logitech Centurion bridge (G PRO X 2, G522, PRO X 3) and F2 (G735, ASTRO A30).
//! - Logitech G435 LIGHTSPEED Realtek PA bridge (`046D:0ACB`, `0xFFC0`, feature `0x06`, 15-min cache).
//! - Logitech G325 LIGHTSPEED (`046D:0B21`, `0xFFA0:0x0001`, report `0x50`/`0x23`).
//! - Astro A50 Gen 4 / Gen 5 base stations (`0xFF32:0x0074`, report `0x02`).

use std::time::{Duration, Instant};

use crate::{
    apartment::Event,
    battery::Batch,
    model::{Kind, Source},
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        catalog,
        io::{Collection, HidHandle, bluetooth_hid_path},
    },
};

const LOGITECH_VID: u16 = 0x046D;
const ASTRO_VID: u16 = 0x9886;

// Dedicated non-HID++ Logitech / Astro wireless headset PIDs under VID 0x046D.
const PID_G435_RTK: u16 = 0x0ACB;
const PID_PRO_X2_CENTURION: u16 = 0x0AF7;
const PID_ASTRO_A50_GEN5: u16 = 0x0B1C;
const PID_G325: u16 = 0x0B21;
const PID_G522: u16 = 0x0B18;
const PID_PRO_X3: u16 = 0x0B45;

// HID++ report IDs & lengths.
const HIDPP_SHORT_ID: u8 = 0x10;
const HIDPP_LONG_ID: u8 = 0x11;
const HIDPP_SHORT_LEN: usize = 7;
const HIDPP_LONG_LEN: usize = 20;

// Rotating software IDs (0x0A..=0x0F) avoid 0x00 device notifications and G HUB IDs.
const HIDPP_SWIDS: [u8; 6] = [0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F];

// HID++ 2.0 feature IDs (IRoot is always at feature index 0x00).
const ROOT_FEATURE_IDX: u8 = 0x00;
const F_DEVICE_INFO: u16 = 0x0003;
const F_DEVICE_NAME: u16 = 0x0005;
const F_BATTERY_STATUS: u16 = 0x1000;
const F_BATTERY_VOLTAGE: u16 = 0x1001;
const F_UNIFIED_BATTERY: u16 = 0x1004;
const F_ADC_MEASUREMENT: u16 = 0x1F20;
const BATTERY_FEATURES: [u16; 4] = [
    F_UNIFIED_BATTERY,
    F_BATTERY_STATUS,
    F_BATTERY_VOLTAGE,
    F_ADC_MEASUREMENT,
];

// HID++ 1.0 registers & error codes.
const REG_READ_SUBID: u8 = 0x81;
const REG_BATTERY_STATUS: u8 = 0x07;
const REG_BATTERY_CHARGE: u8 = 0x0D;
const HEADSET_REG_SUBID: u8 = 0x05;
const HEADSET_CHARGE_REG: u8 = 0x0D;
const HEADSET_CHARGING_STATE: u8 = 0x03;

const ERR_SUBID_SHORT: u8 = 0x8F;
const ERR_SUBID_LONG: u8 = 0xFF;
const ERR_OLD_PROTOCOL: u8 = 0x01;
const ERR_CONNECT_FAIL: u8 = 0x04;
const ERR_EMPTY_SLOT: u8 = 0x08;
const ERR_UNREACHABLE: u8 = 0x09;

const MIN_BATTERY_MV: u16 = 2500;
const MAX_BATTERY_MV: u16 = 5000;

const WRITE_TIMEOUT: Duration = Duration::from_millis(300);
const INITIAL_PING_TIMEOUT: Duration = Duration::from_millis(500);
const ACTIVE_REQ_TIMEOUT: Duration = Duration::from_millis(350);
const ASLEEP_PING_TIMEOUT: Duration = Duration::from_millis(160);
const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(15);
const ASLEEP_PROBE_BACKOFF: Duration = Duration::from_secs(5);
const MULTI_SLOT_SLEEP_KEEP: Duration = Duration::from_secs(300);

// Solaar Li-ion discharge curve (mV -> %).
const VOLTAGE_CURVE: &[(u16, u8)] = &[
    (4186, 100),
    (4067, 90),
    (3989, 80),
    (3922, 70),
    (3859, 60),
    (3811, 50),
    (3778, 40),
    (3751, 30),
    (3717, 20),
    (3671, 10),
    (3646, 5),
    (3579, 2),
    (3500, 0),
];

// HeadsetControl G535 discharge curve (mV -> %).
const HEADSET_CURVE: &[(u16, u8)] = &[
    (4175, 100),
    (3817, 50),
    (3766, 30),
    (3730, 20),
    (3664, 5),
    (3310, 0),
];

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(vid, LOGITECH_VID | ASTRO_VID)
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    batch.remaining()?;
    match (receiver.vid, receiver.pid) {
        (ASTRO_VID, 0x002C) => query_astro_a50_gen4(receiver, batch),
        (ASTRO_VID, 0x0062) => query_f2(receiver, batch, "ASTRO A30"),
        (LOGITECH_VID, 0x0AD8) => query_f2(receiver, batch, "Logitech G735"),
        (LOGITECH_VID, PID_ASTRO_A50_GEN5) => query_astro_a50_gen5(receiver, batch),
        (LOGITECH_VID, PID_PRO_X2_CENTURION | PID_G522 | PID_PRO_X3) => {
            query_centurion(receiver, activity, batch)
        }
        (LOGITECH_VID, PID_G435_RTK) => query_g435_rtk(receiver, activity, batch),
        (LOGITECH_VID, PID_G325) => query_g325(receiver, batch),
        (LOGITECH_VID, _) => query_hidpp(receiver, activity, batch),
        _ => None,
    }
}

// 同一物理设备有多个同用途集合时，不能靠报告长度猜测通信通道。
fn unique_collection(receiver: &UsbReceiver, page: u16, usage: u16) -> Option<&Collection> {
    let mut cols = receiver.collections.iter().filter(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid) && (c.usage_page, c.usage) == (page, usage)
    });
    let col = cols.next()?;
    cols.next().is_none().then_some(col)
}

// ============================================================================
// 1. Logitech HID++ 2.0 / 1.0 Multi-Slot Bus & HID++ Headsets
// ============================================================================

fn is_multi_slot_receiver_pid(pid: u16) -> bool {
    matches!(
        pid,
        0xC518
            | 0xC51A
            | 0xC51B
            | 0xC521
            | 0xC525
            | 0xC526
            | 0xC52B // Unifying
            | 0xC52E
            | 0xC52F // Nano
            | 0xC531
            | 0xC532 // Unifying
            | 0xC534
            | 0xC535
            | 0xC537
            | 0xC539 // Lightspeed
            | 0xC53A // Powerplay
            | 0xC53D
            | 0xC53F
            | 0xC541
            | 0xC542 // M185 Nano
            | 0xC543
            | 0xC545
            | 0xC547 // Lightspeed
            | 0xC548 // Bolt
            | 0xC54D // Lightspeed
    )
}

fn hidpp20_slot(pid: u16) -> Option<u8> {
    match pid {
        0xC54F => Some(1), // SUPERSTRIKE 接收器只转发槽 1。
        0xC0A9 | 0xB000..=0xBFFF => Some(0xFF),
        _ => None,
    }
}

fn headset_model_name(pid: u16) -> Option<&'static str> {
    match pid {
        0x0A5B => Some("Logitech G933"),
        0x0A5C => Some("Logitech G633"),
        0x0A66 => Some("Logitech G533"),
        0x0A87 => Some("Logitech G935"),
        0x0A89 => Some("Logitech G635"),
        0x0AA7 => Some("Logitech G PRO"),
        0x0AAA | 0x0ABA => Some("Logitech G PRO X"),
        0x0AB5 | 0x0AFE | 0x0B1F => Some("Logitech G733"),
        0x0AC4 => Some("Logitech G535"),
        0x0AFB | 0x0AFC => Some("Logitech G PRO X 2"),
        _ => None,
    }
}

fn hidpp10_model_identity(pid: u16) -> Option<(&'static str, Kind)> {
    match pid {
        0xC525 => Some(("Logitech MX Revolution", Kind::Mouse)),
        _ => None,
    }
}

fn hidpp_device_kind(device_type: u8) -> Option<Kind> {
    match device_type {
        0 | 2 => Some(Kind::Keyboard),  // Keyboard, Numpad
        3..=5 => Some(Kind::Mouse),     // Mouse, Trackpad, Trackball
        8 => Some(Kind::Headphones),    // Headset
        9 => Some(Kind::Camera),        // Webcam
        10..=12 => Some(Kind::Gamepad), // Steering wheel, Joystick, Gamepad
        14 => Some(Kind::Speaker),      // Speaker
        15 => Some(Kind::Microphone),   // Microphone
        _ => None,
    }
}

fn interpolate_curve(mv: u16, curve: &[(u16, u8)]) -> u8 {
    let Some(&(top_mv, top_pct)) = curve.first() else {
        return 0;
    };
    if mv >= top_mv {
        return top_pct;
    }
    for pair in curve.windows(2) {
        let (hi_mv, hi_p) = pair[0];
        let (lo_mv, lo_p) = pair[1];
        if mv >= lo_mv {
            let span_mv = f64::from(hi_mv - lo_mv);
            let frac = f64::from(mv - lo_mv) * f64::from(hi_p - lo_p) / span_mv;
            return (f64::from(lo_p) + frac).round_ties_even().clamp(0.0, 100.0) as u8;
        }
    }
    0
}

fn voltage_to_percent(mv: u16) -> u8 {
    interpolate_curve(mv, VOLTAGE_CURVE)
}

fn headset_voltage_to_percent(mv: u16) -> u8 {
    interpolate_curve(mv, HEADSET_CURVE)
}

fn build_hidpp_long_request(
    slot: u8,
    feature_idx: u8,
    function: u8,
    swid: u8,
    params: &[u8],
) -> [u8; HIDPP_LONG_LEN] {
    let mut req = [0u8; HIDPP_LONG_LEN];
    req[0] = HIDPP_LONG_ID;
    req[1] = slot;
    req[2] = feature_idx;
    req[3] = ((function & 0x0F) << 4) | (swid & 0x0F);
    let copy_len = params.len().min(HIDPP_LONG_LEN - 4);
    req[4..4 + copy_len].copy_from_slice(&params[..copy_len]);
    req
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HidppReply<'a> {
    Payload(&'a [u8]),
    Error(u8),
}

fn decode_hidpp_reply<'a>(
    raw: &'a [u8],
    slot: u8,
    feature_idx: u8,
    fn_swid: u8,
) -> Option<HidppReply<'a>> {
    if raw.len() < 4 || !matches!(raw[0], HIDPP_SHORT_ID | HIDPP_LONG_ID) || raw[1] != slot {
        return None;
    }
    if matches!(raw[2], ERR_SUBID_SHORT | ERR_SUBID_LONG)
        && raw.len() >= 6
        && raw[3] == feature_idx
        && raw[4] == fn_swid
    {
        return Some(HidppReply::Error(raw[5]));
    }
    if raw[2] == feature_idx && raw[3] == fn_swid && raw.len() >= HIDPP_SHORT_LEN {
        return Some(HidppReply::Payload(&raw[4..]));
    }
    None
}

fn parse_hidpp_charging_status(code: u8) -> Option<bool> {
    match code {
        0 | 3 => Some(false),
        1 | 2 | 4 => Some(true),
        _ => None,
    }
}

fn approx_unified_flag_percent(flags: u8) -> Option<u8> {
    match flags {
        8 => Some(90), // full
        4 => Some(50), // good
        2 => Some(20), // low
        1 => Some(5),  // critical
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParsedBattery {
    battery: Option<u8>,
    charging: Option<bool>,
    approximate: bool,
}

fn parse_hidpp_feature_battery(
    feature_id: u16,
    params: &[u8],
    unified_has_soc: bool,
    last_discharge_pct: &mut Option<u8>,
) -> Option<ParsedBattery> {
    if params.len() < 3 {
        return None;
    }
    match feature_id {
        F_UNIFIED_BATTERY => {
            // 1004 的 4 是充电故障；已充满还须确认 USB 或 POWERPLAY 正在供电。
            let charging = match params[2] {
                0 | 4 => Some(false),
                1 | 2 => Some(true),
                3 => {
                    let full =
                        params[0] == 100 || (!unified_has_soc && params[0] == 0 && params[1] == 8);
                    Some(full && matches!(params.get(3), Some(1 | 2)))
                }
                _ => None,
            };
            if unified_has_soc && params[..3] != [0, 0, 0] {
                if params[0] <= 100 {
                    return Some(ParsedBattery {
                        battery: Some(params[0]),
                        charging,
                        approximate: false,
                    });
                }
                return None;
            }
            if (1..=100).contains(&params[0]) {
                return Some(ParsedBattery {
                    battery: Some(params[0]),
                    charging,
                    approximate: false,
                });
            }
            if params[0] == 0
                && let Some(level) = approx_unified_flag_percent(params[1])
            {
                return Some(ParsedBattery {
                    battery: Some(level),
                    charging,
                    approximate: true,
                });
            }
            None
        }
        F_BATTERY_STATUS => {
            let charging = parse_hidpp_charging_status(params[2]);
            if (1..=100).contains(&params[0]) {
                Some(ParsedBattery {
                    battery: Some(params[0]),
                    charging,
                    approximate: false,
                })
            } else {
                None
            }
        }
        F_BATTERY_VOLTAGE | F_ADC_MEASUREMENT => {
            if feature_id == F_ADC_MEASUREMENT && (params[2] & 0x01) == 0 {
                // Headset is powered off / disconnected from its dongle.
                return None;
            }
            let mv = u16::from_be_bytes([params[0], params[1]]);
            if !(MIN_BATTERY_MV..=MAX_BATTERY_MV).contains(&mv) {
                return None;
            }
            let charge_complete = feature_id == F_BATTERY_VOLTAGE
                && (params[2] & 0x80) != 0
                && (params[2] & 0x07) == 1;
            if charge_complete {
                return Some(ParsedBattery {
                    battery: Some(100),
                    charging: Some(false),
                    approximate: false,
                });
            }
            let on_charger = if feature_id == F_BATTERY_VOLTAGE {
                (params[2] & 0x80) != 0 && (params[2] & 0x07) != 2
            } else {
                (params[2] & 0x02) != 0
            };
            let pct = voltage_to_percent(mv);
            if on_charger {
                // Voltage rises to ~4.2V immediately on the charger regardless of SoC;
                // retain the pre-charge discharge level if known, otherwise omit bogus 100%.
                Some(ParsedBattery {
                    battery: *last_discharge_pct,
                    charging: Some(true),
                    approximate: true,
                })
            } else {
                *last_discharge_pct = Some(pct);
                Some(ParsedBattery {
                    battery: Some(pct),
                    charging: Some(false),
                    approximate: true,
                })
            }
        }
        _ => None,
    }
}

fn parse_hidpp10_register_battery(reg: u8, params: &[u8]) -> Option<ParsedBattery> {
    match reg {
        REG_BATTERY_CHARGE => {
            if params.len() < 3 || !(1..=100).contains(&params[0]) {
                return None;
            }
            let charging = match params[2] & 0xF0 {
                0x30 => Some(false),
                0x50 | 0x90 => Some(true),
                _ => None,
            };
            Some(ParsedBattery {
                battery: Some(params[0]),
                charging,
                approximate: false,
            })
        }
        REG_BATTERY_STATUS => {
            if params.len() < 2 {
                return None;
            }
            let level = match params[0] {
                7 => 90, // full
                5 => 50, // good
                3 => 20, // low
                1 => 5,  // critical
                _ => return None,
            };
            let chg_byte = params[1];
            let charging = (chg_byte & 0x21) == 0x21 || (chg_byte & 0x22) == 0x22;
            Some(ParsedBattery {
                battery: Some(level),
                charging: Some(charging),
                approximate: true,
            })
        }
        _ => None,
    }
}

fn parse_headset_register_voltage(raw: &[u8]) -> Option<ParsedBattery> {
    if raw.len() < 7
        || !matches!(raw[0], HIDPP_SHORT_ID | HIDPP_LONG_ID)
        || raw[2] != HEADSET_REG_SUBID
        || raw[3] != HEADSET_CHARGE_REG
    {
        return None;
    }
    let mv = u16::from_be_bytes([raw[4], raw[5]]);
    if !(MIN_BATTERY_MV..=MAX_BATTERY_MV).contains(&mv) {
        return None;
    }
    let charging = match raw[6] {
        0x01 => Some(false),
        HEADSET_CHARGING_STATE => Some(true),
        _ => None,
    };
    Some(ParsedBattery {
        battery: Some(headset_voltage_to_percent(mv)),
        charging,
        approximate: true,
    })
}

struct HidppCollections<'a> {
    long_col: &'a Collection,
    short_col: Option<&'a Collection>,
    alt_col: Option<&'a Collection>,
    has_ff00_short: bool,
}

fn select_hidpp_collections(receiver: &UsbReceiver) -> Option<HidppCollections<'_>> {
    // 直连和透传只使用已确认的 FF43 通道，不能回退到通用 FF00 探测。
    let is_ff00_long = |c: &Collection, usage: u16| {
        hidpp20_slot(receiver.pid).is_none()
            && (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && c.usage_page == 0xFF00
            && c.usage == usage
            && (HIDPP_LONG_LEN..=64).contains(&c.input_len)
            && (HIDPP_LONG_LEN..=64).contains(&c.output_len)
            && c.supports_pair(HIDPP_LONG_ID, HIDPP_LONG_ID)
    };
    let ff00_long = receiver
        .collections
        .iter()
        .find(|c| is_ff00_long(c, 0x0002))
        .or_else(|| {
            receiver
                .collections
                .iter()
                .find(|c| is_ff00_long(c, 0x0001))
        });

    if let Some(long_col) = ff00_long {
        let short_col = receiver
            .collections
            .iter()
            .filter(|c| {
                c.path != long_col.path
                    && (c.vid, c.pid) == (receiver.vid, receiver.pid)
                    && c.usage_page == 0xFF00
                    && c.usage == 0x0001
                    && (HIDPP_SHORT_LEN..=64).contains(&c.input_len)
                    && c.supports_input(HIDPP_SHORT_ID)
            })
            .min_by_key(|c| u8::from(c.interface != long_col.interface));
        let has_ff00_short = short_col.is_some() || long_col.supports_input(HIDPP_SHORT_ID);
        return Some(HidppCollections {
            long_col,
            short_col,
            alt_col: None,
            has_ff00_short,
        });
    }

    // 蓝牙直连和 SUPERSTRIKE 透传均仅支持 HID++ 2.0；短报文集合只用于接收。
    if hidpp20_slot(receiver.pid).is_some() {
        let bluetooth = (0xB000..=0xBFFF).contains(&receiver.pid);
        let long_col =
            unique_collection(receiver, 0xFF43, if bluetooth { 0x0202 } else { 0x0302 })?;
        if bluetooth_hid_path(&long_col.path) != bluetooth
            || (long_col.input_len, long_col.output_len) != (HIDPP_LONG_LEN, HIDPP_LONG_LEN)
            || long_col.unique_input_id() != Some(HIDPP_LONG_ID)
            || long_col.unique_output_id() != Some(HIDPP_LONG_ID)
        {
            return None;
        }
        let short_col = if !bluetooth
            && receiver
                .collections
                .iter()
                .any(|c| (c.usage_page, c.usage) == (0xFF43, 0x0301))
        {
            let c = unique_collection(receiver, 0xFF43, 0x0301)?;
            if bluetooth_hid_path(&c.path)
                || (c.input_len, c.output_len) != (HIDPP_SHORT_LEN, HIDPP_SHORT_LEN)
                || c.unique_input_id() != Some(HIDPP_SHORT_ID)
                || c.unique_output_id() != Some(HIDPP_SHORT_ID)
            {
                return None;
            }
            Some(c)
        } else {
            None
        };
        return Some(HidppCollections {
            long_col,
            short_col,
            alt_col: None,
            has_ff00_short: false,
        });
    }

    // 3. Whitelisted HID++ wireless headsets (0xFF43:0x0202, or 0x000C:0x0001 + alt on G535 0x0AC4).
    if headset_model_name(receiver.pid).is_some() {
        let valid_headset_col = |c: &Collection, page: u16, usage: u16| {
            (c.usage_page, c.usage) == (page, usage)
                && (HIDPP_SHORT_LEN..=64).contains(&c.input_len)
                && (HIDPP_LONG_LEN..=64).contains(&c.output_len)
                && c.supports_output(HIDPP_LONG_ID)
                && (c.supports_input(HIDPP_LONG_ID) || c.supports_input(HIDPP_SHORT_ID))
        };
        if receiver.pid == 0x0AC4 {
            let consumer = receiver
                .collections
                .iter()
                .find(|c| valid_headset_col(c, 0x000C, 0x0001));
            let vendor = receiver
                .collections
                .iter()
                .find(|c| valid_headset_col(c, 0xFF43, 0x0202));
            if let Some(long_col) = consumer.or(vendor) {
                let alt_col = consumer.and(vendor);
                return Some(HidppCollections {
                    long_col,
                    short_col: None,
                    alt_col,
                    has_ff00_short: false,
                });
            }
        } else if let Some(long_col) = receiver
            .collections
            .iter()
            .find(|c| valid_headset_col(c, 0xFF43, 0x0202))
        {
            return Some(HidppCollections {
                long_col,
                short_col: None,
                alt_col: None,
                has_ff00_short: false,
            });
        }
    }

    None
}

enum HidppReqError {
    Device(u8),
    Timeout,
}

struct HidppChannel {
    long: HidHandle,
    short: Option<HidHandle>,
    alt: Option<HidHandle>,
    short_writable: bool,
    long_supports_short_out: bool,
    has_ff00_short: bool,
    swid_idx: usize,
}

impl HidppChannel {
    fn open(cols: &HidppCollections<'_>, initial_swid_idx: usize) -> Option<Self> {
        let long = cols.long_col.open_read_write()?;
        let _ = long.flush_queue();

        let mut short_writable = false;
        let short = cols.short_col.and_then(|sc| {
            let can_write = cols.has_ff00_short
                && (HIDPP_SHORT_LEN..=64).contains(&sc.output_len)
                && sc.supports_output(HIDPP_SHORT_ID);
            if can_write && let Some(h) = sc.open_read_write() {
                short_writable = true;
                let _ = h.flush_queue();
                return Some(h);
            }
            let h = sc.open_read_only()?;
            let _ = h.flush_queue();
            Some(h)
        });

        let alt = cols.alt_col.and_then(|ac| {
            let h = ac.open_read_write()?;
            let _ = h.flush_queue();
            Some(h)
        });

        let long_supports_short_out =
            cols.has_ff00_short && cols.long_col.supports_output(HIDPP_SHORT_ID);

        Some(Self {
            long,
            short,
            alt,
            short_writable,
            long_supports_short_out,
            has_ff00_short: cols.has_ff00_short,
            swid_idx: initial_swid_idx % HIDPP_SWIDS.len(),
        })
    }

    fn next_swid(&mut self) -> u8 {
        self.swid_idx = (self.swid_idx + 1) % HIDPP_SWIDS.len();
        HIDPP_SWIDS[self.swid_idx]
    }

    fn request(
        &mut self,
        batch: &Batch,
        slot: u8,
        feature_idx: u8,
        function: u8,
        params: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, HidppReqError> {
        let swid = self.next_swid();
        let req = build_hidpp_long_request(slot, feature_idx, function, swid, params);
        let fn_swid = req[3];
        if !self.long.write(batch, &req, WRITE_TIMEOUT) {
            return Err(HidppReqError::Timeout);
        }

        let deadline = Instant::now() + timeout;
        let mut first_pass = true;
        loop {
            batch.remaining().ok_or(HidppReqError::Timeout)?;
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return Err(HidppReqError::Timeout);
            };
            if rem.is_zero() {
                return Err(HidppReqError::Timeout);
            }

            let long_slice = if self.short.is_some() {
                rem.min(Duration::from_millis(if first_pass { 4 } else { 14 }))
            } else {
                rem.min(Duration::from_millis(40))
            };
            first_pass = false;

            if let Some(raw) = self.long.read_raw(batch, long_slice)
                && let Some(decoded) = decode_hidpp_reply(&raw, slot, feature_idx, fn_swid)
            {
                return match decoded {
                    HidppReply::Payload(p) => Ok(p.to_vec()),
                    HidppReply::Error(code) => Err(HidppReqError::Device(code)),
                };
            }

            if let Some(short) = &mut self.short {
                let Some(rem2) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(HidppReqError::Timeout);
                };
                if !rem2.is_zero()
                    && let Some(raw) = short.read_raw(batch, rem2.min(Duration::from_millis(3)))
                    && let Some(decoded) = decode_hidpp_reply(&raw, slot, feature_idx, fn_swid)
                {
                    return match decoded {
                        HidppReply::Payload(p) => Ok(p.to_vec()),
                        HidppReply::Error(code) => Err(HidppReqError::Device(code)),
                    };
                }
            }
        }
    }

    fn feature_index(
        &mut self,
        batch: &Batch,
        slot: u8,
        feature_id: u16,
        timeout: Duration,
    ) -> Result<Option<u8>, HidppReqError> {
        let params = [(feature_id >> 8) as u8, (feature_id & 0xFF) as u8];
        let reply = self.request(batch, slot, ROOT_FEATURE_IDX, 0x00, &params, timeout)?;
        let idx = reply.first().copied().unwrap_or(0);
        Ok((idx != 0 && idx != 0xFF).then_some(idx))
    }

    fn read_register(
        &mut self,
        batch: &Batch,
        slot: u8,
        reg: u8,
        timeout: Duration,
    ) -> Option<Vec<u8>> {
        let req = [HIDPP_SHORT_ID, slot, REG_READ_SUBID, reg, 0x00, 0x00, 0x00];
        let wrote = if let Some(short) = &mut self.short
            && self.short_writable
        {
            short.write(batch, &req, WRITE_TIMEOUT)
        } else if self.short.is_none() && self.long_supports_short_out {
            self.long.write(batch, &req, WRITE_TIMEOUT)
        } else {
            false
        };
        if !wrote {
            return None;
        }

        let deadline = Instant::now() + timeout;
        loop {
            batch.remaining()?;
            let rem = deadline.checked_duration_since(Instant::now())?;
            if rem.is_zero() {
                return None;
            }
            if let Some(short) = &mut self.short
                && let Some(raw) = short.read_raw(batch, rem.min(Duration::from_millis(12)))
                && let Some(res) = decode_hidpp_reply(&raw, slot, REG_READ_SUBID, reg)
            {
                return match res {
                    HidppReply::Payload(p) => Some(p.to_vec()),
                    HidppReply::Error(_) => None,
                };
            }
            let rem2 = deadline.checked_duration_since(Instant::now())?;
            if rem2.is_zero() {
                return None;
            }
            if let Some(raw) = self
                .long
                .read_raw(batch, rem2.min(Duration::from_millis(12)))
                && let Some(res) = decode_hidpp_reply(&raw, slot, REG_READ_SUBID, reg)
            {
                return match res {
                    HidppReply::Payload(p) => Some(p.to_vec()),
                    HidppReply::Error(_) => None,
                };
            }
        }
    }

    fn read_headset_register(
        &mut self,
        batch: &Batch,
        slot: u8,
        timeout: Duration,
    ) -> Option<ParsedBattery> {
        let mut req = [0u8; HIDPP_LONG_LEN];
        req[0] = HIDPP_LONG_ID;
        req[1] = slot;
        req[2] = HEADSET_REG_SUBID;
        req[3] = HEADSET_CHARGE_REG;

        let wrote_long = self.long.write(batch, &req, WRITE_TIMEOUT);
        let wrote_alt = self
            .alt
            .as_mut()
            .is_some_and(|alt| alt.write(batch, &req, WRITE_TIMEOUT));
        if !wrote_long && !wrote_alt {
            return None;
        }

        let deadline = Instant::now() + timeout;
        loop {
            batch.remaining()?;
            let rem = deadline.checked_duration_since(Instant::now())?;
            if rem.is_zero() {
                return None;
            }
            let slice = if self.alt.is_some() {
                rem.min(Duration::from_millis(15))
            } else {
                rem.min(Duration::from_millis(40))
            };
            if let Some(raw) = self.long.read_raw(batch, slice)
                && raw.get(1) == Some(&slot)
                && let Some(parsed) = parse_headset_register_voltage(&raw)
            {
                return Some(parsed);
            }
            if let Some(alt) = &mut self.alt {
                let rem2 = deadline.checked_duration_since(Instant::now())?;
                if !rem2.is_zero()
                    && let Some(raw) = alt.read_raw(batch, rem2.min(Duration::from_millis(15)))
                    && raw.get(1) == Some(&slot)
                    && let Some(parsed) = parse_headset_register_voltage(&raw)
                {
                    return Some(parsed);
                }
            }
        }
    }

    fn read_identity(
        &mut self,
        batch: &Batch,
        slot: u8,
    ) -> (Option<String>, Option<Kind>, Option<[u8; 4]>) {
        let mut name = None;
        let mut kind = None;
        let mut unit_id = None;

        if let Ok(Some(fi)) = self.feature_index(batch, slot, F_DEVICE_NAME, ACTIVE_REQ_TIMEOUT) {
            if let Ok(len_reply) = self.request(batch, slot, fi, 0x00, &[], ACTIVE_REQ_TIMEOUT) {
                let total_len = usize::from(len_reply.first().copied().unwrap_or(0));
                if (1..=96).contains(&total_len) {
                    let mut chunks = Vec::with_capacity(total_len);
                    while chunks.len() < total_len {
                        let offset = chunks.len() as u8;
                        let Ok(part) =
                            self.request(batch, slot, fi, 0x01, &[offset], ACTIVE_REQ_TIMEOUT)
                        else {
                            break;
                        };
                        if part.is_empty() {
                            break;
                        }
                        let take = part.len().min(total_len - chunks.len());
                        chunks.extend_from_slice(&part[..take]);
                    }
                    if let Some(assembled) = assemble_device_name(&chunks, total_len) {
                        name = Some(assembled);
                    }
                }
            }
            if let Ok(type_reply) = self.request(batch, slot, fi, 0x02, &[], ACTIVE_REQ_TIMEOUT)
                && let Some(&dev_type) = type_reply.first()
            {
                kind = hidpp_device_kind(dev_type);
            }
        }

        if let Ok(Some(fi)) = self.feature_index(batch, slot, F_DEVICE_INFO, ACTIVE_REQ_TIMEOUT)
            && let Ok(info) = self.request(batch, slot, fi, 0x00, &[], ACTIVE_REQ_TIMEOUT)
            && let Some(uid_slice) = info.get(1..5)
            && uid_slice.iter().any(|&b| b != 0)
            && let Ok(uid) = <[u8; 4]>::try_from(uid_slice)
        {
            unit_id = Some(uid);
        }

        (name, kind, unit_id)
    }
}

fn assemble_device_name(raw: &[u8], expected_len: usize) -> Option<String> {
    if expected_len == 0 || raw.len() != expected_len {
        return None;
    }
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let decoded = String::from_utf8_lossy(&raw[..end]);
    let cleaned = decoded.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SlotReading {
    name: Option<String>,
    kind: Option<Kind>,
    battery: Option<u8>,
    charging: Option<bool>,
    approximate: bool,
}

#[derive(Clone, Debug, Default)]
struct SlotCache {
    unit_id: Option<[u8; 4]>,
    name: Option<String>,
    kind: Option<Kind>,
    battery_feat: Option<(u16, u8, bool)>,
    hidpp10: bool,
    last_discharge_pct: Option<u8>,
    empty_checked_at: Option<Instant>,
    asleep: bool,
    next_probe_at: Option<Instant>,
    last_reading: Option<(SlotReading, Instant)>,
}

impl SlotCache {
    fn clear_device(&mut self) {
        self.unit_id = None;
        self.name = None;
        self.kind = None;
        self.battery_feat = None;
        self.hidpp10 = false;
        self.last_discharge_pct = None;
        self.asleep = false;
        self.next_probe_at = None;
        self.last_reading = None;
    }
}

#[derive(Default)]
struct HidppReceiverState {
    // Index 0 corresponds to direct slot 0xFF; indices 1..=6 correspond to receiver slots 1..=6.
    slots: [SlotCache; 7],
    swid_cursor: usize,
}

fn slot_cache_index(slot: u8) -> usize {
    match slot {
        1..=6 => usize::from(slot),
        _ => 0,
    }
}

fn resolve_slot_name_and_kind(
    pid: u16,
    discovered_name: Option<&str>,
    discovered_kind: Option<Kind>,
) -> (Option<String>, Option<Kind>) {
    if let Some((m_name, m_kind)) = hidpp10_model_identity(pid) {
        return (Some(m_name.to_owned()), Some(m_kind));
    }
    if let Some(h_name) = headset_model_name(pid) {
        let name = discovered_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(h_name)
            .to_owned();
        return (Some(name), Some(Kind::Headphones));
    }
    let name = discovered_name
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let kind = discovered_kind.or_else(|| {
        name.as_deref().and_then(|n| {
            catalog::named_device_kind(n).or_else(|| match Kind::classify(Source::Usb, n, "") {
                Kind::Wireless | Kind::Bluetooth | Kind::Phone => None,
                other => Some(other),
            })
        })
    });
    (name, kind)
}

fn fallback_multi_slot_name(kind: Option<Kind>) -> &'static str {
    match kind {
        Some(Kind::Mouse) => "罗技无线鼠标",
        Some(Kind::Keyboard) => "罗技无线键盘",
        Some(Kind::Headphones) => "罗技无线耳机",
        Some(Kind::Gamepad) => "罗技无线手柄",
        _ => "罗技无线设备",
    }
}

fn finalize_slot_readings(collected: Vec<(u8, SlotReading)>) -> Option<Vec<UsbReading>> {
    if collected.is_empty() {
        return None;
    }
    let multi = collected.len() > 1;
    let mut out = Vec::with_capacity(collected.len());
    for (slot, sr) in collected {
        let sub_key = if multi {
            format!("slot{slot}")
        } else {
            String::new()
        };
        let name = if multi {
            Some(
                sr.name
                    .unwrap_or_else(|| fallback_multi_slot_name(sr.kind).to_owned()),
            )
        } else {
            sr.name
        };
        out.push(UsbReading {
            sub_key,
            name,
            kind: sr.kind,
            battery: sr.battery,
            charging: sr.charging,
            approximate: sr.approximate,
            parts: None,
        });
    }
    Some(out)
}

fn poll_hidpp_slot(
    ch: &mut HidppChannel,
    cache: &mut SlotCache,
    pid: u16,
    slot: u8,
    batch: &Batch,
) -> Option<SlotReading> {
    let now = Instant::now();

    // Long-only HID++ 1.0 headset register path (Logitech G535 046D:0AC4).
    if pid == 0x0AC4
        && !ch.has_ff00_short
        && let Some(parsed) = ch.read_headset_register(batch, slot, ACTIVE_REQ_TIMEOUT)
    {
        let (name, kind) = resolve_slot_name_and_kind(pid, None, Some(Kind::Headphones));
        let reading = SlotReading {
            name,
            kind,
            battery: parsed.battery,
            charging: parsed.charging,
            approximate: parsed.approximate,
        };
        cache.asleep = false;
        cache.next_probe_at = None;
        cache.last_reading = Some((reading.clone(), now));
        return Some(reading);
    }

    // Skip recently confirmed empty slots for 15s to keep multi-slot scans instantaneous.
    if let Some(checked) = cache.empty_checked_at
        && now.saturating_duration_since(checked) < EMPTY_SLOT_RECHECK
    {
        return None;
    }

    // Respect backoff on sleeping/off slots.
    if let Some(next_at) = cache.next_probe_at
        && now < next_at
    {
        return None;
    }

    // Fast path for known HID++ 1.0 devices.
    if cache.hidpp10 {
        if let Some(parsed) = read_hidpp10_registers(ch, batch, slot) {
            let (name, kind) = resolve_slot_name_and_kind(pid, cache.name.as_deref(), cache.kind);
            let reading = SlotReading {
                name,
                kind,
                battery: parsed.battery,
                charging: parsed.charging,
                approximate: parsed.approximate,
            };
            cache.asleep = false;
            cache.next_probe_at = None;
            cache.last_reading = Some((reading.clone(), now));
            return Some(reading);
        }
        cache.hidpp10 = false;
    }

    // Fast 2-packet path when we already discovered this slot's HID++ 2.0 battery feature:
    // Verify via Root (index 0, fn 0) that the same feature still lives at `cached_fi`
    // (100% read-only even if a different device was hot-paired into this slot!).
    if let Some((feat_id, cached_fi, has_soc)) = cache.battery_feat {
        let ping_timeout = if cache.asleep {
            ASLEEP_PING_TIMEOUT
        } else {
            ACTIVE_REQ_TIMEOUT
        };
        match ch.feature_index(batch, slot, feat_id, ping_timeout) {
            Ok(Some(fi)) if fi == cached_fi => {
                cache.asleep = false;
                cache.empty_checked_at = None;
                cache.next_probe_at = None;

                if cache.name.is_none() && cache.unit_id.is_none() {
                    let (n, k, uid) = ch.read_identity(batch, slot);
                    if n.is_some() || uid.is_some() {
                        cache.name = n;
                        cache.kind = k;
                        cache.unit_id = uid;
                    }
                }

                let func = u8::from(feat_id == F_UNIFIED_BATTERY);
                if let Ok(params) = ch.request(batch, slot, fi, func, &[], ACTIVE_REQ_TIMEOUT)
                    && let Some(parsed) = parse_hidpp_feature_battery(
                        feat_id,
                        &params,
                        has_soc,
                        &mut cache.last_discharge_pct,
                    )
                {
                    let (name, kind) =
                        resolve_slot_name_and_kind(pid, cache.name.as_deref(), cache.kind);
                    let reading = SlotReading {
                        name,
                        kind,
                        battery: parsed.battery,
                        charging: parsed.charging,
                        approximate: parsed.approximate,
                    };
                    cache.last_reading = Some((reading.clone(), Instant::now()));
                    return Some(reading);
                }
                // For 0x1F20 (ADCMeasurement), an error or flags bit 0 == 0 simply means headset is off.
                if feat_id == F_ADC_MEASUREMENT {
                    return None;
                }
            }
            Ok(_) => {
                // Feature table changed (different device paired to this slot): rediscover below.
                cache.clear_device();
            }
            Err(HidppReqError::Device(ERR_EMPTY_SLOT)) => {
                cache.clear_device();
                cache.empty_checked_at = Some(Instant::now());
                return None;
            }
            Err(HidppReqError::Device(ERR_OLD_PROTOCOL)) => {
                cache.clear_device();
                cache.hidpp10 = true;
                if let Some(parsed) = read_hidpp10_registers(ch, batch, slot) {
                    let (name, kind) = resolve_slot_name_and_kind(pid, None, None);
                    let reading = SlotReading {
                        name,
                        kind,
                        battery: parsed.battery,
                        charging: parsed.charging,
                        approximate: parsed.approximate,
                    };
                    cache.last_reading = Some((reading.clone(), Instant::now()));
                    return Some(reading);
                }
                return None;
            }
            Err(
                HidppReqError::Device(ERR_UNREACHABLE | ERR_CONNECT_FAIL) | HidppReqError::Timeout,
            ) => {
                cache.asleep = true;
                cache.next_probe_at = Some(Instant::now() + ASLEEP_PROBE_BACKOFF);
                return None;
            }
            Err(HidppReqError::Device(_)) => {
                cache.clear_device();
                cache.next_probe_at = Some(Instant::now() + ASLEEP_PROBE_BACKOFF);
                return None;
            }
        }
    }

    // Full discovery path for an uncached slot.
    let ping_timeout = if cache.asleep {
        ASLEEP_PING_TIMEOUT
    } else {
        INITIAL_PING_TIMEOUT
    };
    match ch.request(
        batch,
        slot,
        ROOT_FEATURE_IDX,
        0x01,
        &[0x00, 0x00, 0xAA],
        ping_timeout,
    ) {
        Ok(reply) if reply.len() >= 3 => {
            cache.asleep = false;
            cache.empty_checked_at = None;
            cache.next_probe_at = None;
        }
        Ok(_) => {
            cache.asleep = true;
            cache.next_probe_at = Some(Instant::now() + ASLEEP_PROBE_BACKOFF);
            return None;
        }
        Err(HidppReqError::Device(ERR_EMPTY_SLOT)) => {
            cache.clear_device();
            cache.empty_checked_at = Some(Instant::now());
            return None;
        }
        Err(HidppReqError::Device(ERR_OLD_PROTOCOL)) => {
            cache.clear_device();
            cache.hidpp10 = true;
            if let Some(parsed) = read_hidpp10_registers(ch, batch, slot) {
                let (name, kind) = resolve_slot_name_and_kind(pid, None, None);
                let reading = SlotReading {
                    name,
                    kind,
                    battery: parsed.battery,
                    charging: parsed.charging,
                    approximate: parsed.approximate,
                };
                cache.last_reading = Some((reading.clone(), Instant::now()));
                return Some(reading);
            }
            return None;
        }
        Err(HidppReqError::Device(_) | HidppReqError::Timeout) => {
            cache.asleep = true;
            cache.next_probe_at = Some(Instant::now() + ASLEEP_PROBE_BACKOFF);
            return None;
        }
    }

    if cache.name.is_none() && cache.unit_id.is_none() {
        let (n, k, uid) = ch.read_identity(batch, slot);
        if n.is_some() || uid.is_some() {
            cache.name = n;
            cache.kind = k;
            cache.unit_id = uid;
        }
    }

    for feat_id in BATTERY_FEATURES {
        let Ok(Some(fi)) = ch.feature_index(batch, slot, feat_id, ACTIVE_REQ_TIMEOUT) else {
            continue;
        };
        let has_soc = if feat_id == F_UNIFIED_BATTERY {
            ch.request(batch, slot, fi, 0x00, &[], ACTIVE_REQ_TIMEOUT)
                .ok()
                .and_then(|caps| caps.get(1).copied())
                .is_some_and(|flags| (flags & 0x02) != 0)
        } else {
            false
        };

        if feat_id == F_ADC_MEASUREMENT {
            cache.battery_feat = Some((feat_id, fi, false));
        }

        let func = u8::from(feat_id == F_UNIFIED_BATTERY);
        let Ok(params) = ch.request(batch, slot, fi, func, &[], ACTIVE_REQ_TIMEOUT) else {
            continue;
        };
        if let Some(parsed) =
            parse_hidpp_feature_battery(feat_id, &params, has_soc, &mut cache.last_discharge_pct)
        {
            cache.battery_feat = Some((feat_id, fi, has_soc));
            let (name, kind) = resolve_slot_name_and_kind(pid, cache.name.as_deref(), cache.kind);
            let reading = SlotReading {
                name,
                kind,
                battery: parsed.battery,
                charging: parsed.charging,
                approximate: parsed.approximate,
            };
            cache.last_reading = Some((reading.clone(), Instant::now()));
            return Some(reading);
        }
    }

    // Fallback to HID++ 1.0 registers if no 2.0 battery feature answered.
    if let Some(parsed) = read_hidpp10_registers(ch, batch, slot) {
        let (name, kind) = resolve_slot_name_and_kind(pid, cache.name.as_deref(), cache.kind);
        let reading = SlotReading {
            name,
            kind,
            battery: parsed.battery,
            charging: parsed.charging,
            approximate: parsed.approximate,
        };
        cache.last_reading = Some((reading.clone(), Instant::now()));
        return Some(reading);
    }

    None
}

fn read_hidpp10_registers(ch: &mut HidppChannel, batch: &Batch, slot: u8) -> Option<ParsedBattery> {
    if !ch.has_ff00_short {
        return None;
    }
    for reg in [REG_BATTERY_CHARGE, REG_BATTERY_STATUS] {
        if let Some(params) = ch.read_register(batch, slot, reg, ACTIVE_REQ_TIMEOUT)
            && let Some(parsed) = parse_hidpp10_register_battery(reg, &params)
        {
            return Some(parsed);
        }
    }
    None
}

fn query_hidpp(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let cols = select_hidpp_collections(receiver)?;
    let state_key = format!("{}#hidpp", receiver.instance);
    let state = activity.state_mut::<HidppReceiverState>(&state_key);
    let mut channel = HidppChannel::open(&cols, state.swid_cursor)?;

    let fixed_slot = hidpp20_slot(receiver.pid);
    let is_multi_receiver = fixed_slot.is_none()
        && (is_multi_slot_receiver_pid(receiver.pid)
            || receiver.product_lower().contains("receiver"));
    let is_headset = headset_model_name(receiver.pid).is_some();

    let mut live_slots = [false; 7];
    let mut collected: Vec<(u8, SlotReading)> = Vec::new();

    if is_multi_receiver {
        for slot in 1u8..=6u8 {
            if batch.remaining().is_none() {
                break;
            }
            let idx = slot_cache_index(slot);
            if let Some(reading) = poll_hidpp_slot(
                &mut channel,
                &mut state.slots[idx],
                receiver.pid,
                slot,
                batch,
            ) {
                live_slots[idx] = true;
                collected.push((slot, reading));
            }
        }
        // When at least one paired device on a multi-slot receiver is awake, preserve any
        // peer slot that went to sleep within MULTI_SLOT_SLEEP_KEEP so slot IDs never flicker.
        if !collected.is_empty() {
            let now = Instant::now();
            for slot in 1u8..=6u8 {
                let idx = slot_cache_index(slot);
                if live_slots[idx] {
                    continue;
                }
                if let Some((cached_reading, seen_at)) = &state.slots[idx].last_reading
                    && now.saturating_duration_since(*seen_at) < MULTI_SLOT_SLEEP_KEEP
                {
                    collected.push((slot, cached_reading.clone()));
                }
            }
            collected.sort_by_key(|&(slot, _)| slot);
        }
    } else {
        // Direct USB-cabled peripherals and wireless headsets answer on slot 0xFF;
        // unlisted single-device 2.4G receivers without "receiver" in product string answer on 0x01.
        let candidates: &[u8] = match fixed_slot {
            Some(ref slot) => std::slice::from_ref(slot),
            None if is_headset => &[0xFF],
            None => &[0xFF, 0x01],
        };
        for &slot in candidates {
            if batch.remaining().is_none() {
                break;
            }
            let idx = slot_cache_index(slot);
            if let Some(reading) = poll_hidpp_slot(
                &mut channel,
                &mut state.slots[idx],
                receiver.pid,
                slot,
                batch,
            ) {
                collected.push((slot, reading));
                break;
            }
        }
    }

    state.swid_cursor = channel.swid_idx;
    finalize_slot_readings(collected)
}

// ============================================================================
// 2. Logitech Centurion Bridge Protocol (G PRO X 2 / G522 / PRO X 3)
// ============================================================================

const CENTURION_NAME: &str = "Logitech G PRO X 2 LIGHTSPEED";
const CENTURION_USAGE_PAGE: u16 = 0xFFA0;
const CENTURION_USAGE: u16 = 0x0001;
const CENTURION_REPORT_ID: u8 = 0x51;
const CENTURION_51: &[u8] = &[CENTURION_REPORT_ID];
const CENTURION_50: &[u8] = &[0x50, 0x23];
const CENTURION_FRAME_LEN: usize = 64;
const CENTURION_SWID: u8 = 0x01;
const CENTURION_BRIDGE_SEND: u8 = 0x10;
const CENTURION_FEAT_ROOT: u8 = 0x00;
const CENTURION_FEAT_SET: u16 = 0x0001;
const CENTURION_FEAT_BRIDGE: u16 = 0x0003;
const CENTURION_FEAT_BATTERY: u16 = 0x0104;
const CENTURION_WINDOW: Duration = Duration::from_millis(1500);
const CENTURION_READ_STEP: Duration = Duration::from_millis(100);
const CENTURION_LEGACY_REQ: [u8; 10] = [0x51, 0x08, 0x00, 0x03, 0x1A, 0x00, 0x03, 0x00, 0x04, 0x0A];
const CENTURION_LEGACY_READS: usize = 4;

#[derive(Default)]
struct CenturionState {
    path: String,
    // (bridge_feature_index, Option<headset_battery_feature_index>)
    discovered: Option<(u8, Option<u8>)>,
}

enum CenturionError {
    Offline,
    Rejected,
    Timeout,
}

fn centurion_frame(prefix: &[u8], payload: &[u8]) -> [u8; CENTURION_FRAME_LEN] {
    let mut out = [0u8; CENTURION_FRAME_LEN];
    let start = prefix.len() + 2;
    out[..prefix.len()].copy_from_slice(prefix);
    out[prefix.len()] = (payload.len() + 1) as u8;
    out[start..start + payload.len()].copy_from_slice(payload);
    out
}

fn centurion_direct_frame(
    prefix: &[u8],
    feature_idx: u8,
    function: u8,
    params: &[u8],
) -> [u8; CENTURION_FRAME_LEN] {
    let mut payload = Vec::with_capacity(2 + params.len());
    payload.push(feature_idx);
    payload.push((function & 0xF0) | CENTURION_SWID);
    payload.extend_from_slice(params);
    centurion_frame(prefix, &payload)
}

fn centurion_bridge_frame(
    prefix: &[u8],
    bridge_idx: u8,
    sub_idx: u8,
    function: u8,
    params: &[u8],
) -> [u8; CENTURION_FRAME_LEN] {
    let sub_len = 3 + params.len();
    let mut payload = Vec::with_capacity(4 + sub_len);
    payload.push(bridge_idx);
    payload.push(CENTURION_BRIDGE_SEND | CENTURION_SWID);
    payload.push(((sub_len >> 8) & 0x0F) as u8);
    payload.push((sub_len & 0xFF) as u8);
    payload.push(0x00);
    payload.push(sub_idx);
    payload.push((function & 0xF0) | CENTURION_SWID);
    payload.extend_from_slice(params);
    centurion_frame(prefix, &payload)
}

fn centurion_payload<'a>(raw: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    if prefix == CENTURION_50 && raw.len() != CENTURION_FRAME_LEN {
        return None;
    }
    let frame = raw.strip_prefix(prefix)?;
    let n = usize::from(*frame.first()?);
    // 长度包含一字节 flags，不包含长度字段本身。
    frame.get(2..=n).filter(|p| !p.is_empty())
}

fn parse_centurion_battery(data: &[u8], state_3_charges: bool) -> Option<(u8, Option<bool>)> {
    let &level = data.first()?;
    if !(1..=100).contains(&level) {
        return None;
    }
    let charging = data.get(2).and_then(|&st| match st {
        0 => Some(false),
        1 | 2 => Some(true),
        3 if state_3_charges => Some(true),
        _ => None,
    });
    Some((level, charging))
}

fn parse_centurion_legacy(raw: &[u8]) -> Option<(u8, Option<bool>)> {
    if raw.len() >= 13
        && raw[0] == CENTURION_REPORT_ID
        && raw[1] == 0x0B
        && raw[8] == 0x04
        && (1..=100).contains(&raw[10])
    {
        Some((raw[10], Some(raw[12] == 0x02)))
    } else {
        None
    }
}

fn centurion_direct(
    handle: &mut HidHandle,
    batch: &Batch,
    prefix: &[u8],
    feature_idx: u8,
    function: u8,
    params: &[u8],
) -> Result<Vec<u8>, CenturionError> {
    let fn_sw = (function & 0xF0) | CENTURION_SWID;
    let req = centurion_direct_frame(prefix, feature_idx, function, params);
    if !handle.write(batch, &req, WRITE_TIMEOUT) {
        return Err(CenturionError::Timeout);
    }
    let deadline = Instant::now() + CENTURION_WINDOW;
    loop {
        batch.remaining().ok_or(CenturionError::Timeout)?;
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err(CenturionError::Timeout);
        };
        if rem.is_zero() {
            return Err(CenturionError::Timeout);
        }
        let Some(raw) =
            handle.read_hidapi(batch, CENTURION_FRAME_LEN, rem.min(CENTURION_READ_STEP))
        else {
            continue;
        };
        let Some(p) = centurion_payload(&raw, prefix) else {
            continue;
        };
        if p.len() < 2 {
            continue;
        }
        if p[0] == 0xFF && p.len() >= 3 && p[1] == feature_idx && p[2] == fn_sw {
            return Err(CenturionError::Rejected);
        }
        if p[0] == feature_idx && p[1] == fn_sw {
            return Ok(p[2..].to_vec());
        }
    }
}

fn bridge_response(
    p: &[u8],
    bridge: u8,
    sub: u8,
    fn_sw: u8,
    is_50: bool,
) -> Result<Option<&[u8]>, CenturionError> {
    // 50 23 的断链通知可能插在发送确认与耳机应答之间，必须丢弃本轮的后续缓存。
    if is_50 && p.starts_with(&[bridge, 0, 0, 0]) {
        return Err(CenturionError::Offline);
    }
    if p.len() < 7 || !p.starts_with(&[bridge, CENTURION_BRIDGE_SEND]) || p[4] != 0 {
        return Ok(None);
    }
    if is_50 && usize::from(u16::from_be_bytes([p[2] & 0x0F, p[3]])) != p.len() - 4 {
        return Ok(None);
    }
    if p[5] == 0xFF && p[6] == sub {
        return Err(CenturionError::Rejected);
    }
    Ok(p[5..].strip_prefix(&[sub, fn_sw]))
}

fn centurion_bridge(
    handle: &mut HidHandle,
    batch: &Batch,
    prefix: &[u8],
    bridge_idx: u8,
    sub_idx: u8,
    function: u8,
    params: &[u8],
) -> Result<Vec<u8>, CenturionError> {
    let fn_sw = (function & 0xF0) | CENTURION_SWID;
    let req = centurion_bridge_frame(prefix, bridge_idx, sub_idx, function, params);
    if !handle.write(batch, &req, WRITE_TIMEOUT) {
        return Err(CenturionError::Timeout);
    }
    let mut acked = false;
    let deadline = Instant::now() + CENTURION_WINDOW;
    loop {
        batch.remaining().ok_or(CenturionError::Timeout)?;
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if rem.is_zero() {
            break;
        }
        let Some(raw) =
            handle.read_hidapi(batch, CENTURION_FRAME_LEN, rem.min(CENTURION_READ_STEP))
        else {
            continue;
        };
        let Some(p) = centurion_payload(&raw, prefix) else {
            continue;
        };
        if p.starts_with(&[bridge_idx, CENTURION_BRIDGE_SEND | CENTURION_SWID]) {
            acked = true;
            continue;
        }
        if let Some(data) = bridge_response(p, bridge_idx, sub_idx, fn_sw, prefix == CENTURION_50)?
        {
            return Ok(data.to_vec());
        }
    }
    if acked {
        Err(CenturionError::Offline)
    } else {
        Err(CenturionError::Timeout)
    }
}

fn feature_number(data: &[u8]) -> Result<u8, CenturionError> {
    data.first()
        .copied()
        .filter(|n| (1..=0xFE).contains(n))
        .ok_or(CenturionError::Rejected)
}

fn centurion_discover(
    handle: &mut HidHandle,
    batch: &Batch,
    prefix: &[u8],
) -> Result<(u8, Option<u8>), CenturionError> {
    // 50 23 设备直接按 ID 向 Root 查询两层索引，禁止套用 51 的固定旧版命令。
    if prefix == CENTURION_50 {
        let bridge = feature_number(&centurion_direct(
            handle,
            batch,
            prefix,
            CENTURION_FEAT_ROOT,
            0,
            &CENTURION_FEAT_BRIDGE.to_be_bytes(),
        )?)?;
        let battery = feature_number(&centurion_bridge(
            handle,
            batch,
            prefix,
            bridge,
            CENTURION_FEAT_ROOT,
            0,
            &CENTURION_FEAT_BATTERY.to_be_bytes(),
        )?)?;
        return Ok((bridge, Some(battery)));
    }
    let fs_id = [
        (CENTURION_FEAT_SET >> 8) as u8,
        (CENTURION_FEAT_SET & 0xFF) as u8,
    ];
    let fs = centurion_direct(handle, batch, prefix, CENTURION_FEAT_ROOT, 0x00, &fs_id)?;
    let fs_idx = *fs
        .first()
        .filter(|&&idx| idx != 0)
        .ok_or(CenturionError::Rejected)?;

    let count_reply = centurion_direct(handle, batch, prefix, fs_idx, 0x00, &[])?;
    let count = (*count_reply.first().ok_or(CenturionError::Rejected)?).min(64);
    let mut bridge_idx = None;
    for n in 0..count {
        let d = centurion_direct(handle, batch, prefix, fs_idx, 0x10, &[n])?;
        if d.len() >= 3 && u16::from_be_bytes([d[1], d[2]]) == CENTURION_FEAT_BRIDGE {
            bridge_idx = Some(n);
            break;
        }
    }
    let bridge_idx = bridge_idx.ok_or(CenturionError::Rejected)?;

    let sfs = centurion_bridge(
        handle,
        batch,
        prefix,
        bridge_idx,
        CENTURION_FEAT_ROOT,
        0x00,
        &fs_id,
    )?;
    let sfs_idx = *sfs
        .first()
        .filter(|&&idx| idx != 0)
        .ok_or(CenturionError::Rejected)?;
    let sub_count_reply = centurion_bridge(handle, batch, prefix, bridge_idx, sfs_idx, 0x00, &[])?;
    let sub_count = (*sub_count_reply.first().ok_or(CenturionError::Rejected)?).min(64);

    let mut battery_idx = None;
    for n in 0..sub_count {
        let d = centurion_bridge(handle, batch, prefix, bridge_idx, sfs_idx, 0x10, &[n])?;
        if d.len() >= 3 && u16::from_be_bytes([d[1], d[2]]) == CENTURION_FEAT_BATTERY {
            battery_idx = Some(n);
            break;
        }
    }
    Ok((bridge_idx, battery_idx))
}

fn centurion_read_legacy(handle: &mut HidHandle, batch: &Batch) -> Option<(u8, Option<bool>)> {
    let mut req = [0u8; CENTURION_FRAME_LEN];
    req[..CENTURION_LEGACY_REQ.len()].copy_from_slice(&CENTURION_LEGACY_REQ);
    if !handle.write(batch, &req, WRITE_TIMEOUT) {
        return None;
    }
    let deadline = Instant::now() + CENTURION_WINDOW;
    let mut seen = 0usize;
    while seen < CENTURION_LEGACY_READS {
        batch.remaining()?;
        let rem = deadline.checked_duration_since(Instant::now())?;
        if rem.is_zero() {
            break;
        }
        let Some(raw) =
            handle.read_hidapi(batch, CENTURION_FRAME_LEN, rem.min(CENTURION_READ_STEP))
        else {
            continue;
        };
        if raw.first() != Some(&CENTURION_REPORT_ID) {
            continue;
        }
        seen += 1;
        // Power report with byte 6 == 0x00 indicates the headset is switched off.
        if raw.len() >= 7 && raw[1] == 0x05 && raw[6] == 0x00 {
            return None;
        }
        if let Some(parsed) = parse_centurion_legacy(&raw) {
            return Some(parsed);
        }
    }
    None
}

fn query_centurion(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let (prefix, name) = match receiver.pid {
        PID_G522 => (CENTURION_50, "Logitech G522 LIGHTSPEED"),
        PID_PRO_X3 => (CENTURION_50, "Logitech G PRO X 3 LIGHTSPEED"),
        _ => (CENTURION_51, CENTURION_NAME),
    };
    let col = unique_collection(receiver, CENTURION_USAGE_PAGE, CENTURION_USAGE)?;
    if (receiver.pid == PID_PRO_X3 && col.interface != Some(3))
        || (col.input_len, col.output_len) != (CENTURION_FRAME_LEN, CENTURION_FRAME_LEN)
        || !col.supports_pair(prefix[0], prefix[0])
        || prefix == CENTURION_50
            && (col.unique_input_id() != Some(0x50) || col.unique_output_id() != Some(0x50))
    {
        return None;
    }

    let state_key = format!("{}#centurion", receiver.instance);
    let state = activity.state_mut::<CenturionState>(&state_key);
    if state.path != col.path {
        state.path.clone_from(&col.path);
        state.discovered = None;
    }

    let mut handle = col.open_read_write()?;
    let _ = handle.flush_queue();

    let (bridge_idx, battery_idx) = match state.discovered {
        Some(known) => known,
        None => match centurion_discover(&mut handle, batch, prefix) {
            Ok(found) => {
                state.discovered = Some(found);
                found
            }
            Err(_) => return None,
        },
    };

    let result = if let Some(bat_idx) = battery_idx {
        match centurion_bridge(&mut handle, batch, prefix, bridge_idx, bat_idx, 0x00, &[]) {
            Ok(data) => parse_centurion_battery(&data, receiver.pid != PID_PRO_X3),
            Err(CenturionError::Offline) => None,
            Err(CenturionError::Rejected | CenturionError::Timeout) => {
                state.discovered = None;
                None
            }
        }
    } else if prefix == CENTURION_51 {
        centurion_read_legacy(&mut handle, batch)
    } else {
        None
    };

    let (level, charging) = result?;
    Some(vec![UsbReading::named(
        name,
        Kind::Headphones,
        level,
        charging,
    )])
}

// G735 / A30 在 F2 的 16 字节包头之后封装 HID++，无设备槽位字节。
const F2_HEADER: [u8; 16] = [
    0xF2, 1, 5, 0x1E, 0xFA, 0x82, 0x40, 0xCE, 0, 0, 0, 0x20, 0, 0, 0, 0,
];
const F2_SWID: u8 = 0x0B;

fn f2_request(index: u8) -> [u8; 20] {
    let mut req = [0; 20];
    req[..16].copy_from_slice(&F2_HEADER);
    req[16] = index;
    req[17] = F2_SWID;
    if index == 0 {
        req[18..].copy_from_slice(&CENTURION_FEAT_BATTERY.to_be_bytes());
    }
    req
}

fn f2_reply(raw: &[u8], index: u8) -> Option<HidppReply<'_>> {
    if !(24..=512).contains(&raw.len()) || !raw.starts_with(&[0xF2, 0]) {
        return None;
    }
    match &raw[16..] {
        [idx, F2_SWID, data @ ..] if *idx == index => Some(HidppReply::Payload(data)),
        [0xFF, idx, F2_SWID, code, ..] if *idx == index => Some(HidppReply::Error(*code)),
        _ => None,
    }
}

fn query_f2(receiver: &UsbReceiver, batch: &Batch, name: &str) -> Option<Vec<UsbReading>> {
    let col = unique_collection(receiver, 0xFF03, 1)?;
    if !(24..=512).contains(&col.input_len)
        || col.input_len != col.output_len
        || col.unique_input_id() != Some(0xF2)
        || col.unique_output_id() != Some(0xF2)
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let mut ask = |index| {
        handle.drain_inputs(batch, 16);
        if !handle.write(batch, &f2_request(index), WRITE_TIMEOUT) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        for _ in 0..64 {
            let raw = handle.read_raw(batch, deadline.checked_duration_since(Instant::now())?)?;
            if raw.len() == col.input_len
                && let Some(reply) = f2_reply(&raw, index)
            {
                return match reply {
                    HidppReply::Payload(data) => Some(data.to_vec()),
                    HidppReply::Error(_) => None,
                };
            }
        }
        None
    };
    let index = feature_number(&ask(0)?).ok()?;
    let (level, charging) = parse_centurion_battery(&ask(index)?, false)?;
    Some(vec![UsbReading::named(
        name,
        Kind::Headphones,
        level,
        charging,
    )])
}

// ============================================================================
// 3. Logitech G435 LIGHTSPEED Realtek PA Bridge (046D:0ACB)
// ============================================================================

const G435_NAME: &str = "Logitech G435 LIGHTSPEED";
const G435_VENDOR_PAGE: u16 = 0xFFC0;
const G435_REPORT_ID: u8 = 0x06;
const G435_FEATURE_LEN: usize = 64;
const G435_POLL_FLOOR: Duration = Duration::from_secs(900); // 15 minutes (bootloader mutes audio ~0.8s)
const G435_MIN_BATCH_BUDGET: Duration = Duration::from_millis(2000);
const G435_CLEANUP_RESERVE: Duration = Duration::from_millis(400);
const G435_SETTLE_DELAY: Duration = Duration::from_millis(250);
const G435_MODE_DELAY: Duration = Duration::from_millis(120);
const G435_READ_WINDOW: Duration = Duration::from_millis(850);
const G435_READ_PAUSE: Duration = Duration::from_millis(50);
const G435_LOW_MV: u16 = 3000;
const G435_HIGH_MV: u16 = 4300;

const G435_CURVE: &[(u16, u8)] = &[
    (4200, 100),
    (4100, 90),
    (4000, 80),
    (3900, 65),
    (3800, 50),
    (3750, 40),
    (3700, 30),
    (3650, 20),
    (3600, 10),
    (3500, 5),
    (3300, 0),
];

const fn g435_frame<const N: usize>(prefix: [u8; N]) -> [u8; G435_FEATURE_LEN] {
    let mut out = [0u8; G435_FEATURE_LEN];
    let mut i = 0;
    while i < N {
        out[i] = prefix[i];
        i += 1;
    }
    out
}

const G435_ENTER: [u8; G435_FEATURE_LEN] = g435_frame([G435_REPORT_ID, 0x01, 0x03]);
const G435_EXIT: [u8; G435_FEATURE_LEN] = g435_frame([G435_REPORT_ID, 0x08, 0x03]);
const G435_REMOTE_ON: [u8; G435_FEATURE_LEN] = g435_frame([
    G435_REPORT_ID,
    0x04,
    0x03,
    0x00,
    0x07,
    0x50,
    0x41,
    0x0E,
    0x00,
    0x02,
    0xE1,
    0x01,
]);
const G435_REMOTE_OFF: [u8; G435_FEATURE_LEN] = g435_frame([
    G435_REPORT_ID,
    0x04,
    0x03,
    0x00,
    0x07,
    0x50,
    0x41,
    0x0E,
    0x00,
    0x02,
    0xE1,
    0x00,
]);
const G435_BATTERY: [u8; G435_FEATURE_LEN] = g435_frame([
    G435_REPORT_ID,
    0x04,
    0x03,
    0x00,
    0x07,
    0x50,
    0x41,
    0x06,
    0x00,
    0x01,
    0x00,
    0x31,
]);

#[derive(Default)]
struct G435State {
    path: String,
    last_completed: Option<Instant>,
    cached: Option<UsbReading>,
}

fn g435_volts_to_percent(mv: u16) -> u8 {
    interpolate_curve(mv, G435_CURVE)
}

fn parse_g435_mv(frame: &[u8]) -> Option<u16> {
    let idx = frame.windows(3).position(|w| w == [0x06, 0x80, 0x00])?;
    let lo = *frame.get(idx + 3)?;
    let hi = *frame.get(idx + 4)?;
    let mv = u16::from_le_bytes([lo, hi]);
    (G435_LOW_MV..=G435_HIGH_MV).contains(&mv).then_some(mv)
}

fn g435_cleanup(handle: &mut HidHandle, batch: &Batch, remote_enabled: bool) {
    let fallback;
    let active_batch = if batch
        .remaining()
        .is_some_and(|r| r >= Duration::from_millis(120))
    {
        batch
    } else if let Ok(stop) = Event::new() {
        fallback = Batch {
            stop,
            deadline: Instant::now() + Duration::from_millis(180),
        };
        &fallback
    } else {
        batch
    };
    let timeout = Duration::from_millis(80);
    if remote_enabled {
        let _ = handle.set_feature(active_batch, &G435_REMOTE_OFF, timeout);
    }
    if !handle.set_feature(active_batch, &G435_EXIT, timeout) {
        let _ = handle.set_feature(active_batch, &G435_EXIT, timeout);
    }
}

fn query_g435_rtk(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let col = receiver.collections.iter().find(|c| {
        c.usage_page == G435_VENDOR_PAGE
            && c.feature_len == G435_FEATURE_LEN
            && c.supports_feature(G435_REPORT_ID)
    })?;

    let state_key = format!("{}#g435", receiver.instance);
    let state = activity.state_mut::<G435State>(&state_key);
    if state.path != col.path {
        *state = G435State {
            path: col.path.clone(),
            ..Default::default()
        };
    }

    if let Some(when) = state.last_completed
        && when.elapsed() < G435_POLL_FLOOR
    {
        return state.cached.clone().map(|r| vec![r]);
    }

    // Do not enter bootloader unless enough batch budget remains to guarantee clean exit.
    if batch.remaining()? < G435_MIN_BATCH_BUDGET {
        return state.cached.clone().map(|r| vec![r]);
    }

    let Some(mut handle) = col.open_read_write() else {
        return state.cached.clone().map(|r| vec![r]);
    };
    let feat_timeout = Duration::from_millis(250);
    if !handle.set_feature(batch, &G435_ENTER, feat_timeout) {
        return state.cached.clone().map(|r| vec![r]);
    }

    let mut remote_enabled = false;
    let mut measured_mv = None;
    let mut completed = false;

    if batch.sleep(G435_SETTLE_DELAY) {
        // Drain the bootloader entry acknowledgement.
        let _ = handle.get_feature(batch, G435_REPORT_ID, Duration::from_millis(150));
        if handle.set_feature(batch, &G435_REMOTE_ON, feat_timeout) {
            remote_enabled = true;
            if batch.sleep(G435_MODE_DELAY)
                && handle.set_feature(batch, &G435_BATTERY, feat_timeout)
            {
                completed = true;
                let read_deadline = Instant::now() + G435_READ_WINDOW;
                while Instant::now() < read_deadline {
                    if batch
                        .remaining()
                        .is_none_or(|rem| rem <= G435_CLEANUP_RESERVE)
                    {
                        break;
                    }
                    if let Some(frame) =
                        handle.get_feature(batch, G435_REPORT_ID, Duration::from_millis(150))
                        && let Some(mv) = parse_g435_mv(&frame)
                    {
                        measured_mv = Some(mv);
                        break;
                    }
                    if !batch.sleep(G435_READ_PAUSE) {
                        break;
                    }
                }
            }
        }
    }

    g435_cleanup(&mut handle, batch, remote_enabled);

    if completed {
        state.last_completed = Some(Instant::now());
        state.cached = measured_mv.map(|mv| {
            UsbReading::named(G435_NAME, Kind::Headphones, g435_volts_to_percent(mv), None)
                .with_approximate(true)
        });
    }

    state.cached.clone().map(|r| vec![r])
}

// ============================================================================
// 4. Logitech G325 LIGHTSPEED Vendor 0x50/0x23 Protocol (046D:0B21)
// ============================================================================

const G325_NAME: &str = "Logitech G325 LIGHTSPEED";
const G325_USAGE_PAGE: u16 = 0xFFA0;
const G325_USAGE: u16 = 0x0001;
const G325_REPORT_ID: u8 = 0x50;
const G325_PACKET_LEN: usize = 64;
const G325_READ_ATTEMPTS: usize = 4;
const G325_READ_TIMEOUT: Duration = Duration::from_millis(450);
const G325_REQ_PREFIX: [u8; 11] = [
    0x50, 0x23, 0x0B, 0x00, 0x03, 0x1A, 0x00, 0x03, 0x00, 0x07, 0x0A,
];

fn g325_make_request() -> [u8; G325_PACKET_LEN] {
    let mut frame = [0u8; G325_PACKET_LEN];
    frame[..G325_REQ_PREFIX.len()].copy_from_slice(&G325_REQ_PREFIX);
    frame
}

fn parse_g325_reply(raw: &[u8]) -> Option<(u8, Option<bool>)> {
    if raw.len() < 14
        || raw[0] != G325_REPORT_ID
        || raw[1] != 0x23
        || raw[2] != 0x0B
        || raw[5] != 0x10
    {
        return None;
    }
    let level = raw[12];
    if !(1..=100).contains(&level) {
        return None;
    }
    let charging = match raw[13] {
        0x00 => Some(false),
        0x02 => Some(true),
        _ => None,
    };
    Some((level, charging))
}

fn query_g325(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut candidates: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.usage_page, c.usage) == (G325_USAGE_PAGE, G325_USAGE)
                && c.input_len == G325_PACKET_LEN
                && c.output_len == G325_PACKET_LEN
                && c.supports_pair(G325_REPORT_ID, G325_REPORT_ID)
        })
        .collect();
    candidates.sort_by_key(|c| u8::from(c.interface != Some(3)));

    let req = g325_make_request();
    for col in candidates {
        batch.remaining()?;
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let _ = handle.flush_queue();
        if !handle.write(batch, &req, WRITE_TIMEOUT) {
            continue;
        }
        for _ in 0..G325_READ_ATTEMPTS {
            let Some(raw) = handle.read_hidapi(batch, G325_PACKET_LEN, G325_READ_TIMEOUT) else {
                break;
            };
            if let Some((level, charging)) = parse_g325_reply(&raw) {
                return Some(vec![UsbReading::named(
                    G325_NAME,
                    Kind::Headphones,
                    level,
                    charging,
                )]);
            }
        }
    }
    None
}

// ============================================================================
// 5. Astro A50 Gen 5 Base Station Protocol (046D:0B1C)
// ============================================================================

const ASTRO_A50_GEN5_NAME: &str = "Astro A50 Gen 5";
const ASTRO_USAGE_PAGE: u16 = 0xFF32;
const ASTRO_USAGE: u16 = 0x0074;
const ASTRO_REPORT_ID: u8 = 0x02;
const ASTRO_MARKER: u8 = 0x0C;
const ASTRO_FRAME_LEN: usize = 64;
const ASTRO_CMD_BATTERY: u8 = 0x06;
const ASTRO_HANDLE_BATTERY: u8 = 0x0C;
const ASTRO_POLL_ATTEMPTS: usize = 8;
const ASTRO_READ_TIMEOUT: Duration = Duration::from_millis(300);

fn astro_gen4_value(raw: &[u8]) -> Option<u8> {
    if raw.len() != ASTRO_FRAME_LEN || !raw.starts_with(&[ASTRO_REPORT_ID, 2]) {
        return None;
    }
    Some(raw[3])
}

fn read_astro_gen4(mut ask: impl FnMut([u8; 2]) -> Option<Vec<u8>>) -> Option<(u8, bool)> {
    // 四代基站离线时仍能返回旧电量，必须先确认无线链路。
    if astro_gen4_value(&ask([ASTRO_REPORT_ID, 0x54])?)? & 2 == 0 {
        return None;
    }
    let value = astro_gen4_value(&ask([ASTRO_REPORT_ID, 0x7C])?)?;
    let level = value & 0x7F;
    (1..=100)
        .contains(&level)
        .then_some((level, value & 0x80 != 0))
}

fn astro_collection(receiver: &UsbReceiver) -> Option<&Collection> {
    let col = unique_collection(receiver, ASTRO_USAGE_PAGE, ASTRO_USAGE)?;
    if (col.input_len, col.output_len) != (ASTRO_FRAME_LEN, ASTRO_FRAME_LEN)
        || col.unique_input_id() != Some(ASTRO_REPORT_ID)
        || col.unique_output_id() != Some(ASTRO_REPORT_ID)
    {
        return None;
    }
    Some(col)
}

fn query_astro_a50_gen4(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut handle = astro_collection(receiver)?.open_read_write()?;
    let (level, charging) = read_astro_gen4(|req| {
        // 两个请求的成功响应头相同，不能复用排队的旧帧。
        if !handle.flush_queue() || !handle.write(batch, &req, WRITE_TIMEOUT) {
            return None;
        }
        handle.read_raw(batch, Duration::from_secs(1))
    })?;
    Some(vec![UsbReading::named(
        "Astro A50 Gen 4",
        Kind::Headphones,
        level,
        Some(charging),
    )])
}

fn astro_make_request(cmd: u8, tx_handle: u8, payload: &[u8]) -> [u8; ASTRO_FRAME_LEN] {
    let mut frame = [0u8; ASTRO_FRAME_LEN];
    let copy_len = payload.len().min(ASTRO_FRAME_LEN - 6);
    frame[0] = ASTRO_REPORT_ID;
    frame[1] = ASTRO_MARKER;
    frame[2] = (3 + copy_len) as u8;
    frame[3] = 0x00;
    frame[4] = cmd;
    frame[5] = tx_handle;
    frame[6..6 + copy_len].copy_from_slice(&payload[..copy_len]);
    frame
}

fn parse_astro_reply(raw: &[u8]) -> Option<(u8, Option<bool>)> {
    if raw.len() != ASTRO_FRAME_LEN
        || raw[0] != ASTRO_REPORT_ID
        || raw[1] != ASTRO_MARKER
        || raw[4] != ASTRO_CMD_BATTERY
        || raw[5] != ASTRO_HANDLE_BATTERY
    {
        return None;
    }
    let level = raw[6];
    if !(1..=100).contains(&level) {
        return None;
    }
    let charging = raw.get(8).map(|&dock| dock != 0);
    Some((level, charging))
}

fn query_astro_a50_gen5(receiver: &UsbReceiver, batch: &Batch) -> Option<Vec<UsbReading>> {
    let mut handle = astro_collection(receiver)?.open_read_write()?;
    let _ = handle.flush_queue();
    let req = astro_make_request(ASTRO_CMD_BATTERY, ASTRO_HANDLE_BATTERY, &[]);
    if !handle.write(batch, &req, WRITE_TIMEOUT) {
        return None;
    }

    for _ in 0..ASTRO_POLL_ATTEMPTS {
        batch.remaining()?;
        let Some(raw) = handle.read_hidapi(batch, ASTRO_FRAME_LEN, ASTRO_READ_TIMEOUT) else {
            continue;
        };
        if raw.get(4) == Some(&ASTRO_CMD_BATTERY) {
            let (level, charging) = parse_astro_reply(&raw)?;
            return Some(vec![UsbReading::named(
                ASTRO_A50_GEN5_NAME,
                Kind::Headphones,
                level,
                charging,
            )]);
        }
    }
    None
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_logitech_and_astro() {
        assert!(supports_vid(0x046D));
        assert!(!supports_vid(0x1532));
        assert!(supports_vid(0x9886));
        assert!(!supports_vid(0x0000));
        assert_eq!(hidpp20_slot(0xC54F), Some(1));
        assert_eq!(hidpp20_slot(0xC0A9), Some(0xFF));
        assert_eq!(hidpp20_slot(0xB01C), Some(0xFF));
        assert_eq!(hidpp20_slot(0xC548), None);
    }

    #[test]
    fn hidpp_framing_matches_short_and_long_replies_and_error_packets() {
        let req = build_hidpp_long_request(0x02, 0x06, 0x01, 0x0B, &[0x10, 0x04]);
        assert_eq!(req[..6], [0x11, 0x02, 0x06, 0x1B, 0x10, 0x04]);
        assert!(req[6..].iter().all(|&b| b == 0));

        // Long 20-byte HID++ 2.0 reply.
        let mut long_reply = [0u8; 20];
        long_reply[..7].copy_from_slice(&[0x11, 0x02, 0x06, 0x1B, 87, 0x08, 0x00]);
        assert_eq!(
            decode_hidpp_reply(&long_reply, 0x02, 0x06, 0x1B),
            Some(HidppReply::Payload(&long_reply[4..]))
        );

        // Short 7-byte HID++ reply (3 payload bytes).
        let short_reply = [0x10, 0x02, 0x06, 0x1B, 87, 0x08, 0x00];
        assert_eq!(
            decode_hidpp_reply(&short_reply, 0x02, 0x06, 0x1B),
            Some(HidppReply::Payload(&short_reply[4..]))
        );

        // Truncated 6-byte non-error report must not decode as payload.
        assert_eq!(
            decode_hidpp_reply(&short_reply[..6], 0x02, 0x06, 0x1B),
            None
        );

        // Mismatched slot, feature, or software ID (e.g. concurrent G HUB traffic) is ignored.
        assert_eq!(decode_hidpp_reply(&long_reply, 0x01, 0x06, 0x1B), None);
        assert_eq!(decode_hidpp_reply(&long_reply, 0x02, 0x05, 0x1B), None);
        assert_eq!(decode_hidpp_reply(&long_reply, 0x02, 0x06, 0x1A), None);

        // Short HID++ 1.0 error reply (0x8F) & long HID++ 2.0 error reply (0xFF).
        let short_err = [0x10, 0x02, 0x8F, 0x06, 0x1B, ERR_EMPTY_SLOT, 0x00];
        assert_eq!(
            decode_hidpp_reply(&short_err, 0x02, 0x06, 0x1B),
            Some(HidppReply::Error(ERR_EMPTY_SLOT))
        );
        let mut long_err = [0u8; 20];
        long_err[..6].copy_from_slice(&[0x11, 0x02, 0xFF, 0x06, 0x1B, ERR_UNREACHABLE]);
        assert_eq!(
            decode_hidpp_reply(&long_err, 0x02, 0x06, 0x1B),
            Some(HidppReply::Error(ERR_UNREACHABLE))
        );
        // Error addressed to G HUB's swid (0x11) must not abort our 0x1B request.
        long_err[4] = 0x11;
        assert_eq!(decode_hidpp_reply(&long_err, 0x02, 0x06, 0x1B), None);
    }

    #[test]
    fn hidpp_unified_battery_1004_handles_exact_soc_and_coarse_fallback() {
        let mut discharge = None;

        // Device with SoC capability (caps[1] & 0x02 != 0): 0% is real 0%, >100% rejected.
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[0, 1, 0], true, &mut discharge),
            Some(ParsedBattery {
                battery: Some(0),
                charging: Some(false),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[84, 8, 1], true, &mut discharge),
            Some(ParsedBattery {
                battery: Some(84),
                charging: Some(true),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[100, 8, 3], true, &mut discharge),
            Some(ParsedBattery {
                battery: Some(100),
                charging: Some(false),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[84, 8, 7], true, &mut discharge),
            Some(ParsedBattery {
                battery: Some(84),
                charging: None,
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[101, 8, 0], true, &mut discharge),
            None
        );

        // Device without SoC capability (status[0] == 0): uses coarse flags, never fake 0%.
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[0, 0, 0], false, &mut discharge),
            None
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &[0, 0, 0], true, &mut discharge),
            None
        );
        for (flag, full) in [(1, false), (8, true)] {
            let sample = parse_hidpp_feature_battery(
                F_UNIFIED_BATTERY,
                &[0, flag, 3, 1],
                false,
                &mut discharge,
            )
            .unwrap();
            assert_eq!(sample.charging, Some(full));
        }
        for (flag, expected) in [(8, 90), (4, 50), (2, 20), (1, 5)] {
            assert_eq!(
                parse_hidpp_feature_battery(
                    F_UNIFIED_BATTERY,
                    &[0, flag, 4],
                    false,
                    &mut discharge
                ),
                Some(ParsedBattery {
                    battery: Some(expected),
                    charging: Some(false),
                    approximate: true,
                })
            );
        }
        for (level, state, source, charging) in [
            (100, 3, 1, true),
            (100, 3, 2, true),
            (99, 3, 1, false),
            (100, 3, 0, false),
            (65, 4, 1, false),
            (65, 2, 1, true),
        ] {
            let data = [level, 8, state, source];
            assert_eq!(
                parse_hidpp_feature_battery(F_UNIFIED_BATTERY, &data, true, &mut discharge)
                    .unwrap()
                    .charging,
                Some(charging)
            );
        }
    }

    #[test]
    fn hidpp_battery_status_1000_parses_levels_and_charging() {
        let mut discharge = None;
        assert_eq!(
            parse_hidpp_feature_battery(F_BATTERY_STATUS, &[73, 20, 0], false, &mut discharge),
            Some(ParsedBattery {
                battery: Some(73),
                charging: Some(false),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_BATTERY_STATUS, &[55, 0, 2], false, &mut discharge),
            Some(ParsedBattery {
                battery: Some(55),
                charging: Some(true),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_BATTERY_STATUS, &[0, 0, 3], false, &mut discharge),
            None
        );
        assert_eq!(
            parse_hidpp_feature_battery(F_BATTERY_STATUS, &[0, 0, 0], false, &mut discharge),
            None
        );
    }

    #[test]
    fn hidpp_voltage_1001_and_adc_1f20_interpolate_and_guard_charging_voltage() {
        assert_eq!(voltage_to_percent(4200), 100);
        assert_eq!(voltage_to_percent(4186), 100);
        assert_eq!(voltage_to_percent(3835), 55);
        assert_eq!(voltage_to_percent(3811), 50);
        assert_eq!(voltage_to_percent(3500), 0);
        assert_eq!(voltage_to_percent(3400), 0);

        let mut discharge = None;
        // 0xFFFF filler must be rejected.
        assert_eq!(
            parse_hidpp_feature_battery(
                F_BATTERY_VOLTAGE,
                &[0xFF, 0xFF, 0x80],
                false,
                &mut discharge
            ),
            None
        );

        // Plugged in before any discharge reading: charging=true, battery=None (no fake 100%).
        let [hi_4186, lo_4186] = 4186u16.to_be_bytes();
        assert_eq!(
            parse_hidpp_feature_battery(
                F_BATTERY_VOLTAGE,
                &[hi_4186, lo_4186, 0x80],
                false,
                &mut discharge
            ),
            Some(ParsedBattery {
                battery: None,
                charging: Some(true),
                approximate: true,
            })
        );

        // Discharging at 3811 mV -> 50%, cached in `discharge`.
        let [hi_3811, lo_3811] = 3811u16.to_be_bytes();
        assert_eq!(
            parse_hidpp_feature_battery(
                F_BATTERY_VOLTAGE,
                &[hi_3811, lo_3811, 0x00],
                false,
                &mut discharge
            ),
            Some(ParsedBattery {
                battery: Some(50),
                charging: Some(false),
                approximate: true,
            })
        );
        assert_eq!(discharge, Some(50));

        // Now plugged in (reads 4186 mV on charger): retains 50% while charging!
        assert_eq!(
            parse_hidpp_feature_battery(
                F_BATTERY_VOLTAGE,
                &[hi_4186, lo_4186, 0x80],
                false,
                &mut discharge
            ),
            Some(ParsedBattery {
                battery: Some(50),
                charging: Some(true),
                approximate: true,
            })
        );

        // Charge complete flag (0x81) reports 100% and not actively charging.
        assert_eq!(
            parse_hidpp_feature_battery(
                F_BATTERY_VOLTAGE,
                &[hi_4186, lo_4186, 0x81],
                false,
                &mut discharge
            ),
            Some(ParsedBattery {
                battery: Some(100),
                charging: Some(false),
                approximate: false,
            })
        );

        // 0x1F20 ADCMeasurement (headsets): bit 0 = connected, bit 1 = charging.
        let mut hs_discharge = None;
        assert_eq!(
            parse_hidpp_feature_battery(
                F_ADC_MEASUREMENT,
                &[hi_3811, lo_3811, 0x00],
                false,
                &mut hs_discharge
            ),
            None
        );
        assert_eq!(
            parse_hidpp_feature_battery(
                F_ADC_MEASUREMENT,
                &[hi_3811, lo_3811, 0x01],
                false,
                &mut hs_discharge
            ),
            Some(ParsedBattery {
                battery: Some(50),
                charging: Some(false),
                approximate: true,
            })
        );
        assert_eq!(
            parse_hidpp_feature_battery(
                F_ADC_MEASUREMENT,
                &[hi_4186, lo_4186, 0x03],
                false,
                &mut hs_discharge
            ),
            Some(ParsedBattery {
                battery: Some(50),
                charging: Some(true),
                approximate: true,
            })
        );
    }

    #[test]
    fn hidpp10_registers_and_g535_headset_register_parse_correctly() {
        // 0x0D charge register
        assert_eq!(
            parse_hidpp10_register_battery(REG_BATTERY_CHARGE, &[65, 0, 0x30]),
            Some(ParsedBattery {
                battery: Some(65),
                charging: Some(false),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp10_register_battery(REG_BATTERY_CHARGE, &[65, 0, 0x54]),
            Some(ParsedBattery {
                battery: Some(65),
                charging: Some(true),
                approximate: false,
            })
        );
        assert_eq!(
            parse_hidpp10_register_battery(REG_BATTERY_CHARGE, &[0, 0, 0x30]),
            None
        );

        // 0x07 status register
        assert_eq!(
            parse_hidpp10_register_battery(REG_BATTERY_STATUS, &[5, 0x00]),
            Some(ParsedBattery {
                battery: Some(50),
                charging: Some(false),
                approximate: true,
            })
        );
        assert_eq!(
            parse_hidpp10_register_battery(REG_BATTERY_STATUS, &[3, 0x21]),
            Some(ParsedBattery {
                battery: Some(20),
                charging: Some(true),
                approximate: true,
            })
        );

        // G535 headset charge register reply: 10 FF 05 0D <mv_hi> <mv_lo> <state>
        let [hi, lo] = 3817u16.to_be_bytes();
        assert_eq!(
            parse_headset_register_voltage(&[0x10, 0xFF, 0x05, 0x0D, hi, lo, 0x01]),
            Some(ParsedBattery {
                battery: Some(50),
                charging: Some(false),
                approximate: true,
            })
        );
        let [hi_full, lo_full] = 4175u16.to_be_bytes();
        assert_eq!(
            parse_headset_register_voltage(&[0x10, 0xFF, 0x05, 0x0D, hi_full, lo_full, 0x03]),
            Some(ParsedBattery {
                battery: Some(100),
                charging: Some(true),
                approximate: true,
            })
        );
        assert_eq!(
            parse_headset_register_voltage(&[0x10, 0xFF, 0x05, 0x0D, 0xFF, 0xFF, 0x03]),
            None
        );
    }

    #[test]
    fn device_name_assembly_kind_mapping_and_multi_slot_sub_keys() {
        let mut raw = b"PRO X SUPERLIGHT 2\0 ".to_vec();
        assert_eq!(
            assemble_device_name(&raw, raw.len()).as_deref(),
            Some("PRO X SUPERLIGHT 2")
        );
        raw.pop();
        assert_eq!(assemble_device_name(&raw, raw.len() + 1), None);

        assert_eq!(hidpp_device_kind(0), Some(Kind::Keyboard));
        assert_eq!(hidpp_device_kind(2), Some(Kind::Keyboard));
        assert_eq!(hidpp_device_kind(3), Some(Kind::Mouse));
        assert_eq!(hidpp_device_kind(5), Some(Kind::Mouse));
        assert_eq!(hidpp_device_kind(8), Some(Kind::Headphones));
        assert_eq!(hidpp_device_kind(12), Some(Kind::Gamepad));

        // Single responding slot keeps empty sub_key so usb/mod.rs preserves `usb:<instance>`.
        let single = finalize_slot_readings(vec![(
            1,
            SlotReading {
                name: Some("MX Master 3S".into()),
                kind: Some(Kind::Mouse),
                battery: Some(82),
                charging: Some(false),
                approximate: false,
            },
        )])
        .unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].sub_key, "");
        assert_eq!(single[0].name.as_deref(), Some("MX Master 3S"));
        assert_eq!(single[0].kind, Some(Kind::Mouse));

        // Two responding slots expand to `slot1` and `slot2`.
        let dual = finalize_slot_readings(vec![
            (
                1,
                SlotReading {
                    name: Some("MX Master 3S".into()),
                    kind: Some(Kind::Mouse),
                    battery: Some(82),
                    charging: Some(false),
                    approximate: false,
                },
            ),
            (
                2,
                SlotReading {
                    name: Some("MX Keys S".into()),
                    kind: Some(Kind::Keyboard),
                    battery: Some(95),
                    charging: Some(true),
                    approximate: false,
                },
            ),
        ])
        .unwrap();
        assert_eq!(dual.len(), 2);
        assert_eq!(dual[0].sub_key, "slot1");
        assert_eq!(dual[0].kind, Some(Kind::Mouse));
        assert_eq!(dual[1].sub_key, "slot2");
        assert_eq!(dual[1].kind, Some(Kind::Keyboard));
    }

    #[test]
    fn centurion_frames_and_battery_parsers_match_pro_x2_protocol() {
        let direct = centurion_direct_frame(CENTURION_51, 0x00, 0x00, &[0x00, 0x01]);
        assert_eq!(direct[..7], [0x51, 0x05, 0x00, 0x00, 0x01, 0x00, 0x01]);
        assert_eq!(
            centurion_payload(&direct, CENTURION_51),
            Some(&[0x00, 0x01, 0x00, 0x01][..])
        );

        let bridged = centurion_bridge_frame(CENTURION_51, 0x03, 0x04, 0x00, &[]);
        assert_eq!(
            bridged[..10],
            [0x51, 0x08, 0x00, 0x03, 0x11, 0x00, 0x03, 0x00, 0x04, 0x01]
        );
        assert_eq!(
            centurion_payload(&[0x51, 0x01, 0x00, 0x00], CENTURION_51),
            None
        );
        assert_eq!(
            centurion_payload(&[0x51, 0x40, 0x00, 0x00], CENTURION_51),
            None
        );

        assert_eq!(
            parse_centurion_battery(&[78, 0, 0], true),
            Some((78, Some(false)))
        );
        assert_eq!(
            parse_centurion_battery(&[78, 0, 1], true),
            Some((78, Some(true)))
        );
        assert_eq!(
            parse_centurion_battery(&[78, 0, 2], true),
            Some((78, Some(true)))
        );
        assert_eq!(
            parse_centurion_battery(&[100, 0, 3], true),
            Some((100, Some(true)))
        );
        assert_eq!(parse_centurion_battery(&[101, 0, 0], true), None);

        let mut legacy = [0u8; 64];
        legacy[..13].copy_from_slice(&[
            0x51, 0x0B, 0x00, 0x03, 0x10, 0x00, 0x06, 0x00, 0x04, 0x0A, 64, 0x00, 0x02,
        ]);
        assert_eq!(parse_centurion_legacy(&legacy), Some((64, Some(true))));
        legacy[12] = 0x00;
        assert_eq!(parse_centurion_legacy(&legacy), Some((64, Some(false))));
    }

    #[test]
    fn centurion_50_routes_and_charge_states_differ_from_51() {
        let direct =
            centurion_direct_frame(CENTURION_50, 0, 0, &CENTURION_FEAT_BRIDGE.to_be_bytes());
        assert_eq!(&direct[..8], &[0x50, 0x23, 5, 0, 0, 1, 0, 3]);
        let bridge = centurion_bridge_frame(CENTURION_50, 6, 0, 0, &[1, 4]);
        assert_eq!(
            centurion_payload(&bridge, CENTURION_50),
            Some(&[6, 0x11, 0, 5, 0, 0, 1, 1, 4][..])
        );
        assert_eq!(centurion_payload(&bridge, CENTURION_51), None);
        assert_eq!(centurion_payload(&bridge[..12], CENTURION_50), None);
        assert_eq!(
            parse_centurion_battery(&[71, 0, 3], false),
            Some((71, None))
        );
        assert_eq!(parse_centurion_battery(&[71], false), Some((71, None)));
        assert_eq!(parse_centurion_battery(&[0, 0, 1], false), None);
        assert!(feature_number(&[0]).is_err());
        assert!(feature_number(&[0xFF]).is_err());
        assert!(matches!(
            bridge_response(&[6, 0, 0, 0], 6, 7, 1, true),
            Err(CenturionError::Offline)
        ));
        let mut event = [6, 0x10, 0, 6, 0, 7, 1, 35, 0, 2];
        assert!(matches!(
            bridge_response(&event, 6, 7, 1, true),
            Ok(Some([35, 0, 2]))
        ));
        assert!(matches!(bridge_response(&event, 6, 8, 1, true), Ok(None)));
        event[3] = 7;
        assert!(matches!(bridge_response(&event, 6, 7, 1, true), Ok(None)));
    }

    #[test]
    fn f2_checks_direction_feature_and_software_id() {
        assert_eq!(&f2_request(0)[16..], &[0, 11, 1, 4]);
        let mut raw = [0; 271];
        raw[..20].copy_from_slice(&f2_request(9));
        assert_eq!(f2_reply(&raw, 9), None);
        raw[1] = 0;
        raw[18..21].copy_from_slice(&[66, 0, 2]);
        let Some(HidppReply::Payload(data)) = f2_reply(&raw, 9) else {
            panic!()
        };
        assert_eq!(parse_centurion_battery(data, false), Some((66, Some(true))));
        assert_eq!(f2_reply(&raw, 8), None);
        assert_eq!(f2_reply(&raw[..23], 9), None);
        raw[17] = 0x0D;
        assert_eq!(f2_reply(&raw, 9), None);
        raw[16..20].copy_from_slice(&[0xFF, 9, 11, 7]);
        assert_eq!(f2_reply(&raw, 9), Some(HidppReply::Error(7)));
    }

    #[test]
    fn gen4_requires_live_link_before_battery() {
        let mut frame = vec![0; 64];
        frame[..2].copy_from_slice(&[2, 2]);
        assert_eq!(
            read_astro_gen4(|req| {
                assert_eq!(req, [2, 0x54]);
                Some(frame.clone())
            }),
            None
        );
        for (value, expected) in [
            (47, Some((47, false))),
            (0x80 | 91, Some((91, true))),
            (128, None),
            (101, None),
        ] {
            assert_eq!(
                read_astro_gen4(|req| {
                    frame[3] = match req {
                        [2, 0x54] => 2,
                        [2, 0x7C] => value,
                        _ => panic!(),
                    };
                    Some(frame.clone())
                }),
                expected
            );
        }
        assert_eq!(astro_gen4_value(&frame[..63]), None);
        frame[1] = 3;
        assert_eq!(astro_gen4_value(&frame), None);
    }

    #[test]
    fn g435_rtk_commands_and_millivolt_parser_reject_local_102mv_echo() {
        assert_eq!(G435_ENTER[..3], [0x06, 0x01, 0x03]);
        assert_eq!(G435_EXIT[..3], [0x06, 0x08, 0x03]);
        assert_eq!(
            G435_REMOTE_ON[..12],
            [
                0x06, 0x04, 0x03, 0x00, 0x07, 0x50, 0x41, 0x0E, 0x00, 0x02, 0xE1, 0x01
            ]
        );
        assert_eq!(
            G435_REMOTE_OFF[..12],
            [
                0x06, 0x04, 0x03, 0x00, 0x07, 0x50, 0x41, 0x0E, 0x00, 0x02, 0xE1, 0x00
            ]
        );
        assert_eq!(
            G435_BATTERY[..12],
            [
                0x06, 0x04, 0x03, 0x00, 0x07, 0x50, 0x41, 0x06, 0x00, 0x01, 0x00, 0x31
            ]
        );

        // Local-mode receiver self-reply (102 mV = 0x0066 LE) must be rejected.
        let mut local_reply = [0u8; 64];
        local_reply[..9].copy_from_slice(&[0x06, 0x50, 0x49, 0x06, 0x80, 0x00, 0x66, 0x00, 0x00]);
        assert_eq!(parse_g435_mv(&local_reply), None);

        // Valid remote headset reply (3800 mV = 0x0ED8 LE -> 50%).
        let mut remote_reply = [0u8; 64];
        remote_reply[..9].copy_from_slice(&[0x06, 0x50, 0x49, 0x06, 0x80, 0x00, 0xD8, 0x0E, 0x00]);
        assert_eq!(parse_g435_mv(&remote_reply), Some(3800));
        assert_eq!(g435_volts_to_percent(3800), 50);
        assert_eq!(g435_volts_to_percent(4200), 100);
        assert_eq!(g435_volts_to_percent(3300), 0);
    }

    #[test]
    fn g325_ignores_ack_and_parses_battery_packet() {
        let req = g325_make_request();
        assert_eq!(
            req[..11],
            [
                0x50, 0x23, 0x0B, 0x00, 0x03, 0x1A, 0x00, 0x03, 0x00, 0x07, 0x0A
            ]
        );

        let mut ack = [0u8; 64];
        ack[..6].copy_from_slice(&[0x50, 0x23, 0x03, 0x00, 0x03, 0x1A]);
        assert_eq!(parse_g325_reply(&ack), None);

        let mut bat = [0u8; 64];
        bat[..14].copy_from_slice(&[
            0x50, 0x23, 0x0B, 0x00, 0x03, 0x10, 0x00, 0x06, 0x00, 0x07, 0x0A, 0x58, 85, 0x00,
        ]);
        assert_eq!(parse_g325_reply(&bat), Some((85, Some(false))));
        bat[13] = 0x02;
        assert_eq!(parse_g325_reply(&bat), Some((85, Some(true))));
        bat[13] = 0x05;
        assert_eq!(parse_g325_reply(&bat), Some((85, None)));
        bat[12] = 0;
        assert_eq!(parse_g325_reply(&bat), None);
    }

    #[test]
    fn astro_a50_gen5_builds_request_and_parses_dock_charging() {
        let req = astro_make_request(ASTRO_CMD_BATTERY, ASTRO_HANDLE_BATTERY, &[]);
        assert_eq!(req[..6], [0x02, 0x0C, 0x03, 0x00, 0x06, 0x0C]);
        assert!(req[6..].iter().all(|&b| b == 0));

        let mut reply = [0u8; 64];
        reply[..9].copy_from_slice(&[0x02, 0x0C, 0x06, 0x00, 0x06, 0x0C, 91, 91, 0x01]);
        assert_eq!(parse_astro_reply(&reply), Some((91, Some(true))));
        reply[8] = 0x00;
        assert_eq!(parse_astro_reply(&reply), Some((91, Some(false))));
        assert_eq!(parse_astro_reply(&reply[..9]), None);
        reply[5] = 9;
        assert_eq!(parse_astro_reply(&reply), None);
        reply[5] = ASTRO_HANDLE_BATTERY;
        reply[6] = 0;
        assert_eq!(parse_astro_reply(&reply), None);
        reply[6] = 91;

        // Unsolicited frame with different command or >100% level is rejected.
        reply[4] = 0x07;
        assert_eq!(parse_astro_reply(&reply), None);
        reply[4] = 0x06;
        reply[6] = 105;
        assert_eq!(parse_astro_reply(&reply), None);
    }
}
