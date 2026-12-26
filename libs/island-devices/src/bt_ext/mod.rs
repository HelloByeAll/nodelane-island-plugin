//! Bluetooth battery enhancements (BLE GATT BAS 1.1, AirPods Continuity, Huawei SPP) and Xbox Wireless Adapter.

pub(crate) mod airpods;
pub(crate) mod bas_gatt;
pub(crate) mod huawei;
pub(crate) mod joybuds;
pub(crate) mod phone_link;
pub(crate) mod xbox;

use std::{collections::BTreeMap, sync::Arc, time::Instant};

use crate::{
    battery::Batch,
    model::{Device, DeviceParts},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BtDeviceOverride {
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub approximate: bool,
    pub parts: Option<DeviceParts>,
}

#[derive(Default)]
pub(crate) struct Overrides {
    /// Keyed by uppercase device `id` (container GUID or `xbox:...` or endpoint ID).
    pub by_id: BTreeMap<String, BtDeviceOverride>,
    /// Keyed by uppercase 12-hex Bluetooth MAC.
    pub by_mac: BTreeMap<String, BtDeviceOverride>,
    by_classic: BTreeMap<u64, BtDeviceOverride>,
    // 仅有经典蓝牙配对时推断的 Pro 广播，不能覆盖 Windows 或已确认身份的读数。
    nearby_pro: Option<(String, BtDeviceOverride)>,
    // USB 音频端点可能在耳机关机后仍启用；即使未再触发后台采集，也要让广播读数到期。
    joybuds: Option<(String, Instant, BtDeviceOverride)>,
}

impl Overrides {
    pub fn apply(&self, base: Arc<Vec<Device>>) -> Arc<Vec<Device>> {
        if self.by_classic.is_empty()
            && self.by_id.is_empty()
            && self.by_mac.is_empty()
            && self.nearby_pro.is_none()
            && self.joybuds.is_none()
        {
            return base;
        }
        let mut updated: Option<Vec<Device>> = None;
        for (idx, dev) in base.iter().enumerate() {
            let classic = dev
                .classic_address
                .and_then(|address| self.by_classic.get(&address));
            let fallback = self
                .by_id
                .get(&dev.id.to_ascii_uppercase())
                .or_else(|| dev.macs.iter().find_map(|m| self.by_mac.get(m)))
                .or_else(|| {
                    let (id, until, reading) = self.joybuds.as_ref()?;
                    (dev.connected
                        && !dev.bluetooth
                        && id.eq_ignore_ascii_case(&dev.id)
                        && Instant::now() < *until)
                        .then_some(reading)
                })
                .or_else(|| {
                    let (id, reading) = self.nearby_pro.as_ref()?;
                    (dev.connected && dev.battery.is_none() && id.eq_ignore_ascii_case(&dev.id))
                        .then_some(reading)
                });
            let Some(ov) = classic.or(fallback) else {
                continue;
            };
            let next_battery = ov
                .battery
                .or_else(|| fallback.and_then(|v| v.battery))
                .or(dev.battery);
            let next_charging = ov
                .charging
                .or_else(|| fallback.and_then(|v| v.charging))
                .or(dev.charging);
            let next_approx = dev.approximate || ov.approximate;
            let next_parts = ov.parts.or(dev.parts);
            if dev.battery == next_battery
                && dev.charging == next_charging
                && dev.approximate == next_approx
                && dev.parts == next_parts
            {
                continue;
            }
            let list = updated.get_or_insert_with(|| base.as_ref().clone());
            list[idx].battery = next_battery;
            list[idx].charging = next_charging;
            list[idx].approximate = next_approx;
            list[idx].parts = next_parts;
        }
        updated.map(Arc::new).unwrap_or(base)
    }
}

pub(crate) fn collect_overrides(
    base: &[Device],
    joybuds: Option<&str>,
    airpods_monitor: &mut airpods::Monitor,
    gatt_cache: &mut bas_gatt::Cache,
    huawei_cache: Option<&mut huawei::Cache>,
    batch: &Batch,
) -> Overrides {
    let mut out = Overrides::default();
    gatt_cache.collect(base, &mut out, batch);
    airpods_monitor.collect(base, joybuds, &mut out, batch);
    // 失败时可用旧快照展示系统电量，但不能据此发起连接。
    if let Some(cache) = huawei_cache {
        cache.collect(base, &mut out, batch);
    }
    xbox::collect_batteries(base, &mut out);
    out
}
