//! BLE GATT Battery Service (BAS 1.1 `0x180F`) reader:
//! - `0x2A19` Battery Level (uint8 `0..=100`)
//! - `0x2BED` Battery Level Status (Flags + Power State uint16 LE + optional fields)
//!
//! Runs exclusively on the battery reader's private STA without using `windows`'s
//! process-global `FactoryCache`, cancels & drains `IAsyncOperation` delegates via
//! `CoDisconnectObject` before dropping, and closes every `GattDeviceService` and
//! `BluetoothLEDevice` handle immediately after reading.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    mem, ptr,
    time::{Duration, Instant},
};

use windows::{
    Devices::Bluetooth::{
        BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
        GenericAttributeProfile::{
            GattCharacteristic, GattCharacteristicProperties, GattCommunicationStatus,
            GattDeviceService,
        },
        IBluetoothLEDeviceStatics,
    },
    Storage::Streams::{DataReader, IBuffer, IDataReaderStatics},
    Win32::System::{Com::CoDisconnectObject, Threading::INFINITE},
    core::{GUID, HRESULT, HSTRING, IUnknown, Interface, Result, Type, factory},
};

use super::{BtDeviceOverride, Overrides};
use crate::{
    apartment::{Event, completion, dispatch_until},
    battery::{Batch, endpoint_mac},
    model::Device,
};

/// Bluetooth SIG GATT Battery Service (`0x180F`).
const BAS_SERVICE_UUID: GUID = GUID::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);
/// Bluetooth SIG GATT Battery Level characteristic (`0x2A19`).
const BATTERY_LEVEL_UUID: GUID = GUID::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);
/// Bluetooth SIG GATT Battery Level Status characteristic (`0x2BED`, BAS 1.1).
const BATTERY_LEVEL_STATUS_UUID: GUID = GUID::from_u128(0x00002bed_0000_1000_8000_00805f9b34fb);

/// Cache TTL when BAS (`0x2A19` / `0x2BED`) provides active readings.
const POSITIVE_TTL: Duration = Duration::from_secs(30);
/// Negative-cache backoff when a device lacks BLE GATT `0x180F` or lacks `0x2BED`.
const NEGATIVE_TTL: Duration = Duration::from_secs(120);

/// Max wait for opening `BluetoothLEDevice` and querying OS-cached GATT services/characteristics.
const OPEN_TIMEOUT: Duration = Duration::from_millis(500);
/// Max wait for an uncached over-the-air GATT characteristic read.
const READ_TIMEOUT: Duration = Duration::from_millis(600);
/// Max wait for a fallback OS-cached GATT characteristic value lookup.
const CACHED_TIMEOUT: Duration = Duration::from_millis(150);

/// Minimum remaining batch budget required before starting a new BLE device probe.
const MIN_PROBE_BUDGET: Duration = Duration::from_millis(40);

/// Parsed BAS 1.1 `Battery Level Status` (`0x2BED`) payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LevelStatus {
    present: bool,
    level: Option<u8>,
    charging: Option<bool>,
}

/// Parses a BAS `0x2A19` `Battery Level` characteristic value (1 byte `0..=100`).
fn parse_level(bytes: &[u8]) -> Option<u8> {
    match bytes {
        [v] if *v <= 100 => Some(*v),
        _ => None,
    }
}

/// Parses a BAS 1.1 `0x2BED` `Battery Level Status` characteristic value:
/// - Byte 0 (`flags`):
///   - bit 0: `Identifier` (uint16 LE, 2 bytes) present
///   - bit 1: `Battery Level` (uint8, 1 byte, `0..=100`) present
///   - bit 2: `Additional Status` (uint8, 1 byte) present
/// - Bytes 1..=2 (`power`, uint16 LE):
///   - bit 0: Battery Present (`1 = Yes`, `0 = No`)
///   - bits 5..=6 (`charge_state`):
///     - `0` = Unknown -> `None`
///     - `1` = Charging -> `Some(true)`
///     - `2` = Discharging (Active) -> `Some(false)`
///     - `3` = Discharging (Inactive / Not Charging / Full) -> `Some(false)`
fn parse_status(bytes: &[u8]) -> Option<LevelStatus> {
    let [flags, low, high, rest @ ..] = bytes else {
        return None;
    };
    let offset = if flags & 1 != 0 { 2 } else { 0 };
    let has_level = flags & 2 != 0;
    let length = offset + usize::from(has_level) + usize::from(flags & 4 != 0);
    if rest.len() < length {
        return None;
    }
    let power = u16::from_le_bytes([*low, *high]);
    let charging = match (power >> 5) & 3 {
        1 => Some(true),
        2 | 3 => Some(false),
        _ => None,
    };
    let level = has_level.then(|| rest[offset]).filter(|&v| v <= 100);
    Some(LevelStatus {
        present: power & 1 != 0,
        level,
        charging,
    })
}

/// Combines `0x2A19` `Battery Level` and `0x2BED` `Battery Level Status` for a single `0x180F` service.
fn service_level(level: Option<u8>, status: Option<LevelStatus>) -> Option<(u8, Option<bool>)> {
    match status {
        Some(s) if s.present => Some((s.level.or(level)?, s.charging)),
        Some(_) => None,
        None => Some((level?, None)),
    }
}

