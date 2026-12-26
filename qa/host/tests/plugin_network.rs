//! 在宿主的独立 VM 中验证网络速度插件。实机数据只做断言，不打印快照和地址。
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code, reason = "只使用插件夹具和有界接收")]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    Stage,
    activity::{ActivityId, ActivitySnapshot, ChannelPolicy, HostCommand, Presentation},
    arbiter::Owner,
    geometry::Viewport,
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Primitive, Slot},
    stage::{Gesture, Input, StageEvent},
    view::{ContentTransition, Rect, SeriesKind, Size, SymbolId, TextStyle},
};
use island_script::{PluginEvent, PluginHost, SettingsUpdate, UnloadResult};
use std::{
    fs,
    net::IpAddr,
    time::{Duration, Instant},
};
use support::{Fixture, next};
use windows::{Win32::System::LibraryLoader::GetModuleHandleW, core::HSTRING};

// 近 24 小时与累计各有不同的历史基数，本次运行的增量只进入最后一小时。
const TRAFFIC: &str = r#"
    local sent, received = 0, 0
    local function traffic(tx, rx)
        sent, received = sent + tx, received + rx
        local hours = {}
        for i = 1, 24 do hours[i] = { sent = 0, received = 0 } end
        hours[1] = { sent = 2000, received = 6000 }
        hours[24] = { sent = sent, received = received }
        return { sent = 200000000 + sent, received = 600000000 + received,
                 day_sent = 2000 + sent, day_received = 6000 + received,
                 since = 1700000000, persistent = true, hours = hours }
    end
"#;

fn plugin(module: &str) -> Fixture {
    let f = Fixture::new();
    let root = f.dir.join("plugins/network");
    fs::create_dir_all(root.join("island")).unwrap();
    for file in [
        "init.lua",
        "adapters.lua",
        "picker.lua",
        "meter.lua",
        "usage.lua",
        "compare.lua",
    ] {
        fs::copy(format!("../../plugins/network/{file}"), root.join(file)).unwrap();
    }
    // 模拟选择的存取，避免测试读取或替换用户的网卡选择。
    fs::write(
        root.join("storage.lua"),
        "return { read = function() end, write = function() return true end }",
    )
    .unwrap();
    fs::write(
        root.join("choice.lua"),
        "return { load = function() return {} end, save = function() return true end }",
    )
    .unwrap();
    fs::write(root.join("island/network.lua"), [TRAFFIC, module].concat()).unwrap();
    f
}

fn native() -> Fixture {
    // 同一 luaopen_island_network 入口用别名加载，首次采样前替换计量，避免读写用户历史。
    let f = plugin(
        r#"
        local network = require "island_network"
        assert(type(network.traffic) == "function")
        network.traffic = traffic
        local sample, count = network.sample, 0
        network.sample = function()
            local row = sample()
            count = count + 1
            if count == 2 then
                assert(io.open(island.native("sampled"), "wb")):close()
            end
            return row
        end
        return network
    "#,
    );
    let dll = cdylib::build(&["network"], false).join("island_network.dll");
    fs::copy(dll, f.dir.join("plugins/network/island_network.dll")).unwrap();
    f
}

fn snapshot(host: &PluginHost) -> ActivitySnapshot {
    let HostCommand::Upsert(s) = next(host) else {
        panic!("未收到网络速度快照");
    };
    assert_eq!(s.id, ActivityId::new("network", "speed"));
    *s
}

fn expanded(s: &ActivitySnapshot) -> Layout {
    layout::expanded(&s.views, s.views.expanded.size, 1280., &Monospace)
}

fn primitive<'a>(view: &'a Layout, key: &str) -> &'a Primitive {
    let id = NodeId::Stable(Identity::Key(key.into()));
    view.primitives
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("缺少 {key}"))
}

fn reading<'a>(view: &'a Layout, key: &str, page: Option<u8>) -> &'a str {
    let p = primitive(view, key);
    assert_eq!(p.page, page, "{key}");
    let Paint::Text(t) = &p.paint else {
        panic!("{key} 应为文本");
    };
    assert_eq!(t.text.transition, Some(ContentTransition::Instant), "{key}");
    &t.text.content
}

fn has(view: &Layout, value: &str) -> bool {
    view.primitives
        .iter()
        .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == value))
}

fn addresses(view: &Layout) -> usize {
    view.primitives
        .iter()
        .filter(|p| {
            let Paint::Text(t) = &p.paint else {
                return false;
            };
            t.text
                .content
                .parse::<IpAddr>()
                .is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
        })
        .count()
}

fn present(host: &PluginHost, mode: Presentation) {
    assert!(host.send(
        "network",
        PluginEvent::Presentation("speed".into(), Some(mode))
    ));
}

