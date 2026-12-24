//! 设备能力只从当前家庭的目录和已发布的 MIoT 规格解析，不接受 Lua 指定物理地址。
use mijia_desktop::{
    capabilities::{property_write_allowed, resolve_device_capabilities},
    cloud::Cloud,
    models::{Device, DevicePanel, Property},
    spec::{SpecRepository, validate_value, values_equal},
};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};

use crate::{Result, reason};

struct Field {
    key: &'static str,
    property: Property,
    writable: bool,
}

fn fields(device: &Device, panel: &DevicePanel) -> Vec<Field> {
    // 拆分通道、成组设备和无线开关需要额外路由及模式检查，不能当单路继电器使用。
    if panel.did != device.did
        || panel.model != device.model
        || !device.online
        || device.shared_read_only
        || device.split_route.is_some()
        || device.control_group.is_some()
        || device.group_members.is_some()
        || panel.route_did.is_some()
        || panel.unsupported_reason.is_some()
    {
        return vec![];
    }
    let caps = resolve_device_capabilities(panel);
    let mut result = vec![];
    for binding in &caps.properties {
        let Some(p) = panel
            .services
            .iter()
            .flat_map(|s| &s.properties)
            .find(|p| (p.siid, p.piid) == (binding.siid, binding.piid))
        else {
            continue;
        };
        let (key, writable) = match (
            caps.category.as_deref(),
            binding.role.as_str(),
            binding.kind.as_str(),
        ) {
            (Some("light"), "light.on", "power")
            | (Some("outlet"), "outlet.on" | "switch.on", "power") => ("power", true),
            (Some("light"), "light.brightness", "range")
                if p.value_range.as_deref().is_some_and(|r| {
                    matches!(r, [min, max, step] if *min >= 0. && *max <= 100. && min < max
                        && *step >= 1. && *step <= max - min && r.iter().all(|n| n.fract() == 0.))
                }) =>
            {
                ("brightness", true)
            }
            (_, "environment.temperature", "reading") if p.unit.as_deref() == Some("celsius") => {
                ("temperature", false)
            }
            (_, "environment.relative-humidity", "reading") => ("humidity", false),
            _ => continue,
        };
        result.push(Field {
            key,
            property: p.clone(),
            writable: writable && property_write_allowed(panel, p.siid, p.piid),
        });
    }
    // 同名能力不能任取第一路；亮度必须属于同一盏灯。
    let mut counts = HashMap::new();
    for f in &result {
        *counts.entry(f.key).or_insert(0) += 1;
    }
    result.retain(|f| counts[f.key] == 1);
    let service = result
        .iter()
        .find(|f| f.key == "power")
        .map(|f| f.property.siid);
    result.retain(|f| f.key != "brightness" || Some(f.property.siid) == service);
    result
}

// 只采信目标地址唯一且成功的回执。缺项、重复项、失败码都不能推断为关。
fn reported<'a>(rows: &'a [Value], id: &str, siid: u32, piid: u32) -> Option<&'a Value> {
    let mut matched = rows.iter().filter(|r| {
        mijia_desktop::models::id(&r["did"]) == id && r["siid"] == siid && r["piid"] == piid
    });
    let row = matched.next()?;
    if row["code"] != 0 || matched.next().is_some() {
        return None;
    }
    row.get("value")
}

#[derive(Default)]
pub(crate) struct Devices {
    pub(crate) inventory: Vec<Device>,
    controls: HashMap<String, Vec<Field>>,
}

impl Devices {
    pub(crate) async fn read(
        &mut self,
        cloud: &Cloud,
        specs: &SpecRepository,
        ids: Vec<String>,
    ) -> Result<Value> {
        self.controls.clear();
        for id in ids {
            let Some(device) = self
                .inventory
                .iter()
                .find(|d| d.did == id && d.online && !d.shared_read_only)
            else {
                continue;
            };
            let bindings = match specs.panel(device).await {
                Ok(panel) => fields(device, &panel),
                // 单台设备缺少有效描述时，不影响其他设备的批量读取。
                Err(e)
                    if matches!(e.kind.as_str(), "unsupported" | "invalidInput" | "protocol") =>
                {
                    vec![]
                }
                Err(e) => return Err(reason(e)),
            };
            self.controls.insert(id, bindings);
        }
        let rows = self.sample(cloud, None).await?;
        Ok(self.apply(&rows, None))
    }

