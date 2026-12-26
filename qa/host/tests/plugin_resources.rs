//! 用原始入口验证本机采样与释放；固定读数验证宿主布局、单击选页与逻辑处理器分组。
#[path = "common/cdylib.rs"]
mod cdylib;
#[allow(dead_code, reason = "各插件只使用共享夹具中的部分操作")]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    Stage,
    activity::{
        ActivityId, ActivitySnapshot, ActivityViews, ChannelPolicy, HostCommand, Presentation,
    },
    geometry::Viewport,
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Primitive, Slot},
    prefs::PreviewRequest,
    stage::{Gesture, Input},
    view::{Color, ContentTransition, Key, Rect, Size, ViewKind},
};
use island_script::{PluginEvent, PluginHost, SettingsUpdate, UnloadResult};
use std::{fs, time::Duration};
use windows::{Win32::System::LibraryLoader::GetModuleHandleW, core::HSTRING};

const IDS: [&str; 4] = ["cpu", "gpu", "memory", "disk"];

fn plugin() -> support::Fixture {
    let files = support::Fixture::new();
    let entry = files.dir.join("plugins/resources");
    fs::create_dir_all(entry.join("island")).unwrap();
    fs::write(
        entry.join("init.lua"),
        include_bytes!("../../../plugins/resources/init.lua"),
    )
    .unwrap();
    files
}

fn snapshot(host: &PluginHost) -> ActivitySnapshot {
    let command = support::next(host);
    let HostCommand::Upsert(s) = command else {
        panic!("expected usage, got {command:?}");
    };
    assert_eq!(s.id, ActivityId::new("resources", "usage"));
    assert_eq!(&*s.channel, "usage");
    *s
}

fn preview(host: &PluginHost) -> ActivityViews {
    host.router()
        .request_preview(
            "resources",
            PreviewRequest::Activity {
                channel: "usage".into(),
            },
        )
        .unwrap()
        .wait()
        .unwrap()
        .views
}

fn configure(host: &mut PluginHost, style: &str, enabled: &[&str]) {
    let mut settings = toml::Table::from_iter([("style".into(), style.into())]);
    for id in IDS {
        settings.insert(id.into(), enabled.contains(&id).into());
    }
    // SAFETY: 入口与原生模块均为刚复制的受信任文件。
    let update = unsafe { host.update_settings("resources", settings, None) }.unwrap();
    assert_eq!(update, SettingsUpdate::Applied);
}

fn compact(views: &ActivityViews) -> Layout {
    layout::compact(views, 1280., CompactKind::Single, None, &Monospace)
}

fn expanded(views: &ActivityViews) -> Layout {
    layout::expanded(views, views.expanded.size, 1280., &Monospace)
}

fn primitive<'a>(layout: &'a Layout, key: &str) -> &'a Primitive {
    let id = NodeId::Stable(Identity::Key(key.into()));
    layout
        .primitives
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn text_on(layout: &Layout, page: Option<u8>) -> Vec<&str> {
    layout
        .primitives
        .iter()
        .filter(|p| p.page == page)
        .filter_map(|p| match &p.paint {
            Paint::Text(t) => {
                assert_eq!(t.text.transition, Some(ContentTransition::Instant));
                Some(t.text.content.as_ref())
            }
            _ => None,
        })
        .collect()
}

fn text(layout: &Layout) -> Vec<&str> {
    text_on(layout, None)
}

