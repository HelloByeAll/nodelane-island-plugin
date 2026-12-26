//! USB 手柄电量。只接收当前物理设备的报告；不切换手柄模式。

use std::time::{Duration, Instant};

use windows::Win32::{
    Devices::HumanInterfaceDevice::{HIDP_REPORT_TYPE, HidP_Input, HidP_Output},
    UI::Input::XboxController::{
        BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW,
        BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_ALKALINE, BATTERY_TYPE_NIMH, XINPUT_BATTERY_INFORMATION,
        XINPUT_STATE, XInputGetBatteryInformation, XInputGetState, XUSER_MAX_COUNT,
    },
};

use crate::{
    battery::Batch,
    model::{Device, Kind},
    usb::{
        UsbReading, UsbReceiver, UsbSnapshot,
        activity::ActivityTracker,
        all_hid_paths,
        catalog::HAUTE_4DS_NAME,
        io::{Collection, HidHandle, sum_u8},
        providers::reports,
        topology::{parse_root_usb_instance, present_usb_instances},
    },
};

const DUALSENSE: &str = "Sony DualSense";

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x054C | 0x057E | 0x20BC | 0x20DD | 0x2DC8 | 0x3537 | 0x373B | 0x4131 | 0x413D | 0xE2B7
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    batch.remaining()?;
    let reading = match (receiver.vid, receiver.pid) {
        (0x054C, 0x0CE6 | 0x0DF2 | 0x05C4 | 0x09CC) => sony(receiver, batch),
        (0x057E, 0x2006 | 0x2007 | 0x2009) => nintendo(receiver, activity, batch),
        (0x20BC, 0x5073 | 0x5075) => zeus(receiver, batch),
        (0x20BC | 0x20DD, _) => betop(receiver, batch),
        (0x2DC8, 0x202F | 0x6011 | 0x6012) => dinput(receiver, batch),
        (0x2DC8, 0x310B) => ultimate_dongle(receiver, batch),
        (0x3537, 0x0575 | 0x100B) => {
            let c = collection(receiver, |p, u| (p, u) == (0xFFF0, 0x40))?;
            // 仅实证的双向 64 字节固件补发 03，其余既有变体沿用旧协议。
            if (c.input_len, c.output_len) != (64, 64)
                || report_bytes(c, HidP_Input, 0x12) != Some(64)
                || report_bytes(c, HidP_Output, 0x0F) != Some(64)
            {
                return super::cn_peripherals::query(receiver, activity, batch).filter(|rows| {
                    rows.iter()
                        .all(|r| r.battery != Some(0) || r.charging == Some(true))
                });
            }
            cyclone(c, batch)
        }
        (0x413D, 0x2104) | (0xE2B7, 0x122C) => bigbigwon(receiver, batch),
        (0x4131, 0x830A) => leadjoy(receiver, batch),
        (0x413D, 0x2131) | (0x373B, 0x10FC) => axe(receiver, activity, batch),
        _ => None,
    }?;
    Some(vec![reading])
}

// 先按用途排除重复集合，再查报告能力，避免把描述符不全的多接口设备误判成唯一匹配。
fn collection(r: &UsbReceiver, usage: impl Fn(u16, u16) -> bool) -> Option<&Collection> {
    let (_, vid, pid) = parse_root_usb_instance(&r.instance)?;
    if (vid, pid) != (r.vid, r.pid) {
        return None;
    }
    super::unique_collection(r, |c| usage(c.usage_page, c.usage))
}

// Windows 给的是整组最大长度。多 ID 时只认能单独证明长度的字节数组，避免误用另一报告的长度。
pub(super) fn report_bytes(c: &Collection, direction: HIDP_REPORT_TYPE, id: u8) -> Option<usize> {
    let (max, unique) = if direction == HidP_Input {
        (c.input_len, c.unique_input_id())
    } else {
        (c.output_len, c.unique_output_id())
    };
    if unique.is_some() {
        return (unique == Some(id)).then_some(max);
    }
    let n = if direction == HidP_Input {
        c.number_input_value_caps
    } else {
        c.number_output_value_caps
    };
    let fields = reports::values(c, direction, n)?;
    reports::array_len(&fields, id).filter(|&len| len <= max)
}

pub(super) fn listen<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    timeout_ms: u64,
    limit: usize,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    for _ in 0..limit {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let raw = handle.read_raw(batch, remaining)?;
        if raw.len() == handle.input_len()
            && let Some(sample) = parse(&raw)
        {
            return Some(sample);
        }
    }
    None
}

fn slot_online(slot: u32) -> bool {
    // SAFETY: 调用方限定系统槽位 0..4，只读状态，不发手柄命令。
    unsafe { XInputGetState(slot, &mut XINPUT_STATE::default()) == 0 }
}

fn xinput_device(slot: u32, info: XINPUT_BATTERY_INFORMATION) -> Option<Device> {
    if !matches!(info.BatteryType, BATTERY_TYPE_ALKALINE | BATTERY_TYPE_NIMH) {
        return None;
    }
    // 仅用于独立槽位。已关联 Xbox 接收器的 WGI/XInput 档位仍由 bt_ext::xbox 负责。
    let level = match info.BatteryLevel {
        BATTERY_LEVEL_EMPTY => 5,
        BATTERY_LEVEL_LOW => 30,
        BATTERY_LEVEL_MEDIUM => 65,
        BATTERY_LEVEL_FULL => 100,
        _ => return None,
    };
    let mut pad = Device::new(
        format!("xinput:{slot}"),
        format!("XInput 手柄 {}", slot + 1),
        Kind::Gamepad,
        true,
        false,
    );
    pad.battery = Some(level);
    pad.approximate = true;
    Some(pad)
}