    async fn sample(&self, cloud: &Cloud, only: Option<&str>) -> Result<Vec<Value>> {
        let mut params = vec![];
        for (id, fields) in &self.controls {
            if only.is_some_and(|target| target != id) {
                continue;
            }
            for field in fields {
                let p = &field.property;
                params.push(json!({"did":id,"siid":p.siid,"piid":p.piid}));
            }
        }
        if params.is_empty() {
            Ok(vec![])
        } else {
            cloud.read(params).await.map_err(reason)
        }
    }

    fn apply(&mut self, rows: &[Value], only: Option<&str>) -> Value {
        let mut cards = json!({});
        for (id, fields) in &mut self.controls {
            if only.is_some_and(|target| target != id) {
                continue;
            }
            let mut card = json!({"supported":!fields.is_empty()});
            for field in fields {
                let p = &mut field.property;
                p.value = reported(rows, id, p.siid, p.piid)
                    .filter(|v| validate_value(p, v).is_ok())
                    .cloned();
                if let Some(value) = &p.value {
                    card[field.key] =
                        json!({"value":value,"writable":field.writable,"range":p.value_range});
                }
            }
            cards[id] = card;
        }
        cards
    }

    fn target(&self, id: &str, key: &str, value: &Value) -> Result<(u32, u32)> {
        let fields = self.controls.get(id).ok_or("stale")?;
        let p = &fields
            .iter()
            .find(|f| f.key == key && f.writable)
            .ok_or("unsupported")?
            .property;
        if p.value.is_none() || validate_value(p, value).is_err() {
            return Err("invalid");
        }
        if key == "brightness"
            && !fields
                .iter()
                .any(|f| f.key == "power" && f.property.value == Some(Value::Bool(true)))
        {
            return Err("stale");
        }
        Ok((p.siid, p.piid))
    }

