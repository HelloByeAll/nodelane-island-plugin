//! Domestic / Chinese 2.4G peripheral battery protocols:
//! Ajazz, Akko/MonsGeek, Angry Miao (AM Infinity), Attack Shark, Aula, Beitong, Dareu,
//! Darkrim, Darmoshark, 8BitDo, Edifier/Hecate, Eweadn, Flydigi, GameSir, Ganss, Haute42,
//! Incott, Inphic, IPI, Lofree, Machenike, Moondrop, NuPhy, PMO Wave75, Royal Kludge,
//! Royuan, Valkyrie, Xiaomi, and Zornher.

use std::time::{Duration, Instant};

use crate::{
    battery::Batch,
    model::Kind,
    usb::{
        UsbReading, UsbReceiver,
        activity::ActivityTracker,
        catalog::{X98_1K, is_gs3104t_pro_receiver},
        io::{
            Collection, HidHandle, any_keyboard_key_pressed, compx_checksum, process_running,
            strip_zero_report_id, sum_u8,
        },
    },
};

pub(crate) fn supports_vid(vid: u16) -> bool {
    matches!(
        vid,
        0x045E
            | 0x04B4
            | 0x04F3
            | 0x054C
            | 0x05AC
            | 0x089D
            | 0x093A
            | 0x0C45
            | 0x1915
            | 0x19F5
            | 0x1A2C
            | 0x1D57
            | 0x20BC
            | 0x248A
            | 0x249A
            | 0x25A7
            | 0x260D
            | 0x2717
            | 0x2D99
            | 0x2DC8
            | 0x2E3C
            | 0x3151
            | 0x320F
            | 0x3537
            | 0x3554
            | 0x35BB
            | 0x35D8
            | 0x3654
            | 0x369B
            | 0x36B0
            | 0x36EB
            | 0x372E
            | 0x373E
            | 0x374A
            | 0x37D7
            | 0x388D
            | 0x38A6
            | 0x7768
    )
}

pub(crate) fn query(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<Vec<UsbReading>> {
    let reading = match (receiver.vid, receiver.pid) {
        // EWEADN X23 Pro passive (Col04) & YDX dual-collection status (X23 Pro / Mofii MBF1000 Pro)
        (0x04F3, 0x026F) => {
            query_eweadn_x23_passive(receiver, batch).or_else(|| query_eweadn_ydx(receiver, batch))
        }
        // Haute42 Haute 4DS wireless DualSense adapter
        (0x054C, 0x0CE6) => query_haute_4ds(receiver, batch),
        // Shared 05AC:024F OEM dongles (strictly disambiguated by product string & descriptor)
        (0x05AC, 0x024F) => query_shared_05ac_024f(receiver, batch),
        // EWEADN S9 / H2 Zhanli receiver
        (0x089D, 0x062F) => query_eweadn_zhanli(receiver, batch),
        // Incott 8K Wireless Mouse (passive)
        (0x093A, 0x522C) => query_incott_8k(receiver, batch),
        // Sonix / Huafenda 2.4G keyboard receivers
        (0x0C45, 0xFEF9 | 0xFEFA) => query_eweadn_huafenda(receiver, batch),
        (0x0C45, 0xFEFC) => query_aula_f87_pro_v2c(receiver, batch),
        (0x0C45, 0xFEFE) => query_shared_0c45_fefe(receiver, batch),
        // Darmoshark N5
        (0x1915, 0x0723 | 0x073C) => query_darmoshark(receiver, batch),
        // NuPhy WH80
        (0x19F5, 0x8F01) => query_nuphy_wh80(receiver, batch),
        // AJAZZ AK820 MAX PLUS (passive)
        (0x1A2C, 0x8FFF) => query_ajazz_ak820_max_plus(receiver, batch),
        // Inphic IN10 / IN9 Pro / Delux M900 Pro & Attack Shark X11 / R1 / X3 Max (passive)
        (0x1D57, 0xFA65) => query_inphic_in10(receiver, batch)
            .or_else(|| query_inphic_odm(receiver, activity, batch)),
        (0x1D57, 0xFA60) => query_inphic_odm(receiver, activity, batch),
        // BEITONG KP40D
        (0x20BC, 0x515C) => query_beitong_kp40d(receiver, batch),
        // Machenike L7 Arctic / L7 Mix & AJAZZ AJ179 wired
        (0x248A, 0xFF4C | 0xFF4E) => query_machenike_l7(receiver, batch),
        (0x248A, 0x5D2E) | (0x249A, 0x5C2F) => query_ajazz_aj179(receiver, batch),
        // Dareu EM905 dual-mode (Areson 10%-step protocol)
        (0x25A7, 0xFA93) => query_dareu_em905(receiver, batch),
        // Dareu EK87 Pro & Dareu A950
        (0x260D, 0x0037) => query_dareu_ek87_pro(receiver, batch),
        (0x260D, 0x1074 | 0x1084) => query_dareu_a950(receiver, batch),
        // Xiaomi Mouse 4 Pro & Xiaomi Gaming Mouse 2
        (0x2717, 0x50FC) => query_xiaomi_mouse_4_pro(receiver, batch),
        (0x2717, 0x5111) => query_xiaomi_gaming_mouse_2(receiver, batch),
        // Edifier Halo Space
        (0x2D99, 0xE049) => query_edifier_halo_space(receiver, batch),
        // 8BitDo Ultimate 2 XInput dongle & D-Input passive controllers
        (0x2DC8, 0x310B) => query_eightbitdo_ultimate2(receiver, batch),
        (0x2DC8, 0x6000 | 0x6100 | 0x6001 | 0x6101 | 0x6003 | 0x6006 | 0x6009 | 0x6012) => {
            query_eightbitdo_dinput(receiver, batch)
        }
        // Royal Kludge MG6 Pro
        (0x2E3C, 0x00A6 | 0x00E6 | 0x00A5 | 0x00E5) => query_royal_kludge_mg6(receiver, batch),
        // ROYUAN / MonsGeek / Attack Shark X820 / AJAZZ AJ159 Pro / AM Infinity 8K
        (0x3151, 0x4011) => query_royuan_4011(receiver, batch),
        (0x3151, 0x402D) => query_ajazz_aj159_pro(receiver, batch),
        (0x3151, 0x5006 | 0x5026) => query_monsgeek(receiver, batch),
        (0x3151, 0x5007) => query_am_infinity_5007(receiver, batch),
        // AULA V9 Max+ & Edifier HECATE G4M Pro / G3M Pro
        (0x320F, 0x22A0 | 0x22B7) => query_aula_v9_mouse(receiver, batch),
        (0x320F, 0x7063) => query_hecate_g4m_pro(receiver, batch),
        (0x320F, 0x706E) => query_hecate_g3m_pro(receiver, batch),
        (0x3537, _) => query_gamesir(receiver, batch),
        // CompX-based domestic devices assigned here: Lofree Flow Lite84, Attack Shark R11 Ultra, IPI Qi Pro
        (0x3554, 0xFA0A) => query_lofree_flow_lite84(receiver, batch),
        (0x3554, 0xFB44) => query_attackshark_r11(receiver, activity, batch),
        (0x3554, 0xFB4F) => query_ipi_qi_pro(receiver, batch),
        // Edifier HECATE G5 Max
        (0x35BB, 0xA00B) => query_hecate_g5_max(receiver, batch),
        // Moondrop GM01 Pro
        (0x35D8, 0x0133) => query_moondrop_gm01(receiver, batch),
        // Darkrim Shadow headset
        (0x3654, 0x6901) => query_darkrim_shadow(receiver, batch),
        // Machenike L8 Max
        (0x369B, 0x0044) => query_machenike_l8_max(receiver, batch),
        // PMO Wave 75 (strictly gated on WAVE75-2.4G product string)
        (0x36B0, 0x3002) => query_wave75(receiver, batch),
        // Akko Verge S9 Ultra
        (0x36EB, 0x1087) => query_akko_s9(receiver, batch),
        // EWEADN S9 Pro (1026 & 103D)
        (0x372E, 0x1026) => query_eweadn_s9_pro_1026(receiver, batch),
        (0x372E, 0x103D) => query_eweadn_s9_pro_103d(receiver, batch),
        // Attack Shark R5 Ultra
        (0x373E, 0x0047) => query_attackshark_r5(receiver, batch),
        // Valkyrie VK M5 PRO
        (0x374A, 0xA329) => query_valkyrie_vk_m5_pro(receiver, batch),
        // 飞智新旧协议；Xbox 兼容 ID 不能单独用来判定品牌。
        (0x04B4, 0x2412) => query_flydigi_v1(receiver, batch),
        (0x37D7, 0x2401 | 0x2414 | 0x2502 | 0x2601) | (0x045E, 0x028E) => {
            query_flydigi_v2(receiver, batch)
        }
        (0x37D7, 0x2501) => query_flydigi_apex(receiver, batch),
        // Lofree Hyzen
        (0x388D, 0x0025) => query_lofree_hyzen(receiver, batch),
        // AULA SC800 Max
        (0x38A6, 0x28E9) => query_aula_sc800_max(receiver, batch),
        // Inphic IN9 NearLink (passive)
        (0x7768, 0x642C) => query_inphic_in9_nearlink(receiver, batch),
        _ => None,
    }?;
    Some(vec![reading])
}

// ---------------------------------------------------------------------------
// Shared collection & I/O helpers
// ---------------------------------------------------------------------------

fn unique_collection(
    receiver: &UsbReceiver,
    predicate: impl Fn(&Collection) -> bool,
) -> Option<&Collection> {
    let mut iter = receiver
        .collections
        .iter()
        .filter(|c| (c.vid, c.pid) == (receiver.vid, receiver.pid) && predicate(c));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn drain_bounded(handle: &mut HidHandle, batch: &Batch, max_reports: usize) -> bool {
    if batch.remaining().is_none() {
        return false;
    }
    if handle.input_len() == 0 {
        return true;
    }
    for _ in 0..max_reports {
        if handle.read_raw(batch, Duration::from_millis(8)).is_none() {
            return batch.remaining().is_some();
        }
    }
    let _ = handle.flush_queue();
    batch.remaining().is_some()
}

fn interrupt_query<T>(
    handle: &mut HidHandle,
    batch: &Batch,
    request: &[u8],
    drain_reports: usize,
    max_reports: usize,
    timeout: Duration,
    mut decode: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    if !drain_bounded(handle, batch, drain_reports) {
        return None;
    }
    if !handle.write(batch, request, Duration::from_millis(500)) {
        return None;
    }
    let max_len = handle.input_len();
    let deadline = Instant::now() + timeout;
    for _ in 0..max_reports {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if remaining.is_zero() {
            return None;
        }
        let reply = handle.read_hidapi(batch, max_len, remaining)?;
        if let Some(sample) = decode(&reply) {
            return Some(sample);
        }
    }
    None
}

/// Read-only passive listener: drains queued kernel reports (keeping the newest valid frame),
/// or waits briefly within `listen_window` for the next autonomous push.
fn listen_passive<T>(
    col: &Collection,
    batch: &Batch,
    listen_window: Duration,
    mut decode: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut handle = col.open_read_only()?;
    let max_len = handle.input_len();
    let mut latest = None;
    for _ in 0..64 {
        let Some(reply) = handle.read_hidapi(batch, max_len, Duration::from_millis(10)) else {
            break;
        };
        if let Some(sample) = decode(&reply) {
            latest = Some(sample);
        }
    }
    if latest.is_some() {
        return latest;
    }
    let deadline = Instant::now() + listen_window;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if remaining.is_zero() {
            return None;
        }
        let step = remaining.min(Duration::from_millis(250));
        if let Some(reply) = handle.read_hidapi(batch, max_len, step)
            && let Some(sample) = decode(&reply)
        {
            return Some(sample);
        }
    }
}

fn identity_only_reading(name: &str, kind: Kind) -> UsbReading {
    UsbReading {
        sub_key: String::new(),
        name: Some(name.to_owned()),
        kind: Some(kind),
        battery: None,
        charging: None,
        approximate: false,
        parts: None,
    }
}

// ---------------------------------------------------------------------------
// 1. Haute42 Haute 4DS (054C:0CE6)
// ---------------------------------------------------------------------------

fn parse_haute_4ds(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    let (&level, &charge) = (reply.get(12)?, reply.get(13)?);
    if reply.first() != Some(&0xF9) || level > 100 {
        return None;
    }
    Some(match charge & 0x0F {
        0 => (level, Some(false)),
        1 => (level, Some(true)),
        2 => (100, Some(false)),
        _ => (level, None),
    })
}

fn query_haute_4ds(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0x0001, 0x0005)
            && c.feature_len >= 14
            && [0xF8, 0xF9, 0xFA].iter().all(|&id| c.supports_feature(id))
    })?;
    let mut handle = col.open_read_only()?;
    let reply = handle.get_feature(batch, 0xF9, Duration::from_millis(350))?;
    let (level, charging) = parse_haute_4ds(&reply)?;
    Some(UsbReading::named(
        "DualSense（Haute 4DS）",
        Kind::Gamepad,
        level,
        charging,
    ))
}

// ---------------------------------------------------------------------------
// 2. Inphic IN10 / IN9 Pro / Delux M900 Pro / Attack Shark X11/R1/X3 Max / IN9 NearLink
// ---------------------------------------------------------------------------

fn parse_in10(report: &[u8]) -> Option<(u8, Option<bool>)> {
    if report.len() != 5 {
        return None;
    }
    match report {
        [
            0x03,
            0x73 | 0x90 | 0x93 | 0x95 | 0x98 | 0x99,
            0x40 | 0x41,
            charge,
            level @ 0..=100,
        ] => {
            let charging = match *charge {
                1 => Some(false),
                2 | 3 => Some(true),
                _ => None,
            };
            Some((*level, charging))
        }
        _ => None,
    }
}

fn query_inphic_in10(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.interface, c.usage_page, c.usage) == (Some(2), 0x000A, 0x0000)
            && c.input_len == 5
            && c.supports_input(0x03)
    })?;
    let mut handle = col.open_read_only()?;
    let deadline = Instant::now() + Duration::from_millis(2_200);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if remaining.is_zero() {
            break;
        }
        let step = remaining.min(Duration::from_millis(300));
        let Some(reply) = handle.read_raw(batch, step) else {
            continue;
        };
        if let Some((level, charging)) = parse_in10(&reply) {
            return Some(UsbReading::single(level, charging).with_kind(Kind::Mouse));
        }
        // Delux M900 Pro (0x3F) on 1D57:FA65 5-byte status report
        if let [0x03, 0x3F, 0x40, sub, level] = reply.as_slice()
            && let Some((Some(pct), chg, _)) =
                parse_inphic_odm_frame(&[0x03, 0x3F, 0x40, *sub, *level], &[0x3F])
        {
            return Some(UsbReading::named(
                "Delux M900 Pro",
                Kind::Mouse,
                pct,
                Some(chg),
            ));
        }
    }
    None
}

/// Returns `(level_opt, charging, approximate_step)` for Inphic / Attack Shark ODM passive frames.
fn parse_inphic_odm_frame(frame: &[u8], allowed_models: &[u8]) -> Option<(Option<u8>, bool, bool)> {
    let f = frame.strip_prefix(&[0x03]).unwrap_or(frame);
    if f.len() < 4 || !allowed_models.contains(&f[0]) || f[1] != 0x40 {
        return None;
    }
    let model = f[0];
    if model == 0x10 {
        // Attack Shark R1 / X6: 10% step ticks in f[3], charging when f[2] == 0x03.
        let level = f[3].checked_mul(10)?;
        if (1..=100).contains(&level) {
            return Some((Some(level), f[2] == 0x03, true));
        }
        return None;
    }
    if f[2] == 0x03 {
        return Some((None, true, false));
    }
    if f[2] == 0x02 {
        // X3 Max (0x4E) sends 0x02 while charging mid-way; keep last level instead of forcing 100%.
        if model == 0x4E {
            return Some((None, true, false));
        }
        return Some((Some(100), true, false));
    }
    let level = f[3];
    (1..=100)
        .contains(&level)
        .then_some((Some(level), false, false))
}

#[derive(Default)]
struct InphicOdmState {
    last_level: Option<u8>,
}

fn query_inphic_odm(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let (default_name, models): (&str, &[u8]) = match receiver.pid {
        0xFA65 => ("Inphic In9 Pro", &[0x95, 0x90, 0x93, 0x99, 0x3F]),
        0xFA60 => ("Attack Shark X11 / R1 / X3 Max", &[0x55, 0x10, 0x4E]),
        _ => return None,
    };
    let mut candidates: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (receiver.vid, receiver.pid)
                && c.input_len >= 4
                && !matches!((c.usage_page, c.usage), (0x0001, 0x0002) | (0x0001, 0x0006))
        })
        .collect();
    candidates.sort_by_key(|c| match (c.usage_page, c.usage) {
        (0x000A, 0x0000) => 0u8,
        (0xFF00, 0x0001) => 1,
        _ => 2,
    });

    let mut observed: Option<(Option<u8>, bool, bool, u8)> = None;
    for col in candidates.into_iter().take(4) {
        let Some(mut handle) = col.open_read_only() else {
            continue;
        };
        let attempts = if (col.usage_page, col.usage) == (0x000A, 0x0000) {
            6
        } else {
            2
        };
        let mut pending: Option<(Option<u8>, bool, bool, u8)> = None;
        for _ in 0..attempts {
            let Some(raw) = handle.read_hidapi(batch, 100, Duration::from_millis(250)) else {
                continue;
            };
            if let Some((lvl, chg, approx)) = parse_inphic_odm_frame(&raw, models) {
                let model = if raw.first() == Some(&0x03) {
                    raw[1]
                } else {
                    raw[0]
                };
                if lvl.is_some() {
                    let final_chg = if pending.is_some() { true } else { chg };
                    observed = Some((lvl, final_chg, approx, model));
                    break;
                }
                pending = Some((None, chg, approx, model));
            }
        }
        if observed.is_none() {
            observed = pending;
        }
        if observed.is_some() {
            break;
        }
    }

    let (lvl_opt, charging, approx, model) = observed?;
    let state_key = format!("{}#inphic_odm", receiver.instance);
    let state = activity.state_mut::<InphicOdmState>(&state_key);
    if let Some(lvl) = lvl_opt {
        state.last_level = Some(lvl);
    }
    let name = match (receiver.pid, model) {
        (0xFA65, 0x3F) => "Delux M900 Pro",
        (0xFA65, 0x93) => "英菲克 8K 无线鼠标",
        (0xFA60, 0x55) => "Attack Shark X11",
        (0xFA60, 0x4E) => "Attack Shark X3 Max",
        (0xFA60, 0x10) => "Attack Shark R1",
        _ => default_name,
    };
    let reading = UsbReading {
        sub_key: String::new(),
        name: Some(name.to_owned()),
        kind: Some(Kind::Mouse),
        battery: state.last_level,
        charging: Some(charging),
        approximate: approx && state.last_level.is_some(),
        parts: None,
    };
    if reading.battery.is_none() && !charging {
        return None;
    }
    Some(reading)
}

fn parse_inphic_in9_nearlink(reply: &[u8]) -> Option<u8> {
    (reply.len() == 64
        && reply.starts_with(&[0x06, 0xFA, 0x03, 0x00, 0x00, 0x03])
        && (1..=100).contains(&reply[6]))
    .then_some(reply[6])
}

fn query_inphic_in9_nearlink(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFFB2, 0x0001)
            && c.input_len == 64
            && c.supports_input(0x06)
    })?;
    let level = listen_passive(
        col,
        batch,
        Duration::from_millis(450),
        parse_inphic_in9_nearlink,
    )?;
    Some(UsbReading::named(
        "英菲克 IN9 星闪版",
        Kind::Mouse,
        level,
        None,
    ))
}