fn add_standalone(
    snapshot: &mut UsbSnapshot,
    base: &[Device],
    slots: impl Iterator<Item = Device>,
) {
    // 0CE6 的目录项只供 Haute 4DS 使用，普通 DualSense 的已验证直连读数会被目录过滤。
    // 交给 standalone 按原设备 ID 去重，不能放宽整个 0CE6 的目录判定。
    for (instance, devices) in &snapshot.by_instance {
        if let [pad] = devices.as_slice()
            && pad.kind == Kind::Gamepad
            && pad.name == DUALSENSE
            && pad.battery.is_some()
            && matches!(parse_root_usb_instance(instance), Some((_, 0x054C, 0x0CE6)))
        {
            snapshot.standalone.push(pad.clone());
        }
    }
    // XInput 没有物理 ID。只在本轮完全没有已识别手柄时枚举槽位，不猜配蓝牙或 USB 设备。
    if !base
        .iter()
        .chain(snapshot.by_instance.values().flatten())
        .chain(&snapshot.standalone)
        .any(|d| d.connected && d.kind == Kind::Gamepad)
    {
        snapshot.standalone.extend(slots);
    }
}

pub(crate) fn finish_snapshot(
    mut snapshot: UsbSnapshot,
    base: &[Device],
    batch: &Batch,
) -> UsbSnapshot {
    let slots = (0..XUSER_MAX_COUNT).filter_map(|slot| {
        batch.remaining()?;
        if !slot_online(slot) {
            return None;
        }
        let mut info = XINPUT_BATTERY_INFORMATION::default();
        // SAFETY: 槽位刚通过在线检查，系统只写入局部电量结构。
        if unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut info) } != 0 {
            return None;
        }
        xinput_device(slot, info)
    });
    add_standalone(&mut snapshot, base, slots);
    snapshot
}

pub(super) fn sony_usb(pid: u16, raw: &[u8]) -> Option<(u8, bool)> {
    if raw.len() != 64 || raw[0] != 1 || raw[1..].iter().all(|&v| v == 0) {
        return None;
    }
    // 两代手柄的状态偏移和满电标记不同；普通的 10% 档取区间中点。
    let (steps, charging) = match pid {
        0x0CE6 | 0x0DF2 => match raw[53] >> 4 {
            0 | 1 => (raw[53] & 15, raw[53] & 0x10 != 0),
            2 => return Some((100, false)),
            _ => return None,
        },
        0x05C4 | 0x09CC if raw[30] & 0x1F == 0x1B => return Some((100, false)),
        0x05C4 | 0x09CC => (raw[30] & 15, raw[30] & 0x10 != 0),
        _ => return None,
    };
    (steps <= 10).then_some(((steps * 10 + 5).min(100), charging))
}

fn sony(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| (p, u) == (1, 5))?;
    // 4DS 模拟 DualSense，电量只认原有 F9 路径；不能用模拟的 USB 充电位兜底。
    if c.input_len != 64
        || report_bytes(c, HidP_Input, 1)? != 64
        || (r.pid == 0x0CE6
            && (r.catalog_name.as_deref() == Some(HAUTE_4DS_NAME)
                || [0xF8, 0xF9, 0xFA].iter().all(|&id| c.supports_feature(id))))
    {
        return None;
    }
    let (level, charging) = listen(&mut c.open_read_only()?, batch, 250, 16, |raw| {
        sony_usb(r.pid, raw)
    })?;
    let name = match r.pid {
        0x0CE6 => DUALSENSE,
        0x0DF2 => "Sony DualSense Edge",
        _ => "Sony DualShock 4",
    };
    Some(UsbReading::named(name, Kind::Gamepad, level, Some(charging)).with_approximate(true))
}

pub(super) fn switch_level(raw: &[u8]) -> Option<(u8, bool)> {
    let [0x21 | 0x30, _, status, ..] = raw else {
        return None;
    };
    if raw[1..].iter().all(|&v| v == 0) {
        return None;
    }
    let level = [10, 25, 50, 75, 100].get(usize::from(status >> 5))?;
    Some((*level, status & 0x10 != 0))
}

fn nintendo(r: &UsbReceiver, activity: &mut ActivityTracker, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| p == 1 && matches!(u, 4 | 5))?;
    if !(3..=512).contains(&c.input_len)
        || !(11..=512).contains(&c.output_len)
        || !c.supports_output(1)
    {
        return None;
    }
    let reply = c.supports_input(0x21);
    let stream = c.supports_input(0x30);
    if !reply && !stream {
        return None;
    }
    let parse = |raw: &[u8]| {
        if !((reply && raw.first() == Some(&0x21)) || (stream && raw.first() == Some(&0x30))) {
            return None;
        }
        switch_level(raw)
    };
    let (level, charging) =
        listen(&mut c.open_read_only()?, batch, 80, 16, parse).or_else(|| {
            if !reply
                || report_bytes(c, HidP_Output, 1)? < 11
                || report_bytes(c, HidP_Input, 0x21)? < 3
            {
                return None;
            }
            // 仅在没有主动报告时请求一次设备信息。两个马达槽均为协议规定的中性值。
            let seq = activity.state_mut::<u8>(&format!("{}#switch", r.instance));
            *seq = seq.wrapping_add(1) & 15;
            let info = [1, *seq, 0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40, 2];
            c.open_read_write()?
                .write_read_until(batch, &info, Duration::from_millis(800), |raw| {
                    (raw.len() == c.input_len).then(|| parse(raw))?
                })
        })?;
    let name = match r.pid {
        0x2006 => "Nintendo Joy-Con (L)",
        0x2007 => "Nintendo Joy-Con (R)",
        _ => "Nintendo Switch Pro Controller",
    };
    Some(UsbReading::named(name, Kind::Gamepad, level, Some(charging)).with_approximate(true))
}

fn zeus_level(raw: &[u8]) -> Option<u8> {
    let [4, flags, ..] = raw else { return None };
    // 低三位为档位，插线位不能证明正在充电。空白报告不作低电量处理。
    if raw[1..].iter().all(|&v| v == 0) {
        return None;
    }
    [0, 50, 80, 100, 100].get(usize::from(flags & 7)).copied()
}

