//! Run the distributed media plugin in its own VM and lay out its published Views.
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code, reason = "各插件只使用共享夹具中的部分操作")]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    Stage,
    activity::{ActivityId, ActivitySnapshot, HostCommand, Presentation},
    arbiter::Owner,
    geometry::Viewport,
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Primitive, Slot},
    stage::{Gesture, Input, NavigationKey, StageEvent},
    view::{Color, Rect, ScrollMode, SeriesKind, Size, SymbolId, TextScroll},
};
use island_script::{PluginEvent, PluginHost, SettingsUpdate, UnloadResult};
use std::{
    fs,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use support::{Fixture, Gate};
use windows::{Win32::System::LibraryLoader::GetModuleHandleW, core::HSTRING};

const DEFAULT_ACCENT: Color = Color::rgb(0xFFAD89);
const MODULES: [&str; 2] = ["media", "json"];

fn plugin_files(modules: &[&str]) -> Fixture {
    let files = Fixture::new();
    let dir = files.dir.join("plugins/media");
    fs::create_dir_all(dir.join("island")).unwrap();
    static DLLS: OnceLock<PathBuf> = OnceLock::new();
    let dlls = DLLS.get_or_init(|| cdylib::build(&MODULES, false));
    for name in modules {
        fs::copy(
            dlls.join(format!("island_{name}.dll")),
            dir.join(format!("island/{name}.dll")),
        )
        .unwrap();
    }
    for file in fs::read_dir("../../plugins/media").unwrap() {
        let file = file.unwrap();
        if file.path().extension().is_some_and(|ext| ext == "lua") {
            fs::copy(file.path(), dir.join(file.file_name())).unwrap();
        }
    }
    fs::create_dir(dir.join("media.store")).unwrap();
    for asset in ["icon.png", "coast.jpg"] {
        fs::copy(
            format!("../../plugins/media/assets/{asset}"),
            dir.join("media.store").join(asset),
        )
        .unwrap();
    }
    files
}

#[test]
#[ignore = "只读验证 QQ 音乐当前曲目，屏蔽系统缩略图后从 QQ 曲库补图"]
fn live_qq_cover_without_a_system_thumbnail() {
    let files = plugin_files(&MODULES);
    let dir = files.dir.join("plugins/media");
    let entry = dir.join("init.lua");
    let script = fs::read_to_string(&entry).unwrap().replace(
        "local s, err = media.current()",
        r#"local s, err = media.current()
        assert(s and s.app_id == "Tencent.QQMusic" and not s.is_video)
        s.cover = nil"#,
    );
    fs::write(entry, script).unwrap();
    let mut host = files.start();
    let first = upsert(host.recv_timeout(Duration::from_secs(10)).unwrap());
    primitive(&compact(&first, None), "cover_icon");
    let start = Instant::now();
    assert!(host.send(
        "media",
        PluginEvent::Presentation("playback".into(), Some(Presentation::Compact))
    ));
    loop {
        let remaining = Duration::from_secs(12)
            .checked_sub(start.elapsed())
            .unwrap();
        let snapshot = upsert(host.recv_timeout(remaining).unwrap());
        if compact(&snapshot, None)
            .primitives
            .iter()
            .any(|p| matches!(p.paint, Paint::Image(..)))
        {
            assert_cover(&expanded(&snapshot), true);
            eprintln!("QQ Music: cover and background in {:?}", start.elapsed());
            break;
        }
    }
    assert_eq!(host.unload("media"), UnloadResult::Exited);
}

#[test]
fn original_plugin_loads_and_releases_the_distributed_dlls() {
    let files = plugin_files(&MODULES);
    // 入口返回后再发布就绪标记，无媒体会话时也能校验真实模块的加载和卸载。
    let entry = files.dir.join("plugins/media");
    let init = entry.join("init.lua");
    let mut script = fs::read_to_string(&init).unwrap();
    script.push_str("\nisland.activity { id = 'fixture-ready', channel = 'playback' }\n");
    fs::write(init, script).unwrap();
    let loaded = |name: &str| {
        let dll = HSTRING::from(entry.join(format!("island/{name}.dll")).as_path());
        // SAFETY: Query by absolute path without taking or releasing a loader reference.
        unsafe { GetModuleHandleW(&dll) }.is_ok()
    };
    let mut host = files.start();
    let deadline = Instant::now() + Duration::from_secs(10);
    let check_output = |command| match command {
        HostCommand::Upsert(s) => assert_eq!(s.id, playback_id()),
        HostCommand::End(id) => assert_eq!(id, playback_id()),
        other => panic!("unexpected command during startup: {other:?}"),
    };
    loop {
        let command = host
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("the distributed plugin did not finish starting");
        if matches!(&command, HostCommand::Upsert(s) if s.id == ActivityId::new("media", "fixture-ready"))
        {
            break;
        }
        check_output(command);
    }
    for name in MODULES {
        assert!(loaded(name), "未加载随包的 {name}.dll");
    }
    host.drain().into_iter().for_each(check_output);
    assert_eq!(host.unload("media"), UnloadResult::Exited);
    for name in MODULES {
        assert!(!loaded(name), "卸载后仍持有 {name}.dll");
    }
    for command in host.drain() {
        assert!(matches!(command, HostCommand::End(_)), "{command:?}");
    }
}

// Only this temporary package.path module differs from the distribution. The watch
// posts through island.h. Virtual time dispatches the original timer callback on
// the real plugin thread, independently of the test runner's scheduling latency.
const MEDIA_MODULE: &str = r##"
local ffi = require "ffi"
ffi.cdef [[
    typedef struct {
        uint32_t abi_version, size;
        int (*post)(uint64_t, const char *, const char *, size_t);
    } FixtureApiPrefix;
    int SetEvent(void *);
    uint32_t WaitForSingleObject(void *, uint32_t);
]]
local api = ffi.cast("const FixtureApiPrefix *", island.native_api())
local handle = island.native_handle()
local function post(event, data) assert(api.post(handle, event, data, data and #data or 0) == 0) end
local function record(line)
    local file = assert(io.open(island.native("fixture.log"), "ab"))
    assert(file:write(line, "\n"))
    assert(file:close())
end

island.on("fixture.sync", function() post("fixture.ack") end)
island.on("fixture.ack", function()
    assert(ffi.C.SetEvent(ffi.cast("void *", GATE_HANDLE)) ~= 0)
end)
local warn = island.log.warn
island.log.warn = function(...)
    local args = {}
    for i = 1, select("#", ...) do args[i] = tostring(select(i, ...)) end
    record("warn " .. table.concat(args, " "))
    return warn(...)
end
if VIRTUAL_CLOCK then
    -- 单调时钟和定时器共用时间源；延迟派发时合并错过的采样，不补发多帧波形。
    local now, timers = 0, {}
    local function timer(ms, callback, repeating)
        local sub = { due = now + ms, run = callback, period = repeating and ms }
        timers[#timers + 1] = sub
        if repeating then record("every " .. ms) end
        function sub:cancel()
            if self.run and repeating then record("cancel") end
            self.run = nil
        end
        return sub
    end
    island.every = function(ms, fn) return timer(ms, fn, true) end
    island.after = function(ms, fn) return timer(ms, fn, false) end
    -- 虚拟时间只替换计时与回调派发，进度值仍交由宿主创建、检查和排版。
    local clock = island.clock
    island.clock = function(opts)
        local start, rate = now, opts.rate or 1
        local function position() return opts.position_ms + (now - start) * rate end
        return {
            now_ms = position,
            at = function(_, target, fn)
                assert(rate > 0)
                return island.after((target - position()) / rate, fn)
            end,
            progress = function(_, from, to)
                return clock {position_ms=position(), rate=rate}:progress(from, to)
            end,
        }
    end
    island.on("fixture.advance", function(delta)
        now = now + tonumber(delta)
        local pending = timers
        timers = {}
        for _, t in ipairs(pending) do
            if t.run and now >= t.due then
                local run = t.run
                if t.period then t.due = now + t.period else t:cancel() end
                run()
            end
            if t.run then timers[#timers + 1] = t end
        end
    end)
end

-- A 1 x 1 opaque red RGBA PNG.
local png = string.char(
    137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,
    31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,248,207,192,240,31,0,5,0,1,
    255,137,153,61,29,0,0,0,0,73,69,78,68,174,66,96,130)
local pending, late, lyric, stale
package.loaded["island.http"] = { request_async = function(opts, done)
    if opts.url:match("^https://music%.163%.com/api/song/lyric%?id=%d+&") then
        assert(not lyric and not opts.follow_redirects)
        record("direct " .. opts.url)
        lyric = done
        if not VIRTUAL_CLOCK then post("fixture.lyric", "{}") end
        return function()
            record("cancel direct")
            stale, lyric = done, nil
        end
    end
    assert(not pending and not opts.follow_redirects)
    record("fetch " .. opts.url)
    pending = done
    return function()
        record("cancel cover")
        late, pending = done, nil
    end
end }
island.on("fixture.lyric", function(body)
    if body == "late" then
        return assert(stale)({status=200, body='{"lrc":{"lyric":"[00:00]已取消"}}'})
    end
    local done = assert(lyric)
    lyric = nil
    done({status=200, body=body})
end)
island.on("fixture.cover", function(kind)
    if kind == "late" then return late({ status = 200, body = png }) end
    local done = assert(pending)
    pending = nil
    done({ status = 200, body = kind == "png" and png or kind })
end)
local scenario, position, watched = "INITIAL_SESSION", 64, nil
local hold_like
island.on("fixture.hold_like", function(handle) hold_like = ffi.cast("void *", tonumber(handle)) end)
-- 便携版授权在插件自己的 VM 内模拟，不修改测试进程或依赖本机安装。
local getenv = os.getenv
os.getenv = function(key)
    if key == "ISLAND_CLOUDMUSIC_DIR" then return scenario == "portable" and "D:\\Music" or nil end
    return getenv(key)
end
island.on("fixture.session", function(name)
    scenario = name
    position = name == "last" and 124.25 or 64
    if watched and scenario ~= "before-event" and scenario ~= "session-before-event" then post(watched) end
end)
island.on("fixture.position", function(value) position = assert(tonumber(value)) end)

local media = {}
local device, volume, peak = "speakers", 0.6, 0
local bands, listening
island.on("fixture.device", function(id) device = id end)
island.on("fixture.peak", function(v) peak = tonumber(v) end)
island.on("fixture.bands", function(v)
    bands = v == "bass" and {1, .8, .5, .3, .2, .1, 0} or {0, .1, .2, .3, .5, .8, 1}
end)
island.on("fixture.volume", function(v) volume = tonumber(v) end)
function media.output(analyze)
    if analyze ~= nil and analyze ~= listening then
        listening = analyze
        record("spectrum " .. tostring(analyze))
    end
    if device == "absent" then return nil, "no audio" end
    return { id = device, volume = volume, peak = peak, bands = analyze and bands }
end
function media.set_volume(id, value)
    if id ~= device then return nil, "audio output changed" end
    record("volume " .. value)
    volume = value
    return media.output()
end
function media.lyrics(s, event, online)
    if s and s.supports_local_lyrics then record("soda online " .. tostring(online)) end
    record(s and ("lookup " .. event .. " " .. s.title) or "cancel lookup")
    if s and s.netease_id and not VIRTUAL_CLOCK then
        post(event, "[01:00]这是一句需要水平滚动才能显示完整的歌词\n[01:30]结尾")
    end
    return true
end
function media.watch(event)
    watched = event or "island.media"
    record("watch " .. watched)
    post(watched)
    return {cancel = function()
        watched = nil
        record("unwatch")
    end}
end
function media.current()
    if scenario == "absent" then return nil end
    if scenario == "error" then return nil, "fixture media read failed" end
    local playing = scenario ~= "paused" and scenario ~= "closed" and scenario ~= "toggle-paused" and scenario ~= "seek-paused"
    local unnamed = scenario == "untitled" or scenario == "album_only"
    local other = scenario == "before-event" or scenario == "other-player"
    local art = scenario:match("^art:(%d+)$") or scenario == "portable" and "42"
    local cloud = scenario:match("^local:(.+)$")
    local id = scenario:match("^netease:(%d+)$") or scenario == "portable" and "42"
        or (cloud or scenario == "liked" or scenario == "smtc-netease") and "123"
        or scenario == "id-only" and "43" or nil
    local standalone = id ~= nil and scenario ~= "smtc-netease"
    local qq = scenario:match("^qq:(.+)$")
    local soda = scenario:match("^soda:(.+)$")
    local live = soda and soda:match("^live:(.+)$")
    local kind = qq or soda or cloud or scenario
    local supports_like = standalone or (qq ~= nil or soda ~= nil) and kind ~= "video"
    local can_like = supports_like and kind ~= "no-like" and kind ~= "readonly" and kind ~= "pending-like"
    local liked
    if kind == "pending-like" then
        liked = false
    elseif can_like and (qq or soda or id == "123") then
        liked = kind == "liked" or kind == "liked-resumed"
    end
    local cover = (qq and not qq:match("^missing") or scenario == "png") and png or (scenario == "corrupt" and "bad PNG" or nil)
    if scenario:match("^large:") then
        local file = assert(io.open(island.native("cover.bmp"), "rb"))
        cover = file:read("*a")
        file:close()
    end
    return {
        title = art and "海岸线（巡演现场特别纪念版）" or unnamed and "" or (scenario == "pending" and "新歌")
            or kind:match("^missing:(.+)$") or kind:match("^track:(.+)$") or scenario:match("^large:(.+)$") or "夜航",
        artist = unnamed and "" or scenario == "id-only" and "  " or "林声", album = scenario == "untitled" and "" or "潮汐",
        app_id = soda and "汽水音乐" or qq and ((qq == "no-like" or qq == "liked" or qq == "unliked") and [[C:\Music\QQMusic.EXE]] or "Tencent.QQMusic")
            or (id or scenario == "buffering") and "cloudmusic.exe"
            or (other and "player.b" or "player.a"), playing = playing,
        supports_local_lyrics = soda ~= nil and kind ~= "video", lyric_line = live,
        netease_id = id, is_local_session = standalone, supports_like = supports_like,
        can_like = can_like, liked = liked,
        like_error = scenario == "soda:failed" and "media target changed" or nil,
        playback_rate = playing and scenario ~= "buffering" and (scenario == "double" and 2 or 1) or 0,
        session_id = other and "b" or ((scenario == "session-before-event" or scenario == "other-session"
            or kind == "liked-resumed" or scenario == "qq:readonly") and "c" or "a"),
        status = scenario == "changing" and "changing" or (playing and "playing" or (scenario == "closed" and "closed" or "paused")),
        is_video = kind == "video",
        cover = id and not art and png or cover,
        cover_url = art and ("https://covers.example/" .. art .. ".jpg"),
        position = position, duration = tonumber(scenario:match("^duration:(%d+)$"))
            or ((live or scenario == "live" or scenario == "pending") and 0 or (scenario == "last" and 125.5 or 125)),
        can_play = scenario ~= "toggle-paused", can_pause = scenario ~= "no_toggle" and scenario ~= "toggle-only",
        can_toggle = scenario ~= "no_toggle" and scenario ~= "paused",
        can_previous = scenario ~= "no_previous", can_next = scenario ~= "no_next",
        can_seek = kind == "seekable" or scenario == "seek-denied" or scenario == "seek-paused"
            or scenario == "track:新歌",
    }
end
for _, name in ipairs({"previous", "toggle", "next", "play", "pause", "seek", "like"}) do
    media[name] = function(target, seconds)
        local current = media.current()
        if current.session_id ~= target.session_id or current.app_id ~= target.app_id or current.title ~= target.title or current.status ~= target.status
            or current.netease_id ~= (target.netease_id or nil) then
            return false, "media target changed"
        end
        if name == "like" then assert(current.can_like and current.liked == target.liked) end
        record("control " .. name)
        if name == "like" and hold_like then
            assert(ffi.C.WaitForSingleObject(hold_like, 5000) == 0)
            hold_like = nil
        end
        if scenario == "declined" or scenario == "seek-denied" or scenario:match(":like%-denied$") then
            return false, "command declined"
        end
        if name == "seek" then
            assert(current.can_seek)
            position = seconds
            record("seek " .. seconds)
        end
        return true
    end
end
return media
"##;

struct Playback {
    host: PluginHost,
    files: Fixture,
    ack: Gate,
}

enum Clock {
    Virtual,
    Host,
}

impl Playback {
    fn start() -> Self {
        let playback = Self::with_session("absent", Clock::Virtual, "");
        assert_eq!(playback.host.try_recv(), None, "absent session at startup");
        playback
    }

    fn with_session(initial: &str, clock: Clock, config: &str) -> Self {
        let files = plugin_files(&["json"]);
        fs::write(files.dir.join("config.toml"), config).unwrap();
        let module = files.dir.join("plugins/media/island");
        let ack = Gate::new();
        fs::write(
            module.join("media.lua"),
            MEDIA_MODULE
                .replace("GATE_HANDLE", &ack.raw().to_string())
                .replace("INITIAL_SESSION", initial)
                .replace(
                    "VIRTUAL_CLOCK",
                    match clock {
                        Clock::Virtual => "true",
                        Clock::Host => "false",
                    },
                ),
        )
        .unwrap();
        fs::write(files.dir.join("plugins/media/fixture.log"), "").unwrap();
        let playback = Self {
            host: files.start(),
            files,
            ack,
        };
        playback.sync();
        playback
    }

    fn send(&self, event: &str, payload: Option<&str>) {
        assert!(self.host.send(
            "media",
            PluginEvent::Custom {
                name: event.into(),
                payload: payload.map(|s| s.as_bytes().to_vec()),
            }
        ));
    }

    fn sync(&self) {
        // If a fixture command itself posted island.media, its callbacks precede the ack.
        self.send("fixture.sync", None);
        self.ack.wait();
    }

    fn session(&self, scenario: &str) {
        self.send("fixture.session", Some(scenario));
        self.sync();
    }

    fn present(&self, presentation: Option<Presentation>) {
        assert!(self.host.send(
            "media",
            PluginEvent::Presentation("playback".into(), presentation)
        ));
        self.sync();
    }

    fn click(&self, layout: &Layout, key: &str) {
        self.queue_click(layout, key);
        self.sync();
    }

    fn queue_click(&self, layout: &Layout, key: &str) {
        let button = primitive(layout, key);
        assert!(matches!(button.paint, Paint::Button(_)), "{key}");
        assert!(self.host.route(StageEvent::Click {
            serial: 1,
            owner: Owner::Activity(playback_id()),
            node: button.id.clone(),
            path: button.path.clone(),
            toggle: None,
        }));
    }

    fn slide(&self, layout: &Layout, key: &str, value: f32) {
        let bar = primitive(layout, key);
        assert!(matches!(bar.paint, Paint::Slider(_)));
        assert!(self.host.route(StageEvent::SliderCommit {
            serial: 1,
            owner: Owner::Activity(playback_id()),
            node: bar.id.clone(),
            path: bar.path.clone(),
            value,
        }));
        self.sync();
    }

    fn settings(&mut self, accent: impl Into<toml::Value>, show_progress: impl Into<toml::Value>) {
        let mut settings = self.host.plugins()[0].settings.clone();
        settings.insert("accent".into(), accent.into());
        settings.insert("show_progress".into(), show_progress.into());
        self.apply(settings);
    }

    fn apply(&mut self, settings: toml::Table) {
        // SAFETY: The original entry and its test-local modules remain trusted on reload.
        let result = unsafe { self.host.update_settings("media", settings, None) }.unwrap();
        assert_eq!(
            result,
            SettingsUpdate::Applied,
            "Settings must apply to the live generation"
        );
        self.sync();
    }

    fn advance(&self, millis: u32) {
        self.send("fixture.advance", Some(&millis.to_string()));
        self.sync();
    }

    fn second(&self) {
        self.advance(1000);
    }

    fn snapshot(&self) -> ActivitySnapshot {
        let [command] = self.host.drain().try_into().expect("one playback command");
        upsert(command)
    }

    fn trace(&self) -> String {
        fs::read_to_string(self.files.dir.join("plugins/media/fixture.log")).unwrap()
    }

    fn assert_timers(&self, expected: usize) {
        let trace = self.trace();
        let mut active = 0;
        for line in trace.lines() {
            if let Some(period) = line.strip_prefix("every ") {
                assert!(matches!(period, "60" | "500"), "{trace}");
                assert_eq!(active, 0, "overlapping timers:\n{trace}");
                active += 1;
            } else if line == "cancel" {
                assert_eq!(active, 1, "{trace}");
                active -= 1;
            }
        }
        assert_eq!(active, expected, "{trace}");
    }

    fn drain_transition(&self) {
        // A Presentation or Settings change can publish an immediate playback snapshot.
        for command in self.host.drain() {
            upsert(command);
        }
    }

    fn assert_quiet(&self) {
        self.assert_timers(0);
        self.assert_no_updates();
    }

    fn assert_no_updates(&self) {
        self.drain_transition();
        for _ in 0..3 {
            self.second();
            assert_eq!(self.host.try_recv(), None);
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        // Join before the borrowed Win32 event and temporary module go out of scope.
        self.host.unload("media");
    }
}

fn playback_id() -> ActivityId {
    ActivityId::new("media", "playback")
}

fn upsert(command: HostCommand) -> ActivitySnapshot {
    let HostCommand::Upsert(s) = command else {
        panic!("expected playback Upsert, got {command:?}")
    };
    assert_eq!(s.id, playback_id());
    assert_eq!((&*s.channel, s.priority), ("playback", 70));
    *s
}

fn compact(s: &ActivitySnapshot, expanded: Option<&Layout>) -> Layout {
    layout::compact(&s.views, 1280., CompactKind::Single, expanded, &Monospace)
}

fn expanded(s: &ActivitySnapshot) -> Layout {
    layout::expanded(&s.views, s.views.expanded.size, 1280., &Monospace)
}

fn primitive<'a>(layout: &'a Layout, key: &str) -> &'a Primitive {
    let id = NodeId::Stable(Identity::Key(key.into()));
    layout
        .primitives
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("missing Key {key}"))
}

fn button_icon<'a>(layout: &'a Layout, key: &str) -> &'a Primitive {
    let button = primitive(layout, key);
    layout
        .primitives
        .iter()
        .find(|p| {
            p.parent_button.as_ref() == Some(&button.id) && matches!(p.paint, Paint::Symbol(_))
        })
        .unwrap_or_else(|| panic!("missing icon for {key}"))
}

fn assert_heart(layout: &Layout, key: &str, action: &str, enabled: bool) {
    assert!(
        matches!(&primitive(layout, key).paint, Paint::Button(b)
        if b.disabled != enabled && b.accessible_name.as_deref() == Some(action)),
        "{key}: {action}"
    );
    let icon = if action == "取消喜欢" {
        "HeartFill"
    } else {
        "Heart"
    };
    assert!(
        matches!(&button_icon(layout, key).paint, Paint::Symbol(s)
        if Some(s.id) == SymbolId::parse(icon)),
        "{key}: {icon}"
    );
}

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.001,
        "expected {expected}, got {actual}"
    );
}

