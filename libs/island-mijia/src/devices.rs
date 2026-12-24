//! 设备能力只从当前家庭的目录和已发布的 MIoT 规格解析，不接受 Lua 指定物理地址。
use mijia_desktop::{
    capabilities::{property_write_allowed, resolve_device_capabilities},
    cloud::Cloud,
    models::{Device, DevicePanel, Property},
    router,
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

pub(crate) fn control(key: &str) -> bool {
    matches!(
        key,
        "power"
            | "leftPower"
            | "rightPower"
            | "brightness"
            | "colorTemperature"
            | "targetTemperature"
            | "targetHumidity"
            | "speed"
            | "leftTemperature"
            | "rightTemperature"
            | "upperTemperature"
            | "lowerTemperature"
            | "footTemperature"
            | "backTemperature"
    )
}

fn adjustable(p: &Property) -> bool {
    // 步进器与 MIoT 必须共享同一组有效刻度，不能把末尾不足一步的值下发给设备。
    if let Some([min, max, step]) = p.value_range.as_deref() {
        return *min >= -100.
            && *max <= 20000.
            && *step >= 0.1
            && *step <= max - min
            && [min, max, step].iter().all(|v| (**v * 10.).fract() == 0.)
            && ((max - min) / step - ((max - min) / step).round()).abs() < 1e-6;
    }
    p.value_list.as_ref().is_some_and(|items| {
        (2..=16).contains(&items.len())
            && items.iter().all(|item| {
                item.value
                    .as_f64()
                    .is_some_and(|v| (0.0..=20000.).contains(&v) && v.fract() == 0.)
            })
    })
}

fn blanket(panel: &DevicePanel, result: &mut Vec<Field>) {
    // 与上游 living-details.ts 对齐：仅完整规格版本、服务、属性地址和名称全部匹配才区分温区。
    let model = panel
        .spec_type
        .as_deref()
        .and_then(|s| s.strip_prefix("urn:miot-spec-v2:device:electric-blanket:0000A069:"));
    // D02 的两个发布版本均为 2/4 两个独立开关，各自的 4 号属性为目标温度。
    let separate = matches!(model, Some("miaomiaoce-d02:1" | "miaomiaoce-d02:2"));
    let single = panel
        .services
        .iter()
        .filter(|s| s.name == "electric-blanket")
        .count()
        == 1;
    let mut remote = None;
    for s in &panel.services {
        for p in &s.properties {
            let key = match (s.name.as_str(), p.name.as_str()) {
                ("recommended-standard", "remote-controllable") => "remote",
                ("electric-blanket", "on") if separate => match (p.siid, p.piid) {
                    (2, 1) => "leftPower",
                    (4, 1) => "rightPower",
                    _ => continue,
                },
                ("electric-blanket", "on") => "power",
                (
                    "electric-blanket",
                    "target-temperature" | "left-temperature" | "right-temperature",
                ) if p.unit.as_deref() == Some("celsius") => {
                    match (model, p.siid, p.piid, p.name.as_str()) {
                        (Some("qushui-g3:1"), 2, 4, "target-temperature") => "upperTemperature",
                        (Some("qushui-g3:1"), 2, 5, "target-temperature") => "lowerTemperature",
                        (_, 2, 4, "target-temperature") if separate => "leftTemperature",
                        (_, 4, 4, "target-temperature") if separate => "rightTemperature",
                        (Some("jipin-snt1sk:1"), 2, 4, "target-temperature")
                        | (Some("caih-1866:2"), 3, 3, "left-temperature") => "leftTemperature",
                        (Some("jipin-snt1sk:1"), 2, 5, "target-temperature")
                        | (Some("caih-1866:2"), 3, 4, "right-temperature") => "rightTemperature",
                        (Some("caih-z1a:1"), 3, 3, "left-temperature") => "footTemperature",
                        (Some("caih-z1a:1"), 3, 4, "right-temperature") => "backTemperature",
                        (
                            Some("qushui-g3:1" | "jipin-snt1sk:1" | "caih-z1a:1" | "caih-1866:2"),
                            _,
                            _,
                            _,
                        ) => continue,
                        (_, _, _, "target-temperature") if single && !separate => {
                            "targetTemperature"
                        }
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let unique = s.siid != 0
                && p.siid == s.siid
                && p.piid != 0
                && panel
                    .services
                    .iter()
                    .filter(|other| other.siid == s.siid)
                    .count()
                    == 1
                && s.properties
                    .iter()
                    .filter(|other| other.piid == p.piid)
                    .count()
                    == 1;
            let readable =
                unique && p.unsupported_reason.is_none() && p.access.iter().any(|a| a == "read");
            let boolean = p.format == "bool" && p.value_list.is_none() && p.value_range.is_none();
            if key == "remote" {
                // 联锁属性存在但有歧义或不可读时，不能按「没有联锁」处理。
                if remote.is_some() || !readable || !boolean {
                    result.clear();
                    return;
                }
                remote = Some(p);
            } else if readable
                && p.access.iter().any(|a| a == "write")
                && (if key.ends_with("Temperature") {
                    !matches!(p.format.as_str(), "string" | "bool")
                        && adjustable(p)
                        && p.value_list.is_none()
                        && p.value_range
                            .as_ref()
                            .is_some_and(|r| r[0] >= 0. && r[1] <= 100.)
                } else {
                    boolean
                })
            {
                result.push(Field {
                    key,
                    property: p.clone(),
                    writable: property_write_allowed(panel, p.siid, p.piid),
                });
            }
        }
    }
    if let Some(p) = remote {
        result.push(Field {
            key: "remote",
            property: p.clone(),
            writable: false,
        });
    }
}

fn direct(device: &Device) -> bool {
    // 拆分通道、成组设备和无线开关需要额外路由及模式检查，不能当单路继电器使用。
    device.online
        && !device.shared_read_only
        && device.unsupported_reason.is_none()
        && device.split_route.is_none()
        && device.control_group.is_none()
        && device.group_members.is_none()
}

fn artwork(device: &Device) -> Vec<&str> {
    // 与米家产品页一致，自定义封面优先。仅向小米图床发请求，签名参数原样保留。
    let mut urls = Vec::new();
    for url in [&device.custom_icon, &device.product_icon, &device.icon]
        .into_iter()
        .flatten()
    {
        let Some((scheme, rest)) = url.split_once("://") else {
            continue;
        };
        let Some((host, _)) = rest.split_once('/') else {
            continue;
        };
        if url.len() > 4096
            || url.chars().any(|c| c.is_control() || c.is_whitespace())
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            continue;
        }
        let host = host.to_ascii_lowercase();
        let fds = host.ends_with(".fds.api.mi-img.com") || host.ends_with(".fds.api.xiaomi.com");
        // 老版自定义封面仅允许上游认可的两个 FDS 域使用 HTTP。
        if (scheme == "https"
            && (fds
                || host.ends_with(".mi-img.com")
                || host.ends_with(".api.xiaomi.net")
                || host.ends_with(".mifile.cn"))
            || scheme == "http" && fds)
            && !urls.contains(&url.as_str())
        {
            urls.push(url.as_str());
        }
    }
    urls
}

fn fields(device: &Device, panel: &DevicePanel) -> Vec<Field> {
    if panel.did != device.did
        || panel.model != device.model
        || !direct(device)
        || panel.route_did.is_some()
        || panel.unsupported_reason.is_some()
    {
        return vec![];
    }
    let caps = resolve_device_capabilities(panel);
    let category = caps.category.as_deref().unwrap_or_default();
    // 空调伴侣的电源和模式有独立的联锁流程，不走通用空调写入。
    let climate = matches!(
        category,
        "fan"
            | "air-purifier"
            | "humidifier"
            | "dehumidifier"
            | "heater"
            | "thermostat"
            | "fresh-air"
            | "air-conditioner"
    ) && !device.model.contains(".acpartner.")
        && !matches!(
            device.model.as_str(),
            "line.airc.ktbl"
                | "line.airc.fktbl"
                | "line.airc.air02"
                | "fawad.airc.5001"
                | "fawad.airc.5101"
        );
    let mut result = vec![];
    if category == "electric-blanket" {
        blanket(panel, &mut result);
    }
    for binding in &caps.properties {
        let Some(p) = panel
            .services
            .iter()
            .flat_map(|s| &s.properties)
            .find(|p| (p.siid, p.piid) == (binding.siid, binding.piid))
        else {
            continue;
        };
        let primary = binding.service == category
            || category == "fresh-air"
                && matches!(binding.service.as_str(), "air-fresh" | "ventilator");
        let key = match (category, binding.role.as_str(), binding.kind.as_str()) {
            ("light", "light.on", "power") | ("outlet", "outlet.on" | "switch.on", "power") => {
                "power"
            }
            ("light", "light.brightness", "range")
                if adjustable(p)
                    && p.value_range
                        .as_ref()
                        .is_some_and(|r| r[0] >= 0. && r[1] <= 100.) =>
            {
                "brightness"
            }
            ("light", "light.color-temperature", "range")
                if p.unit.as_deref() == Some("kelvin") && adjustable(p) =>
            {
                "colorTemperature"
            }
            (_, _, "power") if climate && primary => "power",
            (_, _, "range")
                if climate
                    && primary
                    && p.name == "target-temperature"
                    && p.unit.as_deref() == Some("celsius")
                    && adjustable(p) =>
            {
                "targetTemperature"
            }
            ("humidifier" | "dehumidifier", _, "range")
                if primary && p.name == "target-humidity" && adjustable(p) =>
            {
                "targetHumidity"
            }
            (_, _, "range" | "enum")
                if climate
                    && (primary || binding.service == "fan-control")
                    && matches!(
                        p.name.as_str(),
                        "fan-level" | "speed-level" | "fan-speed" | "wind-speed"
                    )
                    && adjustable(p) =>
            {
                "speed"
            }
            (
                _,
                "environment.temperature"
                | "electric-blanket.temperature"
                | "temperature-humidity-sensor.temperature",
                "reading",
            ) if p.unit.as_deref() == Some("celsius") => "temperature",
            (
                _,
                "environment.relative-humidity" | "temperature-humidity-sensor.relative-humidity",
                "reading",
            ) => "humidity",
            (_, "environment.pm2.5-density", "reading") => "pm25",
            (_, "environment.co2-density", "reading") => "co2",
            (_, "battery.battery-level" | "single-use-battery.battery-level", "reading")
                if matches!(p.unit.as_deref(), Some("percentage" | "percent")) =>
            {
                "battery"
            }
            (_, "electric-blanket.water-level" | "humidifier.water-level", "reading")
                if p.value_list.is_some() || p.unit.as_deref() == Some("percentage") =>
            {
                "water"
            }
            ("curtain", "curtain.current-position", "reading")
                if matches!(p.unit.as_deref(), Some("percentage" | "percent")) =>
            {
                "position"
            }
            ("magnet-sensor", "magnet-sensor.contact-state", "reading")
                if p.format == "bool" && p.value_list.is_none() =>
            {
                "contact"
            }
            ("occupancy-sensor", "occupancy-sensor.occupancy-status", "reading")
                if p.format == "bool" && p.value_list.is_none() =>
            {
                "occupied"
            }
            ("vacuum" | "washer" | "motion-sensor", _, "reading")
                if primary && p.name == "status" && p.value_list.is_some() =>
            {
                "state"
            }
            ("occupancy-sensor", "occupancy-sensor.occupancy-status", "reading")
                if primary && p.value_list.is_some() =>
            {
                "state"
            }
            _ => continue,
        };
        result.push(Field {
            key,
            property: p.clone(),
            writable: control(key) && property_write_allowed(panel, p.siid, p.piid),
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
    result.retain(|f| match f.key {
        "brightness" | "colorTemperature" => Some(f.property.siid) == service,
        "leftTemperature" => counts.contains_key("leftPower") || service.is_some(),
        "rightTemperature" => counts.contains_key("rightPower") || service.is_some(),
        "power" | "leftPower" | "rightPower" => true,
        _ => !f.writable || service.is_some(),
    });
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
        let mut routers = vec![];
        for id in ids {
            let Some(device) = self.inventory.iter().find(|d| d.did == id) else {
                continue;
            };
            if !direct(device) {
                self.controls.insert(id, vec![]);
                continue;
            }
            // 小米路由器可能只有网关协议、没有公开面板，由上游决定能否补读 MIoT。
            if device.model.contains(".router.")
                || device
                    .spec_type
                    .as_deref()
                    .is_some_and(|t| t.starts_with("urn:miot-spec-v2:device:router:"))
            {
                routers.push(device.clone());
                continue;
            }
            let bindings = match specs.panel(device).await {
                Ok(panel)
                    if panel
                        .spec_type
                        .as_deref()
                        .is_some_and(|t| t.starts_with("urn:miot-spec-v2:device:router:")) =>
                {
                    routers.push(device.clone());
                    continue;
                }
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
        let mut cards = self.apply(&rows, None);
        for device in routers {
            cards[&device.did] = match router::load(cloud, specs, &device).await {
                Ok(report) => json!({"supported":true,"router":report}),
                Err(e)
                    if matches!(
                        e.kind.as_str(),
                        "authExpired" | "rateLimited" | "clientWithdrawn"
                    ) =>
                {
                    return Err(reason(e));
                }
                // 路由器拒绝或暂不可达时，其余设备仍能正常展示。
                Err(_) => json!({"supported":true,"router":{}}),
            };
        }
        // 大家庭目录不携带成批的签名地址，只给本次勾选的设备附图，离线设备也可显示。
        for device in &self.inventory {
            if let Some(card) = cards.get_mut(&device.did) {
                card["artwork"] = json!(artwork(device));
            }
        }
        Ok(cards)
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
            let locked = fields.iter().any(|field| {
                field.key == "remote"
                    && reported(rows, id, field.property.siid, field.property.piid)
                        != Some(&Value::Bool(true))
            });
            if locked {
                card["locked"] = json!(true);
            }
            for field in fields {
                let p = &mut field.property;
                p.value = reported(rows, id, p.siid, p.piid)
                    .filter(|v| validate_value(p, v).is_ok())
                    .filter(|v| {
                        v.is_number()
                            || (v.is_boolean()
                                && matches!(
                                    field.key,
                                    "contact"
                                        | "occupied"
                                        | "remote"
                                        | "power"
                                        | "leftPower"
                                        | "rightPower"
                                ))
                    })
                    .cloned();
                if let Some(value) = &p.value {
                    let writable = field.writable && (!locked || value == true);
                    let mut item = json!({"value":value,"writable":writable});
                    if let Some(range) = &p.value_range {
                        item["range"] = json!(range);
                    }
                    if let Some(list) = &p.value_list {
                        let label = |choice: &mijia_desktop::models::ValueLabel| {
                            choice
                                .localized_description
                                .as_ref()
                                .unwrap_or(&choice.description)
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(28)
                                .collect::<String>()
                        };
                        if let Some(choice) = list.iter().find(|c| values_equal(&c.value, value)) {
                            item["label"] = json!(label(choice));
                        }
                        if writable {
                            item["choices"] = Value::Array(
                                list.iter()
                                    .map(|c| json!({"value":c.value,"label":label(c)}))
                                    .collect(),
                            );
                        }
                    }
                    card[field.key] = item;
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
        let on = |key| {
            fields
                .iter()
                .any(|f| f.key == key && f.property.value == Some(Value::Bool(true)))
        };
        if value != false && fields.iter().any(|f| f.key == "remote") && !on("remote") {
            return Err("denied");
        }
        if !matches!(key, "power" | "leftPower" | "rightPower")
            && !(on("power")
                || key == "leftTemperature" && on("leftPower")
                || key == "rightTemperature" && on("rightPower"))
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
        // 水暖毯的远程许可可能随时失效。除关机外逐次重新核实，绝不使用本地缓存放行。
        if value != false
            && let Some(remote) = self.controls[id].iter().find(|f| f.key == "remote")
        {
            let p = &remote.property;
            let rows = cloud
                .read(vec![json!({"did":id,"siid":p.siid,"piid":p.piid})])
                .await
                .map_err(reason)?;
            if reported(&rows, id, p.siid, p.piid) != Some(&Value::Bool(true)) {
                return Err("denied");
            }
        }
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
    fn covers_are_ordered_deduplicated_and_limited_to_image_hosts() {
        let (mut d, _) = lamp();
        let cover = "http://cdn.cnbj1.fds.api.mi-img.com/custom.png?s=abc";
        let product = "https://cdn.fds.api.xiaomi.com/product.png";
        d.custom_icon = Some(cover.into());
        d.product_icon = Some(product.into());
        d.icon = d.custom_icon.clone();
        assert_eq!(artwork(&d), [cover, product]);
        d.custom_icon = Some("https://fake.mi-img.com.invalid/a".into());
        d.icon = Some("https://localhost@cdn.fds.api.xiaomi.com/a".into());
        assert_eq!(artwork(&d), [product]);
    }

    #[test]
    fn blanket_zones_need_the_right_spec_and_permission() {
        let (mut d, _) = lamp();
        d.model = "jipin.blanket.snt1sk".into();
        let mut panel = parse_panel(&d, &json!({
            "type":"urn:miot-spec-v2:device:electric-blanket:0000A069:jipin-snt1sk:1",
            "services":[{"iid":2,"type":"urn:miot-spec-v2:service:electric-blanket:00007844:jipin-snt1sk:1",
                "properties":[
                    {"iid":1,"type":"urn:miot-spec-v2:property:on:00000006","format":"bool","access":["read","write"]},
                    {"iid":4,"type":"urn:miot-spec-v2:property:target-temperature:00000021","format":"uint8","unit":"celsius","access":["read","write"],"value-range":[20,65,1]},
                    {"iid":5,"type":"urn:miot-spec-v2:property:target-temperature:00000021","format":"uint8","unit":"celsius","access":["read","write"],"value-range":[20,65,1]}
                ]},{"iid":3,"type":"urn:miot-spec-v2:service:recommended-standard:00007801",
                "properties":[{"iid":1,"type":"urn:miot-spec-v2:property:remote-controllable:00000001","format":"bool","access":["read"]}]}]
        })).unwrap();
        let mut devices = Devices::default();
        devices.controls.insert(d.did.clone(), fields(&d, &panel));
        let rows = [
            json!({"did":"lamp","siid":2,"piid":1,"code":0,"value":true}),
            json!({"did":"lamp","siid":2,"piid":4,"code":0,"value":34}),
            json!({"did":"lamp","siid":2,"piid":5,"code":0,"value":36}),
            json!({"did":"lamp","siid":3,"piid":1,"code":0,"value":true}),
        ];
        let locked = devices.apply(&rows[..3], None);
        assert_eq!(locked["lamp"]["leftTemperature"]["writable"], false);
        assert_eq!(devices.target("lamp", "power", &json!(false)), Ok((2, 1)));
        assert_eq!(
            devices.target("lamp", "leftTemperature", &json!(35)),
            Err("denied")
        );
        devices.apply(&rows, None);
        assert_eq!(
            devices.target("lamp", "leftTemperature", &json!(35)),
            Ok((2, 4))
        );
        assert_eq!(
            devices.target("lamp", "rightTemperature", &json!(35)),
            Ok((2, 5))
        );
        assert!(
            devices
                .target("lamp", "rightTemperature", &json!(66))
                .is_err()
        );
        panel.spec_type =
            Some("urn:miot-spec-v2:device:electric-blanket:0000A069:jipin-snt1sk:2".into());
        assert!(
            !fields(&d, &panel)
                .iter()
                .any(|f| f.key.ends_with("Temperature"))
        );
        panel.services[1].properties[0].access.clear();
        assert!(fields(&d, &panel).is_empty());
    }

    #[test]
    fn fan_levels_keep_sparse_values_and_ignore_indicator_power() {
        let (mut d, _) = lamp();
        d.model = "test.fan.1".into();
        let panel=parse_panel(&d,&json!({
            "type":"urn:miot-spec-v2:device:fan:0000A005:test-1:1",
            "services":[{"iid":2,"type":"urn:miot-spec-v2:service:fan:00007808",
                "properties":[
                    {"iid":1,"type":"urn:miot-spec-v2:property:on:00000006","format":"bool","access":["read","write"]},
                    {"iid":7,"type":"urn:miot-spec-v2:property:fan-level:00000016","format":"uint8","access":["read","write"],
                        "value-list":[{"value":2,"description":"Low"},{"value":8,"description":"High"}]}
                ]},{"iid":3,"type":"urn:miot-spec-v2:service:indicator-light:00007801",
                "properties":[{"iid":1,"type":"urn:miot-spec-v2:property:on:00000006","format":"bool","access":["read","write"]}]}]
        })).unwrap();
        let mut devices = Devices::default();
        devices.controls.insert(d.did.clone(), fields(&d, &panel));
        let cards = devices.apply(
            &[
                json!({"did":"lamp","siid":2,"piid":1,"code":0,"value":true}),
                json!({"did":"lamp","siid":2,"piid":7,"code":0,"value":2}),
            ],
            None,
        );
        assert_eq!(cards["lamp"]["speed"]["choices"][1]["value"], 8);
        assert_eq!(devices.target("lamp", "power", &json!(false)), Ok((2, 1)));
        assert_eq!(devices.target("lamp", "speed", &json!(8)), Ok((2, 7)));
        assert!(devices.target("lamp", "speed", &json!(3)).is_err());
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