// ---------------------------------------------------------------------------
// 3. AJAZZ (AJ179 V2 MAX, AJ159 PRO, AK820 MAX PLUS, AK980 V2)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AjazzFrameKind {
    Info,
    Announcement,
}

fn make_ajazz_aj179_request() -> [u8; 33] {
    let mut req = [0u8; 33];
    req[1] = 0x10;
    req
}

fn parse_ajazz_aj179_reply(frame: &[u8]) -> Option<(u8, AjazzFrameKind, Option<bool>)> {
    let f = if frame.len() == 33 && frame[0] == 0x00 {
        &frame[1..]
    } else {
        frame
    };
    if f.len() < 32 {
        return None;
    }
    if f[0] == 0xC0 {
        if f[1] != 0x01 || !(1..=100).contains(&f[2]) {
            return None;
        }
        return Some((f[2], AjazzFrameKind::Announcement, None));
    }
    if f[..4] != [0x10, 0x00, 0x01, 0x0B] || sum_u8(&f[4..31]) != f[31] {
        return None;
    }
    let level = f[13];
    (1..=100)
        .contains(&level)
        .then_some((level, AjazzFrameKind::Info, Some(f[14] == 0x00)))
}

fn query_ajazz_aj179(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let wired = (receiver.vid, receiver.pid) == (0x248A, 0x5D2E);
    let mut candidates: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (receiver.vid, receiver.pid)
                && (c.usage_page, c.usage) != (0x0001, 0x0002)
                && c.output_len > 0
                && c.input_len >= 32
        })
        .collect();
    candidates.sort_by_key(|c| {
        if c.output_len == 33 {
            0u8
        } else if c.usage_page >= 0xFF00 {
            1
        } else {
            2
        }
    });

    let req = make_ajazz_aj179_request();
    for col in candidates.into_iter().take(6) {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let _ = handle.flush_queue();
        if !handle.write(batch, &req, Duration::from_millis(300)) {
            continue;
        }
        let mut announce = None;
        for _ in 0..5 {
            let Some(raw) = handle.read_hidapi(batch, 33, Duration::from_millis(250)) else {
                continue;
            };
            let Some((lvl, kind, chg)) = parse_ajazz_aj179_reply(&raw) else {
                continue;
            };
            if kind == AjazzFrameKind::Announcement {
                announce = Some(lvl);
                continue;
            }
            return Some(UsbReading::named(
                "AJAZZ AJ179 V2 MAX",
                Kind::Mouse,
                lvl,
                chg,
            ));
        }
        if let Some(lvl) = announce {
            let charging = if wired { None } else { Some(false) };
            return Some(UsbReading::named(
                "AJAZZ AJ179 V2 MAX",
                Kind::Mouse,
                lvl,
                charging,
            ));
        }
        break;
    }
    None
}

fn parse_ajazz_series_reply(frame: &[u8]) -> Option<u8> {
    if frame.len() < 4 || frame[..3] != [0x05, 0x00, 0x00] {
        return None;
    }
    let level = frame[3];
    (1..=100).contains(&level).then_some(level)
}

fn query_ajazz_aj159_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    for col in &receiver.collections {
        if (col.vid, col.pid) != (0x3151, 0x402D)
            || (col.usage_page, col.usage) != (0xFFFF, 0x0002)
            || col.feature_len < 4
        {
            continue;
        }
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        if !handle.set_feature(batch, &[0x00, 0xF7], Duration::from_millis(300)) {
            continue;
        }
        if !batch.sleep(Duration::from_millis(50)) {
            return None;
        }
        if let Some(reply) = handle.get_feature(batch, 0x05, Duration::from_millis(250))
            && let Some(level) = parse_ajazz_series_reply(&reply)
        {
            return Some(UsbReading::named(
                "AJAZZ AJ159 PRO",
                Kind::Mouse,
                level,
                None,
            ));
        }
    }
    None
}

fn parse_ajazz_ak820_max_plus(reply: &[u8]) -> Option<u8> {
    let payload = if reply.len() == 9 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    (payload.len() == 8
        && payload.starts_with(&[0xAA, 0x55, 0xCC, 0x33, 0x0E])
        && (1..=100).contains(&payload[5]))
    .then_some(payload[5])
}

fn query_ajazz_ak820_max_plus(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && ((c.input_len == 9 && c.supports_input(0))
                || (c.input_len == 8 && c.supports_input(0xAA)))
    })?;
    let level = listen_passive(
        col,
        batch,
        Duration::from_millis(450),
        parse_ajazz_ak820_max_plus,
    )?;
    Some(UsbReading::named(
        "黑爵 AK820 MAX PLUS",
        Kind::Keyboard,
        level,
        None,
    ))
}

fn is_ajazz_ak980_product(product: &str) -> bool {
    let lower = product.to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    let first = match words.next() {
        Some("ajazz" | "黑爵") => words.next(),
        other => other,
    };
    matches!(first, Some("ak980" | "ak980v2"))
}

// ---------------------------------------------------------------------------
// 4. Akko Verge S9 Ultra (36EB:1087)
// ---------------------------------------------------------------------------

fn akko_s9_crc16(payload: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in payload {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0x8005
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn make_akko_s9_request(command: u8) -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = 0x02;
    frame[1] = command;
    frame[2] = 0x01;
    let crc = akko_s9_crc16(&frame[..62]);
    frame[62] = (crc >> 8) as u8;
    frame[63] = (crc & 0xFF) as u8;
    frame
}

fn parse_akko_s9_reply(reply: &[u8], command: u8) -> Option<&[u8]> {
    let r = reply.get(..64)?;
    if r[0] != 0x02 || r[1] != command || r[2] != 0x01 {
        return None;
    }
    let crc = u16::from_be_bytes([r[62], r[63]]);
    (crc == akko_s9_crc16(&r[..62])).then_some(r)
}

fn parse_akko_s9_link(reply: &[u8]) -> Option<bool> {
    let r = parse_akko_s9_reply(reply, 0x10)?;
    match r[4] {
        0x01 => Some(true),
        0x00 => Some(false),
        _ => None,
    }
}

fn parse_akko_s9_battery(reply: &[u8]) -> Option<u8> {
    let r = parse_akko_s9_reply(reply, 0x12)?;
    (1..=100).contains(&r[4]).then_some(r[4])
}

fn akko_s9_ask<'a>(
    handle: &mut HidHandle,
    batch: &Batch,
    command: u8,
    buf: &'a mut Vec<u8>,
) -> Option<&'a [u8]> {
    let req = make_akko_s9_request(command);
    for attempt in 0..2 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(50)) {
            return None;
        }
        if !handle.write(batch, &req, Duration::from_millis(300)) {
            continue;
        }
        if let Some(reply) = handle.read_hidapi(batch, 64, Duration::from_millis(400))
            && parse_akko_s9_reply(&reply, command).is_some()
        {
            *buf = reply;
            return Some(&buf[..64]);
        }
    }
    None
}

fn query_akko_s9(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    for target_usage in [(0x008C, 0x0001), (0x000C, 0x0001)] {
        for col in &receiver.collections {
            if (col.vid, col.pid) != (0x36EB, 0x1087)
                || (col.usage_page, col.usage) != target_usage
                || col.input_len < 64
                || col.output_len < 64
            {
                continue;
            }
            let Some(mut handle) = col.open_read_write() else {
                continue;
            };
            let _ = handle.flush_queue();
            let mut buf = Vec::new();
            let Some(link_frame) = akko_s9_ask(&mut handle, batch, 0x10, &mut buf) else {
                continue;
            };
            match parse_akko_s9_link(link_frame) {
                Some(true) => {}
                Some(false) => return None,
                None => continue,
            }
            let batt_frame = akko_s9_ask(&mut handle, batch, 0x12, &mut buf)?;
            let level = parse_akko_s9_battery(batt_frame)?;
            return Some(UsbReading::named(
                "Akko S9 Ultra",
                Kind::Headphones,
                level,
                None,
            ));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 5. Angry Miao AM Infinity 8K & Shared 3151:5007 Receiver (Clean-room)
// ---------------------------------------------------------------------------

fn make_am_infinity_feature(cmd: u8, arg: u8) -> [u8; 65] {
    let mut pkt = [0u8; 65];
    pkt[1] = cmd;
    pkt[2] = arg;
    if cmd == 0xD6 {
        pkt[8] = 0xFFu8.wrapping_sub(0xD6);
    }
    pkt
}

fn am_infinity_offline(status: &[u8]) -> bool {
    status.len() == 65 && status[0] == 0 && status[1] == 0 && status[5] == 1
}

fn parse_am_infinity_status(frame: &[u8]) -> Option<u8> {
    (frame.len() == 65 && frame[..3] == [0, 0, 0] && (1..=100).contains(&frame[3]))
        .then_some(frame[3])
}

fn parse_am_infinity_relay_battery(frame: &[u8]) -> Option<u8> {
    (frame.len() == 65 && frame[0] == 0 && frame[1] == 0xD6 && frame[3] != 0 && frame[4] <= 100)
        .then_some(frame[4])
}

fn parse_shared_5007_status(frame: &[u8]) -> Option<u8> {
    if frame.len() < 4 {
        return None;
    }
    let idx = if frame[0] == 0x05 { 3 } else { 2 };
    if frame[1..idx].iter().any(|&b| b != 0) {
        return None;
    }
    let pct = frame[idx];
    (1..=100).contains(&pct).then_some(pct)
}

fn am_infinity_send(handle: &mut HidHandle, batch: &Batch, cmd: u8, arg: u8) -> bool {
    let pkt = make_am_infinity_feature(cmd, arg);
    handle.set_feature(batch, &pkt, Duration::from_millis(300))
        && batch.sleep(Duration::from_millis(5))
}

fn am_infinity_poll(handle: &mut HidHandle, batch: &Batch, cmd: u8) -> Option<Vec<u8>> {
    if !am_infinity_send(handle, batch, cmd, 0) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(30)) {
        return None;
    }
    let reply = handle.get_feature(batch, 0x00, Duration::from_millis(250))?;
    (reply.len() == 65 && reply[0] == 0).then_some(reply)
}

fn am_infinity_wait(handle: &mut HidHandle, batch: &Batch, ready: impl Fn(&[u8]) -> bool) -> bool {
    for attempt in 0..4 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(50)) {
            return false;
        }
        if let Some(status) = am_infinity_poll(handle, batch, 0xF7) {
            if am_infinity_offline(&status) {
                return false;
            }
            if ready(&status) {
                return true;
            }
        }
    }
    false
}

fn query_am_infinity_relay(handle: &mut HidHandle, batch: &Batch) -> Option<u8> {
    if !am_infinity_send(handle, batch, 0xF6, 5) {
        return None;
    }
    let result = (|| -> Option<u8> {
        if !am_infinity_wait(handle, batch, |s| {
            s[6] == 1 || (s[1] == 0 && s[5] == 0 && s[7] == 2)
        }) {
            return None;
        }
        if !am_infinity_send(handle, batch, 0xFE, 64) {
            return None;
        }
        if !am_infinity_send(handle, batch, 0xD6, 0) {
            return None;
        }
        if !am_infinity_wait(handle, batch, |s| matches!(s[1], 0x01 | 0xD6)) {
            return None;
        }
        let reply = am_infinity_poll(handle, batch, 0xFC)?;
        parse_am_infinity_relay_battery(&reply)
    })();
    if result.is_none() {
        let _ = am_infinity_send(handle, batch, 0xF6, 0);
    }
    result
}

fn query_am_infinity_5007(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let is_infinity = receiver
        .usb_product
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("am infinity 8k mouse"))
        || receiver
            .collections
            .iter()
            .any(|c| c.product_lower() == "am infinity 8k mouse");

    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x3151, 0x5007)
            && (c.usage_page, c.usage) == (0xFFFF, 0x0002)
            && (!is_infinity || c.interface == Some(2))
            && c.feature_len >= 65
    })?;
    let mut handle = col.open_read_write()?;

    if is_infinity {
        let poll = make_am_infinity_feature(0xF7, 0);
        if handle.set_feature(batch, &poll, Duration::from_millis(300))
            && batch.sleep(Duration::from_millis(30))
            && let Some(resp) = handle.get_feature(batch, 0x00, Duration::from_millis(250))
        {
            if am_infinity_offline(&resp) {
                return None;
            }
            if let Some(pct) = parse_am_infinity_status(&resp) {
                return Some(UsbReading::named(
                    "AM Infinity 8K Mouse",
                    Kind::Mouse,
                    pct,
                    None,
                ));
            }
        }
        let pct = query_am_infinity_relay(&mut handle, batch)?;
        Some(UsbReading::named(
            "AM Infinity 8K Mouse",
            Kind::Mouse,
            pct,
            None,
        ))
    } else {
        if !handle.set_feature(batch, &[0x00, 0xF7], Duration::from_millis(300)) {
            return None;
        }
        if !batch.sleep(Duration::from_millis(30)) {
            return None;
        }
        let resp = handle.get_feature(batch, 0x05, Duration::from_millis(250))?;
        let pct = parse_shared_5007_status(&resp)?;
        Some(UsbReading::single(pct, None).with_kind(Kind::Mouse))
    }
}

// ---------------------------------------------------------------------------
// 6. Attack Shark R5 Ultra (373E:0047) & R11 Ultra (3554:FB44)
// ---------------------------------------------------------------------------

fn make_attackshark_r5_request() -> [u8; 65] {
    let mut req = [0u8; 65];
    req[3] = 2;
    req[4] = 2;
    req[5] = 0;
    req[6] = 0x83;
    req
}

fn normalize_r5_pair(a: u8, b: u8) -> Option<(u8, bool)> {
    if a <= 1 && b <= 100 {
        Some((b, a == 1))
    } else if b <= 1 && a <= 100 {
        Some((a, b == 1))
    } else {
        None
    }
}

fn parse_attackshark_r5_reply(r: &[u8]) -> Option<(u8, bool)> {
    if r.len() < 9 {
        return None;
    }
    if r[0] == 0xA1 && r[3] == 2 && r[5] == 0x83 {
        return normalize_r5_pair(r[6], r[7]);
    }
    if r[1] == 0xA1 && r[4] == 2 && r[6] == 0x83 {
        return normalize_r5_pair(r[7], r[8]);
    }
    None
}

fn query_attackshark_r5(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| (c.vid, c.pid) == (0x373E, 0x0047) && c.feature_len >= 9)
        .collect();
    cols.sort_by_key(|c| {
        let mut score = 0i32;
        if c.usage_page == 0xFF00 {
            score += 100;
        }
        if c.usage == 0x0001 {
            score += 50;
        }
        if let Some(iface) = c.interface {
            score += i32::from(10 - iface.min(10));
        }
        -score
    });
    let req = make_attackshark_r5_request();
    for col in cols {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        for _ in 0..2 {
            if !handle.set_feature(batch, &req[..7], Duration::from_millis(300)) {
                break;
            }
            if !batch.sleep(Duration::from_millis(50)) {
                return None;
            }
            let Some(raw) = handle.get_feature(batch, 0x00, Duration::from_millis(250)) else {
                break;
            };
            if let Some((level, charging)) = parse_attackshark_r5_reply(&raw) {
                return Some(UsbReading::named(
                    "Attack Shark R5 Ultra",
                    Kind::Mouse,
                    level,
                    Some(charging),
                ));
            }
        }
    }
    None
}

fn make_compx_power_request() -> [u8; 17] {
    let mut frame = [0u8; 17];
    frame[0] = 0x08;
    frame[1] = 0x04;
    frame[16] = compx_checksum(&frame[..16]);
    frame
}

fn parse_compx_power_reply(r: &[u8]) -> Option<(u8, Option<bool>)> {
    let frame = r.get(..17)?;
    let req = make_compx_power_request();
    if frame[0] != 0x08
        || frame[1] != 0x04
        || frame == req.as_slice()
        || frame[16] != compx_checksum(&frame[..16])
        || frame[6] > 100
    {
        return None;
    }
    let charging = match frame[7] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some((frame[6], charging))
}

#[derive(Default)]
struct AttackSharkR11State {
    last: Option<(u8, bool, Instant)>,
    precharge: Option<u8>,
}

fn apply_r11_precharge_hold(
    state: &mut AttackSharkR11State,
    mut level: u8,
    charging: bool,
    now: Instant,
) -> u8 {
    const SESSION_GAP: Duration = Duration::from_secs(330);
    if let Some((_, _, when)) = state.last
        && now.saturating_duration_since(when) > SESSION_GAP
    {
        state.last = None;
        state.precharge = None;
    }
    if charging {
        if state.precharge.is_none()
            && let Some((prev_lvl, prev_chg, _)) = state.last
            && !prev_chg
        {
            state.precharge = Some(prev_lvl);
        }
        if let Some(pre) = state.precharge {
            level = level.max(pre);
        }
    } else {
        state.precharge = None;
    }
    state.last = Some((level, charging, now));
    level
}

fn query_attackshark_r11(
    receiver: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let control: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (0x3554, 0xFB44)
                && (c.usage_page, c.usage) == (0xFF02, 0x0002)
                && c.input_len >= 17
                && c.output_len > 0
        })
        .collect();
    let col = control
        .iter()
        .copied()
        .find(|c| c.output_len == 17)
        .or_else(|| control.first().copied())?;
    let mut handle = col.open_read_write()?;
    if !drain_bounded(&mut handle, batch, 4) {
        return None;
    }
    let req = make_compx_power_request();
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..6 {
        let Some(reply) = handle.read_hidapi(batch, 17, Duration::from_millis(250)) else {
            break;
        };
        if let Some((raw_lvl, chg_opt)) = parse_compx_power_reply(&reply) {
            let charging = chg_opt.unwrap_or(false);
            let key = format!("{}#attackshark_r11", receiver.instance);
            let state = activity.state_mut::<AttackSharkR11State>(&key);
            let level = apply_r11_precharge_hold(state, raw_lvl, charging, Instant::now());
            return Some(UsbReading::named(
                "Attack Shark R11 Ultra",
                Kind::Mouse,
                level,
                Some(charging),
            ));
        }
        if !batch.sleep(Duration::from_millis(20)) {
            return None;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 7. Shared 05AC:024F & 0C45:FEFE / FEF9 / FEFA / FEFC Sonix & Huafenda Keyboards
// ---------------------------------------------------------------------------

fn make_sonix_20_01_request() -> [u8; 33] {
    let mut frame = [0u8; 33];
    frame[1] = 0x20;
    frame[2] = 0x01;
    frame[32] = sum_u8(&frame[..32]);
    frame
}

fn parse_sonix_20_01_reply(r: &[u8], require_checksum: bool) -> Option<u8> {
    let data = if r.len() == 33 && r[0] == 0x00 {
        &r[1..]
    } else {
        r
    };
    if data.len() < 5 || data[..3] != [0x20, 0x01, 0x00] || data[3] > 100 {
        return None;
    }
    if require_checksum && (data.len() != 32 || sum_u8(&data[..31]) != data[31]) {
        return None;
    }
    Some(data[3])
}

fn query_sonix_status_verified(
    col: &Collection,
    batch: &Batch,
    device_name: &str,
) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let mut handle = col.open_read_write()?;
    let req = make_sonix_20_01_request();
    let level = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(500),
        |reply| {
            if reply == req.as_slice() || reply == &req[1..] {
                return None;
            }
            let r = if reply.len() == 33 && reply[0] == 0x00 {
                &reply[1..]
            } else {
                reply
            };
            (r.len() == 32).then(|| parse_sonix_20_01_reply(r, false))?
        },
    )?;
    Some(UsbReading::named(device_name, Kind::Keyboard, level, None))
}