fn has_text(layout: &Layout, content: &str) -> bool {
    layout
        .primitives
        .iter()
        .any(|p| matches!(&p.paint, Paint::Text(run) if run.text.content.as_ref() == content))
}

fn progress(layout: &Layout) -> Option<f32> {
    layout
        .primitives
        .iter()
        .find_map(|p| match (&p.id, &p.paint) {
            (NodeId::Stable(Identity::Key(k)), Paint::Progress(value) | Paint::Slider(value))
                if k.0.as_ref() == "bar" || k.0.ends_with(":seek") =>
            {
                Some(value.value)
            }
            _ => None,
        })
}

fn assert_timeline(layout: &Layout, elapsed: u32, total: u32) {
    assert_eq!(layout.size, Size::new(480., 260.));
    for (prefix, seconds) in [("", elapsed), ("-", total - elapsed)] {
        assert!(
            has_text(
                layout,
                &format!("{prefix}{}:{:02}", seconds / 60, seconds % 60)
            ),
            "missing timestamp for {seconds} seconds"
        );
    }
    near(
        progress(layout).expect("visible progress"),
        elapsed as f32 / total as f32,
    );
}

fn assert_folded(snapshot: &ActivitySnapshot, can_expand_details: bool) -> Layout {
    let layout = expanded(snapshot);
    assert_eq!(layout.size, Size::new(380., 144.));
    assert_eq!(progress(&layout), None);
    assert!(compact(snapshot, Some(&layout)).primitives.is_empty());
    let toggle = NodeId::Stable(Identity::Key("expand".into()));
    assert_eq!(
        layout.primitives.iter().any(|p| p.id == toggle),
        can_expand_details
    );
    layout
}

fn assert_cover(layout: &Layout, themed: bool) {
    assert!(matches!(primitive(layout, "cover").paint, Paint::Image(..)));
    let background = layout
        .primitives
        .iter()
        .find(|p| p.path.slot == Slot::Background);
    assert_eq!(background.is_some(), themed);
    if let Some(image) = background {
        assert!(matches!(image.paint, Paint::Image(..)));
    }
}

#[test]
fn playback_can_request_visibility_even_while_hidden() {
    let mut p = Playback::with_session("plain", Clock::Virtual, "");
    assert!(!p.snapshot().prevent_auto_hide);
    let mut settings = p.host.plugins()[0].settings.clone();
    settings.insert("prevent_auto_hide".into(), true.into());
    p.apply(settings.clone());
    assert!(p.snapshot().prevent_auto_hide);

    p.present(Some(Presentation::Compact));
    p.session("paused");
    assert!(!p.snapshot().prevent_auto_hide);
    p.present(None);
    p.session("plain");
    assert!(p.snapshot().prevent_auto_hide);
    settings.insert("prevent_auto_hide".into(), false.into());
    p.apply(settings);
    assert!(!p.snapshot().prevent_auto_hide);
}