fn check_preview(views: &ActivityViews) {
    assert!(views.compact_vertical.is_some());
    let small = compact(views);
    let large = expanded(views);
    let minimal = layout::minimal(views, None, &Monospace);
    assert_eq!(small.size, Size::new(118., 34.));
    assert_eq!(text(&small), ["C", "G", "M", "D"]);
    assert_eq!(minimal.size, Size::new(26., 26.));
    assert_eq!(text(&minimal), ["G"]);
    assert_eq!(large.size, Size::new(480., 260.));
    assert!(
        layout::compact(views, 1280., CompactKind::Single, Some(&large), &Monospace)
            .primitives
            .is_empty()
    );
    assert!(text(&large).contains(&"08:46:03"));
    let center = primitive(&large, "cpu").rect.center();
    for (id, label, value, tint, accent, side) in [
        ("cpu", "CPU", 0.32, Color::SEMANTIC_POSITIVE, 0x55C9FF, 64.),
        (
            "gpu",
            "GPU",
            0.86,
            Color::SEMANTIC_DESTRUCTIVE,
            0xB69AFF,
            50.,
        ),
        (
            "memory",
            "内存",
            0.625,
            Color::SEMANTIC_WARNING,
            0xFF739B,
            36.,
        ),
        (
            "disk",
            "磁盘",
            0.08,
            Color::SEMANTIC_POSITIVE,
            0xFFB54C,
            22.,
        ),
    ] {
        let p = primitive(&small, id);
        assert!(matches!(p.paint, Paint::Ring(r) if r.value == value && r.color == Some(tint)));
        assert_eq!((p.rect.width, p.rect.height), (22., 22.));
        assert!(small.primitives.iter().any(|child| {
            matches!(&child.paint, Paint::Text(_)) && child.rect.center() == p.rect.center()
        }));

        // 展开后改用同心环，颜色对应图例，不再随告警阈值变化。
        let p = primitive(&large, id);
        let color = Some(Color::rgb(accent));
        assert!(matches!(p.paint, Paint::Ring(r) if r.value == value && r.color == color));
        assert_eq!((p.rect.width, p.rect.height), (side, side));
        assert_eq!(p.rect.center(), center);
        assert!(large.primitives.iter().any(|p| p.path.slot == Slot::Center
            && matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == label && t.text.color == color)));
    }
    assert!(matches!(
        primitive(&large, "pages").paint,
        Paint::PageIndicator { count: 5, .. }
    ));
    for (page, expected) in [
        (
            0,
            &["4.20 GHz", "56.8 W", "16 个逻辑处理器", "剪辑工作室", "15%"][..],
        ),
        (1, &["GPU · 最忙引擎", "86%", "3.5 GiB", "384 MiB"]),
        (2, &["20.0 GiB", "私有工作集最高", "浏览器", "4.6 GiB"]),
        (
            3,
            &["磁盘 · 读取", "24.0 MiB/s", "磁盘 · 写入", "5.0 MiB/s"],
        ),
        (4, &["开机时间", "08-12 09:16", "硬件功率计", "112.4 W"]),
    ] {
        let actual = text_on(&large, Some(page));
        for value in expected {
            assert!(
                actual.contains(value),
                "第 {page} 页缺少 {value}: {actual:?}"
            );
        }
    }
    let trends: Vec<_> = large
        .primitives
        .iter()
        .filter_map(|p| matches!(p.paint, Paint::Series(_)).then_some(p.page))
        .collect();
    assert_eq!(trends, [Some(1), Some(3), Some(3)]);
    for p in large.primitives.iter().filter(|p| p.page.is_some()) {
        assert!(
            p.rect.x >= 24.
                && p.rect.right() <= 456.
                && p.rect.y >= 100.
                && p.rect.bottom() <= 240.,
            "{p:?}"
        );
    }
}

fn simulated() -> support::Fixture {
    let files = plugin();
    // 事件触发原采样回调；七个逻辑处理器保证末组只有一项，且只有请求频率。
    fs::write(
        files.dir.join("plugins/resources/island/resources.lua"),
        r#"
        island.every = function(_, tick) return island.on("sample", tick) end
        local function sample(_, details)
            local d = { uptime = 3600, cpu = .2, gpu = .3, memory = .4, disk = .5,
                        processors = 7, meter_watts = details and 77 or 66 }
            if details then
                d.cpu_top = {{name = "剪辑", usage = .12}}
                d.memory_top = {{name = "浏览器", bytes = 2^30}}
                d.cores = {}
                for i = 1, 6 do
                    d.cores[i] = {id = "0," .. (i - 1), usage = i / 10, mhz = 3200}
                end
                d.cores[7] = {id = "1,0", usage = .87, requested_mhz = 2400}
            end
            return d
        end
        local opened = false
        return {open = function(options)
            assert(options.defer_details and not opened)
            opened = true
            return {sample = sample, close = function()
                assert(opened)
                opened = false
            end}
        end}
        "#,
    )
    .unwrap();
    files
}

fn expanded_sample(host: &PluginHost) -> ActivitySnapshot {
    assert!(host.send(
        "resources",
        PluginEvent::Presentation("usage".into(), Some(Presentation::Expanded))
    ));
    let immediate = snapshot(host);
    assert!(
        expanded(&immediate.views)
            .primitives
            .iter()
            .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == "66.0 W"))
    );
    assert!(host.send(
        "resources",
        PluginEvent::Custom {
            name: "sample".into(),
            payload: None
        }
    ));
    snapshot(host)
}

