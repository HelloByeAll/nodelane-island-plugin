use crate::{Result, devices::Devices, reason};
use base64::{Engine, engine::general_purpose::STANDARD};
use mijia_desktop::{
    auth::{Credentials, LoginAttempt, PollResult},
    cloud::Cloud,
    models::Home,
    spec::SpecRepository,
};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use zeroize::Zeroizing;

pub(crate) enum Request {
    Login,
    Poll,
    Homes(Option<Body>),
    Devices(String),
    Read(Vec<String>),
    Write(String, String, Value),
}

pub(crate) type Body = Zeroizing<Vec<u8>>;

#[derive(Default)]
pub(crate) struct Session {
    login: Option<LoginAttempt>,
    cloud: Option<Cloud>,
    homes: Vec<Home>,
    devices: Devices,
    specs: Option<SpecRepository>,
}

pub(crate) fn valid_id(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}

fn label(s: &str, fallback: &str) -> String {
    let name: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if name.is_empty() {
        fallback.into()
    } else {
        name
    }
}

// 对照上游 website/feedback/device-icons.json 的型号族；文件名只取本地白名单。
fn glyph(model: &str) -> &str {
    match model.split('.').nth(1).unwrap_or_default() {
        name @ ("camera" | "light" | "switch" | "outlet" | "fan" | "curtain" | "vacuum"
        | "washer" | "fridge" | "lock" | "sensor" | "router" | "pet") => name,
        "airp" | "airpurifier" | "derh" | "humidifier" => "air-purifier",
        "aircondition" | "airc" | "airrtc" | "acpartner" | "heater" => "air-conditioner",
        "airfresh" => "fan",
        "plug" | "enstor" => "outlet",
        "blanket" | "tow_w" | "bed" => "living",
        "waterpuri" | "waterheater" | "ysj" | "kettle" => "water",
        "cooker" | "oven" | "fryer" => "kitchen",
        "wifispeaker" | "speaker" | "tv" => "media",
        "cateye" => "camera",
        "safe" => "lock",
        "wopener" => "curtain",
        "magnet" | "motion" | "scales" | "airmonitor" => "sensor",
        s if s.starts_with("sensor_") => "sensor",
        _ => "device",
    }
}

impl Session {
    pub(crate) async fn run(&mut self, request: Request) -> Result<Body> {
        let output = match request {
            Request::Login => {
                // 不调用 AppState/auth::save：上游会写桌面客户端的活动账号并连接云助手。
                *self = Self::default();
                let (attempt, qr) = LoginAttempt::start("cn").await.map_err(reason)?;
                let (_, encoded) = qr.qr_data_url.split_once(',').ok_or("protocol")?;
                let image = STANDARD.decode(encoded).map_err(|_| "protocol")?;
                self.login = Some(attempt);
                return Ok(Zeroizing::new(image));
            }
            Request::Poll => {
                let login = self.login.take().ok_or("stale")?;
                loop {
                    match login.poll().await.map_err(reason)? {
                        PollResult::Pending => tokio::time::sleep(Duration::from_secs(1)).await,
                        PollResult::Expired => return Err("expired"),
                        PollResult::Success(credentials, _) => {
                            // 仅将米家会话交给本插件的凭据槽，不保留账号级 passToken。
                            let bytes = Zeroizing::new(
                                serde_json::to_vec(&credentials).map_err(|_| "protocol")?,
                            );
                            if bytes.len() > 2560 {
                                return Err("storage");
                            }
                            return Ok(bytes);
                        }
                    }
                }
            }
            Request::Homes(saved) => {
                // 同一账号刷新时保留连接池、服务端限流退避和规格缓存，但撤销旧目录的控制权。
                self.devices = Devices::default();
                self.homes.clear();
                if let Some(saved) = saved {
                    self.cloud = None;
                    let credentials: Credentials =
                        serde_json::from_slice(&saved).map_err(|_| "auth")?;
                    if credentials.region != "cn" || credentials.service_id != "mijia" {
                        return Err("auth");
                    }
                    self.cloud = Some(Cloud::new(credentials).map_err(reason)?);
                }
                let cloud = self.cloud.as_ref().ok_or("auth")?;
                self.homes = cloud.homes().await.map_err(reason)?;
                self.homes.retain(|h| valid_id(&h.id));
                Value::Array(
                    self.homes
                        .iter()
                        .map(|h| {
                            json!({
                                "value":h.id,"label":label(&h.name,"未命名家庭")
                            })
                        })
                        .collect(),
                )
            }
            Request::Devices(id) => {
                self.devices = Devices::default();
                let home = self.homes.iter().find(|h| h.id == id).ok_or("stale")?;
                let cloud = self.cloud.as_ref().ok_or("auth")?;
                let mut inventory = cloud.devices(home, false).await.map_err(reason)?;
                let mut seen = HashSet::new();
                inventory.retain(|d| {
                    !d.hidden_on_home && valid_id(&d.did) && seen.insert(d.did.clone())
                });
                inventory.sort_by(|a, b| (&a.room_name, &a.name).cmp(&(&b.room_name, &b.name)));
                self.devices.inventory = inventory;
                Value::Array(self.devices.inventory.iter().map(|d| json!({
                    "id":d.did, "name":label(&d.name,"未命名设备"), "room":label(&d.room_name,"未分配房间"),
                    "online":d.online, "readonly":d.shared_read_only, "glyph":glyph(&d.model)
                })).collect())
            }
            Request::Read(ids) => {
                if self.specs.is_none() {
                    self.specs = Some(SpecRepository::new().map_err(reason)?);
                }
                self.devices
                    .read(
                        self.cloud.as_ref().ok_or("auth")?,
                        self.specs.as_ref().ok_or("unavailable")?,
                        ids,
                    )
                    .await?
            }
            Request::Write(id, key, value) => {
                self.devices
                    .write(self.cloud.as_ref().ok_or("auth")?, &id, &key, value)
                    .await?
            }
        };
        let data = serde_json::to_vec(&output).map_err(|_| "protocol")?;
        if data.len() > 1024 * 1024 {
            return Err("tooLarge");
        }
        Ok(Zeroizing::new(data))
    }
}