fn refresh(host: &PluginHost, view: &Layout) {
    let button = view
        .buttons()
        .find(|p| p.id == NodeId::Stable(Identity::Key("refresh".into())))
        .unwrap();
    assert_eq!(button.page, Some(3));
    assert_eq!(button.rect.width, button.rect.height);
    assert!(button.rect.width <= 38.);
    assert!(
        matches!(&button.paint, Paint::Button(b) if b.accessible_name.as_deref() == Some("刷新外网信息"))
    );
    assert!(view.primitives.iter().any(|p| {
        p.parent_button.as_ref() == Some(&button.id)
            && matches!(&p.paint, Paint::Symbol(s) if Some(s.id) == SymbolId::parse("Refresh"))
    }));
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner: Owner::Activity(ActivityId::new("network", "speed")),
        node: button.id.clone(),
        path: button.path.clone(),
        toggle: None,
    }));
}

#[test]
fn resident_plugin_samples_windows_previews_and_releases_the_dll() {
    let f = native();
    let path = HSTRING::from(f.dir.join("plugins/network/island_network.dll").as_path());
    // SAFETY: 只查询模块，不增加加载计数。
    let loaded = || unsafe { GetModuleHandleW(&path) }.is_ok();
    let mut host = f.start();
    let spec = &host.plugins()[0];
    assert_eq!(spec.name, "网络速度");
    assert_eq!(
        spec.policy.channels["speed"],
        ChannelPolicy::DEFAULT_ACTIVITY
    );
    assert_eq!(spec.settings["style"].as_str(), Some("stacked"));
    assert_eq!(spec.settings["unit"].as_str(), Some("auto"));
    assert_eq!(spec.settings.len(), 2);
    assert!(snapshot(&host).views.expanded.bottom.is_none());
    assert!(loaded());
    preview::check(&host, "network", "speed", "近 24 小时");
    // 不可见时仍用真实定时器计量，但不重复建树和发布。
    let start = Instant::now();
    while !f.dir.join("plugins/network/sampled").exists() {
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(host.recv_timeout(Duration::from_millis(100)).is_none());
    }
    assert_eq!(host.unload("network"), UnloadResult::Exited);
    assert!(!loaded());
}

#[test]
#[ignore = "手动验证 Cloudflare HTTPS、原生事件及刷新时卸载；不输出地址"]
fn live_lookup_and_unload_during_refresh() {
    let f = native();
    let mut host = f.start();
    assert!(!has(&expanded(&snapshot(&host)), "未连接网络"));
    present(&host, Presentation::Expanded);
    let start = Instant::now();
    loop {
        let view = expanded(&snapshot(&host));
        assert!(start.elapsed() < Duration::from_secs(6) && !has(&view, "查询失败"));
        if addresses(&view) == 2 {
            refresh(&host, &view);
            break;
        }
    }
    assert!(has(&expanded(&snapshot(&host)), "查询中…"));
    assert_eq!(host.unload("network"), UnloadResult::Exited);
}

// 只替换读数和联网边界。用事件触发原定时器回调，模拟延迟采样和乱序回执。
fn simulated() -> Fixture {
    plugin(
        r#"
        local value = "0 A 192.0.2.8 4000000 9000000"
        local active
        local function record(name, line)
            local file = assert(io.open(island.native(name), "ab"))
            assert(file:write(line, "\n"))
            assert(file:close())
        end
        island.every = function(ms, sample)
            assert(ms == 1000)
            return island.on("sample", function(data) value = data; sample() end)
        end
        return {
            sample = function()
                if value == "offline" then return nil end
                local at, id, ip, tx, rx = value:match("^(%d+) (%S+) (%S+) (%d+) (%d+)$")
                return { at = tonumber(at), id = id, name = "网卡 " .. id, ip = ip,
                         sent = tonumber(tx), received = tonumber(rx), link = id == "A" and 1000000000 or nil }
            end,
            traffic = function(tx, rx, flush)
                assert(flush == nil or type(flush) == "boolean")
                record("traffic", tx .. " " .. rx .. (flush and " flush" or ""))
                return traffic(tx, rx)
            end,
            lookup = function(event)
                assert((event == nil) == (active ~= nil))
                active = event
                record("events", event or "cancel")
                return true
            end,
        }
    "#,
    )
}

fn send(host: &PluginHost, name: &str, message: &str) {
    assert!(host.send(
        "network",
        PluginEvent::Custom {
            name: name.into(),
            payload: Some(message.as_bytes().to_vec()),
        }
    ));
}

fn set_setting(host: &mut PluginHost, key: &str, value: &str) {
    let mut settings = host.plugins()[0].settings.clone();
    settings[key] = value.into();
    // SAFETY: 热应用时仍只加载本仓库插件和测试夹具。
    assert_eq!(
        unsafe { host.update_settings("network", settings, None) }.unwrap(),
        SettingsUpdate::Applied
    );
}

// 用半角字宽区分短读数和长读数，整格的 Monospace 会把两者都撑满。
struct HalfWidth;
impl layout::TextMeasurer for HalfWidth {
    fn measure(&self, text: &str, style: TextStyle, width: f32, lines: u8) -> Size {
        let mut size = Monospace.measure(text, style, width * 2., lines);
        size.width *= 0.5;
        size
    }
}