fn advance(stage: &mut Stage<Monospace>, now: &mut Duration, frames: usize) {
    for _ in 0..frames {
        *now += Duration::from_millis(50);
        stage.advance(0.05, *now);
    }
}

fn publish(stage: &mut Stage<Monospace>, now: &mut Duration, s: ActivitySnapshot) {
    stage.handle(Input::Command(HostCommand::Upsert(Box::new(s))), *now);
    advance(stage, now, 20);
}

fn click(stage: &mut Stage<Monospace>, now: Duration, key: &str) {
    let node = NodeId::Stable(Identity::Key(key.into()));
    let mut point = None;
    stage.draw_commands(|cmd| {
        if cmd.node == &node && cmd.interactive {
            point = Some(cmd.rect.midpoint());
        }
    });
    let point = point.unwrap_or_else(|| panic!("无法单击 {key}"));
    stage.handle(Input::Down(point, Gesture::Left), now);
    stage.handle(Input::Up(point), now);
}

fn visible(stage: &Stage<Monospace>) -> Vec<&str> {
    let mut labels = Vec::new();
    stage.draw_commands(|cmd| {
        if cmd.path.slot == Slot::Bottom
            && cmd.opacity > 0.
            && let Paint::Text(t) = cmd.paint
        {
            labels.push(t.text.content.as_ref());
        }
    });
    labels
}

fn open(host: &PluginHost, s: &ActivitySnapshot, key: &str) -> (Stage<Monospace>, Duration) {
    let ViewKind::Pager {
        pages, open_from, ..
    } = &s.views.expanded.bottom.as_ref().unwrap().kind
    else {
        panic!("缺少分页器");
    };
    let id = key.strip_suffix(":pct").unwrap_or(key);
    let target = Key::from(format!("{id}:page").as_str());
    // 缺少首项映射时宿主也会默认打开第一页，单看屏幕无法发现。
    assert_eq!(open_from.get(&Key::from(key)), Some(&target));
    let screen = Rect::new(0., 0., 1920., 1080.);
    let mut stage = Stage::new(
        Viewport {
            monitor: screen,
            work: screen,
        },
        true,
        Monospace,
    );
    let mut now = Duration::ZERO;
    stage.handle(
        Input::Configure("resources".into(), host.plugins()[0].policy.clone()),
        now,
    );
    publish(&mut stage, &mut now, s.clone());
    click(&mut stage, now, key);
    // 检查从首帧开始实际可见文字的页根 Key，防止先露出默认页再翻到目标页。
    let mut seen = false;
    for _ in 0..20 {
        advance(&mut stage, &mut now, 1);
        stage.draw_commands(|cmd| {
            if cmd.path.slot == Slot::Bottom
                && cmd.opacity > 0.
                && matches!(cmd.paint, Paint::Text(_))
            {
                let page = &pages[cmd.path.children[0]];
                assert_eq!(page.common.key.as_ref(), Some(&target), "单击 {key}");
                seen = true;
            }
        });
    }
    assert!(seen, "单击 {key} 后未展开");
    (stage, now)
}

#[test]
fn compact_fits_the_selected_meters() {
    let files = simulated();
    let mut host = files.start();
    snapshot(&host);
    let middle = CompactKind::Segment {
        first: false,
        last: false,
    };
    // 每项分别核对独占和并排中间单元；仅检查环间距会漏掉两端的弹性空白。
    for (style, widths) in [
        ("rings", [(34., 38.), (62., 66.), (90., 94.), (118., 122.)]),
        (
            "percent",
            [(80., 78.), (150., 148.), (232., 216.), (302., 286.)],
        ),
    ] {
        for (i, (single, shared)) in widths.into_iter().enumerate() {
            let ids = &IDS[..=i];
            configure(&mut host, style, ids);
            let s = snapshot(&host);
            for (kind, width) in [(CompactKind::Single, single), (middle, shared)] {
                let row = layout::compact(&s.views, 1280., kind, None, &Monospace);
                assert_eq!(row.size.width, width, "{style} {ids:?} {kind:?}");
                if style == "rings" {
                    for pair in ids.windows(2) {
                        let a = primitive(&row, pair[0]).rect;
                        let b = primitive(&row, pair[1]).rect;
                        assert_eq!(b.x - a.right(), 6.);
                    }
                }
            }
        }
    }
}

