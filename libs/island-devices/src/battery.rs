//! Bluetooth battery percentages from Windows PnP device properties.
//!
//! Windows Settings reads `{104EA319-6EE2-4701-BD47-8DDBF425BBE5}, 2` from
//! present `BTHENUM` / `BTHLE` device nodes. WinRT AEP queries usually do not
//! expose this property (headphones return nil), so merge it into the cached
//! snapshot by container ID first and device address second.

use std::{
    collections::BTreeMap,
    mem::size_of,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
                SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
                SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW,
            },
            Properties::{
                DEVPKEY_Device_ContainerId, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
                DEVPROP_TYPE_INT32, DEVPROP_TYPE_INT64, DEVPROP_TYPE_UINT16, DEVPROP_TYPE_UINT32,
                DEVPROP_TYPE_UINT64, DEVPROPTYPE,
            },
        },
        Foundation::{DEVPROPKEY, ERROR_NO_MORE_ITEMS, WAIT_TIMEOUT},
        System::Threading::WaitForSingleObject,
    },
    core::{GUID, HRESULT, PCWSTR},
};

use crate::{
    Host,
    apartment::{Event, Mta, Worker},
    bt_ext,
    discovery::{self, CLOSE_TIMEOUT, timeout},
    model::Device,
    usb,
};

const BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

const PREFIXES: [&str; 3] = ["BTHENUM\\", "BTHLE\\", "BTHLEDEVICE\\"];

#[derive(Default)]
pub(crate) struct Batteries {
    by_container: BTreeMap<String, u8>,
    by_mac: BTreeMap<String, u8>,
}

impl Batteries {
    fn insert(&mut self, container: Option<String>, mac: Option<String>, percent: u8) {
        fn keep(map: &mut BTreeMap<String, u8>, key: String, percent: u8) {
            // Multiple service nodes can expose the same peripheral. Keep the
            // lowest reading so a low-battery warning is never hidden.
            map.entry(key.to_ascii_uppercase())
                .and_modify(|value| *value = (*value).min(percent))
                .or_insert(percent);
        }
        if let Some(key) = container {
            keep(&mut self.by_container, key, percent);
        }
        if let Some(key) = mac {
            keep(&mut self.by_mac, key, percent);
        }
    }

    fn for_device(&self, device: &Device) -> Option<u8> {
        self.by_container
            .get(&device.id.to_ascii_uppercase())
            .copied()
            .or_else(|| {
                device
                    .macs
                    .iter()
                    .filter_map(|mac| self.by_mac.get(mac))
                    .min()
                    .copied()
            })
    }
}

fn guid_text(guid: GUID) -> String {
    format!("{guid:?}").to_ascii_uppercase()
}

fn mac_from_hex(bytes: &[u8]) -> Option<String> {
    (bytes.len() == 12 && bytes != b"000000000000" && bytes.iter().all(|b| b.is_ascii_hexdigit()))
        .then(|| String::from_utf8_lossy(bytes).to_ascii_uppercase())
}