#[test]
fn album_images_follow_the_current_source_and_ignore_late_replies() {
    let p = Playback::start();
    let has_cover = || {
        let snapshot = p.snapshot();
        let single = compact(&snapshot, None);
        let image = |p: &Primitive| matches!(p.paint, Paint::Image(..));
        let cover = single.primitives.iter().find(|p| image(p));
        assert_eq!(
            cover.is_some(),
            expanded(&snapshot).primitives.iter().any(image)
        );
        if let Some(cover) = cover {
            let rect = cover.rect;
            assert_eq!((rect.width, rect.height), (20., 20.), "长歌名不能压扁封面");
        }
        cover.is_some()
    };
    let reply = |kind| {
        p.send("fixture.cover", Some(kind));
        p.sync();
    };
    p.session("art:1");
    assert!(!has_cover());
    assert!(!p.trace().contains("fetch "), "隐藏时无需补图");
    p.present(Some(Presentation::Compact));
    assert!(!has_cover());
    p.session("art:2");
    assert!(!has_cover());
    reply("late");
    assert!(p.host.try_recv().is_none());
    reply("png");
    assert!(has_cover());
    p.session("art:2");
    assert!(has_cover());
    p.session("art:3");
    assert!(!has_cover());
    reply("bad");
    p.session("art:3");
    assert!(!has_cover());
    assert_eq!(p.trace().matches("fetch ").count(), 3);
    p.advance(5000);
    p.session("art:3");
    assert!(!has_cover());
    p.session("png");
    assert!(has_cover());
    reply("late");
    assert!(p.host.try_recv().is_none());
    assert_eq!(p.trace().matches("fetch ").count(), 4);
    assert_eq!(p.trace().matches("cancel cover").count(), 2);
}

const QQ_CATALOG: &str = r#"{"code":0,"data":{"song":{"list":[
    {"songname":"夜航","singer":[{"name":"林声"}],"albumname":"现场","interval":125,"albummid":"00000000000001"},
    {"songname":"夜航","singer":[{"name":"其他"}],"albumname":"潮汐","interval":125,"albummid":"00000000000002"},
    {"songname":"夜航","singer":[{"name":"林声"}],"albumname":"潮汐","interval":165,"albummid":"00000000000003"},
    {"songname":"夜航","singer":[{"name":"林声"}],"albumname":"潮汐","interval":125,"albummid":"../invalid.jpg"},
    {"songname":"夜航","singer":[{"name":"林声"}],"albumname":"潮汐","interval":124,"albummid":"001FakeAlbumId"}
]}}}"#;

#[test]
fn qq_keeps_art_across_empty_updates_and_matches_only_the_current_song() {
    let p = Playback::with_session("qq:missing", Clock::Virtual, "");
    p.advance(1000);
    assert!(!p.trace().contains("fetch "), "隐藏时不查询");
    p.present(Some(Presentation::Compact));
    p.advance(200);
    p.session("qq:seekable");
    assert_cover(&expanded(&p.snapshot()), true);
    // 同曲刷新一度没有缩略图；不清空图片，也不重新联网。
    p.session("qq:missing");
    p.advance(1000);
    assert_cover(&expanded(&p.snapshot()), true);
    assert!(!p.trace().contains("fetch "));

    p.session("qq:missing:旧曲");
    p.advance(300);
    p.session("qq:missing:夜航");
    primitive(&compact(&p.snapshot(), None), "cover_icon");
    p.advance(600);
    assert_eq!(p.trace().matches("fetch ").count(), 1);
    assert!(
        p.trace()
            .contains("w=%E6%9E%97%E5%A3%B0%20%E5%A4%9C%E8%88%AA&p=1&n=10")
    );
    p.send("fixture.cover", Some(QQ_CATALOG));
    p.sync();
    assert!(
        p.trace().contains(
            "fetch https://y.gtimg.cn/music/photo_new/T002R300x300M000001FakeAlbumId.jpg"
        )
    );
    p.send("fixture.cover", Some("png"));
    p.sync();
    assert_cover(&expanded(&p.snapshot()), true);
    p.session("qq:missing");
    p.advance(1000);
    assert_cover(&expanded(&p.snapshot()), true);
    assert_eq!(p.trace().matches("fetch ").count(), 2);

    // 同歌手、同专辑的下一首不能沿用旧封面或接受上一首的匹配结果。
    p.session("qq:missing:新歌");
    p.advance(600);
    p.send("fixture.cover", Some(QQ_CATALOG));
    p.sync();
    p.session("qq:missing:新歌");
    p.advance(1000);
    primitive(&compact(&p.snapshot(), None), "cover_icon");
    assert_eq!(p.trace().matches("fetch ").count(), 3);
}

#[test]
fn qq_discards_pending_art_on_system_cover_track_or_permission_changes() {
    let mut p = Playback::with_session("qq:missing", Clock::Virtual, "");
    p.present(Some(Presentation::Compact));
    p.advance(600);
    p.send("fixture.cover", Some(QQ_CATALOG));
    p.sync();
    p.session("qq:seekable");
    assert_cover(&expanded(&p.snapshot()), true);
    p.send("fixture.cover", Some("late"));
    p.sync();
    assert!(p.host.try_recv().is_none());
    p.session("qq:missing:下一首");
    p.advance(600);
    p.session("qq:missing");
    p.advance(600);
    let mut settings = p.host.plugins()[0].settings.clone();
    settings.insert("online_lyrics".into(), false.into());
    p.apply(settings);
    p.send("fixture.cover", Some("late"));
    p.sync();
    p.advance(1000);
    primitive(&compact(&p.snapshot(), None), "cover_icon");
    let trace = p.trace();
    assert_eq!(trace.matches("cancel cover").count(), 3);
    assert_eq!(trace.matches("fetch ").count(), 4);
}

#[test]
fn portable_cover_requires_both_opt_ins_and_cancels_in_flight_downloads() {
    let mut p = Playback::with_session("portable", Clock::Virtual, "");
    p.present(Some(Presentation::Compact));
    let mut settings = p.host.plugins()[0].settings.clone();
    assert_eq!(p.trace().matches("fetch ").count(), 1);
    for (lyrics, theme) in [(false, true), (false, false), (true, false)] {
        settings.insert("online_lyrics".into(), lyrics.into());
        settings.insert("cover_theme".into(), theme.into());
        p.apply(settings.clone());
        p.send("fixture.cover", Some("late"));
        p.sync();
        assert!(
            !compact(&p.snapshot(), None)
                .primitives
                .iter()
                .any(|p| matches!(p.paint, Paint::Image(..)))
        );
    }
    assert_eq!(p.trace().matches("cancel cover").count(), 1);
    assert_eq!(p.trace().matches("fetch ").count(), 1);
    settings.insert("cover_theme".into(), true.into());
    p.apply(settings);
    assert_eq!(p.trace().matches("fetch ").count(), 2);
}

#[test]
fn successive_large_covers_fit_the_host_image_budget() {
    let p = Playback::start();
    // 两张 4000×4000 的单色 BMP，换曲动画中上一张的滤镜纹理仍由宿主持有。
    let mut bmp = vec![0; 62 + 500 * 4000];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&2_000_062u32.to_le_bytes());
    bmp[10] = 62;
    bmp[14] = 40;
    bmp[18..22].copy_from_slice(&4000u32.to_le_bytes());
    bmp[22..26].copy_from_slice(&4000u32.to_le_bytes());
    bmp[26] = 1;
    bmp[28] = 1;
    let mut play = |title: &str, channel: usize| {
        bmp[54..58].fill(0);
        bmp[54 + channel] = 255;
        fs::write(p.files.dir.join("plugins/media/cover.bmp"), &bmp).unwrap();
        p.session(title);
        expanded(&p.snapshot())
    };
    let first = play("large:蓝", 0);
    let second = play("large:红", 2);
    for (view, channel) in [(first, 0), (second, 2)] {
        assert!(view.primitives.iter().any(|p| {
            p.path.slot == Slot::Background
                && matches!(&p.paint, Paint::Image(i, _)
                if i.natural == (4000, 4000) && i.bgra[channel] > i.bgra[2 - channel])
        }));
    }
}

#[test]
fn scrolling_text_normalizes_hard_breaks_without_changing_the_control_target() {
    let p = Playback::start();
    p.session("track:甲\r\n乙\u{000b}丙\u{000c}丁\u{85}戊\u{2028}己\u{2029}庚");
    p.present(Some(Presentation::Expanded));
    let layout = expanded(&p.snapshot());
    assert!(
        matches!(&primitive(&layout, "title").paint, Paint::Text(run)
        if run.text.content.as_ref() == "甲 乙 丙 丁 戊 己 庚"
        && matches!(run.text.scroll, Some(TextScroll::Auto { mode: ScrollMode::Bounce, .. })))
    );
    p.click(&layout, "1:pause");
    assert!(p.trace().contains("control pause"));
}

#[test]
fn compact_lyrics_follow_netease_timing_and_keep_controls_on_the_right_track() {
    let mut p = Playback::with_session("netease:123", Clock::Virtual, "");
    p.present(Some(Presentation::Compact));
    p.advance(300);
    assert!(!p.trace().contains("direct ") && !p.trace().contains("lookup "));
    let mut settings = p.host.plugins()[0].settings.clone();
    settings.insert("compact_lyrics".into(), true.into());
    p.apply(settings.clone());
    p.advance(300);
    assert!(p.trace().contains("song/lyric?id=123&"));
    // 同一句的 YRC 乱序到达。第二次唱到时只匹配 64.5 秒；有两个候选的短句不推迟。
    p.send(
        "fixture.lyric",
        Some(r#"{
            "lrc":{"lyric":"\ufeff[01:00]间奏\n[00:10][01:04]这是一句\u2028必须滚动才能完整显示的长歌词\n[01:06]短句"},
            "yrc":{"lyric":"[64500,1000](64500,900,0)这是一句 必须滚动才能完整显示的长歌词\n[10200,900](10200,800,0)这是一句 必须滚动才能完整显示的长歌词\n[66100,300](66100,100,0)短句\n[66300,500](66300,100,0)短句"}
        }"#),
    );
    p.sync();
    assert!(has_text(&compact(&p.snapshot(), None), "间奏"));
    p.advance(200);
    let snapshot = p.snapshot();
    let long = compact(&snapshot, None);
    let controls = expanded(&snapshot);
    assert!(compact(&snapshot, Some(&controls)).primitives.is_empty());
    assert!(matches!(&primitive(&long, "title").paint, Paint::Text(run)
        if run.text.content.as_ref() == "这是一句 必须滚动才能完整显示的长歌词" && run.natural_width > primitive(&long, "title").rect.width
        && matches!(run.text.scroll, Some(TextScroll::Progress(_)))));
    assert_cover(&controls, true);
    assert!(
        !controls
            .primitives
            .iter()
            .any(|b| matches!(b.paint, Paint::Canvas(_)))
    );
    p.advance(1500);
    let short = compact(&p.snapshot(), None);
    assert!(has_text(&short, "短句") && short.size.width < long.size.width);
    p.present(Some(Presentation::Expanded));
    p.click(&controls, "1:like");
    p.session("netease:124");
    p.click(&controls, "1:like");
    assert_eq!(p.trace().matches("control like").count(), 1);
    // 旧版网易云可切换却不报告状态，按钮不沿用前一首的操作，防连点一秒。
    let legacy = expanded(&p.snapshot());
    assert_heart(&legacy, "2:like:1", "切换喜欢", true);
    p.click(&legacy, "2:like:1");
    p.advance(300);
    assert!(p.trace().contains("song/lyric?id=124&"));
    p.advance(700);
    assert_eq!(p.trace().matches("control like").count(), 2);
    assert_heart(&expanded(&p.snapshot()), "2:like:2", "切换喜欢", true);
    settings.insert("online_lyrics".into(), false.into());
    settings.insert("cover_theme".into(), false.into());
    p.apply(settings);
    p.send("fixture.lyric", Some("late"));
    p.sync();
    assert!(p.trace().contains("cancel direct"));
    let offline = p.snapshot();
    assert!(has_text(&compact(&offline, None), "夜航"));
    let layout = expanded(&offline);
    assert!(has_text(&layout, "已关闭联网歌词"));
    assert_cover(&layout, false);
}