fn query_aula_f108_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        c.interface == Some(3)
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && c.product_lower() == "f108pro dongle"
            && c.input_len >= 33
            && c.output_len >= 33
    })?;
    let mut handle = col.open_read_write()?;
    let req = make_sonix_20_01_request();
    let _ = handle.flush_queue();
    if !handle.write(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..4 {
        let Some(reply) = handle.read_hidapi(batch, 33, Duration::from_millis(150)) else {
            continue;
        };
        if let Some(level) = parse_sonix_20_01_reply(&reply, true) {
            return Some(UsbReading::named(
                "AULA F108 Pro",
                Kind::Keyboard,
                level,
                None,
            ));
        }
    }
    None
}

fn make_huafenda_request(size: usize, info_size: usize) -> Vec<u8> {
    let chunk = info_size.min(size.saturating_sub(9));
    let mut req = vec![0u8; size];
    req[0] = 0x00;
    req[1] = 0xAA;
    req[2] = 0x10;
    req[3] = chunk as u8;
    req[7] = u8::from(chunk == info_size);
    req
}

fn parse_huafenda_info(reply: &[u8], size: usize, info_size: usize) -> Option<&[u8]> {
    let chunk = info_size.min(size.saturating_sub(9)) as u8;
    let r = if reply.len() == size && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    if r.len() != size.saturating_sub(1)
        || r[..2] != [0x55, 0x10]
        || !(19..=chunk).contains(&r[2])
        || r[3..5] != [0x00, 0x00]
    {
        return None;
    }
    r.get(8..)
}

fn decode_eweadn_huafenda(info: &[u8], product_lower: &str, pid: u16) -> Option<UsbReading> {
    if info.len() < 19 || info[16] != 2 {
        return None;
    }
    let name = match (pid, product_lower) {
        (0xFEFA, "2.4g dongle") => {
            // 核对键盘 80B2 或接收器 FEFA，排除同名 X75-Pro (2:27) 和 X87 (126)。
            if !matches!(
                &info[4..8],
                [0x45, 0x0C, 0xB2, 0x80] | [0x45, 0x0C, 0xFA, 0xFE]
            ) || info[12..16] == [2, 0, 27, 0]
                || info[14..16] == [126, 0]
                || !(1..=100).contains(&info[17])
            {
                return None;
            }
            X98_1K
        }
        (0xFEFA, "eweadn x87")
            if info[14..16] == [0x7E, 0x00] || info[4..8] == [0x45, 0x0C, 0xB3, 0x80] =>
        {
            "前行者 X87 V2 (1K)"
        }
        (0xFEF9, "2.4g dongle" | "x87 v2")
            if info[12..16] != [0x03, 0x00, 0x0A, 0x00]
                && (product_lower == "x87 v2" || info[4..8] == [0x45, 0x0C, 0xBB, 0x80]) =>
        {
            "前行者 X87 V2"
        }
        _ => return None,
    };
    let level = info[17];
    let charging = match info[18] {
        0 => Some(false),
        1 | 2 => Some(true),
        _ => None,
    };
    if level > 100 || (level == 0 && charging != Some(true)) {
        return Some(identity_only_reading(name, Kind::Keyboard));
    }
    Some(UsbReading::named(name, Kind::Keyboard, level, charging))
}

fn query_eweadn_huafenda(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && matches!((c.input_len, c.output_len), (33, 33) | (65, 65))
            && c.supports_pair(0, 0)
            && match (receiver.pid, c.product_lower().as_str()) {
                (0xFEF9, "2.4g dongle" | "x87 v2") | (0xFEFA, "eweadn x87") => true,
                // 通用名称还要核对 X98 的双接口布局；只向 MI_03 发送设备信息查询。
                (0xFEFA, "2.4g dongle") if c.interface == Some(3) && c.input_len == 65 => {
                    receiver.collections.iter().any(|s| {
                        (s.interface, s.usage_page, s.usage) == (Some(4), 0xFF59, 0x0061)
                            && (s.input_len, s.output_len) == (65, 65)
                    })
                }
                _ => false,
            }
    })?;
    let size = col.output_len;
    let prod = col.product_lower();
    let req = make_huafenda_request(size, 56);
    let mut handle = col.open_read_write()?;
    interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(500),
        |reply| {
            let info = parse_huafenda_info(reply, size, 56)?;
            decode_eweadn_huafenda(info, &prod, receiver.pid)
        },
    )
}

fn decode_zornher_zh980_info(info: &[u8]) -> Option<()> {
    (info.len() >= 16 && info[12..16] == [0x0A, 0x00, 0x02, 0x00]).then_some(())
}

fn query_zornher_zh980(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && matches!((c.input_len, c.output_len), (33, 33) | (65, 65))
            && c.supports_pair(0, 0)
            && c.product_lower() == "2.4g dongle"
    })?;
    let size = col.output_len;
    let req = make_huafenda_request(size, 48);
    let mut handle = col.open_read_write()?;
    interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(500),
        |reply| {
            let info = parse_huafenda_info(reply, size, 48)?;
            decode_zornher_zh980_info(info)
        },
    )?;
    Some(identity_only_reading("佐赫 ZH980", Kind::Keyboard))
}

fn parse_gs3104t_pro_reply(reply: &[u8]) -> Option<(u8, bool)> {
    // 48 字节设备信息的首包已含接收器 ID、无线模式和电量；休眠时的 0 不是低电量。
    let info = parse_huafenda_info(reply, 33, 48)?;
    if strip_zero_report_id(reply)[2] != 24
        || info[4..8] != [0xAC, 0x05, 0x4F, 0x02]
        || info[16] != 2
        || !(1..=100).contains(&info[17])
    {
        return None;
    }
    // 高斯驱动只把 chargeStatus == 1 显示为充电中。
    Some((info[17], info[18] == 1))
}

fn query_gs3104t_pro(col: &Collection, batch: &Batch) -> Option<UsbReading> {
    const NAME: &str = "GANSS GS3104T Pro";
    if any_keyboard_key_pressed() {
        return None;
    }
    // 只在已核实的 MI_03 上查询设备信息，旧版接口仍走原来的 20 01 查询。
    if col.interface == Some(3)
        && let Some((level, charging)) = interrupt_query(
            &mut col.open_read_write()?,
            batch,
            &make_huafenda_request(33, 48),
            4,
            8,
            Duration::from_millis(500),
            parse_gs3104t_pro_reply,
        )
    {
        return Some(UsbReading::named(
            NAME,
            Kind::Keyboard,
            level,
            Some(charging),
        ));
    }
    query_sonix_status_verified(col, batch, NAME).filter(|r| r.battery != Some(0))
}

fn query_shared_05ac_024f(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    // Disambiguate strictly by collection product string & report contract:
    // 1. AULA F108 Pro ("f108pro dongle")
    // 2. Lofree Flow Lite84 ("2.4g wireless receiver" on FF02:0002)
    // 3. GANSS GS3104T Pro ("gs3104t-pro 2.4g" on FF60:0061)
    // 4. GANSS ES101T ("es101t 2.4g" on FF60:0061)
    // 5. Zornher ZH980 ("2.4g dongle" on FF60:0061)
    if let Some(r) = query_aula_f108_pro(receiver, batch) {
        return Some(r);
    }
    if let Some(r) = query_lofree_flow_lite84(receiver, batch) {
        return Some(r);
    }
    if let Some(col) = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && (c.input_len, c.output_len) == (33, 33)
            && c.supports_pair(0, 0)
            && is_gs3104t_pro_receiver(&c.product_lower())
    }) {
        return query_gs3104t_pro(col, batch);
    }
    if let Some(col) = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && (c.input_len, c.output_len) == (33, 33)
            && c.supports_pair(0, 0)
            && c.product_lower() == "es101t 2.4g"
    }) {
        return query_sonix_status_verified(col, batch, "GANSS ES101T");
    }
    query_zornher_zh980(receiver, batch)
}

fn parse_aula_f87_pro_v2c_reply(r: &[u8]) -> Option<u8> {
    for (lead, level_at) in [(0usize, 25usize), (1, 26)] {
        if r.len() > level_at && r[lead] == 0x55 && r[lead + 1] == 0x10 {
            let level = r[level_at];
            if (1..=100).contains(&level) {
                return Some(level);
            }
        }
    }
    None
}

fn query_aula_f87_pro_v2c(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x0C45, 0xFEFC)
            && (c.usage_page, c.usage) == (0xFF80, 0x0001)
            && c.input_len >= 26
            && c.output_len >= 3
    })?;
    let mut handle = col.open_read_write()?;
    let mut req = [0u8; 33];
    req[1] = 0xAA;
    req[2] = 0x10;
    let deadline = Instant::now() + Duration::from_millis(1_200);
    for _ in 0..2 {
        let _ = handle.flush_queue();
        if !handle.write(
            batch,
            &req[..col.output_len.min(33)],
            Duration::from_millis(300),
        ) {
            return None;
        }
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if rem.is_zero() {
                break;
            }
            let Some(r) = handle.read_hidapi(batch, 33, rem.min(Duration::from_millis(100))) else {
                break;
            };
            if let Some(level) = parse_aula_f87_pro_v2c_reply(&r) {
                let name = if col.product.trim().is_empty() {
                    "狼蛛 F87 Pro V2C"
                } else {
                    col.product.trim()
                };
                return Some(UsbReading::named(name, Kind::Keyboard, level, None));
            }
        }
    }
    None
}

fn parse_aula_f87_pro_v2d_reply(reply: &[u8]) -> Option<u8> {
    let r = if reply.len() == 33 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    (r.len() == 32 && r.starts_with(&[0x55, 0x10, 0x18, 0x00]) && (1..=100).contains(&r[25]))
        .then_some(r[25])
}

fn parse_eweadn_x87_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    let r = if reply.len() == 33 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    if r.len() != 32
        || !r.starts_with(&[0x55, 0x10, 0x18])
        || r[12..16] != [0x45, 0x0C, 0x06, 0x80]
        || r[24] != 2
        || r[25] > 100
    {
        return None;
    }
    let charging = match r[26] {
        0 => Some(false),
        1 | 2 => Some(true),
        _ => None,
    };
    Some((r[25], charging))
}

fn parse_gs3075t_reply(r: &[u8]) -> Option<(u8, bool)> {
    for (lead, level_at, charge_at) in [(0usize, 25usize, 26usize), (1, 26, 27)] {
        if r.len() > charge_at && r[lead] == 0x55 && r[lead + 1] == 0x10 {
            let level = r[level_at];
            if (1..=100).contains(&level) {
                return Some((level, matches!(r[charge_at], 0x01 | 0x02)));
            }
        }
    }
    None
}

fn query_shared_0c45_fefe(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    // All 5 0C45:FEFE protocols require distinct product strings on FF60:0061:
    // 1. Aula F87 Pro V2D ("aula f87prov2d dongle", iface 3)
    if let Some(col) = unique_collection(receiver, |c| {
        c.interface == Some(3)
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && (c.input_len, c.output_len) == (33, 33)
            && c.supports_pair(0, 0)
            && c.product_lower() == "aula f87prov2d dongle"
    }) {
        if any_keyboard_key_pressed() {
            return None;
        }
        let mut handle = col.open_read_write()?;
        let mut req = [0u8; 33];
        req[1..4].copy_from_slice(&[0xAA, 0x10, 0x18]);
        let level = interrupt_query(
            &mut handle,
            batch,
            &req,
            4,
            8,
            Duration::from_millis(300),
            parse_aula_f87_pro_v2d_reply,
        )?;
        return Some(UsbReading::named(
            "狼蛛 F87 Pro V2D",
            Kind::Keyboard,
            level,
            None,
        ));
    }

    // 2. AJAZZ AK980 / AK980 V2 (iface 3, product token ak980 / ak980v2)
    if let Some(col) = unique_collection(receiver, |c| {
        c.interface == Some(3)
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && (c.input_len, c.output_len) == (33, 33)
            && c.supports_pair(0, 0)
            && is_ajazz_ak980_product(&c.product)
    }) {
        return query_sonix_status_verified(col, batch, "黑爵 AK980");
    }

    // 3. EWEADN X87 ("2.4g dongle", inner paired VID/PID 0C45:8006 + wireless mode)
    if let Some(col) = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && (c.input_len, c.output_len) == (33, 33)
            && c.product_lower() == "2.4g dongle"
    }) {
        if any_keyboard_key_pressed() {
            return None;
        }
        let mut handle = col.open_read_write()?;
        let mut req = [0u8; 33];
        req[1..4].copy_from_slice(&[0xAA, 0x10, 0x18]);
        let (level, charging) = interrupt_query(
            &mut handle,
            batch,
            &req,
            8,
            8,
            Duration::from_millis(450),
            parse_eweadn_x87_reply,
        )?;
        return Some(UsbReading::named(
            "前行者 X87",
            Kind::Keyboard,
            level,
            charging,
        ));
    }

    // 4. GANSS GS3075T (product contains "gs3075t")
    if let Some(col) = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x0C45, 0xFEFE)
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && c.product_lower().contains("gs3075t")
            && c.output_len >= 33
    }) {
        if any_keyboard_key_pressed() {
            return None;
        }
        let mut handle = col.open_read_write()?;
        let mut req = [0u8; 33];
        req[1..4].copy_from_slice(&[0xAA, 0x10, 0x18]);
        let (level, charging) = interrupt_query(
            &mut handle,
            batch,
            &req,
            4,
            8,
            Duration::from_millis(750),
            parse_gs3075t_reply,
        )?;
        return Some(UsbReading::named(
            col.product.trim(),
            Kind::Keyboard,
            level,
            Some(charging),
        ));
    }

    // 5. ATTACKSHARK X66 (product contains "x66")
    for col in &receiver.collections {
        if (col.vid, col.pid) == (0x0C45, 0xFEFE)
            && (col.usage_page, col.usage) == (0xFF60, 0x0061)
            && col.product_lower().contains("x66")
            && col.output_len >= 33
        {
            if any_keyboard_key_pressed() {
                return None;
            }
            let Some(mut handle) = col.open_read_write() else {
                continue;
            };
            let req = make_sonix_20_01_request();
            if let Some(level) = interrupt_query(
                &mut handle,
                batch,
                &req,
                4,
                8,
                Duration::from_millis(600),
                |r| {
                    if r == req.as_slice() || r == &req[1..] {
                        return None;
                    }
                    parse_sonix_20_01_reply(r, false)
                },
            ) {
                return Some(UsbReading::named(
                    "ATTACKSHARK X66",
                    Kind::Keyboard,
                    level,
                    None,
                ));
            }
            break;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 8. AULA SC800 Max (38A6:28E9)
// ---------------------------------------------------------------------------

fn decode_aula_hx_reply(reply: &[u8], rid: u8, opcode: u8, minimum: usize) -> Option<Vec<u8>> {
    let body = if rid != 0 {
        if reply.first() != Some(&rid) {
            return None;
        }
        &reply[1..]
    } else {
        reply
    };
    if body.len() < 3 || body[0] != opcode || body[2] != 0 || body[1] == 0 {
        return None;
    }
    let length = usize::from(body[1] - 1);
    (length >= minimum && length <= body.len() - 3).then(|| body[3..3 + length].to_vec())
}

fn query_aula_sc800_max(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.product_lower() == "aula receiver"
            && (c.usage_page, c.usage) == (0xFFA8, 0x0002)
            && (42..=512).contains(&c.input_len)
            && (41..=512).contains(&c.output_len)
            && c.supports_output(11)
            && c.unique_input_id().is_some()
    })?;
    let rid = col.unique_input_id()?;
    let mut handle = col.open_read_write()?;

    let mut read_hx = |opcode: u8, min_len: usize| -> Option<Vec<u8>> {
        let req = [11u8, opcode];
        interrupt_query(
            &mut handle,
            batch,
            &req,
            4,
            8,
            Duration::from_millis(500),
            |reply| decode_aula_hx_reply(reply, rid, opcode, min_len),
        )
    };

    let link = read_hx(0xD0, 1)?;
    if link[0] != 1 {
        return None;
    }
    let identity = read_hx(0xA0, 11)?;
    if identity[..4] != [0xA6, 0x38, 0xE0, 0x2E] {
        return None;
    }
    let info = read_hx(0x81, 18)?;
    if info[14] > 100 {
        return None;
    }
    let charging = match info[13] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some(UsbReading::named(
        "狼蛛 SC800 Max",
        Kind::Mouse,
        info[14],
        charging,
    ))
}

// ---------------------------------------------------------------------------
// 9. BEITONG KP40D (20BC:515C)
// ---------------------------------------------------------------------------

fn parse_beitong_kp40d_reply(frame: &[u8]) -> Option<(u8, bool)> {
    (frame.len() == 64
        && frame.starts_with(&[0x02, 0x15])
        && frame[2] <= 100
        && matches!(frame[4], 0x50 | 0x51))
    .then_some((frame[2], frame[4] == 0x51))
}

fn query_beitong_kp40d(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0x00FF, 0x0003)
            && c.input_len >= 64
            && c.output_len >= 64
    })?;
    let mut handle = col.open_read_write()?;
    let mut req = [0u8; 64];
    req[0] = 0x02;
    req[1] = 0x15;
    let (level, charging) = interrupt_query(
        &mut handle,
        batch,
        &req,
        10,
        20,
        Duration::from_millis(500),
        parse_beitong_kp40d_reply,
    )?;
    Some(UsbReading::named(
        "北通 KP40D",
        Kind::Gamepad,
        level,
        Some(charging),
    ))
}

// ---------------------------------------------------------------------------
// 10. Dareu (EM905 25A7:FA93, EK87 Pro 260D:0037, A950 260D:1074/1084)
// ---------------------------------------------------------------------------

fn parse_areson_em905_reply(r: &[u8]) -> Option<(u8, bool)> {
    let b = r.get(..17)?;
    if sum_u8(b) != 0x55 || b[0] != 0x09 || b[1] != 0x04 || b[2] != 0x00 || b[6] > 10 {
        return None;
    }
    Some((b[6] * 10, b[7] != 0))
}

fn query_dareu_em905(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let cmd_col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.feature_len == 17
            && c.supports_feature(0x08)
    })?;
    let rep_col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF01, 0x0000) && c.input_len == 17 && c.supports_input(0x09)
    })?;
    let mut rep = rep_col.open_read_only()?;
    let mut cmd = cmd_col.open_read_write()?;
    let req = make_compx_power_request();
    for attempt in 0..2 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(200)) {
            return None;
        }
        let _ = rep.flush_queue();
        if !cmd.set_feature(batch, &req, Duration::from_millis(300)) {
            break;
        }
        let deadline = Instant::now() + Duration::from_millis(900);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if rem.is_zero() {
                break;
            }
            let Some(r) = rep.read_hidapi(batch, 64, rem.min(Duration::from_millis(250))) else {
                continue;
            };
            if let Some((level, charging)) = parse_areson_em905_reply(&r) {
                return Some(
                    UsbReading::named("达尔优 EM905 双模", Kind::Mouse, level, Some(charging))
                        .with_approximate(true),
                );
            }
        }
    }
    None
}

fn parse_dareu_ek87_pro_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    if reply.len() != 65
        || !reply.starts_with(&[0x00, 0x12, 0x03, 0x07, 0x80, 0x00, 0x00])
        || reply[8] > 100
        || reply[9] != 100
    {
        return None;
    }
    let charging = if reply[7] == 0 { Some(false) } else { None };
    Some((reply[8], charging))
}

fn query_dareu_ek87_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        c.interface == Some(3)
            && (c.usage_page, c.usage) == (0x000C, 0x0001)
            && c.product_lower() == "usb 2.4g receiver"
            && (c.input_len, c.output_len, c.feature_len) == (0, 0, 65)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x00u8, 0x10, 0x03, 0x07, 0x80];
    for _ in 0..3 {
        if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
            return None;
        }
        if let Some(reply) = handle.get_feature(batch, 0x00, Duration::from_millis(300))
            && let Some((level, charging)) = parse_dareu_ek87_pro_reply(&reply)
        {
            return Some(UsbReading::named(
                "达尔优 EK87 Pro",
                Kind::Keyboard,
                level,
                charging,
            ));
        }
    }
    None
}