#[test]
fn stacked_rates_stay_aligned_and_narrow_across_units_and_outages() {
    let f = simulated();
    let mut host = f.start();
    let idle = snapshot(&host);
    present(&host, Presentation::Compact);
    // 首帧发布时可能尚未注册设置监听；收到采样回执后再热切换。
    send(&host, "sample", "1 A 192.0.2.8 4000001 999009000000");
    let active = snapshot(&host);
    set_setting(&mut host, "style", "inline");
    let inline = snapshot(&host);
    assert_eq!(active.views.expanded, inline.views.expanded);
    assert_eq!(active.views.minimal, inline.views.minimal);
    set_setting(&mut host, "style", "stacked");
    assert_eq!(
        snapshot(&host).views.compact_leading,
        active.views.compact_leading
    );
    send(&host, "sample", "offline");
    let offline = snapshot(&host);
    assert!(!f.dir.join("plugins/network/events").exists());

    let segment = CompactKind::Segment {
        first: true,
        last: false,
    };
    for (kind, pad) in [(CompactKind::Single, 12.), (segment, 8.)] {
        let compact =
            |s: &ActivitySnapshot| layout::compact(&s.views, 240., kind, None, &HalfWidth);
        let view = compact(&active);
        let horizontal = compact(&inline);
        assert!(view.size.width < horizontal.size.width);
        let digits_end = primitive(&view, "Upload:rate").rect.right();
        for v in [&view, &compact(&idle), &compact(&offline)] {
            assert_eq!(v.size.width, 60.5 + pad * 2.);
            for icon in ["Upload", "Download"] {
                let arrow = primitive(v, icon).rect;
                let rate = primitive(v, &format!("{icon}:rate")).rect;
                let unit = primitive(v, &format!("{icon}:unit")).rect;
                assert_eq!(arrow.x, pad);
                assert_eq!(rate.right(), digits_end);
                assert_eq!(v.size.width - unit.right(), pad);
                assert_eq!(arrow.center().1, rate.center().1);
                assert!(rate.x - arrow.right() >= 2. && unit.x - rate.right() >= 2.);
            }
        }
        assert_eq!(
            primitive(&horizontal, "Upload").rect.x,
            horizontal.size.width - primitive(&horizontal, "Download:unit").rect.right()
        );
        assert_eq!(
            primitive(&horizontal, "Download").path.slot,
            Slot::CompactTrailing
        );
        assert_eq!(reading(&view, "Upload:rate", None), "1");
        assert_eq!(reading(&view, "Upload:unit", None), "B/s");
        assert_eq!(reading(&view, "Download:rate", None), "999");
        assert_eq!(reading(&view, "Download:unit", None), "GB/s");
        let up = primitive(&view, "Upload:rate").rect;
        let down = primitive(&view, "Download:rate").rect;
        assert!(up.width < down.width && up.bottom() <= down.y);
    }
}