#[test]
fn soda_uses_live_lines_without_a_clock_and_keeps_cached_lyrics_offline() {
    let mut p = Playback::with_session(
        "soda:live:第一句",
        Clock::Virtual,
        "[plugins.media.settings]\ncompact_lyrics=true\nonline_lyrics=false\n",
    );
    p.present(Some(Presentation::Compact));
    let first = p.snapshot();
    assert!(has_text(&compact(&first, None), "第一句"));
    p.session("soda:live:第二句");
    p.advance(300);
    let second = p.snapshot();
    assert!(has_text(&compact(&second, None), "第二句"));
    assert!(has_text(&expanded(&second), "第二句"));
    p.click(&expanded(&first), "1:pause");
    assert!(p.trace().contains("control pause") && !p.trace().contains("lookup "));

    p.session("soda:seekable");
    p.advance(300);
    assert!(p.trace().contains("soda online false"));
    p.send(
        "island.media.lyrics.1",
        Some("[01:00.125]主歌\n[01:33.750]副歌"),
    );
    p.sync();
    let cached = p.snapshot();
    assert!(has_text(&compact(&cached, None), "主歌"));
    p.present(Some(Presentation::Expanded));
    p.slide(&expanded(&cached), "1:seek", 0.75);
    let jumped = p.snapshot();
    assert!(has_text(&compact(&jumped, None), "副歌"));
    assert!(has_text(&expanded(&jumped), "主歌"));
    assert_eq!(p.trace().matches("lookup island").count(), 1);

    // 关闭联网后重新从本地匹配，丢弃已排队的跨权限回执。
    let mut settings = p.host.plugins()[0].settings.clone();
    settings.insert("online_lyrics".into(), true.into());
    p.apply(settings.clone());
    p.advance(300);
    assert!(p.trace().contains("soda online true"));
    settings.insert("online_lyrics".into(), false.into());
    p.apply(settings);
    p.advance(300);
    p.send("island.media.lyrics.2", Some("[00:00]旧词"));
    p.send("island.media.lyrics.3", Some(""));
    p.sync();
    let empty = p.snapshot();
    assert!(has_text(&compact(&empty, None), "夜航"));
    assert!(has_text(&expanded(&empty), "已关闭联网歌词"));
    p.session("soda:video");
    p.advance(300);
    assert_eq!(p.trace().matches("lookup island").count(), 3);
}

#[test]
fn qq_smtc_uses_system_art_and_shared_lyrics_as_seek_support_changes() {
    // 同名同封面切到 QQ 音乐，浅合并不能沿用网易云编号、喜欢状态或手势。
    let mut p = Playback::with_session("liked", Clock::Virtual, "");
    let local = expanded(&p.snapshot());
    p.present(Some(Presentation::Compact));
    p.session("qq:seekable");
    p.advance(300);
    assert!(!p.trace().contains("lookup "));
    let mut settings = p.host.plugins()[0].settings.clone();
    settings.insert("compact_lyrics".into(), true.into());
    settings.insert("cover_theme".into(), false.into());
    p.apply(settings.clone());
    p.advance(300);
    assert_cover(&expanded(&p.snapshot()), false);
    assert!(p.trace().contains("lookup island.media.lyrics.1 夜航"));

    // 切换配色不应打断在途的多源查询，收起和展开共用本次结果。
    settings.insert("cover_theme".into(), true.into());
    p.apply(settings);
    let long = "这是一句需要水平滚动才能显示完整的歌词";
    p.send(
        "island.media.lyrics.1",
        Some(&format!("[01:00]{long}\n[01:30]尾声")),
    );
    p.sync();
    let single = compact(&p.snapshot(), None);
    let Paint::Text(run) = &primitive(&single, "title").paint else {
        panic!()
    };
    assert_eq!(run.text.content.as_ref(), long);
    assert!(matches!(run.text.scroll, Some(TextScroll::Progress(_))));
    let accent = run.text.color.unwrap();
    assert_ne!(accent, DEFAULT_ACCENT);
    bars(&single, accent);

    p.present(Some(Presentation::Expanded));
    let controls = expanded(&p.snapshot());
    assert_cover(&controls, true);
    assert_heart(&controls, "2:like", "喜欢", true);
    p.click(&local, "1:like");
    assert!(!p.trace().contains("control like"));
    p.slide(&controls, "2:seek", 0.75);
    let jumped = expanded(&p.snapshot());
    assert!(p.trace().contains("seek 93.75"));
    assert!(
        matches!(&primitive(&jumped, "2:line:2").paint, Paint::Text(t)
        if t.text.content.as_ref() == "尾声" && t.text.color == Some(accent))
    );
    p.session("qq:readonly");
    p.advance(300);
    let readonly = expanded(&p.snapshot());
    assert_heart(&readonly, "3:like", "切换喜欢", false);
    assert!(has_text(&readonly, "尾声"));
    assert!(matches!(
        primitive(&readonly, "bar").paint,
        Paint::Progress(_)
    ));
    p.slide(&controls, "2:seek", 0.5);
    assert_eq!(p.trace().matches("control seek").count(), 1);

    // 同一会话改报视频时保留原图，撤掉主题和歌词；下一首时长未到也不查词。
    p.present(Some(Presentation::Compact));
    p.session("qq:video");
    p.advance(300);
    let video = p.snapshot();
    assert!(has_text(&compact(&video, None), "夜航"));
    let video = expanded(&video);
    assert!(has_text(&video, "暂无同步歌词"));
    assert_cover(&video, false);
    p.session("pending");
    p.advance(300);
    let trace = p.trace();
    assert_eq!(trace.matches("lookup island").count(), 1);
    assert!(!trace.contains("direct ") && !trace.contains("fetch "));
}

#[test]
fn qq_and_soda_toggle_once_and_wait_for_the_current_players_heart() {
    for player in ["qq", "soda"] {
        let p = Playback::with_session(&format!("{player}:unliked"), Clock::Virtual, "");
        let ready = expanded(&p.snapshot());
        assert_heart(&ready, "1:like", "喜欢", true);
        p.click(&ready, "1:like");
        p.click(&ready, "1:like");
        assert_heart(&expanded(&p.snapshot()), "1:like:1", "喜欢", false);
        assert_eq!(p.trace().matches("control like").count(), 1);

        p.session(&format!("{player}:liked"));
        let red = expanded(&p.snapshot());
        assert_heart(&red, "1:like:1", "取消喜欢", true);
        assert!(
            matches!(&button_icon(&red, "1:like:1").paint, Paint::Symbol(s)
            if Some(s.id) == SymbolId::parse("HeartFill"))
        );
        p.click(&red, "1:like:1");
        p.session(&format!("{player}:unliked"));
        assert_heart(&expanded(&p.snapshot()), "1:like:2", "喜欢", true);
        p.session(if player == "qq" {
            "soda:liked"
        } else {
            "qq:liked"
        });
        p.click(&red, "1:like:1");
        assert_eq!(p.trace().matches("control like").count(), 2);
    }

    let p = Playback::with_session("soda:no-like", Clock::Virtual, "");
    assert_heart(&expanded(&p.snapshot()), "1:like", "切换喜欢", false);
    p.session("soda:unliked");
    p.click(&expanded(&p.snapshot()), "1:like");
    // 网络回执晚于 Lua 的防连点计时器，仍不能再点一次。
    p.session("soda:pending-like");
    p.advance(2500);
    let pending = expanded(&p.snapshot());
    assert_heart(&pending, "1:like:1", "喜欢", false);
    p.click(&pending, "1:like:1");
    assert_eq!(p.trace().matches("control like").count(), 1);
    p.session("soda:liked");
    assert_heart(&expanded(&p.snapshot()), "1:like:1", "取消喜欢", true);
}

#[test]
fn soda_releases_the_button_on_async_failure_without_repeating_the_command() {
    let p = Playback::with_session("soda:unliked", Clock::Virtual, "");
    p.click(&expanded(&p.snapshot()), "1:like");
    p.session("soda:pending-like");
    p.session("soda:failed");
    let failed = expanded(&p.snapshot());
    assert_heart(&failed, "1:like:1", "喜欢", true);
    assert!(has_text(&failed, "播控失败，请在播放器中重试"));
    p.advance(2500);
    assert_eq!(p.trace().matches("control like").count(), 1);
    p.session("soda:unliked");
    assert!(!has_text(
        &expanded(&p.snapshot()),
        "播控失败，请在播放器中重试"
    ));
}