fn parse_dareu_a950_reply(r: &[u8]) -> Option<(u8, bool)> {
    let frame = r.get(..17)?;
    if frame[0] != 0x09
        || frame[1] != 0x04
        || frame[2] != 0x00
        || frame[16] != compx_checksum(&frame[..16])
        || frame[6] > 100
    {
        return None;
    }
    Some((frame[6], frame[7] != 0))
}

fn query_dareu_a950(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let cmd_col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.feature_len >= 17
    })?;
    let rep_col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && (c.usage_page, c.usage) == (0xFF01, 0x0000)
            && c.input_len >= 17
    })?;
    let mut rep = rep_col.open_read_only()?;
    let mut cmd = cmd_col.open_read_write()?;
    if !drain_bounded(&mut rep, batch, 4) {
        return None;
    }
    let req = make_compx_power_request();
    if !cmd.set_feature(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    for _ in 0..4 {
        let Some(r) = rep.read_hidapi(batch, 17, Duration::from_millis(250)) else {
            break;
        };
        if let Some((level, charging)) = parse_dareu_a950_reply(&r) {
            let name = if receiver.pid == 0x1074 {
                "达尔优 A950"
            } else {
                "达尔优无线鼠标"
            };
            return Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 11. Darkrim Shadow (3654:6901)
// ---------------------------------------------------------------------------

fn crc16_ccitt_hqx(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn parse_darkrim_shadow_reply(reply: &[u8]) -> Option<(u8, bool)> {
    let r = if reply.len() == 65 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    if r.len() != 64 || r[0] != 0xFE || r[2] != 0x11 || r[9] != 1 {
        return None;
    }
    let payload_len = usize::from(r[7]);
    let end = 9 + payload_len;
    let count = usize::from(r[10]);
    if payload_len < 3
        || !(1..=(payload_len - 2)).contains(&count)
        || end + 2 > r.len()
        || crc16_ccitt_hqx(&r[..end]) != u16::from_be_bytes([r[end], r[end + 1]])
    {
        return None;
    }
    let take = count.min(2);
    let cells: Vec<u8> = r
        .get(11..11 + take)?
        .iter()
        .copied()
        .filter(|&v| (1..=100).contains(&(v & 0x7F)))
        .collect();
    let min_level = cells.iter().map(|&v| v & 0x7F).min()?;
    let charging = cells.iter().any(|&v| (v & 0x80) != 0);
    Some((min_level, charging))
}

fn query_darkrim_shadow(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if process_running("DARKRIM.exe") {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        c.interface == Some(3)
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && (c.input_len, c.output_len) == (65, 65)
            && c.supports_pair(0, 0)
    })?;
    let mut handle = col.open_read_write()?;
    let mut req = [0u8; 65];
    req[..15].copy_from_slice(&[
        0x00, 0xFE, 0x00, 0x10, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00, 0x09, 0x01, 0x00, 0xE2, 0x3C,
    ]);
    let (level, charging) = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(500),
        parse_darkrim_shadow_reply,
    )?;
    Some(UsbReading::named(
        "寸渊影弑",
        Kind::Headphones,
        level,
        Some(charging),
    ))
}

// ---------------------------------------------------------------------------
// 12. Darmoshark N5 (1915:0723 / 073C)
// ---------------------------------------------------------------------------

fn make_darmoshark_query(wireless: bool) -> [u8; 64] {
    let mut frame = [0u8; 64];
    frame[0] = 0x01 | if wireless { 0x40 } else { 0x00 };
    frame[2] = 129;
    frame[3] = 1;
    frame[63] = 0xA1u8.wrapping_sub(sum_u8(&frame[..63]));
    frame
}

fn parse_darmoshark_reply(data: &[u8]) -> Option<u8> {
    let d = if data.len() == 65 && data[0] == 0x00 {
        &data[1..]
    } else {
        data
    };
    if d.len() < 12 || (d[0] & 0x3F) != 0x01 || d[3] != 0x01 {
        return None;
    }
    let level = if d[6] == 0x15 && d[7] == 0x19 {
        d[11]
    } else {
        d[6]
    };
    (level <= 100).then_some(level)
}

fn query_darmoshark(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let wireless = receiver.pid == 0x0723;
    let payload = make_darmoshark_query(wireless);
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (receiver.vid, receiver.pid)
                && (c.usage_page, c.usage) == (0xFF0A, 0x0001)
                && c.input_len >= 64
                && c.output_len >= 64
        })
        .collect();
    cols.sort_by_key(|c| c.interface.unwrap_or(99));

    for col in cols {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let _ = handle.flush_queue();
        let wrote = if col.supports_output(0) && col.output_len >= 65 {
            let mut prefixed = [0u8; 65];
            prefixed[1..].copy_from_slice(&payload);
            handle.write(batch, &prefixed, Duration::from_millis(300))
        } else {
            handle.write(batch, &payload, Duration::from_millis(300))
        };
        if !wrote {
            continue;
        }
        for _ in 0..4 {
            let Some(r) = handle.read_hidapi(batch, 64, Duration::from_millis(500)) else {
                continue;
            };
            if let Some(level) = parse_darmoshark_reply(&r) {
                return Some(UsbReading::named("Darmoshark N5", Kind::Mouse, level, None));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 13. 8BitDo (Ultimate 2 XInput dongle 2DC8:310B & D-Input passive listen)
// ---------------------------------------------------------------------------

fn parse_eightbitdo_ultimate2_answer(data: &[u8]) -> Option<u8> {
    const ANSWER_PAD: [u8; 6] = [0x02, 0x04, 0x04, 0x00, 0x21, 0x01];
    if data.len() <= 23 || !data.starts_with(&ANSWER_PAD) {
        return None;
    }
    let level = data[18];
    (1..=100).contains(&level).then_some(level)
}

fn query_eightbitdo_ultimate2(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    const QUERY_INFO: [u8; 4] = [0x81, 0x04, 0x00, 0x01];
    const ANSWER_INFO: [u8; 6] = [0x02, 0x04, 0x04, 0x00, 0x00, 0x01];
    const QUERY_PAD: [u8; 7] = [0x81, 0x04, 0x21, 0x01, 0x00, 0x00, 0x06];

    for col in &receiver.collections {
        if (col.vid, col.pid) != (0x2DC8, 0x310B)
            || (col.usage_page, col.usage) != (0xFF7A, 0x0001)
            || col.input_len < 24
            || col.output_len < 7
        {
            continue;
        }
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        let _ = interrupt_query(
            &mut handle,
            batch,
            &QUERY_INFO,
            16,
            8,
            Duration::from_millis(250),
            |r| r.starts_with(&ANSWER_INFO).then_some(()),
        );
        if let Some(level) = interrupt_query(
            &mut handle,
            batch,
            &QUERY_PAD,
            16,
            8,
            Duration::from_millis(250),
            parse_eightbitdo_ultimate2_answer,
        ) {
            return Some(UsbReading::named(
                "8BitDo Ultimate 2",
                Kind::Gamepad,
                level,
                None,
            ));
        }
    }
    None
}

fn parse_eightbitdo_dinput_byte(byte: u8) -> Option<(u8, bool)> {
    let level = byte & 0x7F;
    let charging = (byte & 0x80) != 0;
    (1..=100).contains(&level).then_some((level, charging))
}

fn query_eightbitdo_dinput(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let (name, rid): (&str, u8) = match receiver.pid {
        0x6000 | 0x6100 => ("8BitDo SF30 Pro", 0x04),
        0x6001 | 0x6101 => ("8BitDo SN30 Pro", 0x04),
        0x6003 | 0x6006 => ("8BitDo Pro 2", 0x04),
        0x6009 => ("8BitDo Pro 3", 0x04),
        0x6012 => ("8BitDo Ultimate 2", 0x01),
        _ => return None,
    };
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| (c.vid, c.pid) == (0x2DC8, receiver.pid) && c.input_len > 14)
        .collect();
    cols.sort_by_key(|c| {
        if c.usage_page == 0x0001 && matches!(c.usage, 0x0004 | 0x0005) {
            0u8
        } else {
            1
        }
    });

    let budget_deadline = Instant::now() + Duration::from_millis(900);
    for col in cols {
        let Some(left) = budget_deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if left.is_zero() {
            break;
        }
        let Some(mut handle) = col.open_read_only() else {
            continue;
        };
        let window_end = Instant::now() + left.min(Duration::from_millis(400));
        for _ in 0..16 {
            let Some(rem) = window_end.checked_duration_since(Instant::now()) else {
                break;
            };
            if rem.is_zero() {
                break;
            }
            let Some(data) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(60)))
            else {
                break;
            };
            if data.len() > 14
                && data[0] == rid
                && let Some((level, charging)) = parse_eightbitdo_dinput_byte(data[14])
            {
                return Some(UsbReading::named(
                    name,
                    Kind::Gamepad,
                    level,
                    Some(charging),
                ));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 14. Edifier Halo Space & HECATE G3M Pro / G4M Pro / G5 Max
// ---------------------------------------------------------------------------

fn parse_edifier_halo_space_reply(reply: &[u8]) -> Option<u8> {
    if reply.len() != 64
        || !reply.starts_with(&[0x2F, 0xBB, 0xEC, 0xD0, 0x00, 0x01])
        || sum_u8(&reply[1..7]) != reply[7]
    {
        return None;
    }
    let level = reply[6] ^ 0xA5;
    (level <= 100).then_some(level)
}

fn query_edifier_halo_space(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(4)
            && (c.usage_page, c.usage) == (0xFF14, 0x0001)
            && (c.input_len, c.output_len, c.feature_len) == (64, 64, 0)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x2Eu8, 0xAA, 0xEC, 0xD0, 0x00, 0x00, 0x66];
    let level = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        3,
        Duration::from_millis(400),
        parse_edifier_halo_space_reply,
    )?;
    Some(UsbReading::named(
        "漫步者花再 Halo Space",
        Kind::Headphones,
        level,
        None,
    ))
}

fn parse_hecate_g3m_pro_reply(reply: &[u8]) -> Option<(u8, bool)> {
    (reply.len() == 64
        && reply.starts_with(&[0x04, 0x20, 0x00, 0x1A])
        && reply[5..7] == [0x00, 0x00]
        && !matches!(reply[7], 0xFE | 0xFF)
        && reply[8] <= 100
        && reply[9] <= 2
        && (reply[8] != 0 || reply[9] != 0))
        .then_some((reply[8], reply[9] == 2))
}

fn query_hecate_g3m_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF1C, 0x0092)
            && (c.input_len, c.output_len) == (64, 64)
            && c.supports_pair(0x04, 0x04)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x04u8, 0x20, 0x00, 0x1A, 0x06];
    let (level, charging) = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(1_400),
        parse_hecate_g3m_pro_reply,
    )?;
    Some(UsbReading::named(
        "漫步者 HECATE G3M Pro",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

fn parse_hecate_g4m_pro_reply(reply: &[u8]) -> Option<u8> {
    (reply.len() == 64
        && reply[0] == 0x04
        && reply[3] == 0x1A
        && !matches!(reply[7], 0xFE | 0xFF)
        && (1..=100).contains(&reply[8]))
    .then_some(reply[8])
}

fn query_hecate_g4m_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF1C, 0x0092)
            && c.product_lower() == "hecate g4m pro"
            && (c.input_len, c.output_len) == (64, 64)
            && c.supports_pair(0x04, 0x04)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x04u8, 0x20, 0x00, 0x1A, 0x06];
    let level = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(1_400),
        parse_hecate_g4m_pro_reply,
    )?;
    Some(UsbReading::named(
        "漫步者 HECATE G4M PRO",
        Kind::Mouse,
        level,
        None,
    ))
}

fn parse_hecate_g5_max_reply(reply: &[u8], expected_size: usize) -> Option<(u8, Option<bool>)> {
    if expected_size < 7
        || reply.len() != expected_size
        || !reply.starts_with(&[0xD0, 0x35, 0xBB])
        || !(3..=(expected_size - 4)).contains(&usize::from(reply[3]))
        || reply[4..6] != [0x00, 0x01]
        || !(1..=100).contains(&reply[6])
    {
        return None;
    }
    let charging = if reply[3] >= 4 {
        match reply[7] {
            0 | 2 => Some(false),
            1 => Some(true),
            _ => None,
        }
    } else {
        None
    };
    Some((reply[6], charging))
}

fn query_hecate_g5_max(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && (8..=512).contains(&c.input_len)
            && (5..=512).contains(&c.output_len)
            && c.supports_pair(0xD0, 0xD0)
    })?;
    let size = col.input_len;
    let mut handle = col.open_read_write()?;
    let req = [0xD0u8, 0x35, 0xBB, 0x01, 0x00];
    let (level, charging) = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(400),
        |reply| parse_hecate_g5_max_reply(reply, size),
    )?;
    Some(UsbReading::named(
        "漫步者 HECATE G5 Max",
        Kind::Headphones,
        level,
        charging,
    ))
}

// ---------------------------------------------------------------------------
// 15. EWEADN Mice (Zhanli 089D:062F, X23 Pro 04F3:026F, S9 Pro 372E:1026/103D)
// ---------------------------------------------------------------------------

fn make_eweadn_zhanli_request(cmd: u8) -> [u8; 33] {
    let mut f = [0u8; 33];
    f[1] = cmd;
    f[32] = sum_u8(&f[5..32]);
    f
}

fn parse_eweadn_zhanli_info(resp: &[u8]) -> Option<(u8, bool, String)> {
    let r = strip_zero_report_id(resp);
    if r.len() < 15 || r[0] != 0x30 || r[1] != 0x00 || r[13] > 100 {
        return None;
    }
    let dev_id: String = r[4..8]
        .iter()
        .copied()
        .filter(|&b| (0x20..0x7F).contains(&b))
        .map(char::from)
        .collect::<String>()
        .trim()
        .to_owned();
    Some((r[13], r[12] != 0, dev_id))
}

fn query_eweadn_zhanli(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x089D, 0x062F)
            && (c.usage_page, c.usage) == (0xFF01, 0x0010)
            && c.input_len >= 15
            && c.output_len >= 33
    })?;
    let mut handle = col.open_read_write()?;
    let req = make_eweadn_zhanli_request(0x30);
    for _ in 0..3 {
        let _ = handle.flush_queue();
        if !handle.write(batch, &req, Duration::from_millis(300)) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(180);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if rem.is_zero() {
                break;
            }
            let Some(resp) = handle.read_hidapi(batch, 33, rem.min(Duration::from_millis(120)))
            else {
                break;
            };
            if let Some((level, charging, dev_id)) = parse_eweadn_zhanli_info(&resp) {
                let name = match dev_id.as_str() {
                    "M156" => "EWEADN S9",
                    "M302" => "EWEADN H2",
                    _ if !col.product.trim().is_empty() => col.product.trim(),
                    _ => "EWEADN mouse",
                };
                return Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)));
            }
            if resp.len() >= 2 && resp[0] == 0x30 && resp[1] == 0x02 {
                break;
            }
        }
    }
    None
}

fn parse_eweadn_x23_passive(reply: &[u8], rid: u8) -> Option<u8> {
    let payload = if rid != 0 {
        if reply.len() != 32 || reply[0] != rid {
            return None;
        }
        &reply[1..]
    } else {
        reply
    };
    (payload.len() == 31 && payload.iter().any(|&b| b != 0) && payload[3] <= 100)
        .then_some(payload[3])
}

fn query_eweadn_x23_passive(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.product_lower() == "x23 pro receiver"
            && c.interface == Some(1)
            && c.col == Some(4)
            && (c.usage_page, c.usage) == (0x000A, 0x0000)
            && c.input_len == 32
            && c.unique_input_id().is_some()
    })?;
    let rid = col.unique_input_id()?;
    let level = listen_passive(col, batch, Duration::from_millis(450), |reply| {
        parse_eweadn_x23_passive(reply, rid)
    })?;
    Some(UsbReading::named(
        "前行者 X23 Pro",
        Kind::Mouse,
        level,
        None,
    ))
}

fn parse_eweadn_ydx_status(data: &[u8]) -> Option<Option<(u8, Option<bool>)>> {
    if data.len() != 32 || data[0] != 0x04 || !matches!(data[1], 0 | 1) {
        return None;
    }
    if data[1] == 0 {
        return Some(None);
    }
    let (level, charge) = (data[4], data[5]);
    if level > 100 {
        return None;
    }
    let pct = if charge == 2 { 100 } else { level };
    let charging = match charge {
        0 | 2 => Some(false),
        1 => Some(true),
        _ => None,
    };
    Some(Some((pct, charging)))
}

fn query_eweadn_ydx(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if receiver
        .collections
        .iter()
        .any(|c| c.product_lower() == "x23 pro receiver")
    {
        return None;
    }
    let status_cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (0x04F3, 0x026F)
                && c.interface == Some(1)
                && (c.usage_page, c.usage) == (0x000A, 0x0000)
        })
        .collect();
    if status_cols.len() != 2 {
        return None;
    }
    let input_col = status_cols
        .iter()
        .copied()
        .find(|c| (c.input_len, c.output_len, c.feature_len) == (32, 0, 0))?;
    let feat_col = status_cols
        .iter()
        .copied()
        .find(|c| (c.input_len, c.output_len, c.feature_len) == (0, 0, 32))?;

    let mut reader = input_col.open_read_only()?;
    let mut feature = feat_col.open_read_only()?;
    if !drain_bounded(&mut reader, batch, 32) {
        return None;
    }
    let _ = feature.get_feature(batch, 0x05, Duration::from_millis(300))?;

    let deadline = Instant::now() + Duration::from_millis(900);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        let Some(data) = reader.read_hidapi(batch, 32, rem.min(Duration::from_millis(100))) else {
            break;
        };
        if let Some(parsed) = parse_eweadn_ydx_status(&data) {
            let (level, charging) = parsed?;
            let prod = receiver.product_lower();
            let name = match prod.as_str() {
                "mofii mbf1000 pro" | "mbf1000 pro" => "魔比风 MBF1000 Pro",
                "eweadn x23 pro" | "x23 pro" => "EWEADN X23 Pro",
                _ => "04F3:026F 2.4G 鼠标接收器",
            };
            return Some(UsbReading::named(name, Kind::Mouse, level, charging));
        }
    }
    None
}

fn parse_eweadn_s9_pro_1026_reply(reply: &[u8]) -> Option<(u8, bool)> {
    if !matches!(reply.len(), 16 | 64) || reply[0] != 0x03 || reply[2] != 0 {
        return None;
    }
    if reply.len() == 16 {
        if reply[1] != 0x50 || reply[5] != 1 {
            return None;
        }
    } else if reply[4] != 0 || !(7..=58).contains(&reply[3]) {
        return None;
    }
    let level = reply[6] & 0x7F;
    let charging = (reply[6] & 0x80) != 0;
    (level <= 100 && (level != 0 || charging)).then_some((level, charging))
}