fn boundary_mac(bytes: &[u8], start: usize) -> Option<String> {
    let end = start.checked_add(12)?;
    let slice = bytes.get(start..end)?;
    if !slice.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if start > 0 && bytes[start - 1].is_ascii_hexdigit() {
        return None;
    }
    if bytes.get(end).is_some_and(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    mac_from_hex(slice)
}

fn mac_from_instance(instance: &str) -> Option<String> {
    let upper = instance.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    for marker in ["DEV_", "DEVICE_"] {
        if let Some(pos) = upper.find(marker)
            && let Some(mac) = boundary_mac(bytes, pos + marker.len())
        {
            return Some(mac);
        }
    }
    // LE 服务节点可能只有硬件 ID 末尾的地址；不能把服务 UUID 尾部当作 MAC。
    if let Some(rest) = upper.strip_prefix(r"BTHLEDEVICE\")
        && let Some((hardware, _)) = rest.split_once('\\')
        && hardware.starts_with('{')
        && let Some((_, address)) = hardware.rsplit_once('_')
        && let Some(mac) = mac_from_hex(address.as_bytes())
    {
        return Some(mac);
    }
    if let Some(pos) = upper.rfind("_C")
        && pos >= 12
        && let Some(mac) = boundary_mac(bytes, pos - 12)
    {
        return Some(mac);
    }
    None
}

/// `Bluetooth#Bluetooth<adapter>-<device>` and `BluetoothLE#BluetoothLE...`
/// endpoint IDs end with the device address.
pub(crate) fn endpoint_mac(id: &str) -> Option<String> {
    if !(id.starts_with("Bluetooth#Bluetooth") || id.starts_with("BluetoothLE#BluetoothLE")) {
        return None;
    }
    let tail = id.rsplit('-').next()?;
    if !tail.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
        return None;
    }
    let hex: Vec<u8> = tail.bytes().filter(|b| *b != b':').collect();
    mac_from_hex(&hex)
}

fn percent(ty: DEVPROPTYPE, bytes: &[u8]) -> Option<u8> {
    fn array<const N: usize>(data: &[u8]) -> Option<[u8; N]> {
        data.get(..N)?.try_into().ok()
    }
    let value: i64 = if ty == DEVPROP_TYPE_BYTE {
        *bytes.first()? as i64
    } else if ty == DEVPROP_TYPE_UINT16 {
        u16::from_le_bytes(array::<2>(bytes)?) as i64
    } else if ty == DEVPROP_TYPE_UINT32 {
        u32::from_le_bytes(array::<4>(bytes)?) as i64
    } else if ty == DEVPROP_TYPE_INT32 {
        i32::from_le_bytes(array::<4>(bytes)?) as i64
    } else if ty == DEVPROP_TYPE_UINT64 {
        u64::from_le_bytes(array::<8>(bytes)?).try_into().ok()?
    } else if ty == DEVPROP_TYPE_INT64 {
        i64::from_le_bytes(array::<8>(bytes)?)
    } else {
        return None;
    };
    (0..=100).contains(&value).then_some(value as u8)
}

fn read_guid(bytes: &[u8]) -> Option<GUID> {
    let data: [u8; 16] = bytes.get(..16)?.try_into().ok()?;
    Some(GUID::from_values(
        u32::from_le_bytes(data[0..4].try_into().ok()?),
        u16::from_le_bytes(data[4..6].try_into().ok()?),
        u16::from_le_bytes(data[6..8].try_into().ok()?),
        data[8..16].try_into().ok()?,
    ))
}

fn property(
    set: HDEVINFO,
    info: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    buf: &mut [u8],
) -> Option<(DEVPROPTYPE, usize)> {
    let mut ty = DEVPROPTYPE::default();
    let mut required = 0u32;
    // SAFETY: set and info come from the active enumeration; buf stays live for this call.
    unsafe {
        SetupDiGetDevicePropertyW(set, info, key, &mut ty, Some(buf), Some(&mut required), 0)
    }
    .ok()?;
    let len = required as usize;
    (len <= buf.len()).then_some((ty, len))
}

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: Handle was returned by SetupDiGetClassDevsW and is destroyed once here.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn scan(batch: &Batch) -> Option<(Batteries, Vec<String>)> {
    // SAFETY: Enumerates present PnP nodes only; the returned set is owned by DeviceSet.
    let set = unsafe {
        SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT)
    }
    .ok()?;
    if set.is_invalid() {
        return None;
    }
    let set = DeviceSet(set);
    let mut batteries = Batteries::default();
    let mut joybuds = Vec::new();
    let mut index = 0u32;
    loop {
        batch.remaining()?;
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: The set handle is live and info has cbSize initialized.
        match unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut info) } {
            Ok(()) => {}
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) => break,
            Err(_) => return None,
        }
        index += 1;
        let mut id = [0u16; 260];
        let mut required = 0u32;
        // SAFETY: The buffer is writable and sized in UTF-16 code units by the API.
        if unsafe { SetupDiGetDeviceInstanceIdW(set.0, &info, Some(&mut id), Some(&mut required)) }
            .is_err()
        {
            continue;
        }
        let instance = String::from_utf16_lossy(&id);
        let instance = instance
            .split('\0')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let container = || {
            let mut buf = [0u8; 32];
            property(set.0, &info, &DEVPKEY_Device_ContainerId, &mut buf)
                .filter(|(kind, _)| *kind == DEVPROP_TYPE_GUID)
                .and_then(|(_, len)| read_guid(&buf[..len]))
                .filter(|&guid| guid != GUID::zeroed() && guid != GUID::from_u128(u64::MAX.into()))
                .map(guid_text)
        };
        // 复用本轮在位枚举，绝不从上次蓝牙缓存推断接收器还在。
        if instance.starts_with(r"USB\VID_3654&PID_4255\")
            && let Some(name) = usb::topology::usb_product_name(&instance)
            && bt_ext::joybuds::is_receiver(&instance, &name)
            && let Some(id) = container()
        {
            joybuds.push(id);
        }
        if !PREFIXES.iter().any(|prefix| instance.starts_with(prefix)) {
            continue;
        }
        let mut buf = [0u8; 128];
        let Some((ty, len)) = property(set.0, &info, &BLUETOOTH_BATTERY, &mut buf) else {
            continue;
        };
        let Some(percent) = percent(ty, &buf[..len]) else {
            continue;
        };
        let container = container();
        let mac = mac_from_instance(&instance);
        if container.is_none() && mac.is_none() {
            continue;
        }
        batteries.insert(container, mac, percent);
    }
    Some((batteries, joybuds))
}

