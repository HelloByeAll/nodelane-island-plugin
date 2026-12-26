//! Recognized 2.4G USB receiver lookup, shared VID:PID disambiguation, and device kind classification.

use super::catalog_data::CATALOG;
use crate::model::{Kind, Source};

pub(crate) const GANSS_GS3104T_PRO_RECEIVER: &str = "GANSS GS3104T Pro 2.4G 接收器";
pub(crate) const GANSS_ES101T_RECEIVER: &str = "GANSS ES101T 2.4G 接收器";
pub(crate) const SONIX_024F_RECEIVER: &str = "Sonix 2.4G 键盘接收器";
pub(crate) const NUT108_RECEIVER: &str = "维咖 NUT108 2.4G 接收器";
pub(crate) const HAUTE_4DS_NAME: &str = "DualSense（Haute 4DS）";
pub(super) const VGN_V98_PRO_V2: &str = "VGN V98 Pro V2";
pub(super) const X98_1K: &str = "前行者 X98 (1K)";

// 4001 在本库还用于狼蛛 SC630 Pro；只认独立型号，避免将 M80、M8LED 等当作凌豹 M8。
pub(super) fn m8_product(product: &str) -> bool {
    product
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|s| s.eq_ignore_ascii_case("M8"))
}

pub(super) fn is_monsgeek_5038(name: &str) -> bool {
    matches!(
        name,
        "monsgeek 2.4g wireless keyboard" | "monsgeek m2 v5 he"
    )
}

// 05AC:024F 也用于苹果有线键盘，发现和电量查询都必须核对完整无线产品名。
pub(super) fn is_gs3104t_pro_receiver(product_lower: &str) -> bool {
    matches!(
        product_lower
            .strip_prefix("ganss ")
            .unwrap_or(product_lower),
        "gs3104t-pro 2.4g" | "gs3104t pro 2.4g" | "gs3104tpro 2.4g"
    )
}

// 02D7 与凌豹 Hi87 Pro、106C 与 IPI 极光 65 Pro 共用，发现和读电量使用同一份产品串。
pub(super) fn x98_receiver_name(vid: u16, pid: u16, product_lower: &str) -> Option<&'static str> {
    match (vid, pid, product_lower) {
        (0x258A, 0x0233, "gaming kb") => Some(X98_1K),
        (0x258A, 0x02D7, "x98 wireless 8k dongle") | (0x372E, 0x106C, "x98") => {
            Some("前行者 X98 (8K)")
        }
        _ => None,
    }
}

// 5088 与多款键盘共用，5055 还可能是狼蛛接收器；两条链路都必须核对产品串。
pub(super) fn is_vgn_v98_pro_v2(pid: u16, product_lower: &str) -> bool {
    let model = match pid {
        0x5088 => product_lower
            .strip_suffix(" 2.4g dongle")
            .unwrap_or(product_lower),
        0x5055 => product_lower,
        _ => return false,
    };
    matches!(model, "vgn v98pro v2" | "vgn v98 pro v2")
}

// ATK HUB 将大师版直连和接收器映射到同一款 Ultimate；初代 N9 使用不同协议。
pub(super) fn atk_n9_v2_receiver(vid: u16, pid: u16) -> Option<(u16, &'static str)> {
    match (vid, pid) {
        (0x373B, 0x1261 | 0x1262) => Some((0x1262, lookup_static_name(vid, 0x1262)?)),
        (0x373B, 0x12D3 | 0x12D4) => Some((0x12D4, "ATK N9 V2 Pro")),
        (0x373B, 0x12D5 | 0x12D6) => Some((0x12D6, "ATK N9 V2 Ultra")),
        _ => None,
    }
}

// V HUB 北影方案：同型号直连与接收器共用显示名，只有接收器进入热插拔目录。
pub(super) fn vgn_beiying_receiver(vid: u16, pid: u16) -> Option<(u16, &'static str)> {
    let dongle = match (vid, pid) {
        (0x391D, 0x2003 | 0x2004 | 0x2A01) => 0x2A01,
        (0x391D, 0x2005 | 0x2006 | 0x2A02) => 0x2A02,
        (0x258A, 0x026A | 0x027B) => 0x027B,
        (0x258A, 0x024E | 0x024F) => 0x024F,
        (0x258A, 0x027E | 0x027F) => 0x027F,
        _ => return None,
    };
    Some((dongle, lookup_static_name(vid, dongle)?))
}