fn query_eweadn_s9_pro_1026(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        matches!((c.usage_page, c.usage), (0xFF00, 0x0001) | (0xFF06, 0x0001))
            && c.feature_len == 64
            && c.supports_feature(0x03)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x03u8, 0x20, 0x50, 0x00, 0x00, 0x4F, 0x81];
    if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(100)) {
        return None;
    }
    let reply = handle.get_feature(batch, 0x03, Duration::from_millis(300))?;
    let (level, charging) = parse_eweadn_s9_pro_1026_reply(&reply)?;
    Some(UsbReading::named(
        "前行者 S9 Pro",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

fn parse_eweadn_s9_pro_103d_reply(reply: &[u8]) -> Option<(u8, bool)> {
    if reply.len() != 64 || !reply.starts_with(&[0x03, 0x50, 0x00, 0x0B, 0x02, 0x01]) {
        return None;
    }
    let level = reply[6] & 0x7F;
    let charging = (reply[6] & 0x80) != 0;
    (1..=100).contains(&level).then_some((level, charging))
}

fn query_eweadn_s9_pro_103d(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFF00, 0x0001)
            && c.feature_len == 64
            && c.supports_feature(0x03)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x03u8, 0x22, 0x50, 0x00, 0x02, 0x4F, 0x81];
    if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(100)) {
        return None;
    }
    let reply = handle.get_feature(batch, 0x03, Duration::from_millis(300))?;
    let (level, charging) = parse_eweadn_s9_pro_103d_reply(&reply)?;
    Some(UsbReading::named(
        "前行者 S9 Pro",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

// ---------------------------------------------------------------------------
// 16. Flydigi V1 (DInput) & V2
// ---------------------------------------------------------------------------

fn flydigi_reading(name: &str, battery: Option<u8>, charging: bool) -> UsbReading {
    UsbReading {
        sub_key: String::new(),
        name: Some(name.to_owned()),
        kind: Some(Kind::Gamepad),
        battery,
        charging: Some(charging),
        approximate: battery.is_some(),
        parts: None,
    }
}

fn flydigi_power(model: u8, power: u8) -> Option<UsbReading> {
    // 同一接收器甚至会把八爪鱼报成 VADER3，按空间站 DeviceType 区分联名款和代际。
    let name = match model {
        25 | 30 | 31 => "飞智冰原狼",
        82 | 83 | 89 | 90 | 94 => "飞智冰原狼 2",
        95 | 97 => "飞智冰原狼 3",
        132 | 146..=148 | 151 => "飞智冰原狼 4",
        80 | 81 | 88 => "飞智黑武士 3 Pro",
        84 | 86 | 87 | 92 | 93 | 102..=104 => "飞智八爪鱼 4",
        85 | 91 | 105 => "飞智黑武士 4 Pro",
        130 => "飞智黑武士 5 Pro",
        _ => return None,
    };
    let state = power >> 4;
    let step = power & 0x0F;
    let battery = match (state, step) {
        // 黑武士 4/5 的 V2 固件原本支持零档；其他型号上电初期可能还没有读数。
        (0 | 1, 0) if matches!(model, 85 | 91 | 105 | 130) => Some(0),
        (0 | 1, 1..=5) => Some(step * 20),
        (1, 0 | 6) => None,
        (2, 0..=5) => Some(100),
        _ => return None,
    };
    Some(flydigi_reading(name, battery, state != 0))
}

fn parse_flydigi_v1(frame: &[u8]) -> Option<UsbReading> {
    // 04 FE 是持续上报的按键和体感数据，加速度字节也可能恰好等于 EC。
    if frame.len() != 32 || frame[0] != 4 || frame[1] == 0xFE || frame[15] != 0xEC {
        return None;
    }
    // V1 的第六档只表示充电；刚开机的空读数不触发低电提醒。
    let power = match frame[11] {
        0 => return None,
        6 => 0x16,
        value => value,
    };
    flydigi_power(frame[3], power)
}

fn query_flydigi_v1(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(2)
            && (c.usage_page, c.usage) == (0xFFA0, 0x0001)
            && c.input_len == 32
            && matches!(c.output_len, 32 | 64)
            && c.supports_pair(4, 5)
    })?;
    let mut handle = col.open_read_write()?;
    // 接收器偶尔丢掉首个查询，限次重试；write 会按描述符补零。
    (0..2).find_map(|_| {
        interrupt_query(
            &mut handle,
            batch,
            &[0x05, 0xEC],
            8,
            256,
            Duration::from_millis(200),
            parse_flydigi_v1,
        )
    })
}

fn parse_flydigi_v2(frame: &[u8]) -> Option<UsbReading> {
    let body = match frame {
        [0 | 3 | 4, rest @ ..] => rest,
        _ => frame,
    };
    if body.len() < 17 || !body.starts_with(&[0x5A, 0xA5, 0x01]) {
        return None;
    }
    // 冰原狼 4 的部分 XInput 固件省略分包序号，型号和电量一起前移。
    if body[3] == 0x10 && body[5] == 0 && matches!(body[4], 132 | 146..=148 | 151) {
        return flydigi_power(body[4], body[10]);
    }
    if body[4] != 0 {
        return None;
    }
    flydigi_power(body[5], body[11])
}

fn query_flydigi_v2(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    // 同一手柄还暴露游戏输入和 FFEE 集合。先确认厂商集合唯一，再核对其描述符。
    let col = unique_collection(receiver, |c| {
        c.usage_page == 0xFFA0 && (c.usage == 1 || (receiver.pid != 0x2502 && c.usage == 0))
    })?;
    // 045E:028E 也用于真正的 Xbox 手柄，只有明确标为飞智的厂商接口才可查询。
    if receiver.vid == 0x045E
        && !receiver.product_lower().contains("flydigi")
        && !col.product_lower().contains("flydigi")
        && !col.manufacturer.to_ascii_lowercase().contains("flydigi")
    {
        return None;
    }
    if receiver.vid == 0x37D7
        && (receiver.pid == 0x2502 || (col.usage == 1 && col.supports_pair(0, 0)))
    {
        return query_flydigi_unnumbered(col, batch);
    }
    // 保留旧固件的有编号接口与 usage 0，但不要猜报告 ID，也无需发 07 查询代际。
    if col.input_len < 17 || col.output_len < 6 {
        return None;
    }
    let id = if col.supports_output(3) && (col.supports_input(4) || col.supports_input(3)) {
        3
    } else if col.supports_pair(0, 0) {
        0
    } else {
        return None;
    };
    interrupt_query(
        &mut col.open_read_write()?,
        batch,
        &[id, 0x5A, 0xA5, 1, 2, 0],
        40,
        20,
        Duration::from_millis(500),
        parse_flydigi_v2,
    )
}

fn parse_flydigi_apex5_reply(reply: &[u8]) -> Option<(Option<u8>, bool)> {
    if reply.len() != 32
        || !reply.starts_with(&[0x04, 0x5A, 0xA5, 0x01, 0x01, 0x00])
        || !matches!(reply[6], 128 | 129 | 133 | 134)
        || !matches!(reply[7], 1 | 2)
    {
        return None;
    }
    let charging = reply[12] >> 4;
    let tier = reply[12] & 0x0F;
    if charging == 1 {
        return Some((None, true));
    }
    if charging == 0 && tier <= 5 {
        return Some((Some(tier * 20), false));
    }
    None
}

fn query_flydigi_apex(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(2)
            && (c.usage_page, c.usage) == (0xFFA0, 0x0001)
            && (c.input_len, c.output_len) == (32, 32)
            && c.supports_pair(0x04, 0x03)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x03u8, 0x5A, 0xA5, 0x01, 0x02, 0x03];
    interrupt_query(
        &mut handle,
        batch,
        &req,
        128,
        128,
        Duration::from_millis(300),
        |reply| {
            if let Some((battery, charging)) = parse_flydigi_apex5_reply(reply) {
                return Some(flydigi_reading("飞智 APEX5", battery, charging));
            }
            parse_flydigi_v2(reply)
        },
    )
}

fn parse_flydigi_apex6(frame: &[u8]) -> Option<UsbReading> {
    // 仅接受单包 GET_INFO。校验覆盖命令到最后一个数据字节，排除回显及截断包。
    if frame.len() != 32
        || !frame.starts_with(&[0x5A, 0xA5, 1, 1, 0])
        || !matches!(frame[5], 0x95 | 0x96 | 0x98 | 0x99)
        || !matches!(frame[6], 0 | 1) // USB 直连或接收器
        || sum_u8(&frame[2..31]) != frame[31]
    {
        return None;
    }
    let tier = frame[11] & 0x0F;
    let (battery, charging) = match (frame[11] >> 4, tier) {
        // 尚未上报档位时不触发低电告警；满电是独立状态，不能把坏档位钳到 100%。
        (1, 0) => (None, true),
        (state @ 0..=1, 1..=10) => (Some(tier * 10), state == 1),
        (2, 0..=10) => (Some(100), false),
        _ => return None,
    };
    Some(flydigi_reading("飞智八爪鱼 6 系列手柄", battery, charging))
}

fn parse_flydigi_unnumbered(pid: u16, frame: &[u8]) -> Option<UsbReading> {
    // 八爪鱼 6 必须独立校验，绝不能把无效包交给旧的五档解析器。
    if pid == 0x2502 {
        return parse_flydigi_apex6(frame);
    }
    if let Some(reading) = parse_flydigi_v2(frame) {
        return Some(reading);
    }
    // 部分黑武士、冰原狼省略型号。只对专有 PID、首包及空型号兜底。
    let name = match pid {
        0x2401 => "飞智黑武士 4/5 Pro",
        0x2414 | 0x2601 => "飞智冰原狼 4",
        _ => return None,
    };
    if !matches!(frame, [0x5A, 0xA5, 1, 0 | 1, 0, 0, ..]) {
        return None;
    }
    let power = *frame.get(11)?;
    match (power >> 4, power & 15) {
        (state @ 0..=1, tier @ 1..=5) => Some(flydigi_reading(name, Some(tier * 20), state == 1)),
        (2, 0..=5) => Some(UsbReading::named(name, Kind::Gamepad, 100, Some(false))),
        _ => None,
    }
}

fn flydigi_info_requests(pid: u16, input: usize, output: usize) -> Option<[&'static [u8]; 2]> {
    // GPA6 的校验在帧尾，早期协议紧跟长度字段，另有省略校验的旧接收器。
    const INFO: [u8; 6] = [0, 0x5A, 0xA5, 1, 2, 3];
    const GPA6: [u8; 33] = {
        let mut data = [0; 33];
        data.split_at_mut(5).0.copy_from_slice(INFO.split_at(5).0);
        data[32] = 3;
        data
    };
    // Windows 的报告长度含首字节 00，写入时其余字节按实际输出长度补零。
    match (pid, input, output) {
        (0x2502, 33, 33) => Some([&GPA6, &INFO]),
        (0x2401 | 0x2414 | 0x2601, 32..=65, 32..=65) => Some([&INFO, &INFO[..5]]),
        _ => None,
    }
}

fn query_flydigi_unnumbered(col: &Collection, batch: &Batch) -> Option<UsbReading> {
    let requests = flydigi_info_requests(col.pid, col.input_len, col.output_len)?;
    if !col.supports_pair(0, 0)
        || (1..=u8::MAX).any(|id| col.supports_input(id) || col.supports_output(id))
    {
        return None;
    }
    let mut handle = col.open_read_write()?;
    for request in requests {
        if !handle.flush_queue() || !handle.write(batch, request, Duration::from_millis(200)) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(350);
        for _ in 0..20 {
            let Some(wait) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Some(report) = handle.read_raw(batch, wait) else {
                break;
            };
            if report.len() == col.input_len
                && let Some(data) = report.strip_prefix(&[0])
                && let Some(reading) = parse_flydigi_unnumbered(col.pid, data)
            {
                return Some(reading);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 17. GameSir (3537)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum GameSirProtocol {
    Nova,
    NovaBit7,
    BaseInfo,
    SapJoy,
    Cyclone2,
    G7Pro8K,
}

const GAMESIR_SUPER_NOVA: &str = "盖世小鸡 超新星";

fn gamesir_model(pid: u16) -> Option<(GameSirProtocol, &'static str)> {
    use GameSirProtocol::*;
    // 接收器和直连充电可能使用不同 PID。只对已知型号查询，普通 G7 Pro 走 WGI。
    Some(match pid {
        0x1098 => (Nova, "盖世小鸡 启明星2"),
        0x100F | 0x1040 => (Nova, "GameSir Nova 2 Lite"),
        0x1141 | 0x10BD => (NovaBit7, "GameSir Nova Vision"),
        0x105A | 0x10BE => (NovaBit7, "GameSir T3XS"),
        0x10ED | 0x10EF => (BaseInfo, "GameSir Cyclone 3"),
        0x10E8 | 0x10E9 => (BaseInfo, "GameSir N3S"),
        0x100E => (SapJoy, GAMESIR_SUPER_NOVA),
        0x103E => (SapJoy, "GameSir 无线手柄"),
        0x1050 => (SapJoy, "GameSir Tarantula Pro"),
        0x0575 | 0x100B | 0x101D | 0x102A | 0x1053 => (Cyclone2, "GameSir Cyclone 2"),
        0x1032 | 0x1033 => (G7Pro8K, "GameSir G7 Pro 8K Royal2"),
        0x10C5 | 0x10C6 => (G7Pro8K, "GameSir G7 Pro 8K Aimlabs"),
        0x10C7 | 0x10C8 => (G7Pro8K, "GameSir G7 Pro 8K Nioh 3"),
        0x10C9 | 0x10CA => (G7Pro8K, "GameSir G7 Pro 8K NBA 2K"),
        0x10FD | 0x10FE => (G7Pro8K, "GameSir G7 Pro 8K Golden Apple"),
        0x0913 | 0x0914 | 0x1034 | 0x1035 | 0x10B7..=0x10B9 | 0x10CB..=0x10CE | 0x10FB | 0x10FC => {
            (G7Pro8K, "GameSir G7 Pro 8K")
        }
        _ => return None,
    })
}

fn parse_gamesir_reply(
    (protocol, mut name): (GameSirProtocol, &str),
    frame: &[u8],
) -> Option<UsbReading> {
    use GameSirProtocol::*;
    let (level, charging) = match protocol {
        Nova | NovaBit7 => {
            // FF7A 还会主动推送 F4 00 按键帧，不能把它或查询回显当作设备信息。
            let r = strip_zero_report_id(frame);
            if r.len() < 19 || r[0] != 0x01 || r[2..18].iter().all(|&v| v == 0) {
                return None;
            }
            if matches!(protocol, NovaBit7) {
                (r[18] & 0x7F, r[18] & 0x80 != 0)
            } else {
                (r[18], r[18] == 0xFF)
            }
        }
        BaseInfo => {
            let r = strip_zero_report_id(frame);
            if r.len() < 35 || !r.starts_with(&[0x20, 0x00, 0x23]) {
                return None;
            }
            (r[21], r[22] == 1)
        }
        SapJoy => {
            // 长度包含长度字节本身，不含报告 ID；必须覆盖电量及末尾的设备类型。
            if frame.len() < 15
                || frame[0] != 0x06
                || frame[2..4] != [0x0A, 0x01]
                || !(14..frame.len()).contains(&usize::from(frame[1]))
            {
                return None;
            }
            // 空载接收器的空白设备信息不代表电量为零。
            if frame[4..13].iter().all(|&v| v == 0) {
                return None;
            }
            // 103E 是共用接收器，Super Nova 在设备信息中上报型号 03。
            if frame[4] == 3 {
                name = GAMESIR_SUPER_NOVA;
            }
            (frame[13], frame[13] == 0xFF)
        }
        Cyclone2 | G7Pro8K => {
            // 底座可能先给一帧全零占位；Aimlabs 固件还可能只置第 30 字节的 bit 4。
            if frame.len() < 37 || frame[0] != 0x12 || frame[1..].iter().all(|&v| v == 0) {
                return None;
            }
            let charging =
                frame[35] & 1 != 0 || (matches!(protocol, G7Pro8K) && frame[30] & 0x10 != 0);
            (frame[36], charging)
        }
    };

    // 这两种协议的 FF 只表示正在充电，不能沿用上次的低电量或当作满电。
    let battery = match level {
        0..=100 => Some(level),
        0xFF if matches!(protocol, Nova | SapJoy) => None,
        _ => return None,
    };
    Some(UsbReading {
        battery,
        charging: Some(charging),
        ..identity_only_reading(name, Kind::Gamepad)
    })
}

fn query_gamesir(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    use GameSirProtocol::*;
    let model = gamesir_model(receiver.pid)?;
    let col = unique_collection(receiver, |c| match model.0 {
        Nova | NovaBit7 | BaseInfo => {
            (c.usage_page, c.usage) == (0xFF7A, 1)
                && (c.input_len, c.output_len) == (65, 65)
                && (receiver.pid != 0x1098 || c.interface == Some(2))
                && c.supports_pair(0, 0)
        }
        SapJoy => {
            (c.usage_page, c.usage) == (0xFFA0, 1)
                && (c.input_len, c.output_len, c.feature_len) == (64, 32, 0)
                && (receiver.pid != 0x103E || c.interface == Some(1))
                && c.supports_pair(0x06, 0x07)
        }
        Cyclone2 | G7Pro8K => {
            (c.usage_page, c.usage) == (0xFFF0, 0x0040)
                && c.input_len >= 37
                && c.output_len >= 2
                // 空闲的 G7 底座也使用 0575，不能仅凭 PID 认作 Cyclone 2。
                && (receiver.pid != 0x0575 || c.product_lower().contains("cyclone"))
                && c.supports_pair(0x12, 0x0F)
        }
    })?;
    let mut handle = col.open_read_write()?;
    let mut read = |request: &[u8]| {
        interrupt_query(
            &mut handle,
            batch,
            request,
            4,
            40,
            Duration::from_millis(500),
            |r| parse_gamesir_reply(model, r),
        )
    };
    match model.0 {
        Nova | NovaBit7 => read(&[0x00, 0x01, 0x01]),
        BaseInfo => read(&[0x00, 0x20, 0x00, 0x04, 0x24]),
        SapJoy => read(&[0x07, 0x03, 0x0A, 0x01]),
        Cyclone2 | G7Pro8K => {
            // 部分固件读当前配置后不推送状态，补发一次 Connect 的临时心跳。
            read(&[0x0F, 0x0B]).or_else(|| read(&[0x0F, 0xF2]))
        }
    }
}

// ---------------------------------------------------------------------------
// 18. Incott 8K (093A:522C) & IPI Qi Pro (3554:FB4F)
// ---------------------------------------------------------------------------

fn parse_incott_8k_reply(reply: &[u8]) -> Option<(u8, bool)> {
    if reply.len() != 8 || reply[0] != 0x09 {
        return None;
    }
    let level = reply[1] & 0x7F;
    let charging = (reply[1] & 0x80) != 0;
    (1..=100).contains(&level).then_some((level, charging))
}

fn query_incott_8k(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.product_lower() == "incott 8k wireless mouse"
            && c.interface == Some(3)
            && (c.usage_page, c.usage) == (0xFF05, 0x0001)
            && c.input_len == 8
            && c.supports_input(0x09)
    })?;
    let (level, charging) = listen_passive(
        col,
        batch,
        Duration::from_millis(450),
        parse_incott_8k_reply,
    )?;
    Some(UsbReading::named(
        "因科特 8K 无线鼠标",
        Kind::Mouse,
        level,
        Some(charging),
    ))
}

fn make_compx_online_request() -> [u8; 17] {
    let mut frame = [0u8; 17];
    frame[0] = 0x08;
    frame[1] = 0x03;
    frame[16] = compx_checksum(&frame[..16]);
    frame
}

fn parse_ipi_qi_pro_online(reply: &[u8]) -> Option<bool> {
    (reply.len() == 17
        && reply.starts_with(&[0x08, 0x03, 0x00])
        && reply[6] <= 1
        && reply[3..16].iter().any(|&b| b != 0)
        && reply[16] == compx_checksum(&reply[..16]))
    .then_some(reply[6] == 1)
}

fn query_ipi_qi_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && (c.input_len, c.output_len) == (17, 17)
            && c.supports_pair(0x08, 0x08)
    })?;
    let mut handle = col.open_read_write()?;
    let online_req = make_compx_online_request();
    let online = interrupt_query(
        &mut handle,
        batch,
        &online_req,
        4,
        8,
        Duration::from_millis(300),
        parse_ipi_qi_pro_online,
    )?;
    if !online {
        return None;
    }
    let power_req = make_compx_power_request();
    let (level, charging) = interrupt_query(
        &mut handle,
        batch,
        &power_req,
        4,
        8,
        Duration::from_millis(300),
        |r| {
            if !r.starts_with(&[0x08, 0x04, 0x00]) {
                return None;
            }
            parse_compx_power_reply(r)
        },
    )?;
    Some(UsbReading::named(
        "IPI 奇 Pro",
        Kind::Mouse,
        level,
        charging,
    ))
}

