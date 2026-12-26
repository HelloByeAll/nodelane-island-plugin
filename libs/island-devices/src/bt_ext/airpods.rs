//! AirPods / Beats Continuity (`0x004C`) 与 JoyBuds Plus (`0x05D6`) 共用的被动 BLE 监听器。
//!
//! 仅已连接且 PnP 确认型号的 Apple 耳机或在位的黑鲨接收器可启动监听。
//! Activates all WinRT objects
//! via `RoActivateInstance` / `windows::core::factory` without static `OnceLock` factory caches,
//! and disconnects all COM proxies via `CoDisconnectObject` before STA teardown and `FreeLibrary`.

use std::{
    collections::{BTreeSet, VecDeque},
    ffi::c_void,
    marker::PhantomData,
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::{
    Devices::{
        Bluetooth::{
            Advertisement::{
                BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
                BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEManufacturerData,
                BluetoothLEScanningMode,
            },
            BluetoothAddressType, BluetoothLEDevice, IBluetoothLEDeviceStatics2,
        },
        Enumeration::DeviceInformation,
    },
    Foundation::{IPropertyValue, TypedEventHandler},
    Storage::Streams::IBuffer,
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
                SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
                SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW,
            },
            Properties::{DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID, DEVPROPTYPE},
        },
        Foundation::{
            DEVPROPKEY, E_BOUNDS, E_NOINTERFACE, E_POINTER, E_UNEXPECTED, ERROR_NO_MORE_ITEMS, S_OK,
        },
        System::{
            Com::CoDisconnectObject,
            Threading::{INFINITE, ResetEvent},
            WinRT::{IBufferByteAccess, RoActivateInstance},
        },
    },
    core::{
        Error, GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, Result,
        RuntimeName, RuntimeType, Type, factory, imp::RefCount,
    },
};

use super::{BtDeviceOverride, Overrides, joybuds};
use crate::{
    apartment::{Event, Mta, Worker, completion, dispatch_until},
    battery::{Batch, endpoint_mac},
    model::{Device, DeviceParts, PartBattery},
};

const APPLE_COMPANY_ID: u16 = 0x004C;
const PROXIMITY_PAIRING_KIND: u8 = 0x07;
const PROXIMITY_PAIRING_LEN: usize = 25;
const PAIRING_STATUS_PREFIX: u8 = 0x01;

/// Continuity battery observations expire after 3 minutes without refresh.
const FRESH_FOR: Duration = Duration::from_secs(180);
const SIDE_KEEP: Duration = Duration::from_secs(60);
/// Backoff before retrying watcher startup if Bluetooth radio or WinRT rejected `Start()`.
const WATCHER_RETRY_BACKOFF: Duration = Duration::from_secs(10);
/// 只缓存已排除的地址；仅配对经典蓝牙的 Pro 需要在下次刷新重新检查广播。
const REJECTED_RPA_TTL: Duration = Duration::from_secs(60);
const NEARBY_WINDOW: Duration = Duration::from_secs(10);

const WATCHER_START_MAX_MS: u32 = 2000;
const INITIAL_LISTEN_MS: u32 = 250;
const RESOLVE_TIMEOUT_MS: u32 = 1500;
const STOP_DRAIN_MS: u32 = 60;
const THREAD_JOIN_TIMEOUT: Duration = Duration::from_millis(120);

const MAX_CACHED_RPAS_PER_GROUP: usize = 8;
const MAX_UNRESOLVED_QUEUE: usize = 8;
const MAX_REJECTED_RPAS: usize = 64;

