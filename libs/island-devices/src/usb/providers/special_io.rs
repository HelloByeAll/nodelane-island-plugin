//! DJI Mic 系列接收器的 WinUSB 被动监听。

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    mem::{size_of, size_of_val},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_DRP_SERVICE, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Child,
                CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_IDW,
                CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CM_Get_Sibling,
                CM_Open_DevNode_Key, CM_REGISTRY_HARDWARE, CR_BUFFER_SMALL, CR_SUCCESS,
                MAX_DEVICE_ID_LEN, RegDisposition_OpenExisting,
            },
            Usb::{
                PIPE_TRANSFER_TIMEOUT, USB_INTERFACE_DESCRIPTOR, UsbdPipeTypeBulk,
                WINUSB_INTERFACE_HANDLE, WINUSB_PIPE_INFORMATION, WinUsb_Free,
                WinUsb_GetCurrentAlternateSetting, WinUsb_GetOverlappedResult, WinUsb_Initialize,
                WinUsb_QueryInterfaceSettings, WinUsb_QueryPipe, WinUsb_ReadPipe,
                WinUsb_SetPipePolicy,
            },
        },
        Foundation::{
            CloseHandle, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_SEM_TIMEOUT, ERROR_SUCCESS,
            ERROR_TIMEOUT, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            OPEN_EXISTING,
        },
        System::{
            IO::{CancelIoEx, OVERLAPPED},
            Registry::{
                HKEY, KEY_QUERY_VALUE, REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
                RegQueryValueExW,
            },
            Threading::{WaitForMultipleObjects, WaitForSingleObject},
        },
    },
    core::{GUID, HRESULT, PCWSTR, w},
};

use crate::{
    apartment::Event,
    battery::Batch,
    model::Kind,
    usb::{UsbReading, UsbReceiver, activity::ActivityTracker, topology::locate_devnode},
};

// --- Vendor / Product IDs ----------------------------------------------------

const DJI_VID: u16 = 0x2CA3;
const DJI_MIC_PID: u16 = 0x4011;

pub(crate) fn supports_vid(vid: u16) -> bool {
    vid == DJI_VID
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    match (receiver.vid, receiver.pid) {
        (DJI_VID, DJI_MIC_PID) => query_dji_mic(receiver, activity, batch),
        _ => None,
    }
}

// --- Shared RAII Win32 Handles & PnP Helpers ---------------------------------

struct OwnedFileHandle(HANDLE);

impl Drop for OwnedFileHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned Win32 HANDLE returned by `CreateFileW` and closed once here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned registry key opened by `CM_Open_DevNode_Key` and closed once here.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

struct OwnedWinUsbHandle(WINUSB_INTERFACE_HANDLE);