#[test]
fn compact_meters_open_by_key_and_refresh_keeps_the_turned_page() {
    let files = simulated();
    let mut host = files.start();
    let rings = snapshot(&host);
    for id in IDS {
        open(&host, &rings, id);
    }
    configure(&mut host, "percent", &IDS);
    let percent = snapshot(&host);
    for id in IDS {
        open(&host, &percent, id);
        open(&host, &percent, &format!("{id}:pct"));
    }

    configure(&mut host, "rings", &["gpu", "disk"]);
    let pair = snapshot(&host);
    for id in ["gpu", "disk"] {
        open(&host, &pair, id);
    }
    configure(&mut host, "percent", &["gpu", "disk"]);
    let subset = snapshot(&host);
    assert!(matches!(
        primitive(&expanded(&subset.views), "pages").paint,
        Paint::PageIndicator { count: 3, .. }
    ));
    for key in ["gpu", "gpu:pct", "disk"] {
        open(&host, &subset, key);
    }
    let (mut stage, mut now) = open(&host, &subset, "disk:pct");
    assert!(visible(&stage).contains(&"磁盘 · 读取"));
    let point = stage.frame().blobs.last().unwrap().contour.center;
    stage.handle(Input::Wheel { point, delta: -120 }, now);
    advance(&mut stage, &mut now, 20);
    assert!(visible(&stage).contains(&"硬件功率计") && !visible(&stage).contains(&"磁盘 · 读取"));
    publish(&mut stage, &mut now, expanded_sample(&host));
    assert!(visible(&stage).contains(&"77.0 W"));
}

#[test]
fn expanded_details_open_page_through_cores_and_return() {
    let files = simulated();
    let host = files.start();
    let (mut stage, mut now) = open(&host, &snapshot(&host), "cpu");
    assert!(visible(&stage).contains(&"暂无逻辑处理器读数"));
    let details = expanded_sample(&host);
    assert!(text_on(&expanded(&details.views), Some(2)).contains(&"浏览器"));
    publish(&mut stage, &mut now, details);
    assert!(visible(&stage).contains(&"剪辑"));
    for (key, expected, absent) in [
        (
            "cores",
            &["1 / 2", "0,0", "0,5", "60%", "3.20 GHz"][..],
            "1,0",
        ),
        ("next", &["2 / 2", "1,0", "87%", "2.40 GHz"], "0,0"),
        ("prev", &["1 / 2", "0,0"], "1,0"),
        ("back", &["7 个逻辑处理器", "剪辑", "12%"], "1 / 2"),
    ] {
        click(&mut stage, now, key);
        assert!(host.route(stage.drain_events().next().unwrap()));
        publish(&mut stage, &mut now, snapshot(&host));
        let actual = visible(&stage);
        assert!(
            expected.iter().all(|v| actual.contains(v)) && !actual.contains(&absent),
            "{key}: {actual:?}"
        );
    }
}

#[test]
fn hidden_resources_stop_sampling_and_rebuild_the_baseline_on_return() {
    let files = simulated();
    let host = files.start();
    let first = snapshot(&host);
    let hidden = || {
        assert!(host.send(
            "resources",
            PluginEvent::Custom {
                name: "sample".into(),
                payload: None
            }
        ));
        // 预览走同一个 VM，确保先前的采样事件已经处理。
        check_preview(&preview(&host));
        assert!(host.drain().is_empty());
    };
    hidden();
    for _ in 0..2 {
        expanded_sample(&host);
        assert!(host.send("resources", PluginEvent::Presentation("usage".into(), None)));
        assert_eq!(snapshot(&host).views, first.views);
        hidden();
    }
}

#[test]
fn reenable_uses_last_presentation_even_when_end_and_upsert_coalesce() {
    let files = simulated();
    let mut host = files.start();
    snapshot(&host);
    assert!(host.send(
        "resources",
        PluginEvent::Presentation("usage".into(), Some(Presentation::Compact))
    ));
    snapshot(&host);
    for hide in [false, true] {
        configure(&mut host, "percent", &[]);
        assert!(matches!(support::next(&host), HostCommand::End(_)));
        if hide {
            assert!(host.send("resources", PluginEvent::Presentation("usage".into(), None)));
        }
        configure(&mut host, "percent", &["cpu"]);
        let view = compact(&snapshot(&host).views);
        assert_eq!(text(&view), ["C", if hide { "—" } else { "20%" }]);
    }
}

