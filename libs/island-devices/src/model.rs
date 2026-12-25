use std::{collections::BTreeMap, sync::Arc};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    Paired,
    Render,
    Capture,
    Usb,
}

impl Source {
    pub const WINRT: [Self; 3] = [Self::Paired, Self::Render, Self::Capture];
    pub const ALL: [Self; 4] = [Self::Paired, Self::Render, Self::Capture, Self::Usb];
}

// More specific identities take precedence across a physical device's endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Bluetooth,
    Wireless,
    Microphone,
    Speaker,
    Camera,
    Phone,
    Headphones,
    Gamepad,
    Mouse,
    Keyboard,
}

impl Kind {
    pub fn classify(source: Source, name: &str, category: &str) -> Self {
        let label = format!("{category} {name}").to_lowercase();
        let words: Vec<&str> = label
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let has_word = |w: &str| words.contains(&w);
        let has = |list: &[&str]| list.iter().any(|word| label.contains(word));

        if has(&[
            "headphone",
            "headset",
            "earphone",
            "earbud",
            "airpods",
            "freebuds",
            "buds",
            "openfit",
            "opendots",
            "freeclip",
            "freearc",
            "shokz",
            "aftershokz",
            "openmove",
            "openrun",
            "openswim",
            "耳机",
            "耳麦",
            "耳機",
            "耳麥",
            "耳夹",
            "骨传导",
            "入耳",
        ]) || has_word("wf")
            || has_word("wh")
            || words.windows(2).any(|w| w == ["atk", "n9v2"])
            || words.windows(3).any(|w| w == ["atk", "n9", "v2"])
        {
            Self::Headphones
        } else if has(&[
            "gamepad",
            "controller",
            "dualsense",
            "dualshock",
            "joy-con",
            "joycon",
            "手柄",
        ]) {
            Self::Gamepad
        } else if has(&["keyboard", "键盘", "鍵盤", "vgn v98pro", "vgn v98 pro"])
            || words
                .windows(2)
                .any(|w| matches!(w, ["vgn", "n75" | "n75v2" | "v108" | "v87" | "v87v2"]))
        {
            Self::Keyboard
        } else if has(&["mouse", "鼠标", "滑鼠"]) {
            Self::Mouse
        } else if has(&["camera", "webcam", "摄像", "攝像", "相机", "相機"]) {
            Self::Camera
        } else if has(&["smartphone", "iphone", "手机", "手機"]) || has_word("phone") {
            Self::Phone
        } else if source == Source::Render
            || has(&["speaker", "soundlink", "音箱", "音响", "扬声器", "揚聲器"])
        {
            Self::Speaker
        } else if source == Source::Capture
            || has(&["microphone", "麦克风", "麥克風"])
            || has_word("mic")
        {
            Self::Microphone
        } else if has_word("gamesir") || has(&["盖世小鸡", "蓋世小雞"]) {
            // 蓝牙名和接收器常只报品牌与型号；先尊重明确的键鼠、音频类别。
            Self::Gamepad
        } else if has_word("rk100")
            || has_word("rk100rgb")
            || words.windows(2).any(|w| w == ["rk", "100"])
            || has_word("z108")
            || has_word("前行者z108")
            || has_word("eweadnz108")
            || has_word("gs3104tpro")
            || words.windows(2).any(|w| w == ["gs3104t", "pro"])
            || has(&["前行者 x98", "前行者x98", "eweadn x98"])
            || matches!(
                words.as_slice(),
                ["x98" | "x98pro"] | ["x98" | "x98pro", "bt1" | "bt2" | "bt3"]
            )
        {
            Self::Keyboard
        } else if is_xiaomi_phone(&words) {
            Self::Phone
        } else if source == Source::Usb {
            Self::Wireless
        } else {
            Self::Bluetooth
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Headphones => "headphones",
            Self::Speaker => "speaker",
            Self::Microphone => "microphone",
            Self::Phone => "phone",
            Self::Camera => "camera",
            Self::Bluetooth => "bluetooth",
            Self::Gamepad => "gamepad",
            Self::Mouse => "mouse",
            Self::Keyboard => "keyboard",
            Self::Wireless => "wireless",
        }
    }
}