impl Drop for OwnedWinUsbHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` was initialized by `WinUsb_Initialize` and is freed once before its file handle closes.
        let _ = unsafe { WinUsb_Free(self.0) };
    }
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn open_overlapped_device(path: &str, share_mode: FILE_SHARE_MODE) -> Option<OwnedFileHandle> {
    let wide = to_wide(path);
    // SAFETY: `wide` is null-terminated UTF-16; opens only an already-verified PnP device interface path.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            share_mode,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .ok()?;
    if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    Some(OwnedFileHandle(handle))
}

/// Strictly match `^USB\\VID_([0-9A-F]{4})&PID_([0-9A-F]{4})\\[^\\\x00]+$` (case-insensitive).
/// Rejects child `&MI_xx` interfaces, NUL/control bytes, extra path segments, and extra `&` tokens.
fn parse_exact_usb_root(raw: &str) -> Option<(String, u16, u16)> {
    if raw.bytes().any(|b| b == 0 || b.is_ascii_control()) {
        return None;
    }
    let upper = raw.to_ascii_uppercase();
    let (hardware, serial) = upper.strip_prefix("USB\\")?.split_once('\\')?;
    if serial.is_empty() || serial.contains('\\') {
        return None;
    }
    let (vid_hex, pid_hex) = hardware.strip_prefix("VID_")?.split_once("&PID_")?;
    if vid_hex.len() != 4 || pid_hex.len() != 4 {
        return None;
    }
    let vid = u16::from_str_radix(vid_hex, 16).ok()?;
    let pid = u16::from_str_radix(pid_hex, 16).ok()?;
    Some((upper, vid, pid))
}

/// Strictly match `^USB\\VID_2CA3&PID_4011&MI_06\\[^\\\x00]+$` (case-insensitive).
fn is_dji_mi06_instance(raw: &str) -> bool {
    if raw.contains('\0') {
        return false;
    }
    let upper = raw.to_ascii_uppercase();
    let Some((hardware, tail)) = upper.strip_prefix("USB\\").and_then(|s| s.split_once('\\'))
    else {
        return false;
    };
    hardware == "VID_2CA3&PID_4011&MI_06" && !tail.is_empty() && !tail.contains('\\')
}

/// Strictly match `^COM[1-9][0-9]{0,4}$` (ASCII case-insensitive).
fn parse_guid_str(raw: &str) -> Option<GUID> {
    let trimmed = raw.trim();
    let hex = if let Some(inner) = trimmed.strip_prefix('{') {
        inner.strip_suffix('}')?
    } else if trimmed.contains(['{', '}']) {
        return None;
    } else {
        trimmed
    };
    if !hex.is_ascii() || hex.len() != 36 {
        return None;
    }
    let bytes = hex.as_bytes();
    if bytes[8] != b'-' || bytes[13] != b'-' || bytes[18] != b'-' || bytes[23] != b'-' {
        return None;
    }
    let d1 = u32::from_str_radix(&hex[0..8], 16).ok()?;
    let d2 = u16::from_str_radix(&hex[9..13], 16).ok()?;
    let d3 = u16::from_str_radix(&hex[14..18], 16).ok()?;
    let mut d4 = [0u8; 8];
    d4[0] = u8::from_str_radix(&hex[19..21], 16).ok()?;
    d4[1] = u8::from_str_radix(&hex[21..23], 16).ok()?;
    for (idx, slot) in d4[2..].iter_mut().enumerate() {
        let start = 24 + idx * 2;
        *slot = u8::from_str_radix(&hex[start..start + 2], 16).ok()?;
    }
    Some(GUID::from_values(d1, d2, d3, d4))
}

fn present_device_interfaces(
    class_guid: &GUID,
    device_id: Option<&[u16]>,
    max_units: u32,
) -> Vec<String> {
    let filter = device_id.map_or(PCWSTR::null(), |w| PCWSTR(w.as_ptr()));
    for _ in 0..3 {
        let mut size = 0u32;
        // SAFETY: Queries UTF-16 buffer length required for present device interfaces of `class_guid`.
        if unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut size,
                class_guid,
                filter,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        } != CR_SUCCESS
        {
            break;
        }
        if !(2..=max_units).contains(&size) {
            break;
        }
        let mut buf = vec![0u16; size as usize];
        // SAFETY: `buf` is allocated to `size` UTF-16 code units reported by `CM_Get_Device_Interface_List_SizeW`.
        match unsafe {
            CM_Get_Device_Interface_ListW(
                class_guid,
                filter,
                &mut buf,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        } {
            CR_SUCCESS => {
                return buf
                    .split(|&ch| ch == 0)
                    .take_while(|entry| !entry.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect();
            }
            CR_BUFFER_SMALL => continue,
            _ => break,
        }
    }
    Vec::new()
}

fn devnode_device_id(node: u32) -> Option<String> {
    let mut buf = [0u16; MAX_DEVICE_ID_LEN as usize];
    // SAFETY: Queries device instance ID string of `node` into stack UTF-16 buffer.
    if unsafe { CM_Get_Device_IDW(node, &mut buf, 0) } != CR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn open_devnode_hw_key(node: u32) -> Option<RegKey> {
    let mut hkey = HKEY::default();
    // SAFETY: Opens existing hardware registry key of `node` with read-only query permissions.
    let cr = unsafe {
        CM_Open_DevNode_Key(
            node,
            KEY_QUERY_VALUE.0,
            0,
            RegDisposition_OpenExisting,
            &mut hkey,
            CM_REGISTRY_HARDWARE,
        )
    };
    (cr == CR_SUCCESS && !hkey.is_invalid()).then_some(RegKey(hkey))
}

fn parse_multi_sz_words(words: &[u16]) -> Vec<String> {
    words
        .split(|&c| c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn query_reg_strings(key: &RegKey, name: PCWSTR) -> Option<(REG_VALUE_TYPE, Vec<String>)> {
    let mut words = vec![0u16; 256];
    let mut reg_type = REG_VALUE_TYPE::default();
    let mut byte_len = (words.len() * 2) as u32;
    // SAFETY: `words` provides `byte_len` writable bytes and `key.0` is an open registry key.
    let mut err = unsafe {
        RegQueryValueExW(
            key.0,
            name,
            None,
            Some(&mut reg_type),
            Some(words.as_mut_ptr().cast::<u8>()),
            Some(&mut byte_len),
        )
    };
    if err == ERROR_MORE_DATA && (2..=16_384).contains(&byte_len) {
        words.resize((byte_len as usize).div_ceil(2) + 1, 0);
        byte_len = (words.len() * 2) as u32;
        // SAFETY: Resized `words` buffer matches updated `byte_len`.
        err = unsafe {
            RegQueryValueExW(
                key.0,
                name,
                None,
                Some(&mut reg_type),
                Some(words.as_mut_ptr().cast::<u8>()),
                Some(&mut byte_len),
            )
        };
    }
    if err != ERROR_SUCCESS {
        return None;
    }
    let slice = words.get(..(byte_len as usize) / 2)?;
    match reg_type {
        REG_SZ => {
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            Some((REG_SZ, vec![String::from_utf16_lossy(&slice[..end])]))
        }
        REG_MULTI_SZ => Some((REG_MULTI_SZ, parse_multi_sz_words(slice))),
        _ => None,
    }
}

// =============================================================================
// 2. DJI Mic / Mic Mini / Mic Mini 2 Wireless Receiver WinUSB (`2CA3:4011` `MI_06`)
// =============================================================================

const DJI_IFACE: u8 = 6;
const DJI_IFACE_CLASS: u8 = 0xFF;
const DJI_IFACE_SUBCLASS: u8 = 0xF0;
const DJI_EP_IN: u8 = 0x86;
const DJI_READ_TIMEOUT_MS: u32 = 1_000;
const DJI_RETRY_MS: u32 = 5_000;
const DJI_FIRST_PUSH_WAIT: Duration = Duration::from_millis(1_500);
const DJI_STALE_DURATION: Duration = Duration::from_secs(8);
const DJI_GRACE_PUSHES: u8 = 3;

const DJI_CRC16_V2_SEED: u16 = 0x3692;
const DJI_CRC16_V1_SEED: u16 = 0x0000;
const DJI_CRC16_V1_RESIDUE: u16 = 0xBB01;

const fn build_dji_crc16_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u16;
        let mut bit = 0;
        while bit < 8 {
            c = if (c & 1) != 0 {
                (c >> 1) ^ 0x8408
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const DJI_CRC16_TABLE: [u16; 256] = build_dji_crc16_table();

/// Reflected CRC-16/X-25 (`0x8408`) used across all DJI DUML packets.
fn dji_crc16(data: &[u8], init: u16) -> u16 {
    let mut crc = init;
    for &b in data {
        let idx = ((crc ^ u16::from(b)) & 0xFF) as usize;
        crc = (crc >> 8) ^ DJI_CRC16_TABLE[idx];
    }
    crc
}

/// Accept both v2 (`seed 0x3692 -> 0x0000`) and v1 (`seed 0x0000 -> 0xBB01`) DUML frames.
fn dji_crc_ok(frame: &[u8]) -> bool {
    frame.len() >= 14
        && (dji_crc16(frame, DJI_CRC16_V2_SEED) == 0
            || dji_crc16(frame, DJI_CRC16_V1_SEED) == DJI_CRC16_V1_RESIDUE)
}

/// Split concatenated bulk-IN bytes into whole DUML frames (`0x55`, `len >= 14`, `0x04`) and a partial leftover tail.
fn split_dji_frames(buf: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut out = Vec::new();
    let mut i = 0usize;
    let n = buf.len();
    while i + 3 < n {
        if buf[i] != 0x55 || buf[i + 2] != 0x04 {
            i += 1;
            continue;
        }
        let ln = usize::from(buf[i + 1]);
        if ln < 14 {
            i += 1;
            continue;
        }
        if i + ln > n {
            break;
        }
        out.push(buf[i..i + ln].to_vec());
        i += ln;
    }
    (out, buf[i..].to_vec())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DjiDialect {
    V1,
    V2,
    Unknown,
}

fn dji_dialect(frame: &[u8]) -> DjiDialect {
    if frame.len() > 11 && frame[9] == 0x5B && frame[10] == 0x03 {
        if frame[11] == 0x03 {
            DjiDialect::V2
        } else {
            DjiDialect::V1
        }
    } else {
        DjiDialect::Unknown
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DjiUnit {
    Rx,
    Tx1,
    Tx2,
}

impl DjiUnit {
    fn from_byte(unit: u8) -> Option<Self> {
        match unit {
            0 => Some(Self::Rx),
            1 => Some(Self::Tx1),
            2 => Some(Self::Tx2),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TxSlot {
    Tx1,
    Tx2,
}

impl TxSlot {
    const ALL: [Self; 2] = [Self::Tx1, Self::Tx2];

    fn as_str(self) -> &'static str {
        match self {
            Self::Tx1 => "tx1",
            Self::Tx2 => "tx2",
        }
    }

    fn label_suffix(self) -> &'static str {
        match self {
            Self::Tx1 => "TX1",
            Self::Tx2 => "TX2",
        }
    }

    fn bit(self) -> u8 {
        match self {
            Self::Tx1 => 0x01,
            Self::Tx2 => 0x02,
        }
    }

    fn unit(self) -> DjiUnit {
        match self {
            Self::Tx1 => DjiUnit::Tx1,
            Self::Tx2 => DjiUnit::Tx2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DjiTxStatus {
    gauge: u8,
    charging: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DjiStatusDecode {
    tx1: Option<DjiTxStatus>,
    tx2: Option<DjiTxStatus>,
}

impl DjiStatusDecode {
    fn get(&self, slot: TxSlot) -> Option<DjiTxStatus> {
        match slot {
            TxSlot::Tx1 => self.tx1,
            TxSlot::Tx2 => self.tx2,
        }
    }
}

/// Decode a v2 DUML status push (`54`, `86`, or `118` bytes) into per-transmitter gauge & dock/charging flags.
fn decode_dji_status(frame: &[u8]) -> Option<DjiStatusDecode> {
    if dji_dialect(frame) != DjiDialect::V2 || !matches!(frame.len(), 54 | 86 | 118) {
        return None;
    }
    let mut out = DjiStatusDecode::default();
    let slot_count = (frame.len() - 54) / 32;
    for i in 0..slot_count {
        let start = 52 + 32 * i;
        let slot = &frame[start..start + 32];
        let status = DjiTxStatus {
            gauge: (slot[7] >> 2) & 0x07,
            charging: (slot[7] & 0x02) != 0,
        };
        match slot[1] {
            1 => out.tx1 = Some(status),
            2 => out.tx2 = Some(status),
            _ => {}
        }
    }
    Some(out)
}

/// Extract record tags (`0x01` firmware+serial, `0x05` audio level, `0x06` product name) from offset 14.
fn dji_record_tags(frame: &[u8]) -> BTreeSet<u8> {
    let mut tags = BTreeSet::new();
    let end = frame.len().saturating_sub(2).max(14);
    let mut i = 14usize;
    while i + 6 <= end {
        let tag = frame[i];
        let ln = usize::from(frame[i + 5]);
        let Some(data_end) = (i + 6).checked_add(ln) else {
            break;
        };
        if data_end > end {
            break;
        }
        tags.insert(tag);
        i = data_end;
    }
    tags
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DjiIdentity {
    #[cfg_attr(not(test), allow(dead_code))]
    firmware: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    serial: Option<String>,
    product: Option<String>,
}

fn clean_ascii_field(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii() {
            text.push(char::from(b));
        } else {
            text.push('\u{FFFD}');
        }
    }
    text.trim_matches(['\0', ' ']).to_owned()
}

/// Parse `[tag][unit][reserved:3][len][data]` records starting at offset 14 of an identity push.
fn dji_identity_records(frame: &[u8]) -> BTreeMap<DjiUnit, DjiIdentity> {
    let mut units = BTreeMap::<DjiUnit, DjiIdentity>::new();
    let end = frame.len().saturating_sub(2).max(14);
    let mut i = 14usize;
    while i + 6 <= end {
        let tag = frame[i];
        let unit = frame[i + 1];
        let ln = usize::from(frame[i + 5]);
        let Some(data_end) = (i + 6).checked_add(ln) else {
            break;
        };
        if data_end > end {
            break;
        }
        let data = &frame[i + 6..data_end];
        if let Some(unit_id) = DjiUnit::from_byte(unit) {
            let entry = units.entry(unit_id).or_default();
            if tag == 0x01 && data.len() >= 18 {
                entry.firmware = Some(format!("{}.{}.{}.{}", data[3], data[2], data[1], data[0]));
                entry.serial = Some(clean_ascii_field(&data[4..18]));
            } else if tag == 0x06 {
                entry.product = Some(clean_ascii_field(data));
            }
        }
        i = data_end;
    }
    units
}

/// Map DJI 7-step battery gauge (`1 = full ... 7 = terminal`) to conservative percentage estimates.
fn dji_gauge_to_percent(gauge: u8) -> Option<u8> {
    match gauge {
        1 => Some(100),
        2 => Some(90),
        3 => Some(75),
        4 => Some(60),
        5 => Some(35),
        6 => Some(15),
        7 => Some(5),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct DjiTxEntry {
    observed: Instant,
    gauge: u8,
    charging: bool,
    misses: u8,
}

#[derive(Default)]
struct DjiStreamState {
    tx1: Option<DjiTxEntry>,
    tx2: Option<DjiTxEntry>,
    product_tx1: Option<&'static str>,
    product_tx2: Option<&'static str>,
}

impl DjiStreamState {
    fn clear(&mut self) {
        self.tx1 = None;
        self.tx2 = None;
        self.product_tx1 = None;
        self.product_tx2 = None;
    }

    fn slot_mut(&mut self, slot: TxSlot) -> &mut Option<DjiTxEntry> {
        match slot {
            TxSlot::Tx1 => &mut self.tx1,
            TxSlot::Tx2 => &mut self.tx2,
        }
    }

    fn slot_ref(&self, slot: TxSlot) -> Option<DjiTxEntry> {
        match slot {
            TxSlot::Tx1 => self.tx1,
            TxSlot::Tx2 => self.tx2,
        }
    }

    fn product_for(&self, slot: TxSlot) -> &'static str {
        match slot {
            TxSlot::Tx1 => self.product_tx1,
            TxSlot::Tx2 => self.product_tx2,
        }
        .unwrap_or("DJI Mic")
    }

    fn set_product(&mut self, slot: TxSlot, product: &str) {
        let canonical = match product {
            "DJI Mic Mini" => Some("DJI Mic Mini"),
            "DJI Mic Mini 2" => Some("DJI Mic Mini 2"),
            _ => None,
        };
        if let Some(label) = canonical {
            match slot {
                TxSlot::Tx1 => self.product_tx1 = Some(label),
                TxSlot::Tx2 => self.product_tx2 = Some(label),
            }
        }
    }

    /// Absorb a single raw DUML frame. Returns `true` when a valid status push updated state.
    fn accept_frame(&mut self, frame: &[u8], now: Instant) -> bool {
        if !dji_crc_ok(frame) {
            return false;
        }
        let Some(status) = decode_dji_status(frame) else {
            let tags = dji_record_tags(frame);
            if tags.contains(&0x01) || tags.contains(&0x06) {
                let records = dji_identity_records(frame);
                for slot in TxSlot::ALL {
                    if let Some(product) = records
                        .get(&slot.unit())
                        .and_then(|info| info.product.as_deref())
                    {
                        self.set_product(slot, product);
                    }
                }
            }
            return false;
        };

        let connected_mask = frame[44];
        for slot in TxSlot::ALL {
            if (connected_mask & slot.bit()) != 0 {
                if let Some(tx) = status.get(slot) {
                    *self.slot_mut(slot) = Some(DjiTxEntry {
                        observed: now,
                        gauge: tx.gauge,
                        charging: tx.charging,
                        misses: 0,
                    });
                }
            } else {
                let slot_entry = self.slot_mut(slot);
                if let Some(existing) = slot_entry {
                    if existing.misses + 1 >= DJI_GRACE_PUSHES {
                        *slot_entry = None;
                    } else {
                        existing.misses += 1;
                    }
                }
            }
        }
        true
    }

    fn readings_at(&self, now: Instant) -> Vec<UsbReading> {
        let mut active = Vec::with_capacity(2);
        for slot in TxSlot::ALL {
            let Some(entry) = self.slot_ref(slot) else {
                continue;
            };
            if now.saturating_duration_since(entry.observed) > DJI_STALE_DURATION {
                continue;
            }
            active.push((slot, entry));
        }
        let dual = active.len() > 1;
        active
            .into_iter()
            .map(|(slot, entry)| {
                let sub_key = if dual {
                    slot.as_str().to_owned()
                } else {
                    String::new()
                };
                let name = format!("{} {}", self.product_for(slot), slot.label_suffix());
                UsbReading {
                    sub_key,
                    name: Some(name),
                    kind: Some(Kind::Microphone),
                    battery: dji_gauge_to_percent(entry.gauge),
                    charging: Some(entry.charging),
                    approximate: true,
                    parts: None,
                }
            })
            .collect()
    }
}

fn direct_children(root_instance: &str) -> Vec<(u32, String)> {
    let Some(root) = locate_devnode(root_instance) else {
        return Vec::new();
    };
    let mut node = 0u32;
    // SAFETY: Queries first child DevNode under `root`.
    if unsafe { CM_Get_Child(&mut node, root, 0) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut out = Vec::new();
    loop {
        if let Some(id) = devnode_device_id(node) {
            out.push((node, id));
        }
        let mut next = 0u32;
        // SAFETY: Iterates sibling DevNodes under `root`.
        if unsafe { CM_Get_Sibling(&mut next, node, 0) } != CR_SUCCESS {
            break;
        }
        node = next;
    }
    out
}

fn devnode_is_winusb(node: u32) -> bool {
    let mut buf = [0u16; 64];
    let mut byte_len = size_of_val(&buf) as u32;
    let mut reg_type = 0u32;
    // SAFETY: Queries `CM_DRP_SERVICE` string property of `node` into stack UTF-16 buffer.
    let cr = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            node,
            CM_DRP_SERVICE,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr().cast::<c_void>()),
            &mut byte_len,
            0,
        )
    };
    if cr != CR_SUCCESS || reg_type != REG_SZ.0 {
        return false;
    }
    let Some(slice) = buf.get(..(byte_len as usize) / 2) else {
        return false;
    };
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end]).eq_ignore_ascii_case("winusb")
}

fn devnode_interface_guids(node: u32) -> Vec<GUID> {
    let Some(key) = open_devnode_hw_key(node) else {
        return Vec::new();
    };
    let mut guids = Vec::new();
    for value_name in [w!("DeviceInterfaceGUIDs"), w!("DeviceInterfaceGUID")] {
        let Some((_, strings)) = query_reg_strings(&key, value_name) else {
            continue;
        };
        for text in strings {
            if let Some(guid) = parse_guid_str(&text)
                && !guids.contains(&guid)
            {
                guids.push(guid);
            }
        }
    }
    guids
}

fn select_unique_dji_mi06_child(children: &[(u32, String)]) -> Option<(u32, &str)> {
    let mut matches = children
        .iter()
        .filter(|(_, id)| is_dji_mi06_instance(id))
        .map(|(node, id)| (*node, id.as_str()));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn find_dji_winusb_path(root_instance: &str) -> Option<String> {
    let (_, vid, pid) = parse_exact_usb_root(root_instance)?;
    if (vid, pid) != (DJI_VID, DJI_MIC_PID) {
        return None;
    }
    let children = direct_children(root_instance);
    let (mi06_node, mi06_instance) = select_unique_dji_mi06_child(&children)?;
    if !devnode_is_winusb(mi06_node) {
        return None;
    }
    let wide_mi06 = to_wide(mi06_instance);
    let mut paths = BTreeMap::<String, String>::new();
    for guid in devnode_interface_guids(mi06_node) {
        for path in present_device_interfaces(&guid, Some(&wide_mi06), 32_768) {
            paths.insert(path.to_ascii_lowercase(), path);
        }
    }
    if paths.len() == 1 {
        paths.into_values().next()
    } else {
        None
    }
}

struct WinUsbBulkPipe {
    // Field order matters: `winusb` (`WinUsb_Free`) MUST drop before `file` (`CloseHandle`).
    winusb: OwnedWinUsbHandle,
    file: OwnedFileHandle,
}

enum PipeRead {
    Data(usize),
    Timeout,
    StoppedOrError,
}

impl WinUsbBulkPipe {
    fn open(path: &str) -> Option<Self> {
        let file = open_overlapped_device(path, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
        let mut raw_winusb = WINUSB_INTERFACE_HANDLE::default();
        // SAFETY: `file.0` is an open `FILE_FLAG_OVERLAPPED` handle to the verified WinUSB device path.
        unsafe { WinUsb_Initialize(file.0, &mut raw_winusb) }.ok()?;
        if raw_winusb.is_invalid() {
            return None;
        }
        let winusb = OwnedWinUsbHandle(raw_winusb);

        let mut alt = 0u8;
        let mut desc = USB_INTERFACE_DESCRIPTOR::default();
        // SAFETY: Queries active alternate setting and 9-byte USB interface descriptor on `winusb.0`.
        unsafe {
            WinUsb_GetCurrentAlternateSetting(winusb.0, &mut alt).ok()?;
            WinUsb_QueryInterfaceSettings(winusb.0, alt, &mut desc).ok()?;
        }
        if (
            desc.bInterfaceNumber,
            desc.bInterfaceClass,
            desc.bInterfaceSubClass,
        ) != (DJI_IFACE, DJI_IFACE_CLASS, DJI_IFACE_SUBCLASS)
        {
            return None;
        }

        let mut bulk_in_count = 0usize;
        for pipe_idx in 0..desc.bNumEndpoints {
            let mut info = WINUSB_PIPE_INFORMATION::default();
            // SAFETY: Queries endpoint descriptor `pipe_idx` on `winusb.0`.
            unsafe { WinUsb_QueryPipe(winusb.0, alt, pipe_idx, &mut info) }.ok()?;
            if info.PipeId == DJI_EP_IN && info.PipeType == UsbdPipeTypeBulk {
                bulk_in_count += 1;
            }
        }
        if bulk_in_count != 1 {
            return None;
        }

        let timeout_ms = DJI_READ_TIMEOUT_MS;
        // SAFETY: Sets bounded 1000ms transfer timeout policy on verified bulk-IN pipe `0x86`.
        unsafe {
            WinUsb_SetPipePolicy(
                winusb.0,
                DJI_EP_IN,
                PIPE_TRANSFER_TIMEOUT,
                size_of::<u32>() as u32,
                (&raw const timeout_ms).cast::<c_void>(),
            )
        }
        .ok()?;

        Some(Self { winusb, file })
    }

    fn read_chunk(&self, stop: &Event, buf: &mut [u8]) -> PipeRead {
        // SAFETY: Non-blocking check of manual-reset `stop` event.
        if unsafe { WaitForSingleObject(stop.handle(), 0) } != WAIT_TIMEOUT {
            return PipeRead::StoppedOrError;
        }
        let Ok(ov_event) = Event::new() else {
            return PipeRead::StoppedOrError;
        };
        let ov = OVERLAPPED {
            hEvent: ov_event.handle(),
            ..Default::default()
        };
        // SAFETY: `buf` and `ov` remain alive on stack until `WinUsb_GetOverlappedResult(..., true)` completes.
        let submitted =
            unsafe { WinUsb_ReadPipe(self.winusb.0, DJI_EP_IN, Some(buf), None, Some(&ov)) };
        let mut transferred = 0u32;
        if let Err(err) = submitted {
            let code = err.code();
            if code == HRESULT::from_win32(ERROR_SEM_TIMEOUT.0)
                || code == HRESULT::from_win32(ERROR_TIMEOUT.0)
            {
                return PipeRead::Timeout;
            }
            if code != HRESULT::from_win32(ERROR_IO_PENDING.0) {
                return PipeRead::StoppedOrError;
            }
            let events = [stop.handle(), ov_event.handle()];
            // SAFETY: Both event handles stay alive for the duration of `WaitForMultipleObjects`.
            let wait = unsafe { WaitForMultipleObjects(&events, false, DJI_READ_TIMEOUT_MS) };
            if wait == WAIT_OBJECT_0 {
                // SAFETY: `stop` signaled; cancel IRP on underlying file handle and wait for completion.
                unsafe {
                    let _ = CancelIoEx(self.file.0, Some(&ov));
                    let _ = WinUsb_GetOverlappedResult(self.winusb.0, &ov, &mut transferred, true);
                }
                return PipeRead::StoppedOrError;
            }
            if wait.0 != WAIT_OBJECT_0.0 + 1 {
                // SAFETY: Wait timed out; cancel IRP and synchronously drain completion before freeing stack memory.
                let completed = unsafe {
                    let _ = CancelIoEx(self.file.0, Some(&ov));
                    WinUsb_GetOverlappedResult(self.winusb.0, &ov, &mut transferred, true)
                };
                if completed.is_ok() && transferred > 0 {
                    return PipeRead::Data((transferred as usize).min(buf.len()));
                }
                return PipeRead::Timeout;
            }
        }
        // SAFETY: `ov` completed on `self.winusb.0`.
        match unsafe { WinUsb_GetOverlappedResult(self.winusb.0, &ov, &mut transferred, true) } {
            Ok(()) => PipeRead::Data((transferred as usize).min(buf.len())),
            Err(err)
                if err.code() == HRESULT::from_win32(ERROR_SEM_TIMEOUT.0)
                    || err.code() == HRESULT::from_win32(ERROR_TIMEOUT.0) =>
            {
                PipeRead::Timeout
            }
            Err(_) => PipeRead::StoppedOrError,
        }
    }
}

fn event_signaled(event: &Event) -> bool {
    // SAFETY: Non-blocking poll on live manual-reset Win32 event handle.
    unsafe { WaitForSingleObject(event.handle(), 0) != WAIT_TIMEOUT }
}

fn run_dji_reader(
    root_instance: String,
    initial_path: String,
    stop: Event,
    settled: Event,
    shared: Arc<Mutex<DjiStreamState>>,
) {
    let mut first_path = Some(initial_path);
    let mut read_buf = vec![0u8; 4096];

    while !event_signaled(&stop) {
        let path = first_path
            .take()
            .or_else(|| find_dji_winusb_path(&root_instance));
        if let Some(device_path) = path
            && !event_signaled(&stop)
            && let Some(pipe) = WinUsbBulkPipe::open(&device_path)
        {
            let mut remaining = Vec::new();
            loop {
                match pipe.read_chunk(&stop, &mut read_buf) {
                    PipeRead::Data(0) | PipeRead::Timeout => continue,
                    PipeRead::Data(count) => {
                        if event_signaled(&stop) {
                            break;
                        }
                        remaining.extend_from_slice(&read_buf[..count]);
                        let (frames, leftover) = split_dji_frames(&remaining);
                        remaining = leftover;
                        let now = Instant::now();
                        let mut got_status = false;
                        {
                            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                            for frame in &frames {
                                got_status |= guard.accept_frame(frame, now);
                            }
                        }
                        if got_status {
                            let _ = settled.signal();
                        }
                    }
                    PipeRead::StoppedOrError => break,
                }
            }
        }

        shared.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let _ = settled.signal();

        // SAFETY: Cancellable retry backoff; wakes immediately when `stop` is signaled on unplug/unload.
        if unsafe { WaitForSingleObject(stop.handle(), DJI_RETRY_MS) } != WAIT_TIMEOUT {
            break;
        }
    }
}

#[derive(Default)]
struct DjiReceiverState {
    shared: Arc<Mutex<DjiStreamState>>,
    stop: Option<Event>,
    reader: Option<JoinHandle<()>>,
}

impl Drop for DjiReceiverState {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.signal();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn query_dji_mic(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    if (receiver.vid, receiver.pid) != (DJI_VID, DJI_MIC_PID) {
        return None;
    }
    let (canonical_root, vid, pid) = parse_exact_usb_root(&receiver.instance)?;
    if (vid, pid) != (DJI_VID, DJI_MIC_PID) {
        return None;
    }
    batch.remaining()?;

    let state = activity.state_mut::<DjiReceiverState>(&receiver.instance);
    if state.reader.is_none() {
        // Only spawn the streaming worker when `MI_06` is actually present and bound to WinUSB.
        let initial_path = find_dji_winusb_path(&canonical_root)?;
        let stop = Event::new().ok()?;
        let settled = Event::new().ok()?;
        let shared = Arc::clone(&state.shared);
        let worker_stop = stop.clone();
        let worker_settled = settled.clone();
        let handle = thread::Builder::new()
            .name("island-dji-winusb".into())
            .spawn(move || {
                run_dji_reader(
                    canonical_root,
                    initial_path,
                    worker_stop,
                    worker_settled,
                    shared,
                );
            })
            .ok()?;
        state.stop = Some(stop);
        state.reader = Some(handle);

        let wait_ms = batch
            .remaining()?
            .min(DJI_FIRST_PUSH_WAIT)
            .as_millis()
            .min(u128::from(u32::MAX - 1)) as u32;
        let events = [batch.stop.handle(), settled.handle()];
        // SAFETY: Waits up to 1.5s for the first ~2 Hz status push while remaining `< 1ms` cancellable on `batch.stop`.
        let waited = unsafe { WaitForMultipleObjects(&events, false, wait_ms) };
        if waited == WAIT_OBJECT_0 || batch.stopped() {
            return None;
        }
    }

    let readings = state
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .readings_at(Instant::now());
    (!readings.is_empty()).then_some(readings)
}

// =============================================================================
// Unit Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex(hex: &str) -> Vec<u8> {
        let filtered: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        let (chunks, remainder) = filtered.as_chunks::<2>();
        assert!(remainder.is_empty());
        chunks
            .iter()
            .map(|pair| {
                let text = std::str::from_utf8(pair).unwrap();
                u8::from_str_radix(text, 16).unwrap()
            })
            .collect()
    }

    fn sign_dji_v2(mut body_without_crc: Vec<u8>) -> Vec<u8> {
        let total_len = body_without_crc.len() + 2;
        body_without_crc[1] = u8::try_from(total_len).unwrap();
        let crc = dji_crc16(&body_without_crc, DJI_CRC16_V2_SEED);
        body_without_crc.extend_from_slice(&crc.to_le_bytes());
        body_without_crc
    }

    // Real DJI Mic Mini 2 dual-TX and single-TX status pushes from `test_dji_winusb.py`.
    const DJI_STATUS_HEX: &str = concat!(
        "557604a65a020000005b03036600030000000020002100000000000000000000000000000000",
        "000000000000030000001e00000002010000001a982404010078000000000000000000000000",
        "000000000000000002020000001a982404410078000000000000000000000000000000000000",
        "0000c3f2",
    );
    const DJI_TX2_OFF_HEX: &str = concat!(
        "555604675a020000005b03034600030000000020003100000000000000000000000000000000",
        "000000000000010000001e00000002010000001a982404010078000000000000000000000000",
        "0000000000000000755c",
    );

    #[test]
    fn supports_vid_scopes_to_dji() {
        assert!(!supports_vid(0x054C));
        assert!(supports_vid(0x2CA3));
        assert!(!supports_vid(0x1532));
        assert!(!supports_vid(0x046D));
    }

    #[test]
    fn usb_instance_guid_and_abi_validators() {
        assert_eq!(size_of::<USB_INTERFACE_DESCRIPTOR>(), 9);

        assert_eq!(
            parse_exact_usb_root(r"usb\vid_054c&pid_0e53\First_01"),
            Some((r"USB\VID_054C&PID_0E53\FIRST_01".into(), 0x054C, 0x0E53))
        );
        assert_eq!(
            parse_exact_usb_root(r"USB\VID_2CA3&PID_4011\A"),
            Some((r"USB\VID_2CA3&PID_4011\A".into(), 0x2CA3, 0x4011))
        );
        assert!(parse_exact_usb_root(r"USB\VID_054C&PID_0E53&MI_02\IFACE_A").is_none());
        assert!(parse_exact_usb_root(r"USB\VID_2CA3&PID_4011&MI_06\A_CHILD").is_none());
        assert!(parse_exact_usb_root(r"USB\VID_054C&PID_0E53\A\B").is_none());
        assert!(parse_exact_usb_root("USB\\VID_054C&PID_0E53\\A\0B").is_none());

        assert!(is_dji_mi06_instance(r"USB\VID_2CA3&PID_4011&MI_06\A_CHILD"));
        assert!(is_dji_mi06_instance(
            r"usb\vid_2ca3&pid_4011&mi_06\7&1234&0&0006"
        ));
        assert!(!is_dji_mi06_instance(
            r"USB\VID_2CA3&PID_4011&MI_03\A_CHILD"
        ));
        assert!(!is_dji_mi06_instance(r"USB\VID_2CA3&PID_4011\A"));
        assert!(!is_dji_mi06_instance(
            r"USB\VID_2CA3&PID_4010&MI_06\A_CHILD"
        ));

        let expected_guid = GUID::from_u128(0x87654321_4321_4321_b456_123456789abc);
        assert_eq!(
            parse_guid_str("87654321-4321-4321-b456-123456789abc"),
            Some(expected_guid)
        );
        assert_eq!(
            parse_guid_str(" {87654321-4321-4321-B456-123456789ABC} "),
            Some(expected_guid)
        );
        assert!(parse_guid_str("{87654321-4321-4321-b456-123456789abc").is_none());
        assert!(parse_guid_str("87654321-4321-4321-b456-123456789abc}").is_none());
        assert!(parse_guid_str("876543214321-4321-b456-123456789abcd").is_none());
        assert!(parse_guid_str("87654321-4321-4321-b456-123456789abz").is_none());
    }

    #[test]
    fn dji_duml_crc16_v1_and_v2_and_status_decoding() {
        let status = decode_hex(DJI_STATUS_HEX);
        let tx2_off = decode_hex(DJI_TX2_OFF_HEX);
        assert_eq!(status.len(), 118);
        assert_eq!(tx2_off.len(), 86);
        assert!(dji_crc_ok(&status));
        assert!(dji_crc_ok(&tx2_off));
        assert_eq!(dji_dialect(&status), DjiDialect::V2);

        let mut corrupted = status.clone();
        corrupted[60] ^= 0x01;
        assert!(!dji_crc_ok(&corrupted));

        // Verify v1 firmware CRC-16 acceptance (`seed 0x0000 -> residue 0xBB01`, `5B 03 00`).
        let mut v1_frame = vec![0x55, 16, 0x04, 0x00, 0, 0, 0, 0, 0, 0x5B, 0x03, 0x00, 0, 0];
        let pre = dji_crc16(&v1_frame, DJI_CRC16_V1_SEED);
        let trailer = (0u16..=u16::MAX)
            .find(|&cand| dji_crc16(&cand.to_le_bytes(), pre) == DJI_CRC16_V1_RESIDUE)
            .expect("unique CRC-16 trailer for residue 0xBB01");
        v1_frame.extend_from_slice(&trailer.to_le_bytes());
        assert_eq!(dji_dialect(&v1_frame), DjiDialect::V1);
        assert_eq!(
            dji_crc16(&v1_frame, DJI_CRC16_V1_SEED),
            DJI_CRC16_V1_RESIDUE
        );
        assert!(dji_crc_ok(&v1_frame));
        assert!(decode_dji_status(&v1_frame).is_none());

        let decoded = decode_dji_status(&status).unwrap();
        assert_eq!(
            decoded.tx1,
            Some(DjiTxStatus {
                gauge: 1,
                charging: false
            })
        );
        assert_eq!(
            decoded.tx2,
            Some(DjiTxStatus {
                gauge: 1,
                charging: false
            })
        );

        // Construct gauge-4 charging single-TX frame just like `test_dji_winusb.py` line 154-156.
        let mut charging = tx2_off[..tx2_off.len() - 2].to_vec();
        charging[52 + 7] = (4 << 2) | 0x02;
        let charging = sign_dji_v2(charging);
        assert!(dji_crc_ok(&charging));
        let decoded_chg = decode_dji_status(&charging).unwrap();
        assert_eq!(
            decoded_chg.tx1,
            Some(DjiTxStatus {
                gauge: 4,
                charging: true
            })
        );
        assert_eq!(decoded_chg.tx2, None);

        assert_eq!(
            (0..=8).map(dji_gauge_to_percent).collect::<Vec<_>>(),
            vec![
                None,
                Some(100),
                Some(90),
                Some(75),
                Some(60),
                Some(35),
                Some(15),
                Some(5),
                None,
            ]
        );
    }

    #[test]
    fn dji_split_frames_reassembles_partial_chunks_and_skips_noise() {
        let status = decode_hex(DJI_STATUS_HEX);
        let tx2_off = decode_hex(DJI_TX2_OFF_HEX);

        let mut chunk1 = vec![0xFF, 0x55, 0x08, 0x04, 0x99]; // noise + short invalid len (< 14)
        chunk1.extend_from_slice(&status[..67]);
        let (frames1, rem1) = split_dji_frames(&chunk1);
        assert!(frames1.is_empty());
        assert_eq!(rem1, status[..67]);

        let mut chunk2 = rem1;
        chunk2.extend_from_slice(&status[67..]);
        chunk2.extend_from_slice(&tx2_off[..20]);
        let (frames2, rem2) = split_dji_frames(&chunk2);
        assert_eq!(frames2, vec![status]);
        assert_eq!(rem2, tx2_off[..20]);

        let mut chunk3 = rem2;
        chunk3.extend_from_slice(&tx2_off[20..]);
        let (frames3, rem3) = split_dji_frames(&chunk3);
        assert_eq!(frames3, vec![tx2_off]);
        assert!(rem3.is_empty());
    }

    #[test]
    fn dji_identity_records_and_single_vs_dual_slot_subkeys() {
        // Build a valid v2 identity push with tag 0x01 (fw + serial) and tag 0x06 (product) for RX, TX1, TX2.
        let mut raw = vec![
            0x55, 0, 0x04, 0x00, 0x5A, 0x02, 0, 0, 0, 0x5B, 0x03, 0x03, 0, 0,
        ];
        // Tag 0x01 for TX1: fw 1.2.3.4 (LE bytes [4, 3, 2, 1]) + 14-byte serial "DJITX1SERIAL\0\0"
        let mut fw_serial = vec![4, 3, 2, 1];
        fw_serial.extend_from_slice(b"DJITX1SERIAL\0\0");
        raw.extend_from_slice(&[0x01, 0x01, 0, 0, 0, fw_serial.len() as u8]);
        raw.extend_from_slice(&fw_serial);
        // Tag 0x06 for RX, TX1 ("DJI Mic Mini 2"), TX2 ("DJI Mic Mini")
        for (unit, prod) in [
            (0u8, &b"Wireless Mic Rx\0"[..]),
            (1u8, &b"DJI Mic Mini 2\0"[..]),
            (2u8, &b"DJI Mic Mini "[..]),
        ] {
            raw.extend_from_slice(&[0x06, unit, 0, 0, 0, prod.len() as u8]);
            raw.extend_from_slice(prod);
        }
        let identity_push = sign_dji_v2(raw);

        let tags = dji_record_tags(&identity_push);
        assert_eq!(tags, BTreeSet::from([0x01, 0x06]));
        let records = dji_identity_records(&identity_push);
        assert_eq!(
            records.get(&DjiUnit::Tx1),
            Some(&DjiIdentity {
                firmware: Some("1.2.3.4".into()),
                serial: Some("DJITX1SERIAL".into()),
                product: Some("DJI Mic Mini 2".into()),
            })
        );
        assert_eq!(
            records
                .get(&DjiUnit::Tx2)
                .and_then(|r| r.product.as_deref()),
            Some("DJI Mic Mini")
        );

        let t0 = Instant::now();
        let mut state = DjiStreamState::default();
        assert!(!state.accept_frame(&identity_push, t0));
        assert!(state.accept_frame(&decode_hex(DJI_STATUS_HEX), t0));

        // Both TX1 and TX2 online -> sub_keys are "tx1" and "tx2".
        let dual = state.readings_at(t0);
        assert_eq!(dual.len(), 2);
        assert_eq!(dual[0].sub_key, "tx1");
        assert_eq!(dual[0].name.as_deref(), Some("DJI Mic Mini 2 TX1"));
        assert_eq!(dual[0].kind, Some(Kind::Microphone));
        assert_eq!(dual[0].battery, Some(100));
        assert_eq!(dual[0].charging, Some(false));
        assert!(dual[0].approximate);
        assert_eq!(dual[1].sub_key, "tx2");
        assert_eq!(dual[1].name.as_deref(), Some("DJI Mic Mini TX2"));

        // Single TX online -> sub_key collapses to "" so physical ID stays `usb:<instance>`.
        let mut single_state = DjiStreamState::default();
        assert!(single_state.accept_frame(&decode_hex(DJI_TX2_OFF_HEX), t0));
        let single = single_state.readings_at(t0);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].sub_key, "");
        assert_eq!(single[0].name.as_deref(), Some("DJI Mic TX1"));
        assert!(single[0].approximate);
    }

    #[test]
    fn dji_grace_pushes_bad_crc_and_stale_expiration() {
        let status = decode_hex(DJI_STATUS_HEX);
        let tx2_off = decode_hex(DJI_TX2_OFF_HEX);

        let t5 = Instant::now();
        let t6 = t5 + Duration::from_secs(1);
        let mut state = DjiStreamState::default();

        assert!(state.accept_frame(&status, t5));

        // Bad CRC must never mutate timestamps or battery readings.
        let mut bad = status.clone();
        bad[60] ^= 1;
        assert!(!state.accept_frame(&bad, t6));
        assert_eq!(state.tx2.unwrap().observed, t5);

        // First two pushes missing TX2 bit stay within GRACE_PUSHES (3) without advancing TX2's timestamp.
        assert!(state.accept_frame(&tx2_off, t6));
        assert_eq!(state.tx2.unwrap().observed, t5);
        assert_eq!(state.tx2.unwrap().misses, 1);

        assert!(state.accept_frame(&tx2_off, t6));
        assert_eq!(state.tx2.unwrap().observed, t5);
        assert_eq!(state.tx2.unwrap().misses, 2);
        assert_eq!(state.readings_at(t6).len(), 2);

        // Third consecutive push without TX2 removes TX2 and collapses TX1 sub_key to "".
        assert!(state.accept_frame(&tx2_off, t6));
        assert!(state.tx2.is_none());
        assert_eq!(state.tx1.unwrap().observed, t6);
        let remaining = state.readings_at(t6);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].sub_key, "");

        // Still fresh at exact STALE_SECONDS boundary, dropped past STALE_SECONDS (8.01s).
        assert_eq!(state.readings_at(t6 + DJI_STALE_DURATION).len(), 1);
        assert!(
            state
                .readings_at(t6 + DJI_STALE_DURATION + Duration::from_millis(10))
                .is_empty()
        );
    }

    #[test]
    fn dji_mi06_child_selector_requires_unique_mi06() {
        let children = vec![
            (4, r"USB\VID_2CA3&PID_4011&MI_03\A_CHILD".to_owned()),
            (6, r"USB\VID_2CA3&PID_4011&MI_06\A_CHILD".to_owned()),
        ];
        assert_eq!(
            select_unique_dji_mi06_child(&children),
            Some((6, r"USB\VID_2CA3&PID_4011&MI_06\A_CHILD"))
        );

        let duplicate = vec![
            (6, r"USB\VID_2CA3&PID_4011&MI_06\A_1".to_owned()),
            (7, r"USB\VID_2CA3&PID_4011&MI_06\A_2".to_owned()),
        ];
        assert!(select_unique_dji_mi06_child(&duplicate).is_none());
    }
}