#[test]
fn fixed_units_keep_precision_scope_and_constant_widths_across_scales() {
    let f = simulated();
    let mut host = f.start();
    snapshot(&host);
    present(&host, Presentation::Expanded);
    snapshot(&host);

    let segment = CompactKind::Segment {
        first: true,
        last: false,
    };
    let assert_invariant = |frames: &[ActivitySnapshot], inner_width: f32, inline: bool| {
        for (kind, pad) in [(CompactKind::Single, 12.), (segment, 8.)] {
            let layouts: Vec<_> = frames
                .iter()
                .map(|s| layout::compact(&s.views, 320., kind, None, &HalfWidth))
                .collect();
            let base = &layouts[0];
            if !inline {
                assert_eq!(base.size.width, inner_width + pad * 2.);
            }
            for v in &layouts {
                assert_eq!(v.size, base.size);
                for icon in ["Upload", "Download"] {
                    assert_eq!(primitive(v, icon).rect, primitive(base, icon).rect);
                    assert_eq!(
                        primitive(v, &format!("{icon}:rate")).rect.right(),
                        primitive(base, &format!("{icon}:rate")).rect.right()
                    );
                    assert_eq!(
                        primitive(v, &format!("{icon}:unit")).rect,
                        primitive(base, &format!("{icon}:unit")).rect
                    );
                }
            }
        }
        let expanded_layouts: Vec<_> = frames
            .iter()
            .map(|s| layout::expanded(&s.views, s.views.expanded.size, 1280., &HalfWidth))
            .collect();
        let base = &expanded_layouts[0];
        for v in &expanded_layouts {
            assert_eq!(v.size, base.size);
            for icon in ["Upload", "Download"] {
                assert_eq!(primitive(v, icon).rect, primitive(base, icon).rect);
                assert_eq!(
                    primitive(v, &format!("{icon}:rate")).rect.right(),
                    primitive(base, &format!("{icon}:rate")).rect.right()
                );
                assert_eq!(
                    primitive(v, &format!("{icon}:unit")).rect,
                    primitive(base, &format!("{icon}:unit")).rect
                );
            }
        }
    };

    // 固定 MB/s：<10 保留两位小数，10..99.9 一位小数，>=100 取整，直到千兆级仍固定宽度。
    set_setting(&mut host, "unit", "MB/s");
    let mb_idle = snapshot(&host);
    preview::check(&host, "network", "speed", "8.40");
    send(&host, "sample", "1 A 192.0.2.8 4050000 18990000");
    let mb_small = snapshot(&host);
    send(&host, "sample", "2 A 192.0.2.8 16540000 2518990000");
    let mb_large = snapshot(&host);
    send(&host, "sample", "offline");
    let mb_offline = snapshot(&host);

    let mb_frames = [mb_idle, mb_small, mb_large, mb_offline];
    assert_invariant(&mb_frames, 67., false);
    let small_exp = expanded(&mb_frames[1]);
    assert_eq!(reading(&small_exp, "Upload:rate", None), "0.05");
    assert_eq!(reading(&small_exp, "Upload:unit", None), "MB/s");
    assert_eq!(reading(&small_exp, "Download:rate", None), "9.99");
    assert_eq!(reading(&small_exp, "Download:unit", None), "MB/s");
    let large_exp = expanded(&mb_frames[2]);
    assert_eq!(reading(&large_exp, "Upload:rate", None), "12.5");
    assert_eq!(reading(&large_exp, "Download:rate", None), "2500");
    assert_eq!(reading(&large_exp, "Upload:peak", Some(2)), "12.5 MB/s");
    assert_eq!(reading(&large_exp, "Download:peak", Some(2)), "2500 MB/s");
    assert_eq!(reading(&large_exp, "Upload:mean", Some(3)), "6.27 MB/s");
    assert_eq!(reading(&large_exp, "Download:mean", Some(3)), "1255 MB/s");
    // 总流量与网卡链路速率仍按自动档位换算。
    assert_eq!(reading(&large_exp, "day", Some(0)), "2.5 GB");
    assert_eq!(reading(&large_exp, "total", Some(0)), "3.3 GB");
    assert!(has(&large_exp, "链路 1.0 Gbps"));

    set_setting(&mut host, "style", "inline");
    let mb_inline_offline = snapshot(&host);
    send(&host, "sample", "3 A 192.0.2.8 0 0");
    let mb_inline_zero = snapshot(&host);
    send(&host, "sample", "4 A 192.0.2.8 50000 2500000000");
    let mb_inline_peak = snapshot(&host);
    assert_invariant(
        &[mb_inline_offline, mb_inline_zero, mb_inline_peak],
        0.,
        true,
    );

    // 固定 KB/s：覆盖百字节到千兆满速（6 位整数），上下与左右排列均不升档、不变宽。
    set_setting(&mut host, "style", "stacked");
    snapshot(&host);
    set_setting(&mut host, "unit", "KB/s");
    let kb_prev = snapshot(&host);
    preview::check(&host, "network", "speed", "8400");
    send(&host, "sample", "5 A 192.0.2.8 50050 2500042600");
    let kb_small = snapshot(&host);
    send(&host, "sample", "6 A 192.0.2.8 125050050 3500041600");
    let kb_gigabit = snapshot(&host);
    send(&host, "sample", "offline");
    let kb_offline = snapshot(&host);

    let kb_frames = [kb_prev, kb_small, kb_gigabit, kb_offline];
    assert_invariant(&kb_frames, 78., false);
    let kb_small_exp = expanded(&kb_frames[1]);
    assert_eq!(reading(&kb_small_exp, "Upload:rate", None), "0.05");
    assert_eq!(reading(&kb_small_exp, "Upload:unit", None), "KB/s");
    assert_eq!(reading(&kb_small_exp, "Download:rate", None), "42.6");
    assert_eq!(reading(&kb_small_exp, "Download:unit", None), "KB/s");
    let kb_gig_exp = expanded(&kb_frames[2]);
    assert_eq!(reading(&kb_gig_exp, "Upload:rate", None), "125000");
    assert_eq!(reading(&kb_gig_exp, "Download:rate", None), "999999");
    assert_eq!(reading(&kb_gig_exp, "Download:unit", None), "KB/s");
    assert_eq!(
        reading(&kb_gig_exp, "Download:peak", Some(2)),
        "2500000 KB/s"
    );
    assert_eq!(reading(&kb_gig_exp, "Upload:mean", Some(3)), "41683 KB/s");

    set_setting(&mut host, "style", "inline");
    let kb_inline_offline = snapshot(&host);
    send(&host, "sample", "7 A 192.0.2.8 0 0");
    let kb_inline_zero = snapshot(&host);
    send(&host, "sample", "8 A 192.0.2.8 50 999999000");
    let kb_inline_max = snapshot(&host);
    assert_invariant(
        &[kb_inline_offline, kb_inline_zero, kb_inline_max],
        0.,
        true,
    );
}