pub(super) fn vgn_beiying_product(name: &str, product_lower: &str, wired: bool) -> bool {
    // 固件会把 V98 Pro 连写成 V98Pro；直连口不能带接收器后缀。
    let model = if wired {
        product_lower
    } else {
        product_lower
            .strip_suffix(" 2.4g dongle")
            .unwrap_or(product_lower)
    };
    model
        .replace(' ', "")
        .eq_ignore_ascii_case(&name.replace(' ', ""))
}

pub(crate) fn lookup_static_name(vid: u16, pid: u16) -> Option<&'static str> {
    CATALOG
        .binary_search_by_key(&(vid, pid), |&(v, p, _)| (v, p))
        .ok()
        .map(|idx| CATALOG[idx].2)
}

pub(crate) fn lookup_static_name_by_instance(instance: &str) -> Option<&'static str> {
    let (_, vid, pid) = super::topology::parse_root_usb_instance(instance)?;
    if (vid, pid) == (0x054C, 0x0CE6)
        || (vid, pid) == (0x342D, 0xE554)
        || (vid, pid) == (0x05AC, 0x024F)
    {
        return Some("");
    }
    lookup_static_name(vid, pid)
}

pub(crate) fn shared_receiver_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "共用",
        "通用",
        "键鼠",
        "套装",
        "combo",
        "shared",
        "unifying",
        " bolt ",
        "bolt 接收器",
        " omni ",
        "omni 2.4g",
        "omni 接收器",
        "slipstream",
    ]
    .iter()
    .any(|part| lower.contains(part))
        || (lower.contains("keyboard") && lower.contains("mouse"))
        || (lower.contains("键盘") && lower.contains("鼠标"))
}

pub(crate) fn named_device_kind(name: &str) -> Option<Kind> {
    if shared_receiver_name(name) {
        return None;
    }
    let normalized = name.to_ascii_lowercase();
    let mut words = normalized.split_whitespace();
    if matches!(words.next(), Some("razer" | "雷蛇")) {
        match words.next() {
            Some(
                "viper" | "basilisk" | "deathadder" | "naga" | "orochi" | "cobra" | "mamba"
                | "lancehead" | "atheris" | "ouroboros" | "hyperpolling",
            ) => return Some(Kind::Mouse),
            Some("blackshark" | "barracuda" | "kraken" | "nari") => return Some(Kind::Headphones),
            Some("blackwidow" | "deathstalker" | "huntsman") => return Some(Kind::Keyboard),
            _ => {}
        }
    }
    if normalized.contains("毒蝰")
        || normalized.contains("蝰蛇")
        || normalized.contains("巴塞利斯")
        || normalized.contains("那伽梵蛇")
        || normalized.contains("八岐大蛇")
        || normalized.contains("pro click")
    {
        return Some(Kind::Mouse);
    }
    if normalized.contains("pro type") {
        return Some(Kind::Keyboard);
    }
    if normalized.contains("旋风黑鲨")
        || normalized.contains("梭鱼")
        || normalized.contains("北海巨妖")
    {
        return Some(Kind::Headphones);
    }
    match Kind::classify(Source::Usb, name, "") {
        Kind::Wireless | Kind::Bluetooth | Kind::Phone => None,
        kind => Some(kind),
    }
}

