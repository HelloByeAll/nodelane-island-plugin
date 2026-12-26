//! 共享 1D57 接收器只监听状态集合，不向通信集合发送任何报告。

use super::{
    ActivityTracker, Batch, Collection, INPUT, Kind, UsbReading, UsbReceiver, passive::listen,
    percent, report_len, unique,
};

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Fa60 {
        wireless: bool,
        rev: u16,
        unnumbered: bool,
    },
    Fa65,
    In10,
    Kp8k,
    Hs8k,
    M800Cable,
}

const HS: &str = "2.4G 8K HS Receiver";

fn state(c: &Collection) -> bool {
    (c.usage_page, c.usage) == (0x0A, 0)
}

fn communication(c: &Collection) -> bool {
    (c.usage_page, c.usage) == (0xFF00, 1)
}

fn is_legacy(rev: u16) -> bool {
    rev & 0xFF == 0x16
}

fn fa65(r: &UsbReceiver) -> Option<(&Collection, Route)> {
    // HS 接收器也有 0016 固件，精确产品名优先于旧 IN10 的版本识别。
    let has_state = r
        .collections
        .iter()
        .any(|c| (c.vid, c.pid) == (r.vid, r.pid) && state(c));
    let status = if has_state {
        Some(unique(r, state)?)
    } else {
        None
    };
    if let Some(c) = status
        && c.product == HS
    {
        return Some((c, Route::Hs8k));
    }
    let ctrl = unique(r, communication)?;
    let rev = ctrl.version;
    if status.is_none() && ctrl.product == HS {
        if rev != 0x0018
            || ctrl.interface != Some(2)
            || (ctrl.input_len, ctrl.output_len, ctrl.feature_len) != (5, 0, 0)
            || ctrl.unique_input_id() != Some(3)
        {
            return None;
        }
        return Some((ctrl, Route::Hs8k));
    }
    let state_rev = match status {
        Some(c) => c.version,
        None => 0,
    };
    if !is_legacy(rev) && !is_legacy(state_rev) {
        return Some((ctrl, Route::Fa65));
    }
    // 任一集合声明旧协议，两边都须确认；不能退回从通信集合取数。
    let c = status?;
    if !is_legacy(rev) || !is_legacy(state_rev) || ctrl.path == c.path {
        return None;
    }
    let route = if c.supports_input(0) {
        match (state_rev, c.product.as_str()) {
            (0x0116, "Inphic KP 8K" | "Inphic 2.4G 8K Receiver") => Route::Kp8k,
            (0x0016, "Inphic IN10") => Route::In10,
            _ => return None,
        }
    } else {
        Route::In10
    };
    Some((c, route))
}

fn select(r: &UsbReceiver) -> Option<(&Collection, Route, usize)> {
    let (c, route) = match r.pid {
        0xFA65 => fa65(r)?,
        0xFA60 => {
            let c = unique(r, state)?;
            let wireless = c.product == "2.4G Wireless Device";
            let unnumbered = c.supports_input(0);
            let rev = if wireless && (unnumbered || c.interface == Some(2)) {
                c.version
            } else {
                0
            };
            (
                c,
                Route::Fa60 {
                    wireless,
                    rev,
                    unnumbered,
                },
            )
        }
        0xFA2A => {
            let c = unique(r, state)?;
            if c.interface != Some(2) || c.product != "USB Gaming Mouse" || c.version != 0x0104 {
                return None;
            }
            (c, Route::M800Cable)
        }
        _ => return None,
    };
    // 部分固件把未编号报告的首槽直接填成 03；只能在明确的 00/5 布局上接受。
    let length = if c.supports_input(0) {
        if route == Route::Fa65 || c.input_len != 5 || c.unique_input_id() != Some(0) {
            return None;
        }
        5
    } else if matches!(route, Route::M800Cable | Route::Kp8k) {
        return None;
    } else {
        report_len(c, INPUT, 3)?
    };
    (length >= 5).then_some((c, route, length))
}

fn decode(route: Route, raw: &[u8]) -> Option<(u8, u8)> {
    let &[3, model, event @ (0x40 | 0x41), status, level, ..] = raw else {
        return None;
    };
    let level = percent(level)?;
    let normal = (event, status) == (0x40, 1);
    // 02/03 在部分无线固件里代表合成满电或充电动画，不能把最后一字节当百分比。
    if status > 1 && route != Route::M800Cable {
        return None;
    }
    let valid = match route {
        Route::M800Cable => raw.len() == 5 && (model, event, status) == (0x2A, 0x40, 3),
        Route::Fa60 {
            unnumbered: true, ..
        } => raw.len() == 5 && normal && matches!(model, 0x2A | 0x8E | 0x95),
        Route::Fa60 { wireless, rev, .. } => match model {
            7 | 0x76..=0x79 | 0xE8 => true,
            0x8E => normal,
            0x42 => wireless && rev == 0x0112 && normal,
            // 同型号字节 10 还用于 R1 的十档电量，重叠的档值留给原实现。
            0x10 => wireless && normal && level > 10,
            0x91 => wireless && normal,
            _ => false,
        },
        Route::Fa65 => match model {
            0x73 | 0x74 => (event, status) == (0x41, 1),
            0x71 | 0x76..=0x79 | 0x90 => true,
            _ => false,
        },
        Route::In10 => model == 0x93 && event == 0x40,
        Route::Kp8k => {
            raw.len() == 5 && matches!(model, 0x71 | 0x73 | 0x74 | 0x76..=0x79 | 0x90 | 0x93 | 0x95)
        }
        Route::Hs8k => {
            const MODELS: &[u8] = &[
                0x10, 0x21, 0x29, 0x30, 0x32, 0x34, 0x37, 0x38, 0x39, 0x3A, 0x3D, 0x3F, 0x50, 0x56,
                0x91, 0x95,
            ];
            normal && MODELS.contains(&model)
        }
    };
    valid.then_some((model, level))
}