/// Aggregates readings across multiple `0x180F` Battery Service instances (e.g. split ZMK keyboards):
/// keeps the lowest battery percentage across present instances, and reports `Some(true)` if any
/// instance is charging (or `Some(false)` if none are charging and at least one reports not charging).
fn aggregate_services(
    readings: impl IntoIterator<Item = (u8, Option<bool>)>,
) -> Option<(u8, Option<bool>)> {
    let mut min_level: Option<u8> = None;
    let mut any_charging = false;
    let mut any_not_charging = false;
    for (level, charging) in readings {
        min_level = Some(min_level.map_or(level, |cur| cur.min(level)));
        match charging {
            Some(true) => any_charging = true,
            Some(false) => any_not_charging = true,
            None => {}
        }
    }
    let level = min_level?;
    let charging = if any_charging {
        Some(true)
    } else if any_not_charging {
        Some(false)
    } else {
        None
    };
    Some((level, charging))
}

/// Normalizes a Bluetooth MAC (`"c0:da:5e:93:7d:1d"`, `"c0-da-5e-93-7d-1d"`, or `"C0DA5E937D1D"`)
/// into an uppercase 12-hex string, rejecting all-zero or malformed addresses.
fn normalize_mac(raw: &str) -> Option<String> {
    let mut buf = [0u8; 12];
    let mut len = 0usize;
    for b in raw.bytes() {
        if matches!(b, b':' | b'-') {
            continue;
        }
        if !b.is_ascii_hexdigit() || len >= 12 {
            return None;
        }
        buf[len] = b.to_ascii_uppercase();
        len += 1;
    }
    if len != 12 || buf == *b"000000000000" {
        return None;
    }
    std::str::from_utf8(&buf).ok().map(str::to_owned)
}

/// Converts a Bluetooth MAC string into the 48-bit `u64` address used by WinRT `BluetoothLEDevice`.
fn mac_to_bt_address(mac: &str) -> Option<u64> {
    let norm = normalize_mac(mac)?;
    u64::from_str_radix(&norm, 16)
        .ok()
        .filter(|&addr| addr != 0)
}