fn check(s: &ActivitySnapshot, rates: [&str; 2], totals: [&str; 2]) -> Layout {
    let compact = layout::compact(&s.views, 1280., CompactKind::Single, None, &Monospace);
    let large = expanded(s);
    assert_eq!(compact.primitives.len(), 6);
    for (icon, value) in [("Upload", rates[0]), ("Download", rates[1])] {
        let symbol = primitive(&compact, icon);
        assert_eq!(symbol.path.slot, Slot::CompactLeading);
        assert!(matches!(&symbol.paint, Paint::Symbol(s) if Some(s.id) == SymbolId::parse(icon)));
        let (number, unit) = value.split_once(' ').unwrap();
        for (field, expected) in [("rate", number), ("unit", unit)] {
            let key = format!("{icon}:{field}");
            assert_eq!(primitive(&compact, &key).path.slot, Slot::CompactLeading);
            assert_eq!(primitive(&large, &key).path.slot, Slot::Trailing);
            assert_eq!(reading(&compact, &key, None), expected);
            assert_eq!(reading(&large, &key, None), expected);
        }
    }
    assert_eq!(large.size, Size::new(480., 260.));
    assert!(
        !layout::compact(
            &s.views,
            1280.,
            CompactKind::Single,
            Some(&large),
            &Monospace
        )
        .has_elements()
    );
    assert!(matches!(
        primitive(&large, "pages").paint,
        Paint::PageIndicator { count: 4, .. }
    ));
    assert_eq!(
        ["day", "total"].map(|key| reading(&large, key, Some(0))),
        totals
    );
    let mut charts = 0;
    for p in large.primitives.iter().filter(|p| p.page.is_some()) {
        assert!(p.rect.y >= 100. && p.rect.bottom() <= 240.);
        match &p.paint {
            Paint::Text(t) if matches!(t.text.style, TextStyle::Kpi | TextStyle::Metric) => {
                assert_eq!(t.text.transition, Some(ContentTransition::Instant));
            }
            Paint::Series(series) => {
                assert_eq!(p.page, Some(2));
                assert_eq!(series.kind, SeriesKind::Sparkline);
                assert_eq!(series.samples.len(), 30);
                assert_eq!(p.rect.width, (432. - 24.) / 2.);
                charts += 1;
            }
            _ => {}
        }
    }
    assert_eq!(charts, 2);
    large
}

#[test]
fn counters_use_elapsed_time_and_rebase_across_resets_switches_and_outages() {
    let f = simulated();
    let mut host = f.start();
    let idle = ["0 B/s"; 2];
    assert!(snapshot(&host).views.expanded.bottom.is_none());
    present(&host, Presentation::Expanded);
    let initial = check(&snapshot(&host), idle, ["8.0 KB", "800 MB"]);
    assert_eq!(addresses(&initial), 1);
    assert!(has(&initial, "近 24 小时") && has(&initial, "总流量"));
    assert!(has(&initial, "2.0 KB") && has(&initial, "6.0 KB"));
    assert!(has(&initial, "75%"));
    assert!(
        initial
            .primitives
            .iter()
            .any(|p| { p.page == Some(1) && matches!(p.paint, Paint::Ring(r) if r.value == 0.75) })
    );
    assert_eq!(reading(&initial, "sent", Some(1)), "200 MB");
    assert_eq!(reading(&initial, "received", Some(1)), "600 MB");
    assert_eq!(reading(&initial, "utilization", Some(3)), "—");
    assert_eq!(reading(&initial, "Download:mean", Some(3)), "—");
    present(&host, Presentation::Compact);
    assert!(snapshot(&host).views.expanded.bottom.is_none());
    send(&host, "sample", "2 A 192.0.2.8 4003000 51000000");
    assert!(snapshot(&host).views.expanded.bottom.is_none());
    // 收起期间照常计量，重新展开不必等待下一个采样节拍。
    present(&host, Presentation::Expanded);
    let view = check(
        &snapshot(&host),
        ["1.5 KB/s", "21 MB/s"],
        ["42 MB", "842 MB"],
    );
    assert_eq!(reading(&view, "received", Some(1)), "642 MB");
    assert_eq!(reading(&view, "Download:mean", Some(3)), "21 MB/s");
    // 每小时一个刻度，只有首尾两小时有收发柱。
    let bars = primitive(&view, "hours");
    assert_eq!(bars.page, Some(0));
    assert!(matches!(&bars.paint, Paint::Canvas(c) if c.ops.len() == 24 + 4));

    send(&host, "sample", "3 A 192.0.2.8 4006000 58000000");
    let totals = ["49 MB", "849 MB"];
    let view = check(&snapshot(&host), ["3.0 KB/s", "7.0 MB/s"], totals);
    assert_eq!(reading(&view, "Upload:peak", Some(2)), "3.0 KB/s");
    assert_eq!(reading(&view, "Download:peak", Some(2)), "21 MB/s");
    // 前两次间隔分别为 2 秒和 1 秒，均速按 3 秒计算，仪表只取本次下载的位速率。
    assert_eq!(reading(&view, "Upload:mean", Some(3)), "2.0 KB/s");
    assert_eq!(reading(&view, "Download:mean", Some(3)), "16 MB/s");
    assert_eq!(reading(&view, "utilization", Some(3)), "5.6%");
    assert!(
        matches!(primitive(&view, "link").paint, Paint::Ring(r) if r.gauge && r.value == 0.056)
    );
    let tails: Vec<_> = view
        .primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Series(s) => Some([s.samples[28], s.samples[29]]),
            _ => None,
        })
        .collect();
    assert_eq!(tails, [[0.5, 1.], [1., 1. / 3.]]);

    let rebases = [
        "4 A 192.0.2.8 0 0",
        "5 B 192.0.2.8 8000000 8000000",
        "6 B 192.0.2.9 9000000 9000000",
        "offline",
        "8 B 192.0.2.9 10000000 10000000",
    ];
    for row in rebases {
        send(&host, "sample", row);
        let view = check(&snapshot(&host), idle, totals);
        if row == "offline" {
            assert_eq!(reading(&view, "wan", None), "未连接网络");
            assert_eq!(addresses(&view), 0);
            assert_eq!(view.buttons().count(), 1);
            assert_eq!(
                view.buttons().next().unwrap().id,
                NodeId::Stable(Identity::Key("choose".into()))
            );
        } else {
            assert_eq!(reading(&view, "Upload:mean", Some(3)), "—");
        }
    }
    send(&host, "sample", "9 B 192.0.2.9 10001000 1010000000");
    let unknown = check(
        &snapshot(&host),
        ["1.0 KB/s", "1.0 GB/s"],
        ["1.0 GB", "1.8 GB"],
    );
    assert_eq!(reading(&unknown, "utilization", Some(3)), "—");
    assert_eq!(reading(&unknown, "Upload:mean", Some(3)), "1.0 KB/s");
    assert_eq!(host.unload("network"), UnloadResult::Exited);
    assert_eq!(
        fs::read_to_string(f.dir.join("plugins/network/traffic")).unwrap(),
        format!(
            "0 0\n3000 42000000\n3000 7000000\n{}1000 1000000000\n0 0 flush\n",
            "0 0\n".repeat(rebases.len())
        )
    );
}

