//! 计时器插件从发现、插件线程到宿主 View 布局的联测。
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    activity::{
        ActivityId, ActivitySnapshot, ActivityViews, AlertEndReason, AlertSnapshot, ChannelPolicy,
        ExpandedSize, HostCommand, ON_DEMAND_LEAVE_DELAY,
    },
    arbiter::{Arbiter, Notice, Owner},
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Primitive, Slot},
    scene::Anchor,
    stage::StageEvent,
    view::{Color, ContentTransition, Rect, Ring, Size, SymbolId, Text, TextStyle, View, ViewKind},
};
use island_script::{PluginHost, SettingsUpdate, UnloadResult};
use std::{
    fs,
    time::{Duration, Instant},
};
use support::Fixture;

const WAIT: Duration = Duration::from_secs(8);
const WIDTH: f32 = 1920.;
const TIMER_SOURCE: &str = include_str!("../../../plugins/timer/init.lua");

fn open(settings: &str) -> (Fixture, PluginHost) {
    let files = Fixture::new();
    fs::write(files.dir.join("plugins/timer.lua"), TIMER_SOURCE).unwrap();
    if !settings.is_empty() {
        fs::write(
            files.dir.join("config.toml"),
            format!("[plugins.timer.settings]\n{settings}"),
        )
        .unwrap();
    }
    let host = files.start();
    (files, host)
}

#[track_caller]
fn receive(host: &PluginHost, deadline: Instant, expected: &str) -> HostCommand {
    deadline
        .checked_duration_since(Instant::now())
        .and_then(|left| host.recv_timeout(left))
        .unwrap_or_else(|| panic!("timed out waiting for {expected}"))
}

#[track_caller]
fn assert_quiet(host: &PluginHost, state: &str) {
    // Observe more than a whole production tick after receiving the state change.
    assert_eq!(
        host.recv_timeout(Duration::from_millis(1500)),
        None,
        "{state}"
    );
}

fn expanded(views: &ActivityViews) -> Layout {
    layout::expanded(views, views.expanded.size, WIDTH, &Monospace)
}

#[track_caller]
fn keyed<'a>(layout: &'a Layout, key: &str) -> &'a Primitive {
    let id = NodeId::Stable(Identity::Key(key.into()));
    layout
        .primitives
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("missing Key {key}"))
}

#[track_caller]
fn text(p: &Primitive) -> &Text {
    let Paint::Text(run) = &p.paint else {
        panic!("expected text for {:?}", p.id)
    };
    &run.text
}

#[track_caller]
fn button_label<'a>(layout: &'a Layout, key: &str) -> &'a str {
    let id = &keyed(layout, key).id;
    layout
        .primitives
        .iter()
        .find_map(|p| match &p.paint {
            Paint::Text(run) if p.parent_button.as_ref() == Some(id) => {
                Some(run.text.content.as_ref())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing label for button {key}"))
}

#[track_caller]
fn assert_buttons(layout: &Layout, expected: &[&str]) {
    let mut keys: Vec<_> = layout
        .buttons()
        .map(|p| match &p.id {
            NodeId::Stable(Identity::Key(key)) => key.0.as_ref(),
            id => panic!("expected a keyed button, got {id:?}"),
        })
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, expected);
}

#[track_caller]
fn click(host: &PluginHost, owner: Owner, layout: &Layout, key: &str) {
    let button = keyed(layout, key);
    assert!(
        matches!(button.paint, Paint::Button(_)),
        "{key} must be clickable"
    );
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner,
        node: button.id.clone(),
        path: button.path.clone(),
        toggle: None,
    }));
}

struct Timer {
    snapshot: Box<ActivitySnapshot>,
    layout: Layout,
}

impl Timer {
    fn new(snapshot: Box<ActivitySnapshot>) -> Self {
        assert_eq!(snapshot.id, ActivityId::new("timer", "timer"));
        assert_eq!(
            (snapshot.channel.as_ref(), snapshot.priority),
            ("timer", 80)
        );
        assert_eq!(snapshot.views.expanded.size, ExpandedSize::M);
        Self {
            layout: expanded(&snapshot.views),
            snapshot,
        }
    }