/// Resolve a root `USB\VID_XXXX&PID_XXXX\<serial>` physical receiver's display name and device kind.
/// Returns `None` for wired-only devices, unverified VID:PIDs, or shared wired/wireless IDs whose
/// USB product string / descriptor does not match the wireless variant.
pub(crate) fn identify_receiver(
    vid: u16,
    pid: u16,
    product_name: impl FnOnce() -> Option<String>,
    is_haute_4ds: impl FnOnce() -> bool,
    hid_usage_kind: impl FnOnce() -> Option<Kind>,
) -> Option<(String, Kind)> {
    // Exclude MCHOSE V9 dock-only node without radio.
    if (vid, pid) == (0x3837, 0x6008) {
        return None;
    }
    if (vid, pid) == (0x054C, 0x0CE6) {
        return is_haute_4ds().then(|| (HAUTE_4DS_NAME.to_owned(), Kind::Gamepad));
    }
    let mut cached_product: Option<Option<String>> = None;
    let mut product_fn = Some(product_name);
    let mut get_product = || -> Option<String> {
        if let Some(existing) = &cached_product {
            return existing.clone();
        }
        let val = product_fn.take().and_then(|f| f());
        cached_product = Some(val.clone());
        val
    };

    let name: &str = if (vid, pid) == (0x342D, 0xE554) {
        let prod = get_product()?;
        if !prod.trim().eq_ignore_ascii_case("NUT108 2.4G WIRELESS") {
            return None;
        }
        NUT108_RECEIVER
    } else if (vid, pid) == (0x05AC, 0x024F) {
        let prod = get_product()?;
        let prod = prod.trim();
        if is_gs3104t_pro_receiver(&prod.to_ascii_lowercase()) {
            GANSS_GS3104T_PRO_RECEIVER
        } else if prod == "F98Pro V3 Dongle" {
            "狼蛛 F98Pro V3 2.4G 键盘接收器"
        } else if prod.eq_ignore_ascii_case("ES101T 2.4G") {
            GANSS_ES101T_RECEIVER
        } else if prod.eq_ignore_ascii_case("2.4G Dongle") {
            SONIX_024F_RECEIVER
        } else if prod.eq_ignore_ascii_case("2.4G Wireless Receiver") {
            "2.4G 键盘接收器"
        } else {
            let name = super::providers::keyboards::sonix::receiver_name(pid, prod)?;
            return Some((name.to_owned(), Kind::Keyboard));
        }
    } else {
        let listed = lookup_static_name(vid, pid)?;
        let mut lower_prod = || {
            get_product()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        };
        match (vid, pid) {
            (0xB6A4, 0x4001) if m8_product(&lower_prod()) => "凌豹 M8 2.4G 鼠标接收器",
            (0x3151, 0x5026) if lower_prod() == "veekos 2.4g wireless keyboard" => {
                "Veekos Shine 60 2.4G 键盘接收器"
            }
            (0x3151, 0x5038) if is_monsgeek_5038(&lower_prod()) => "MonsGeek 2.4G 键盘接收器",
            (0x320F, 0x226F) if lower_prod() == "2.4g wireless receiver" => {
                "机械师 2.4G 鼠标接收器"
            }
            (0x0C45, 0xFEFC) => {
                let product = get_product().unwrap_or_default();
                let name = super::providers::keyboards::sonix::receiver_name(pid, product.trim())
                    .unwrap_or("2.4G 键盘接收器");
                return Some((name.to_owned(), Kind::Keyboard));
            }
            // 5055 的有线键盘只采电量，不触发狼蛛接收器的连接提醒。
            (0x320F, 0x5055)
                if super::providers::compx_atk::wired_320f_keyboard(&lower_prod()).is_some() =>
            {
                return None;
            }
            (0x320F, 0x5088) if is_vgn_v98_pro_v2(pid, &lower_prod()) => {
                return Some((VGN_V98_PRO_V2.to_owned(), Kind::Keyboard));
            }
            _ if vgn_beiying_receiver(vid, pid).is_some() => {
                let product = lower_prod();
                if !product.is_empty() && !vgn_beiying_product(listed, &product, false) {
                    return None;
                }
                listed
            }
            (0x0C45, 0xFEF9) if lower_prod() == "x87 v2" => "前行者 X87 V2 2.4G 接收器",
            (0x0C45, 0xFEFA) if lower_prod() == "eweadn x87" => "前行者 X87 V2 (1K) 2.4G 接收器",
            (0x04F3, 0x026F) => match lower_prod().as_str() {
                "mbf1000 pro" | "mofii mbf1000 pro" => "魔比风 MBF1000 Pro",
                "x23 pro" | "eweadn x23 pro" | "x23 pro receiver" => "前行者 X23 Pro 无线接收器",
                _ => "04F3:026F 2.4G 鼠标接收器",
            },
            (0x3554, 0xFB3E) => match lower_prod().as_str() {
                "vgn y2 pro+" => "VGN Y2 Pro+ 2.4G 接收器",
                "vgn dragonfly f2 pro max" | "vgn f2 pro max" => "VGN 蜻蜓 F2 Pro Max 2.4G 接收器",
                _ => "VGN 2.4G 鼠标接收器",
            },
            (0x3837, 0x1014) => match lower_prod().as_str() {
                "mchose k7 v2 ultra+" => "迈从 K7 V2 Ultra+ 2.4G 接收器",
                "mchose a7 v3 ultra+" => "迈从 A7 V3 Ultra+ 2.4G 接收器",
                _ => "迈从 2.4G 接收器",
            },
            (0x3837, 0x1015) => match lower_prod().trim_end_matches(" 2.4g") {
                "mchose k87 v3" => "迈从 K87 V3 2.4G 接收器",
                "mchose g87 v3" => "迈从 G87 V3 2.4G 接收器",
                "mchose g98 v3" => "迈从 G98 V3 2.4G 接收器",
                _ => "迈从 2.4G 键盘接收器",
            },
            (0x3837, 0x1018) => match lower_prod().as_str() {
                "mchose a7 v3 ultra+" => "迈从 A7 V3 Ultra+ 2.4G 接收器",
                "mchose a7 v3 pro" => "迈从 A7 V3 Pro 2.4G 接收器",
                "mchose k5 ultra" => "迈从 K5 Ultra 2.4G 接收器",
                "mchose k7 v2 ultra+" => "迈从 K7 V2 Ultra+ 2.4G 接收器",
                _ => listed,
            },
            (0x258A, 0x01BB) => match lower_prod().trim_end_matches(" 2.4g") {
                "rk r87 pro" => "RK R87 Pro 2.4G 接收器",
                "mchose g98 pro" => "迈从 G98 Pro 2.4G 接收器",
                _ => listed,
            },
            (0x258A, 0x02D7) if lower_prod() == "lb hi87 pro" => "凌豹 Hi87 Pro 2.4G 键盘接收器",
            (0x258A, 0x0233 | 0x02D7) | (0x372E, 0x106C) => {
                x98_receiver_name(vid, pid, &lower_prod()).unwrap_or(listed)
            }
            // FA70 的通用产品串也用于 RK98、EK810 等，不能仅凭 VID/PID 指定型号。
            (0x25A7, 0xFA70) => match lower_prod().trim_end_matches(" 2.4g") {
                "rk100" | "rk-100" | "rk 100" | "rk100-b" => "RK100 2.4G 键盘接收器",
                _ => listed,
            },
            (0x046D, 0xC53F) => match lower_prod().as_str() {
                "hw098sc-2" | "bow hw098sc-2" | "航世 hw098sc-2" => "航世 HW098SC-2 2.4G 接收器",
                _ => listed,
            },
            _ => listed,
        }
    };

    let kind = named_device_kind(name)
        .or_else(|| get_product().as_deref().and_then(named_device_kind))
        .or_else(|| {
            if shared_receiver_name(name) {
                None
            } else {
                hid_usage_kind()
            }
        })
        .unwrap_or(Kind::Wireless);

    Some((name.to_owned(), kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_strictly_sorted_and_nonempty() {
        assert!(CATALOG.len() >= 330);
        assert!(
            CATALOG
                .windows(2)
                .all(|pair| (pair[0].0, pair[0].1) < (pair[1].0, pair[1].1))
        );
    }

    #[test]
    fn flydigi_receivers_are_gamepads_even_with_a_keyboard_interface() {
        for pid in [0x2401, 0x2414, 0x2501, 0x2502, 0x2601] {
            let (name, kind) =
                identify_receiver(0x37D7, pid, || None, || false, || Some(Kind::Keyboard)).unwrap();
            assert_eq!(kind, Kind::Gamepad);
            if pid == 0x2502 {
                assert_eq!(name, "飞智八爪鱼 6 系列手柄");
            }
        }
    }

    #[test]
    fn gamesir_receiver_takes_priority_over_composite_keyboard_and_mouse() {
        let (_, kind) = identify_receiver(
            0x3537,
            0x103E,
            || Some("GameSir-Dongle".into()),
            || false,
            || Some(Kind::Keyboard),
        )
        .unwrap();
        assert_eq!(kind, Kind::Gamepad);
        // USB 直连和空闲底座不应触发 2.4G 接收器连接提示。
        for pid in [0x100E, 0x0575, 0x10C5] {
            assert!(lookup_static_name(0x3537, pid).is_none());
        }
    }

    #[test]
    fn atk_n9_v2_only_announces_the_dongle_and_distinguishes_editions() {
        let identify = |pid| identify_receiver(0x373B, pid, || None, || false, || None);
        let name = "ATK N9 V2 Ultimate";
        assert_eq!(identify(0x1262), Some((name.into(), Kind::Headphones)));
        assert_eq!(identify(0x1261), None);
        for pid in [0x1261, 0x1262] {
            assert_eq!(atk_n9_v2_receiver(0x373B, pid), Some((0x1262, name)));
        }
        assert_eq!(
            atk_n9_v2_receiver(0x373B, 0x12D6),
            Some((0x12D6, "ATK N9 V2 Ultra"))
        );
        assert_eq!(atk_n9_v2_receiver(0x373B, 0x1204), None);
        assert_eq!(atk_n9_v2_receiver(0x260D, 0x1261), None);
    }

    #[test]
    fn v98_pro_v2_distinguishes_shared_receiver_and_cable_ids() {
        let identify = |pid, product: &str| {
            identify_receiver(
                0x320F,
                pid,
                || Some(product.into()),
                || false,
                || Some(Kind::Mouse),
            )
        };
        assert_eq!(
            identify(0x5088, "VGN V98pro V2 2.4G Dongle"),
            Some(("VGN V98 Pro V2".into(), Kind::Keyboard))
        );
        assert!(identify(0x5055, "VGN V98pro V2").is_none());
        assert!(identify(0x5055, "VXE V87 RGB").is_none());
        assert!(identify(0x5055, "SC900PRO").unwrap().0.contains("狼蛛"));
        for product in ["VGN S99", "VGN V98 PRO", "VGN V98 Pro V3", "ATK V75X"] {
            assert_eq!(identify(0x5088, product).unwrap().0, "2.4G 键盘接收器");
        }
    }

    #[test]
    fn beiying_keyboards_only_announce_the_wireless_endpoint() {
        for (vid, pid, cables, name) in [
            (0x391D, 0x2A01, &[0x2003, 0x2004][..], "VGN N75 V2"),
            (0x391D, 0x2A02, &[0x2005, 0x2006], "VGN V108"),
            (0x258A, 0x027B, &[0x026A], "VGN V87 V2"),
            (0x258A, 0x024F, &[0x024E], "VGN V98 Pro V3"),
            (0x258A, 0x027F, &[0x027E], "VGN V98 Pro V3"),
        ] {
            let identify = |p| {
                identify_receiver(
                    vid,
                    p,
                    || Some(format!("{name} 2.4G Dongle")),
                    || false,
                    || Some(Kind::Mouse),
                )
            };
            assert_eq!(identify(pid), Some((name.into(), Kind::Keyboard)));
            assert_eq!(vgn_beiying_receiver(vid, pid), Some((pid, name)));
            for &cable in cables {
                assert_eq!(identify(cable), None);
                assert_eq!(vgn_beiying_receiver(vid, cable), Some((pid, name)));
            }
        }
        assert!(vgn_beiying_product("VGN V98 Pro V3", "vgn v98pro v3", true));
        assert!(!vgn_beiying_product(
            "VGN N75 V2",
            "vgn n75 v2 2.4g dongle",
            true
        ));
        assert!(!vgn_beiying_product(
            "VGN N75 V2",
            "vgn n75 pro 2.4g dongle",
            false
        ));
        // V87 Pro V2、V98 Pro V4 和 N75 Pro 使用不同协议。
        for (vid, pid) in [(0x391D, 0x2A06), (0x391D, 0x2A03), (0x320F, 0x5088)] {
            assert_eq!(vgn_beiying_receiver(vid, pid), None);
        }
    }

    #[test]
    fn rk100_and_x98_do_not_claim_other_keyboards_on_shared_receivers() {
        let identify = |vid, pid, product: &str| {
            let (name, kind) = identify_receiver(
                vid,
                pid,
                || Some(product.into()),
                || false,
                || Some(Kind::Mouse),
            )
            .unwrap();
            assert_eq!(kind, Kind::Keyboard);
            name
        };
        assert!(identify(0x258A, 0x004B, "RK100RGB Wireless").contains("RK100"));
        assert!(identify(0x25A7, 0xFA70, "RK-100").contains("RK100"));
        assert!(!identify(0x25A7, 0xFA70, "2.4G Wireless Receiver").contains("RK100"));
        for (vid, pid, product, other) in [
            (0x258A, 0x0233, "Gaming KB ", "Other KB"),
            (0x258A, 0x02D7, "X98 Wireless 8K Dongle", "LB Hi87 Pro"),
            (0x372E, 0x106C, "X98", "8K Wireless Receiver"),
        ] {
            assert!(identify(vid, pid, product).contains("前行者 X98"));
            assert!(!identify(vid, pid, other).contains("X98"));
        }
    }

    #[test]
    fn apple_and_shared_ids_disambiguate_wireless_from_wired() {
        assert!(
            identify_receiver(
                0x05AC,
                0x024F,
                || Some("Apple Keyboard".into()),
                || false,
                || None
            )
            .is_none()
        );
        let identify = |product: &str| {
            identify_receiver(
                0x05AC,
                0x024F,
                || Some(product.into()),
                || false,
                || Some(Kind::Mouse),
            )
        };
        for product in [
            " GS3104T-PRO 2.4g ",
            "GANSS GS3104T PRO 2.4G",
            "GS3104TPRO 2.4G",
        ] {
            assert_eq!(
                identify(product),
                Some((GANSS_GS3104T_PRO_RECEIVER.into(), Kind::Keyboard))
            );
        }
        assert_eq!(
            identify("F98Pro V3 Dongle"),
            Some(("狼蛛 F98Pro V3 2.4G 键盘接收器".into(), Kind::Keyboard))
        );
        assert_eq!(
            identify("GS3108T-PRO 2.4G"),
            Some(("GANSS GS3108T Pro".into(), Kind::Keyboard))
        );
        for product in [
            "GS3104T-PRO",
            "GS3104T 2.4G",
            "GS3108T-PRO",
            "F98Pro V3",
            "INFI75-1.1",
        ] {
            assert_eq!(identify(product), None);
        }

        assert!(
            identify_receiver(0x342D, 0xE554, || Some("NUT108".into()), || false, || None)
                .is_none()
        );
        assert_eq!(
            identify_receiver(
                0x342D,
                0xE554,
                || Some("NUT108 2.4G WIRELESS".into()),
                || false,
                || Some(Kind::Keyboard)
            )
            .unwrap()
            .0,
            NUT108_RECEIVER
        );

        let (bolt, bolt_kind) =
            identify_receiver(0x046D, 0xC548, || None, || false, || Some(Kind::Mouse)).unwrap();
        assert!(bolt.contains("Bolt"));
        assert_eq!(bolt_kind, Kind::Wireless);

        for pid in [
            0x009F, 0x00A8, 0x00B3, 0x00B4, 0x00B8, 0x00C1, 0x00C3, 0x00C5, 0x00D1, 0x00D4, 0x00DB,
            0x00DF, 0x00E0,
        ] {
            let (_, kind) = identify_receiver(0x1532, pid, || None, || false, || None)
                .unwrap_or_else(|| panic!("missing Razer PID {pid:04X}"));
            assert_eq!(kind, Kind::Mouse, "PID {pid:04X}");
        }
        let (_, pro_type_kind) =
            identify_receiver(0x1532, 0x027B, || None, || false, || None).unwrap();
        assert_eq!(pro_type_kind, Kind::Keyboard);
    }
}