fn apply(base: Arc<Vec<Device>>, batteries: &Batteries) -> Arc<Vec<Device>> {
    let mut updated: Option<Vec<Device>> = None;
    for (index, device) in base.iter().enumerate() {
        let Some(charge) = batteries.for_device(device) else {
            continue;
        };
        if device.battery == Some(charge) {
            continue;
        }
        let list = updated.get_or_insert_with(|| base.as_ref().clone());
        list[index].battery = Some(charge);
    }
    updated.map(Arc::new).unwrap_or(base)
}

// 单轮所有集合共用一个截止时间；卸载信号也能打断正在等待的 HID 报告。
const BUDGET: Duration = Duration::from_secs(6);

pub(crate) struct Batch {
    pub stop: Event,
    pub deadline: Instant,
}

impl Batch {
    pub fn stopped(&self) -> bool {
        // SAFETY: stop 在整轮采集期间持有事件。
        unsafe { WaitForSingleObject(self.stop.handle(), 0) != WAIT_TIMEOUT }
    }

    pub fn remaining(&self) -> Option<Duration> {
        if self.stopped() {
            return None;
        }
        self.deadline.checked_duration_since(Instant::now())
    }

    /// Cancellable delay that wakes immediately if `stop` is signaled or `deadline` expires.
    pub fn sleep(&self, duration: Duration) -> bool {
        let Some(remaining) = self.remaining() else {
            return false;
        };
        let wait = remaining.min(duration);
        let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: `self.stop` remains valid for the duration of the wait.
        let waited = unsafe { WaitForSingleObject(self.stop.handle(), ms) == WAIT_TIMEOUT };
        waited && self.remaining().is_some()
    }
}

#[derive(Default)]
struct Readings {
    base: Arc<Vec<Device>>,
    bluetooth: Arc<Batteries>,
    bt_overrides: Arc<bt_ext::Overrides>,
    usb_snapshot: Arc<usb::UsbSnapshot>,
    phone: Option<bt_ext::phone_link::Reading>,
}

pub(crate) struct Reader {
    requests: Option<mpsc::SyncSender<Option<Arc<Vec<Device>>>>>,
    results: mpsc::Receiver<Readings>,
    last: Readings,
    stop: Event,
    worker: Worker,
    host: Option<Host>,
}

impl Reader {
    pub fn start(mta: Arc<Mta>, host: Option<Host>) -> windows::core::Result<Self> {
        let stop = Event::new()?;
        let exit = stop.clone();
        // 设备同时接入时合并积压的刷新请求。每次入队前都收走上一轮快照。
        let (requests, next) = mpsc::sync_channel(1);
        let (send, results) = mpsc::channel();
        let worker = Worker::spawn(mta, move |initialized| {
            let mut usb_cache = usb::Cache::default();
            let mut airpods_monitor = bt_ext::airpods::Monitor::new();
            let mut gatt_cache = bt_ext::bas_gatt::Cache::new();
            let mut huawei_cache = bt_ext::huawei::Cache::default();
            let mut bluetooth = Arc::new(Batteries::default());
            let mut base: Arc<Vec<Device>> = Arc::default();
            while let Ok(snapshot) = next.recv() {
                let batch = Batch {
                    stop: exit.clone(),
                    deadline: Instant::now() + BUDGET,
                };
                if batch.stopped() {
                    break;
                }
                let mut joybuds = Vec::new();
                if let Some((readings, receivers)) = scan(&batch) {
                    bluetooth = Arc::new(readings);
                    joybuds = receivers;
                }
                let phone = bt_ext::phone_link::read(&batch);
                usb_cache.scan(&batch);
                // 先完成 USB/HID 采集，再为没有 watch 快照的请求补查 WinRT；失败沿用上次设备列表。
                let current = if let Some(snapshot) = snapshot {
                    base = snapshot;
                    true
                } else if initialized.is_ok()
                    && batch.remaining().is_some()
                    && let Ok(rows) = discovery::find_all(&exit, batch.deadline)
                {
                    base = Arc::new(rows);
                    true
                } else {
                    false
                };
                // BAS 应看到本轮系统电量，以免对已有百分比的单电池设备重复读 0x2A19。
                let rows = apply(base.clone(), &bluetooth);
                let mut bt_overrides = bt_ext::collect_overrides(
                    &rows,
                    bt_ext::joybuds::receiver_id(&joybuds, &rows).filter(|_| current),
                    &mut airpods_monitor,
                    &mut gatt_cache,
                    current.then_some(&mut huawei_cache),
                    &batch,
                );
                if current {
                    usb::providers::bluetooth::collect(&rows, &mut bt_overrides, &batch);
                }
                let bt_overrides = Arc::new(bt_overrides);
                let usb_snapshot = Arc::new(usb::providers::gamepads::finish_snapshot(
                    usb_cache.snapshot(),
                    &rows,
                    &batch,
                ));
                if batch.stopped()
                    || send
                        .send(Readings {
                            base: rows,
                            bluetooth: bluetooth.clone(),
                            bt_overrides,
                            usb_snapshot,
                            phone,
                        })
                        .is_err()
                {
                    break;
                }
                if let Some(host) = host {
                    host.post(c"island.devices.battery");
                }
            }
        })?;
        Ok(Self {
            requests: Some(requests),
            results,
            last: Readings::default(),
            stop,
            worker,
            host,
        })
    }