fn zeus(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| matches!(p, 0xFF00 | 0x00FF) && u == 2)?;
    if !(2..=512).contains(&c.input_len) || !c.supports_input(4) {
        return None;
    }
    let level = listen(&mut c.open_read_only()?, batch, 1500, 80, zeus_level)?;
    Some(UsbReading::named("北通 宙斯 2", Kind::Gamepad, level, None).with_approximate(true))
}

fn eightbitdo_level(value: u8) -> Option<(u8, bool)> {
    let level = value & 0x7F;
    (1..=100)
        .contains(&level)
        .then_some((level, level < 100 && value & 0x80 != 0))
}

pub(super) fn dinput_level(ids: &[u8], raw: &[u8]) -> Option<(u8, bool)> {
    if !ids.contains(raw.first()?) {
        return None;
    }
    eightbitdo_level(*raw.get(14)?)
}

fn dinput(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| p == 1 && matches!(u, 4 | 5))?;
    if !(15..=128).contains(&c.input_len) {
        return None;
    }
    // 6012 的报告 01 已由 cn_peripherals 处理，只补其余固件的输入报告。
    let ids: Vec<u8> = [1, 3, 4]
        .into_iter()
        .filter(|&id| (id != 1 || r.pid != 0x6012) && c.supports_input(id))
        .collect();
    if ids.is_empty() {
        return None;
    }
    let (level, charging) = listen(&mut c.open_read_only()?, batch, 180, 16, |raw| {
        dinput_level(&ids, raw)
    })?;
    let name = match r.pid {
        0x202F => "8BitDo Ultimate 3",
        0x6011 => "8BitDo Ultimate 2 Bluetooth",
        _ => "8BitDo Ultimate 2",
    };
    Some(UsbReading::named(
        name,
        Kind::Gamepad,
        level,
        Some(charging),
    ))
}

fn dongle_model(raw: &[u8]) -> Option<u16> {
    if raw.len() < 24 || !raw.starts_with(&[2, 4]) || raw[4..6] != [0, 1] {
        return None;
    }
    Some(u16::from_le_bytes([raw[22], raw[23]]))
}

fn dongle_level(raw: &[u8]) -> Option<(u8, bool)> {
    if raw.len() < 19 || !raw.starts_with(&[2, 4]) || raw[4..6] != [0x21, 1] {
        return None;
    }
    eightbitdo_level(raw[18])
}

fn ultimate_dongle(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| (p, u) == (0xFF7A, 1))?;
    if !(24..=64).contains(&c.input_len)
        || !(8..=64).contains(&c.output_len)
        || !c.supports_pair(2, 0x81)
        || report_bytes(c, HidP_Input, 2)? < 24
        || report_bytes(c, HidP_Output, 0x81)? < 8
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    let wait = Duration::from_millis(500);
    // 310B 被不同手柄共用。先读设备类型，未证实 6013 时禁止继续发电量查询。
    if h.write_read_until(batch, &[0x81, 4, 0, 1], wait, dongle_model)? != 0x6013 {
        return None;
    }
    let (level, charging) =
        h.write_read_until(batch, &[0x81, 4, 0x21, 1, 0, 0, 6], wait, dongle_level)?;
    Some(UsbReading::named(
        "8BitDo Ultimate 2",
        Kind::Gamepad,
        level,
        Some(charging),
    ))
}

fn cyclone_level(raw: &[u8]) -> Option<(u8, bool)> {
    if raw.len() != 64 || raw[0] != 0x12 {
        return None;
    }
    let charging = raw[35] & 1 != 0;
    let level = raw[36];
    // 切换到别的连接方式或休眠时，空载底座也会返回带其它状态位的零电量。
    (level <= 100 && (level != 0 || charging)).then_some((level, charging))
}