#[test]
fn live_resources_sample_apply_settings_and_unload() {
    let files = plugin();
    let dll = files.dir.join("plugins/resources/island/resources.dll");
    fs::copy(
        cdylib::build(&["resources"], false).join("island_resources.dll"),
        &dll,
    )
    .unwrap();
    let dll = HSTRING::from(dll.as_path());
    // SAFETY: 按绝对路径查询，不增加或释放加载器引用。
    let loaded = || unsafe { GetModuleHandleW(&dll) }.is_ok();
    let mut host = files.start();
    let first = snapshot(&host);
    assert!(loaded());
    let spec = &host.plugins()[0];
    assert_eq!(spec.name, "资源占用");
    assert_eq!(
        spec.policy.channels["usage"],
        ChannelPolicy::DEFAULT_ACTIVITY
    );
    assert_eq!(text(&compact(&first.views)), ["C", "G", "M", "D"]);
    let warmup = expanded(&first.views);
    assert!(
        matches!(&primitive(&warmup, "cpu:pct").paint, Paint::Text(t) if t.text.content.as_ref() == "—")
    );
    check_preview(&preview(&host));

    assert!(host.send(
        "resources",
        PluginEvent::Presentation("usage".into(), Some(Presentation::Compact))
    ));
    let baseline = expanded(&snapshot(&host).views);
    assert!(
        matches!(&primitive(&baseline, "cpu:pct").paint, Paint::Text(t) if t.text.content.as_ref() == "—")
    );
    let second = snapshot(&host);
    let live = expanded(&second.views);
    assert!(
        matches!(primitive(&live, "memory").paint, Paint::Ring(r) if r.value > 0. && r.value <= 1.)
    );
    assert!(
        matches!(&primitive(&live, "cpu:pct").paint, Paint::Text(t) if t.text.content.ends_with('%'))
    );
    configure(&mut host, "percent", &IDS);
    let changed = compact(&snapshot(&host).views);
    assert_eq!(text(&changed).len(), 8);
    assert!(text(&changed)[1].ends_with('%'), "切换样式不应清空基线");
    let values = compact(&preview(&host));
    assert_eq!(
        text(&values),
        ["C", "32%", "G", "86%", "M", "63%", "D", "8%"]
    );
    for (i, id) in IDS.iter().enumerate() {
        let ring = primitive(&values, id);
        let pct = primitive(&values, &format!("{id}:pct"));
        assert_eq!(
            ring.path.slot,
            if i < 2 {
                Slot::CompactLeading
            } else {
                Slot::CompactTrailing
            }
        );
        assert!(pct.rect.x >= ring.rect.right() && pct.rect.right() <= values.size.width);
    }
    for id in IDS {
        configure(&mut host, "percent", &[id]);
        let single = snapshot(&host);
        let small = compact(&single.views);
        assert_eq!(text(&small).len(), 2);
        assert!(matches!(primitive(&small, id).paint, Paint::Ring(_)));
        assert_eq!(
            text(&layout::minimal(&single.views, None, &Monospace)).len(),
            1
        );
    }
    configure(&mut host, "percent", &[]);
    assert_eq!(
        support::next(&host),
        HostCommand::End(ActivityId::new("resources", "usage"))
    );
    assert!(host.send("resources", PluginEvent::Presentation("usage".into(), None)));
    assert!(host.recv_timeout(Duration::from_millis(1200)).is_none());
    assert_eq!(text(&compact(&preview(&host))).len(), 8);
    configure(&mut host, "percent", &["cpu"]);
    assert_eq!(text(&compact(&snapshot(&host).views)), ["C", "—"]);
    assert!(host.send(
        "resources",
        PluginEvent::Presentation("usage".into(), Some(Presentation::Compact))
    ));
    assert_eq!(text(&compact(&snapshot(&host).views)), ["C", "—"]);
    assert!(text(&compact(&snapshot(&host).views))[1].ends_with('%'));
    assert_eq!(host.unload("resources"), UnloadResult::Exited);
    assert!(!loaded());
}