fn confirmed(route: Route, raw: &[u8], pending: &mut Option<u8>) -> Option<(u8, u8)> {
    let (model, level) = decode(route, raw)?;
    // KP/IN10R 重连的首帧可能虚报满电，只保留待确认的型号，不沿用上次电量。
    let guard = matches!(route, Route::Fa65 | Route::Kp8k)
        && matches!(model, 0x73 | 0x74)
        && raw[3] == 1
        && level == 100;
    let previous = pending.take();
    if guard {
        *pending = Some(model);
        if previous != Some(model) {
            return None;
        }
    }
    Some((model, level))
}

pub(super) fn query(
    r: &UsbReceiver,
    activity: &mut ActivityTracker,
    batch: &Batch,
) -> Option<UsbReading> {
    let (c, route, length) = select(r)?;
    let pending = activity.state_mut::<Option<u8>>(&format!("{}#mice_fa65", r.instance));
    let (model, level) = listen(c, length, batch, |raw| confirmed(route, raw, pending))?;
    match (route, model) {
        (Route::M800Cable, _) => Some(UsbReading::named(
            "Delux M800 mini",
            Kind::Mouse,
            level,
            Some(true),
        )),
        (
            Route::Fa60 {
                wireless: true,
                rev: 0x1108,
                ..
            },
            0x2A,
        ) => Some(UsbReading::named(
            "Delux M800 mini",
            Kind::Mouse,
            level,
            None,
        )),
        _ => Some(UsbReading::single(level, None).with_kind(Kind::Mouse)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_prefix_is_scoped_to_route_and_state() {
        let wireless = Route::Fa60 {
            wireless: true,
            rev: 0x0112,
            unnumbered: false,
        };
        let unnumbered = Route::Fa60 {
            wireless: true,
            rev: 0x1108,
            unnumbered: true,
        };
        for (route, model, event, state) in [
            (wireless, 0x42, 0x40, 1),
            (wireless, 0x8E, 0x40, 1),
            (wireless, 0x91, 0x40, 1),
            (unnumbered, 0x2A, 0x40, 1),
            (Route::M800Cable, 0x2A, 0x40, 3),
            (Route::Hs8k, 0x3A, 0x40, 1),
            (Route::Kp8k, 0x73, 0x41, 0),
            (Route::In10, 0x93, 0x40, 1),
            (Route::Fa65, 0x77, 0x41, 1),
            (Route::Fa65, 0x74, 0x41, 1),
        ] {
            assert_eq!(
                decode(route, &[3, model, event, state, 47]),
                Some((model, 47))
            );
            assert_eq!(decode(route, &[3, model, event, 2, 100]), None);
            assert_eq!(decode(route, &[3, model, event, state, 0]), None);
            assert_eq!(decode(route, &[3, model, event, state]), None);
        }
        assert!(decode(unnumbered, &[3, 0x2A, 0x40, 1, 79, 0]).is_none());
        assert!(decode(wireless, &[3, 0x10, 0x40, 1, 9]).is_none());
        assert!(decode(Route::Fa65, &[3, 0x74, 0x40, 1, 88]).is_none());
        assert!(decode(Route::Fa65, &[3, 0x8E, 0x40, 1, 66]).is_none());
        assert!(decode(Route::In10, &[3, 0x93, 0x41, 1, 71]).is_none());
    }

    #[test]
    fn reconnect_full_needs_two_frames_for_same_model() {
        let mut pending = None;
        let mut next = |id, pct| confirmed(Route::Fa65, &[3, id, 0x41, 1, pct], &mut pending);
        assert_eq!(next(0x73, 100), None);
        assert_eq!(next(0x74, 100), None);
        assert_eq!(next(0x74, 100), Some((0x74, 100)));
        assert_eq!(next(0x74, 53), Some((0x74, 53)));
        assert_eq!(next(0x74, 100), None);
        let mut pending = None;
        let full = [3, 0x73, 0x40, 1, 100];
        assert_eq!(confirmed(Route::Kp8k, &full, &mut pending), None);
        assert_eq!(
            confirmed(Route::Kp8k, &full, &mut pending),
            Some((0x73, 100))
        );
        assert_eq!(
            confirmed(Route::Kp8k, &[3, 0x74, 0x40, 0, 100], &mut pending),
            Some((0x74, 100))
        );
    }
}