fn cyclone(c: &Collection, batch: &Batch) -> Option<UsbReading> {
    if (c.pid == 0x0575 && !c.product_lower().contains("cyclone")) || !c.supports_pair(0x12, 0x0F) {
        return None;
    }
    let mut h = c.open_read_write()?;
    // 10 号报告高频上报按键，不能用前几帧的内容推断状态查询失败。
    for cmd in [0x03, 0xF2, 0x0B] {
        if !h.flush_queue() || !h.write(batch, &[0x0F, cmd], Duration::from_millis(300)) {
            return None;
        }
        if let Some((level, charging)) = listen(&mut h, batch, 600, 1000, cyclone_level) {
            return Some(UsbReading::named(
                "GameSir Cyclone 2",
                Kind::Gamepad,
                level,
                Some(charging),
            ));
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Betop {
    Plain,
    Packed,
    Asura,
}

fn betop_requests(vid: u16, pid: u16) -> &'static [Betop] {
    use Betop::*;
    // 20DD:5191 已有查询导致接收器故障的记录，不能沿用 20BC 的完整名单。
    match (vid, pid) {
        (0x20BC, 0x511C) => &[Asura, Plain, Packed],
        (0x20BC, 0x5174 | 0x5191) => &[Plain],
        (0x20BC | 0x20DD, 0x5125 | 0x5127) => &[Packed, Plain],
        (
            0x20BC | 0x20DD,
            0x5126 | 0x5128 | 0x5145 | 0x5146 | 0x5154 | 0x5155 | 0x515D | 0x515E | 0x5169 | 0x516A,
        ) => &[Packed],
        (
            0x20BC | 0x20DD,
            0x512F
            | 0x5130
            | 0x5133
            | 0x5134
            | 0x5149
            | 0x514A
            | 0x5150..=0x5153
            | 0x5158
            | 0x5159
            | 0x515B
            | 0x515C
            | 0x515F
            | 0x5160
            | 0x5163..=0x5166
            | 0x516D..=0x5170,
        ) => &[Plain],
        _ => &[],
    }
}

fn betop_level(kind: Betop, raw: &[u8]) -> Option<(u8, Option<bool>)> {
    let (level, charging) = match (kind, raw) {
        (Betop::Plain, [2, 0x15, level, 0, state @ 0x50..=0x5F, ..]) => {
            (*level, Some(*state != 0x50))
        }
        (Betop::Packed, [2, 0xAD, encoded, 8, state, ..]) => {
            // 只还原 0..100 范围内的高半字节；低半字节的最高位取反。
            let high = [0, 10, 6, 15, 1, 12, 2]
                .iter()
                .position(|&n| n == encoded >> 4)?;
            (
                (high as u8) << 4 | (encoded & 15) ^ 8,
                Some(state & 15 != 8),
            )
        }
        (Betop::Asura, [2, 0, 0, 0x10, _, _, level, _, _, ..]) => (*level, None),
        _ => return None,
    };
    (1..=100).contains(&level).then_some((level, charging))
}

fn owns_slot(local: bool, branded: usize, isolated: bool, foreign: usize, active: usize) -> bool {
    // 部分固件把 XInput 子设备单列成 045E:028E；多只北通共存时不借用该身份。
    if branded == 1 && isolated {
        active > foreign
    } else {
        local && active > foreign + branded
    }
}

fn betop_online(r: &UsbReceiver, batch: &Batch) -> Option<()> {
    // 关机的北通接收器仍可枚举。XInput 槽位不带物理 ID，必须先排除其它手柄。
    let own = r
        .collections
        .iter()
        .any(|c| (c.usage_page, c.usage) == (1, 5));
    let mut foreign = 0;
    let mut branded = 0;
    for path in all_hid_paths(batch)? {
        batch.remaining()?;
        let lower = path.to_ascii_lowercase();
        if !(lower.contains("&ig_") || lower.contains("vid_045e&pid_028e"))
            || r.collections
                .iter()
                .any(|c| c.path.eq_ignore_ascii_case(&path))
        {
            continue;
        }
        let c = Collection::from_path(&path, None)?;
        if (c.usage_page, c.usage) != (1, 5) {
            continue;
        }
        let product = c.product_lower();
        if (c.vid, c.pid) == (0x045E, 0x028E)
            && (product.contains("beitong") || product.contains("betop"))
        {
            branded += 1;
        } else {
            foreign += 1;
        }
    }
    let isolated = branded == 1
        && present_usb_instances()?
            .iter()
            .filter_map(|id| parse_root_usb_instance(id))
            .filter(|(_, vid, _)| matches!(vid, 0x20BC | 0x20DD))
            .map(|(id, _, _)| id)
            .eq([r.instance.to_ascii_uppercase()]);
    let active = (0..XUSER_MAX_COUNT)
        .filter(|&slot| slot_online(slot))
        .count();
    owns_slot(own, branded, isolated, foreign, active).then_some(())
}

fn betop(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let queries = betop_requests(r.vid, r.pid);
    if queries.is_empty() {
        return None;
    }
    let c = collection(r, |p, u| matches!(p, 0x00FF | 0xFF00) && u == 3)?;
    if (
        r.vid,
        r.pid,
        c.interface,
        c.usage_page,
        c.input_len,
        c.output_len,
    ) == (0x20BC, 0x515C, Some(1), 0x00FF, 64, 64)
    {
        // KP40D 已在 cn_peripherals 中查询，静默时不重复发包。
        return None;
    }
    if !(5..=64).contains(&c.input_len)
        || !(5..=64).contains(&c.output_len)
        || !c.supports_pair(2, 2)
        || report_bytes(c, HidP_Input, 2)? != c.input_len
        || report_bytes(c, HidP_Output, 2)? != c.output_len
    {
        return None;
    }
    for &kind in queries {
        let request: &[u8] = match kind {
            Betop::Plain => &[2, 0x15],
            Betop::Packed => &[2, 0xAD],
            Betop::Asura if c.input_len >= 9 => &[2, 0, 0, 0x10],
            Betop::Asura => continue,
        };
        if matches!(r.pid, 0x5191 | 0x511C) {
            betop_online(r, batch)?;
        }
        let mut h = c.open_read_write()?;
        if !h.flush_queue() || !h.write(batch, request, Duration::from_millis(300)) {
            return None;
        }
        if let Some((level, charging)) =
            listen(&mut h, batch, 800, 16, |raw| betop_level(kind, raw))
        {
            let name = match r.pid {
                0x511C => "北通 阿修罗 2 Pro 星闪",
                0x5191 => "北通 鲲鹏 20 EB",
                0x5174 => "北通 鲲鹏 70C",
                0x515C if r.vid == 0x20BC => "北通 KP40D",
                _ if !c.product.is_empty()
                    && c.product.len() <= 64
                    && !c.product.contains(char::is_control) =>
                {
                    &c.product
                }
                _ => "北通游戏手柄",
            };
            return Some(UsbReading::named(name, Kind::Gamepad, level, charging));
        }
    }
    None
}

// 墨将、天剑的无编号报告均为 00 A5 长度 命令 载荷 校验，长度从 A5 算到校验字节。
fn a5_payload(raw: &[u8], command: u8) -> Option<&[u8]> {
    if !(64..=65).contains(&raw.len()) {
        return None;
    }
    let frame = raw.strip_prefix(&[0])?;
    let [0xA5, len, cmd, ..] = frame else {
        return None;
    };
    if *cmd != command {
        return None;
    }
    let (checksum, bytes) = frame.get(..usize::from(*len))?.split_last()?;
    (sum_u8(bytes) == *checksum).then_some(())?;
    bytes.get(3..)
}

fn bigbigwon_level(raw: &[u8]) -> Option<(u8, Option<bool>)> {
    let (level, charging) = match a5_payload(raw, 4)? {
        [level] => (*level, None),
        [level, state @ 0..=2] => (*level, Some(*state == 1)),
        _ => return None,
    };
    // 已配对的墨将用有效的 04 应答表示真实 0%，休眠时 04 无应答。
    (level <= 100).then_some((level, charging))
}

fn bigbigwon(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let (page, name) = if r.vid == 0xE2B7 {
        (0xFFAB, "墨将 烈风 2 GALE2")
    } else {
        (0xFF7A, "墨将 BIGBIG WON 手柄")
    };
    let c = collection(r, |p, u| p == page && u == 1)?;
    if c.interface != Some(2)
        || !(64..=65).contains(&c.input_len)
        || !(64..=65).contains(&c.output_len)
        || !c.supports_pair(0, 0)
    {
        return None;
    }
    let (level, charging) = c.open_read_write()?.write_read_until(
        batch,
        &[0, 0xA5, 4, 4, 0xAD],
        Duration::from_millis(600),
        bigbigwon_level,
    )?;
    Some(UsbReading::named(name, Kind::Gamepad, level, charging))
}

fn leadjoy_path(path: &str) -> bool {
    if path.len() > 1024 || path.contains('\0') {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    let Some((hardware, _)) = lower
        .strip_prefix(r"\\?\hid#")
        .and_then(|s| s.split_once('#'))
    else {
        return false;
    };
    ["vid_4131", "pid_830a", "mi_03"]
        .iter()
        .all(|&token| hardware.split('&').any(|t| t == token))
}

#[derive(Default)]
struct Zhiwan {
    command: Option<u8>,
    error: Option<u8>,
    master: Option<u8>,
    slave: Option<u8>,
    charging: Option<bool>,
}

// 只接受电量应答用到的 MessagePack 子集：一层结果对象、短字符串、小整数和布尔值。
// 按键解析，拒绝重复字段和未知类型，避免把任意载荷中的 "mb"/"sb" 当电量。
fn zhiwan_map(data: &mut &[u8], root: bool, out: &mut Zhiwan) -> Option<()> {
    let count = data.split_off_first()?.checked_sub(0x80)?;
    if count > 15 {
        return None;
    }
    let mut nested = false;
    for _ in 0..count {
        let size = data.split_off_first()?.checked_sub(0xA0)?;
        let key = data.split_off(..usize::from(size))?;
        match key {
            b"r" | b"d"
                if root
                    && !nested
                    && out.master.is_none()
                    && out.slave.is_none()
                    && out.charging.is_none() =>
            {
                zhiwan_map(data, false, out)?;
                nested = true;
            }
            b"c" if root && out.command.is_none() => out.command = Some(zhiwan_int(data)?),
            b"e" if root && out.error.is_none() => out.error = Some(zhiwan_int(data)?),
            b"mb" | b"master_battery" if !nested && out.master.is_none() => {
                out.master = Some(zhiwan_int(data)?)
            }
            b"sb" | b"slave_battery" if !nested && out.slave.is_none() => {
                out.slave = Some(zhiwan_int(data)?)
            }
            b"cs" | b"is_charging" if !nested && out.charging.is_none() => {
                out.charging = Some(match data.first()? {
                    0xC2 | 0xC3 => *data.split_off_first()? == 0xC3,
                    _ => match zhiwan_int(data)? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    },
                });
            }
            _ => return None,
        }
    }
    Some(())
}

fn zhiwan_int(data: &mut &[u8]) -> Option<u8> {
    let val = match *data.split_off_first()? {
        0xCC => *data.split_off_first()?,
        val => val,
    };
    (val <= 100).then_some(val)
}

fn leadjoy_level(raw: &[u8]) -> Option<UsbReading> {
    if raw.len() != 65 {
        return None;
    }
    let mut data = a5_payload(raw, 0xCC)?;
    let mut fields = Zhiwan::default();
    zhiwan_map(&mut data, true, &mut fields)?;
    if !data.is_empty()
        || fields.command != Some(14)
        || fields.error.unwrap_or(0) != 0
        || (fields.master.is_none() && fields.slave.is_none())
    {
        return None;
    }
    // 优先手柄自身的非零读数。全零是休眠占位；有明确充电位时仅报告充电。
    let battery = fields
        .slave
        .filter(|&v| v != 0)
        .or(fields.master)
        .filter(|&v| v != 0);
    if battery.is_none() && fields.charging != Some(true) {
        return None;
    }
    Some(UsbReading {
        sub_key: String::new(),
        name: Some("LeadJoy 天剑 Pro / Xeno Pro".into()),
        kind: Some(Kind::Gamepad),
        battery,
        charging: fields.charging,
        approximate: false,
        parts: None,
    })
}

fn leadjoy(r: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| (p, u) == (0xFF80, 1))?;
    if c.interface != Some(3)
        || !leadjoy_path(&c.path)
        || !c.product.eq_ignore_ascii_case("Hid Gamepade")
        || !c.manufacturer.eq_ignore_ascii_case("LiteEMF")
        || (c.input_len, c.output_len) != (65, 65)
        || !c.supports_pair(0, 0)
    {
        return None;
    }
    let mut h = c.open_read_write()?;
    h.drain_inputs(batch, 16);
    h.write_read_until(
        batch,
        &[0, 0xA5, 8, 0xCC, 0x81, 0xA1, b'c', 14, 12],
        Duration::from_millis(800),
        leadjoy_level,
    )
}

// ATK HUB 3.2.34 的两种只读电量请求。只有第一种完全静默才尝试第二种。
const AXE_QUERIES: [[u8; 11]; 2] = [
    [
        0x66, 0xBE, 0x40, 0x70, 0x9C, 0x35, 0x98, 0x73, 0x2E, 0xD8, 0x59,
    ],
    [
        0x64, 0x3A, 0xF2, 0xB7, 0xA0, 0x98, 0x6B, 0x63, 0xBD, 0x97, 0xFA,
    ],
];

fn axe_level(raw: &[u8]) -> Option<(u8, bool)> {
    if raw.len() != 64
        || raw[..2] != [0x81, 0xF9]
        || raw[3..5] != [0, 15]
        || raw[5..20].iter().all(|&v| v == 0)
    {
        return None;
    }
    // 载荷第 8 字节的高四位同时表示档位和充电状态，低四位另有用途。
    Some(match raw[13] >> 4 {
        2 => (0, true),
        6 => (33, true),
        0 => (67, true),
        12 => (100, true),
        5 => (0, false),
        7 => (33, false),
        1 => (67, false),
        13 => (100, false),
        _ => return None,
    })
}

fn confirm_axe(mut request: impl FnMut(&[u8; 11]) -> Option<Vec<u8>>) -> Option<(u8, bool)> {
    // 共用接收器可能回随机载荷，同一查询需连续三次一致；坏帧或分歧直接终止。
    for query in &AXE_QUERIES {
        let Some(first) = request(query) else {
            continue;
        };
        let value = axe_level(&first)?;
        for _ in 0..2 {
            if axe_level(&request(query)?)? != value {
                return None;
            }
        }
        return Some(value);
    }
    None
}

fn axe(r: &UsbReceiver, activity: &mut ActivityTracker, batch: &Batch) -> Option<UsbReading> {
    let c = collection(r, |p, u| (p, u) == (0xFF10, 1))?;
    if (c.input_len, c.output_len) != (64, 64)
        || c.unique_input_id() != Some(0x81)
        || c.unique_output_id() != Some(0x80)
    {
        return None;
    }
    let seq = activity.state_mut::<u8>(&format!("{}#axe", r.instance));
    let mut h = c.open_read_write()?;
    let (level, charging) = confirm_axe(|query| {
        *seq = seq.wrapping_add(1).max(1);
        let mut frame = [0; 16];
        frame[..5].copy_from_slice(&[0x80, 0xF9, *seq, 0, 11]);
        frame[5..].copy_from_slice(query);
        h.write_read_until(batch, &frame, Duration::from_millis(1200), |raw| {
            raw.starts_with(&[0x81, 0xF9, *seq]).then(|| raw.to_vec())
        })
    })?;
    let name = if r.vid == 0x373B {
        "ATK 战斧手柄"
    } else {
        "2.4G 无线手柄（413D）"
    };
    Some(UsbReading::named(name, Kind::Gamepad, level, Some(charging)).with_approximate(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use windows::Win32::UI::Input::XboxController::{
        BATTERY_LEVEL, BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_UNKNOWN, BATTERY_TYPE_WIRED,
    };

    #[test]
    fn standalone_slots_require_wireless_batteries_and_no_identified_gamepad() {
        let slot = |n, kind, tier| {
            xinput_device(
                n,
                XINPUT_BATTERY_INFORMATION {
                    BatteryType: kind,
                    BatteryLevel: BATTERY_LEVEL(tier),
                },
            )
        };
        for kind in [
            BATTERY_TYPE_WIRED,
            BATTERY_TYPE_UNKNOWN,
            BATTERY_TYPE_DISCONNECTED,
        ] {
            assert!(slot(0, kind, 3).is_none());
        }
        assert!(slot(0, BATTERY_TYPE_NIMH, 4).is_none());
        let mut snapshot = UsbSnapshot::default();
        let slots = (0..4).map(|i| slot(i, BATTERY_TYPE_ALKALINE, i as u8).unwrap());
        add_standalone(&mut snapshot, &[], slots);
        let rows = snapshot.apply(Arc::default());
        assert_eq!(rows.len(), 4);
        for (i, expected) in [5, 30, 65, 100].into_iter().enumerate() {
            assert_eq!(rows[i].id, format!("xinput:{i}"));
            assert_eq!(rows[i].battery, Some(expected));
            assert!(rows[i].approximate && rows[i].charging.is_none());
        }
        let mut snapshot = UsbSnapshot::default();
        let known = Device::new(
            "xbox:known".into(),
            "Xbox".into(),
            Kind::Gamepad,
            true,
            false,
        );
        add_standalone(
            &mut snapshot,
            &[known],
            std::iter::once_with(|| panic!("重复查询")),
        );
        assert!(snapshot.standalone.is_empty());
    }

    #[test]
    fn dualsense_usb_survives_shared_catalog_filter_without_exposing_haute() {
        let instance = r"USB\VID_054C&PID_0CE6\PORT1";
        for name in [DUALSENSE, HAUTE_4DS_NAME] {
            let mut snapshot = UsbSnapshot::default();
            let mut pad = Device::new(
                format!("usb:{instance}"),
                name.into(),
                Kind::Gamepad,
                true,
                false,
            );
            pad.battery = Some(35);
            snapshot
                .by_instance
                .insert(instance.into(), vec![pad.clone()]);
            add_standalone(
                &mut snapshot,
                &[],
                std::iter::once_with(|| panic!("重复查询")),
            );
            let rows = snapshot.apply(Arc::default());
            assert_eq!(rows.len(), usize::from(name == DUALSENSE));
            let rows = snapshot.apply(Arc::new(vec![pad.clone()]));
            assert_eq!(rows.as_slice(), &[pad]);
        }
    }

    #[test]
    fn betop_allowlist_and_xinput_ownership() {
        use Betop::*;
        let count = |vid| {
            (0..=u16::MAX)
                .filter(|&pid| !betop_requests(vid, pid).is_empty())
                .count()
        };
        assert_eq!((count(0x20BC), count(0x20DD)), (39, 36));
        assert_eq!(betop_requests(0x20BC, 0x511C), &[Asura, Plain, Packed]);
        assert_eq!(betop_requests(0x20DD, 0x5127), &[Packed, Plain]);
        assert_eq!(betop_requests(0x20DD, 0x516A), &[Packed]);
        assert_eq!(betop_requests(0x20BC, 0x5191), &[Plain]);
        for pid in [0x511C, 0x5191, 0x5174, 0x5073, 0x5075, 0x515A, 0x5171] {
            assert!(betop_requests(0x20DD, pid).is_empty());
        }
        assert!(betop_requests(0x20BC, 0x5073).is_empty());
        assert!(betop_requests(0x045E, 0x5125).is_empty());
        assert!(!supports_vid(0x045E));
        assert!(!owns_slot(true, 0, false, 0, 0));
        assert!(!owns_slot(true, 0, false, 1, 1));
        assert!(!owns_slot(false, 0, false, 0, 2));
        assert!(!owns_slot(false, 1, false, 0, 1));
        assert!(!owns_slot(false, 2, true, 0, 2));
        assert!(owns_slot(false, 1, true, 1, 2));
        assert!(owns_slot(true, 0, false, 0, 1));
    }

    #[test]
    fn betop_rejects_echo_wrong_variant_and_invalid_levels() {
        use Betop::*;
        let plain = [2, 0x15, 36, 0, 0x52];
        assert_eq!(betop_level(Plain, &plain), Some((36, Some(true))));
        assert_eq!(betop_level(Packed, &plain), None);
        for invalid in [
            [2, 0x15, 0, 0, 0x50],
            [2, 0x15, 8, 1, 0x51],
            [2, 0x15, 31, 0, 0x60],
        ] {
            assert_eq!(betop_level(Plain, &invalid), None);
        }
        assert_eq!(
            betop_level(Packed, &[2, 0xAD, 0xF6, 8, 0xC8]),
            Some((62, Some(false)))
        );
        assert_eq!(
            betop_level(Packed, &[2, 0xAD, 0x2C, 8, 0xC9]),
            Some((100, Some(true)))
        );
        assert_eq!(betop_level(Packed, &[2, 0xAD, 0x2D, 8, 0xC9]), None);
        assert_eq!(betop_level(Packed, &[2, 0xAD, 0, 0, 0]), None);
        let asura = [2, 0, 0, 16, 42, 0, 83, 1, 2];
        assert_eq!(betop_level(Asura, &asura), Some((83, None)));
        assert_eq!(betop_level(Asura, &asura[..8]), None);
        assert_eq!(betop_level(Plain, &asura), None);
    }

    #[test]
    fn passive_sony_usb_models_and_power_states() {
        let mut f = [0; 64];
        f[0] = 1;
        assert_eq!(sony_usb(0x0CE6, &f), None);
        f[53] = 0x16;
        f[30] = 0x84;
        assert_eq!(sony_usb(0x0CE6, &f), Some((65, true)));
        assert_eq!(sony_usb(0x05C4, &f), Some((45, false)));
        f[30] = 0x1B;
        assert_eq!(sony_usb(0x09CC, &f), Some((100, false)));
        f[30] = 0x0B;
        assert_eq!(sony_usb(0x09CC, &f), None);
        f[53] = 0x20;
        assert_eq!(sony_usb(0x0DF2, &f), Some((100, false)));
        for status in [0x0C, 0x1F, 0xB0] {
            f[53] = status;
            assert_eq!(sony_usb(0x0DF2, &f), None);
        }
        f[53] = 0x08;
        assert_eq!(sony_usb(0x0DF2, &f[..63]), None);
        f[0] = 0x31;
        assert_eq!(sony_usb(0x0DF2, &f), None);
    }

    #[test]
    fn switch_and_zeus_passive_reports_have_distinct_tiers() {
        assert_eq!(switch_level(&[0x30, 17, 0x32]), Some((25, true)));
        assert_eq!(switch_level(&[0x21, 18, 0x82]), Some((100, false)));
        assert_eq!(switch_level(&[0x21, 18, 0xA1]), None);
        assert_eq!(switch_level(&[0x3F, 0, 0x30]), None);
        assert_eq!(switch_level(&[0x30, 0, 0]), None);
        assert_eq!(zeus_level(&[4, 0x4A, 17]), Some(80));
        assert_eq!(zeus_level(&[4, 0x81, 17]), Some(50));
        assert_eq!(zeus_level(&[4, 0x80, 17]), Some(0));
        assert_eq!(zeus_level(&[4, 0, 0]), None);
        assert_eq!(zeus_level(&[4, 0x0F]), None);
        assert_eq!(zeus_level(&[5, 3]), None);
    }

    #[test]
    fn ultimate_dongle_identification_is_separate_from_charge() {
        let mut raw = [0; 32];
        raw[0..6].copy_from_slice(&[2, 4, 2, 1, 0, 1]);
        raw[22..24].copy_from_slice(&[0x13, 0x60]);
        raw[18] = 0x80 | 42;
        assert_eq!(dongle_model(&raw), Some(0x6013));
        assert_eq!(dongle_model(&raw[..23]), None);
        assert_eq!(dongle_level(&raw), None);
        raw[4] = 0x19;
        assert_eq!(dongle_model(&raw), None);
        raw[4] = 0;
        raw[22] = 0x11;
        assert_ne!(dongle_model(&raw), Some(0x6013));
        raw[4] = 0x21;
        assert_eq!(dongle_model(&raw), None);
        assert_eq!(dongle_level(&raw), Some((42, true)));
        raw[..6].copy_from_slice(&[2, 4, 4, 0, 0x21, 1]);
        raw[18] = 88;
        assert_eq!(dongle_level(&raw), Some((88, false)));
        assert_eq!(eightbitdo_level(0x80 | 100), Some((100, false)));
        assert_eq!(eightbitdo_level(0x80), None);
        assert_eq!(eightbitdo_level(0xFF), None);
    }

    #[test]
    fn dinput_rejects_other_report_ids_and_truncated_input() {
        let mut raw = [0; 15];
        raw[14] = 0x80 | 26;
        for id in [1, 3, 4] {
            raw[0] = id;
            assert_eq!(dinput_level(&[1, 3, 4], &raw), Some((26, true)));
        }
        assert_eq!(dinput_level(&[1, 3], &raw), None);
        assert_eq!(dinput_level(&[4], &raw[..14]), None);
        raw[0] = 2;
        assert_eq!(dinput_level(&[1, 3, 4], &raw), None);
    }

    #[test]
    fn cyclone_ignores_input_stream_and_sleeping_dongle() {
        let mut raw = [0; 64];
        raw[0] = 0x10;
        raw[36] = 47;
        assert_eq!(cyclone_level(&raw), None);
        raw[0] = 0x12;
        assert_eq!(cyclone_level(&raw), Some((47, false)));
        raw[35] = 3;
        assert_eq!(cyclone_level(&raw), Some((47, true)));
        assert_eq!(cyclone_level(&raw[..37]), None);
        raw[36] = 0;
        raw[35] = 2;
        assert_eq!(cyclone_level(&raw), None);
        raw[36] = 255;
        assert_eq!(cyclone_level(&raw), None);
    }

    fn a5(cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut raw = vec![0, 0xA5, (payload.len() + 4) as u8, cmd];
        raw.extend(payload);
        raw.push(raw.iter().copied().fold(0, u8::wrapping_add));
        raw.resize(65, 0);
        raw
    }

    #[test]
    fn bigbigwon_checks_length_checksum_and_optional_state() {
        assert_eq!(bigbigwon_level(&a5(4, &[61])), Some((61, None)));
        assert_eq!(bigbigwon_level(&a5(4, &[61, 1])), Some((61, Some(true))));
        assert_eq!(bigbigwon_level(&a5(4, &[61, 2])), Some((61, Some(false))));
        assert_eq!(
            bigbigwon_level(&a5(4, &[0, 1])[..64]),
            Some((0, Some(true)))
        );
        assert_eq!(bigbigwon_level(&[0; 65]), None);
        assert_eq!(bigbigwon_level(&a5(4, &[61, 1])[..7]), None);
        for bad in [&[101][..], &[61, 3], &[14, 0, 2], &[]] {
            assert_eq!(bigbigwon_level(&a5(4, bad)), None);
        }
        assert_eq!(bigbigwon_level(&a5(0xE2, &[42])), None);
        let mut raw = a5(4, &[99, 0]);
        raw[4] -= 1;
        assert_eq!(bigbigwon_level(&raw), None);
        raw[2] = 255;
        assert_eq!(bigbigwon_level(&raw), None);
    }

    #[test]
    fn leadjoy_prefers_nonzero_slave_and_never_invents_zero() {
        let sample = |body| leadjoy_level(&a5(0xCC, body)).map(|r| (r.battery, r.charging));
        assert_eq!(
            sample(b"\x83\xa1e\0\xa1d\x83\xa2cs\xc3\xa2mb\x04\xa2sb\xcc\x34\xa1c\x0e"),
            Some((Some(52), Some(true)))
        );
        assert_eq!(
            sample(b"\x82\xa1c\x0e\xa1r\x82\xa2sb\0\xa2mb\x38"),
            Some((Some(56), None))
        );
        assert_eq!(
            sample(b"\x83\xa1c\x0e\xa2sb\0\xa2cs\x01"),
            Some((None, Some(true)))
        );
        assert_eq!(sample(b"\x83\xa1c\x0e\xa2sb\0\xa2cs\0"), None);
        assert_eq!(
            sample(b"\x82\xa1c\x0e\xaemaster_battery\x19"),
            Some((Some(25), None))
        );
        for bad in [
            &b"\x81\xa1c\x0e"[..],
            b"\x82\xa1c\x0d\xa2mb\x10",
            b"\x83\xa1c\x0e\xa1e\x01\xa2mb\x12",
            b"\x83\xa1c\x0e\xa2mb\x12\xa2cs\x02",
            b"\x83\xa1c\x0e\xa2mb\x10\xa2mb\x12",
            b"\x82\xa1c\x0e\xa2sb\x65",
            b"\x82\xa1c\x0e\xa2sb\xc2",
            b"\x82\xa1c\x0e\xa2mb\x0d\0",
            b"\x82\xa1c\x0e\xa1r\x81\xa2sb",
        ] {
            assert_eq!(sample(bad), None);
        }
    }

    #[test]
    fn leadjoy_requires_exact_endpoint_and_checksum() {
        let path = r"\\?\HID#VID_4131&PID_830A&MI_03&Col02#unit";
        assert!(leadjoy_path(path));
        for wrong in ["MI_02", "MI_030", "IG_03"] {
            assert!(!leadjoy_path(&path.replace("MI_03", wrong)));
        }
        assert!(!leadjoy_path(&path.replace("830A", "8008")));
        assert!(!leadjoy_path(&format!("{path}\0")));
        let mut raw = a5(0xCC, b"\x82\xa1c\x0e\xa2mb\x0d");
        assert_eq!(leadjoy_level(&raw[..64]), None);
        raw[6] ^= 1;
        assert_eq!(leadjoy_level(&raw), None);
    }

    #[test]
    fn axe_requires_three_consecutive_matching_buckets() {
        let frame = |code| {
            let mut raw = vec![0; 64];
            raw[..6].copy_from_slice(&[0x81, 0xF9, 7, 0, 15, 29]);
            raw[13] = code;
            raw
        };
        let mut samples = [0x16, 0x11, 0x1D].into_iter();
        assert_eq!(
            confirm_axe(|_| samples.next().map(frame)),
            Some((67, false))
        );
        for seq in [[0x68, 0x71, 0x61], [0x50, 0x5F, 0xD6], [0xF1, 0x11, 0x11]] {
            let mut samples = seq.into_iter();
            assert_eq!(confirm_axe(|_| samples.next().map(frame)), None);
        }
        assert_eq!(
            confirm_axe(|q| (*q == AXE_QUERIES[1]).then(|| frame(0xCA))),
            Some((100, true))
        );
        assert_eq!(confirm_axe(|_| None), None);
        let mut raw = frame(0x60);
        assert_eq!(axe_level(&raw[..20]), None);
        raw[4] = 14;
        assert_eq!(axe_level(&raw), None);
        raw[4] = 15;
        raw[5..].fill(0);
        assert_eq!(axe_level(&raw), None);
    }
}