#[test]
fn manual_selection_combines_deltas_and_keeps_the_surviving_adapter() {
    fn click(host: &PluginHost, view: &Layout, key: &str) -> Layout {
        let button = primitive(view, key);
        assert!(button.rect.width > 0. && button.rect.height > 0.);
        assert!(host.route(StageEvent::Click {
            serial: 1,
            owner: Owner::Activity(ActivityId::new("network", "speed")),
            node: button.id.clone(),
            path: button.path.clone(),
            toggle: None,
        }));
        expanded(&snapshot(host))
    }

    let f = plugin(
        r#"
        local at = 0
        island.every = function(_, sample)
            return island.on("sample", function() at = at + 1; sample() end)
        end
        local adapters = require "adapters"
        adapters.list = function()
            return { { id = "a", name = "a", online = true }, { id = "b", name = "b", online = true } }, true
        end
        adapters.read = function()
            local function row(id, n)
                return { id = id, name = id, ip = "192.0.2.1", online = true,
                         at = at, sent = 30000 + n, received = 90000 + n * 2 }
            end
            return { a = row("a", at * 1000), b = at ~= 2 and row("b", at * 2000) or nil }
        end
        return { sample = function() end, traffic = traffic }
        "#,
    );
    let mut host = f.start();
    snapshot(&host);
    present(&host, Presentation::Expanded);
    let automatic = expanded(&snapshot(&host));
    let picker = click(&host, &automatic, "choose");
    assert!(has(&picker, "选择网卡"));
    let one = click(&host, &picker, "pick:a");
    assert!(has(&one, "已选 1 张"));
    let two = click(&host, &one, "pick:b");
    assert!(has(&two, "已选 2 张"));
    let first = click(&host, &two, "pick-done");
    assert!(has(&first, "2 张网卡合计"));
    let wan = primitive(&first, "wan");
    assert_eq!(wan.path.slot, Slot::Center);
    assert_eq!(reading(&first, "wan", None), "未连接网络");
    assert!(primitive(&first, "choose").rect.right() <= wan.rect.x);
    assert!(wan.rect.right() <= primitive(&first, "Upload:rate").rect.x);
    assert_eq!(reading(&first, "Upload:rate", None), "0");
    send(&host, "sample", "");
    let both = expanded(&snapshot(&host));
    assert_eq!(reading(&both, "Upload:rate", None), "3.0");
    assert_eq!(reading(&both, "card:1Download", Some(0)), "2.0 KB/s");
    assert_eq!(reading(&both, "card:2Download", Some(0)), "4.0 KB/s");
    assert_eq!(reading(&both, "overview:card:2Upload", Some(1)), "2.0 KB");
    assert_eq!(reading(&both, "cumulative:card:1Upload", Some(2)), "1.0 KB");
    assert_eq!(reading(&both, "rates:card:2Upload", Some(3)), "2.0 KB/s");
    assert_eq!(reading(&both, "connection:card:1Upload", Some(4)), "1.0 KB/s");
    for _ in 0..2 {
        send(&host, "sample", "");
        let view = expanded(&snapshot(&host));
        assert_eq!(reading(&view, "Upload:rate", None), "1.0");
        assert_eq!(reading(&view, "Download:rate", None), "2.0");
    }
    assert_eq!(host.unload("network"), UnloadResult::Exited);
}