// ---------------------------------------------------------------------------
// 19. Lofree (Hyzen 388D:0025, Flow Lite84 05AC:024F & 3554:FA0A, AULA V9 Max+ 320F:22A0)
// ---------------------------------------------------------------------------

fn make_lofree_flow_request(cmd: u8) -> [u8; 17] {
    let mut frame = [0u8; 17];
    frame[0] = 0x08;
    frame[1] = cmd;
    frame[5] = 0x80;
    frame[16] = compx_checksum(&frame[..16]);
    frame
}

fn parse_lofree_flow_reply(r: &[u8], cmd: u8) -> Option<&[u8]> {
    let frame = r.get(..17)?;
    (frame[0] == 0x08
        && frame[1] == cmd
        && frame[2] == 0x00
        && frame[16] == compx_checksum(&frame[..16]))
    .then_some(frame)
}

fn query_lofree_flow_lite84(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && c.product_lower() == "2.4g wireless receiver"
            && (c.usage_page, c.usage) == (0xFF02, 0x0002)
            && c.output_len == 17
            && c.input_len >= 17
    })?;
    let mut handle = col.open_read_write()?;
    if !drain_bounded(&mut handle, batch, 4) {
        return None;
    }

    let mut ask = |cmd: u8| -> Option<[u8; 17]> {
        let req = make_lofree_flow_request(cmd);
        if !handle.write(batch, &req, Duration::from_millis(300)) {
            return None;
        }
        for _ in 0..4 {
            let r = handle.read_hidapi(batch, 17, Duration::from_millis(250))?;
            if r.as_slice() == req.as_slice() {
                continue;
            }
            if let Some(f) = parse_lofree_flow_reply(&r, cmd) {
                return f.try_into().ok();
            }
        }
        None
    };

    let online = ask(0x03)?;
    if online[6] != 1 {
        return None;
    }
    let reply = ask(0x04)?;
    let level = reply[6];
    if level > 100 {
        return None;
    }
    Some(UsbReading::named(
        "Lofree Flow Lite84",
        Kind::Keyboard,
        level,
        Some(reply[7] == 1),
    ))
}

fn make_lofree_04_frame(b2: u8) -> [u8; 32] {
    let mut frame = [0u8; 32];
    frame[0] = 0x04;
    frame[3] = b2;
    frame
}

fn lofree_04_wait(
    handle: &mut HidHandle,
    batch: &Batch,
    deadline: Instant,
    watch_link: bool,
    link_down: &mut bool,
    want: impl Fn(&[u8]) -> bool,
) -> Option<Vec<u8>> {
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() {
            break;
        }
        let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(100))) else {
            continue;
        };
        if r.len() < 2 || r[0] != 0x04 {
            continue;
        }
        let p = &r[1..];
        if watch_link && p.len() > 7 && p[0] == 0xAA && p[2] == 0xAA {
            if p[7] != 0xFF {
                *link_down = true;
            }
            continue;
        }
        if want(p) {
            return Some(p.to_vec());
        }
    }
    None
}

fn lofree_04_transaction(
    handle: &mut HidHandle,
    batch: &Batch,
    cmd: u8,
    watch_link: bool,
    link_down: &mut bool,
) -> Option<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_millis(2_000);
    let _ = handle.flush_queue();
    if !handle.write(
        batch,
        &make_lofree_04_frame(0x01),
        Duration::from_millis(300),
    ) {
        return None;
    }
    lofree_04_wait(handle, batch, deadline, watch_link, link_down, |p| {
        p.len() >= 3 && p[2] == 0x01
    })?;

    if !handle.write(
        batch,
        &make_lofree_04_frame(cmd),
        Duration::from_millis(300),
    ) {
        return None;
    }
    let answer = lofree_04_wait(handle, batch, deadline, watch_link, link_down, |p| {
        p.len() > 7 && (p[2] == cmd || p[2] == 0x00) && p[4] == 0x00 && p[5] == 0x00
    });

    let _ = handle.write(
        batch,
        &make_lofree_04_frame(0x02),
        Duration::from_millis(300),
    );
    let end_wait = deadline.min(Instant::now() + Duration::from_millis(400));
    let _ = lofree_04_wait(handle, batch, end_wait, watch_link, link_down, |p| {
        p.len() >= 3 && p[2] == 0x02
    });
    answer
}

fn query_lofree_hyzen(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x388D, 0x0025)
            && (c.usage_page, c.usage) == (0xFF1C, 0x0092)
            && c.output_len >= 32
            && c.input_len >= 9
    })?;
    let mut handle = col.open_read_write()?;
    let mut link_down = false;
    let online = lofree_04_transaction(&mut handle, batch, 0xAA, false, &mut link_down)?;
    if online[7] == 0 {
        return None;
    }
    let answer = lofree_04_transaction(&mut handle, batch, 0x1A, false, &mut link_down)?;
    let level = answer[7];
    if level > 100 {
        return None;
    }
    let short_prod = col.product.split('@').next().unwrap_or("").trim();
    let name = if short_prod.is_empty() {
        "Lofree Hyzen".to_owned()
    } else {
        format!("Lofree {short_prod}")
    };
    Some(UsbReading::named(name, Kind::Keyboard, level, None))
}

fn query_aula_v9_mouse(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (receiver.vid, receiver.pid)
            && (c.usage_page, c.usage) == (0xFF1C, 0x0092)
            && c.output_len >= 32
            && c.input_len >= 9
    })?;
    let mut handle = col.open_read_write()?;
    let mut link_down = false;
    let answer = lofree_04_transaction(&mut handle, batch, 0x1A, true, &mut link_down)?;
    if link_down {
        return None;
    }
    let level = answer[7];
    if !(1..=100).contains(&level) {
        return None;
    }
    let charge = answer.get(8).copied().unwrap_or(0);
    let charging = matches!(charge, 1 | 2);
    let name = if col.product.trim().is_empty() {
        "AULA V9 Max+"
    } else {
        col.product.trim()
    };
    Some(UsbReading::named(name, Kind::Mouse, level, Some(charging)))
}

// ---------------------------------------------------------------------------
// 20. Machenike L7 Arctic / Mix (248A:FF4C/FF4E) & L8 Max (369B:0044)
// ---------------------------------------------------------------------------

fn parse_machenike_l7_status(r: &[u8], cable: bool) -> Option<Option<(u8, bool)>> {
    if r.len() < 21 || r[0] != 0x51 || r[1] != 0x06 || r[4..8] != [0x8A, 0x24, 0x4E, 0xFF] {
        return None;
    }
    let expected_mode = if cable { 0 } else { 1 };
    if (r[10] & 0x07) != expected_mode {
        return None;
    }
    let connected = cable || (r[10] & 0x08) != 0;
    if !connected {
        return Some(None);
    }
    if r[11] > 100 || r[12] > 1 {
        return None;
    }
    Some(Some((r[11], r[12] == 1)))
}

fn query_machenike_l7(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let cable = receiver.pid == 0xFF4E;
    let expected_iface = if cable { 2 } else { 1 };
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x248A, receiver.pid)
            && c.product.contains("L7")
            && c.interface == Some(expected_iface)
            && (c.usage_page, c.usage) == (0x008C, 0x0001)
            && (c.input_len, c.output_len) == (33, 33)
            && c.feature_len >= 21
    })?;
    let mut handle = col.open_read_write()?;
    if !handle.set_feature(batch, &[0x51, 0x06], Duration::from_millis(300)) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        if rem.is_zero() || !batch.sleep(Duration::from_millis(10)) {
            break;
        }
        if let Some(r) = handle.get_feature(batch, 0x51, rem.min(Duration::from_millis(100)))
            && let Some(parsed) = parse_machenike_l7_status(&r[..21.min(r.len())], cable)
        {
            let (level, charging) = parsed?;
            return Some(UsbReading::named(
                "Machenike L7 Arctic / L7 Mix",
                Kind::Mouse,
                level,
                Some(charging),
            ));
        }
    }
    None
}

fn parse_machenike_l8_max_reply(reply: &[u8]) -> Option<u8> {
    if reply.len() != 64 || !reply.starts_with(&[0xA1, 0x02, 0x04, 0x01, 0x00, 0x38]) {
        return None;
    }
    let payload = &reply[6..];
    let mut offset = 0usize;
    let mut identified = false;
    let mut level: Option<u8> = None;

    while offset + 2 <= payload.len() {
        let marker = [payload[offset], payload[offset + 1]];
        offset += 2;
        match marker {
            [0x02, 0x11] => {
                if identified || payload.get(offset..offset + 4) != Some(&[0x43, 0x00, 0x9B, 0x36])
                {
                    return None;
                }
                identified = true;
                offset += 4;
            }
            [0x02, 0x13] => {
                let start = offset;
                while offset < payload.len() && (0x20..=0x7E).contains(&payload[offset]) {
                    offset += 1;
                }
                if start == offset {
                    return None;
                }
                if offset < payload.len() && payload[offset] == 0 {
                    offset += 1;
                }
            }
            [0x02, 0x25 | 0x26] => {
                let &val = payload.get(offset)?;
                if marker[1] == 0x25 {
                    if level.is_some() || val > 100 {
                        return None;
                    }
                    level = Some(val);
                }
                offset += 1;
            }
            _ => break,
        }
    }
    level.filter(|_| identified)
}

fn query_machenike_l8_max(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.product_lower() == "l8 max"
            && (c.usage_page, c.usage) == (0xFFA0, 0x0002)
            && matches!(c.interface, Some(0) | None)
            && (c.input_len, c.output_len) == (64, 64)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0xA0u8, 0x02];
    let level = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(300),
        parse_machenike_l8_max_reply,
    )?;
    Some(UsbReading::named("机械师 L8 Max", Kind::Mouse, level, None))
}

// ---------------------------------------------------------------------------
// 21. MonsGeek / ROYUAN / Valkyrie VK M5 PRO (0xF7 Status Feature Family)
// ---------------------------------------------------------------------------

fn make_royuan_f7_request(with_checksum: bool) -> [u8; 65] {
    let mut req = [0u8; 65];
    req[1] = 0xF7;
    if with_checksum {
        req[8] = 0xFFu8.wrapping_sub(0xF7);
    }
    req
}

fn parse_monsgeek_status(resp: &[u8]) -> Option<u8> {
    if resp.len() < 9 || !matches!(resp[7], 1 | 3) || resp[4] != 0 || resp[2] > 100 {
        return None;
    }
    Some(resp[2])
}

fn query_monsgeek(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let (default_name, use_chk) = match receiver.pid {
        0x5026 => ("MonsGeek FUN60 Pro", false),
        0x5006 => ("Attack Shark X820 Ultra", true),
        _ => return None,
    };
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x3151, receiver.pid)
            && (c.usage_page, c.usage) == (0xFFFF, 0x0002)
            && c.feature_len >= 65
    })?;
    let mut handle = col.open_read_write()?;
    let req = make_royuan_f7_request(use_chk);
    for _ in 0..3 {
        if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
            return None;
        }
        if !batch.sleep(Duration::from_millis(20)) {
            return None;
        }
        if let Some(resp) = handle.get_feature(batch, 0x00, Duration::from_millis(250))
            && let Some(level) = parse_monsgeek_status(&resp)
        {
            let name = if col.product.trim().is_empty() {
                default_name
            } else {
                col.product.trim()
            };
            return Some(UsbReading::named(name, Kind::Keyboard, level, None));
        }
    }
    None
}

fn parse_royuan_4011_status(reply: &[u8]) -> Option<(u8, bool)> {
    let frame = if reply.len() >= 65 && reply[0] == 0x00 {
        &reply[1..65]
    } else if reply.len() >= 64 {
        &reply[..64]
    } else {
        return None;
    };
    if !matches!(frame[6], 1 | 3) || !(1..=100).contains(&frame[1]) {
        return None;
    }
    Some((frame[1], frame[3] == 0))
}

fn query_royuan_4011(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let mut cols: Vec<&Collection> = receiver
        .collections
        .iter()
        .filter(|c| {
            (c.vid, c.pid) == (0x3151, 0x4011)
                && (c.usage_page, c.usage) == (0xFFFF, 0x0002)
                && c.feature_len >= 65
        })
        .collect();
    cols.sort_by_key(|c| u8::from(c.interface != Some(2)));

    let req = make_royuan_f7_request(true);
    for col in cols {
        let Some(mut handle) = col.open_read_write() else {
            continue;
        };
        for _ in 0..3 {
            if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
                break;
            }
            if !batch.sleep(Duration::from_millis(20)) {
                return None;
            }
            if let Some(resp) = handle.get_feature(batch, 0x00, Duration::from_millis(250))
                && let Some((level, online)) = parse_royuan_4011_status(&resp)
            {
                if online {
                    return Some(UsbReading::named(
                        "ROYUAN 2.4G keyboard",
                        Kind::Keyboard,
                        level,
                        None,
                    ));
                }
                return None;
            }
        }
    }
    None
}

fn parse_valkyrie_vk_m5_pro_reply(reply: &[u8]) -> Option<u8> {
    let payload = if reply.len() == 65 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    (payload.len() == 64
        && matches!(payload[6], 2 | 3)
        && payload[4] == 0
        && (1..=100).contains(&payload[2]))
    .then_some(payload[2])
}

fn query_valkyrie_vk_m5_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFFFF, 0x0002) && c.feature_len == 65
    })?;
    let mut handle = col.open_read_write()?;
    let req = make_royuan_f7_request(true);
    if !handle.set_feature(batch, &req, Duration::from_millis(300)) {
        return None;
    }
    let reply = handle.get_feature(batch, 0x00, Duration::from_millis(300))?;
    let level = parse_valkyrie_vk_m5_pro_reply(&reply)?;
    Some(UsbReading::named(
        "瓦尔基里 VK M5 PRO",
        Kind::Mouse,
        level,
        None,
    ))
}

// ---------------------------------------------------------------------------
// 22. Moondrop GM01 Pro (35D8:0133)
// ---------------------------------------------------------------------------

fn parse_moondrop_gm01_reply(report: &[u8]) -> Option<u8> {
    (report.len() >= 10
        && report.starts_with(&[0x4B, 0x80, 0x27])
        && (6..=(report.len() - 4)).contains(&usize::from(report[3]))
        && report[8] != 0
        && report[9] <= 100)
        .then_some(report[9])
}

fn query_moondrop_gm01(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        matches!((c.usage_page, c.usage), (0x000C, 0x0001) | (0xFF02, 0x0002))
            && (c.input_len, c.output_len) == (64, 64)
            && c.supports_pair(0x4B, 0x4B)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x4Bu8, 0x80, 0x27, 0x00];
    let level = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(400),
        parse_moondrop_gm01_reply,
    )?;
    Some(UsbReading::named(
        "MOONDROP GM01 Pro",
        Kind::Headphones,
        level,
        None,
    ))
}

// ---------------------------------------------------------------------------
// 23. NuPhy WH80 (19F5:8F01)
// ---------------------------------------------------------------------------

fn make_nuphy_wh80_request(command: u8, offset: u16, size: u8) -> [u8; 65] {
    let low = (offset & 0xFF) as u8;
    let high = (offset >> 8) as u8;
    let mut req = [0u8; 65];
    req[0] = 0x00;
    req[1] = 0x55;
    req[2] = command;
    req[4] = size.wrapping_add(low).wrapping_add(high);
    req[5] = size;
    req[6] = low;
    req[7] = high;
    req
}

fn parse_nuphy_wh80_value(reply: &[u8], command: u8, req: &[u8; 65]) -> Option<u8> {
    let r = if reply.len() == 65 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    (r.len() == 64 && matches!(r[0], 0xAA | 0x55) && r[1] == command && r != &req[1..])
        .then_some(r[8])
}

fn query_nuphy_wh80(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0x0001, 0x0000)
            && (c.input_len, c.output_len) == (65, 65)
            && c.supports_pair(0, 0)
    })?;
    let mut handle = col.open_read_write()?;

    let mut read_val = |cmd: u8, offset: u16, size: u8| -> Option<u8> {
        let req = make_nuphy_wh80_request(cmd, offset, size);
        interrupt_query(
            &mut handle,
            batch,
            &req,
            4,
            8,
            Duration::from_millis(300),
            |reply| parse_nuphy_wh80_value(reply, cmd, &req),
        )
    };

    let mode = read_val(0x04, 0, 16)?;
    if mode > 3 {
        return None;
    }
    let raw_val = read_val(0x05, u16::from(mode) * 64 + 32, 1)?;
    let level = raw_val & 0x7F;
    (level <= 100).then(|| UsbReading::named("NuPhy WH80", Kind::Keyboard, level, None))
}

// ---------------------------------------------------------------------------
// 24. PMO Wave 75 (36B0:3002)
// ---------------------------------------------------------------------------

fn make_wave75_request(cmd: u8) -> [u8; 33] {
    let mut req = [0u8; 33];
    req[1] = 0xAA;
    req[2] = cmd;
    req[5] = 0x18;
    req
}

fn parse_wave75_paired(reply: &[u8]) -> bool {
    let r = if reply.len() == 33 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    r.len() == 32
        && r.starts_with(&[0xAA, 0x10, 0x00, 0x00])
        && r[7..13] == [0x55, 0x00, 0xB0, 0x36, 0x09, 0x30]
}

fn parse_wave75_battery(reply: &[u8]) -> Option<u8> {
    let r = if reply.len() == 33 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    (r.len() == 32 && r.starts_with(&[0xAA, 0x30, 0x00, 0x00]) && r[7] == 0x55 && r[8] <= 100)
        .then_some(r[8])
}

fn query_wave75(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    if any_keyboard_key_pressed() {
        return None;
    }
    let col = unique_collection(receiver, |c| {
        c.interface == Some(1)
            && (c.usage_page, c.usage) == (0xFF60, 0x0061)
            && c.product_lower() == "wave75-2.4g"
            && (c.input_len, c.output_len) == (33, 33)
    })?;
    let mut handle = col.open_read_write()?;
    let start_req = make_wave75_request(0x10);
    if !drain_bounded(&mut handle, batch, 8)
        || !handle.write(batch, &start_req, Duration::from_millis(300))
    {
        return None;
    }

    let result = (|| -> Option<u8> {
        let deadline = Instant::now() + Duration::from_millis(450);
        let mut paired_ok = false;
        for _ in 0..8 {
            let rem = deadline.checked_duration_since(Instant::now())?;
            if rem.is_zero() {
                break;
            }
            let r = handle.read_hidapi(batch, 33, rem)?;
            if r.len() == 32 && r.starts_with(&[0xAA, 0x10, 0x00, 0x00]) {
                paired_ok = parse_wave75_paired(&r);
                break;
            }
        }
        if !paired_ok {
            return None;
        }
        let query_req = make_wave75_request(0x30);
        interrupt_query(
            &mut handle,
            batch,
            &query_req,
            8,
            8,
            Duration::from_millis(450),
            parse_wave75_battery,
        )
    })();

    let close_req = make_wave75_request(0x11);
    let _ = handle.write(batch, &close_req, Duration::from_millis(300));
    let level = result?;
    Some(UsbReading::named(
        "PMO Wave 75",
        Kind::Keyboard,
        level,
        None,
    ))
}

// ---------------------------------------------------------------------------
// 25. Royal Kludge MG6 Pro (2E3C:00A6 / 00E6 / 00A5 / 00E5)
// ---------------------------------------------------------------------------