fn is_ble_endpoint_id(id: &str) -> bool {
    const BLE_PREFIX: &str = "BluetoothLE#";
    id.len() >= BLE_PREFIX.len() && id[..BLE_PREFIX.len()].eq_ignore_ascii_case(BLE_PREFIX)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ProbeTarget {
    /// Keyed by uppercase 12-hex MAC (`"C0DA5E937D1D"`).
    Mac(String),
    /// Fallback for `BluetoothLE#...` endpoint IDs without a standard 12-hex MAC suffix.
    EndpointId(String),
}

impl ProbeTarget {
    fn cache_key(&self) -> String {
        match self {
            Self::Mac(mac) => mac.clone(),
            Self::EndpointId(id) => format!("ID:{id}"),
        }
    }
}

fn device_targets(dev: &Device) -> Vec<ProbeTarget> {
    let mut seen = BTreeSet::new();
    let mut targets = Vec::new();
    for raw in &dev.macs {
        if let Some(mac) = normalize_mac(raw)
            && seen.insert(mac.clone())
        {
            targets.push(ProbeTarget::Mac(mac));
        }
    }
    if let Some(mac) = endpoint_mac(&dev.id).and_then(|m| normalize_mac(&m))
        && seen.insert(mac.clone())
    {
        targets.push(ProbeTarget::Mac(mac));
    }
    if targets.is_empty() && is_ble_endpoint_id(&dev.id) {
        targets.push(ProbeTarget::EndpointId(dev.id.to_ascii_uppercase()));
    }
    targets
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeOutcome {
    /// Not a connected BLE device or exposes no readable `0x180F` Battery Service.
    NoBas,
    /// Single-service `0x180F` without `0x2BED` where `dev.battery` was already known from PnP.
    NoStatusOnly,
    /// Active BAS reading across one or more `0x180F` services.
    Reading {
        battery: Option<u8>,
        charging: Option<bool>,
        has_status: bool,
        multi_service: bool,
    },
}

#[derive(Clone, Copy, Debug)]
struct CacheEntry {
    outcome: ProbeOutcome,
    at: Instant,
}

impl CacheEntry {
    fn is_fresh(&self, now: Instant, need_level: bool) -> bool {
        let age = now.saturating_duration_since(self.at);
        match self.outcome {
            ProbeOutcome::NoBas => age < NEGATIVE_TTL,
            ProbeOutcome::NoStatusOnly => !need_level && age < NEGATIVE_TTL,
            ProbeOutcome::Reading {
                has_status,
                multi_service,
                ..
            } => {
                let ttl = if has_status || multi_service || need_level {
                    POSITIVE_TTL
                } else {
                    NEGATIVE_TTL
                };
                age < ttl
            }
        }
    }

    fn to_override(self, now: Instant, need_level: bool) -> Option<BtDeviceOverride> {
        match self.outcome {
            ProbeOutcome::NoBas | ProbeOutcome::NoStatusOnly => None,
            // 系统百分比恢复后，先前用于补缺的单电池缓存不能反过来覆盖它。
            ProbeOutcome::Reading {
                has_status: false,
                multi_service: false,
                ..
            } if !need_level => None,
            ProbeOutcome::Reading {
                battery, charging, ..
            } => {
                if now.saturating_duration_since(self.at) >= POSITIVE_TTL {
                    return None;
                }
                if battery.is_none() && charging.is_none() {
                    None
                } else {
                    Some(BtDeviceOverride {
                        battery,
                        charging,
                        approximate: false,
                        parts: None,
                    })
                }
            }
        }
    }
}

fn merge_overrides(list: &[BtDeviceOverride]) -> Option<BtDeviceOverride> {
    if list.is_empty() {
        return None;
    }
    let battery = list.iter().filter_map(|o| o.battery).min();
    let any_charging = list.iter().any(|o| o.charging == Some(true));
    let any_not_charging = list.iter().any(|o| o.charging == Some(false));
    let charging = if any_charging {
        Some(true)
    } else if any_not_charging {
        Some(false)
    } else {
        None
    };
    if battery.is_none() && charging.is_none() {
        None
    } else {
        Some(BtDeviceOverride {
            battery,
            charging,
            approximate: list.iter().any(|o| o.approximate),
            parts: None,
        })
    }
}

pub(crate) struct Cache {
    entries: BTreeMap<String, CacheEntry>,
}

impl Cache {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub fn collect(&mut self, base: &[Device], out: &mut Overrides, batch: &Batch) {
        let mut factories: Option<StaFactories> = None;
        let mut init_attempted = false;
        self.collect_with(
            base,
            out,
            batch,
            Instant::now(),
            |target, dev_id, need_level, batch| {
                if !init_attempted {
                    init_attempted = true;
                    factories = StaFactories::acquire();
                }
                let factories = factories.as_ref()?;
                probe_target(factories, target, dev_id, need_level, batch)
            },
        );
    }

    fn collect_with<F>(
        &mut self,
        base: &[Device],
        out: &mut Overrides,
        batch: &Batch,
        now: Instant,
        mut probe: F,
    ) where
        F: FnMut(&ProbeTarget, &str, bool, &Batch) -> Option<ProbeOutcome>,
    {
        // Prune keys no longer present among connected Bluetooth devices so reconnecting
        // peripherals re-probe GATT cleanly without waiting out negative backoff.
        let mut active_keys = BTreeSet::new();
        let mut candidates = Vec::new();
        for dev in base {
            if !dev.bluetooth || !dev.connected {
                continue;
            }
            let targets = device_targets(dev);
            if targets.is_empty() {
                continue;
            }
            for t in &targets {
                active_keys.insert(t.cache_key());
            }
            candidates.push((dev, targets));
        }
        self.entries.retain(|k, _| active_keys.contains(k));

        for (dev, targets) in candidates {
            let need_level = dev.battery.is_none();
            let mut active_targets = Vec::new();
            let mut device_overrides = Vec::new();

            for target in targets {
                let key = target.cache_key();
                let entry = if let Some(&cached) = self.entries.get(&key)
                    && cached.is_fresh(now, need_level)
                {
                    Some(cached)
                } else if batch.remaining().is_some_and(|rem| rem >= MIN_PROBE_BUDGET)
                    && let Some(outcome) = probe(&target, &dev.id, need_level, batch)
                {
                    let fresh = CacheEntry { outcome, at: now };
                    self.entries.insert(key, fresh);
                    Some(fresh)
                } else {
                    None
                };

                if let Some(entry) = entry
                    && let Some(ov) = entry.to_override(now, need_level)
                {
                    active_targets.push(target);
                    device_overrides.push(ov);
                }
            }

            let Some(merged) = merge_overrides(&device_overrides) else {
                continue;
            };
            for target in active_targets {
                match target {
                    ProbeTarget::Mac(mac) => {
                        out.by_mac.insert(mac, merged.clone());
                    }
                    ProbeTarget::EndpointId(id) => {
                        out.by_id.insert(id, merged.clone());
                    }
                }
            }
            if dev.macs.is_empty() {
                out.by_id.insert(dev.id.to_ascii_uppercase(), merged);
            }
        }
    }
}

/// Calls a WinRT factory vtable method without going through `windows`'s process-global
/// `FactoryCache`, ensuring all activation factories release cleanly before `RoUninitialize`.
unsafe fn factory_call<T: Interface>(
    _projected_method: impl FnOnce() -> Result<T>,
    invoke: impl FnOnce(*mut *mut c_void) -> HRESULT,
) -> Result<T> {
    let mut out = ptr::null_mut();
    invoke(&mut out).ok()?;
    // SAFETY: Caller paired `invoke` with `_projected_method`'s exact vtable slot,
    // returning either an owned COM pointer or null (converted to `Err` by `Type::from_abi`).
    unsafe { T::from_abi(out) }
}

/// Awaits a WinRT `IAsyncOperation<T>` on the worker's private STA with bounded timeout and
/// immediate cancellation/disconnection safety for unloadable DLLs (`discovery.rs:266-285`).
fn await_op<Op, H, T>(
    op: &Op,
    set_completed: impl FnOnce(&Op, Option<&H>) -> Result<()>,
    get_results: impl FnOnce(&Op) -> Result<T>,
    cancel: impl FnOnce(&Op) -> Result<()>,
    close: impl FnOnce(&Op) -> Result<()>,
    batch: &Batch,
    max_wait: Duration,
) -> Option<T>
where
    H: Interface,
{
    let remaining = batch.remaining()?;
    let wait = remaining.min(max_wait);
    let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    let done = Event::new().ok()?;
    // SAFETY: `Option<&H>` in `set_completed` uniquely unifies `H` with `Op`'s
    // `AsyncOperationCompletedHandler<T>`, matching `completion`'s 2-arg Invoke ABI.
    let handler: H = unsafe { completion(done.clone()) };
    if set_completed(op, Some(&handler)).is_err() {
        let _ = cancel(op);
        let _ = close(op);
        if let Ok(identity) = handler.cast::<IUnknown>() {
            // SAFETY: Disconnect the STA-bound completion delegate on its owning STA before drop.
            let _ = unsafe { CoDisconnectObject(&identity, None) };
        }
        return None;
    }
    let result = match dispatch_until(&[batch.stop.handle(), done.handle()], ms) {
        Ok(1) => get_results(op).ok(),
        _ => {
            let _ = cancel(op);
            // Wait for WinRT to confirm cancellation before freeing the STA callback's DLL code.
            let _ = dispatch_until(&[done.handle()], INFINITE);
            None
        }
    };
    let _ = close(op);
    if let Ok(identity) = handler.cast::<IUnknown>() {
        // SAFETY: Disconnect the completion delegate on its owning STA before dropping it.
        let _ = unsafe { CoDisconnectObject(&identity, None) };
    }
    result
}

macro_rules! await_async {
    ($op_res:expr, $batch:expr, $max_wait:expr) => {{
        match $op_res {
            Ok(ref op) => await_op(
                op,
                |o, h| o.SetCompleted(h),
                |o| o.GetResults(),
                |o| o.Cancel(),
                |o| o.Close(),
                $batch,
                $max_wait,
            ),
            Err(_) => None,
        }
    }};
}

struct StaFactories {
    ble: IBluetoothLEDeviceStatics,
    reader: IDataReaderStatics,
}

impl StaFactories {
    fn acquire() -> Option<Self> {
        Some(Self {
            ble: factory::<BluetoothLEDevice, IBluetoothLEDeviceStatics>().ok()?,
            reader: factory::<DataReader, IDataReaderStatics>().ok()?,
        })
    }
}

struct BleDeviceGuard(BluetoothLEDevice);

impl Drop for BleDeviceGuard {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

struct GattServiceGuard(GattDeviceService);

impl Drop for GattServiceGuard {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn open_ble_by_id(
    statics: &IBluetoothLEDeviceStatics,
    raw_id: &str,
    batch: &Batch,
) -> Option<BluetoothLEDevice> {
    let device_id = HSTRING::from(raw_id);
    // SAFETY: `statics` is owned on this STA and `device_id` stays live through the vtable call.
    let op = unsafe {
        factory_call(
            || BluetoothLEDevice::FromIdAsync(&device_id),
            |out| {
                (statics.vtable().FromIdAsync)(
                    statics.as_raw(),
                    mem::transmute_copy(&device_id),
                    out,
                )
            },
        )
    };
    await_async!(op, batch, OPEN_TIMEOUT)
}

fn open_ble_by_address(
    statics: &IBluetoothLEDeviceStatics,
    address: u64,
    batch: &Batch,
) -> Option<BluetoothLEDevice> {
    // SAFETY: `statics` is owned on this STA; `FromBluetoothAddressAsync` matches its vtable slot.
    let op = unsafe {
        factory_call(
            || BluetoothLEDevice::FromBluetoothAddressAsync(address),
            |out| (statics.vtable().FromBluetoothAddressAsync)(statics.as_raw(), address, out),
        )
    };
    await_async!(op, batch, OPEN_TIMEOUT)
}

fn read_ibuffer(reader_statics: &IDataReaderStatics, buffer: &IBuffer) -> Option<Vec<u8>> {
    let length = buffer.Length().ok()? as usize;
    if !(1..=64).contains(&length) {
        return None;
    }
    // SAFETY: `reader_statics` is owned on this STA and `buffer` is a live `IBuffer`.
    let reader = unsafe {
        factory_call(
            || DataReader::FromBuffer(buffer),
            |out| {
                (reader_statics.vtable().FromBuffer)(reader_statics.as_raw(), buffer.as_raw(), out)
            },
        )
    }
    .ok()?;
    let mut bytes = vec![0u8; length];
    let ok = reader.ReadBytes(&mut bytes).is_ok();
    let _ = reader.Close();
    ok.then_some(bytes)
}

fn find_characteristic(
    service: &GattDeviceService,
    uuid: GUID,
    batch: &Batch,
) -> Option<GattCharacteristic> {
    let res = await_async!(
        service.GetCharacteristicsForUuidWithCacheModeAsync(uuid, BluetoothCacheMode::Cached),
        batch,
        OPEN_TIMEOUT
    )?;
    if res.Status().ok() != Some(GattCommunicationStatus::Success) {
        return None;
    }
    let list = res.Characteristics().ok()?;
    if list.Size().unwrap_or(0) == 0 {
        return None;
    }
    list.GetAt(0).ok()
}

fn read_characteristic_bytes(
    characteristic: &GattCharacteristic,
    reader_statics: &IDataReaderStatics,
    batch: &Batch,
) -> Option<Vec<u8>> {
    let props = characteristic
        .CharacteristicProperties()
        .unwrap_or(GattCharacteristicProperties::Read);
    if props.contains(GattCharacteristicProperties::Read)
        && let Some(res) = await_async!(
            characteristic.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached),
            batch,
            READ_TIMEOUT
        )
        && res.Status().ok() == Some(GattCommunicationStatus::Success)
        && let Ok(buffer) = res.Value()
        && let Some(bytes) = read_ibuffer(reader_statics, &buffer)
    {
        return Some(bytes);
    }
    batch.remaining()?;
    let res = await_async!(
        characteristic.ReadValueWithCacheModeAsync(BluetoothCacheMode::Cached),
        batch,
        CACHED_TIMEOUT
    )?;
    if res.Status().ok() != Some(GattCommunicationStatus::Success) {
        return None;
    }
    let buffer = res.Value().ok()?;
    read_ibuffer(reader_statics, &buffer)
}

fn probe_target(
    factories: &StaFactories,
    target: &ProbeTarget,
    dev_id: &str,
    need_level: bool,
    batch: &Batch,
) -> Option<ProbeOutcome> {
    batch.remaining()?;
    let device = match target {
        ProbeTarget::EndpointId(_) => open_ble_by_id(&factories.ble, dev_id, batch),
        ProbeTarget::Mac(mac) => {
            let from_id = if is_ble_endpoint_id(dev_id)
                && endpoint_mac(dev_id)
                    .and_then(|m| normalize_mac(&m))
                    .as_deref()
                    == Some(mac.as_str())
            {
                open_ble_by_id(&factories.ble, dev_id, batch)
            } else {
                None
            };
            match from_id {
                Some(dev) => Some(dev),
                None => {
                    let address = mac_to_bt_address(mac)?;
                    open_ble_by_address(&factories.ble, address, batch)
                }
            }
        }
    };

    let Some(device) = device else {
        return batch.remaining().is_some().then_some(ProbeOutcome::NoBas);
    };
    read_ble_device(device, &factories.reader, need_level, batch)
}

fn read_ble_device(
    device: BluetoothLEDevice,
    reader_statics: &IDataReaderStatics,
    need_level: bool,
    batch: &Batch,
) -> Option<ProbeOutcome> {
    // Declared before `services` so services close first and the BLE device handle closes last.
    let device = BleDeviceGuard(device);
    if device.0.ConnectionStatus().ok() != Some(BluetoothConnectionStatus::Connected) {
        return Some(ProbeOutcome::NoBas);
    }
    batch.remaining()?;

    let Some(services_res) = await_async!(
        device.0.GetGattServicesForUuidWithCacheModeAsync(
            BAS_SERVICE_UUID,
            BluetoothCacheMode::Cached,
        ),
        batch,
        OPEN_TIMEOUT
    ) else {
        return batch.remaining().is_some().then_some(ProbeOutcome::NoBas);
    };
    if services_res.Status().ok() != Some(GattCommunicationStatus::Success) {
        return Some(ProbeOutcome::NoBas);
    }
    let Ok(services_view) = services_res.Services() else {
        return Some(ProbeOutcome::NoBas);
    };
    let count = services_view.Size().unwrap_or(0);
    if count == 0 {
        return Some(ProbeOutcome::NoBas);
    }
    let mut services = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(svc) = services_view.GetAt(i) {
            services.push(GattServiceGuard(svc));
        }
    }
    drop(services_view);
    drop(services_res);
    if services.is_empty() {
        return Some(ProbeOutcome::NoBas);
    }

    let multi_service = services.len() > 1;
    let mut any_status_char = false;
    let mut readings = Vec::with_capacity(services.len());
    let mut status_charging: Option<bool> = None;

    for svc in &services {
        batch.remaining()?;

        let status_char = find_characteristic(&svc.0, BATTERY_LEVEL_STATUS_UUID, batch);
        batch.remaining()?;

        let status = if let Some(ch) = status_char {
            let bytes = read_characteristic_bytes(&ch, reader_statics, batch);
            batch.remaining()?;
            let parsed = bytes.as_deref().and_then(parse_status);
            if parsed.is_some() {
                any_status_char = true;
            }
            parsed
        } else {
            None
        };

        // Absent battery slot (`power & 1 == 0`) is ignored per BAS 1.1.
        if let Some(s) = status
            && !s.present
        {
            continue;
        }

        // If `0x2BED` already embedded a valid percentage, skip a second ATT Read for `0x2A19`.
        if let Some(s) = status
            && let Some(lvl) = s.level
        {
            readings.push((lvl, s.charging));
            continue;
        }

        // Single-service device whose percentage is already populated by fast PnP and lacks `0x2BED`:
        // negative-cache `0x2BED` without sending an over-the-air read to wake a sleeping peripheral.
        if !need_level && !multi_service && status.is_none() {
            return Some(ProbeOutcome::NoStatusOnly);
        }

        let level_char = find_characteristic(&svc.0, BATTERY_LEVEL_UUID, batch);
        batch.remaining()?;
        let level = if let Some(ch) = level_char {
            let bytes = read_characteristic_bytes(&ch, reader_statics, batch);
            batch.remaining()?;
            bytes.as_deref().and_then(parse_level)
        } else {
            None
        };

        if let Some(pair) = service_level(level, status) {
            readings.push(pair);
        } else if let Some(LevelStatus {
            present: true,
            charging: Some(c),
            ..
        }) = status
        {
            status_charging = Some(status_charging.unwrap_or(false) || c);
        }
    }

    if let Some((battery, charging)) = aggregate_services(readings) {
        Some(ProbeOutcome::Reading {
            battery: Some(battery),
            charging,
            has_status: any_status_char,
            multi_service,
        })
    } else if let Some(charging) = status_charging {
        Some(ProbeOutcome::Reading {
            battery: None,
            charging: Some(charging),
            has_status: true,
            multi_service,
        })
    } else {
        Some(ProbeOutcome::NoBas)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    fn make_batch() -> Batch {
        Batch {
            stop: Event::new().unwrap(),
            deadline: Instant::now() + Duration::from_secs(5),
        }
    }

    fn ble_device(id: &str, macs: &[&str], battery: Option<u8>) -> Device {
        let mut dev = Device::new(id.to_owned(), "BLE Mouse".into(), Kind::Mouse, true, true);
        dev.macs = macs.iter().map(|s| (*s).to_owned()).collect();
        dev.battery = battery;
        dev
    }

    #[test]
    fn reads_optional_percentage_after_identifier() {
        let report = [7, 0x21, 0, 0x34, 0x12, 42, 0];
        assert_eq!(
            service_level(None, parse_status(&report)),
            Some((42, Some(true)))
        );
        for end in 0..report.len() {
            assert!(
                parse_status(&report[..end]).is_none(),
                "truncated slice len {end} must be rejected"
            );
        }
    }

    #[test]
    fn distinguishes_empty_unknown_and_absent_battery() {
        assert_eq!(
            service_level(None, parse_status(&[2, 0x41, 0, 0])),
            Some((0, Some(false)))
        );
        assert_eq!(
            service_level(Some(75), parse_status(&[2, 1, 0, 255])),
            Some((75, None))
        );
        assert_eq!(service_level(Some(0), parse_status(&[0, 0, 0])), None);
        assert_eq!(
            service_level(Some(18), parse_status(&[2, 0x21])),
            Some((18, None))
        );
    }

    #[test]
    fn bas_status_decodes_all_charge_states_and_external_power_bits() {
        // Charge state (bits 5..=6 of uint16 LE Power State):
        // 0 = Unknown, 1 = Charging, 2 = Discharging Active, 3 = Discharging Inactive (Full/Not charging).
        assert_eq!(
            parse_status(&[0x00, 0x01, 0x00]),
            Some(LevelStatus {
                present: true,
                level: None,
                charging: None,
            })
        );
        // Charging + wired external power connected (bits 1..=2 = 1 -> 0x23)
        assert_eq!(
            parse_status(&[0x00, 0x23, 0x00]),
            Some(LevelStatus {
                present: true,
                level: None,
                charging: Some(true),
            })
        );
        // Charging + wireless external power connected (bits 3..=4 = 1 -> 0x29) + high-byte charging type
        assert_eq!(
            parse_status(&[0x00, 0x29, 0x04]),
            Some(LevelStatus {
                present: true,
                level: None,
                charging: Some(true),
            })
        );
        // Discharging active (bits 5..=6 = 2 -> 0x41)
        assert_eq!(
            parse_status(&[0x00, 0x41, 0x00]),
            Some(LevelStatus {
                present: true,
                level: None,
                charging: Some(false),
            })
        );
        // Full / Not charging with wired power connected (bits 5..=6 = 3, bit 1 = 1 -> 0x63)
        assert_eq!(
            parse_status(&[0x00, 0x63, 0x00]),
            Some(LevelStatus {
                present: true,
                level: None,
                charging: Some(false),
            })
        );
    }

    #[test]
    fn bas_status_supports_all_flag_combinations_and_rejects_truncation() {
        let cases: &[(&[u8], Option<u8>, Option<bool>)] = &[
            (&[0b000, 0x21, 0x00], None, Some(true)),
            (&[0b001, 0x41, 0x00, 0xAA, 0xBB], None, Some(false)),
            (&[0b010, 0x61, 0x00, 100], Some(100), Some(false)),
            (&[0b011, 0x21, 0x00, 0x01, 0x02, 55], Some(55), Some(true)),
            (&[0b100, 0x01, 0x00, 0x00], None, None),
            (&[0b101, 0x21, 0x00, 0x10, 0x20, 0x00], None, Some(true)),
            (&[0b110, 0x41, 0x00, 12, 0x00], Some(12), Some(false)),
            (
                &[0b111, 0x63, 0x00, 0x34, 0x12, 99, 0x00],
                Some(99),
                Some(false),
            ),
            // Trailing RFU bytes after valid optional fields remain forward-compatible.
            (
                &[0b010 | 0b1000, 0x21, 0x00, 73, 0xFE, 0xFF],
                Some(73),
                Some(true),
            ),
        ];
        for &(raw, expected_level, expected_charging) in cases {
            assert_eq!(
                parse_status(raw),
                Some(LevelStatus {
                    present: true,
                    level: expected_level,
                    charging: expected_charging,
                }),
                "raw={raw:02X?}"
            );
        }
        // Empty and 1-2 byte buffers must fail.
        assert_eq!(parse_status(&[]), None);
        assert_eq!(parse_status(&[0]), None);
        assert_eq!(parse_status(&[0, 0x21]), None);
        // Out-of-range embedded percentage (>100) yields `level: None` while keeping charging state.
        assert_eq!(
            parse_status(&[0b010, 0x21, 0x00, 101]),
            Some(LevelStatus {
                present: true,
                level: None,
                charging: Some(true),
            })
        );
    }

    #[test]
    fn battery_level_characteristic_accepts_only_single_byte_0_to_100() {
        for valid in [0u8, 1, 50, 99, 100] {
            assert_eq!(parse_level(&[valid]), Some(valid));
        }
        for invalid in [101u8, 128, 200, 254, 255] {
            assert_eq!(parse_level(&[invalid]), None);
        }
        assert_eq!(parse_level(&[]), None);
        assert_eq!(parse_level(&[80, 0]), None);
    }

    #[test]
    fn mac_hex_converts_to_u64_bluetooth_address_and_rejects_invalid() {
        assert_eq!(
            mac_to_bt_address("C0DA5E937D1D"),
            Some(0x0000_C0DA_5E93_7D1D)
        );
        assert_eq!(
            mac_to_bt_address("c0:da:5e:93:7d:1d"),
            Some(0x0000_C0DA_5E93_7D1D)
        );
        assert_eq!(
            mac_to_bt_address("c0-da-5e-93-7d-1d"),
            Some(0x0000_C0DA_5E93_7D1D)
        );
        assert_eq!(mac_to_bt_address("000000000001"), Some(1));
        assert_eq!(
            mac_to_bt_address("ff:ff:ff:ff:ff:ff"),
            Some(0x0000_FFFF_FFFF_FFFF)
        );

        for invalid in [
            "",
            "000000000000",
            "00:00:00:00:00:00",
            "C0DA5E937D1",
            "C0DA5E937D1D0",
            "G0DA5E937D1D",
            "62B67117-2629-51E2-AB74-68BA54D06000",
        ] {
            assert_eq!(mac_to_bt_address(invalid), None, "invalid={invalid}");
        }
    }

    #[test]
    fn multi_service_aggregation_keeps_minimum_battery_and_merges_charging() {
        assert_eq!(aggregate_services([]), None);
        assert_eq!(aggregate_services([(84, None)]), Some((84, None)));
        assert_eq!(
            aggregate_services([(90, None), (35, None)]),
            Some((35, None))
        );
        assert_eq!(
            aggregate_services([(35, None), (90, None)]),
            Some((35, None))
        );
        // Split keyboard: left half charging at 88%, right half on battery at 41%.
        assert_eq!(
            aggregate_services([(88, Some(true)), (41, Some(false))]),
            Some((41, Some(true)))
        );
        assert_eq!(
            aggregate_services([(41, None), (88, Some(true))]),
            Some((41, Some(true)))
        );
        assert_eq!(
            aggregate_services([(88, Some(false)), (41, None)]),
            Some((41, Some(false)))
        );
    }

    #[test]
    fn cache_honors_positive_ttl_negative_backoff_and_reconnect_pruning() {
        let mut cache = Cache::new();
        let batch = make_batch();
        let t0 = Instant::now();
        let dev = ble_device(
            "{11111111-2222-3333-4444-555555555555}",
            &["C0DA5E937D1D"],
            None,
        );

        let mut calls = 0usize;
        let mut out = Overrides::default();
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut out,
            &batch,
            t0,
            |_, _, _, _| {
                calls += 1;
                Some(ProbeOutcome::Reading {
                    battery: Some(72),
                    charging: Some(true),
                    has_status: true,
                    multi_service: false,
                })
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(
            out.by_mac.get("C0DA5E937D1D"),
            Some(&BtDeviceOverride {
                battery: Some(72),
                charging: Some(true),
                approximate: false,
                parts: None,
            })
        );

        // Within 30s POSITIVE_TTL: served from cache without re-probing.
        let mut out2 = Overrides::default();
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut out2,
            &batch,
            t0 + Duration::from_secs(29),
            |_, _, _, _| {
                calls += 1;
                unreachable!("must use cached BAS reading within 30s TTL");
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(out2.by_mac.get("C0DA5E937D1D").unwrap().battery, Some(72));

        // At 30s: TTL expired -> re-probes; if device lacks BAS now, enters 120s negative backoff.
        let t1 = t0 + POSITIVE_TTL;
        let mut out3 = Overrides::default();
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut out3,
            &batch,
            t1,
            |_, _, _, _| {
                calls += 1;
                Some(ProbeOutcome::NoBas)
            },
        );
        assert_eq!(calls, 2);
        assert!(out3.by_mac.is_empty());

        // At +119s after NoBas: still negative-cached.
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut Overrides::default(),
            &batch,
            t1 + Duration::from_secs(119),
            |_, _, _, _| {
                calls += 1;
                unreachable!("must respect 120s negative backoff");
            },
        );
        assert_eq!(calls, 2);

        // Device disconnects (absent from `base`) -> pruned immediately -> reconnect re-probes!
        cache.collect_with(
            &[],
            &mut Overrides::default(),
            &batch,
            t1 + Duration::from_secs(10),
            |_, _, _, _| unreachable!(),
        );
        let mut out4 = Overrides::default();
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut out4,
            &batch,
            t1 + Duration::from_secs(11),
            |_, _, _, _| {
                calls += 1;
                Some(ProbeOutcome::Reading {
                    battery: Some(95),
                    charging: Some(false),
                    has_status: true,
                    multi_service: false,
                })
            },
        );
        assert_eq!(calls, 3);
        assert_eq!(out4.by_mac.get("C0DA5E937D1D").unwrap().battery, Some(95));
    }

    #[test]
    fn pnp_battery_skips_gatt_during_status_negative_backoff_unless_battery_disappears() {
        let mut cache = Cache::new();
        let batch = make_batch();
        let t0 = Instant::now();
        let dev_with_pnp = ble_device(
            "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
            &["AA1122334455"],
            Some(80),
        );

        let mut calls = 0usize;
        cache.collect_with(
            std::slice::from_ref(&dev_with_pnp),
            &mut Overrides::default(),
            &batch,
            t0,
            |_, _, need_level, _| {
                assert!(!need_level);
                calls += 1;
                Some(ProbeOutcome::NoStatusOnly)
            },
        );
        assert_eq!(calls, 1);

        // Skips GATT for 120s while PnP battery remains populated.
        cache.collect_with(
            std::slice::from_ref(&dev_with_pnp),
            &mut Overrides::default(),
            &batch,
            t0 + Duration::from_secs(90),
            |_, _, _, _| {
                calls += 1;
                unreachable!("must skip GATT when PnP has battery and 0x2BED is negative-cached");
            },
        );
        assert_eq!(calls, 1);

        // If `dev.battery` becomes `None`, immediately re-probes `0x2A19` without waiting 120s.
        let dev_no_pnp = ble_device(
            "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
            &["AA1122334455"],
            None,
        );
        let mut out = Overrides::default();
        cache.collect_with(
            std::slice::from_ref(&dev_no_pnp),
            &mut out,
            &batch,
            t0 + Duration::from_secs(91),
            |_, _, need_level, _| {
                assert!(need_level);
                calls += 1;
                Some(ProbeOutcome::Reading {
                    battery: Some(79),
                    charging: None,
                    has_status: false,
                    multi_service: false,
                })
            },
        );
        assert_eq!(calls, 2);
        assert_eq!(out.by_mac.get("AA1122334455").unwrap().battery, Some(79));
        let mut restored = Overrides::default();
        cache.collect_with(
            &[dev_with_pnp],
            &mut restored,
            &batch,
            t0 + Duration::from_secs(92),
            |_, _, _, _| unreachable!(),
        );
        assert!(restored.by_mac.is_empty());
    }

    #[test]
    fn aborted_batch_does_not_poison_negative_cache() {
        let mut cache = Cache::new();
        let batch = make_batch();
        let t0 = Instant::now();
        let dev = ble_device(
            "BluetoothLE#BluetoothLEaa:bb:cc:dd:ee:ff-11:22:33:44:55:66",
            &[],
            None,
        );

        let mut out = Overrides::default();
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut out,
            &batch,
            t0,
            |_, _, _, _| None,
        );
        assert!(out.by_mac.is_empty() && out.by_id.is_empty());

        // Next batch must still probe since the previous probe aborted (`None`).
        let mut probed = false;
        cache.collect_with(
            std::slice::from_ref(&dev),
            &mut out,
            &batch,
            t0 + Duration::from_secs(1),
            |_, _, _, _| {
                probed = true;
                Some(ProbeOutcome::Reading {
                    battery: Some(61),
                    charging: Some(true),
                    has_status: true,
                    multi_service: false,
                })
            },
        );
        assert!(probed);
        assert_eq!(out.by_mac.get("112233445566").unwrap().battery, Some(61));
        assert_eq!(
            out.by_id
                .get("BLUETOOTHLE#BLUETOOTHLEAA:BB:CC:DD:EE:FF-11:22:33:44:55:66")
                .unwrap()
                .charging,
            Some(true)
        );
    }

    #[test]
    fn dual_mac_container_resolves_ble_reading_and_keeps_lowest_across_endpoints() {
        use std::sync::Arc;

        let mut cache = Cache::new();
        let batch = make_batch();
        let t0 = Instant::now();
        // Container holding both a Classic MAC (`AABBCCDDEE01`) and a BLE MAC (`AABBCCDDEE02`).
        let dual_mode = ble_device(
            "{22222222-3333-4444-5555-666666666666}",
            &["AABBCCDDEE01", "AABBCCDDEE02"],
            None,
        );
        // Container holding two BLE MACs (left & right endpoints).
        let split_ble = ble_device(
            "{33333333-4444-5555-6666-777777777777}",
            &["112233445501", "112233445502"],
            None,
        );

        let base = vec![dual_mode, split_ble];
        let mut out = Overrides::default();
        cache.collect_with(
            &base,
            &mut out,
            &batch,
            t0,
            |target, _, _, _| match target {
                ProbeTarget::Mac(m) if m == "AABBCCDDEE01" => Some(ProbeOutcome::NoBas),
                ProbeTarget::Mac(m) if m == "AABBCCDDEE02" => Some(ProbeOutcome::Reading {
                    battery: Some(68),
                    charging: Some(false),
                    has_status: true,
                    multi_service: false,
                }),
                ProbeTarget::Mac(m) if m == "112233445501" => Some(ProbeOutcome::Reading {
                    battery: Some(91),
                    charging: Some(true),
                    has_status: true,
                    multi_service: false,
                }),
                ProbeTarget::Mac(m) if m == "112233445502" => Some(ProbeOutcome::Reading {
                    battery: Some(34),
                    charging: Some(false),
                    has_status: true,
                    multi_service: false,
                }),
                _ => unreachable!(),
            },
        );

        let applied = out.apply(Arc::new(base));
        assert_eq!(applied[0].battery, Some(68));
        assert_eq!(applied[0].charging, Some(false));
        assert_eq!(applied[1].battery, Some(34));
        assert_eq!(applied[1].charging, Some(true));
    }
}