    pub(crate) async fn write(
        &mut self,
        cloud: &Cloud,
        id: &str,
        key: &str,
        value: Value,
    ) -> Result<Value> {
        let (siid, piid) = self.target(id, key, &value)?;
        // 超时或服务端已接收都不重发。只复核目标设备，绝不把请求值当作读数。
        for field in self.controls.get_mut(id).ok_or("stale")? {
            field.property.value = None;
        }
        cloud
            .write(id, siid, piid, value.clone())
            .await
            .map_err(reason)?;
        for delay in [350, 1000] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let rows = self.sample(cloud, Some(id)).await?;
            if reported(&rows, id, siid, piid).is_some_and(|v| values_equal(v, &value)) {
                let cards = self.apply(&rows, Some(id));
                if cards[id][key].is_object() {
                    return Ok(cards);
                }
            }
        }
        Err("unconfirmed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_desktop::spec::parse_panel;

    fn lamp() -> (Device, DevicePanel) {
        let d: Device = serde_json::from_value(json!({
            "did":"lamp","model":"test.light.1","online":true,"name":"台灯",
            "roomId":"5","roomName":"书房"
        }))
        .unwrap();
        // 刻意不用常见的 2/1，确保地址来自规格而非硬编码。
        let panel = parse_panel(
            &d,
            &json!({
                "type":"urn:miot-spec-v2:device:light:0000A001:test-1:1",
                "services":[{"iid":8,"type":"urn:miot-spec-v2:service:light:00007802:test-1:1",
                    "properties":[
                        {"iid":3,"type":"urn:miot-spec-v2:property:on:00000006:test-1:1",
                         "format":"bool","access":["read","write"]},
                        {"iid":6,"type":"urn:miot-spec-v2:property:brightness:0000000D:test-1:1",
                         "format":"uint8","access":["read","write"],"value-range":[5,100,5]}
                    ]}]
            }),
        )
        .unwrap();
        (d, panel)
    }

    #[test]
    fn only_confirmed_properties_can_be_written() {
        let (d, panel) = lamp();
        let mut devices = Devices::default();
        devices.controls.insert(d.did.clone(), fields(&d, &panel));
        let write = |state: &Devices, n| state.target("lamp", "brightness", &json!(n));
        assert!(write(&devices, 35).is_err());
        let mut rows = [
            json!({"did":"lamp","siid":8,"piid":3,"value":true,"code":0}),
            json!({"did":"lamp","siid":8,"piid":6,"value":55,"code":0}),
        ];
        let data = devices.apply(&rows, None);
        assert_eq!(data["lamp"]["power"]["value"], true);
        assert_eq!(devices.target("lamp", "power", &json!(false)), Ok((8, 3)));
        assert_eq!(write(&devices, 35), Ok((8, 6)));
        assert!(write(&devices, 36).is_err());
        assert!(write(&devices, 105).is_err());
        assert!(devices.target("other", "power", &json!(true)).is_err());
        rows[0]["value"] = json!(false);
        assert_eq!(devices.apply(&rows, None)["lamp"]["power"]["value"], false);
        assert!(write(&devices, 50).is_err());
        assert!(
            devices.apply(&[rows[0].clone(), rows[0].clone()], None)["lamp"]
                .get("power")
                .is_none()
        );
        rows[0]["code"] = json!(-1);
        assert!(devices.apply(&rows, None)["lamp"].get("power").is_none());
        assert!(devices.target("lamp", "power", &json!(true)).is_err());
    }

    #[test]
    fn batch_routes_by_device_and_keeps_environment_read_only() {
        let (mut outlet, _) = lamp();
        outlet.did = "plug".into();
        outlet.model = "test.plug.1".into();
        let plug = parse_panel(
            &outlet,
            &json!({
                "type":"urn:miot-spec-v2:device:outlet:0000A002:test-1:1",
                "services":[{"iid":4,"type":"urn:miot-spec-v2:service:outlet:00007803:test-1:1",
                    "properties":[{"iid":7,"type":"urn:miot-spec-v2:property:on:00000006:test-1:1",
                    "format":"bool","access":["read","write"]}]}]
            }),
        )
        .unwrap();
        let (mut sensor, _) = lamp();
        sensor.did = "sensor".into();
        sensor.model = "test.sensor.1".into();
        let env = parse_panel(&sensor, &json!({
            "type":"urn:miot-spec-v2:device:temperature-humidity-sensor:0000A00A:test-1:1",
            "services":[{"iid":4,"type":"urn:miot-spec-v2:service:environment:0000780A:test-1:1",
                "properties":[
                    {"iid":7,"type":"urn:miot-spec-v2:property:temperature:00000020:test-1:1",
                     "format":"float","unit":"celsius","access":["read"]},
                    {"iid":9,"type":"urn:miot-spec-v2:property:relative-humidity:0000000C:test-1:1",
                     "format":"uint8","unit":"percentage","access":["read"]}
                ]}]
        })).unwrap();
        assert!(fields(&sensor, &plug).is_empty());
        let mut devices = Devices::default();
        devices
            .controls
            .insert(outlet.did.clone(), fields(&outlet, &plug));
        devices
            .controls
            .insert(sensor.did.clone(), fields(&sensor, &env));
        let cards = devices.apply(
            &[
                json!({"did":"sensor","siid":4,"piid":7,"code":0,"value":21.5}),
                json!({"did":"plug","siid":4,"piid":7,"code":0,"value":false}),
                json!({"did":"sensor","siid":4,"piid":9,"code":0,"value":49}),
            ],
            None,
        );
        assert_eq!(cards["sensor"]["temperature"]["value"], 21.5);
        assert_eq!(cards["sensor"]["humidity"]["value"], 49);
        assert!(devices.target("sensor", "temperature", &json!(22)).is_err());
        assert_eq!(devices.target("plug", "power", &json!(true)), Ok((4, 7)));
        assert!(devices.target("plug", "power", &json!(1)).is_err());
    }

    #[test]
    fn refuse_shared_offline_and_ambiguous_outputs() {
        let (mut d, mut panel) = lamp();
        d.shared_read_only = true;
        assert!(fields(&d, &panel).is_empty());
        d.shared_read_only = false;
        d.online = false;
        assert!(fields(&d, &panel).is_empty());
        d.online = true;
        let mut second = panel.services[0].properties[0].clone();
        second.piid += 1;
        panel.services[0].properties.push(second);
        assert!(fields(&d, &panel).is_empty());
    }
}