    fn text(&self, key: &str) -> &str {
        &text(keyed(&self.layout, key)).content
    }

    fn compact_text(&self) -> &str {
        let compact = self.snapshot.views.compact_trailing.as_ref().unwrap();
        let ViewKind::Text(time) = &compact.kind else {
            panic!("expected Compact text")
        };
        &time.content
    }

    fn click(&self, host: &PluginHost, key: &str) {
        click(
            host,
            Owner::Activity(self.snapshot.id.clone()),
            &self.layout,
            key,
        );
    }

    fn assert_preset(&self, minutes: &str, left: &str) {
        assert!(!self.snapshot.active);
        assert_eq!(self.text("left"), left);
        assert_eq!(self.text("preset_val"), format!("{minutes}m"));
        assert_eq!(self.text("sub"), format!("{minutes} 分钟预设"));
        assert_eq!(button_label(&self.layout, "start"), "开始");
        assert_buttons(&self.layout, &["add", "preset", "start"]);
    }

    fn assert_done(&self, minutes: &str) {
        assert!(self.snapshot.active);
        assert_eq!(self.compact_text(), "计时结束");
        assert_eq!(
            self.snapshot.views.minimal,
            Some(View::symbol_with("Bell", Some(16.), self.snapshot.accent).key("icon"))
        );
        assert_eq!(self.text("title"), "计时结束");
        assert_eq!(self.text("sub"), format!("{minutes} 分钟预设"));
        assert_buttons(&self.layout, &["again", "dismiss"]);
        assert_eq!(button_label(&self.layout, "again"), "再来一次");
        assert_eq!(button_label(&self.layout, "dismiss"), "知道了");
    }
}

fn wait_timer(host: &PluginHost, expected: &str, accept: impl Fn(&Timer) -> bool) -> Timer {
    let deadline = Instant::now() + WAIT;
    loop {
        let command = receive(host, deadline, expected);
        let HostCommand::Upsert(snapshot) = command else {
            panic!("expected {expected}, got {command:?}")
        };
        let timer = Timer::new(snapshot);
        if accept(&timer) {
            return timer;
        }
    }
}

fn next_timer(host: &PluginHost) -> Timer {
    wait_timer(host, "timer Activity", |_| true)
}

fn apply_settings(host: &mut PluginHost, settings: toml::Table) {
    // SAFETY: Each host contains only the timer loaded by this test suite.
    let update = unsafe { host.update_settings("timer", settings, None) }.unwrap();
    assert_eq!(update, SettingsUpdate::Applied);
}

fn update_settings(host: &mut PluginHost, settings: toml::Table) -> Timer {
    apply_settings(host, settings);
    next_timer(host)
}

fn assert_columns(layout: &Layout) {
    let width = (340. - 2. * 10.) / 3.;
    for (i, key) in ["start", "reset", "add"].into_iter().enumerate() {
        let p = keyed(layout, key);
        assert_eq!(p.path.slot, Slot::Bottom);
        let center = 20. + i as f32 * (width + 10.) + width * 0.5;
        assert!((p.rect.center().0 - center).abs() < 0.001);
        assert!((p.rect.width - width).abs() < 0.001, "{:?}", p.rect);
        assert!(
            (p.rect.x - (20. + i as f32 * (width + 10.))).abs() < 0.001,
            "{:?}",
            p.rect
        );
        assert_eq!((p.rect.y, p.rect.height), (87., 38.));
    }
}

fn ring(layout: &Layout) -> Ring {
    let Paint::Ring(progress) = keyed(layout, "ring").paint else {
        panic!("expected ring")
    };
    progress
}