fn is_xiaomi_phone(words: &[&str]) -> bool {
    matches!(
        words,
        ["xiaomi" | "小米", model] | ["xiaomi" | "小米", model, "pro" | "ultra" | "lite"]
            if model.len() == 2 && model.bytes().all(|b| b.is_ascii_digit())
    )
}

pub(crate) fn physical_id(container: Option<GUID>, endpoint_id: &str) -> String {
    // The base container identifies the computer, not a peripheral plugged into an audio jack.
    const BASE_CONTAINER: GUID = GUID::from_u128(0x00000000_0000_0000_ffff_ffffffffffff);
    match container.filter(|guid| *guid != GUID::zeroed() && *guid != BASE_CONTAINER) {
        Some(guid) => format!("{guid:?}"),
        None => endpoint_id.to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PartBattery {
    pub battery: u8,
    pub charging: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeviceParts {
    pub left: Option<PartBattery>,
    pub right: Option<PartBattery>,
    pub case: Option<PartBattery>,
}

impl DeviceParts {
    pub fn is_empty(&self) -> bool {
        self.left.is_none() && self.right.is_none() && self.case.is_none()
    }
}

pub(crate) struct Endpoint {
    pub physical_id: String,
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    pub battery: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Device {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    pub bluetooth: bool,
    // 仅供 PnP / BLE 匹配，不能把蓝牙地址作为新字段暴露给 Lua。
    pub macs: Vec<String>,
    // 只允许用已连接的经典蓝牙配对端点查询串口服务，不可使用同一容器的 LE 地址。
    pub classic_address: Option<u64>,
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub approximate: bool,
    pub parts: Option<DeviceParts>,
}

impl Device {
    pub fn new(id: String, name: String, kind: Kind, connected: bool, bluetooth: bool) -> Self {
        Self {
            id,
            name,
            kind,
            connected,
            bluetooth,
            macs: Vec::new(),
            classic_address: None,
            battery: None,
            charging: None,
            approximate: false,
            parts: None,
        }
    }
}

// Classic and LE endpoints can both publish charge for the same container.
struct Observation {
    endpoint: Endpoint,
    battery_revision: u64,
}

fn aggregate<'a>(
    id: &str,
    endpoints: impl Iterator<Item = (Source, &'a str, &'a Observation)>,
) -> Option<Device> {
    let mut device = Device::new(id.to_owned(), String::new(), Kind::Bluetooth, false, false);
    let mut found = false;
    let mut battery_priority = (false, 0);
    for (source, endpoint_id, observation) in endpoints {
        let endpoint = &observation.endpoint;
        found = true;
        // Paired friendly names precede render/capture interface descriptions in the map.
        if device.name.is_empty() && !endpoint.name.trim().is_empty() {
            device.name.clone_from(&endpoint.name);
        }
        device.kind = device.kind.max(endpoint.kind);
        device.connected |= endpoint.connected;
        device.bluetooth |= source == Source::Paired;
        // 同一个容器下可能同时有经典蓝牙和 LE 端点，容器 ID 不会保留它们的地址。
        if source == Source::Paired
            && let Some(mac) = crate::battery::endpoint_mac(endpoint_id)
        {
            if endpoint.connected && endpoint_id.starts_with("Bluetooth#Bluetooth") {
                device.classic_address = u64::from_str_radix(&mac, 16).ok().filter(|&a| a != 0);
            }
            device.macs.push(mac);
        }
        // A disconnected AEP can retain an old charge even when enumerated last.
        let priority = (endpoint.connected, observation.battery_revision);
        if endpoint.battery.is_some() && priority > battery_priority {
            battery_priority = priority;
            device.battery = endpoint.battery;
        }
    }
    if device.name.is_empty() {
        device.name = device.kind.as_str().to_owned();
    }
    found.then_some(device)
}

#[derive(Default)]
pub(crate) struct Inventory {
    endpoints: BTreeMap<(Source, String), Observation>,
    battery_revision: u64,
    enumerated: [bool; Source::ALL.len()],
    // Sorted by physical ID. Present only after every source has supplied its baseline.
    snapshot: Option<Arc<Vec<Device>>>,
}

impl Inventory {
    pub fn complete(&mut self, source: Source) {
        self.enumerated[source as usize] = true;
        if self.snapshot.is_none() && self.enumerated == [true; Source::ALL.len()] {
            self.snapshot = Some(Arc::new(self.online()));
        }
    }

    pub fn stopped(&mut self, source: Source) {
        self.enumerated[source as usize] = false;
        self.snapshot = None;
    }

    pub fn snapshot(&self) -> Option<Arc<Vec<Device>>> {
        self.snapshot.clone()
    }

    pub fn online(&self) -> Vec<Device> {
        let mut groups = BTreeMap::<&str, Vec<_>>::new();
        for ((source, endpoint_id), endpoint) in &self.endpoints {
            groups
                .entry(&endpoint.endpoint.physical_id)
                .or_default()
                .push((*source, endpoint_id.as_str(), endpoint));
        }
        groups
            .into_iter()
            .filter_map(|(id, group)| {
                aggregate(id, group.into_iter()).filter(|device| device.connected)
            })
            .collect()
    }

    /// Replace all endpoints for a given polling source (e.g. USB receiver scan),
    /// emitting only genuine additions or removals after baseline completion.
    pub fn sync_source(
        &mut self,
        source: Source,
        current: Vec<(String, Endpoint)>,
        mut emit: impl FnMut(Device),
    ) {
        let incoming: BTreeMap<String, Endpoint> = current.into_iter().collect();
        let stale: Vec<String> = self
            .endpoints
            .keys()
            .filter(|&(s, id)| *s == source && !incoming.contains_key(id))
            .map(|(_, id)| id.clone())
            .collect();
        for id in stale {
            self.change((source, id), None, &mut emit);
        }
        for (id, endpoint) in incoming {
            self.change((source, id), Some(endpoint), &mut emit);
        }
    }

    /// A changed ContainerId can affect both the old and new physical device.
    /// Event action is completely determined by the resulting connected bit.
    pub fn change(
        &mut self,
        key: (Source, String),
        endpoint: Option<Endpoint>,
        mut emit: impl FnMut(Device),
    ) {
        let new_id = endpoint.as_ref().map(|e| e.physical_id.clone());
        let previous = if let Some(endpoint) = endpoint {
            let previous = self.endpoints.get(&key);
            let mut battery_revision = previous.map_or(0, |e| e.battery_revision);
            if endpoint.battery.is_some()
                && previous.and_then(|e| e.endpoint.battery) != endpoint.battery
            {
                self.battery_revision += 1;
                battery_revision = self.battery_revision;
            }
            self.endpoints.insert(
                key,
                Observation {
                    endpoint,
                    battery_revision,
                },
            )
        } else {
            self.endpoints.remove(&key)
        };
        let Some(snapshot) = &mut self.snapshot else {
            return;
        };
        let old_id = previous.map(|e| e.endpoint.physical_id);
        let new_id = new_id.filter(|id| Some(id) != old_id.as_ref());
        for id in old_id.into_iter().chain(new_id) {
            let after = aggregate(
                &id,
                self.endpoints
                    .iter()
                    .filter_map(|((source, endpoint_id), observed)| {
                        (observed.endpoint.physical_id == id).then_some((
                            *source,
                            endpoint_id.as_str(),
                            observed,
                        ))
                    }),
            );
            let position = snapshot.binary_search_by(|d| d.id.cmp(&id));
            match (position, after) {
                (Ok(i), Some(after)) if snapshot[i] == after => {}
                (Ok(i), Some(after)) if after.connected => {
                    Arc::make_mut(snapshot)[i] = after;
                }
                (Err(i), Some(after)) if after.connected => {
                    Arc::make_mut(snapshot).insert(i, after.clone());
                    emit(after);
                }
                (Ok(i), after) => {
                    let mut removed = Arc::make_mut(snapshot).remove(i);
                    removed.connected = false;
                    emit(after.unwrap_or(removed));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(name: &str, connected: bool, battery: Option<u8>) -> Endpoint {
        Endpoint {
            physical_id: "headset-container".into(),
            name: name.into(),
            kind: Kind::classify(Source::Paired, name, ""),
            connected,
            battery,
        }
    }

    #[test]
    fn paired_render_and_capture_share_one_stable_id_and_friendly_name() {
        let guid = GUID::from_u128(0x12345678_abcd_4321_8888_001122334455);
        let mut inventory = Inventory::default();
        for (source, id, name) in [
            (Source::Capture, "hfp", "Headset Microphone"),
            (Source::Render, "a2dp", "Stereo"),
            (Source::Paired, "aep", "AirPods"),
        ] {
            let mut e = endpoint(
                name,
                source != Source::Paired,
                (source == Source::Paired).then_some(0),
            );
            e.physical_id = physical_id(Some(guid), id);
            inventory.change((source, id.into()), Some(e), |_| panic!("baseline event"));
        }
        let mut expected = Device::new(
            format!("{guid:?}"),
            "AirPods".into(),
            Kind::Headphones,
            true,
            true,
        );
        expected.battery = Some(0);
        assert_eq!(inventory.online(), [expected]);
        assert_eq!(physical_id(Some(GUID::zeroed()), "a"), "a");
        assert_eq!(physical_id(None, "b"), "b");
        assert_eq!(
            physical_id(Some(GUID::from_u128(u64::MAX.into())), "jack"),
            "jack"
        );
    }

    #[test]
    fn enumeration_is_silent_and_only_physical_connection_changes_notify() {
        let mut inventory = Inventory::default();
        let mut events = Vec::new();
        let aep = (Source::Paired, "aep".to_owned());
        let audio = (Source::Render, "out".to_owned());
        let mic = (Source::Capture, "mic".to_owned());
        let headset = |connected, battery| Some(endpoint("Buds", connected, battery));
        inventory.change(aep.clone(), headset(false, None), |d| events.push(d));
        inventory.complete(Source::Paired);
        inventory.change(aep.clone(), headset(true, Some(42)), |d| events.push(d));
        inventory.change(audio.clone(), headset(true, None), |d| events.push(d));
        inventory.complete(Source::Render);
        inventory.change(mic.clone(), headset(true, None), |d| events.push(d));
        inventory.complete(Source::Capture);
        inventory.complete(Source::Usb);
        assert!(inventory.snapshot().is_some() && events.is_empty());
        inventory.change(mic, None, |d| events.push(d));
        inventory.change(aep.clone(), headset(false, None), |d| events.push(d));
        assert!(events.is_empty());
        inventory.change(audio.clone(), None, |d| events.push(d)); // last online endpoint
        assert!(inventory.snapshot().unwrap().is_empty());
        inventory.change(audio.clone(), headset(true, None), |d| events.push(d));
        inventory.change(aep.clone(), headset(true, None), |d| events.push(d));
        for charge in [80, 80, 79, 78] {
            inventory.change(aep.clone(), headset(true, Some(charge)), |d| events.push(d));
            assert_eq!(inventory.snapshot().unwrap()[0].battery, Some(charge));
        }
        inventory.change(aep, None, |d| events.push(d));
        inventory.change(audio, None, |d| events.push(d)); // remove last record
        assert_eq!(
            events
                .iter()
                .map(|d| (d.connected, d.battery))
                .collect::<Vec<_>>(),
            [(false, None), (true, None), (false, None)]
        );
        assert!(
            events
                .iter()
                .all(|d| d.id == "headset-container" && !d.name.is_empty())
        );
    }

    #[test]
    fn a_late_container_id_moves_the_endpoint_out_of_its_fallback_group() {
        let mut inventory = Inventory::default();
        let key = (Source::Render, "interface-id".to_owned());
        let mut before = endpoint("", true, None);
        before.physical_id.clone_from(&key.1);
        inventory.change(key.clone(), Some(before), |_| unreachable!());
        for source in Source::ALL {
            inventory.complete(source);
        }
        let mut events = Vec::new();
        inventory.change(key, Some(endpoint("USB Headset", true, None)), |d| {
            events.push(d)
        });
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].name, "bluetooth");
        assert!(!events[0].connected);
        assert!(events[1].connected);
        assert_eq!(inventory.snapshot().unwrap().as_slice(), &events[1..]);
    }

    #[test]
    fn newest_charge_wins_across_classic_and_le_without_replaying_stale_readings() {
        let mut inventory = Inventory::default();
        let classic = (Source::Paired, "classic".to_owned());
        let le = (Source::Paired, "le".to_owned());
        inventory.change(
            classic.clone(),
            Some(endpoint("Buds", true, Some(90))),
            |_| unreachable!(),
        );
        inventory.change(
            le.clone(),
            Some(endpoint("Buds", true, None)),
            |_| unreachable!(),
        );
        for source in Source::ALL {
            inventory.complete(source);
        }
        for (key, value, expected) in [
            (le.clone(), 89, 89),
            (classic.clone(), 90, 89),
            (classic, 88, 88),
            (le, 89, 88),
        ] {
            inventory.change(key, Some(endpoint("Buds", true, Some(value))), |_| {
                panic!("charge update queued a connection event")
            });
            assert_eq!(inventory.snapshot().unwrap()[0].battery, Some(expected));
        }
    }

    #[test]
    fn connected_classic_charge_precedes_a_later_disconnected_le_reading() {
        let mut inventory = Inventory::default();
        let classic = (Source::Paired, "classic".to_owned());
        let silent = |_| panic!("unexpected connection event");
        inventory.change(
            classic.clone(),
            Some(endpoint("Buds", true, Some(80))),
            silent,
        );
        inventory.change(
            (Source::Paired, "le".into()),
            Some(endpoint("Buds", false, Some(30))),
            silent,
        );
        assert_eq!(inventory.online()[0].battery, Some(80));
        for source in Source::ALL {
            inventory.complete(source);
        }
        let baseline = inventory.snapshot().unwrap();
        assert!(Arc::ptr_eq(&baseline, &inventory.snapshot().unwrap()));
        inventory.change(classic, Some(endpoint("Buds", true, None)), silent);
        assert_eq!(inventory.snapshot().unwrap()[0].battery, Some(30));
        assert_eq!(baseline[0].battery, Some(80));
    }

    #[test]
    fn only_active_paired_classic_endpoints_supply_the_serial_address() {
        let mut inventory = Inventory::default();
        let classic = (
            Source::Paired,
            "Bluetooth#Bluetooth00:01:02:03:04:05-10:20:30:40:50:60".into(),
        );
        let le = (
            Source::Paired,
            "BluetoothLE#BluetoothLE00:01:02:03:04:05-60:50:40:30:20:10".into(),
        );
        let buds = |connected| Some(endpoint("HUAWEI FreeClip 2", connected, Some(89)));
        inventory.change(le, buds(true), |_| {});
        inventory.change(classic.clone(), buds(false), |_| {});
        assert_eq!(inventory.online()[0].classic_address, None);
        inventory.change(classic.clone(), buds(true), |_| {});
        assert_eq!(inventory.online()[0].classic_address, Some(0x102030405060));
        inventory.change(classic, None, |_| {});
        assert_eq!(inventory.online()[0].classic_address, None);
    }

    #[test]
    fn kind_uses_categories_names_and_interface_classes() {
        for (source, name, category, expected) in [
            (Source::Render, "USB DAC", "", "speaker"),
            (Source::Capture, "USB ADC", "", "microphone"),
            (Source::Paired, "Pixel", "Phone.SmartPhone", "phone"),
            (Source::Paired, "Xiaomi 15 Ultra", "", "phone"),
            (Source::Paired, "Xiaomi Buds 5", "", "headphones"),
            (Source::Paired, "ATK N9V2 ULTIMATE", "", "headphones"),
            (Source::Paired, "ATK N9 V2 大师版", "", "headphones"),
            (Source::Paired, "ATK N9V20", "", "bluetooth"),
            (Source::Paired, "Xiaomi Wireless Mouse", "", "mouse"),
            (Source::Paired, "Office", "Video.Webcam", "camera"),
            (Source::Paired, "Input", "Audio.Microphone", "microphone"),
            (Source::Paired, "Portable", "Audio.Speaker", "speaker"),
            (Source::Paired, "Keychron K2 Keyboard", "", "keyboard"),
            (Source::Paired, "VGN V98pro BT1", "", "keyboard"),
            (Source::Paired, "VGN V98 Pro V2", "", "keyboard"),
            (Source::Paired, "VGN N75 V2 BT1", "", "keyboard"),
            (Source::Paired, "VGN V108 BT2", "", "keyboard"),
            (Source::Paired, "VGN V87 V2 BT3", "", "keyboard"),
            (Source::Paired, "VGN N750", "", "bluetooth"),
            (Source::Paired, "RK100-5.0", "", "keyboard"),
            (Source::Paired, "RK-100", "", "keyboard"),
            (Source::Paired, "RK 100 PRO", "", "keyboard"),
            (Source::Paired, "RK1000", "", "bluetooth"),
            (Source::Paired, "X98 BT1", "", "keyboard"),
            (Source::Paired, "EWEADN X98 Pro", "", "keyboard"),
            (Source::Paired, "X98", "Phone.SmartPhone", "phone"),
            (Source::Paired, "Z108", "", "keyboard"),
            (Source::Paired, "前行者Z108", "", "keyboard"),
            (Source::Paired, "EWEADN Z108 BT3", "Input", "keyboard"),
            (Source::Paired, "Z108", "Phone.SmartPhone", "phone"),
            (Source::Paired, "Z1080", "", "bluetooth"),
            (Source::Paired, "GS3104T PRO", "", "keyboard"),
            (Source::Paired, "GANSS GS3104T-PRO BT1", "", "keyboard"),
            (Source::Paired, "GS3104T PROXY", "", "bluetooth"),
            (Source::Paired, "Xbox Wireless Controller", "", "gamepad"),
            (Source::Paired, "GAMESIR-T4 pro", "", "gamepad"),
            (Source::Paired, "GameSir Nova Lite", "", "gamepad"),
            (Source::Usb, "盖世小鸡 启明星2 2.4G 接收器", "", "gamepad"),
            (Source::Paired, "GameSir VX", "Input.Keyboard", "keyboard"),
            (Source::Render, "GameSir-G7 Pro", "", "speaker"),
            (Source::Paired, "Beacon", "", "bluetooth"),
            (Source::Usb, "2.4G Receiver", "", "wireless"),
            (Source::Capture, "耳麦", "", "headphones"),
            (Source::Paired, "耳机", "", "headphones"),
            (Source::Paired, "OpenRun Pro by Shokz", "", "headphones"),
            (Source::Paired, "Studio", "Audio.Headphone", "headphones"),
            (Source::Render, "Galaxy Buds", "", "headphones"),
            (Source::Capture, "EARBUDS Microphone", "", "headphones"),
            (Source::Render, "Hands-Free Headset", "", "headphones"),
        ] {
            assert_eq!(
                Kind::classify(source, name, category).as_str(),
                expected,
                "{source:?} {name} {category}"
            );
        }
    }
}