    pub fn list(
        &mut self,
        base: Option<Arc<Vec<Device>>>,
        refresh: bool,
    ) -> windows::core::Result<Arc<Vec<Device>>> {
        if let Some(readings) = self.results.try_iter().last() {
            self.last = readings;
        }
        if (refresh || self.host.is_none())
            && let Err(mpsc::TrySendError::Disconnected(_)) =
                self.requests.as_ref().unwrap().try_send(base.clone())
        {
            return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
        }
        // 独立 LuaJIT 探针没有宿主消息泵，限时等本轮结果；宿主 VM 从不等待驱动。
        if self.host.is_none() {
            self.last = self
                .results
                .recv_timeout(BUDGET + CLOSE_TIMEOUT)
                .map_err(|_| timeout())?;
        }
        let rows = match base {
            Some(snapshot) => apply(snapshot, &self.last.bluetooth),
            None => self.last.base.clone(),
        };
        let rows = self.last.bt_overrides.apply(rows);
        let mut rows = self.last.usb_snapshot.apply(rows);
        if let Some(phone) = self
            .last
            .phone
            .and_then(|r| r.device(std::time::SystemTime::now()))
        {
            Arc::make_mut(&mut rows).push(phone);
        }
        Ok(rows)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _busy = self.host.map(Host::busy);
        let _ = self.stop.signal();
        self.requests.take();
        // 异常驱动迟迟不确认取消时，Worker 自持 DLL，等请求真正结束才释放内存并退出。
        self.worker.join(CLOSE_TIMEOUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Device, Kind};

    #[test]
    fn percent_accepts_integral_ranges_in_pnp_property_types() {
        assert_eq!(percent(DEVPROP_TYPE_BYTE, &[80]), Some(80));
        assert_eq!(percent(DEVPROP_TYPE_BYTE, &[101]), None);
        assert_eq!(percent(DEVPROP_TYPE_UINT16, &[100, 0]), Some(100));
        assert_eq!(percent(DEVPROP_TYPE_UINT32, &[64, 0, 0, 0]), Some(64));
        assert_eq!(
            percent(DEVPROP_TYPE_INT32, &[(-1_i32).to_le_bytes()].concat()),
            None
        );
        assert_eq!(
            percent(DEVPROP_TYPE_UINT64, &[0, 0, 0, 0, 0, 0, 0, 0]),
            Some(0)
        );
        assert_eq!(percent(DEVPROP_TYPE_GUID, &[80]), None);
        assert_eq!(percent(DEVPROP_TYPE_BYTE, &[]), None);
    }

    #[test]
    fn mac_is_extracted_from_bluetooth_device_nodes() {
        assert_eq!(
            mac_from_instance(r"BTHENUM\DEV_C0DA5E937D1D\7&ABC256E&0&BLUETOOTHDEVICE").as_deref(),
            Some("C0DA5E937D1D")
        );
        assert_eq!(
            mac_from_instance(
                r"BTHENUM\{0000111E-0000-1000-8000-00805F9B34FB}_HCIBYPASS_VID&0001027D_PID&4113\7&ABC256E&0&C0DA5E937D1D_C00000000"
            )
            .as_deref(),
            Some("C0DA5E937D1D")
        );
        assert_eq!(
            mac_from_instance(r"BTHLE\DEV_686CE63658BF\7&21716ED6&0&686CE63658BF").as_deref(),
            Some("686CE63658BF")
        );
        assert_eq!(
            mac_from_instance(r"BTHENUM\{0000110A-0000-1000-8000-00805F9B34FB}"),
            None
        );
        assert_eq!(
            mac_from_instance(r"BTHLEDEVICE\{0000180F-0000-1000-8000-00805F9B34FB}_DEV_VID&010123_PID&ABCD_123abc456def\8&2").as_deref(),
            Some("123ABC456DEF")
        );
        for id in [
            r"BTHLEDEVICE\{0000180F-0000-1000-8000-00805F9B34FB}\8&2",
            r"BTHLEDEVICE\{0000180F-0000-1000-8000-00805F9B34FB}_000000000000\8&2",
            r"BTHENUM\DEV_000000000000\0",
        ] {
            assert_eq!(mac_from_instance(id), None);
        }
    }

    #[test]
    fn endpoint_mac_supports_classic_and_le_ids() {
        for id in [
            "Bluetooth#Bluetoothbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d",
            "BluetoothLE#BluetoothLEbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d",
        ] {
            assert_eq!(endpoint_mac(id).as_deref(), Some("C0DA5E937D1D"));
        }
        assert_eq!(endpoint_mac("62B67117-2629-51E2-AB74-68BA54D06000"), None);
    }

    #[test]
    fn readings_override_by_container_or_mac_and_keep_lowest_value() {
        use crate::model::{Endpoint, Inventory, Source};
        let mut inventory = Inventory::default();
        let id = "62B67117-2629-51E2-AB74-68BA54D06000";
        inventory.change(
            (
                Source::Paired,
                "Bluetooth#Bluetoothbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d".into(),
            ),
            Some(Endpoint {
                physical_id: id.into(),
                name: "Headset".into(),
                kind: Kind::Headphones,
                connected: true,
                battery: None,
            }),
            |_| unreachable!(),
        );
        let device = &inventory.online()[0];
        assert_eq!(device.id, id);
        let mut batteries = Batteries::default();
        assert_eq!(batteries.for_device(device), None);
        // AEP 已按容器聚合，但 PnP 节点可能只提供 MAC；容器可用后优先按容器匹配。
        batteries.insert(None, Some("C0DA5E937D1D".into()), 60);
        assert_eq!(batteries.for_device(device), Some(60));
        batteries.insert(
            Some("62B67117-2629-51E2-AB74-68BA54D06000".into()),
            None,
            80,
        );
        batteries.insert(
            Some("62b67117-2629-51e2-ab74-68ba54d06000".into()),
            None,
            75,
        );
        assert_eq!(batteries.for_device(device), Some(75));
    }

    #[test]
    fn merge_updates_only_matched_batteries() {
        let mut mouse = Device::new(
            "Bluetooth#Bluetoothbc:cd:99:f8:55:88-c0:da:5e:93:7d:1d".into(),
            "Mouse".into(),
            Kind::Bluetooth,
            true,
            true,
        );
        mouse.macs = vec!["C0DA5E937D1D".into()];
        mouse.battery = Some(30);
        let base = Arc::new(vec![
            Device::new(
                "62B67117-2629-51E2-AB74-68BA54D06000".into(),
                "Headphones".into(),
                Kind::Headphones,
                true,
                true,
            ),
            mouse,
            Device::new("other".into(), "Speaker".into(), Kind::Speaker, true, false),
        ]);
        let mut batteries = Batteries::default();
        batteries.insert(
            Some("62b67117-2629-51e2-ab74-68ba54d06000".into()),
            None,
            80,
        );
        batteries.insert(None, Some("C0DA5E937D1D".into()), 30);
        let merged = apply(Arc::clone(&base), &batteries);
        assert_eq!(merged[0].battery, Some(80));
        assert_eq!(merged[1].battery, Some(30));
        assert_eq!(merged[2].battery, None);
        assert_eq!(base[0].battery, None);
        assert_eq!(base[1].battery, Some(30));
        // Unchanged readings keep the original allocation.
        let same = apply(Arc::clone(&merged), &batteries);
        assert!(Arc::ptr_eq(&merged, &same));
    }
}