#[test]
fn discovery_initial_layout_and_migration() {
    let (_files, mut host) = open("");
    let [spec] = host.plugins() else {
        panic!("expected only the timer plugin")
    };
    assert_eq!(spec.id, "timer");
    assert_eq!(spec.name, "计时器");
    assert_eq!(spec.api, 1);
    assert_eq!(spec.min_host.as_deref(), Some("0.4.2"));
    assert_eq!(spec.author.as_deref(), Some("NodeLane"));
    assert_eq!(
        spec.description.as_deref(),
        Some("常驻倒计时、预设切换、快捷加时与到期提醒")
    );
    assert_eq!(
        spec.settings,
        toml::toml! {
            minutes = 25
            presets = [5, 15, 25, 45]
            step_seconds = 60
            accent = "#FF9F0A"
        }
    );
    assert_eq!(spec.policy.channels.len(), 2);
    assert_eq!(
        spec.policy.channels["timer"],
        ChannelPolicy::DEFAULT_ACTIVITY
    );
    assert_eq!(spec.policy.channels["done"], ChannelPolicy::DEFAULT_ALERT);

    let timer = next_timer(&host);
    preview::check(&host, "timer", "timer", "正在倒计时");
    preview::check(&host, "timer", "done", "计时结束");
    let views = &timer.snapshot.views;
    let expanded = &timer.layout;
    let accent = Color::rgb(0xff9f0a);
    assert_eq!(timer.snapshot.accent, Some(accent));
    assert_eq!(expanded.size, Size::new(380., 144.));
    let compact = layout::compact(views, WIDTH, CompactKind::Single, None, &Monospace);
    let minimal = layout::minimal(views, None, &Monospace);
    let icon = NodeId::Stable(Identity::Key("icon".into()));
    for (layout, slot, frame, glyph_side) in [
        (&minimal, Slot::Minimal, Rect::new(2., 2., 22., 22.), 14.),
        (expanded, Slot::Leading, Rect::new(24., 22., 48., 48.), 20.),
    ] {
        let dial = keyed(layout, "ring");
        assert_eq!((dial.path.slot, dial.rect), (slot, frame));
        let progress = ring(layout);
        assert_eq!((progress.value, progress.color), (0., Some(accent)));
        let glyph = layout
            .primitives
            .iter()
            .find(|p| p.id == icon)
            .expect("Timer symbol");
        assert_eq!(glyph.path.slot, slot);
        assert_eq!(
            (glyph.rect.width, glyph.rect.height),
            (glyph_side, glyph_side)
        );
        assert_eq!(glyph.rect.center(), frame.center());
    }
    assert!(
        compact
            .primitives
            .iter()
            .any(|p| p.id == icon && p.path.slot == Slot::CompactLeading)
    );
    for (layout, slot, style) in [
        (&compact, Slot::CompactTrailing, TextStyle::Metric),
        (expanded, Slot::Center, TextStyle::Kpi),
    ] {
        let left = keyed(layout, "left");
        assert_eq!(left.path.slot, slot);
        let t = text(left);
        assert_eq!(
            (t.content.as_ref(), t.style, t.transition),
            ("25:00", style, Some(ContentTransition::Numeric))
        );
    }
    let anchor = layout::compact(
        views,
        WIDTH,
        CompactKind::Single,
        Some(expanded),
        &Monospace,
    );
    assert!(
        anchor.primitives.is_empty(),
        "both the Timer symbol and left text must migrate"
    );
    assert!(
        layout::minimal(views, Some(expanded), &Monospace)
            .primitives
            .is_empty(),
        "both the ring and Timer symbol must migrate"
    );

    timer.assert_preset("25", "25:00");
    let preset = keyed(expanded, "preset");
    assert_eq!(
        (preset.path.slot, preset.rect),
        (Slot::Trailing, Rect::new(288., 28., 72., 36.))
    );
    for key in ["left", "sub"] {
        let line = keyed(expanded, key);
        assert_eq!((line.path.slot, line.rect.x), (Slot::Center, 88.));
    }
    assert_eq!(button_label(expanded, "add"), "+1 分钟");
    let reset = keyed(expanded, "reset");
    assert!(matches!(&reset.paint, Paint::Button(b) if b.disabled));
    let label = expanded
        .primitives
        .iter()
        .find(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.as_ref() == "重置"))
        .expect("disabled reset label");
    assert_eq!(label.parent_button.as_ref(), Some(&reset.id));
    assert_eq!(text(label).color, Some(Color::TEXT_DISABLED));
    assert_eq!(label.rect.center(), reset.rect.center());
    assert_columns(expanded);
    assert_quiet(&host, "initial full preset");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn presets_wrap_and_hot_settings_change_the_time_controls_and_accent() {
    let (_files, mut host) = open("");
    let mut timer = next_timer(&host);
    for (minutes, time) in [
        ("45", "45:00"),
        ("5", "05:00"),
        ("15", "15:00"),
        ("25", "25:00"),
    ] {
        timer.click(&host, "preset");
        timer = next_timer(&host);
        timer.assert_preset(minutes, time);
    }
    let settings = toml::toml! {
        minutes = 61.25
        presets = [8.3, 3]
        step_seconds = 7
        accent = "#64D2FF"
    };
    timer = update_settings(&mut host, settings);
    let accent = Some(Color::rgb(0x64d2ff));
    assert_eq!(timer.snapshot.accent, accent);
    assert_eq!(ring(&timer.layout).color, accent);
    assert!(
        matches!(&keyed(&timer.layout, "start").paint, Paint::Button(b) if b.enabled() && b.accent == accent)
    );
    assert_eq!(button_label(&timer.layout, "add"), "+7 秒");
    timer.assert_preset("61.25", "1:01:15");
    timer.click(&host, "add");
    let added = next_timer(&host);
    assert_eq!(added.text("left"), "1:01:22");
    // left == total again, but both are now greater than the selected preset.
    assert_eq!(ring(&added.layout).value, 0.);
    assert_columns(&added.layout);
    added.click(&host, "reset");
    timer = next_timer(&host);
    timer.assert_preset("61.25", "1:01:15");
    // 8.3 minutes is 498 seconds, even though the binary product is just above 498.
    for (minutes, time) in [("8.3", "08:18"), ("3", "03:00"), ("8.3", "08:18")] {
        timer.click(&host, "preset");
        timer = next_timer(&host);
        timer.assert_preset(minutes, time);
    }
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn invalid_startup_settings_use_defaults_and_empty_presets_use_minutes() {
    let (_files, mut host) =
        open("minutes = 9223372036854775807\nstep_seconds = {}\npresets = false\naccent = 42");
    let initial = next_timer(&host);
    initial.assert_preset("25", "25:00");
    assert_eq!(button_label(&initial.layout, "add"), "+1 分钟");
    assert_eq!(initial.snapshot.accent, Some(Color::rgb(0xff9f0a)));
    initial.click(&host, "preset");
    next_timer(&host).assert_preset("45", "45:00");

    let fixed = update_settings(
        &mut host,
        toml::toml! {
            minutes = 0
            step_seconds = 1
            presets = []
            accent = "#64D2FF"
        },
    );
    fixed.assert_preset("0", "00:00");
    assert_eq!(button_label(&fixed.layout, "add"), "+1 秒");
    fixed.click(&host, "add");
    let added = next_timer(&host);
    assert_eq!(added.text("left"), "00:01");
    added.click(&host, "preset");
    next_timer(&host).assert_preset("0", "00:00");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn settings_can_publish_the_activity_after_its_first_callback_fails() {
    let files = Fixture::new();
    fs::write(
        files.dir.join("plugins/timer.lua"),
        // 用缺少时间的状态让首次发布的 View 失败。只有顶层已完成，后续 Settings 才能恢复。
        TIMER_SOURCE.replace(
            "publish(preset_state(cfg.minutes))",
            "island.after(0, function() publish({}) end)",
        ),
    )
    .unwrap();
    let mut host = files.start();
    let HostCommand::Alert(error) = receive(&host, Instant::now() + WAIT, "initial publish error")
    else {
        panic!("expected a host error Alert")
    };
    assert_eq!(error.id, ActivityId::new("host", "timer"));
    assert!(host.generation("timer").unwrap().is_active());
    let mut settings = host.plugins()[0].settings.clone();
    settings.insert("minutes".into(), 2.into());
    update_settings(&mut host, settings).assert_preset("2", "02:00");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn large_durations_fit_the_side_slot_and_still_allow_a_one_second_tick() {
    let (_files, mut host) =
        open("minutes = -0.0\npresets = [1000000]\nstep_seconds = 9223372036854775807");
    let zero = next_timer(&host);
    zero.assert_preset("0", "00:00");
    zero.click(&host, "preset");
    let long = next_timer(&host);
    assert_eq!(long.compact_text(), "16666:40:00");
    let ViewKind::VStack(column) = &long.snapshot.views.compact_vertical.as_ref().unwrap().kind
    else {
        panic!("expected vertical timer");
    };
    let rows: Vec<_> = column
        .children
        .iter()
        .filter_map(|v| match &v.kind {
            ViewKind::Text(t) => Some(t.content.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["694", "天", "10", "40", "00"]);
    long.click(&host, "add");
    let added = next_timer(&host);
    // 2^53 - 1 seconds, the largest safe integer in a Lua number.
    assert_eq!(added.compact_text(), "2501999792983:36:31");
    assert!(added.snapshot.views.compact_vertical.is_none());
    added.click(&host, "start");
    let tick = wait_timer(&host, "decrement after a large step", |t| {
        t.compact_text() < added.compact_text()
    });
    assert_eq!(tick.text("sub"), "正在倒计时");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn on_demand_countdown_stays_in_the_dock_and_pause_keeps_the_user_expansion() {
    let (_files, mut host) = open("[plugins.timer.channels.timer]\nresident = 'on_demand'");
    let mut dock = Arbiter::default();
    let now = Duration::ZERO;
    dock.configure("timer".into(), host.plugins()[0].policy.clone(), now);
    let initial = next_timer(&host);
    let id = initial.snapshot.id.clone();
    dock.command(HostCommand::Upsert(initial.snapshot.clone()), now);
    assert!(dock.decision().dock.is_empty());
    dock.click_idle(now);
    dock.click_activity(&id, now);
    initial.click(&host, "start");
    let running = next_timer(&host);
    dock.command(HostCommand::Upsert(running.snapshot.clone()), now);
    assert_eq!(
        dock.decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id.clone()))
    );
    dock.close(now);
    dock.dock_hover(false, now);
    let later = now + ON_DEMAND_LEAVE_DELAY;
    dock.expire(later);
    assert_eq!(dock.decision().dock, [Owner::Activity(id.clone())]);
    assert_eq!(dock.next_deadline(), None);

    dock.dock_hover(true, later);
    dock.click_activity(&id, later);
    running.click(&host, "pause");
    let paused = wait_timer(&host, "pause", |t| t.text("sub") == "已暂停");
    assert!(!paused.snapshot.active);
    dock.command(HostCommand::Upsert(paused.snapshot), later);
    assert_eq!(
        dock.decision().expanded(Anchor::Dock),
        Some(&Owner::Activity(id))
    );
    assert_eq!(dock.next_deadline(), None);
    dock.dock_hover(false, later);
    dock.expire(later + ON_DEMAND_LEAVE_DELAY);
    assert!(dock.decision().dock.is_empty());
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn running_timer_keeps_ticking_through_a_settings_change() {
    let (_files, mut host) = open("minutes = 1\nstep_seconds = 7\naccent = '#64D2FF'");
    next_timer(&host).click(&host, "start");
    let running = next_timer(&host);
    assert_eq!(running.text("sub"), "正在倒计时");

    apply_settings(
        &mut host,
        toml::toml! {
            minutes = 2
            step_seconds = 8
            presets = []
            accent = "#000022"
        },
    );
    let fixed = wait_timer(&host, "updated running Activity", |t| {
        button_label(&t.layout, "add") == "+8 秒"
    });
    assert!(fixed.snapshot.active);
    assert_eq!(fixed.text("sub"), "正在倒计时");
    assert_eq!(fixed.text("preset_val"), "1m");
    assert!(fixed.text("left") <= running.text("left"));
    assert_eq!(ring(&fixed.layout).color, Some(Color::rgb(0x000022)));
    let tick = wait_timer(&host, "tick after the edit", |t| {
        t.text("left") < fixed.text("left")
    });
    tick.click(&host, "preset");
    wait_timer(&host, "updated default preset", |t| {
        t.text("preset_val") == "2m"
    })
    .assert_preset("2", "02:00");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn running_timer_pauses_resumes_adds_and_resets() {
    let (_files, mut host) = open("minutes = 0.25\nstep_seconds = 1");
    let initial = next_timer(&host);
    assert_eq!(initial.text("left"), "00:15");
    let start = Instant::now();
    initial.click(&host, "start");
    let running = next_timer(&host);
    assert_eq!(running.text("sub"), "正在倒计时");
    assert_eq!(button_label(&running.layout, "pause"), "暂停");
    assert_buttons(&running.layout, &["add", "pause", "preset", "reset"]);
    let tick = wait_timer(&host, "a decrement", |t| t.text("left") < "00:15");
    assert!(
        start.elapsed() >= Duration::from_secs(1),
        "first tick arrived early"
    );
    if tick.text("left") == "00:14" {
        wait_timer(&host, "two elapsed seconds", |t| t.text("left") < "00:14");
    }
    tick.click(&host, "pause");
    let paused = wait_timer(&host, "paused Activity", |t| t.text("sub") == "已暂停");
    assert_eq!(
        paused.snapshot.views.compact_leading,
        Some(View::symbol_with("Pause", None, paused.snapshot.accent).key("icon"))
    );
    assert_eq!(button_label(&paused.layout, "resume"), "继续");
    tick.click(&host, "pause");
    let left: u8 = paused
        .text("left")
        .strip_prefix("00:")
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..15).contains(&left));
    let progress = 1. - f32::from(left) / 15.;
    let minimal = layout::minimal(&paused.snapshot.views, None, &Monospace);
    assert!((ring(&paused.layout).value - progress).abs() < 0.00001);
    assert_eq!(ring(&paused.layout), ring(&minimal));
    assert_quiet(&host, "paused");

    paused.click(&host, "add");
    let topped_up = next_timer(&host);
    assert_eq!(topped_up.text("left"), format!("00:{:02}", left + 1));
    let progress = 1. - f32::from(left + 1) / 15.;
    assert!((ring(&topped_up.layout).value - progress).abs() < 0.00001);

    let mut settings = host.plugins()[0].settings.clone();
    settings.insert("minutes".into(), 10.into());
    settings.insert("step_seconds".into(), 60.into());
    let updated = update_settings(&mut host, settings);
    assert_eq!(updated.text("left"), topped_up.text("left"));
    assert_eq!(updated.text("preset_val"), "0.25m");
    assert_eq!(updated.text("sub"), "已暂停");
    assert_eq!(ring(&updated.layout), ring(&topped_up.layout));
    updated.click(&host, "resume");
    let resumed = next_timer(&host);
    assert!(resumed.snapshot.active);
    assert_eq!(resumed.text("sub"), "正在倒计时");
    assert!(resumed.text("left") <= topped_up.text("left"));
    let tick = wait_timer(&host, "decrement after resume", |t| {
        t.text("left") < topped_up.text("left")
    });
    tick.click(&host, "add");
    let added = wait_timer(&host, "one minute added while running", |t| {
        t.text("left").starts_with("01:")
    });
    assert_eq!(added.text("sub"), "正在倒计时");
    added.click(&host, "reset");
    let reset = wait_timer(&host, "reset Activity", |t| {
        t.text("sub") == "0.25 分钟预设"
    });
    reset.assert_preset("0.25", "00:15");
    assert_quiet(&host, "reset while running");

    reset.click(&host, "start");
    let running = next_timer(&host);
    assert_eq!(running.text("sub"), "正在倒计时");
    running.click(&host, "pause");
    let paused = wait_timer(&host, "immediate pause", |t| t.text("sub") == "已暂停");
    paused.click(&host, "add");
    let extended = next_timer(&host);
    assert_eq!(button_label(&extended.layout, "resume"), "继续");
    extended.click(&host, "preset");
    let selected = wait_timer(&host, "new preset", |t| t.text("preset_val") == "5m");
    selected.assert_preset("5", "05:00");
    assert_quiet(&host, "switched preset while running");
    selected.click(&host, "start");
    let ticking = wait_timer(&host, "first tick of the new preset", |t| {
        t.text("left") < "05:00"
    });
    assert_eq!(ticking.text("sub"), "正在倒计时");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

fn wait_done(host: &PluginHost) -> Box<AlertSnapshot> {
    // Expiry publishes two distinct subjects. The outbox can coalesce earlier running updates.
    let deadline = Instant::now() + WAIT;
    let mut pending = false;
    let mut done = None;
    loop {
        match receive(host, deadline, "pending Activity and done Alert") {
            HostCommand::Upsert(snapshot) => {
                let timer = Timer::new(snapshot);
                if timer.text("sub") == "正在倒计时" {
                    assert!(timer.snapshot.active);
                    assert_eq!(button_label(&timer.layout, "pause"), "暂停");
                } else {
                    timer.assert_done("0.05");
                    pending = true;
                }
            }
            HostCommand::Alert(alert) => {
                assert_eq!(alert.id, ActivityId::new("timer", "done"));
                assert_eq!(alert.channel.as_ref(), "done");
                assert_eq!(alert.duration, Some(Duration::from_secs(30)));
                assert_eq!(alert.views.expanded.size, ExpandedSize::S);
                assert!(done.replace(alert).is_none(), "duplicate done Alert");
            }
            other => panic!("unexpected command at expiry: {other:?}"),
        }
        if pending && let Some(alert) = done {
            return alert;
        }
    }
}

#[test]
fn expiry_waits_for_restart_or_acknowledgement_from_the_banner() {
    // In LuaJIT, 0.05 * 60 is exactly three whole seconds.
    let (_files, mut host) = open("minutes = 0.05");
    let timer = next_timer(&host);
    timer.assert_preset("0.05", "00:03");
    timer.click(&host, "start");
    let first = wait_done(&host);
    assert_eq!(first.accent, Some(Color::SEMANTIC_WARNING));
    let layout = expanded(&first.views);
    assert_eq!(layout.size, Size::new(380., 84.));
    let badge = layout
        .primitives
        .iter()
        .find(|p| {
            p.path.slot == Slot::Leading
                && matches!(&p.paint, Paint::Symbol(s) if s.badge.is_some())
        })
        .expect("done badge background");
    assert_eq!(badge.rect, Rect::new(18., 16., 52., 52.));
    let lines: Vec<_> = layout
        .primitives
        .iter()
        .filter(|p| p.path.slot == Slot::Center)
        .map(|p| (text(p).content.as_ref(), p.rect.x))
        .collect();
    assert_eq!(lines, [("计时结束", 82.), ("0.05 分钟预设", 82.)]);
    assert_buttons(&layout, &["again", "dismiss"]);
    assert!(
        layout.primitives.iter().any(
            |p| matches!(&p.paint, Paint::Symbol(s) if Some(s.id) == SymbolId::parse("Dismiss"))
        )
    );
    for (key, x) in [("again", 282.), ("dismiss", 326.)] {
        let button = keyed(&layout, key);
        assert_eq!(button.path.slot, Slot::Trailing);
        assert_eq!(button.rect, Rect::new(x, 24., 36., 36.));
        assert_eq!(button.radius, 18.);
    }
    assert_quiet(&host, "expired with done Alert visible");

    let mut settings = host.plugins()[0].settings.clone();
    settings.insert("accent".into(), "#64D2FF".into());
    settings.insert("minutes".into(), 2.into());
    update_settings(&mut host, settings).assert_done("0.05");
    let HostCommand::Alert(updated) = receive(&host, Instant::now() + WAIT, "updated done Alert")
    else {
        panic!("expected done Alert after changing its Bell color")
    };
    assert_eq!(updated.id, first.id);
    assert!(updated.revision > first.revision);
    assert_eq!(
        updated.views.compact_leading,
        Some(View::symbol_with("Bell", Some(16.), Some(Color::rgb(0x64d2ff))).key("icon"))
    );
    let started = Instant::now();
    click(
        &host,
        Owner::Alert(updated.id.clone()),
        &expanded(&updated.views),
        "again",
    );
    assert_eq!(
        receive(&host, Instant::now() + WAIT, "dismiss after again"),
        HostCommand::Dismiss(first.id.clone())
    );
    let second = wait_done(&host);
    assert_eq!(second.accent, Some(Color::rgb(0x64d2ff)));
    assert!(started.elapsed() >= Duration::from_secs(3));
    assert!(second.revision > updated.revision);
    click(
        &host,
        Owner::Alert(second.id.clone()),
        &expanded(&second.views),
        "dismiss",
    );
    assert_eq!(
        receive(&host, Instant::now() + WAIT, "dismiss"),
        HostCommand::Dismiss(second.id)
    );
    next_timer(&host).assert_preset("0.05", "00:03");
    assert_quiet(&host, "expired and dismissed");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}

#[test]
fn zero_length_round_stays_in_the_on_demand_dock_after_banner_timeout() {
    let (_files, mut host) =
        open("minutes = 0\n[plugins.timer.channels.timer]\nresident = 'on_demand'");
    let mut dock = Arbiter::default();
    let now = Duration::ZERO;
    dock.configure("timer".into(), host.plugins()[0].policy.clone(), now);
    let idle = next_timer(&host);
    idle.assert_preset("0", "00:00");
    idle.click(&host, "start");
    let pending = next_timer(&host);
    pending.assert_done("0");
    dock.command(HostCommand::Upsert(pending.snapshot), now);
    let HostCommand::Alert(done) = receive(&host, Instant::now() + WAIT, "zero-length round")
    else {
        panic!("expected immediate completion")
    };
    dock.command(HostCommand::Alert(done), now);
    let timeout = Duration::from_secs(30);
    assert_eq!(dock.next_deadline(), Some(timeout));
    dock.expire(timeout);
    let Some(Notice::AlertEnded(id, revision, reason)) = dock.drain_notices().next() else {
        panic!("expected banner timeout")
    };
    assert_eq!(reason, AlertEndReason::Timeout);
    assert!(host.route(StageEvent::AlertEnded(id, revision, reason)));
    assert_eq!(dock.decision().expanded(Anchor::Dock), None);
    assert_eq!(
        dock.decision().dock,
        [Owner::Activity(idle.snapshot.id.clone())]
    );
    assert_eq!(dock.next_deadline(), None);

    // 过期前的按钮事件和设置变化都不能替用户确认。
    idle.click(&host, "preset");
    let mut settings = host.plugins()[0].settings.clone();
    settings.insert("accent".into(), "#64D2FF".into());
    let pending = update_settings(&mut host, settings);
    pending.assert_done("0");
    assert_quiet(&host, "done Alert already timed out");
    pending.click(&host, "dismiss");
    let reset = next_timer(&host);
    reset.assert_preset("0", "00:00");
    dock.command(HostCommand::Upsert(reset.snapshot.clone()), timeout);
    assert!(dock.decision().dock.is_empty());

    reset.click(&host, "start");
    let expired = next_timer(&host);
    let HostCommand::Alert(pending) = receive(&host, Instant::now() + WAIT, "next round") else {
        panic!("expected a new reminder");
    };
    expired.click(&host, "dismiss");
    assert_eq!(
        receive(&host, Instant::now() + WAIT, "retire old round"),
        HostCommand::Dismiss(pending.id.clone())
    );
    next_timer(&host).click(&host, "preset");
    next_timer(&host).assert_preset("5", "05:00");
    click(
        &host,
        Owner::Alert(pending.id.clone()),
        &expanded(&pending.views),
        "again",
    );
    assert_quiet(&host, "late restart after selecting another preset");
    assert_eq!(host.unload("timer"), UnloadResult::Exited);
}