#[test]
fn hidden_samples_keep_their_baseline_without_republishing_invisible_rates() {
    let f = simulated();
    let host = f.start();
    snapshot(&host);
    let quiet = |row| {
        send(&host, "sample", row);
        preview::check(&host, "network", "speed", "近 24 小时");
        assert!(host.drain().is_empty());
    };
    quiet("1 A 192.0.2.8 4001000 9000000");
    quiet("2 B 192.0.2.9 6000000 10000000");
    quiet("3 B 192.0.2.9 6004000 10000000");
    present(&host, Presentation::Compact);
    let view = expanded(&snapshot(&host));
    assert_eq!(reading(&view, "Upload:rate", None), "4.0");
    quiet("4 B 192.0.2.9 6008001 10000000"); // 四舍五入后仍为 4.0 KB/s
    present(&host, Presentation::Minimal);
    snapshot(&host);
    quiet("5 B 192.0.2.9 6015001 10000000");
    assert!(host.send("network", PluginEvent::Presentation("speed".into(), None)));
    quiet("6 B 192.0.2.9 6024001 10000000");
    assert!(!f.dir.join("plugins/network/events").exists());
    present(&host, Presentation::Expanded);
    let view = expanded(&snapshot(&host));
    assert_eq!(reading(&view, "Upload:rate", None), "9.0");
    assert_eq!(reading(&view, "Upload:mean", Some(3)), "6.0 KB/s");
    assert_eq!(reading(&view, "day", Some(0)), "33 KB");
    assert_eq!(reading(&view, "lan", Some(3)), "192.0.2.9");
    assert_eq!(
        fs::read_to_string(f.dir.join("plugins/network/traffic")).unwrap(),
        "0 0\n1000 0\n0 0\n4000 0\n4001 0\n7000 0\n9000 0\n"
    );
}

#[test]
fn traffic_and_rolling_rates_refresh_once_per_visible_change() {
    fn second(stage: &mut Stage<Monospace>, now: &mut Duration) -> usize {
        const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 144);
        (0..144)
            .filter(|_| {
                *now += FRAME;
                stage.advance(FRAME.as_secs_f32(), *now)
            })
            .count()
    }

    let f = simulated();
    let host = f.start();
    snapshot(&host);
    present(&host, Presentation::Expanded);
    snapshot(&host);
    send(&host, "island.network.1", "203.0.113.9\n加拿大");
    let next = || Input::Command(HostCommand::Upsert(Box::new(snapshot(&host))));
    let screen = Rect::new(0., 0., 1920., 1080.);
    let mut stage = Stage::new(
        Viewport {
            monitor: screen,
            work: screen,
        },
        false,
        Monospace,
    );
    let mut now = Duration::ZERO;
    stage.handle(
        Input::Configure("network".into(), host.plugins()[0].policy.clone()),
        now,
    );
    stage.handle(next(), now);
    second(&mut stage, &mut now);
    let dock = stage.frame().blobs[0].contour.center;
    stage.handle(Input::Down(dock, Gesture::Left), now);
    stage.handle(Input::Up(dock), now);
    second(&mut stage, &mut now);

    // 先空闲，再让末柱每秒只长不到 0.02 DIP，第三次采样时可见数字不变。
    for (at, bytes, frames) in [(1, 0, 0), (2, 1, 1), (3, 2, 1)] {
        send(
            &host,
            "sample",
            &format!("{at} A 192.0.2.8 400000{bytes} 900000{bytes}"),
        );
        stage.handle(next(), now);
        assert_eq!(second(&mut stage, &mut now), frames);
    }
    let point = stage.frame().blobs.last().unwrap().contour.center;
    for _ in 0..2 {
        stage.handle(Input::Wheel { point, delta: -120 }, now);
        assert!(second(&mut stage, &mut now) > 1);
    }
    send(&host, "sample", "4 A 192.0.2.8 4000002 9000002");
    stage.handle(next(), now);
    let mut lines = 0;
    stage.draw_commands(|cmd| {
        if let Paint::Series(s) = cmd.paint {
            assert_eq!(&s.samples[26..], &[0., 1., 1., 0.]);
            assert!(cmd.samples.is_empty());
            assert_eq!((cmd.opacity, cmd.scale), (1., 1.));
            lines += 1;
        }
    });
    assert_eq!(lines, 2);
    assert_eq!(second(&mut stage, &mut now), 1);
}