const BASE_CONTAINER: GUID = GUID::from_u128(0x00000000_0000_0000_ffff_ffffffffffff);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Battery {
    percent: u8,
    charging: bool,
    in_case: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Batteries {
    left: Option<Battery>,
    right: Option<Battery>,
    case: Option<Battery>,
    headset: Option<Battery>,
}

impl Batteries {
    fn has_any(self) -> bool {
        self.left.is_some() || self.right.is_some() || self.case.is_some() || self.headset.is_some()
    }

    fn slots(&mut self) -> [&mut Option<Battery>; 3] {
        [&mut self.left, &mut self.right, &mut self.case]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Advertisement {
    model: u16,
    batteries: Batteries,
}

/// AirPods Max 和单电池 Beats 共用一个电量字段。
fn is_headset(model: u16) -> bool {
    matches!(
        model,
        0x200a
            | 0x201f
            | 0x202d
            | 0x2003
            | 0x2005
            | 0x2006
            | 0x2009
            | 0x200c
            | 0x200d
            | 0x2010
            | 0x2017
            | 0x2025
    )
}

fn is_pro(model: u16) -> bool {
    matches!(model, 0x200e | 0x2014 | 0x2024 | 0x2027)
}

/// Supported Apple AirPods model PIDs (`0x2002..=0x2036`):
/// - `0x2002`: AirPods (1st gen)
/// - `0x200a`: AirPods Max (Lightning)
/// - `0x200e`: AirPods Pro (1st gen)
/// - `0x200f`: AirPods (2nd gen)
/// - `0x2013`: AirPods (3rd gen)
/// - `0x2014`: AirPods Pro (2nd gen, Lightning)
/// - `0x2019`: AirPods 4
/// - `0x201b`: AirPods 4 (ANC)
/// - `0x201f`: AirPods Max (USB-C, code A)
/// - `0x2024`: AirPods Pro (2nd gen, USB-C)
/// - `0x2027`: AirPods Pro (3rd gen)
/// - `0x202d`: AirPods Max (USB-C, code B)
/// - `0x2030`, `0x2036`: AirPods (5th gen)
fn supports_model(model: u16) -> bool {
    is_headset(model)
        || is_pro(model)
        // Powerbeats Pro、Studio Buds / Buds +、Fit Pro、Solo Buds。
        || matches!(model, 0x200b | 0x2011 | 0x2012 | 0x2016 | 0x2026)
        || matches!(
            model,
            0x2002 | 0x200f | 0x2013 | 0x2019 | 0x201b | 0x2030 | 0x2036
        )
}

/// AirPods Max USB-C (`0x201f`/`0x202d`) and next-gen AirPods (`0x2030`/`0x2036`) each use
/// two equivalent model codes across Classic SDP and Continuity BLE broadcasts.
fn same_model(first: u16, second: u16) -> bool {
    first == second
        || matches!(
            (first, second),
            (0x201f | 0x202d, 0x201f | 0x202d) | (0x2030 | 0x2036, 0x2030 | 0x2036)
        )
}

fn level(step: u8, charging: bool) -> Option<Battery> {
    (step <= 10).then_some(Battery {
        percent: step * 10,
        charging,
        in_case: false,
    })
}

/// Parse an Apple (`0x004C`) manufacturer-specific Continuity TLV buffer (with the 2-byte
/// company ID already removed by WinRT `BluetoothLEManufacturerData`).
fn parse(mut data: &[u8]) -> Option<Advertisement> {
    while let [kind, length, rest @ ..] = data {
        let (body, remaining) = rest.split_at_checked(usize::from(*length))?;
        if *kind == PROXIMITY_PAIRING_KIND {
            return parse_pairing(body);
        }
        data = remaining;
    }
    None
}

fn parse_pairing(body: &[u8]) -> Option<Advertisement> {
    // Public Continuity Proximity Pairing layout (PoPETs 2020/1, Celosia & Cunche, Fig. 5):
    // reads only public model ID, broadcast side flag, 10%-step levels, and charging flags.
    if body.len() != PROXIMITY_PAIRING_LEN || body[0] != PAIRING_STATUS_PREFIX {
        return None;
    }
    let model = u16::from_le_bytes([body[1], body[2]]);
    if !supports_model(model) {
        return None;
    }

    let earbud_levels = body[4];
    let charging_and_case_level = body[5];
    let mut first = level(earbud_levels & 0x0f, charging_and_case_level & 0x10 != 0);
    let mut second = level(earbud_levels >> 4, charging_and_case_level & 0x20 != 0);
    let batteries = if is_headset(model) {
        // 单电池也可能用高半字节，电量与充电位须取自同一侧。
        let headset = match earbud_levels & 0x0f {
            0 | 15 => second.filter(|b| b.percent != 0).or(first),
            _ => first,
        };
        Batteries {
            headset,
            ..Batteries::default()
        }
    } else {
        let case = level(
            charging_and_case_level & 0x0f,
            charging_and_case_level & 0x40 != 0,
        );
        // 入盒标记按广播主从排列；未充电时另需盒电量有效、无对应入耳标记。
        for (slot, mask, docked) in [(&mut first, 0x06, 0x04), (&mut second, 0x48, 0x40)] {
            if let Some(b) = slot {
                b.in_case = b.charging || (case.is_some() && body[3] & mask == docked);
            }
        }
        // Low nibble describes the broadcasting earbud; bit 0x20 of body[3] is 1 when Left broadcasts.
        let (left, right) = if body[3] & 0x20 != 0 {
            (first, second)
        } else {
            (second, first)
        };
        Batteries {
            left,
            right,
            case,
            headset: None,
        }
    };
    Some(Advertisement { model, batteries })
}

fn to_override(batteries: Batteries) -> Option<BtDeviceOverride> {
    if let Some(headset) = batteries.headset {
        return Some(BtDeviceOverride {
            battery: Some(headset.percent),
            charging: Some(headset.charging),
            approximate: true,
            parts: None,
        });
    }
    let to_part = |b: Option<Battery>| {
        b.map(|b| PartBattery {
            battery: b.percent,
            charging: Some(b.charging),
        })
    };
    let parts = DeviceParts {
        left: to_part(batteries.left),
        right: to_part(batteries.right),
        case: to_part(batteries.case),
    };
    // 总电量先看盒外耳机；均已收起时用盒，盒无读数才回退到耳机。
    let buds = batteries.left.into_iter().chain(batteries.right);
    let selected = buds
        .clone()
        .filter(|b| !b.in_case)
        .min_by_key(|b| b.percent)
        .or(batteries.case)
        .or_else(|| buds.min_by_key(|b| b.percent))?;
    Some(BtDeviceOverride {
        battery: Some(selected.percent),
        charging: Some(selected.charging),
        approximate: true,
        parts: Some(parts),
    })
}

fn is_fresh(observed: Instant, now: Instant) -> bool {
    now.saturating_duration_since(observed) <= FRESH_FOR
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BtTransport {
    Classic,
    Ble,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PnpNode {
    transport: BtTransport,
    address: String,
    container: Option<String>,
    airpods_model: Option<u16>,
}

fn normalize_address(value: &str) -> Option<String> {
    let cleaned: String = value.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    (cleaned.len() == 12
        && cleaned.bytes().all(|b| b.is_ascii_hexdigit())
        && cleaned != "000000000000")
        .then(|| cleaned.to_ascii_uppercase())
}

fn pnp_address(instance: &str) -> Option<String> {
    let upper = instance.to_ascii_uppercase();
    let mut parts = upper.split('\\');
    let (bus, hardware, tail) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let remote = match bus {
        "BTHENUM" | "BTHLE" if hardware.starts_with("DEV_") => &hardware[4..],
        "BTHLE" if hardware.starts_with("DEVICE_") => &hardware[7..],
        "BTHLEDEVICE" if hardware.starts_with('{') => hardware.rsplit_once('_')?.1,
        "BTHENUM" if hardware.starts_with('{') => {
            let after_amp = tail.rsplit_once('&')?.1;
            let (address, suffix) = after_amp.split_once("_C")?;
            if suffix.len() != 8 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            address
        }
        _ => return None,
    };
    if remote.len() != 12 {
        return None;
    }
    normalize_address(remote)
}

fn airpods_pnp_model(instance: &str) -> Option<u16> {
    let upper = instance.to_ascii_uppercase();
    let mut parts = upper.split('\\');
    let (bus, hardware) = (parts.next()?, parts.next()?);
    // Allow optional instance tail (`bus\hardware\tail`) or bare hardware ID (`bus\hardware`).
    if parts.count() > 1 || !hardware.starts_with('{') || !hardware.contains('}') {
        return None;
    }
    // 0001 (BTHENUM) / 01 (BTHLEDEVICE) is Bluetooth SIG Vendor ID source; 004C is Apple.
    let marker = match bus {
        "BTHENUM" => "_VID&0001004C_PID&",
        "BTHLEDEVICE" => "_VID&01004C_PID&",
        _ => return None,
    };
    let (_, after_pid) = hardware.split_once(marker)?;
    let pid_hex = after_pid.get(..4)?;
    if !pid_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if after_pid
        .as_bytes()
        .get(4)
        .is_some_and(|b| *b != b'_' && *b != b'&')
    {
        return None;
    }
    u16::from_str_radix(pid_hex, 16)
        .ok()
        .filter(|&id| supports_model(id))
}

struct PnpDeviceSet(HDEVINFO);

impl Drop for PnpDeviceSet {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `SetupDiGetClassDevsW` and is destroyed once here.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn read_pnp_guid(bytes: &[u8]) -> Option<GUID> {
    let data: [u8; 16] = bytes.get(..16)?.try_into().ok()?;
    let guid = GUID::from_values(
        u32::from_le_bytes(data[0..4].try_into().ok()?),
        u16::from_le_bytes(data[4..6].try_into().ok()?),
        u16::from_le_bytes(data[6..8].try_into().ok()?),
        data[8..16].try_into().ok()?,
    );
    (guid != GUID::zeroed() && guid != BASE_CONTAINER).then_some(guid)
}

fn read_pnp_property(
    set: HDEVINFO,
    info: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    buf: &mut [u8],
) -> Option<(DEVPROPTYPE, usize)> {
    let mut ty = DEVPROPTYPE::default();
    let mut required = 0u32;
    // SAFETY: `set` and `info` come from active enumeration; `buf` is writable for `buf.len()` bytes.
    unsafe {
        SetupDiGetDevicePropertyW(set, info, key, &mut ty, Some(buf), Some(&mut required), 0)
    }
    .ok()?;
    let len = required as usize;
    (len <= buf.len()).then_some((ty, len))
}

fn scan_pnp_nodes(batch: &Batch) -> Option<Vec<PnpNode>> {
    // SAFETY: Enumerates present PnP device nodes; returned list is owned by `PnpDeviceSet`.
    let set = unsafe {
        SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT)
    }
    .ok()?;
    if set.is_invalid() {
        return None;
    }
    let set = PnpDeviceSet(set);
    let mut nodes = Vec::new();
    let mut index = 0u32;
    loop {
        batch.remaining()?;
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `set.0` is live and `info.cbSize` is initialized.
        match unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut info) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) => break,
            Err(_) => return None,
        }
        index += 1;

        let mut id_buf = [0u16; 512];
        let mut required = 0u32;
        // SAFETY: `id_buf` is writable and sized in UTF-16 code units.
        if unsafe {
            SetupDiGetDeviceInstanceIdW(set.0, &info, Some(&mut id_buf), Some(&mut required))
        }
        .is_err()
        {
            continue;
        }
        let used = (required as usize).saturating_sub(1).min(id_buf.len());
        let instance = String::from_utf16_lossy(&id_buf[..used]);
        let instance = instance.split('\0').next().unwrap_or_default();
        let upper = instance.to_ascii_uppercase();
        let transport = if upper.starts_with("BTHENUM\\") {
            BtTransport::Classic
        } else if upper.starts_with("BTHLE\\") || upper.starts_with("BTHLEDEVICE\\") {
            BtTransport::Ble
        } else {
            continue;
        };
        let Some(address) = pnp_address(&upper) else {
            continue;
        };
        let mut guid_buf = [0u8; 32];
        let container = read_pnp_property(set.0, &info, &DEVPKEY_Device_ContainerId, &mut guid_buf)
            .filter(|(ty, _)| *ty == DEVPROP_TYPE_GUID)
            .and_then(|(_, len)| read_pnp_guid(&guid_buf[..len]))
            .map(|g| format!("{g:?}").to_ascii_uppercase());
        let airpods_model = airpods_pnp_model(&upper);
        nodes.push(PnpNode {
            transport,
            address,
            container,
            airpods_model,
        });
    }
    Some(nodes)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PairedAirPods {
    /// Uppercase `dev.id` (container GUID or fallback endpoint ID).
    key: String,
    model: u16,
    /// Verified `(48-bit address, BluetoothAddressType)` pairs for direct O(1) advertisement routing.
    addresses: Vec<(u64, BluetoothAddressType)>,
    /// Uppercase 12-hex paired MACs (Classic + BLE) belonging to this physical device container.
    paired_macs: BTreeSet<String>,
}

impl PairedAirPods {
    fn from_device(dev: &Device, nodes: &[PnpNode]) -> Option<Self> {
        if !dev.connected || !dev.bluetooth {
            return None;
        }
        let key = dev.id.to_ascii_uppercase();
        let key_is_guid = GUID::try_from(key.as_str()).is_ok();

        let mut paired_macs: BTreeSet<String> = dev
            .macs
            .iter()
            .filter_map(|m| normalize_address(m.as_str()))
            .collect();
        if let Some(mac) = endpoint_mac(&dev.id) {
            paired_macs.insert(mac);
        }
        for node in nodes {
            if node.container.as_deref() == Some(key.as_str()) {
                paired_macs.insert(node.address.clone());
            }
        }

        // Cross-node correlation requires either matching container ID or an unconflicted child
        // service node sharing a verified MAC of this container.
        let matching_nodes: Vec<&PnpNode> = nodes
            .iter()
            .filter(|node| match node.container.as_deref() {
                Some(c) if c == key => true,
                Some(_) if key_is_guid => false,
                _ => paired_macs.contains(&node.address),
            })
            .collect();

        let mut models = matching_nodes.iter().filter_map(|n| n.airpods_model);
        let model = models.next()?;
        if !models.all(|other| same_model(model, other)) {
            return None;
        }

        let mut classic_macs = BTreeSet::new();
        for node in &matching_nodes {
            paired_macs.insert(node.address.clone());
            if node.transport == BtTransport::Classic {
                classic_macs.insert(node.address.as_str());
            }
        }

        let mut addresses = Vec::new();
        for mac in &classic_macs {
            if let Ok(addr) = u64::from_str_radix(mac, 16) {
                addresses.push((addr, BluetoothAddressType::Public));
            }
        }
        for mac in &paired_macs {
            if !classic_macs.contains(mac.as_str())
                && let Ok(addr) = u64::from_str_radix(mac, 16)
            {
                addresses.push((addr, BluetoothAddressType::Random));
            }
        }
        addresses.sort_unstable_by_key(|(addr, kind)| (*addr, kind.0));
        addresses.dedup();

        (!addresses.is_empty() || !paired_macs.is_empty()).then_some(Self {
            key,
            model,
            addresses,
            paired_macs,
        })
    }

    fn with_verified_rpas(&self, rpas: &VecDeque<u64>) -> Self {
        let mut cloned = self.clone();
        for &rpa in rpas {
            cloned.addresses.push((rpa, BluetoothAddressType::Random));
        }
        cloned
            .addresses
            .sort_unstable_by_key(|(addr, kind)| (*addr, kind.0));
        cloned.addresses.dedup();
        cloned
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Known(usize),
    Resolve,
}

fn is_resolvable_address(address: u64, kind: BluetoothAddressType) -> bool {
    // BLE Core Spec Vol 6 Part B 1.3.2.2: 48-bit Resolvable Private Address has top bits 47..46 == 0b01.
    address <= 0xFFFF_FFFF_FFFF && kind == BluetoothAddressType::Random && (address >> 46) == 1
}

fn address_route(
    groups: &[PairedAirPods],
    address: u64,
    kind: BluetoothAddressType,
) -> Option<Route> {
    let mut matching = groups
        .iter()
        .enumerate()
        .filter(|(_, group)| group.addresses.contains(&(address, kind)));
    match (matching.next(), matching.next()) {
        (Some((index, _)), None) => Some(Route::Known(index)),
        (None, None)
            if is_resolvable_address(address, kind)
                && groups.iter().any(|group| !group.paired_macs.is_empty()) =>
        {
            Some(Route::Resolve)
        }
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ResolvedBleIdentity {
    aep_id: String,
    mac: Option<String>,
    container: Option<String>,
}

fn resolved_group(
    groups: &[PairedAirPods],
    identity: &ResolvedBleIdentity,
    model: u16,
) -> Option<usize> {
    let mut matching = groups.iter().enumerate().filter(|(_, group)| {
        if !same_model(group.model, model) {
            return false;
        }
        if let Some(container) = &identity.container
            && group.key.eq_ignore_ascii_case(container)
        {
            return true;
        }
        if group.key.eq_ignore_ascii_case(&identity.aep_id) {
            return true;
        }
        identity
            .mac
            .as_ref()
            .is_some_and(|mac| group.paired_macs.contains(mac))
    });
    let (index, _) = matching.next()?;
    matching.next().is_none().then_some(index)
}

#[derive(Clone, Copy, Debug)]
struct Observation {
    address: u64,
    model: u16,
    batteries: Batteries,
    observed: Instant,
    close_packets: u8,
    // 只给历史补齐的槽保留原始时刻，防止另一只耳机反复广播延长旧值寿命。
    carried: [Option<Instant>; 3],
}

impl Observation {
    fn current(mut self, now: Instant) -> Batteries {
        for (slot, at) in self.batteries.slots().into_iter().zip(self.carried) {
            if at.is_some_and(|t| now.saturating_duration_since(t) > SIDE_KEEP) {
                *slot = None;
            }
        }
        self.batteries
    }
}

// Windows 只配对经典蓝牙时，Pro 的轮换广播地址通常没有独立的 LE 配对记录。
// 仅允许一副已连接、由 PnP 确认型号且没有已知 LE 地址的 Pro 使用近场读数。
fn classic_pro_only(groups: &[PairedAirPods], model: u16) -> Option<&PairedAirPods> {
    let [group] = groups else { return None };
    (group.model == model
        && is_pro(model)
        && matches!(
            group.addresses.as_slice(),
            [(_, BluetoothAddressType::Public)]
        ))
    .then_some(group)
}

// shortcut: 信号强度不能证明归属，出现多个同型号广播源时放弃；有配对地址时只走精确匹配。
fn unique_nearby_address(pending: &[Observation], now: Instant) -> Option<u64> {
    let mut recent = pending
        .iter()
        .filter(|obs| now.saturating_duration_since(obs.observed) <= NEARBY_WINDOW);
    let candidate = recent.next()?;
    (candidate.close_packets >= 2 && recent.next().is_none()).then_some(candidate.address)
}

fn record_latest(slot: &mut Option<Observation>, mut observation: Observation) {
    if let Some(prev) = slot {
        if observation.observed < prev.observed {
            return;
        }
        // 此处只处理路由到同一个已验证设备的广播，未确认身份的近场帧不拼接。
        let old = prev.batteries.slots();
        for (i, part) in observation.batteries.slots().into_iter().enumerate() {
            if part.is_none() && old[i].is_some() {
                *part = *old[i];
                observation.carried[i] = Some(prev.carried[i].unwrap_or(prev.observed));
            }
        }
    }
    *slot = Some(observation);
}

struct SharedInbox {
    groups: Vec<PairedAirPods>,
    matched: Vec<Option<Observation>>,
    unresolved: VecDeque<Observation>,
    rejected_rpas: VecDeque<(u64, Instant)>,
    joybuds: joybuds::Nearby,
}

impl SharedInbox {
    fn new(groups: Vec<PairedAirPods>) -> Self {
        let count = groups.len();
        Self {
            groups,
            matched: vec![None; count],
            unresolved: VecDeque::new(),
            rejected_rpas: VecDeque::new(),
            joybuds: joybuds::Nearby::default(),
        }
    }

    fn is_rejected(&mut self, address: u64, now: Instant) -> bool {
        while self
            .rejected_rpas
            .front()
            .is_some_and(|&(_, at)| now.saturating_duration_since(at) > REJECTED_RPA_TTL)
        {
            self.rejected_rpas.pop_front();
        }
        self.rejected_rpas.iter().any(|&(addr, _)| addr == address)
    }

    fn reject_rpa(&mut self, address: u64, now: Instant) {
        self.rejected_rpas.retain(|&(addr, _)| addr != address);
        if self.rejected_rpas.len() >= MAX_REJECTED_RPAS {
            self.rejected_rpas.pop_front();
        }
        self.rejected_rpas.push_back((address, now));
    }

    fn record_incoming(&mut self, mut obs: Observation, addr_type: BluetoothAddressType) -> bool {
        if addr_type == BluetoothAddressType::Random && self.is_rejected(obs.address, obs.observed)
        {
            return false;
        }
        let Some(route) = address_route(&self.groups, obs.address, addr_type) else {
            return false;
        };
        match route {
            Route::Known(idx) => {
                if !same_model(self.groups[idx].model, obs.model) {
                    return false;
                }
                record_latest(&mut self.matched[idx], obs);
                true
            }
            Route::Resolve => {
                let any_candidate = self
                    .groups
                    .iter()
                    .any(|g| !g.paired_macs.is_empty() && same_model(g.model, obs.model));
                if !any_candidate {
                    return false;
                }
                if let Some(existing) = self
                    .unresolved
                    .iter_mut()
                    .find(|item| item.address == obs.address)
                {
                    if obs.observed > existing.observed {
                        if obs.close_packets > 0
                            && existing.close_packets > 0
                            && obs.model == existing.model
                            && obs.observed.duration_since(existing.observed) <= NEARBY_WINDOW
                        {
                            obs.close_packets = 2;
                        }
                        *existing = obs;
                    }
                } else {
                    if self.unresolved.len() >= MAX_UNRESOLVED_QUEUE {
                        self.unresolved.pop_front();
                    }
                    self.unresolved.push_back(obs);
                }
                true
            }
        }
    }

    fn sync_groups(&mut self, next_groups: &[PairedAirPods]) {
        if self.groups == next_groups {
            return;
        }
        let mut next_matched = Vec::with_capacity(next_groups.len());
        for next in next_groups {
            let carried = self
                .groups
                .iter()
                .zip(&mut self.matched)
                .find(|(old, _)| old.key == next.key && same_model(old.model, next.model))
                .and_then(|(_, slot)| slot.take());
            next_matched.push(carried);
        }
        // 连接对象变化后，旧的未确认广播不能用于新耳机的近场判断。
        while let Some(obs) = self.unresolved.pop_front() {
            if let Some(Route::Known(idx)) =
                address_route(next_groups, obs.address, BluetoothAddressType::Random)
                && same_model(next_groups[idx].model, obs.model)
            {
                record_latest(&mut next_matched[idx], obs);
            }
        }
        self.groups = next_groups.to_vec();
        self.matched = next_matched;
    }

    fn take_pending(&mut self) -> (Vec<Option<Observation>>, Vec<Observation>) {
        let matched = self.matched.iter_mut().map(Option::take).collect();
        let unresolved = self.unresolved.drain(..).collect();
        (matched, unresolved)
    }

    fn ready(&self) -> bool {
        // 初次刷新若只收到一帧近场广播，在原有等待预算内给第二帧留出时间。
        self.matched.iter().any(Option::is_some)
            || self.unresolved.iter().any(|obs| {
                obs.close_packets != 1 || classic_pro_only(&self.groups, obs.model).is_none()
            })
    }
}

// Non-agile WinRT TypedEventHandler exposing only IUnknown and its delegate IID (never IAgileObject),
// so COM marshals Invoke and final Release onto the private watcher STA and CoDisconnectObject severs
// all outstanding proxies cleanly before RoUninitialize and FreeLibraryAndExitThread.
#[repr(C)]
struct BleDelegateVtable<A> {
    base: IUnknown_Vtbl,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, A) -> HRESULT,
}

#[repr(C)]
struct BleDelegate<I, A: 'static, F> {
    vtable: &'static BleDelegateVtable<A>,
    refs: RefCount,
    call: F,
    interface: PhantomData<I>,
}

impl<I: Interface, A: 'static, F: Fn(A) -> Result<()>> BleDelegate<I, A, F> {
    const VTABLE: BleDelegateVtable<A> = BleDelegateVtable {
        base: IUnknown_Vtbl {
            QueryInterface: Self::query,
            AddRef: Self::retain,
            Release: Self::release,
        },
        invoke: Self::invoke,
    };

    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if iid.is_null() || out.is_null() {
            return E_POINTER;
        }
        // SAFETY: COM supplies valid IID/output pointers and a live reference to `this`.
        unsafe {
            if *iid == I::IID || *iid == IUnknown::IID {
                *out = this;
                Self::retain(this);
                S_OK
            } else {
                *out = ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn retain(this: *mut c_void) -> u32 {
        // SAFETY: COM holds a live reference and `vtable` is the first field of `Self`.
        unsafe { (*this.cast::<Self>()).refs.add_ref() }
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: Each COM owner releases one reference; only the final release frees the Box.
        unsafe {
            let remaining = (*this.cast::<Self>()).refs.release();
            if remaining == 0 {
                drop(Box::from_raw(this.cast::<Self>()));
            }
            remaining
        }
    }

    unsafe extern "system" fn invoke(this: *mut c_void, _: *mut c_void, arg: A) -> HRESULT {
        catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Event source holds a reference across Invoke; constructor pairs `A` with `I`.
            unsafe { ((*this.cast::<Self>()).call)(arg).into() }
        }))
        .unwrap_or(E_UNEXPECTED)
    }

    unsafe fn into_interface(call: F) -> I {
        let delegate = Box::new(Self {
            vtable: &Self::VTABLE,
            refs: RefCount::new(1),
            call,
            interface: PhantomData,
        });
        // SAFETY: Caller paired the matching WinRT Invoke ABI; transfers initial refcount of 1.
        unsafe { I::from_raw(Box::into_raw(delegate).cast()) }
    }
}

fn watcher_handler<T: Interface + RuntimeType>(
    call: impl Fn(Option<&T>) -> Result<()> + Send + Sync + 'static,
) -> TypedEventHandler<BluetoothLEAdvertisementWatcher, T> {
    // SAFETY: TypedEventHandler<BluetoothLEAdvertisementWatcher, T>::Invoke receives two raw
    // interface pointers; COM borrows the second pointer (possibly null) across Invoke.
    unsafe { BleDelegate::into_interface(move |arg: *mut c_void| call(T::from_raw_borrowed(&arg))) }
}

fn activate_watcher(company: Option<u16>) -> Result<BluetoothLEAdvertisementWatcher> {
    // Activate directly via RoActivateInstance rather than projected `::new()` so no static
    // FactoryCache survives across RoUninitialize and subsequent plugin DLL reloads.
    // SAFETY: Called on an initialized WinRT STA with a live HSTRING class name.
    let watcher: BluetoothLEAdvertisementWatcher =
        unsafe { RoActivateInstance(&HSTRING::from(BluetoothLEAdvertisementWatcher::NAME)) }?
            .cast()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Passive)?;

    // 两种设备同时在线时，两个厂商条件不能作为同一帧的联合过滤器，改由回调按公司号分流。
    let Some(company) = company else {
        return Ok(watcher);
    };
    // SAFETY: Called on an initialized WinRT STA with a live HSTRING class name.
    let mfg: BluetoothLEManufacturerData =
        unsafe { RoActivateInstance(&HSTRING::from(BluetoothLEManufacturerData::NAME)) }?.cast()?;
    mfg.SetCompanyId(company)?;
    watcher
        .AdvertisementFilter()?
        .Advertisement()?
        .ManufacturerData()?
        .Append(&mfg)?;
    Ok(watcher)
}

fn read_ibuffer_bytes(buffer: &IBuffer, out: &mut [u8]) -> Option<usize> {
    let len = buffer.Length().ok()? as usize;
    if len == 0 || len > out.len() {
        return None;
    }
    let access: IBufferByteAccess = buffer.cast().ok()?;
    // SAFETY: `access` is queried from `buffer`, which remains alive across the copy;
    // `Buffer()` returns the backing byte pointer valid for at least `Length()` bytes.
    let ptr = unsafe { access.Buffer().ok()? };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` is non-null and valid for `len` bytes (`len <= out.len()`),
    // and does not overlap stack slice `out`.
    unsafe {
        ptr::copy_nonoverlapping(ptr, out.as_mut_ptr(), len);
    }
    Some(len)
}

fn handle_received_advertisement(
    inbox: &Mutex<SharedInbox>,
    packet_event: &Event,
    company: Option<u16>,
    args: &BluetoothLEAdvertisementReceivedEventArgs,
) {
    let Ok(adv) = args.Advertisement() else {
        return;
    };
    let Ok(sections) = adv.ManufacturerData() else {
        return;
    };
    let Ok(count) = sections.Size() else {
        return;
    };
    if count == 0 {
        return;
    }

    let mut buf = [0u8; 256];
    let mut parsed = None;
    for i in 0..count {
        let Ok(section) = sections.GetAt(i) else {
            continue;
        };
        let Ok(id @ (APPLE_COMPANY_ID | joybuds::COMPANY)) = section.CompanyId() else {
            continue;
        };
        if company.is_some_and(|filter| filter != id) {
            continue;
        }
        let Ok(buffer) = section.Data() else {
            continue;
        };
        let Some(len) = read_ibuffer_bytes(&buffer, &mut buf) else {
            continue;
        };
        if id == joybuds::COMPANY {
            // 黑鲨包只按近场信号和载荷分组，不能进入 Apple 地址解析或配对查询。
            if let Ok(rssi) = args.RawSignalStrengthInDBm()
                && let Ok(mut state) = inbox.lock()
            {
                let now = Instant::now();
                state.joybuds.observe(&buf[..len], rssi, now);
                if state.joybuds.reading(now).is_some() {
                    let _ = packet_event.signal();
                }
            }
            continue;
        }
        if let Some(msg) = parse(&buf[..len])
            && msg.batteries.has_any()
        {
            parsed = Some(msg);
            break;
        }
    }
    let Some(message) = parsed else {
        return;
    };
    let (Ok(address), Ok(addr_type)) = (args.BluetoothAddress(), args.BluetoothAddressType())
    else {
        return;
    };

    let observation = Observation {
        address,
        model: message.model,
        batteries: message.batteries,
        observed: Instant::now(),
        carried: [None; 3],
        // 至少两次近距离广播，忽略 Windows 的无效 RSSI（-127 或 0）。
        close_packets: u8::from(
            args.RawSignalStrengthInDBm()
                .is_ok_and(|v| (-65..0).contains(&v)),
        ),
    };
    let ready = inbox
        .lock()
        .map(|mut state| state.record_incoming(observation, addr_type) && state.ready())
        .unwrap_or(false);
    if ready {
        let _ = packet_event.signal();
    }
}

struct WatcherRegistration {
    watcher: BluetoothLEAdvertisementWatcher,
    stopped: Event,
    received_binding: Option<(i64, IUnknown)>,
    stopped_binding: Option<(i64, IUnknown)>,
}

impl WatcherRegistration {
    fn new(
        inbox: Arc<Mutex<SharedInbox>>,
        packet_event: Event,
        aborted: Arc<AtomicBool>,
        company: Option<u16>,
    ) -> Result<Self> {
        let watcher = activate_watcher(company)?;
        let stopped = Event::new()?;
        let mut reg = Self {
            watcher,
            stopped: stopped.clone(),
            received_binding: None,
            stopped_binding: None,
        };

        let on_received = watcher_handler(
            move |args: Option<&BluetoothLEAdvertisementReceivedEventArgs>| {
                let args = args.ok_or_else(|| Error::from(E_POINTER))?;
                handle_received_advertisement(&inbox, &packet_event, company, args);
                Ok(())
            },
        );
        let received_identity: IUnknown = on_received.cast()?;
        let received_token = reg.watcher.Received(&on_received)?;
        reg.received_binding = Some((received_token, received_identity));

        let on_stopped = watcher_handler(
            move |_: Option<&BluetoothLEAdvertisementWatcherStoppedEventArgs>| {
                aborted.store(true, Ordering::Release);
                stopped.signal()
            },
        );
        let stopped_identity: IUnknown = on_stopped.cast()?;
        let stopped_token = reg.watcher.Stopped(&on_stopped)?;
        reg.stopped_binding = Some((stopped_token, stopped_identity));

        Ok(reg)
    }
}

impl Drop for WatcherRegistration {
    fn drop(&mut self) {
        if let Some((token, delegate)) = self.received_binding.take() {
            let _ = self.watcher.RemoveReceived(token);
            // SAFETY: Executed on the owning STA with a live local reference to the non-agile
            // delegate; disconnects outstanding COM proxies before final Release.
            let _ = unsafe { CoDisconnectObject(&delegate, None) };
        }
        if let Some((token, delegate)) = self.stopped_binding.take() {
            let _ = self.watcher.RemoveStopped(token);
            // SAFETY: Executed on the owning STA with a live local reference to the non-agile
            // delegate; disconnects outstanding COM proxies before final Release.
            let _ = unsafe { CoDisconnectObject(&delegate, None) };
        }
    }
}

struct WatcherSession {
    receiver: Option<String>,
    inbox: Arc<Mutex<SharedInbox>>,
    packet_event: Event,
    aborted: Arc<AtomicBool>,
    stop: Event,
    worker: Worker,
}

impl WatcherSession {
    fn start(groups: Vec<PairedAirPods>, receiver: Option<&str>, batch: &Batch) -> Result<Self> {
        let remaining = batch.remaining().ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let startup_ms = remaining.as_millis().min(u128::from(WATCHER_START_MAX_MS)) as u32;
        if startup_ms == 0 {
            return Err(Error::from(E_UNEXPECTED));
        }

        let company = match (groups.is_empty(), receiver) {
            (true, None) => return Err(Error::from(E_UNEXPECTED)),
            (true, Some(_)) => Some(joybuds::COMPANY),
            (false, None) => Some(APPLE_COMPANY_ID),
            (false, Some(_)) => None,
        };
        let mta = Mta::acquire()?;
        let inbox = Arc::new(Mutex::new(SharedInbox::new(groups)));
        let packet_event = Event::new()?;
        let aborted = Arc::new(AtomicBool::new(false));
        let stop = Event::new()?;
        let init_done = Event::new()?;

        let worker_inbox = inbox.clone();
        let worker_packet = packet_event.clone();
        let worker_aborted = aborted.clone();
        let worker_exit = stop.clone();
        let worker_init_done = init_done.clone();
        let (tx, rx) = mpsc::sync_channel(1);

        let worker = Worker::spawn(mta, move |initialized| {
            let mut reg = None;
            let result = initialized.and_then(|()| {
                let r =
                    WatcherRegistration::new(worker_inbox, worker_packet, worker_aborted, company)?;
                let started = r.watcher.Start();
                reg = Some(r);
                started
            });
            let ok = result.is_ok();
            let _ = tx.send(result);
            let _ = worker_init_done.signal();
            if ok {
                let _ = dispatch_until(&[worker_exit.handle()], INFINITE);
            }
            if let Some(r) = &reg
                && r.watcher.Stop().is_ok()
            {
                let _ = dispatch_until(&[r.stopped.handle()], STOP_DRAIN_MS);
            }
            drop(reg);
        })?;

        let session = Self {
            receiver: receiver.map(str::to_owned),
            inbox,
            packet_event,
            aborted,
            stop,
            worker,
        };

        match dispatch_until(&[batch.stop.handle(), init_done.handle()], startup_ms) {
            Ok(1) => match rx.try_recv() {
                Ok(Ok(())) => Ok(session),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(Error::from(E_UNEXPECTED)),
            },
            _ => Err(Error::from(E_UNEXPECTED)),
        }
    }

    fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::Acquire)
    }

    fn sync_groups(&self, groups: &[PairedAirPods]) {
        if let Ok(mut state) = self.inbox.lock() {
            state.sync_groups(groups);
        }
    }

    fn ready(&self) -> bool {
        self.inbox
            .lock()
            .is_ok_and(|mut s| s.ready() || s.joybuds.reading(Instant::now()).is_some())
    }

    fn take_pending(&self) -> (Vec<Option<Observation>>, Vec<Observation>) {
        self.inbox
            .lock()
            .map(|mut s| s.take_pending())
            .unwrap_or_default()
    }

    fn reject_rpa(&self, address: u64, now: Instant) {
        if let Ok(mut state) = self.inbox.lock() {
            state.reject_rpa(address, now);
        }
    }
}

impl Drop for WatcherSession {
    fn drop(&mut self) {
        let _ = self.stop.signal();
        self.worker.join(THREAD_JOIN_TIMEOUT);
    }
}

unsafe fn call_from_address_async<R: Interface>(
    statics: &IBluetoothLEDeviceStatics2,
    _signature: fn(u64, BluetoothAddressType) -> Result<R>,
    address: u64,
    kind: BluetoothAddressType,
) -> Result<R> {
    let mut result = ptr::null_mut();
    // SAFETY: `statics` is owned on this STA; pairs the projected signature with its vtable method.
    unsafe {
        (statics
            .vtable()
            .FromBluetoothAddressWithBluetoothAddressTypeAsync)(
            statics.as_raw(),
            address,
            kind,
            &mut result,
        )
        .ok()?;
        R::from_abi(result)
    }
}

fn guid_from_property_value(value: IPropertyValue) -> Option<GUID> {
    value.GetGuid().ok().or_else(|| {
        let text = value.GetString().ok()?.to_string_lossy();
        GUID::try_from(
            text.strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or(&text),
        )
        .ok()
    })
}

fn extract_info_container(info: &DeviceInformation) -> Option<String> {
    let props = info.Properties().ok()?;
    for key in [
        "System.Devices.Aep.ContainerId",
        "System.Devices.ContainerId",
    ] {
        let val = match props.Lookup(&HSTRING::from(key)) {
            Ok(v) => v.cast::<IPropertyValue>().ok(),
            Err(e) if matches!(e.code(), E_BOUNDS | E_POINTER | S_OK) => None,
            Err(_) => None,
        };
        if let Some(guid) = val.and_then(guid_from_property_value)
            && guid != GUID::zeroed()
            && guid != BASE_CONTAINER
        {
            return Some(format!("{guid:?}").to_ascii_uppercase());
        }
    }
    None
}

enum RpaResolution {
    Paired(ResolvedBleIdentity),
    NotPaired,
    Aborted,
}

fn resolve_rpa_paired_identity(address: u64, batch: &Batch) -> RpaResolution {
    let Some(remaining) = batch.remaining() else {
        return RpaResolution::Aborted;
    };
    let timeout_ms = remaining.as_millis().min(u128::from(RESOLVE_TIMEOUT_MS)) as u32;
    if timeout_ms == 0 {
        return RpaResolution::Aborted;
    }

    // Own the factory on this STA instead of using BluetoothLEDevice's static FactoryCache.
    let Ok(statics) = factory::<BluetoothLEDevice, IBluetoothLEDeviceStatics2>() else {
        return RpaResolution::Aborted;
    };
    // SAFETY: Both arguments refer to `FromBluetoothAddressWithBluetoothAddressTypeAsync`.
    let Ok(operation) = (unsafe {
        call_from_address_async(
            &statics,
            BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync,
            address,
            BluetoothAddressType::Random,
        )
    }) else {
        return RpaResolution::Aborted;
    };

    let Ok(done) = Event::new() else {
        let _ = operation.Close();
        return RpaResolution::Aborted;
    };
    // SAFETY: `SetCompleted` infers the exact `AsyncOperationCompletedHandler` for `operation`.
    let handler = unsafe { completion(done.clone()) };
    if operation.SetCompleted(Some(&handler)).is_err() {
        let _ = operation.Close();
        if let Ok(identity) = handler.cast::<IUnknown>() {
            // SAFETY: Disconnect unused delegate on its owning STA.
            let _ = unsafe { CoDisconnectObject(&identity, None) };
        }
        return RpaResolution::Aborted;
    }

    let outcome = match dispatch_until(&[batch.stop.handle(), done.handle()], timeout_ms) {
        Ok(1) => match operation.GetResults() {
            Ok(device) => {
                let resolved = (|| {
                    let info = device.DeviceInformation().ok()?;
                    if !info.Pairing().ok()?.IsPaired().ok()? {
                        return Some(RpaResolution::NotPaired);
                    }
                    let aep_id = info.Id().ok()?.to_string_lossy();
                    if aep_id.is_empty() {
                        return None;
                    }
                    let mac = endpoint_mac(&aep_id);
                    let container = extract_info_container(&info);
                    Some(RpaResolution::Paired(ResolvedBleIdentity {
                        aep_id,
                        mac,
                        container,
                    }))
                })();
                let _ = device.Close();
                // 无法读取配对信息不等于未配对，不能据此启用近场回退。
                resolved.unwrap_or(RpaResolution::Aborted)
            }
            // WinRT returns S_OK with a null result pointer when the RPA is unknown locally.
            Err(e) if e.code() == S_OK => RpaResolution::NotPaired,
            Err(_) => RpaResolution::Aborted,
        },
        _ => {
            let _ = operation.Cancel();
            let _ = dispatch_until(&[done.handle()], STOP_DRAIN_MS);
            RpaResolution::Aborted
        }
    };

    let _ = operation.Close();
    if let Ok(identity) = handler.cast::<IUnknown>() {
        // SAFETY: Disconnect completion delegate on its owning STA before dropping it.
        let _ = unsafe { CoDisconnectObject(&identity, None) };
    }
    outcome
}

struct TrackedAirPods {
    base_group: PairedAirPods,
    verified_rpas: VecDeque<u64>,
    reading: Option<Observation>,
}

impl TrackedAirPods {
    fn effective_group(&self) -> PairedAirPods {
        self.base_group.with_verified_rpas(&self.verified_rpas)
    }

    fn remember_rpa(&mut self, rpa: u64) {
        self.verified_rpas.retain(|&addr| addr != rpa);
        if self.verified_rpas.len() >= MAX_CACHED_RPAS_PER_GROUP {
            self.verified_rpas.pop_front();
        }
        self.verified_rpas.push_back(rpa);
    }
}

#[derive(Default)]
pub(crate) struct Monitor {
    tracked: Vec<TrackedAirPods>,
    watcher: Option<WatcherSession>,
    retry_after: Option<Instant>,
}

impl Monitor {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset(&mut self) {
        self.watcher = None;
        self.tracked.clear();
        self.retry_after = None;
    }

    pub fn collect(
        &mut self,
        base: &[Device],
        receiver: Option<&str>,
        out: &mut Overrides,
        batch: &Batch,
    ) {
        // 即使本轮预算已耗尽，也不能让旧接收器继续收包或把缓存带到新设备。
        if self
            .watcher
            .as_ref()
            .is_some_and(|s| s.receiver.as_deref() != receiver || s.is_aborted())
        {
            self.watcher = None;
        }
        if batch.remaining().is_none() {
            return;
        }

        let discovered: Vec<_> = if base.iter().any(|d| d.connected && d.bluetooth) {
            let Some(nodes) = scan_pnp_nodes(batch) else {
                return;
            };
            base.iter()
                .filter_map(|dev| PairedAirPods::from_device(dev, &nodes))
                .collect()
        } else {
            Vec::new()
        };
        if discovered.is_empty() && receiver.is_none() {
            self.reset();
            return;
        }
        if self.tracked.is_empty() != discovered.is_empty() {
            self.watcher = None;
        }

        let mut old_tracked = std::mem::take(&mut self.tracked);
        self.tracked = discovered
            .into_iter()
            .map(|group| {
                if let Some(pos) = old_tracked.iter().position(|old| {
                    old.base_group.key == group.key && same_model(old.base_group.model, group.model)
                }) {
                    let prev = old_tracked.swap_remove(pos);
                    TrackedAirPods {
                        base_group: group,
                        verified_rpas: prev.verified_rpas,
                        reading: prev.reading,
                    }
                } else {
                    TrackedAirPods {
                        base_group: group,
                        verified_rpas: VecDeque::new(),
                        reading: None,
                    }
                }
            })
            .collect();

        let mut effective_groups: Vec<PairedAirPods> = self
            .tracked
            .iter()
            .map(TrackedAirPods::effective_group)
            .collect();

        let first_joybuds = self.watcher.is_none() && receiver.is_some();
        if let Some(session) = &self.watcher {
            session.sync_groups(&effective_groups);
        } else if self.retry_after.is_none_or(|at| Instant::now() >= at) {
            match WatcherSession::start(effective_groups.clone(), receiver, batch) {
                Ok(session) => {
                    self.watcher = Some(session);
                    self.retry_after = None;
                }
                Err(_) => {
                    let backoff = if receiver.is_some() {
                        Duration::from_secs(60)
                    } else {
                        WATCHER_RETRY_BACKOFF
                    };
                    self.retry_after = Some(Instant::now() + backoff);
                }
            }
        }

        // When a newly connected AirPods has no cached reading yet, listen briefly on the STA
        // (waking early when a reading is ready or `batch.stop` fires).
        let needs_initial_reading =
            first_joybuds || self.tracked.iter().any(|t| t.reading.is_none());
        if needs_initial_reading
            && let Some(session) = &self.watcher
            && let Some(remaining) = batch.remaining()
        {
            // SAFETY: `session.packet_event` is a live manual-reset event handle.
            let _ = unsafe { ResetEvent(session.packet_event.handle()) };
            if !session.ready() {
                // 黑鲨约每秒一帧，仅首次启动在共用预算内等两帧。
                let initial_ms = if first_joybuds {
                    2200
                } else {
                    INITIAL_LISTEN_MS
                };
                let wait_ms = remaining.as_millis().min(u128::from(initial_ms)) as u32;
                if wait_ms > 0 {
                    let _ = dispatch_until(
                        &[batch.stop.handle(), session.packet_event.handle()],
                        wait_ms,
                    );
                }
            }
        }

        if let Some(session) = &self.watcher {
            if let Some(id) = receiver
                && let Ok(mut state) = session.inbox.lock()
                && let Some((until, reading)) = state.joybuds.reading(Instant::now())
            {
                out.joybuds = Some((id.to_owned(), until, reading));
            }
            let (matched, unresolved) = session.take_pending();
            for (item, obs) in self.tracked.iter_mut().zip(matched) {
                if let Some(obs) = obs {
                    record_latest(&mut item.reading, obs);
                }
            }

            let mut groups_dirty = false;
            let candidate = unique_nearby_address(&unresolved, Instant::now());
            for obs in unresolved {
                if batch.remaining().is_none() {
                    break;
                }
                if let Some(Route::Known(idx)) =
                    address_route(&effective_groups, obs.address, BluetoothAddressType::Random)
                {
                    if same_model(effective_groups[idx].model, obs.model) {
                        record_latest(&mut self.tracked[idx].reading, obs);
                    }
                    continue;
                }
                match resolve_rpa_paired_identity(obs.address, batch) {
                    RpaResolution::Paired(identity) => {
                        if let Some(idx) = resolved_group(&effective_groups, &identity, obs.model) {
                            record_latest(&mut self.tracked[idx].reading, obs);
                            self.tracked[idx].remember_rpa(obs.address);
                            effective_groups[idx] = self.tracked[idx].effective_group();
                            groups_dirty = true;
                        } else {
                            session.reject_rpa(obs.address, Instant::now());
                        }
                    }
                    RpaResolution::NotPaired => {
                        let Some(group) = classic_pro_only(&effective_groups, obs.model) else {
                            session.reject_rpa(obs.address, Instant::now());
                            continue;
                        };
                        // 只补本轮缺失值，不记作已验证地址或写入三分钟缓存。
                        if candidate == Some(obs.address)
                            && let Some(ov) = to_override(obs.batteries)
                        {
                            out.nearby_pro = Some((group.key.clone(), ov));
                        }
                    }
                    RpaResolution::Aborted => break,
                }
            }
            if groups_dirty {
                session.sync_groups(&effective_groups);
                let (promoted, _) = session.take_pending();
                for (item, obs) in self.tracked.iter_mut().zip(promoted) {
                    if let Some(obs) = obs {
                        record_latest(&mut item.reading, obs);
                    }
                }
            }
        }

        let now = Instant::now();
        for item in &mut self.tracked {
            if item.reading.is_some_and(|obs| !is_fresh(obs.observed, now)) {
                item.reading = None;
            }
            if let Some(obs) = item.reading
                && let Some(ov) = to_override(obs.current(now))
            {
                out.by_id.insert(item.base_group.key.clone(), ov);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;
    use std::sync::Arc;
    use windows::core::IInspectable;

    fn pairing(model: u16, flags: u8, buds: u8, case_and_charging: u8) -> [u8; 27] {
        let mut bytes = [0u8; 27];
        let [low, high] = model.to_le_bytes();
        bytes[..8].copy_from_slice(&[
            PROXIMITY_PAIRING_KIND,
            PROXIMITY_PAIRING_LEN as u8,
            PAIRING_STATUS_PREFIX,
            low,
            high,
            flags,
            buds,
            case_and_charging,
        ]);
        bytes
    }

    fn bt_device(id: &str, name: &str, connected: bool, macs: &[&str]) -> Device {
        let mut dev = Device::new(id.into(), name.into(), Kind::Headphones, connected, true);
        dev.macs = macs.iter().map(|m| (*m).to_owned()).collect();
        dev
    }

    #[test]
    fn airpods_levels_and_charging_follow_broadcast_side_flip_bit() {
        let expected = Advertisement {
            model: 0x2024,
            batteries: Batteries {
                left: Some(Battery {
                    percent: 80,
                    charging: true,
                    in_case: true,
                }),
                right: Some(Battery {
                    percent: 40,
                    charging: false,
                    in_case: false,
                }),
                case: Some(Battery {
                    percent: 100,
                    charging: true,
                    in_case: false,
                }),
                headset: None,
            },
        };
        // Left broadcasting (flip bit 0x20 set): low nibble = left (8 -> 80%, 0x10 charging), high = right (4 -> 40%).
        assert_eq!(parse(&pairing(0x2024, 0x20, 0x48, 0x5a)), Some(expected));
        // Right broadcasting (flip bit 0x20 clear): low nibble = right (4 -> 40%), high = left (8 -> 80%, 0x20 charging).
        assert_eq!(parse(&pairing(0x2024, 0x00, 0x84, 0x6a)), Some(expected));

        // Preceding non-pairing Continuity TLV (e.g. Nearby Info 0x10) is skipped cleanly.
        let mut compound = vec![0x10, 0x05, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE];
        compound.extend_from_slice(&pairing(0x2024, 0x20, 0x48, 0x5a));
        assert_eq!(parse(&compound), Some(expected));
    }

    #[test]
    fn airpods_keeps_zero_scales_ten_to_hundred_and_ignores_0x0f_sentinel() {
        let advertisement = parse(&pairing(0x200e, 0x20, 0xf0, 0x4b)).unwrap();
        assert_eq!(
            advertisement.batteries,
            Batteries {
                left: Some(Battery {
                    percent: 0,
                    charging: false,
                    in_case: false,
                }),
                right: None,
                case: None,
                headset: None,
            }
        );

        for step in 0..=10u8 {
            for charging in [false, true] {
                assert_eq!(
                    level(step, charging),
                    Some(Battery {
                        percent: step * 10,
                        charging,
                        in_case: false,
                    })
                );
            }
        }
        for invalid in 11..=15u8 {
            assert_eq!(level(invalid, true), None);
        }
    }

    #[test]
    fn airpods_max_uses_single_headset_battery_and_no_parts() {
        for model in [0x200a, 0x201f, 0x202d] {
            let advertisement = parse(&pairing(model, 0, 0x7f, 0x25)).unwrap();
            assert_eq!(
                advertisement.batteries,
                Batteries {
                    headset: Some(Battery {
                        percent: 70,
                        charging: true,
                        in_case: false,
                    }),
                    ..Batteries::default()
                }
            );
            assert_eq!(
                to_override(advertisement.batteries),
                Some(BtDeviceOverride {
                    battery: Some(70),
                    charging: Some(true),
                    approximate: true,
                    parts: None,
                })
            );
        }
    }

    #[test]
    fn supports_all_airpods_pids_and_rejects_short_or_unsupported_frames() {
        let earbud_models = [
            0x2002, 0x200e, 0x200f, 0x2013, 0x2014, 0x2019, 0x201b, 0x2024, 0x2027, 0x2030, 0x2036,
            0x200b, 0x2011, 0x2012, 0x2016, 0x2026,
        ];
        let headset_models = [
            0x200a, 0x201f, 0x202d, 0x2003, 0x2005, 0x2006, 0x2009, 0x200c, 0x200d, 0x2010, 0x2017,
            0x2025,
        ];

        for model in earbud_models {
            assert!(
                supports_model(model),
                "expected supported earbud PID {model:#06x}"
            );
            assert!(!is_headset(model));
            assert!(parse(&pairing(model, 0x20, 0x56, 0x08)).is_some());
        }
        for model in headset_models {
            assert!(
                supports_model(model),
                "expected supported headset PID {model:#06x}"
            );
            assert!(is_headset(model));
            let high = parse(&pairing(model, 0x00, 0x90, 0x20)).unwrap();
            let reading = to_override(high.batteries).unwrap();
            assert_eq!(
                (reading.battery, reading.charging, reading.parts),
                (Some(90), Some(true), None)
            );
        }

        assert!(same_model(0x201f, 0x202d));
        assert!(same_model(0x2036, 0x2030));
        assert!(!same_model(0x200a, 0x202d));
        assert!(!same_model(0x2014, 0x2024));

        let bytes = pairing(0x2014, 0x20, 0x56, 0x01);
        for end in 0..bytes.len() {
            assert_eq!(parse(&bytes[..end]), None);
        }
        let mut wrong_len = bytes;
        wrong_len[1] = 0x18;
        assert_eq!(parse(&wrong_len), None);

        let mut wrong_kind = bytes;
        wrong_kind[0] = 0x10;
        assert_eq!(parse(&wrong_kind), None);

        let mut wrong_prefix = bytes;
        wrong_prefix[2] = 0x00;
        assert_eq!(parse(&wrong_prefix), None);

        for unsupported in [0x0000, 0x2001, 0x2004, 0x2008, 0x2037, 0xFFFF] {
            assert!(!supports_model(unsupported));
            assert_eq!(parse(&pairing(unsupported, 0, 0x80, 0)), None);
        }
    }

    #[test]
    fn pnp_extracts_apple_bluetooth_vid_pid_and_remote_macs() {
        let suffix = r"\7&331D6FF8&0&AABBCCDDEE01_C00000000";
        let bthenum = |vendor: &str, product: &str| {
            format!(
                "BTHENUM\\{{0000110E-0000-1000-8000-00805F9B34FB}}_VID&{vendor}_PID&{product}{suffix}"
            )
        };
        assert_eq!(
            airpods_pnp_model(&bthenum("0001004c", "2024")),
            Some(0x2024)
        );
        assert_eq!(
            airpods_pnp_model(&bthenum("0001004C", "2014")),
            Some(0x2014)
        );
        assert_eq!(airpods_pnp_model(&bthenum("0002004C", "2024")), None);
        assert_eq!(airpods_pnp_model(&bthenum("0001000A", "2024")), None);
        assert_eq!(airpods_pnp_model(&bthenum("0001004C", "FFFF")), None);

        let hcibypass = r"BTHENUM\{0000111E-0000-1000-8000-00805F9B34FB}_HCIBYPASS_VID&0001004C_PID&2014\7&ABC256E&0&C0DA5E937D1D_C00000000";
        assert_eq!(airpods_pnp_model(hcibypass), Some(0x2014));
        assert_eq!(pnp_address(hcibypass).as_deref(), Some("C0DA5E937D1D"));

        let bthle_dis = r"BTHLEDEVICE\{0000180A-0000-1000-8000-00805F9B34FB}_DEV_VID&01004C_PID&2014_REV&0100_686CE63658BF\8&1234&0&0010";
        assert_eq!(airpods_pnp_model(bthle_dis), Some(0x2014));
        assert_eq!(pnp_address(bthle_dis).as_deref(), Some("686CE63658BF"));

        let bthle_usb_src = r"BTHLEDEVICE\{0000180A-0000-1000-8000-00805F9B34FB}_DEV_VID&02004C_PID&2014_REV&0100_686CE63658BF\8&1234&0&0010";
        assert_eq!(airpods_pnp_model(bthle_usb_src), None);

        let local_radio = r"BTHENUM\{0000110A-0000-1000-8000-00805F9B34FB}_LOCALMFG&0002\7&1234&0&000000000000_C00000000";
        assert_eq!(pnp_address(local_radio), None);
    }

    #[test]
    fn paired_groups_enforce_shared_container_and_route_two_sets_without_stranger_bleed() {
        let c1 = "62B67117-2629-51E2-AB74-68BA54D06000";
        let c2 = "72B67117-2629-51E2-AB74-68BA54D06999";

        let dev1 = bt_device(c1, "AirPods Pro A", true, &["123456789ABC", "4123456789AB"]);
        let dev2 = bt_device(c2, "AirPods Pro B", true, &["123456789ABD", "4123456789AC"]);
        let disconnected = bt_device(c1, "Disconnected", false, &["123456789ABC"]);

        let nodes = vec![
            PnpNode {
                transport: BtTransport::Classic,
                address: "123456789ABC".into(),
                container: Some(c1.into()),
                airpods_model: None,
            },
            PnpNode {
                transport: BtTransport::Classic,
                address: "123456789ABC".into(),
                container: None,
                airpods_model: Some(0x2024),
            },
            // Node in a different container must not merge into dev1 even if model is present.
            PnpNode {
                transport: BtTransport::Ble,
                address: "4123456789AF".into(),
                container: Some(c2.into()),
                airpods_model: None,
            },
            PnpNode {
                transport: BtTransport::Classic,
                address: "123456789ABD".into(),
                container: Some(c2.into()),
                airpods_model: Some(0x2024),
            },
        ];

        assert!(PairedAirPods::from_device(&disconnected, &nodes).is_none());
        let g1 = PairedAirPods::from_device(&dev1, &nodes).unwrap();
        let g2 = PairedAirPods::from_device(&dev2, &nodes).unwrap();

        assert_eq!(
            g1.addresses,
            [
                (0x123456789ABC, BluetoothAddressType::Public),
                (0x4123456789AB, BluetoothAddressType::Random),
            ]
        );
        assert!(!g1.paired_macs.contains("4123456789AF"));

        let mut groups = vec![g1, g2];
        let public = BluetoothAddressType::Public;
        let random = BluetoothAddressType::Random;

        assert_eq!(
            address_route(&groups, 0x123456789ABC, public),
            Some(Route::Known(0))
        );
        assert_eq!(
            address_route(&groups, 0x123456789ABD, public),
            Some(Route::Known(1))
        );
        assert_eq!(address_route(&groups, 0x123456789ABE, public), None);
        assert_eq!(address_route(&groups, 0x4123456789AB, public), None);
        assert_eq!(
            address_route(&groups, 0x4123456789AD, random),
            Some(Route::Resolve)
        );

        // Only BLE Resolvable Private Addresses (Random with top 2 bits == 0b01) trigger RPA resolution.
        assert!(is_resolvable_address(0x4123456789AB, random));
        assert!(!is_resolvable_address(0x0123456789AB, random));
        assert!(!is_resolvable_address(0xC123456789AB, random));
        assert!(!is_resolvable_address(0x4123456789AB, public));

        let resolved_a = ResolvedBleIdentity {
            aep_id: "BluetoothLE#BluetoothLEbc:cd:99:f8:55:88-41:23:45:67:89:ab".into(),
            mac: Some("4123456789AB".into()),
            container: None,
        };
        let resolved_b = ResolvedBleIdentity {
            aep_id: "BluetoothLE#BluetoothLEbc:cd:99:f8:55:88-41:23:45:67:89:ac".into(),
            mac: Some("4123456789AC".into()),
            container: None,
        };
        let stranger = ResolvedBleIdentity {
            aep_id: "BluetoothLE#BluetoothLEbc:cd:99:f8:55:88-55:66:77:88:99:aa".into(),
            mac: Some("5566778899AA".into()),
            container: None,
        };

        assert_eq!(resolved_group(&groups, &resolved_a, 0x2024), Some(0));
        assert_eq!(resolved_group(&groups, &resolved_b, 0x2024), Some(1));
        assert_eq!(resolved_group(&groups, &stranger, 0x2024), None);
        assert_eq!(resolved_group(&groups, &resolved_a, 0x2014), None);

        // Ambiguous duplicate identity across groups is rejected rather than misattributed.
        groups[1]
            .addresses
            .push((0x123456789ABC, BluetoothAddressType::Public));
        groups[1].paired_macs.insert("4123456789AB".into());
        assert_eq!(address_route(&groups, 0x123456789ABC, public), None);
        assert_eq!(resolved_group(&groups, &resolved_a, 0x2024), None);
    }

    #[test]
    fn override_mapping_prioritizes_lowest_earbud_and_merges_into_overrides() {
        // Both earbuds active + lower case battery: overall battery picks lowest earbud (40%), NOT case (20%).
        let read = |flags, levels, charge| {
            to_override(
                parse(&pairing(0x2014, flags, levels, charge))
                    .unwrap()
                    .batteries,
            )
            .unwrap()
        };
        let ov = read(0x20, 0x47, 0x42);
        assert_eq!(
            ov,
            BtDeviceOverride {
                battery: Some(40),
                charging: Some(false),
                approximate: true,
                parts: Some(DeviceParts {
                    left: Some(PartBattery {
                        battery: 70,
                        charging: Some(false),
                    }),
                    right: Some(PartBattery {
                        battery: 40,
                        charging: Some(false),
                    }),
                    case: Some(PartBattery {
                        battery: 20,
                        charging: Some(true),
                    }),
                }),
            }
        );

        // 左耳充电时只用右耳；满电停充后仍按入盒标志判断，入耳标志优先。
        let ov_mixed = read(0x20, 0x83, 0x19);
        assert_eq!(ov_mixed.battery, Some(80));
        assert_eq!(ov_mixed.charging, Some(false));
        assert_eq!(ov_mixed.parts.unwrap().left.unwrap().battery, 30);
        assert_eq!(read(0x04, 0x72, 0x06).battery, Some(70));
        assert_eq!(read(0x40, 0x27, 0x06).battery, Some(70));
        assert_eq!(read(0x46, 0x72, 0x06).battery, Some(20));
        assert_eq!(read(0x44, 0xaa, 0x06).battery, Some(60));
        assert_eq!(read(0x20, 0x65, 0x32).battery, Some(20));

        let ov_charging = read(0x20, 0x65, 0x3f);
        assert_eq!(ov_charging.battery, Some(50));
        assert_eq!(ov_charging.charging, Some(true));

        let ov_case = read(0x20, 0xff, 0x46);
        assert_eq!(ov_case.battery, Some(60));
        assert_eq!(ov_case.charging, Some(true));

        // Empty frame produces no override.
        assert_eq!(to_override(Batteries::default()), None);

        // Merges cleanly via Overrides::apply using case-insensitive container ID.
        let dev = bt_device(
            "62b67117-2629-51e2-ab74-68ba54d06000",
            "AirPods Pro",
            true,
            &["123456789ABC"],
        );
        let mut overrides = Overrides::default();
        overrides
            .by_id
            .insert("62B67117-2629-51E2-AB74-68BA54D06000".into(), ov.clone());
        let applied = overrides.apply(Arc::new(vec![dev]));
        assert_eq!(applied[0].battery, Some(40));
        assert_eq!(applied[0].charging, Some(false));
        assert!(applied[0].approximate);
        assert_eq!(applied[0].parts, ov.parts);
    }

    #[test]
    fn verified_partial_frames_keep_each_side_only_for_its_own_window() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let frame = |secs, levels, charge| Observation {
            observed: at(secs),
            address: 0x111222333444,
            model: 0x2012,
            batteries: parse(&pairing(0x2012, 0x20, levels, charge))
                .unwrap()
                .batteries,
            close_packets: 0,
            carried: [None; 3],
        };
        let mut slot = None;
        record_latest(&mut slot, frame(0, 0xf3, 0x14));
        record_latest(&mut slot, frame(20, 0x6f, 0x0f));
        record_latest(&mut slot, frame(50, 0x7f, 0x0f));
        let merged = slot.unwrap().current(at(60));
        assert_eq!(merged.left.unwrap().percent, 30);
        assert_eq!(merged.case.unwrap().percent, 40);
        assert_eq!(to_override(merged).unwrap().battery, Some(70));
        let expired = slot.unwrap().current(at(61));
        assert!(expired.left.is_none() && expired.case.is_none());
        assert_eq!(expired.right.unwrap().percent, 70);
    }

    #[test]
    fn classic_airpods_pro_needs_one_recent_repeated_nearby_source() {
        let dev = bt_device("pods", "AirPods Pro", true, &["123456789ABC"]);
        assert!(PairedAirPods::from_device(&dev, &[]).is_none());
        let group = |model| {
            PairedAirPods::from_device(
                &dev,
                &[PnpNode {
                    transport: BtTransport::Classic,
                    address: dev.macs[0].clone(),
                    container: None,
                    airpods_model: Some(model),
                }],
            )
            .unwrap()
        };
        for pid in [0x200e, 0x2014, 0x2024, 0x2027] {
            assert!(classic_pro_only(&[group(pid)], pid).is_some());
        }
        assert!(classic_pro_only(&[group(0x2013)], 0x2013).is_none());
        assert!(classic_pro_only(&[group(0x2014)], 0x2024).is_none());
        assert!(classic_pro_only(&[group(0x2024), group(0x2024)], 0x2024).is_none());
        let verified = group(0x2024).with_verified_rpas(&VecDeque::from([0x5A1122334455]));
        assert!(classic_pro_only(&[verified], 0x2024).is_none());

        let mut inbox = SharedInbox::new(vec![group(0x2024)]);
        let now = Instant::now();
        let adv = parse(&pairing(0x2024, 0x20, 0x48, 0x5a)).unwrap();
        let mut obs = Observation {
            address: 0x5A1122334455,
            model: adv.model,
            batteries: adv.batteries,
            observed: now,
            close_packets: 1,
            carried: [None; 3],
        };
        let random = BluetoothAddressType::Random;
        let candidate = |inbox: &mut SharedInbox, at| {
            unique_nearby_address(inbox.unresolved.make_contiguous(), at)
        };
        assert!(inbox.record_incoming(obs, random));
        assert!(!inbox.ready());
        assert_eq!(candidate(&mut inbox, now), None);
        obs.observed += Duration::from_secs(1);
        assert!(inbox.record_incoming(obs, random));
        assert!(inbox.ready());
        assert_eq!(candidate(&mut inbox, obs.observed), Some(obs.address));
        let mut readings = Overrides {
            nearby_pro: Some((
                inbox.groups[0].key.clone(),
                to_override(obs.batteries).unwrap(),
            )),
            ..Overrides::default()
        };
        let base = Arc::new(vec![dev.clone()]);
        let applied = readings.apply(base.clone());
        assert_eq!(applied[0].battery, Some(40));
        assert_eq!(applied[0].parts.unwrap().left.unwrap().battery, 80);
        assert!(applied[0].approximate);
        let mut windows = dev.clone();
        windows.battery = Some(67);
        assert_eq!(*readings.apply(Arc::new(vec![windows.clone()])), [windows]);
        readings.by_mac.insert(
            dev.macs[0].clone(),
            BtDeviceOverride {
                battery: Some(73),
                ..BtDeviceOverride::default()
            },
        );
        assert_eq!(readings.apply(base)[0].battery, Some(73));
        assert_eq!(
            candidate(
                &mut inbox,
                obs.observed + NEARBY_WINDOW + Duration::from_secs(1)
            ),
            None
        );
        assert!(inbox.record_incoming(
            Observation {
                address: 0x6B1122334455,
                ..obs
            },
            random
        ));
        assert_eq!(candidate(&mut inbox, obs.observed), None);
        assert!(inbox.matched[0].is_none());
    }

    #[test]
    fn stale_observations_expire_after_fresh_for_window_and_inbox_promotes_rpas() {
        let t0 = Instant::now();
        assert!(is_fresh(t0, t0));
        assert!(is_fresh(t0, t0 + FRESH_FOR));
        assert!(!is_fresh(t0, t0 + FRESH_FOR + Duration::from_millis(1)));

        let group = PairedAirPods {
            key: "62B67117-2629-51E2-AB74-68BA54D06000".into(),
            model: 0x2024,
            addresses: vec![(0x123456789ABC, BluetoothAddressType::Public)],
            paired_macs: BTreeSet::from(["123456789ABC".into()]),
        };
        let mut inbox = SharedInbox::new(vec![group.clone()]);
        let rpa = 0x5A1122334455u64;
        let obs = Observation {
            address: rpa,
            model: 0x2024,
            close_packets: 0,
            carried: [None; 3],
            batteries: Batteries {
                left: Some(Battery {
                    percent: 90,
                    charging: false,
                    in_case: false,
                }),
                ..Batteries::default()
            },
            observed: t0,
        };
        assert!(inbox.record_incoming(obs, BluetoothAddressType::Random));
        assert_eq!(inbox.unresolved.len(), 1);

        // Once the RPA is verified, sync_groups promotes queued packets directly to matched[0].
        let mut rpas = VecDeque::new();
        rpas.push_back(rpa);
        inbox.sync_groups(&[group.with_verified_rpas(&rpas)]);
        assert!(inbox.unresolved.is_empty());
        assert_eq!(
            inbox.matched[0].unwrap().batteries.left.unwrap().percent,
            90
        );

        // Negative-cached stranger RPA is ignored until TTL expiry.
        let stranger_rpa = 0x6B1122334455u64;
        inbox.reject_rpa(stranger_rpa, t0);
        let stranger_obs = Observation {
            address: stranger_rpa,
            observed: t0 + Duration::from_secs(10),
            ..obs
        };
        assert!(!inbox.record_incoming(stranger_obs, BluetoothAddressType::Random));
        let expired_obs = Observation {
            address: stranger_rpa,
            observed: t0 + REJECTED_RPA_TTL + Duration::from_secs(1),
            ..obs
        };
        assert!(inbox.record_incoming(expired_obs, BluetoothAddressType::Random));
    }

    #[test]
    fn non_agile_watcher_delegate_catches_panics_and_hides_iagileobject() {
        let delegate = watcher_handler(|_: Option<&BluetoothLEAdvertisementReceivedEventArgs>| {
            panic!("test airpods delegate panic")
        });
        assert_eq!(
            delegate.Invoke(None, None).unwrap_err().code(),
            E_UNEXPECTED
        );
        // Must NOT advertise IAgileObject (94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90) so COM binds it to our STA.
        let agile_iid = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
        let unk: IUnknown = delegate.cast().unwrap();
        let mut out = ptr::null_mut();
        // SAFETY: Querying a valid IUnknown with a stack output pointer.
        let hr = unsafe { (unk.vtable().QueryInterface)(unk.as_raw(), &agile_iid, &mut out) };
        assert_eq!(hr, E_NOINTERFACE);
        assert!(out.is_null());

        // Non-panicking delegate returns S_OK.
        let ok_delegate = watcher_handler(|_: Option<&IInspectable>| Ok(()));
        assert!(ok_delegate.Invoke(None, None).is_ok());
    }
}