fn parse_royal_kludge_mg6_reply(r: &[u8]) -> Option<(u8, bool)> {
    let b = strip_zero_report_id(r);
    if b.len() < 11
        || (b[0] & 0x1F) != 0x01
        || (b[1] & 0x0F) != 0x01
        || b[2] != 0x02
        || ((b[3] >> 4) & 1) == 0
    {
        return None;
    }
    let pct = u16::from_le_bytes([b[6], b[7]]);
    if pct > 100 {
        return None;
    }
    Some((pct as u8, b[10] != 0))
}

fn query_royal_kludge_mg6(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let cable = matches!(receiver.pid, 0x00A5 | 0x00E5);
    let expected_page = if cable { 0xFFF2 } else { 0xFF00 };
    let col = receiver.collections.iter().find(|c| {
        (c.vid, c.pid) == (0x2E3C, receiver.pid)
            && (c.usage_page, c.usage) == (expected_page, 0x0001)
            && (c.input_len, c.output_len) == (65, 65)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x00u8, 0x01, 0x01, 0x02, 0x01];
    for attempt in 0..3 {
        if attempt > 0 && !batch.sleep(Duration::from_millis(100)) {
            return None;
        }
        let _ = handle.flush_queue();
        if !handle.write(batch, &req, Duration::from_millis(300)) {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(600);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if rem.is_zero() {
                break;
            }
            let Some(r) = handle.read_hidapi(batch, 64, rem.min(Duration::from_millis(250))) else {
                continue;
            };
            if let Some((pct, plugged)) = parse_royal_kludge_mg6_reply(&r) {
                return Some(UsbReading::named(
                    "RK MG6 Pro",
                    Kind::Mouse,
                    pct,
                    Some(plugged || cable),
                ));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 26. Xiaomi Mouse 4 Pro (2717:50FC) & Xiaomi Gaming Mouse 2 (2717:5111)
// ---------------------------------------------------------------------------

fn parse_xiaomi_mouse_4_pro_reply(reply: &[u8]) -> Option<u8> {
    // Unnumbered 33-byte report has leading report ID 0x00 + payload byte 0 = 0x00.
    // Strip at most ONE leading 0x00 when len == 33 so payload[0] == 0x00 is preserved.
    let r = if reply.len() == 33 && reply[0] == 0x00 {
        &reply[1..]
    } else {
        reply
    };
    (r.len() == 32 && r.starts_with(&[0x00, 0x16, 0x02, 0x01]) && (1..=100).contains(&r[4]))
        .then_some(r[4])
}

fn query_xiaomi_mouse_4_pro(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        c.interface == Some(2)
            && (c.usage_page, c.usage) == (0xFF03, 0x0000)
            && (c.input_len, c.output_len) == (33, 33)
            && c.supports_pair(0, 0)
    })?;
    let mut handle = col.open_read_write()?;
    let req = [0x00u8, 0x00, 0x16];
    let level = interrupt_query(
        &mut handle,
        batch,
        &req,
        4,
        8,
        Duration::from_millis(300),
        parse_xiaomi_mouse_4_pro_reply,
    )?;
    Some(UsbReading::named(
        "小米鼠标 4 Pro",
        Kind::Mouse,
        level,
        None,
    ))
}

fn parse_xiaomi_gaming_mouse_2_reply(reply: &[u8]) -> Option<(u8, Option<bool>)> {
    if reply.len() != 64 || reply[0] != 0x05 {
        return None;
    }
    let level_index = if reply[1..4] == [0x01, 0x16, 0x03] {
        5
    } else if matches!(reply[2], 0 | 1 | 60) && reply[3] == 0x16 {
        6
    } else {
        return None;
    };
    let level = reply[level_index];
    if !(1..=100).contains(&level) {
        return None;
    }
    let charging = match reply[level_index - 1] {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    };
    Some((level, charging))
}

fn query_xiaomi_gaming_mouse_2(receiver: &UsbReceiver, batch: &Batch) -> Option<UsbReading> {
    let col = unique_collection(receiver, |c| {
        (c.usage_page, c.usage) == (0xFFEF, 0x0000)
            && c.feature_len == 64
            && c.supports_feature(0x05)
    })?;
    let mut handle = col.open_read_write()?;
    if !handle.set_feature(batch, &[0x05, 0x01, 0x16], Duration::from_millis(300)) {
        return None;
    }
    if !batch.sleep(Duration::from_millis(100)) {
        return None;
    }
    let reply = handle.get_feature(batch, 0x05, Duration::from_millis(300))?;
    let (level, charging) = parse_xiaomi_gaming_mouse_2_reply(&reply)?;
    Some(UsbReading::named(
        "小米电竞鼠标 2",
        Kind::Mouse,
        level,
        charging,
    ))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_padded(hex: &str, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        for tok in hex.split_whitespace() {
            out.push(u8::from_str_radix(tok, 16).expect("valid hex byte"));
        }
        out.resize(len, 0);
        out
    }

    #[test]
    fn supports_all_domestic_vendor_ids() {
        for vid in [
            0x045E, 0x04B4, 0x04F3, 0x054C, 0x05AC, 0x089D, 0x093A, 0x0C45, 0x1915, 0x19F5, 0x1A2C,
            0x1D57, 0x20BC, 0x248A, 0x249A, 0x25A7, 0x260D, 0x2717, 0x2D99, 0x2DC8, 0x2E3C, 0x3151,
            0x320F, 0x3537, 0x3554, 0x35BB, 0x35D8, 0x3654, 0x369B, 0x36B0, 0x36EB, 0x372E, 0x373E,
            0x374A, 0x37D7, 0x388D, 0x38A6, 0x7768,
        ] {
            assert!(supports_vid(vid), "missing VID {vid:04X}");
        }
        assert!(!supports_vid(0x0000));
    }

    #[test]
    fn flydigi_dinput_distinguishes_shared_receivers_and_ignores_motion() {
        let mut reply = hex_padded("04 00 00 50 01 00 00 00 00 30 68 03 00 00 00 EC", 32);
        for (id, name) in [
            (80, "飞智黑武士 3 Pro"),
            (88, "飞智黑武士 3 Pro"),
            (84, "飞智八爪鱼 4"),
            (104, "飞智八爪鱼 4"),
            (25, "飞智冰原狼"),
            (82, "飞智冰原狼 2"),
            (95, "飞智冰原狼 3"),
        ] {
            reply[3] = id;
            assert_eq!(
                parse_flydigi_v1(&reply),
                Some(
                    UsbReading::named(name, Kind::Gamepad, 60, Some(false)).with_approximate(true)
                )
            );
        }
        reply[11] = 6;
        let charging = parse_flydigi_v1(&reply).unwrap();
        assert_eq!((charging.battery, charging.charging), (None, Some(true)));
        for power in [0, 7, 0x37] {
            reply[11] = power;
            assert!(parse_flydigi_v1(&reply).is_none());
        }
        reply[11] = 4;
        assert!(parse_flydigi_v1(&reply[..31]).is_none());
        reply[1] = 0xFE;
        assert!(parse_flydigi_v1(&reply).is_none());
        reply[1] = 0;
        reply[3] = 28; // 普通黑武士 3 不能当作 Pro。
        assert!(parse_flydigi_v1(&reply).is_none());
    }

    #[test]
    fn flydigi_v2_reads_numbered_apex_and_both_direwolf_layouts() {
        let apex = hex_padded("04 5A A5 01 01 00 54 02 00 00 00 00 12", 32);
        let reading = parse_flydigi_v2(&apex).unwrap();
        assert_eq!(reading.name.as_deref(), Some("飞智八爪鱼 4"));
        assert_eq!((reading.battery, reading.charging), (Some(40), Some(true)));
        for frame in [
            "5A A5 01 01 00 84 01 00 00 00 00 04",
            "5A A5 01 10 92 00 11 22 33 44 04",
        ] {
            let reading = parse_flydigi_v2(&hex_padded(frame, 32)).unwrap();
            assert_eq!(reading.name.as_deref(), Some("飞智冰原狼 4"));
            assert_eq!((reading.battery, reading.charging), (Some(80), Some(false)));
        }
        assert!(parse_flydigi_v2(&hex_padded("5A A5 07 01 00 84 01 00 00 00 00 04", 32)).is_none());
    }

    #[test]
    fn flydigi_get_info_matches_windows_report_lengths() {
        let [gpa6, compact] = flydigi_info_requests(0x2502, 33, 33).unwrap();
        assert_eq!(compact, [0, 0x5A, 0xA5, 1, 2, 3]);
        assert_eq!(gpa6.len(), 33);
        assert_eq!(&gpa6[..5], &compact[..5]);
        assert_eq!(&gpa6[5..32], &[0; 27]);
        assert_eq!(gpa6[32], sum_u8(&gpa6[3..32]));
        for len in [0, 31, 32, 34, 65, 66] {
            assert!(flydigi_info_requests(0x2502, len, 33).is_none());
            assert!(flydigi_info_requests(0x2502, 33, len).is_none());
        }
        assert!(flydigi_info_requests(0x2501, 32, 32).is_none());
        assert_eq!(
            flydigi_info_requests(0x2401, 32, 65),
            Some([compact, &compact[..5]])
        );
    }

    #[test]
    fn apex6_checks_packet_and_decodes_ten_steps_over_usb_and_receiver() {
        // openflydigi 的 9.0.6.8 实机回包：接收器上报 100%，有线充电时为 70%。
        let mut frame = hex_padded(
            "5A A5 01 01 00 96 01 00 00 00 00 0A 45 01 00 90 68 05 09 01 09 00 00 01 42 00 00 10 63 9F 00 4E",
            32,
        );
        let wired = hex_padded(
            "5A A5 01 01 00 96 00 00 00 00 00 17 45 01 00 90 68 00 00 01 09 00 00 01 42 00 00 10 63 9F 00 4C",
            32,
        );
        let name = "飞智八爪鱼 6 系列手柄";
        assert_eq!(
            parse_flydigi_apex6(&frame),
            Some(UsbReading::named(name, Kind::Gamepad, 100, Some(false)).with_approximate(true))
        );
        assert_eq!(
            parse_flydigi_apex6(&wired),
            Some(flydigi_reading(name, Some(70), true))
        );
        assert!(parse_flydigi_apex6(&frame[..31]).is_none());
        frame[31] ^= 1;
        assert!(parse_flydigi_apex6(&frame).is_none());
        let decode = |index, value| {
            let mut data = frame.clone();
            data[index] = value;
            data[31] = sum_u8(&data[2..31]);
            parse_flydigi_apex6(&data)
        };
        for tier in 1..=10 {
            assert_eq!(decode(11, tier).unwrap().battery, Some(tier * 10));
            assert_eq!(
                decode(11, 0x10 | tier),
                Some(flydigi_reading(name, Some(tier * 10), true))
            );
        }
        for model in [0x95, 0x96, 0x98, 0x99] {
            assert!(decode(5, model).is_some());
        }
        assert_eq!(decode(11, 0x10), Some(flydigi_reading(name, None, true)));
        assert_eq!(
            decode(11, 0x20),
            Some(flydigi_reading(name, Some(100), false))
        );
        for (index, invalid) in [
            (2, 7),
            (3, 2),
            (4, 1),
            (5, 0),
            (5, 0x80),
            (6, 0xFF),
            (11, 0),
            (11, 11),
            (11, 0x2B),
            (11, 0x31),
        ] {
            assert!(decode(index, invalid).is_none());
        }
    }

    #[test]
    fn flydigi_missing_model_only_falls_back_on_the_matching_receiver() {
        let mut frame = hex_padded("5A A5 01 00 00 00 00 00 00 00 00 04", 32);
        for pid in [0x2401, 0x2414, 0x2601] {
            assert_eq!(
                parse_flydigi_unnumbered(pid, &frame).unwrap().battery,
                Some(80)
            );
        }
        for pid in [0x2501, 0x2502, 0x028E] {
            assert!(parse_flydigi_unnumbered(pid, &frame).is_none());
        }
        frame[11] = 0x20;
        let full = parse_flydigi_unnumbered(0x2401, &frame).unwrap();
        assert_eq!((full.battery, full.charging), (Some(100), Some(false)));
        for invalid in [0, 6, 0x2F, 0x30] {
            frame[11] = invalid;
            assert!(parse_flydigi_unnumbered(0x2401, &frame).is_none());
        }
        let charging = hex_padded("04 5A A5 01 01 00 80 02 00 00 00 00 1F", 32);
        assert_eq!(parse_flydigi_apex5_reply(&charging), Some((None, true)));
    }

    #[test]
    fn haute_4ds_and_inphic_in10_parse_captured_fixtures() {
        let mut haute = [0u8; 64];
        haute[0] = 0xF9;
        haute[12] = 70;
        haute[13] = 1;
        assert_eq!(parse_haute_4ds(&haute), Some((70, Some(true))));
        haute[13] = 2;
        assert_eq!(parse_haute_4ds(&haute), Some((100, Some(false))));
        haute[12] = 0xFF;
        assert_eq!(parse_haute_4ds(&haute), None);
        haute[0] = 0xF8;
        haute[12] = 70;
        assert_eq!(parse_haute_4ds(&haute), None);

        // Windows 11 captured 1D57:FA65 IN10 samples from inphic.rs
        assert_eq!(
            parse_in10(&[0x03, 0x93, 0x40, 0x01, 0x32]),
            Some((50, Some(false)))
        );
        assert_eq!(
            parse_in10(&[0x03, 0x93, 0x41, 0x02, 0x64]),
            Some((100, Some(true)))
        );
        assert_eq!(
            parse_in10(&[0x03, 0x98, 0x40, 0x03, 0x50]),
            Some((80, Some(true)))
        );
        assert_eq!(parse_in10(&[0x03, 0x95, 0x40, 0x00, 0x00]), Some((0, None)));
        assert_eq!(parse_in10(&[0x04, 0x93, 0x40, 0x01, 0x32]), None);
        assert_eq!(parse_in10(&[0x03, 0x80, 0x40, 0x01, 0x32]), None);
        assert_eq!(parse_in10(&[0x03, 0x93, 0x40, 0x01, 0x65]), None);

        // Inphic ODM / Attack Shark X11, X3 Max, R1, Delux M900 Pro, and IN9 NearLink
        assert_eq!(
            parse_inphic_odm_frame(&[0x03, 0x3F, 0x40, 0x01, 0x4A], &[0x3F]),
            Some((Some(74), false, false))
        );
        assert_eq!(
            parse_inphic_odm_frame(&[0x03, 0x10, 0x40, 0x03, 0x07], &[0x55, 0x10, 0x4E]),
            Some((Some(70), true, true))
        );
        assert_eq!(
            parse_inphic_odm_frame(&[0x03, 0x4E, 0x40, 0x02, 0x00], &[0x55, 0x10, 0x4E]),
            Some((None, true, false))
        );
        assert_eq!(
            parse_inphic_in9_nearlink(&hex_padded("06 FA 03 00 00 03 5A 00", 64)),
            Some(90)
        );
        assert_eq!(
            parse_inphic_in9_nearlink(&hex_padded("06 FA 03 00 00 03 00 00", 64)),
            None
        );
    }

    #[test]
    fn am_infinity_5007_direct_relay_offline_and_shared_ajazz_vectors() {
        let direct = hex_padded("00 00 00 64 01 00 01 02 00 00 01 24", 65);
        assert_eq!(parse_am_infinity_status(&direct), Some(100));
        assert!(!am_infinity_offline(&direct));

        let offline = hex_padded("00 00 00 58 00 01 00 02", 65);
        assert!(am_infinity_offline(&offline));

        let d6_req = make_am_infinity_feature(0xD6, 0);
        assert_eq!(d6_req[1], 0xD6);
        assert_eq!(d6_req[8], 0x29);

        let relay_batt = hex_padded("00 D6 00 01 64 00 00 00 29", 65);
        assert_eq!(parse_am_infinity_relay_battery(&relay_batt), Some(100));
        assert_eq!(
            parse_am_infinity_relay_battery(&hex_padded("00 D6 00 00 46", 65)),
            None
        );
        assert_eq!(
            parse_am_infinity_relay_battery(&hex_padded("00 D6 00 01 65", 65)),
            None
        );

        let aj159_apex = hex_padded("05 00 00 50", 65);
        assert_eq!(parse_shared_5007_status(&aj159_apex), Some(80));
        assert_eq!(parse_am_infinity_status(&aj159_apex), None);
    }

    #[test]
    fn akko_s9_crc16_and_frames_match_usbpcap_captures() {
        let link_req = make_akko_s9_request(0x10);
        assert_eq!(&link_req[62..64], &[0x4B, 0x43]);
        let batt_req = make_akko_s9_request(0x12);
        assert_eq!(&batt_req[62..64], &[0x71, 0x12]);

        let mut link_online = [0u8; 64];
        link_online[0..5].copy_from_slice(&[0x02, 0x10, 0x01, 0x00, 0x01]);
        let crc = akko_s9_crc16(&link_online[..62]);
        assert_eq!(crc, 0x71E1);
        link_online[62..64].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(parse_akko_s9_link(&link_online), Some(true));

        let mut batt_99 = [0u8; 64];
        batt_99[0..5].copy_from_slice(&[0x02, 0x12, 0x01, 0x00, 0x63]);
        let crc = akko_s9_crc16(&batt_99[..62]);
        batt_99[62..64].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(parse_akko_s9_battery(&batt_99), Some(99));
        batt_99[63] ^= 1;
        assert_eq!(parse_akko_s9_battery(&batt_99), None);
    }

    #[test]
    fn xiaomi_gaming_mouse_2_supports_both_firmware_layouts_and_mouse_4_pro() {
        // Layout B: 78% charging & echo rejection from test_feedback_receivers.py
        assert_eq!(
            parse_xiaomi_gaming_mouse_2_reply(&hex_padded("05 01 00 16 03 02 4E 1C", 64)),
            Some((78, Some(true)))
        );
        assert_eq!(
            parse_xiaomi_gaming_mouse_2_reply(&hex_padded("05 01 16", 64)),
            None
        );

        // Layout A: compact M002 firmware 46% uncharged & 47% charging
        assert_eq!(
            parse_xiaomi_gaming_mouse_2_reply(&hex_padded("05 01 16 03 01 2E 1C", 64)),
            Some((46, Some(false)))
        );
        assert_eq!(
            parse_xiaomi_gaming_mouse_2_reply(&hex_padded("05 01 16 03 02 2F 1C", 64)),
            Some((47, Some(true)))
        );
        for invalid in ["05 51 16 01 00", "05 01 16 00 00 2E", "05 01 16 03 01 FF"] {
            assert_eq!(
                parse_xiaomi_gaming_mouse_2_reply(&hex_padded(invalid, 64)),
                None
            );
        }

        // Xiaomi Mouse 4 Pro: preserves leading 0x00 payload byte after report ID 0 strip
        assert_eq!(
            parse_xiaomi_mouse_4_pro_reply(&hex_padded("00 16 02 01 55", 32)),
            Some(85)
        );
        assert_eq!(
            parse_xiaomi_mouse_4_pro_reply(&hex_padded("00 00 16 02 01 55", 33)),
            Some(85)
        );
        assert_eq!(
            parse_xiaomi_mouse_4_pro_reply(&hex_padded("00 16 02 01 00", 32)),
            None
        );
    }

    #[test]
    fn gs3104t_pro_replays_receiver_capture_and_rejects_unrelated_reports() {
        let request = make_huafenda_request(33, 48);
        assert_eq!(request, hex_padded("00 AA 10 18", 33));
        assert_eq!(parse_gs3104t_pro_reply(&request), None);
        let mut reply = hex_padded(
            "55 10 18 00 00 00 00 00 40 00 00 0C AC 05 4F 02 08 01 FF FF 06 00 01 00 02 4D 00",
            32,
        );
        assert_eq!(parse_gs3104t_pro_reply(&reply), Some((77, false)));
        assert_eq!(parse_gs3104t_pro_reply(&reply[..31]), None);
        for (index, value) in [(2, 19), (14, 0x50), (24, 0), (25, 0), (25, 101)] {
            let mut invalid = reply.clone();
            invalid[index] = value;
            assert_eq!(parse_gs3104t_pro_reply(&invalid), None);
        }
        reply[26] = 1;
        reply.insert(0, 0);
        assert_eq!(parse_gs3104t_pro_reply(&reply), Some((77, true)));
        reply[27] = 2;
        assert_eq!(parse_gs3104t_pro_reply(&reply), Some((77, false)));
    }

    #[test]
    fn regional_and_huafenda_keyboards_disambiguate_shared_sonix_ids() {
        // Wave75 (36B0:3002)
        let mut wave_start = hex_padded("AA 10 00 00", 32);
        wave_start[7..13].copy_from_slice(&[0x55, 0x00, 0xB0, 0x36, 0x09, 0x30]);
        assert!(parse_wave75_paired(&wave_start));
        wave_start[11] = 0x04;
        assert!(!parse_wave75_paired(&wave_start));

        let mut wave_batt = hex_padded("AA 30 00 00", 32);
        wave_batt[7..9].copy_from_slice(&[0x55, 93]);
        assert_eq!(parse_wave75_battery(&wave_batt), Some(93));

        // EWEADN X87 (0C45:FEFE)
        let mut x87 = hex_padded("55 10 18", 32);
        x87[12..16].copy_from_slice(&[0x45, 0x0C, 0x06, 0x80]);
        x87[24..27].copy_from_slice(&[2, 84, 0]);
        assert_eq!(parse_eweadn_x87_reply(&x87), Some((84, Some(false))));
        x87[24] = 1;
        assert_eq!(parse_eweadn_x87_reply(&x87), None);

        // EWEADN X87 V2 (0C45:FEF9) 33-byte & X87 V2 (1K) (0C45:FEFA) 65-byte
        let x87_v2_reply = hex_padded(
            "55 10 18 00 00 00 00 00 00 00 00 00 45 0C BB 80 00 00 00 00 00 00 00 00 02 4E 01",
            32,
        );
        let info = parse_huafenda_info(&x87_v2_reply, 33, 56).unwrap();
        assert_eq!(
            decode_eweadn_huafenda(info, "2.4g dongle", 0xFEF9),
            Some(UsbReading::named(
                "前行者 X87 V2",
                Kind::Keyboard,
                78,
                Some(true)
            ))
        );
        let mut asleep = x87_v2_reply.clone();
        asleep[25] = 0;
        asleep[26] = 0;
        let asleep_info = parse_huafenda_info(&asleep, 33, 56).unwrap();
        assert_eq!(
            decode_eweadn_huafenda(asleep_info, "2.4g dongle", 0xFEF9),
            Some(identity_only_reading("前行者 X87 V2", Kind::Keyboard))
        );

        let x87_1k_req = make_huafenda_request(65, 56);
        assert_eq!(&x87_1k_req[..8], &[0x00, 0xAA, 0x10, 0x38, 0, 0, 0, 1]);
        let x87_1k_reply = hex_padded(
            "00 55 10 38 00 00 00 00 00 00 00 00 00 45 0C FA FE 00 00 00 00 00 00 7E 00 02 5A 00",
            65,
        );
        let info_1k = parse_huafenda_info(&x87_1k_reply, 65, 56).unwrap();
        assert_eq!(
            decode_eweadn_huafenda(info_1k, "eweadn x87", 0xFEFA),
            Some(UsbReading::named(
                "前行者 X87 V2 (1K)",
                Kind::Keyboard,
                90,
                Some(false)
            ))
        );

        let decode_x98 = |data: &[u8]| decode_eweadn_huafenda(data, "2.4g dongle", 0xFEFA);
        assert_eq!(decode_x98(info_1k), None);
        let mut x98 = info_1k.to_vec();
        x98[4..8].copy_from_slice(&[0x45, 0x0C, 0xB2, 0x80]);
        x98[12..16].fill(0);
        x98[18] = 1;
        assert_eq!(
            decode_x98(&x98),
            Some(UsbReading::named(X98_1K, Kind::Keyboard, 90, Some(true)))
        );
        x98[17] = 0;
        assert_eq!(decode_x98(&x98), None);
        x98[17] = 75;
        x98[4..8].copy_from_slice(&[0x45, 0x0C, 0xFA, 0xFE]);
        for product in [27, 126] {
            x98[12..16].copy_from_slice(&[2, 0, product, 0]);
            assert_eq!(decode_x98(&x98), None);
        }

        // Zornher ZH980 (05AC:024F)
        let zh980_reply = hex_padded(
            "55 10 30 00 00 00 00 00 00 00 00 00 AC 05 4F 02 00 00 00 00 0A 00 02 00 02 54 01",
            64,
        );
        let zh_info = parse_huafenda_info(&zh980_reply, 65, 48).unwrap();
        assert_eq!(decode_zornher_zh980_info(zh_info), Some(()));

        // Aula F87 Pro V2D, AJAZZ AK980 V2 product filter, Sonix 20 01, Aula F108 Pro
        let mut f87_v2d = hex_padded("55 10 18 00", 32);
        f87_v2d[25] = 82;
        assert_eq!(parse_aula_f87_pro_v2d_reply(&f87_v2d), Some(82));
        f87_v2d[3] = 0x18;
        assert_eq!(parse_aula_f87_pro_v2d_reply(&f87_v2d), None);

        assert!(is_ajazz_ak980_product("AJAZZ AK980 V2 2.4G"));
        assert!(is_ajazz_ak980_product("黑爵 AK980"));
        assert!(!is_ajazz_ak980_product("2.4G Dongle"));

        let sonix_req = make_sonix_20_01_request();
        assert_eq!(sonix_req[1], 0x20);
        assert_eq!(sonix_req[2], 0x01);
        assert_eq!(sonix_req[32], 0x21);
        assert_eq!(
            parse_sonix_20_01_reply(&hex_padded("20 01 00 55", 32), false),
            Some(85)
        );
        let mut f108 = hex_padded("20 01 00 21", 32);
        f108[31] = 0x42;
        assert_eq!(parse_sonix_20_01_reply(&f108, true), Some(33));
        f108[31] ^= 1;
        assert_eq!(parse_sonix_20_01_reply(&f108, true), None);
    }

    #[test]
    fn gamesir_battery_replies_are_bound_to_their_protocol() {
        let parse = |pid, frame: &[u8]| parse_gamesir_reply(gamesir_model(pid)?, frame);
        let mut nova = hex_padded(
            "00 01 00 00 00 00 00 00 00 00 00 28 00 00 00 00 00 04 02 48",
            65,
        );
        let sample = parse(0x1098, &nova).unwrap();
        assert_eq!(sample.kind, Some(Kind::Gamepad));
        assert_eq!((sample.battery, sample.charging), (Some(72), Some(false)));
        assert!(parse(0x1098, &nova[..19]).is_none());
        assert!(parse(0x1098, &[]).is_none());
        nova[19] = 0xFF;
        let sample = parse(0x100F, &nova[1..]).unwrap();
        assert_eq!((sample.battery, sample.charging), (None, Some(true)));
        assert!(parse(0x10BD, &nova).is_none());
        nova[19] = 0x80 | 55;
        assert!(parse(0x1040, &nova).is_none());
        let sample = parse(0x10BE, &nova).unwrap();
        assert_eq!((sample.battery, sample.charging), (Some(55), Some(true)));
        nova[1] = 0xF4;
        assert!(parse(0x10BE, &nova).is_none());
        assert!(parse(0x1098, &hex_padded("01 01", 64)).is_none());

        let mut base = hex_padded("20 00 23", 64);
        base[21] = 90;
        base[22] = 1;
        assert_eq!(
            parse(0x10EF, &base),
            Some(UsbReading::named(
                "GameSir Cyclone 3",
                Kind::Gamepad,
                90,
                Some(true)
            ))
        );
        assert!(parse(0x10E9, &base[..34]).is_none());
        assert!(parse(0x10BE, &base).is_none());
        base[21] = 101;
        assert!(parse(0x10E9, &base).is_none());

        assert!(parse(0x103E, &hex_padded("06 0E 0A 01", 64)).is_none());
        let mut sapjoy = hex_padded("06 0E 0A 01 03 01 16 01 02 03 04 05 06 60 00", 64);
        assert_eq!(
            parse(0x103E, &sapjoy),
            Some(UsbReading::named(
                "盖世小鸡 超新星",
                Kind::Gamepad,
                96,
                Some(false)
            ))
        );
        sapjoy[13] = 101;
        assert!(parse(0x103E, &sapjoy).is_none());
        sapjoy[13] = 0xFF;
        for pid in [0x103E, 0x100E] {
            let sample = parse(pid, &sapjoy).unwrap();
            assert_eq!((sample.battery, sample.charging), (None, Some(true)));
        }
        sapjoy[4] = 2;
        assert_ne!(
            parse(0x103E, &sapjoy).unwrap().name.as_deref(),
            Some("盖世小鸡 超新星")
        );
        sapjoy[3] = 3;
        assert!(parse(0x103E, &sapjoy).is_none());
        sapjoy[3] = 1;
        for len in [13, 64, 255] {
            sapjoy[1] = len;
            assert!(parse(0x103E, &sapjoy).is_none());
        }

        let mut state = hex_padded("12", 64);
        assert!(parse(0x10C6, &state).is_none());
        state[35] = 1;
        state[36] = 96;
        assert_eq!(parse(0x10C8, &state).unwrap().charging, Some(true));
        state[35] = 0;
        state[30] = 0x1B;
        assert_eq!(
            parse(0x10C6, &state),
            Some(UsbReading::named(
                "GameSir G7 Pro 8K Aimlabs",
                Kind::Gamepad,
                96,
                Some(true)
            ))
        );
        assert_eq!(parse(0x1053, &state).unwrap().charging, Some(false));
        assert!(parse(0x109C, &state).is_none());
        assert!(parse(0xFFFF, &state).is_none());
        state[36] = 0xFF;
        assert!(parse(0x1033, &state).is_none());
    }

    #[test]
    fn feedback_headsets_mice_keyboards_and_gamepads_parse_real_vectors() {
        // Edifier Halo Space (35%)
        assert_eq!(
            parse_edifier_halo_space_reply(&hex_padded("2F BB EC D0 00 01 86 FE 5A A3 A1 A5", 64)),
            Some(35)
        );

        // Darkrim Shadow (90%, CRC-16/CCITT-FALSE 0x98B4)
        assert_eq!(
            parse_darkrim_shadow_reply(&hex_padded(
                "FE 00 11 00 03 00 00 03 00 01 01 5A 98 B4",
                64
            )),
            Some((90, false))
        );
        assert_eq!(
            parse_darkrim_shadow_reply(&hex_padded(
                "FE 00 11 00 03 00 00 03 00 01 01 5A 98 B5",
                64
            )),
            None
        );

        // HECATE G3M Pro, G4M Pro, G5 Max
        assert_eq!(
            parse_hecate_g3m_pro_reply(&hex_padded("04 20 00 1A 06 00 00 00 36", 64)),
            Some((54, false))
        );
        assert_eq!(
            parse_hecate_g4m_pro_reply(&hex_padded("04 00 00 1A 06 00 00 00 58", 64)),
            Some(88)
        );
        assert_eq!(
            parse_hecate_g4m_pro_reply(&hex_padded("04 00 00 1A 06 00 00 FF 58", 64)),
            None
        );
        assert_eq!(
            parse_hecate_g5_max_reply(&hex_padded("D0 35 BB 04 00 01 46 01", 16), 16),
            Some((70, Some(true)))
        );

        // Moondrop GM01 Pro (50%)
        assert_eq!(
            parse_moondrop_gm01_reply(&hex_padded("4B 80 27 06 00 00 00 00 01 32", 64)),
            Some(50)
        );

        // Machenike L8 Max TLV & L7 status
        assert_eq!(
            parse_machenike_l8_max_reply(&hex_padded(
                "A1 02 04 01 00 38 02 11 43 00 9B 36 02 13 41 42 43 00 02 25 64 02 26 01",
                64
            )),
            Some(100)
        );
        assert_eq!(
            parse_machenike_l7_status(
                &hex_padded("51 06 00 00 8A 24 4E FF 00 00 09 4B 01", 21),
                false
            ),
            Some(Some((75, true)))
        );

        // NuPhy WH80 requests & responses
        let wh80_mode_req = make_nuphy_wh80_request(0x04, 0, 16);
        assert_eq!(
            &wh80_mode_req[..9],
            &[0x00, 0x55, 0x04, 0x00, 0x10, 0x10, 0x00, 0x00, 0x00]
        );
        let wh80_batt_req = make_nuphy_wh80_request(0x05, 2 * 64 + 32, 1);
        assert_eq!(
            &wh80_batt_req[..9],
            &[0x00, 0x55, 0x05, 0x00, 0xA1, 0x01, 0xA0, 0x00, 0x00]
        );
        assert_eq!(
            parse_nuphy_wh80_value(
                &hex_padded("AA 05 00 00 00 00 00 00 B9", 64),
                0x05,
                &wh80_batt_req
            )
            .map(|v| v & 0x7F),
            Some(57)
        );

        // Dareu EM905, EK87 Pro, A950
        assert_eq!(
            parse_areson_em905_reply(&hex_padded(
                "09 04 00 00 00 02 09 00 00 00 00 00 00 00 00 00 3D",
                17
            )),
            Some((90, false))
        );
        assert_eq!(
            parse_dareu_ek87_pro_reply(&hex_padded("00 12 03 07 80 00 00 00 5F 64", 65)),
            Some((95, Some(false)))
        );
        assert_eq!(
            parse_dareu_ek87_pro_reply(&hex_padded("00 12 03 07 80 00 00 02 5F 64", 65)),
            Some((95, None))
        );
        assert_eq!(
            parse_dareu_a950_reply(&hex_padded(
                "09 04 00 00 00 02 5A 00 00 00 00 00 00 00 00 00 EC",
                17
            )),
            Some((90, false))
        );

        // EWEADN S9 Pro (1026 & 103D), X23 Pro passive, YDX, Zhanli
        assert_eq!(
            parse_eweadn_s9_pro_1026_reply(&hex_padded("03 50 00 00 00 01 C9", 16)),
            Some((73, true))
        );
        assert_eq!(
            parse_eweadn_s9_pro_1026_reply(&hex_padded("03 50 00 07 00 01 49", 64)),
            Some((73, false))
        );
        assert_eq!(
            parse_eweadn_s9_pro_103d_reply(&hex_padded("03 50 00 0B 02 01 49", 64)),
            Some((73, false))
        );
        assert_eq!(
            parse_eweadn_x23_passive(&hex_padded("04 00 00 00 38", 32), 4),
            Some(56)
        );
        assert_eq!(
            parse_eweadn_ydx_status(&hex_padded("04 01 00 00 40 01", 32)),
            Some(Some((64, Some(true))))
        );
        assert_eq!(
            parse_eweadn_zhanli_info(&hex_padded(
                "30 00 01 0B 4D 31 35 36 01 00 00 00 00 46 01",
                32
            )),
            Some((70, false, "M156".to_owned()))
        );

        // Aula SC800 Max, Incott 8K, IPI Qi Pro, Valkyrie VK M5 Pro, AJAZZ AK820 Max Plus & AJ179
        assert_eq!(
            decode_aula_hx_reply(&hex_padded("0C D0 02 00 01", 64), 12, 0xD0, 1).as_deref(),
            Some([1u8].as_slice())
        );
        assert_eq!(
            parse_incott_8k_reply(&hex_padded("09 DF", 8)),
            Some((95, true))
        );
        let mut ipi_online = hex_padded("08 03 00 00 00 00 01 00 02 03", 17);
        ipi_online[16] = compx_checksum(&ipi_online[..16]);
        assert_eq!(parse_ipi_qi_pro_online(&ipi_online), Some(true));
        let mut ipi_batt = hex_padded("08 04 00 00 00 00 53 01 0F B4", 17);
        ipi_batt[16] = compx_checksum(&ipi_batt[..16]);
        assert_eq!(parse_compx_power_reply(&ipi_batt), Some((83, Some(true))));

        assert_eq!(
            parse_valkyrie_vk_m5_pro_reply(&hex_padded("00 2C 64 00 00 00 03", 64)),
            Some(100)
        );
        assert_eq!(
            parse_valkyrie_vk_m5_pro_reply(&hex_padded("00 2C 64 00 01 00 03", 64)),
            None
        );
        assert_eq!(
            parse_ajazz_ak820_max_plus(&hex_padded("AA 55 CC 33 0E 4E 01 00", 8)),
            Some(78)
        );
        let mut aj179 = hex_padded("10 00 01 0B 4E 36 32 35 00 00 11 01 00 4B 01", 32);
        aj179[31] = sum_u8(&aj179[4..31]);
        assert_eq!(
            parse_ajazz_aj179_reply(&aj179),
            Some((75, AjazzFrameKind::Info, Some(false)))
        );

        // Flydigi Vader 5 Pro & APEX5, Beitong KP40D, 8BitDo
        let mut vader = hex_padded("5A A5 01 00 00", 32);
        vader[5] = 130;
        vader[6] = 2;
        vader[11] = 0x03;
        assert_eq!(
            parse_flydigi_v2(&vader),
            Some(
                UsbReading::named("飞智黑武士 5 Pro", Kind::Gamepad, 60, Some(false))
                    .with_approximate(true)
            )
        );
        assert_eq!(
            parse_flydigi_apex5_reply(&hex_padded("04 5A A5 01 01 00 80 02 00 00 00 00 04", 32)),
            Some((Some(80), false))
        );
        assert_eq!(
            parse_flydigi_apex5_reply(&hex_padded("04 5A A5 01 01 00 80 02 00 00 00 00 16", 32)),
            Some((None, true))
        );
        assert_eq!(
            parse_beitong_kp40d_reply(&hex_padded("02 15 50 00 51", 64)),
            Some((80, true))
        );
        assert_eq!(parse_eightbitdo_dinput_byte(0x94), Some((20, true)));
        let mut ult2 = hex_padded("02 04 04 00 21 01", 32);
        ult2[18] = 88;
        assert_eq!(parse_eightbitdo_ultimate2_answer(&ult2), Some(88));

        // Darmoshark, Royal Kludge MG6 Pro, Lofree Flow Lite84, Attack Shark R5 & R11 hold
        let darmo_q = make_darmoshark_query(true);
        assert_eq!(sum_u8(&darmo_q), 0xA1);
        assert_eq!(
            parse_darmoshark_reply(&hex_padded("41 00 81 01 00 00 15 19 00 00 00 3F", 64)),
            Some(63)
        );
        assert_eq!(
            parse_royal_kludge_mg6_reply(&hex_padded("01 01 02 10 D4 0F 52 00 00 00 01", 64)),
            Some((82, true))
        );
        let flow_req = make_lofree_flow_request(0x04);
        assert_eq!(sum_u8(&flow_req), 0x55);
        assert_eq!(
            parse_attackshark_r5_reply(&hex_padded("00 A1 00 02 02 00 83 01 47", 65)),
            Some((71, true))
        );

        let mut r11_state = AttackSharkR11State::default();
        let t0 = Instant::now();
        assert_eq!(apply_r11_precharge_hold(&mut r11_state, 90, false, t0), 90);
        assert_eq!(
            apply_r11_precharge_hold(&mut r11_state, 85, true, t0 + Duration::from_secs(5)),
            90
        );
        assert_eq!(
            apply_r11_precharge_hold(&mut r11_state, 88, false, t0 + Duration::from_secs(10)),
            88
        );
    }
}