#[test]
fn connection_window_includes_idle_samples_and_retires_the_oldest_rate() {
    let f = simulated();
    let host = f.start();
    snapshot(&host);
    present(&host, Presentation::Expanded);
    snapshot(&host);
    let sample = |at| {
        send(
            &host,
            "sample",
            &format!("{at} A 192.0.2.8 4030000 9003000"),
        );
        expanded(&snapshot(&host))
    };
    assert_eq!(reading(&sample(1), "utilization", Some(3)), "<0.1%");
    for at in 2..30 {
        sample(at);
    }
    let full = sample(30);
    assert_eq!(reading(&full, "Upload:mean", Some(3)), "1.0 KB/s");
    assert_eq!(reading(&full, "utilization", Some(3)), "0%");
    let idle = sample(31);
    assert_eq!(reading(&idle, "Upload:mean", Some(3)), "0 B/s");
    assert_eq!(reading(&idle, "Download:peak", Some(2)), "0 B/s");
}

#[test]
fn every_expansion_queries_again_and_ignores_late_replies() {
    let f = simulated();
    // 升级前关闭过联网查询的配置也应按新规则展开。
    fs::write(
        f.dir.join("config.toml"),
        "[plugins.network.settings]\nonline_ip = false\n",
    )
    .unwrap();
    let mut host = f.start();
    snapshot(&host);
    let next = || expanded(&snapshot(&host));
    preview::check(&host, "network", "speed", "203.0.113.42");
    assert!(!f.dir.join("plugins/network/events").exists());
    present(&host, Presentation::Expanded);
    assert!(has(&next(), "查询中…"));
    send(&host, "island.network.1", "");
    let failed = next();
    assert_eq!(reading(&failed, "wan", None), "查询失败");
    assert_eq!(reading(&failed, "lan", Some(3)), "192.0.2.8");
    send(&host, "sample", "1 A 192.0.2.8 4003000 9000000");
    let backoff = next();
    assert_eq!(reading(&backoff, "wan", None), "查询失败");
    assert_eq!(reading(&backoff, "Upload:rate", None), "3.0");
    assert_eq!(reading(&backoff, "Upload:unit", None), "KB/s");
    refresh(&host, &backoff);
    assert!(has(&next(), "查询中…"));
    send(&host, "island.network.2", "203.0.113.9\n加拿大");
    let ready = next();
    assert_eq!(reading(&ready, "wan", None), "203.0.113.9");
    assert_eq!(reading(&ready, "country", None), "加拿大");
    assert_eq!(reading(&ready, "day", Some(0)), "11 KB");
    assert_eq!(reading(&ready, "total", Some(0)), "800 MB");
    present(&host, Presentation::Compact);
    assert!(snapshot(&host).views.expanded.bottom.is_none());
    present(&host, Presentation::Expanded);
    let reopened = next();
    assert_eq!(reading(&reopened, "wan", None), "查询中…");
    assert_eq!(reading(&reopened, "country", None), "网卡 A");
    assert_eq!(reading(&reopened, "lan", Some(3)), "192.0.2.8");
    send(&host, "island.network.3", "203.0.113.10\n新加坡");
    assert_eq!(reading(&next(), "wan", None), "203.0.113.10");
    send(&host, "sample", "299 A 192.0.2.8 4003000 9000000");
    assert!(has(&next(), "新加坡"));
    send(&host, "sample", "302 A 192.0.2.8 4003000 9000000");
    assert!(has(&next(), "查询中…"));
    present(&host, Presentation::Compact);
    next();
    present(&host, Presentation::Expanded);
    assert!(has(&next(), "查询中…"));
    send(&host, "island.network.4", "203.0.113.7\n旧地址");
    send(&host, "sample", "303 B 192.0.2.1 0 0");
    let changed = next();
    assert_eq!(reading(&changed, "wan", None), "查询中…");
    assert_eq!(reading(&changed, "country", None), "网卡 B");
    assert_eq!(reading(&changed, "lan", Some(3)), "192.0.2.1");
    send(&host, "island.network.5", "203.0.113.8\n切网前");
    send(&host, "sample", "309 B 192.0.2.1 3000 6000");
    let lost = next();
    assert!(has(&lost, "查询失败"));
    // 刚超时也不能让上次的重试间隔挡住重新展开。
    present(&host, Presentation::Compact);
    next();
    present(&host, Presentation::Expanded);
    assert!(has(&next(), "查询中…"));
    assert_eq!(host.unload("network"), UnloadResult::Exited);
    let trace = fs::read_to_string(f.dir.join("plugins/network/events")).unwrap();
    assert_eq!(trace.matches("island.network.").count(), 7);
    assert!(trace.ends_with("island.network.7\ncancel\n"));
}