#[test]
fn heart_follows_the_player_without_animating_other_buttons_or_repeating_clicks() {
    let release = Gate::new();
    let p = Playback::with_session("local:no-like", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    let dim = expanded(&p.snapshot());
    assert_heart(&dim, "1:like", "切换喜欢", false);
    assert!(
        matches!(&button_icon(&dim, "1:like").paint, Paint::Symbol(s)
        if s.color == Some(Color::ICON_DISABLED))
    );
    p.session("local:unliked");
    let ready = expanded(&p.snapshot());
    assert_heart(&ready, "1:like", "喜欢", true);
    assert_eq!(
        primitive(&dim, "1:like").rect,
        primitive(&ready, "1:like").rect
    );
    let heart = button_icon(&ready, "1:like");
    let volume = button_icon(&ready, "show_volume");
    assert!(matches!(&heart.paint, Paint::Symbol(s) if s.color == Some(Color::TEXT_PRIMARY)));
    assert_eq!(heart.rect.width, volume.rect.width);
    assert_eq!(heart.rect.height, volume.rect.height);
    // 以暂停为中心，核对左右图标与点击区，避免音量图标又靠到末列右侧。
    let middle = primitive(&ready, "1:pause").rect;
    for (i, key) in ["1:like", "1:prev", "1:pause", "1:next", "show_volume"]
        .into_iter()
        .enumerate()
    {
        let rect = primitive(&ready, key).rect;
        near(rect.width, middle.width);
        near(rect.height, middle.height);
        let (x, y) = button_icon(&ready, key).rect.center();
        near(x, middle.center().0 + (i as f32 - 2.) * middle.width);
        near(y, middle.center().1);
        near(x, rect.center().0);
        near(y, rect.center().1);
    }

    // 在调用返回前重放一次旧手势，不能替用户切换两次。
    p.send("fixture.hold_like", Some(&release.raw().to_string()));
    p.queue_click(&ready, "1:like");
    let busy = upsert(p.host.recv_timeout(Duration::from_secs(3)).unwrap());
    p.queue_click(&ready, "1:like");
    release.open();
    p.sync();
    let busy = expanded(&busy);
    assert_heart(&busy, "1:like", "喜欢", false);
    // 命令成功而状态未回读时仍为空心；同曲回读只改变爱心。
    let sent = expanded(&p.snapshot());
    assert_heart(&sent, "1:like:1", "喜欢", false);
    p.session("local:unliked");
    let waiting = expanded(&p.snapshot());
    p.click(&waiting, "1:like:1");
    assert_eq!(p.trace().matches("control like").count(), 1);
    p.session("local:liked");
    let red = expanded(&p.snapshot());
    assert_eq!(button_icon(&red, "1:like:1").rect, heart.rect);
    assert_heart(&red, "1:like:1", "取消喜欢", true);
    assert!(
        matches!(&button_icon(&red, "1:like:1").paint, Paint::Symbol(s)
        if s.color == Some(Color::SEMANTIC_DESTRUCTIVE))
    );
    p.click(&red, "1:like:1");
    assert_eq!(p.trace().matches("control like").count(), 2);
    // 客户端过渡期丢失按钮又暂时返回旧状态，都不能把取消喜欢误报为已完成。
    p.session("local:no-like");
    let hidden = expanded(&p.snapshot());
    assert_heart(&hidden, "1:like:2", "取消喜欢", false);
    p.session("local:liked");
    p.advance(1100);
    let unchanged = expanded(&p.snapshot());
    assert_heart(&unchanged, "1:like:2", "取消喜欢", false);
    p.click(&unchanged, "1:like:2");
    assert_eq!(p.trace().matches("control like").count(), 2);
    p.session("local:unliked");
    let cleared = expanded(&p.snapshot());
    assert_heart(&cleared, "1:like:2", "喜欢", true);
    for view in [&busy, &sent, &waiting, &red, &hidden, &unchanged, &cleared] {
        for key in ["1:prev", "1:pause", "1:next", "show_volume"] {
            assert_eq!(primitive(view, key), primitive(&ready, key));
            assert_eq!(button_icon(view, key), button_icon(&ready, key));
        }
    }

    // 用户已在播放器里点亮红心，队列中的旧「喜欢」不能反过来取消喜欢。
    p.session("local:liked");
    p.click(&cleared, "1:like:2");
    assert_eq!(p.trace().matches("control like").count(), 2);
    p.session("local:like-denied");
    p.click(&expanded(&p.snapshot()), "1:like:4");
    let denied = expanded(&p.snapshot());
    assert!(has_text(&denied, "播控失败，请在播放器中重试"));
    assert_heart(&denied, "1:like:5", "喜欢", true);
}

#[test]
fn unsupported_sessions_keep_a_disabled_heart_without_reusing_its_action() {
    // 同曲 SMTC 也能带网易云编号，但不能借此控制本地客户端。
    for (from, to) in [
        ("liked", "smtc-netease"),
        ("qq:liked", "qq:video"),
        ("qq:liked", "plain"),
        ("soda:seekable", "soda:video"),
    ] {
        let p = Playback::with_session(from, Clock::Virtual, "");
        let old = expanded(&p.snapshot());
        p.session(to);
        let current = expanded(&p.snapshot());
        let heart = primitive(&current, "like_icon");
        assert!(matches!(&heart.paint, Paint::Symbol(s)
            if Some(s.id) == SymbolId::parse("Heart") && s.color == Some(Color::ICON_DISABLED)));
        assert_eq!(heart.rect, primitive(&old, "like_icon").rect);
        p.click(&old, "1:like");
        assert!(!p.trace().contains("control like"));
    }
}

#[test]
fn changing_local_permissions_keeps_the_volume_slider_and_transport_icons_on_screen() {
    let p = Playback::with_session("qq:seekable", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    p.click(&expanded(&p.snapshot()), "show_volume");
    let initial = p.snapshot();
    let before = expanded(&initial);
    let (mut stage, mut now) = open_stage(&p, initial);
    stage.handle(Input::ReducedMotion(false), now);
    // 模态框撤销窗口能力、关闭后换发凭据，旧点击失效，正在操作的音量条不退出。
    for scenario in ["qq:readonly", "qq:seekable"] {
        p.session(scenario);
        let snapshot = p.snapshot();
        let current = expanded(&snapshot);
        assert_eq!(
            primitive(&current, "volume:speakers").rect,
            primitive(&before, "volume:speakers").rect
        );
        p.click(&before, "1:next");
        assert!(!p.trace().contains("control next"));
        stage.handle(Input::Command(HostCommand::Upsert(Box::new(snapshot))), now);
        now += Duration::from_millis(50);
        stage.advance(0.05, now);
        // 除了爱心，四个图标在过渡中也应各有一份，且不淡出。
        for key in ["prev_icon", "play_icon", "next_icon", "volume_icon"] {
            let mut count = 0;
            stage.draw_commands(|cmd| {
                if cmd.node == &primitive(&before, key).id {
                    count += 1;
                    near(cmd.opacity, 1.);
                }
            });
            assert_eq!(count, 1, "{key}");
        }
    }
}

#[test]
fn a_brief_session_gap_cannot_unlock_a_pending_like_toggle() {
    let p = Playback::with_session("local:liked", Clock::Virtual, "");
    p.click(&expanded(&p.snapshot()), "1:like");
    p.session("absent");
    p.advance(400);
    p.session("local:liked-resumed");
    let restored = expanded(&p.snapshot());
    assert_heart(&restored, "2:like:1", "取消喜欢", false);
    p.click(&restored, "2:like:1");
    assert_eq!(p.trace().matches("control like").count(), 1);
    p.advance(1600);
    assert_heart(&expanded(&p.snapshot()), "2:like:1", "取消喜欢", true);
}

#[test]
fn netease_rejects_unreachable_lines_and_never_sends_partial_metadata_to_other_sources() {
    let p = Playback::with_session("id-only", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    p.advance(300);
    assert!(p.trace().contains("song/lyric?id=43&"));
    p.advance(7500);
    assert!(has_text(&expanded(&p.snapshot()), "暂无同步歌词"));
    assert!(!p.trace().contains("lookup island"));
    p.session("netease:44");
    p.advance(300);
    p.send(
        "fixture.lyric",
        Some(r#"{"lrc":{"lyric":"[99:59]错歌\n[99:59.88]尾声"}}"#),
    );
    p.sync();
    assert!(p.trace().contains("lookup island.media.lyrics.1 夜航"));
}

#[test]
fn netease_uses_the_host_clock_and_falls_back_to_multi_source_lookup() {
    let p = Playback::with_session(
        "netease:123",
        Clock::Host,
        "[plugins.media.settings]\ncompact_lyrics=true\n",
    );
    p.present(Some(Presentation::Compact));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let cmd = p
            .host
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("未收到同步歌词");
        let layout = compact(&upsert(cmd), None);
        if matches!(&primitive(&layout, "title").paint, Paint::Text(run)
            if matches!(run.text.scroll, Some(TextScroll::Progress(b)) if b.deadline(1.).is_some()))
        {
            break;
        }
    }
    let trace = p.trace();
    assert!(trace.contains("song/lyric?id=123&") && trace.contains("lookup island.media.lyrics."));
    p.session("buffering");
    let frozen = expanded(&p.snapshot());
    assert!(
        matches!(primitive(&frozen, "bar").paint, Paint::Progress(bar)
        if bar.binding.is_some_and(|b| b.deadline(1.).is_none()))
    );
    assert!(!p.trace().contains("warn "));
}

#[test]
fn decoded_and_fallback_covers_keep_their_size_and_migrate_with_the_title_and_spectrum() {
    let p = Playback::start();
    // Alternate from valid bytes to both types of fallback in the same Activity.
    for (scenario, title, artist) in [
        ("png", "夜航", "林声"),
        ("album_only", "正在播放", "潮汐"),
        ("png", "夜航", "林声"),
        ("corrupt", "夜航", "林声"),
        ("untitled", "正在播放", "未知艺术家"),
        ("png", "夜航", "林声"),
    ] {
        p.session(scenario);
        if matches!(scenario, "album_only" | "untitled") {
            p.advance(1800);
        }
        let snapshot = p.snapshot();
        let single = compact(&snapshot, None);
        let minimal = layout::minimal(&snapshot.views, None, &Monospace);
        let large = expanded(&snapshot);
        assert_eq!(single.size, Size::new(168., 34.));
        assert_eq!(minimal.size, Size::new(26., 26.));
        assert_timeline(&large, 64, 125);
        assert!(has_text(&large, artist));
        for (layout, image_side, radius, icon_side) in [
            (&single, 20., 6., 16.),
            (&minimal, 22., 11., 16.),
            (&large, 64., 13., 64.),
        ] {
            if scenario == "png" {
                let cover = primitive(layout, "cover");
                let Paint::Image(image, _) = &cover.paint else {
                    panic!("expected decoded cover")
                };
                assert_eq!(
                    (cover.rect.width, cover.rect.height, cover.radius),
                    (image_side, image_side, radius)
                );
                assert_eq!(&image.bgra[..4], &[0, 0, 255, 255]);
            } else {
                assert!(
                    !layout
                        .primitives
                        .iter()
                        .any(|p| matches!(p.paint, Paint::Image(..)))
                );
                let icon = primitive(layout, "cover_icon");
                assert!(
                    matches!(&icon.paint, Paint::Symbol(s) if Some(s.id) == SymbolId::parse("Music"))
                );
                assert_eq!((icon.rect.width, icon.rect.height), (icon_side, icon_side));
            }
        }
        for layout in [&single, &large] {
            assert!(
                matches!(&primitive(layout, "title").paint, Paint::Text(t) if &*t.text.content == title)
            );
            assert!(matches!(
                primitive(layout, "spectrum").paint,
                Paint::Series(_)
            ));
        }
        assert!(
            compact(&snapshot, Some(&large)).primitives.is_empty(),
            "{scenario}"
        );
    }
}

fn bars(layout: &Layout, expected_color: Color) -> [f32; 7] {
    let spectrum = primitive(layout, "spectrum");
    let Paint::Series(series) = &spectrum.paint else {
        panic!("expected a waveform")
    };
    let size = if spectrum.path.slot == Slot::CompactTrailing {
        (26., 22.)
    } else {
        (34., 16.)
    };
    assert_eq!((spectrum.rect.width, spectrum.rect.height), size);
    assert_eq!(series.kind, SeriesKind::Waveform);
    assert_eq!(series.color, Some(expected_color));
    assert_eq!(series.samples.len(), 7);
    std::array::from_fn(|i| series.samples[i])
}

#[test]
fn equal_peaks_with_different_frequencies_move_different_bars_and_pause_stops_loopback() {
    let p = Playback::start();
    p.session("plain");
    let playing = |layout: &Layout| bars(layout, DEFAULT_ACCENT);
    let quiet = [3. / 22.; 7];
    assert_eq!(playing(&compact(&p.snapshot(), None)), quiet);
    p.present(Some(Presentation::Compact));
    p.send("fixture.peak", Some("1"));
    p.advance(60);
    let fallback = playing(&compact(&p.snapshot(), None));
    assert!(fallback[6] > fallback[0]);
    p.send("fixture.bands", Some("bass"));
    p.advance(60);
    let bass = p.snapshot();
    let low = playing(&compact(&bass, None));
    assert_eq!(low, playing(&expanded(&bass)));
    assert!(low[0] - low[6] > 0.7);
    p.present(Some(Presentation::Expanded));
    p.send("fixture.bands", Some("treble"));
    p.advance(60);
    let high = playing(&expanded(&p.snapshot()));
    assert!(high[6] - high[0] > 0.7);
    p.present(Some(Presentation::Minimal));
    assert!(p.trace().ends_with("spectrum false\n"));
    p.present(Some(Presentation::Expanded));
    p.advance(60);
    p.session("paused");
    let paused = p.snapshot();
    assert_eq!(p.trace().matches("spectrum false").count(), 2);
    assert_eq!(bars(&compact(&paused, None), Color::TEXT_TERTIARY), quiet);
    assert_eq!(bars(&expanded(&paused), Color::TEXT_TERTIARY), quiet);
    p.assert_no_updates();
    p.present(Some(Presentation::Compact));
    p.assert_quiet();
}

#[test]
fn transport_controls_route_to_media_and_disabled_columns_keep_their_geometry() {
    let p = Playback::start();
    p.session("plain");
    p.present(Some(Presentation::Expanded));
    let enabled = expanded(&p.snapshot());
    let column = 432. / 5.;
    let keys = ["1:prev", "1:pause", "1:next"];
    for (i, key) in keys.into_iter().enumerate() {
        let button = primitive(&enabled, key);
        assert_eq!(button.path.slot, Slot::Bottom);
        near(button.rect.width, column);
        near(button.rect.center().0, 240. + (i as f32 - 1.) * column);
        assert_eq!(button.rect.height, 56.);
        p.click(&enabled, key);
    }
    let commands = || {
        p.trace()
            .lines()
            .filter_map(|s| s.strip_prefix("control ").map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(commands(), ["previous", "pause", "next"]);
    for (scenario, key, name) in [
        ("no_previous", "1:prev", "上一首"),
        ("no_toggle", "1:pause", "暂停"),
        ("no_next", "1:next", "下一首"),
    ] {
        p.session(scenario);
        let snapshot = p.snapshot();
        let layout = expanded(&snapshot);
        let center = primitive(&enabled, key).rect.center();
        assert!(
            !layout
                .buttons()
                .any(|p| p.rect.contains(center.0, center.1)),
            "{key} still clickable"
        );
        let disabled = primitive(&layout, key);
        assert!(matches!(&disabled.paint,
            Paint::Button(b) if b.disabled && b.accessible_name.as_deref() == Some(name)));
        let symbol = button_icon(&layout, key);
        assert!(matches!(&symbol.paint, Paint::Symbol(s) if s.color == Some(Color::ICON_DISABLED)));
        near(symbol.rect.center().0, center.0);
        near(symbol.rect.center().1, center.1);
        for other in keys.into_iter().filter(|k| *k != key) {
            assert!(matches!(primitive(&layout, other).paint, Paint::Button(_)));
            assert_eq!(
                primitive(&layout, other).rect,
                primitive(&enabled, other).rect
            );
        }
        // A click already in flight from the previous layout must not run its old callback.
        p.click(&enabled, key);
        assert_eq!(commands(), ["previous", "pause", "next"]);
    }
    p.session("track:another");
    p.click(&enabled, "1:pause");
    p.session("plain");
    let current = expanded(&p.snapshot());
    // 同曲换播放器：覆盖来源已切换、插件尚未收到事件，以及新快照已发布两个时点。
    p.session("before-event");
    p.click(&current, "3:pause");
    assert!(p.trace().contains("warn media.pause: media target changed"));
    p.session("other-player");
    p.click(&current, "3:pause");
    assert_eq!(commands(), ["previous", "pause", "next"]);
    for (scenario, key) in [
        ("paused", "5:play"),
        ("toggle-only", "5:pause"),
        ("toggle-paused", "5:play"),
    ] {
        p.session(scenario);
        p.click(&expanded(&p.snapshot()), key);
    }
    assert_eq!(
        commands(),
        ["previous", "pause", "next", "play", "toggle", "toggle"]
    );
    // 同应用、同曲目、同状态，分别在会话切换事件送达前后重放旧点击。
    p.session("plain");
    let current = expanded(&p.snapshot());
    p.session("session-before-event");
    p.click(&current, "5:pause");
    assert!(has_text(
        &expanded(&p.snapshot()),
        "播控失败，请在播放器中重试"
    ));
    p.session("other-session");
    p.click(&current, "5:pause");
    p.click(&expanded(&p.snapshot()), "6:pause");
    assert_eq!(commands()[6..], ["pause"]);
}

#[test]
fn declined_control_reports_failure_until_the_next_player_update() {
    let p = Playback::start();
    p.session("declined");
    p.click(&expanded(&p.snapshot()), "1:pause");
    let failed = expanded(&p.snapshot());
    assert!(has_text(&failed, "播控失败，请在播放器中重试"));
    assert!(p.trace().contains("warn media.pause: command declined"));
    p.session("plain");
    assert!(has_text(&expanded(&p.snapshot()), "林声"));
}

#[test]
fn volume_follows_the_default_output_and_never_commits_to_its_replacement() {
    let p = Playback::start();
    p.session("seekable");
    p.present(Some(Presentation::Expanded));
    let initial = expanded(&p.snapshot());
    let seek = primitive(&initial, "1:seek").rect;
    let position = primitive(&initial, "1:seek:pos").rect;
    let left = primitive(&initial, "1:seek:left").rect;
    near(position.center().1, seek.center().1);
    near(left.center().1, seek.center().1);
    assert!(position.right() < seek.x && left.x > seek.right());
    assert!(seek.width > 320. && !has_text(&initial, "60%"));
    near(
        primitive(&initial, "show_volume").rect.x,
        primitive(&initial, "1:next").rect.right(),
    );
    let speaker = button_icon(&initial, "show_volume");
    let next = button_icon(&initial, "1:next");
    near(speaker.rect.center().1, next.rect.center().1);
    let check_speaker = |icon: &Primitive, tint| {
        let Paint::Symbol(symbol) = &icon.paint else {
            panic!()
        };
        assert_eq!(Some(symbol.id), SymbolId::parse("Volume"));
        assert_eq!(symbol.color, Some(tint));
    };
    check_speaker(speaker, Color::TEXT_PRIMARY);
    p.click(&initial, "show_volume");
    let controls = expanded(&p.snapshot());
    let active = button_icon(&controls, "show_progress");
    check_speaker(active, DEFAULT_ACCENT);
    assert_eq!(speaker.rect, active.rect);
    let volume = primitive(&controls, "volume:speakers");
    assert_eq!(volume.page, Some(0));
    assert_eq!(progress(&controls), None);
    assert_eq!(volume.rect, seek);
    assert_eq!(
        primitive(&controls, "1:pause").rect,
        primitive(&initial, "1:pause").rect
    );
    // 同一位置的两种滑块不能接收彼此尚在途的操作。
    p.slide(&initial, "1:seek", 0.5);
    assert!(p.host.try_recv().is_none() && !p.trace().contains("control seek"));
    p.slide(&controls, "volume:speakers", 0.25);
    let result = expanded(&p.snapshot());
    assert!(has_text(&result, "25%"));
    p.click(&result, "show_progress");
    let restored = expanded(&p.snapshot());
    assert_timeline(&restored, 64, 125);
    p.slide(&controls, "volume:speakers", 0.5);
    assert!(p.host.try_recv().is_none());
    p.click(&restored, "show_volume");
    let controls = expanded(&p.snapshot());
    p.send("fixture.device", Some("headphones"));
    p.sync();
    p.slide(&controls, "volume:speakers", 0.5);
    let replaced = expanded(&p.snapshot());
    assert!(has_text(&replaced, "25%"));
    assert!(p.trace().contains("warn audio output changed"));
    p.slide(&controls, "volume:speakers", 0.5);
    assert_eq!(p.host.try_recv(), None);
    assert_eq!(p.trace().matches("volume ").count(), 1);
    p.session("paused");
    p.send("fixture.volume", Some("0"));
    p.advance(500);
    let muted = expanded(&p.snapshot());
    assert!(has_text(&muted, "0%") && has_text(&muted, "静音"));
    assert_ne!(button_icon(&muted, "show_progress").paint, active.paint);
    assert!(
        matches!(primitive(&muted, "volume:headphones").paint, Paint::Slider(v) if v.value == 0.)
    );
    p.present(Some(Presentation::Compact));
    p.present(Some(Presentation::Expanded));
    let reopened = expanded(&p.snapshot());
    assert_timeline(&reopened, 64, 125);
    p.click(&reopened, "show_volume");
    p.send("fixture.device", Some("absent"));
    p.advance(500);
    let offline = expanded(&p.snapshot());
    assert_timeline(&offline, 64, 125);
    assert!(matches!(&primitive(&offline, "show_volume").paint, Paint::Button(b) if b.disabled));
    assert_eq!(primitive(&offline, "volume_icon").rect, speaker.rect);
    // 输出设备重新接入后不能把用户眼前的播放进度变成音量滑块。
    p.send("fixture.device", Some("speakers"));
    p.advance(500);
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
}

#[test]
fn second_page_follows_fractional_lyric_timestamps_and_seeks_both_ways() {
    let p = Playback::start();
    p.session("seekable");
    p.present(Some(Presentation::Expanded));
    let initial = p.snapshot();
    let (mut stage, now) = open_stage(&p, initial.clone());
    let initial = expanded(&initial);
    assert!(matches!(
        primitive(&initial, "pages").paint,
        Paint::PageIndicator { count: 2, .. }
    ));
    assert!(has_text(&initial, "正在匹配歌词…"));
    let point = stage.frame().blobs.last().unwrap().contour.center;
    stage.handle(Input::Wheel { point, delta: -120 }, now);
    route_page(&p, &mut stage, now);
    p.advance(300);
    assert!(p.trace().contains("lookup island.media.lyrics.1 夜航"));
    p.send(
        "island.media.lyrics.1",
        Some(concat!(
            "[ti:夜航]\r\n[offset:100]\n[00:05.10]第一句\n[00:30.10][01:33.85]副歌\n",
            "[01:04.10]第三句\n[01:04.600]第四句\n[01:17]第五句\n[01:55.00]尾声\n"
        )),
    );
    p.sync();
    let check = |text: &str| {
        let snapshot = p.snapshot();
        let layout = expanded(&snapshot);
        assert!(compact(&snapshot, Some(&layout)).primitives.is_empty());
        let lines: Vec<_> = layout
            .primitives
            .iter()
            .filter(|b| b.opacity > 0. && (b.page == Some(1) || b.path.slot == Slot::Center))
            .collect();
        assert_eq!(lines.len(), 7);
        assert!(lines[0].rect.y < 40. && lines[6].rect.bottom() >= 230.);
        let mut highlighted = 0;
        for b in lines {
            let Paint::Text(t) = &b.paint else { panic!() };
            near(b.rect.center().0, layout.size.width / 2.);
            if t.text.color == Some(DEFAULT_ACCENT) {
                highlighted += 1;
                assert_eq!(t.text.content.as_ref(), text);
                near(t.text.style.metrics().size, 24.);
                assert!(b.rect.height >= t.text.style.metrics().line_height);
            } else {
                assert!(t.text.style.metrics().size <= 15.);
            }
        }
        assert_eq!(highlighted, 1);
        layout
    };
    check("第三句");
    p.advance(200);
    check("第四句");
    // 歌词页没有进度控件，模拟播放器从外部前后跳转。
    for (position, text) in [("93.75", "副歌"), ("6.25", "第一句")] {
        p.send("fixture.position", Some(position));
        p.send("island.media", None);
        p.sync();
        assert!(has_text(&check(text), "尾声"));
    }
    p.session("paused");
    check("第三句");
    p.assert_no_updates();
    assert_eq!(p.trace().matches("lookup island").count(), 1);
}

#[test]
fn stale_lyrics_cannot_cross_tracks_and_empty_results_do_not_restart_lookup() {
    let p = Playback::start();
    p.session("plain");
    p.present(Some(Presentation::Expanded));
    p.advance(300);
    p.session("track:新歌");
    p.advance(300);
    assert!(p.trace().contains("lookup island.media.lyrics.2 新歌"));
    p.send("island.media.lyrics.1", Some("[00:12]过期\n[00:24]旧词"));
    p.sync();
    let loading = expanded(&p.snapshot());
    assert!(has_text(&loading, "正在匹配歌词…"));
    assert!(!has_text(&loading, "旧词"));
    p.send("island.media.lyrics.2", Some(""));
    p.sync();
    assert!(has_text(&expanded(&p.snapshot()), "暂无同步歌词"));
    p.session("track:新歌");
    p.advance(300);
    p.session("video");
    p.advance(300);
    assert_eq!(p.trace().matches("lookup island").count(), 2);
    assert!(has_text(&expanded(&p.snapshot()), "暂无同步歌词"));
}

#[test]
fn lyric_match_tracks_requested_duration_and_recovers_from_a_lost_reply() {
    let p = Playback::with_session("duration:120", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    p.advance(300);
    for duration in ["duration:123", "duration:126"] {
        p.session(duration);
        p.advance(300);
    }
    assert_eq!(p.trace().matches("lookup island").count(), 2);
    p.advance(15000);
    assert!(has_text(&expanded(&p.snapshot()), "暂无同步歌词"));
    p.send("island.media.lyrics.2", Some("[00:00]过期\n[00:02]旧词"));
    p.sync();
    assert_eq!(p.host.try_recv(), None);
}

#[test]
fn seeking_respects_the_current_track_and_recovers_after_a_refusal() {
    let p = Playback::with_session("plain", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    p.drain_transition();
    p.session("seek-denied");
    let old = expanded(&p.snapshot());
    assert!(matches!(primitive(&old, "1:seek").paint,
        Paint::Slider(bar) if bar.color == Some(DEFAULT_ACCENT.with_alpha(0.75))));
    p.slide(&old, "1:seek", 0.5);
    let failed = expanded(&p.snapshot());
    assert_timeline(&failed, 64, 125);
    assert!(has_text(&failed, "播控失败，请在播放器中重试"));
    assert!(p.trace().contains("warn media.seek: command declined"));
    // 试听或最小化后只撤下跳转动作；本地切换按钮和下一首的跳转仍能使用。
    p.session("toggle-only");
    let readonly = expanded(&p.snapshot());
    assert!(matches!(
        primitive(&readonly, "bar").paint,
        Paint::Progress(bar) if bar.color == Some(Color::TEXT_TERTIARY)
    ));
    p.slide(&old, "1:seek", 0.5);
    p.click(&readonly, "1:pause");
    assert!(p.trace().contains("control toggle"));
    p.session("track:新歌");
    let current = expanded(&p.snapshot());
    p.slide(&old, "1:seek", 0.5);
    assert!(p.host.try_recv().is_none());
    p.slide(&current, "2:seek", 0.75);
    let result = expanded(&p.snapshot());
    near(progress(&result).unwrap(), 0.75);
    assert!(has_text(&result, "1:33"));
    assert!(p.trace().contains("seek 93.75"));
    assert_eq!(p.trace().matches("control seek").count(), 2);
    p.second();
    assert!(has_text(&expanded(&p.snapshot()), "1:34"));
    p.slide(&current, "2:seek", 1.);
    assert_timeline(&expanded(&p.snapshot()), 125, 125);
    p.assert_no_updates();
    p.slide(&current, "2:seek", 0.);
    assert_timeline(&expanded(&p.snapshot()), 0, 125);
    p.assert_timers(1);
}

#[test]
fn latest_seek_survives_late_samples_until_ack_timeout_or_track_change() {
    let p = Playback::with_session("seekable", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    let controls = expanded(&p.snapshot());
    let report = |position: &str| {
        p.send("fixture.position", Some(position));
        p.send("island.media", None);
        p.sync();
        expanded(&p.snapshot())
    };
    p.slide(&controls, "1:seek", 0.75);
    p.advance(500);
    p.slide(&controls, "1:seek", 0.25);
    p.advance(800);
    // 第一条命令的回执及超时都不能覆盖第二次跳转，播放中的本地时钟继续前进。
    near(progress(&report("94")).unwrap(), 32.05 / 125.);
    assert_timeline(&report("32"), 32, 125);
    assert_timeline(&report("10"), 10, 125);
    p.session("seek-paused");
    let paused = expanded(&p.snapshot());
    p.slide(&paused, "1:seek", 0.);
    assert_timeline(&report("64"), 0, 125);
    p.advance(1300);
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
    p.slide(&paused, "1:seek", 1.);
    p.session("track:新歌");
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
}

#[test]
fn progress_steps_only_in_expanded_and_resynchronizes_after_being_hidden() {
    let p = Playback::start();
    p.session("plain");
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
    p.assert_quiet();
    for hidden in [
        Some(Presentation::Compact),
        Some(Presentation::Minimal),
        None,
    ] {
        p.present(Some(Presentation::Expanded));
        p.assert_timers(1);
        p.present(hidden);
        p.assert_timers(usize::from(hidden == Some(Presentation::Compact)));
        p.assert_no_updates();
    }
    p.send("fixture.position", Some("79"));
    p.present(Some(Presentation::Expanded));
    assert_timeline(&expanded(&p.snapshot()), 79, 125);
    p.present(Some(Presentation::Expanded));
    p.assert_timers(1);
    for elapsed in [80, 81] {
        p.second();
        assert_timeline(&expanded(&p.snapshot()), elapsed, 125);
        p.assert_timers(1);
    }
    p.session("paused");
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
    p.assert_no_updates();
    p.session("plain");
    p.assert_timers(1);
    p.send("fixture.device", Some("absent"));
    p.session("live");
    p.advance(1800);
    assert_folded(&p.snapshot(), false);
    p.assert_no_updates();
}

#[test]
fn expanded_presentation_survives_an_absent_or_replaced_session() {
    let p = Playback::start();
    // During reload the host can replay the retained Presentation before media is ready.
    p.present(Some(Presentation::Expanded));
    p.assert_quiet();
    p.session("plain");
    let playing = expanded(&p.snapshot());
    assert_timeline(&playing, 64, 125);
    p.assert_timers(1);

    // 每次都排空宿主队列，不能靠 End/Upsert 在邮箱里恰好合并来维持展开。
    p.click(&playing, "1:next");
    for state in ["changing", "closed", "absent", "error", "live"] {
        p.session(state);
        if state == "changing" {
            // 首次失联须发一次冻结快照，否则宿主仍会独立推进只读条。
            let frozen = expanded(&p.snapshot());
            assert_timeline(&frozen, 64, 125);
            assert!(
                matches!(primitive(&frozen, "bar").paint, Paint::Progress(bar)
                if bar.binding.is_some_and(|b| b.deadline(1.).is_none()))
            );
        }
        p.advance(300);
        assert!(p.host.drain().is_empty());
    }
    p.click(&playing, "1:prev");
    assert!(!p.trace().contains("control previous"));
    p.assert_timers(0);
    p.session("png");
    let replacement = expanded(&p.snapshot());
    assert!(matches!(
        primitive(&replacement, "cover").paint,
        Paint::Image(..)
    ));
    p.assert_timers(1);
    p.second();
    assert_timeline(&expanded(&p.snapshot()), 65, 125);

    p.session("closed");
    assert_timeline(&expanded(&p.snapshot()), 65, 125);
    p.advance(1700);
    p.session("absent");
    assert!(p.host.drain().is_empty());
    p.advance(100);
    assert_eq!(p.host.drain(), [HostCommand::End(playback_id())]);
    p.present(None);
    p.session("plain");
    p.snapshot();
    p.assert_quiet();
}

#[test]
fn playback_rate_and_title_before_timeline_keep_progress_and_lyrics_together() {
    let p = Playback::with_session("double", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    p.snapshot();
    p.advance(300);
    p.send(
        "island.media.lyrics.1",
        Some("[01:04]前一句\n[01:06]倍速到达"),
    );
    p.sync();
    p.snapshot();
    p.advance(700);
    let fast = expanded(&p.snapshot());
    assert_timeline(&fast, 66, 125);
    assert!(
        fast.primitives
            .iter()
            .any(|p| matches!(&p.paint, Paint::Text(t)
        if t.text.content.as_ref() == "倍速到达" && t.text.color == Some(DEFAULT_ACCENT)))
    );
    p.session("pending");
    let pending = expanded(&p.snapshot());
    assert!(has_text(&pending, "新歌") && !has_text(&pending, "倍速到达"));
    assert_eq!(progress(&pending), None);
    p.advance(500);
    assert_eq!(p.trace().matches("lookup island").count(), 1);
    p.session("track:新歌");
    p.advance(300);
    assert!(p.trace().contains("lookup island.media.lyrics.2 新歌"));
}

#[test]
fn fresh_timeline_sample_restarts_the_full_tick_interval() {
    let p = Playback::start();
    p.session("plain");
    p.present(Some(Presentation::Expanded));
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
    p.advance(920);
    assert_eq!(p.host.try_recv(), None);

    p.send("fixture.position", Some("90"));
    p.send("island.media", None);
    p.sync();
    assert_timeline(&expanded(&p.snapshot()), 90, 125);
    p.assert_timers(1);
    for millis in [80, 820] {
        p.advance(millis);
        assert_eq!(p.host.try_recv(), None, "tick fired early after seek");
    }
    p.advance(100);
    assert_timeline(&expanded(&p.snapshot()), 91, 125);
}

fn wait_for_host_tick(host: &PluginHost, initial: u32, started: Instant) {
    let deadline = started + Duration::from_secs(5);
    loop {
        let command = host
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("real timer did not advance the Expanded timeline");
        let layout = expanded(&upsert(command));
        // 只读进度的 value 是初始锚点，实际读数由宿主按单调时钟采样。
        let Paint::Progress(bar) = primitive(&layout, "bar").paint else {
            panic!()
        };
        let binding = bar.binding.expect("只读条须绑定宿主时钟");
        let elapsed = (binding.sample(island_core::clock::epoch().elapsed()) * 125.).floor() as u32;
        assert!(has_text(
            &layout,
            &format!("{}:{:02}", elapsed / 60, elapsed % 60)
        ));
        assert!((initial..=initial + 5).contains(&elapsed));
        if elapsed > initial {
            return;
        }
    }
}

fn settle(stage: &mut Stage<Monospace>, now: &mut Duration) {
    for _ in 0..20 {
        *now += Duration::from_millis(50);
        stage.advance(0.05, *now);
    }
}

fn open_stage(p: &Playback, initial: ActivitySnapshot) -> (Stage<Monospace>, Duration) {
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
        Input::Configure("media".into(), p.host.plugins()[0].policy.clone()),
        now,
    );
    stage.handle(Input::Command(HostCommand::Upsert(Box::new(initial))), now);
    settle(&mut stage, &mut now);
    let dock = stage.frame().blobs[0].contour.center;
    stage.handle(Input::Down(dock, Gesture::Left), now);
    stage.handle(Input::Up(dock), now);
    settle(&mut stage, &mut now);
    (stage, now)
}

fn route_page(p: &Playback, stage: &mut Stage<Monospace>, now: Duration) {
    let event = stage.drain_events().next().unwrap();
    assert!(matches!(event, StageEvent::PageChanged(_)));
    assert!(p.host.route(event));
    p.sync();
    stage.handle(
        Input::Command(HostCommand::Upsert(Box::new(p.snapshot()))),
        now,
    );
}

#[test]
fn next_lyric_scrolls_up_from_its_previous_position_while_growing() {
    let p = Playback::start();
    p.session("qq:readonly");
    p.present(Some(Presentation::Expanded));
    p.advance(300);
    p.send(
        "island.media.lyrics.1",
        Some(concat!(
            "[00:01]春\n[00:02]夏\n[00:03]秋\n[01:04]第一句\n",
            "[01:04.50]第二句\n[01:06]第三句\n[01:08]第四句\n[01:10]第五句"
        )),
    );
    p.sync();
    let (mut stage, mut now) = open_stage(&p, p.snapshot());
    stage.handle(Input::ReducedMotion(false), now);
    let point = stage.frame().blobs.last().unwrap().contour.center;
    stage.handle(Input::Wheel { point, delta: -120 }, now);
    route_page(&p, &mut stage, now);
    settle(&mut stage, &mut now);
    // 取实际绘制位置；只改颜色或原地替换也能通过静态快照检查。
    let line = |stage: &Stage<Monospace>| {
        let mut sample = None;
        stage.draw_commands(|cmd| {
            if let Paint::Text(t) = cmd.paint
                && t.text.content.as_ref() == "第二句"
                && cmd.opacity > 0.
            {
                assert!(sample.is_none(), "同一句不应叠印两种字号");
                let size = cmd.font_size.unwrap_or(t.text.style.metrics().size) * cmd.scale;
                sample = Some((cmd.rect.center().1, size));
            }
        });
        sample.expect("visible lyric")
    };
    let (start, small) = line(&stage);
    p.advance(200);
    assert!(p.trace().ends_with("spectrum false\n"));
    stage.handle(
        Input::Command(HostCommand::Upsert(Box::new(p.snapshot()))),
        now,
    );
    now += Duration::from_millis(50);
    stage.advance(0.05, now);
    let (during, middle) = line(&stage);
    settle(&mut stage, &mut now);
    let (end, big) = line(&stage);
    assert!(start > during && during > end, "{start} → {during} → {end}");
    near(start - end, 30.);
    near(small, 15.);
    near(big, 24.);
    assert!(small < middle && middle < big, "{small} → {middle} → {big}");
}

#[test]
fn lyrics_stay_expandable_and_readable_without_timeline_or_output() {
    let mut p = Playback::start();
    p.send("fixture.device", Some("absent"));
    p.settings("#000000", false);
    p.session("plain");
    p.present(Some(Presentation::Expanded));
    p.advance(300);
    p.send(
        "island.media.lyrics.1",
        Some("[01:04]这是一句稍长的歌词，需要给文字留出足够的空间\n[01:06]下一句"),
    );
    p.sync();
    let large = expanded(&p.snapshot());
    assert_eq!(large.size, Size::new(480., 260.));
    assert!(primitive(&large, "1:line:1").rect.height >= 28.);
    assert!(
        matches!(&primitive(&large, "1:line:1").paint, Paint::Text(t)
        if t.text.color == Some(Color::TEXT_PRIMARY) && t.text.style.metrics().size == 24.
        && matches!(t.text.scroll, Some(TextScroll::Progress(_))))
    );
    p.click(&large, "fold");
    let folded = assert_folded(&p.snapshot(), true);
    assert!(has_text(&folded, "下一句"));
    p.click(&folded, "expand");
    assert_eq!(expanded(&p.snapshot()).size, large.size);
}

#[test]
fn wheel_selects_lyrics_and_keeps_the_page_through_a_player_gap() {
    let p = Playback::start();
    p.session("seekable");
    p.present(Some(Presentation::Expanded));
    let (mut stage, mut now) = open_stage(&p, p.snapshot());
    let mut slider = None;
    stage.draw_commands(|cmd| {
        if cmd.node == &NodeId::Stable(Identity::Key("1:seek".into())) && cmd.interactive {
            slider = Some(cmd.rect);
        }
    });
    let slider = slider.unwrap();
    let mut end = slider.midpoint();
    end.x += slider.width * 0.25;
    stage.handle(Input::Down(slider.midpoint(), Gesture::Left), now);
    stage.handle(Input::Move(end), now);
    settle(&mut stage, &mut now);
    let mut highlighted = false;
    stage.draw_commands(|cmd| {
        if cmd.node == &NodeId::Stable(Identity::Key("1:seek".into())) {
            highlighted = cmd.button_feedback == 2. && cmd.thumb_radius > 0.;
        }
    });
    assert!(highlighted, "拖动进度时宿主应高亮轨道并显示定位点");
    stage.handle(Input::Up(end), now);
    assert!(p.host.route(stage.drain_events().next().unwrap()));
    p.sync();
    assert!(p.trace().contains("seek 93.75"));
    stage.handle(
        Input::Command(HostCommand::Upsert(Box::new(p.snapshot()))),
        now,
    );
    stage.handle(
        Input::Wheel {
            point: end,
            delta: -120,
        },
        now,
    );
    route_page(&p, &mut stage, now);
    settle(&mut stage, &mut now);
    p.advance(300);
    for (event, text) in [
        ("island.media.lyrics.1", "第一首"),
        ("island.media.lyrics.2", "第二首"),
    ] {
        if text == "第二首" {
            p.session("closed");
            let frozen = p.snapshot();
            assert!(
                matches!(&primitive(&expanded(&frozen), "1:line:1").paint, Paint::Text(t)
                if matches!(t.text.scroll, Some(TextScroll::Progress(b)) if b.deadline(1.).is_none()))
            );
            stage.handle(Input::Command(HostCommand::Upsert(Box::new(frozen))), now);
            p.advance(800);
            assert!(p.host.drain().is_empty());
            p.session("track:新歌");
            stage.handle(
                Input::Command(HostCommand::Upsert(Box::new(p.snapshot()))),
                now,
            );
            settle(&mut stage, &mut now);
            p.advance(300);
        }
        p.send(event, Some(&format!("[00:10]{text}\n[01:50]下一句")));
        p.sync();
        stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(p.snapshot()))),
            now,
        );
        settle(&mut stage, &mut now);
        let mut visible = false;
        stage.draw_commands(|cmd| {
            assert!(!matches!(
                cmd.paint,
                Paint::Slider(_)
                    | Paint::Button(_)
                    | Paint::Series(_)
                    | Paint::Image(..)
                    | Paint::Symbol(_)
            ));
            visible |= matches!(cmd.paint, Paint::Text(run) if run.text.content.as_ref() == text);
        });
        assert!(visible, "换曲后仍应显示{text}的歌词");
    }
}

#[test]
fn reopening_remembers_the_last_page_and_details_without_reversing_navigation() {
    let p = Playback::with_session("plain", Clock::Virtual, "");
    p.present(Some(Presentation::Expanded));
    p.click(&expanded(&p.snapshot()), "fold");
    let (mut stage, mut now) = open_stage(&p, p.snapshot());
    let showing_lyrics = |stage: &Stage<Monospace>| {
        let mut lyrics = false;
        stage.draw_commands(|cmd| {
            lyrics |=
                matches!(cmd.paint, Paint::Text(run) if &*run.text.content == "正在匹配歌词…");
        });
        lyrics
    };
    let point = stage.frame().blobs.last().unwrap().contour.center;
    stage.handle(Input::Wheel { point, delta: -120 }, now);
    route_page(&p, &mut stage, now);
    settle(&mut stage, &mut now);
    assert!(showing_lyrics(&stage));

    stage.handle(Input::OutsideDown, now);
    p.present(Some(Presentation::Compact));
    // 0.4.7 在翻页通知后就能保存首显页，收起时不再重排两页。
    assert!(p.host.try_recv().is_none());
    p.session("track:新歌");
    let compact = p.snapshot();
    assert_folded(&compact, false);
    stage.handle(Input::Command(HostCommand::Upsert(Box::new(compact))), now);
    settle(&mut stage, &mut now);
    // 键盘没有 Compact 命中图元，须在收到 expanded 之前就能打开歌词。
    stage.handle(Input::BeginNavigation, now);
    stage.handle(Input::Key(NavigationKey::Enter), now);
    settle(&mut stage, &mut now);
    assert!(showing_lyrics(&stage));
    p.present(Some(Presentation::Expanded));
    stage.handle(Input::Command(p.host.try_recv().unwrap()), now);
    settle(&mut stage, &mut now);
    assert!(showing_lyrics(&stage));
    p.advance(300);
    p.send(
        "island.media.lyrics.1",
        Some("[00:01]春\n[01:00]夏\n[01:10]秋\n[01:20]冬"),
    );
    p.sync();
    let lyrics = assert_folded(&p.snapshot(), false);
    let visible: Vec<_> = lyrics
        .primitives
        .iter()
        .filter(|p| p.opacity > 0. && (p.path.slot == Slot::Center || p.page == Some(1)))
        .collect();
    assert_eq!(visible.len(), 4);
    assert!(visible[0].rect.y < 35. && visible[3].rect.bottom() >= 125.);
    assert!(
        matches!(&visible[1].paint, Paint::Text(t) if t.text.content.as_ref() == "夏"
        && t.text.color == Some(DEFAULT_ACCENT) && visible[1].rect.height >= t.text.style.metrics().line_height)
    );
    stage.handle(Input::Key(NavigationKey::PageUp), now);
    route_page(&p, &mut stage, now);
    settle(&mut stage, &mut now);
    assert!(!showing_lyrics(&stage));

    p.present(None);
    p.session("closed");
    p.advance(1800);
    assert_eq!(p.host.drain(), [HostCommand::End(playback_id())]);
    p.session("plain");
    let next = p.snapshot();
    assert_folded(&next, true);
    let (reopened, _) = open_stage(&p, next);
    assert!(!showing_lyrics(&reopened));
}

#[test]
fn reload_does_not_transfer_a_press_or_queued_click_to_another_player() {
    let mut p = Playback::start();
    let spec = p.host.plugins()[0].clone();
    p.session("plain");
    let old = p.snapshot();
    let old_layout = expanded(&old);
    let (mut stage, now) = open_stage(&p, old);
    let pause = primitive(&old_layout, "1:pause");
    let mut point = None;
    stage.draw_commands(|cmd| {
        if cmd.node == &pause.id {
            point = Some(cmd.rect.midpoint());
        }
    });
    let point = point.unwrap();
    stage.handle(Input::Down(point, Gesture::Left), now);

    // 两代都从 1 开始编号，播放器换了，曲目、暂停键和屏幕位置都没变。
    stage.handle(Input::Reload("media".into()), now);
    // SAFETY: 新旧代只加载同一份受信任的插件与测试模块。
    assert_eq!(
        unsafe { p.host.reload(spec, None) }.unwrap(),
        UnloadResult::Exited
    );
    p.session("other-player");
    stage.handle(
        Input::Command(HostCommand::Upsert(Box::new(p.snapshot()))),
        now,
    );
    stage.handle(Input::Up(point), now);
    assert!(stage.drain_events().next().is_none());
    p.click(&old_layout, "1:pause");
    assert!(!p.trace().contains("control "));

    stage.handle(Input::Down(point, Gesture::Left), now);
    stage.handle(Input::Up(point), now);
    assert!(p.host.route(stage.drain_events().next().unwrap()));
    p.sync();
    assert!(p.trace().contains("control pause"));
}

#[test]
fn expanded_host_timer_resumes_across_reload_and_goes_quiet_in_compact() {
    let mut p = Playback::with_session("plain", Clock::Host, "");
    assert_timeline(&expanded(&p.snapshot()), 64, 125);
    // The current VM advances from 63 to 64. Its successor samples 64 at startup.
    p.send("fixture.position", Some("63"));
    let started = Instant::now();
    p.present(Some(Presentation::Expanded));
    wait_for_host_tick(&p.host, 63, started);

    let spec = p.host.plugins()[0].clone();
    let started = Instant::now();
    // SAFETY: Both generations load the same trusted media plugin and fixture modules.
    let previous = unsafe { p.host.reload(spec, None) }.unwrap();
    assert_eq!(previous, UnloadResult::Exited);
    // The router replays Expanded to the successor without another Stage event.
    wait_for_host_tick(&p.host, 64, started);
    p.present(Some(Presentation::Compact));
    p.drain_transition();
    assert!(
        p.host.recv_timeout(Duration::from_millis(1250)).is_none(),
        "Compact received another command after its Presentation callback"
    );
}

#[test]
fn details_button_and_live_settings_control_the_timeline_and_accent() {
    let mut p = Playback::start();
    preview::check(&p.host, "media", "playback", "海岸线");
    p.session("plain");
    p.present(Some(Presentation::Expanded));
    let large = expanded(&p.snapshot());
    let toggle = primitive(&large, "fold");
    assert_eq!(toggle.path.slot, Slot::Trailing);
    assert_eq!((toggle.rect.width, toggle.rect.height), (54., 44.));
    p.assert_timers(1);
    p.click(&large, "fold");
    let folded = assert_folded(&p.snapshot(), true);
    p.assert_no_updates();
    p.send("fixture.position", Some("71"));
    p.click(&folded, "expand");
    assert_timeline(&expanded(&p.snapshot()), 71, 125);
    p.assert_timers(1);

    p.settings("#FF9F0A", false);
    let changed = p.snapshot();
    let volume_only = expanded(&changed);
    assert_eq!(progress(&volume_only), None);
    assert!(has_text(&volume_only, "60%"));
    p.click(&volume_only, "fold_volume");
    let folded = assert_folded(&p.snapshot(), true);
    p.click(&folded, "show_volume");
    assert!(has_text(&expanded(&p.snapshot()), "60%"));
    let amber = Color::SEMANTIC_WARNING;
    assert_eq!(changed.accent, Some(amber));
    bars(&compact(&changed, None), amber);
    let badge = primitive(&volume_only, "cover_icon");
    assert_eq!((badge.rect.width, badge.radius), (64., 20.));
    assert!(matches!(&badge.paint, Paint::Symbol(s) if s.badge == Some(amber.with_alpha(0.2))));
    p.assert_no_updates();
    p.send("fixture.position", Some("88"));
    p.settings("#30D158", true);
    let restored = p.snapshot();
    assert_timeline(&expanded(&restored), 88, 125);
    assert_eq!(restored.accent, Some(Color::SEMANTIC_POSITIVE));
    p.session("seekable");
    assert!(
        matches!(primitive(&expanded(&p.snapshot()), "1:seek").paint,
        Paint::Slider(bar) if bar.color == Some(Color::SEMANTIC_POSITIVE.with_alpha(0.75)))
    );
    p.assert_timers(1);
}

#[test]
fn invalid_config_uses_header_defaults_and_keeps_the_expanded_timeline_running() {
    let mut p = Playback::with_session(
        "plain",
        Clock::Virtual,
        "[plugins.media.settings]\naccent = 42\nshow_progress = 'false'\n",
    );
    let assert_defaults = |p: &Playback, elapsed| {
        let snapshot = p.snapshot();
        assert_eq!(snapshot.accent, Some(DEFAULT_ACCENT));
        assert_timeline(&expanded(&snapshot), elapsed, 125);
    };
    let diagnostics = &p.host.plugins()[0].settings_diagnostics;
    assert!(diagnostics.iter().any(|d| d.key == "accent"));
    assert!(diagnostics.iter().any(|d| d.key == "show_progress"));
    assert_defaults(&p, 64);
    p.assert_timers(0);
    p.present(Some(Presentation::Expanded));
    p.second();
    assert_defaults(&p, 65);

    p.settings("#FF9F0A", true);
    assert_eq!(p.snapshot().accent, Some(Color::SEMANTIC_WARNING));
    p.assert_timers(1);
}

#[test]
fn published_views_keep_the_selected_accent_but_use_readable_ink_on_black() {
    let mut p = Playback::start();
    p.session("plain");
    for rgb in [0x102870, 0x000000] {
        p.settings(format!("#{rgb:06x}"), true);
        let snapshot = p.snapshot();
        let accent = snapshot.accent.unwrap();
        assert_eq!(accent, Color::rgb(rgb));
        let large = expanded(&snapshot);
        bars(&compact(&snapshot, None), Color::TEXT_PRIMARY);
        assert!(matches!(&primitive(&large, "cover_icon").paint,
            Paint::Symbol(s) if s.color == Some(Color::TEXT_PRIMARY)));
        bars(&large, Color::TEXT_PRIMARY);
        // 深色强调色也不能淹没进度条或让播控多出彩底。
        assert!(matches!(primitive(&large, "bar").paint,
            Paint::Progress(p) if p.color == Some(Color::TEXT_TERTIARY)));
        assert!(matches!(&primitive(&large, "1:pause").paint,
            Paint::Button(b) if b.accent.unwrap().a == 0));
    }
    p.settings("#102870", true);
    p.session("seekable");
    assert!(
        matches!(primitive(&expanded(&p.snapshot()), "1:seek").paint,
        Paint::Slider(bar) if bar.color.is_some_and(|tint| tint.b > tint.g && tint.g > tint.r))
    );
}

#[test]
fn absent_closed_and_failed_sessions_end_playback_and_unload_cancels_subscriptions() {
    let mut p = Playback::with_session("error", Clock::Virtual, "");
    assert!(p.trace().lines().any(|s| s == "watch island.media"));
    assert_eq!(
        p.host.try_recv(),
        None,
        "failed initial read published an Activity"
    );
    let warnings = || {
        p.trace()
            .lines()
            .filter(|s| s.starts_with("warn ") && s.contains("fixture media read failed"))
            .count()
    };
    assert_eq!(warnings(), 1);
    p.session("error");
    assert_eq!(p.host.try_recv(), None);
    assert_eq!(warnings(), 1, "the same read failure was logged again");
    p.assert_quiet();
    for scenario in ["absent", "closed", "error"] {
        p.session("plain");
        p.present(Some(Presentation::Expanded));
        p.snapshot();
        p.assert_timers(1);
        p.session(scenario);
        assert_timeline(&expanded(&p.snapshot()), 64, 125);
        p.advance(1799);
        assert!(p.host.drain().is_empty());
        p.advance(1);
        assert_eq!(p.host.drain(), [HostCommand::End(playback_id())]);
        p.assert_quiet();
        p.present(None);
    }
    assert_eq!(
        warnings(),
        2,
        "a new read failure after recovery must warn again"
    );
    p.session("plain");
    p.present(Some(Presentation::Expanded));
    p.snapshot();
    p.assert_timers(1);
    let before_unload = p.trace();
    assert_eq!(p.host.unload("media"), UnloadResult::Exited);
    p.assert_timers(0);
    assert!(
        p.trace()
            .strip_prefix(&before_unload)
            .unwrap()
            .lines()
            .any(|s| s == "unwatch"),
        "unload did not cancel the media watch"
    );
    assert_eq!(p.host.drain(), [HostCommand::End(playback_id())]);
}

#[test]
fn final_fractional_second_fills_the_bar_and_stops_progress_updates() {
    let p = Playback::start();
    p.session("last");
    p.present(Some(Presentation::Expanded));
    let before = expanded(&p.snapshot());
    assert!(has_text(&before, "2:04") && has_text(&before, "-0:02"));
    p.assert_timers(1);
    p.second();
    let last = expanded(&p.snapshot());
    assert!(has_text(&last, "2:05") && has_text(&last, "-0:01"));
    near(progress(&last).unwrap(), 125.25 / 125.5);
    p.second();
    let end = expanded(&p.snapshot());
    assert!(has_text(&end, "-0:00"));
    assert_eq!(progress(&end), Some(1.));
    p.assert_no_updates();
}
