//! 真实 LuaJIT、JSON 模块和偏好会话；定位、网络和时钟均可离线回放。
#[path = "common/activity.rs"]
mod activity;
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code, reason = "共用插件夹具和有界接收")]
#[path = "runtime/support.rs"]
mod support;

use activity::{button, change, click, expanded, present, step, view_after};
use island_core::{
    activity::{
        ActivityId, ActivitySnapshot, AlertEndReason, AlertSnapshot, HostCommand, Presentation,
    },
    arbiter::Owner,
    geometry::{Contour, Point, Viewport},
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Slot},
    prefs::{Action, PrefsNode, SettingType, SettingValue},
    stage::{Gesture, Input, Stage, StageEvent},
    view::{CanvasBrush, CanvasOp, CanvasScroll, Color, Rect, Size, ViewKind},
};
use island_script::{PluginHost, PluginRouter, PrefsSession, UnloadResult, discover};
use prefs::page as prefs_page;
use std::{fs, sync::mpsc, time::Duration};
use support::{Fixture, next};

const CITIES: &str = r#"
[plugins.weather.settings]
cities = [
    { id = "hz", name = "杭州", latitude = 30.29365, longitude = 120.16142 },
    { id = "bj", name = "北京", latitude = 39.9, longitude = 116.4 },
    { id = "heb", name = "哈尔滨", latitude = 45.75, longitude = 126.65 },
]
"#;

const METEO: &str = "provider = 'open_meteo'\n";

const REPORT: &str = r#"forecast {
    "current":{"temperature_2m":17.5,"time":"2026-12-31T21:45","weather_code":80,"is_day":0,"wind_speed_10m":3.6,"wind_direction_10m":359,
        "wind_gusts_10m":6.3,"apparent_temperature":15.3,"relative_humidity_2m":79,"visibility":13820,"uv_index":0},
    "daily":{"time":["2026-12-31","2027-01-01","2027-01-02","2027-01-03","2027-01-04","2027-01-05","2027-01-06"],
        "temperature_2m_min":[9.8,-12.4,null,-0.1,2,4,8],"temperature_2m_max":[21.2,-1,3.6,6,8,10,13.1],
        "weather_code":[80,0,2,3,61,71,95],"precipitation_probability_max":[98,0,null,31,42,62,100],
        "sunrise":["2026-12-31T05:22"],"sunset":["2026-12-31T18:34"]},
    "hourly":{"time":["2026-12-31T21:00","2026-12-31T22:00","2026-12-31T23:00","2027-01-01T00:00","2027-01-01T01:00","2027-01-01T02:00","2027-01-01T03:00"],
        "temperature_2m":[42,16.9,null,-1.8,-0.1,1.9,3.3],"weather_code":[80,63,61,2,0,71,3],"is_day":[0,0,0,0,0,0,0],
        "precipitation_probability":[98,85,null,75,30,0,9],"rain":[44,2.1,1.3,null,0.4,0,0.1],"showers":[0,0.3,0.2,0,0,0,0.1]}
}"#;

const REALTIME: &str = r#"realtime {"code":200,"data":{
    "obsTime":"2026-12-31T22:37+08:00","temp":"-1","icon":"104","text":"阴","feelsLike":"-4",
    "windDir":"西北风","windSpeed":"11","humidity":"33","pressure":"1022","vis":"30"}}"#;
const HOURLY: &str = r#"24h {"code":200,"data":[
    {"fxTime":"2026-12-31T23:00+08:00","temp":"-2","icon":"150","pop":"3","precip":"0.0"},
    {"fxTime":"2027-01-01T00:00+08:00","temp":"-3","icon":"400","pop":"78","precip":"1.2"},
    null,{"fxTime":"bad","temp":"99","icon":"100","pop":"31"},
    {"fxTime":"2027-01-01T03:00+08:00","temp":"-7","icon":"151","pop":"110","precip":"-1"},
    {"fxTime":"2027-01-01T04:00+08:00","temp":"-8","icon":"302","pop":"0","precip":"2.3"},
    {"fxTime":"2027-01-01T05:00+08:00","temp":"-9","icon":"104"}]}"#;
const DAILY: &str = r#"7d {"code":200,"data":[
    {"fxDate":"2026-12-31","tempMin":"-4","tempMax":"0","sunrise":"07:25","sunset":"17:15","uvIndex":"1"},
    {"fxDate":"2027-01-01","tempMin":"-5","tempMax":"4","iconDay":"101","precip":"12.3"},
    null,{"fxDate":"2027-01-03","tempMin":"-2","tempMax":"7","iconDay":"100","precip":"0.0"},
    {"fxDate":"2027-01-04","iconDay":"999"},{"fxDate":"2027-01-05","iconDay":"501"},
    {"fxDate":"2027-01-06","tempMin":"-6","tempMax":"9","iconDay":"400","precip":"0.1"}]}"#;

const XIAOMI_GEO: &str = r#"xgeo [{"affiliation":"浙江, 中国","key":"weathercn:101210106","latitude":"30.2937","longitude":"120.1614","locationKey":"weathercn:101210106","name":"杭州","status":0}]"#;
const XIAOMI_ALL: &str = r#"xall {"current":{"pubTime":"2026-12-31T08:30:00+08:00","temperature":{"unit":"℃","value":"12.6"},"feelsLike":{"unit":"℃","value":"10.4"},"humidity":{"unit":"%","value":"65"},"pressure":{"unit":"hPa","value":"1012"},"visibility":{"unit":"km","value":"12.5"},"uvIndex":"3","weather":"1","wind":{"speed":{"unit":"km/h","value":"14.4"},"direction":{"unit":"°","value":"90.0"}}},"forecastDaily":{"pubTime":"2026-12-31T00:00:00+08:00","temperature":{"value":[{"from":"19","to":"8"},{"from":"20","to":"9"},{"from":"21","to":"10"},{"from":"22","to":"11"},{"from":"18","to":"7"},{"from":"16","to":"5"},{"from":"17","to":"6"},{"from":"19","to":"8"},{"from":"20","to":"9"},{"from":"21","to":"10"},{"from":"22","to":"11"},{"from":"18","to":"7"},{"from":"16","to":"5"},{"from":"17","to":"6"}]},"weather":{"value":[{"from":"1","to":"2"},{"from":"0","to":"1"},{"from":"3","to":"4"},{"from":"2","to":"2"},{"from":"7","to":"8"},{"from":"14","to":"15"},{"from":"16","to":"17"},{"from":"1","to":"2"},{"from":"0","to":"1"},{"from":"3","to":"4"},{"from":"2","to":"2"},{"from":"7","to":"8"},{"from":"14","to":"15"},{"from":"16","to":"17"}]},"sunRiseSet":{"value":[{"from":"2026-12-31T07:00:00+08:00","to":"2026-12-31T17:00:00+08:00"},{"from":"2027-01-01T07:01:00+08:00","to":"2027-01-01T17:01:00+08:00"},{"from":"2027-01-02T07:01:00+08:00","to":"2027-01-02T17:02:00+08:00"},{"from":"2027-01-03T07:02:00+08:00","to":"2027-01-03T17:02:00+08:00"},{"from":"2027-01-04T07:02:00+08:00","to":"2027-01-04T17:03:00+08:00"},{"from":"2027-01-05T07:03:00+08:00","to":"2027-01-05T17:03:00+08:00"},{"from":"2027-01-06T07:03:00+08:00","to":"2027-01-06T17:04:00+08:00"}]},"precipitationProbability":{"value":["0","5","60","30","80","10","20","0","5","60","30","80","10","20"]}},"forecastHourly":{"temperature":{"pubTime":"2026-12-31T09:00:00+08:00","value":[13,14,15,16,15,14,13,12]},"weather":{"value":[1,1,2,3,4,1,0,0]}}}"#;
const XIAOMI_HOURLY: &str = r#"xhourly {"desc":"多云转晴","temperature":{"pubTime":"2026-12-31T09:00:00+08:00","value":[13,14,15,16,15,14,13,12]},"weather":{"value":[1,1,2,3,4,1,0,0]},"precipitationProbability":{"value":[10,20,35,45,50,15,0,0]},"wind":{"value":[{"datetime":"2026-12-31T09:00:00.000+08:00","speed":"10.8","direction":"90"},{"datetime":"2026-12-31T10:00:00.000+08:00","speed":"11.0","direction":"100"},{"datetime":"2026-12-31T11:00:00.000+08:00","speed":"12.0","direction":"100"},{"datetime":"2026-12-31T12:00:00.000+08:00","speed":"12.0","direction":"100"},{"datetime":"2026-12-31T13:00:00.000+08:00","speed":"12.0","direction":"100"},{"datetime":"2026-12-31T14:00:00.000+08:00","speed":"12.0","direction":"100"}]}}"#;

const HTTP: &str = r#"
local pending, late, urls, now = {}, {}, {}, 1700000000
-- 单插件夹具只收快照；沿用宿主授权校验并记录发起展开的次数。
local expand, expansions = island.expand, 0
island.expand = function(act)
    expand(act)
    assert(act.state.article)
    expansions = expansions + 1
end
local fail_start
local stoeaves_on, xiaomi_on, meteo_on = true, false, true
local function failing(id)
    if fail_start == "all" or fail_start == id then return true end
    return fail_start ~= nil and ("," .. fail_start .. ","):find("," .. id .. ",", 1, true) ~= nil
end
island.secrets.get = function() error("天气不再读取凭据") end
local function schedule(id, fn)
    assert(not pending[id], id)
    pending[id] = fn
    return function() late[id], pending[id] = fn, nil end
end
os.time = function() return now end
island.after = function(ms, fn)
    assert(ms == 900000)
    return { cancel = schedule("timer", fn) }
end
-- 业务夹具不装定位 DLL，连首次授权也只走脚本替身。
local fix, reply, attempts, denied = nil, nil, 0
package.loaded["island.location"] = { request = function()
    assert(not fix)
    attempts = attempts + 1
    if denied then return nil, "denied" end
    fix = {
        poll = function(self)
            assert(self == fix)
            if reply == "pending" then return end
            local lat, lon = reply:match("^(%S+) (%S+)$")
            if not lat then return nil, reply end
            return { latitude = tonumber(lat), longitude = tonumber(lon) }
        end,
        cancel = function(self) assert(self == fix); fix = nil end,
    }
    return fix
end }
island.every = function(ms, fn)
    if ms == 300000 then return { cancel = schedule("poll", fn) } end
    assert(ms == 250 and fix)
    return { cancel = schedule("fix", fn) }
end
island.on("step", function(input)
    local id, data = input:match("^(%S+)%s*(.*)$")
    if id == "idle" then assert(not next(pending) and not fix)
    elseif id == "poll" then now = now + 300; assert(pending.poll)()
    elseif input == "xiaomi on" then xiaomi_on = true
    elseif input == "stoeaves off" then stoeaves_on = false
    elseif input == "open_meteo off" then meteo_on = false
    elseif id == "sync" then
    elseif id == "expansions" then assert(expansions == tonumber(data))
    elseif id == "fail_start" then fail_start = data
    elseif id == "deny" then denied = true
    elseif id == "attempts" then assert(attempts == tonumber(data))
    elseif id == "fix" or id == "!fix" then
        reply = data
        local tasks = id == "fix" and pending or late
        assert(tasks.fix)()
    elseif id == "url" then assert(urls[#urls]:find(data, 1, true), urls[#urls])
    elseif id == "count" then assert(#urls == tonumber(data), "urls=" .. #urls .. " want " .. data)
    else
        local tasks = id:sub(1,1) == "!" and late or pending
        id = id:gsub("^!", "")
        local fn = assert(tasks[id], id)
        tasks[id] = nil
        if id == "timer" then now = now + 900; fn()
        elseif data == "timeout" then fn(nil, "timeout")
        else fn({status = data == "denied" and 403 or 200, body = data}) end
    end
    island.activity {id = "receipt"}
end)
return { request_async = function(opts, callback)
    assert(opts.timeout_ms <= 10000 and not opts.headers and not opts.body and not opts.follow_redirects)
    local url = opts.url
    if url:match("^https://www%.nmc%.cn/rest/findAlarm%?pageNo=%d+&pageSize=200$") then
        urls[#urls + 1] = url
        return schedule("warnings", callback)
    end
    local article = url:match("^https://www%.nmc%.cn/publish/alarm/(%d+_%d+)%.html$")
    if article then
        urls[#urls + 1] = url
        return schedule(article, callback)
    end
    local id = url:match("^https://photon%.komoot%.io/api/%?") and "search"
        or url:match("^https://api%.open%-meteo%.com/v1/(forecast)%?")
        or url:match("^https://api%.bigdatacloud%.net/data/(reverse)%-geocode%-client%?latitude=%-?%d+%.%d&longitude=%-?%d+%.%d&localityLanguage=zh$")
        or url:match("^https://api%.stoeaves%.com/weather/(%w+)%?lat=%-?%d+%.%d+&lon=%-?%d+%.%d+$")
    local xiaomi
    if not id then
        local root = "^https://weatherapi%.market%.xiaomi%.com/wtr%-v3/"
        if url:match(root .. "location/city/geo%?latitude=%-?%d+%.%d+&longitude=%-?%d+%.%d+&locale=zh_cn$") then
            xiaomi = "xgeo"
        elseif url:match(root .. "weather/all%?latitude=%-?%d+%.%d+&longitude=%-?%d+%.%d+&locationKey=weathercn:%d+&days=15&appKey=weather20151024&sign=zUFJoAR2ZVrDy1vF3D07&isGlobal=false&locale=zh_cn$") then
            xiaomi = "xall"
        elseif url:match(root .. "weather/forecast/hourly%?latitude=%-?%d+%.%d+&longitude=%-?%d+%.%d+&locationKey=weathercn:%d+&appKey=weather20151024&sign=zUFJoAR2ZVrDy1vF3D07&isGlobal=false&locale=zh_cn$") then
            xiaomi = "xhourly"
        end
        assert(xiaomi, url)
        if not xiaomi_on then return nil, "xiaomi off" end
        id = xiaomi
    elseif (id == "realtime" or id == "24h" or id == "7d") and not stoeaves_on then
        return nil, "stoeaves off"
    elseif id == "forecast" and not meteo_on then
        return nil, "open_meteo off"
    end
    assert(xiaomi or id == "search" or id == "reverse" or id == "forecast" or id == "realtime" or id == "24h" or id == "7d")
    urls[#urls + 1] = url
    if id == "reverse" then assert(opts.timeout_ms == 3000) end
    if failing(id) then return nil, "private detail" end
    if id == "forecast" then
        assert(url:find("forecast_hours=7", 1, true) and url:find("wind_speed_unit=ms", 1, true))
        assert(url:find("hourly=temperature_2m,weather_code,is_day", 1, true) and url:find("timezone=auto", 1, true))
        assert(url:find("uv_index", 1, true) and url:find("daily=temperature_2m_max,temperature_2m_min", 1, true))
        assert(url:find("forecast_days=7", 1, true) and url:match("daily=[^&]*weather_code,precipitation_probability_max"))
        assert(not url:find("name=", 1, true))
    elseif xiaomi == "xgeo" then
        assert(url:match("latitude=%-?%d+%.%d%d%d%d&longitude=%-?%d+%.%d%d%d%d"))
    elseif xiaomi then
        assert(url:find("locationKey=weathercn:101210106", 1, true))
    end
    return schedule(id, callback)
end }
"#;

fn files(config: &str, live: bool) -> Fixture {
    let f = Fixture::new();
    fs::write(f.dir.join("config.toml"), config).unwrap();
    f.install_with_http("weather", (!live).then_some(HTTP));
    let libs = ["json"];
    f.install_modules(&cdylib::build(&libs, false), &libs);
    let dir = f.dir.join("plugins/weather");
    fs::create_dir(&dir).unwrap();
    fs::rename(f.dir.join("plugins/weather.lua"), dir.join("init.lua")).unwrap();
    fs::rename(f.dir.join("plugins/island"), dir.join("island")).unwrap();
    fs::copy(
        "../../plugins/weather/warnings.lua",
        dir.join("warnings.lua"),
    )
    .unwrap();
    f
}

fn activity_id() -> ActivityId {
    ActivityId::new("weather", "forecast")
}

fn compact(s: &ActivitySnapshot, expanded: Option<&Layout>) -> Layout {
    layout::compact(&s.views, 1280., CompactKind::Single, expanded, &Monospace)
}

fn text_rect(view: &Layout, value: &str) -> Option<Rect> {
    // 城市列表也有地名和缓存读数，预报只查固定槽和首页。
    view.primitives.iter().find_map(|p| match &p.paint {
        Paint::Text(t) if p.page.unwrap_or(0) == 0 && t.text.content.as_ref() == value => {
            Some(p.rect)
        }
        _ => None,
    })
}

fn has(view: &Layout, value: &str) -> bool {
    text_rect(view, value).is_some()
}

fn tab<'a>(view: &'a Layout, label: &str) -> &'a layout::Primitive {
    view.primitives
        .iter()
        .find(|p| matches!(&p.paint, Paint::Choice(c) if c.label.as_ref() == label && !c.disabled))
        .unwrap_or_else(|| panic!("缺少预报选项 {label}"))
}

fn select(host: &PluginHost, view: &Layout, label: &str) {
    let option = tab(view, label);
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner: Owner::Activity(activity_id()),
        node: option.id.clone(),
        path: option.path.clone(),
        toggle: None,
    }));
}

fn refreshing(view: &Layout) -> bool {
    view.primitives
        .iter()
        .any(|p| matches!(&p.paint, Paint::Button(b) if b.accessible_name.as_deref() == Some("刷新天气") && b.loading))
}

fn forecast_icons(view: &Layout) -> usize {
    view.primitives
        .iter()
        .filter(|p| {
            matches!(&p.paint, Paint::Canvas(c) if c.width == c.height)
                && p.path.slot == Slot::Bottom
        })
        .count()
}

fn curves(view: &Layout) -> Vec<(Point, Point)> {
    let p = view
        .primitives
        .iter()
        .find(|p| p.id == NodeId::Stable(Identity::Key("trend".into())))
        .unwrap();
    let Paint::Canvas(c) = &p.paint else {
        panic!("缺少气温曲线")
    };
    let point = |(x, y)| Point {
        x: p.rect.x + x * p.rect.width / c.width,
        y,
    };
    c.ops
        .iter()
        .filter_map(|op| match op {
            CanvasOp::Bezier { from, to, .. } => Some((point(*from), point(*to))),
            _ => None,
        })
        .collect()
}

#[track_caller]
fn readings(view: &Layout, values: &[&str]) {
    for value in values {
        assert!(has(view, value), "缺少 {value}");
    }
}

fn marker(view: &Layout) -> Option<f32> {
    view.primitives.iter().find_map(|p| match &p.paint {
        Paint::Canvas(c) if p.path.slot == Slot::Trailing => match c.ops.last()? {
            CanvasOp::Rect { rect, .. } => Some((34. - rect.center().1) / 30.),
            _ => None,
        },
        _ => None,
    })
}

fn brush_max_luminance(brush: &CanvasBrush) -> f32 {
    let luminance = |color: Color| {
        let channel = |value: u8| {
            let value = f32::from(value) / 255.;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    };
    match brush {
        CanvasBrush::Solid(color) => luminance(*color),
        CanvasBrush::Gradient(gradient) => gradient
            .stops
            .iter()
            .map(|(_, color)| luminance(*color))
            .fold(0., f32::max),
    }
}

fn op_max_luminance(op: &CanvasOp) -> f32 {
    match op {
        CanvasOp::Line { color, .. }
        | CanvasOp::Rect { color, .. }
        | CanvasOp::Path { color, .. }
        | CanvasOp::Arc { color, .. }
        | CanvasOp::Bezier { color, .. } => brush_max_luminance(color),
        CanvasOp::Clip { ops, .. } => ops.iter().map(op_max_luminance).fold(0., f32::max),
    }
}

fn movement(view: &Layout) -> Option<CanvasScroll> {
    view.primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Canvas(c) => c.scroll,
            _ => None,
        })
        .min_by_key(|s| s.period_ms)
}

#[test]
#[ignore = "使用公开的杭州中心坐标验证 Open-Meteo 和实际异步 HTTP 模块"]
fn live_forecast_and_unload_during_refresh() {
    live_forecast(&format!("{CITIES}{METEO}"), "降水概率");
}

#[test]
#[ignore = "使用公开的杭州中心坐标和匿名 StoneLeaves 接口验证并发请求与卸载"]
fn live_stoeaves_forecast_and_unload_during_refresh() {
    live_forecast(CITIES, "降水 mm");
}

#[test]
#[ignore = "使用公开的杭州中心坐标验证小米天气实际异步接口"]
fn live_xiaomi_forecast_and_unload_during_refresh() {
    live_forecast(&format!("{CITIES}provider = 'xiaomi'\n"), "降水概率");
}

fn live_forecast(config: &str, daily_metric: &str) {
    let f = files(config, true);
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    loop {
        let Some(HostCommand::Upsert(s)) = host.recv_timeout(Duration::from_secs(13)) else {
            panic!("天气服务未返回可用结果");
        };
        let view = expanded(&s);
        assert!(!has(&view, "暂时无法获取天气，请重试"));
        if has(&view, "降水概率") {
            readings(&view, &["杭州", "气温", "最高", "最低"]);
            select(&host, &view, "六天");
            let HostCommand::Upsert(days) = next(&host) else {
                panic!("逐日预报切换失败")
            };
            let view = expanded(&days);
            readings(&view, &["当地日期", "最低气温", "最高气温", daily_metric]);
            assert_eq!(forecast_icons(&view), 6);
            // 午夜实况与逐日预报可能不同日。联网核对六组高低温，今天的温差用固定日期回放。
            let temperatures = view.primitives.iter().filter(|p| {
                p.path.slot == Slot::Bottom
                    && p.page == Some(0)
                    && matches!(&p.paint, Paint::Text(t) if t.text.content.ends_with('°'))
            });
            assert_eq!(temperatures.count(), 12);
            click(&host, &view, "刷新天气");
            let HostCommand::Upsert(loading) = next(&host) else {
                panic!("刷新失败")
            };
            assert!(
                expanded(&loading)
                    .primitives
                    .iter()
                    .any(|p| matches!(&p.paint, Paint::Button(b) if b.loading))
            );
            break;
        }
    }
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn district_signals_match_parent_towns_but_not_namesakes_or_siblings() {
    let f = files(
        r#"[plugins.weather.settings]
        warnings = true
        cities = [
            {id = "town", name = "七宝镇", region = "闵行区 · 上海市 · 中国", latitude = 31.15, longitude = 121.35},
            {id = "district", name = "西湖区", region = "杭州市 · 浙江省 · 中国", latitude = 30.25, longitude = 120.1},
        ]"#,
        false,
    );
    let mut host = f.start();
    step(&host, "count 1");
    let feed = r#"warnings {"code":0,"data":{"page":{"pageNo":1,"list":[
        {"alertid":"31011241600000_20231115060000","issuetime":"2023/11/15 06:00","title":"上海市闵行区气象台发布大风蓝色预警信号"},
        {"alertid":"31011541600000_20231115060100","issuetime":"2023/11/15 06:01","title":"上海市浦东新区气象台发布大风蓝色预警信号"},
        {"alertid":"36010341600000_20231115060200","issuetime":"2023/11/15 06:02","title":"江西省南昌市西湖区气象台发布雷电黄色预警信号"}
    ]}}}"#;
    let (home, banner) = deliver_warnings(&host, feed);
    assert!(has(&expanded(&home), "预警 1"));
    let view = layout::expanded(&banner.views, banner.views.expanded.size, 1280., &Monospace);
    readings(&view, &["上海市闵行区气象台", "大风蓝色预警"]);
    step(&host, "poll");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

fn send_reply(host: &PluginHost, feed: &str) {
    assert!(host.send(
        "weather",
        island_script::PluginEvent::Custom {
            name: "step".into(),
            payload: Some(feed.as_bytes().to_vec()),
        },
    ));
}

fn receipt(host: &PluginHost) {
    assert!(matches!(next(host), HostCommand::Upsert(s) if s.id.id.as_ref() == "receipt"));
}

fn deliver_warnings(host: &PluginHost, feed: &str) -> (Box<ActivitySnapshot>, Box<AlertSnapshot>) {
    send_reply(host, feed);
    let HostCommand::Upsert(snapshot) = next(host) else {
        panic!("缺少预警入口")
    };
    let HostCommand::Alert(alert) = next(host) else {
        panic!("缺少预警横幅")
    };
    assert!(alert.clickable && alert.channel.as_ref() == "warning");
    receipt(host);
    (snapshot, alert)
}

#[test]
fn dismissing_or_expiring_a_banner_clears_only_the_live_badge() {
    let f = files(&format!("{CITIES}warnings = true"), false);
    let mut host = f.start();
    step(&host, "count 1");
    let feed = r#"warnings {"code":0,"data":{"page":{"pageNo":1,"list":[
        {"alertid":"33010041600000_20231115061100","issuetime":"2023/11/15 06:11","title":"杭州市气象台发布雷电橙色预警信号"}
    ]}}}"#;
    let (home, alert) = deliver_warnings(&host, feed);
    let badge = |view: &Layout| {
        view.primitives
            .iter()
            .any(|p| p.id == NodeId::Stable(Identity::Key("signal".into())))
    };
    assert!(badge(&compact(&home, None)));
    // 点真实横幅的关闭按钮，宿主应结束提醒而不触发本体阅读。
    let screen = Rect::new(0., 0., 1280., 720.);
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
        Input::Configure("weather".into(), host.plugins()[0].policy.clone()),
        now,
    );
    stage.handle(Input::Command(HostCommand::Upsert(home)), now);
    stage.handle(Input::Command(HostCommand::Alert(alert)), now);
    for _ in 0..60 {
        now += Duration::from_millis(20);
        stage.advance(0.02, now);
    }
    let mut close = None;
    stage.draw_commands(|cmd| {
        if matches!(cmd.paint, Paint::Button(b) if b.accessible_name.as_deref() == Some("忽略本次预警")) {
            close = Some(cmd.rect.midpoint());
        }
    });
    let point = close.unwrap();
    stage.handle(Input::Down(point, Gesture::Left), now);
    stage.handle(Input::Up(point), now);
    let mut ended = false;
    for event in stage.drain_events() {
        if matches!(event, StageEvent::Click { .. } | StageEvent::AlertEnded(..)) {
            ended |= matches!(event, StageEvent::AlertEnded(_, _, AlertEndReason::User));
            assert!(host.route(event));
        }
    }
    assert!(ended);
    let quiet = step(&host, "expansions 0").unwrap();
    assert!(!badge(&compact(&quiet, None)) && !badge(&expanded(&quiet)));
    button(&expanded(&quiet), "查看多地预警");
    assert!(
        step(
            &host,
            "33010041600000_20231115061100 <div id=alarmtext>注意雷电。</div>"
        )
        .is_none()
    );
    step(&host, "poll");
    assert!(!badge(&compact(&step(&host, feed).unwrap(), None)));
    step(&host, "poll");
    let (fresh, next) = deliver_warnings(&host, &feed.replace("061100", "061200"));
    assert!(badge(&compact(&fresh, None)));
    assert!(host.route(StageEvent::AlertEnded(
        next.id,
        next.revision,
        AlertEndReason::Timeout
    )));
    let quiet = step(&host, "expansions 0").unwrap();
    assert!(!badge(&compact(&quiet, None)) && !badge(&expanded(&quiet)));
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn specified_regions_read_the_bulletin_and_fall_back_to_the_unparsed_title() {
    let f = files(
        r#"[plugins.weather.settings]
        warnings = true
        warning_regions = ["杭州市富阳区", "北京市朝阳区"]"#,
        false,
    );
    let mut host = f.start();
    step(&host, "count 1");
    let (home, first) = deliver_warnings(
        &host,
        r#"warnings {"code":0,"data":{"page":{"pageNo":1,"list":[
        {"alertid":"33011141600000_20231115061200","issuetime":"2023/11/15 06:12","title":"浙江省杭州市富阳区气象台发布大雾黄色预警信号","url":"https://example.org/"},
        {"alertid":"11010541600000_20231115061100","issuetime":"2023/11/15 06:11","title":"北京市朝阳区气象台发布道路结冰风险预警"},
        {"alertid":"22010441600000_20231115061100","issuetime":"2023/11/15 06:11","title":"吉林省长春市朝阳区气象台发布暴雨红色预警信号"}
    ]}}}"#,
    );
    button(&expanded(&home), "查看多地预警");
    step(&host, "count 2");
    send_reply(
        &host,
        r#"33011141600000_20231115061200 <div id=alarmtext><p>富阳区气象台发布大雾黄色预警信号：能见度&lt;500米。</p></div><div id="alarmtext"><p><strong>防御指南：</strong></p>减速慢行。<br>注意安全。</div><div>推荐服务</div>"#,
    );
    let HostCommand::Alert(updated) = next(&host) else {
        panic!("没有更新横幅摘要")
    };
    assert_eq!(updated.id, first.id);
    let view = layout::expanded(
        &updated.views,
        updated.views.expanded.size,
        1280.,
        &Monospace,
    );
    readings(&view, &["突发预警 · 2 条", "能见度<500米。"]);
    receipt(&host);
    assert!(host.route(StageEvent::AlertEnded(
        updated.id,
        updated.revision,
        AlertEndReason::Activated(1)
    )));
    let text = |view: &Layout| {
        button(view, "官网原文");
        view.primitives
            .iter()
            .find_map(|p| match &p.paint {
                Paint::ScrollText(t) => Some(t.content.to_string()),
                _ => None,
            })
            .unwrap()
    };
    let article = view_after(&host, "count 2");
    step(&host, "expansions 1");
    assert_eq!(
        text(&article),
        "富阳区气象台发布大雾黄色预警信号：能见度<500米。\n\n防御指南：\n减速慢行。\n注意安全。"
    );
    click(&host, &article, "返回预警列表");
    let list = view_after(&host, "sync");
    click(
        &host,
        &list,
        "阅读预警：北京市朝阳区气象台发布道路结冰风险预警",
    );
    assert!(text(&view_after(&host, "count 3")).contains("正在获取正文"));
    step(&host, "expansions 1");
    let fallback = view_after(&host, "11010541600000_20231115061100 <html>无关页面</html>");
    assert!(text(&fallback).contains("北京市朝阳区气象台发布道路结冰风险预警\n\n正文暂不可用"));
    click(&host, &fallback, "返回预警列表");
    click(&host, &view_after(&host, "sync"), "返回天气");
    button(&view_after(&host, "sync"), "查看多地预警");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn reading_a_warning_keeps_its_page_and_late_text_does_not_reopen_it() {
    let f = files(
        &format!("{CITIES}warnings = true\ncapsule_background = true"),
        false,
    );
    let mut host = f.start();
    step(&host, "count 1");
    let (home, alert) = deliver_warnings(
        &host,
        r#"warnings {"code":0,"data":{"page":{"pageNo":1,"list":[
        {"alertid":"33011141600000_20231115061200","issuetime":"2023/11/15 06:12","title":"杭州市富阳区气象台发布大雾黄色预警信号"},
        {"alertid":"11000041600000_20231115061000","issuetime":"2023/11/15 06:10","title":"北京市气象台发布暴雨红色预警信号"},
        {"alertid":"33010041600000_20231115061100","issuetime":"2023/11/15 06:11","title":"杭州市气象台发布雷电橙色预警信号"},
        {"alertid":"11010541600000_20231115060900","issuetime":"2023/11/15 06:09","title":"北京市朝阳区气象台发布大风蓝色预警信号"}
    ]}}}"#,
    );
    click(&host, &expanded(&home), "查看多地预警");
    let snapshot = step(&host, "sync").unwrap();
    assert!(movement(&compact(&snapshot, None)).is_none());
    let list = expanded(&snapshot);
    let label = "阅读预警：北京市朝阳区气象台发布大风蓝色预警信号";
    assert_eq!(list.size, expanded(&home).size);
    let narrow = layout::expanded(
        &snapshot.views,
        snapshot.views.expanded.size,
        384.,
        &Monospace,
    );
    for view in [&list, &narrow] {
        // 窄屏也要分行显示等级和发布台站，保留完整时间，末页从同一高度起排。
        let title = text_rect(view, "暴雨红色预警").unwrap();
        let station = text_rect(view, "北京市气象台").unwrap();
        let time = text_rect(view, "06:10").unwrap();
        assert!(title.y + title.height <= station.y);
        assert!(station.x + station.width <= time.x);
        assert_eq!(time.width, text_rect(&list, "06:10").unwrap().width);
        let first = button(view, "阅读预警：北京市气象台发布暴雨红色预警信号");
        assert_eq!(first.rect.y, button(view, label).rect.y);
    }
    assert_eq!(button(&list, label).page, Some(1));
    assert_eq!(
        button(&list, "返回天气").rect.x,
        button(&list, label).rect.x
    );
    click(&host, &list, label);
    let article = view_after(&host, "count 3");
    assert_eq!(article.size, list.size);
    readings(&article, &["大风蓝色预警", "北京市朝阳区气象台 · 06:09"]);
    let body = article
        .primitives
        .iter()
        .find(|p| matches!(p.paint, Paint::ScrollText(_)))
        .unwrap();
    assert_eq!(button(&article, "返回预警列表").rect.x, body.rect.x);
    assert_eq!(body.rect.height, 244.);
    click(&host, &article, "返回预警列表");
    let returned = step(&host, "sync").unwrap();
    assert!(matches!(
        &returned.views.expanded.bottom.as_ref().unwrap().kind,
        ViewKind::Pager {
            initial_page: 1,
            ..
        }
    ));
    let list = expanded(&returned);
    assert!(
        step(
            &host,
            "11010541600000_20231115060900 <div id=alarmtext>注意大风。</div>"
        )
        .is_none()
    );
    click(&host, &list, label);
    let cached = view_after(&host, "count 3");
    assert!(
        cached.primitives.iter().any(
            |p| matches!(&p.paint, Paint::ScrollText(t) if t.content.as_ref() == "注意大风。")
        )
    );
    // 横幅子按钮先投递点击再结束提醒，不会触发本体的 on_click。
    let banner = layout::expanded(&alert.views, alert.views.expanded.size, 1280., &Monospace);
    for view in [&banner, &list, &article] {
        assert!(movement(view).is_none());
        assert!(
            !view
                .primitives
                .iter()
                .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.scroll.is_some()))
        );
    }
    let row = button(&banner, "阅读预警：杭州市气象台发布雷电橙色预警信号");
    assert!(host.route(StageEvent::Click {
        serial: 2,
        owner: Owner::Alert(alert.id.clone()),
        node: row.id.clone(),
        path: row.path.clone(),
        toggle: None,
    }));
    assert!(host.route(StageEvent::AlertEnded(
        alert.id,
        alert.revision,
        AlertEndReason::User
    )));
    let detail = view_after(&host, "expansions 1");
    readings(&detail, &["雷电橙色预警", "杭州市气象台 · 06:11"]);
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn warning_pages_slide_past_the_eight_page_limit_in_both_directions() {
    let f = files(&format!("{CITIES}warnings = true"), false);
    let mut host = f.start();
    step(&host, "count 1");
    let rows: Vec<_> = (1..=25)
        .map(|i| {
            serde_json::json!({
                "alertid": format!("33010041600000_202311150610{i:02}"),
                "issuetime": "2023/11/15 06:10",
                "title": format!("杭州市第{i}气象台发布大雾黄色预警信号")
            })
        })
        .collect();
    let data = serde_json::json!({"code":0, "data":{"page":{"pageNo":1, "list":rows}}});
    let (snapshot, _) = deliver_warnings(&host, &format!("warnings {data}"));
    let home = expanded(&snapshot);
    assert_eq!(button(&home, "查看多地预警").path.slot, Slot::Center);
    let screen = Rect::new(0., 0., 1280., 720.);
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
        Input::Configure("weather".into(), host.plugins()[0].policy.clone()),
        now,
    );
    // 多城市预报带分页器；展开时预警图标也要从胶囊进入固定顶栏。
    assert!(!compact(&snapshot, Some(&home)).has_elements());
    stage.handle(Input::Command(HostCommand::Upsert(snapshot)), now);
    for _ in 0..60 {
        now += Duration::from_millis(20);
        stage.advance(0.02, now);
    }
    stage.handle(Input::OpenActivity(activity_id(), false), now);
    now += Duration::from_millis(32);
    stage.advance(0.032, now);
    let signal = NodeId::Stable(Identity::Key("signal".into()));
    let mut migrated = false;
    stage.draw_commands(|cmd| migrated |= cmd.node == &signal && cmd.migrating);
    assert!(migrated);
    click(&host, &home, "查看多地预警");
    stage.handle(
        Input::Command(HostCommand::Upsert(step(&host, "count 2").unwrap())),
        now,
    );
    // 让宿主实际翻过第八页再原路返回，检查当前可见记录和每页静止后的重绘。
    let mut current = 1;
    for page in (1..=9).chain((1..9).rev()) {
        if page != current {
            let point = stage.frame().blobs.last().unwrap().contour.center;
            let delta = if page > current { -120 } else { 120 };
            stage.handle(Input::Wheel { point, delta }, now);
            for event in stage.drain_events() {
                if matches!(event, StageEvent::PageChanged(_)) {
                    assert!(host.route(event));
                }
            }
            if let Some(list) = step(&host, "count 2") {
                stage.handle(Input::Command(HostCommand::Upsert(list)), now);
            }
        }
        current = page;
        for tick in 1..=100 {
            now += Duration::from_millis(20);
            let redraw = stage.advance(0.02, now);
            assert!(tick <= 70 || !redraw, "第 {page} 页仍在重绘");
        }
        let station = format!("杭州市第{}气象台", page * 3 - 2);
        let mut visible = false;
        stage.draw_commands(|cmd| {
            visible |= cmd.opacity > 0.
                && matches!(cmd.paint, Paint::Text(t) if t.text.content.as_ref() == station);
        });
        assert!(visible, "第 {page} 页缺少 {station}");
    }
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn warnings_merge_cities_while_hidden_and_keep_originals_after_the_banner() {
    let f = files(CITIES, false);
    let mut host = f.start();
    step(&host, "idle");
    preview::check(&host, "weather", "warning", "预警示例");
    step(&host, "count 0");
    change(&mut host, toml::toml! { warnings = true });
    step(&host, "count 1");
    // 固定时钟为北京时间 06:13；过滤过期、异地、解除及不合法的原文编号。
    let feed = r#"warnings {"code":0,"data":{"page":{"pageNo":1,"list":[
        {"alertid":"33011141600000_20231115061200","issuetime":"2023/11/15 06:12","title":"浙江省杭州市富阳区气象台发布大雾黄色预警信号"},
        {"alertid":"11000041600000_20231115061000","issuetime":"2023/11/15 06:10","title":"北京市气象台发布暴雨红色预警信号"},
        {"alertid":"11000041600000_20231115061000","issuetime":"2023/11/15 06:10","title":"北京市气象台发布暴雨红色预警信号"},
        {"alertid":"33010041600000_20231115041200","issuetime":"2023/11/15 04:12","title":"杭州市气象台发布雷电橙色预警信号"},
        {"alertid":"23010041600000_20231115061100","issuetime":"2023/11/15 06:11","title":"哈尔滨市气象台解除暴雨红色预警信号"},
        {"alertid":"31000041600000_20231115061100","issuetime":"2023/11/15 06:11","title":"上海市气象台发布寒潮蓝色预警信号"},
        {"alertid":"../bad","issuetime":"2023/11/15 06:12","title":"杭州市气象台发布暴雨红色预警信号"}
    ]}}}"#;
    let (home, alert) = deliver_warnings(&host, feed);
    let home = expanded(&home);
    readings(&home, &["杭州", "预警 2"]);
    let banner = layout::expanded(&alert.views, alert.views.expanded.size, 1280., &Monospace);
    readings(
        &banner,
        &[
            "突发预警 · 2 条",
            "暴雨红色预警",
            "大雾黄色预警",
            "06:10",
            "06:12",
        ],
    );
    click(&host, &home, "查看多地预警");
    let list = view_after(&host, "sync");
    button(
        &list,
        "阅读预警：浙江省杭州市富阳区气象台发布大雾黄色预警信号",
    );
    button(&list, "阅读预警：北京市气象台发布暴雨红色预警信号");
    step(&host, "poll");
    assert!(has(&view_after(&host, "warnings timeout"), "更新失败"));
    step(&host, "poll");
    // step 遇到额外 Alert 就会失败，覆盖超时恢复后的去重。
    let recovered = view_after(&host, feed);
    assert!(has(&recovered, "近 1 小时发布"));
    click(&host, &recovered, "返回天气");
    assert!(has(&view_after(&host, "poll"), "杭州"));
    change(&mut host, toml::toml! { warnings = false });
    assert!(matches!(next(&host), HostCommand::Upsert(_)));
    assert!(matches!(next(&host), HostCommand::Dismiss(id) if id == alert.id));
    assert!(!has(&view_after(&host, "idle"), "预警 2"));
    assert!(step(&host, &format!("!{feed}")).is_none());
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn stoeaves_is_the_default_and_combines_out_of_order_replies_with_units_and_gaps() {
    let f = files(CITIES, false);
    let mut host = f.start();
    step(&host, "open_meteo off");
    // 先等 VM 完成冷启动，预览的 300 ms 预算只覆盖实际请求。
    step(&host, "idle");
    preview::check(&host, "weather", "forecast", "杭州");
    step(&host, "count 0");
    present(&host, Some(Presentation::Expanded));
    step(&host, "url lat=30.29365&lon=120.16142");
    assert!(step(&host, DAILY).is_none());
    assert!(step(&host, REALTIME).is_none());
    let hours = view_after(&host, HOURLY);
    readings(
        &hours,
        &["22:37 更新", "-1°", "阴", "体感 -4°", "-4°", "0°"],
    );
    assert_eq!(marker(&hours), Some(0.75));
    readings(&hours, &["23:00", "3%", "00:00", "78%", "降水 mm"]);
    readings(&hours, &["1.2", "—", "04:00", "0%", "2.3"]);
    assert_eq!(forecast_icons(&hours), 4);
    // 第三列缺测、第四列时间无效，只连接首尾各一段。
    assert_eq!(curves(&hours).len(), 2);
    for invalid in ["雨量 mm", "05:00", "99°", "31%", "110%", "-1.0"] {
        assert!(!has(&hours, invalid));
    }
    readings(
        &hours,
        &["西北风", "3.1 m/s", "相对湿度", "33%", "气压", "1022 hPa"],
    );
    select(&host, &hours, "六天");
    let days = view_after(&host, "count 3");
    readings(
        &days,
        &["01/01", "-5°", "4°", "降水 mm", "12.3", "01/06", "0.1"],
    );
    assert_eq!(forecast_icons(&days), 4);
    assert!(!has(&days, "降水概率") && !has(&days, "12/31"));
    click(&host, &days, "查看天气详情");
    let details = view_after(&host, "count 3");
    readings(
        &details,
        &["西北风", "3.1 m/s", "33%", "1022 hPa", "30.0 km"],
    );
    readings(&details, &["今日紫外线", "1.0", "07:25", "17:15"]);
    button(&details, "打开天气数据来源 StoneLeaves · 和风天气");

    // 一项预报超时仍能看另一项和实况；实况失败时只保留上轮同源的结果。
    click(&host, &details, "查看未来6天预报");
    step(&host, "timer");
    step(&host, "7d timeout");
    let lagged = HOURLY.replace("23:00+08:00", "22:00+08:00");
    step(&host, &lagged);
    let partial = view_after(&host, REALTIME);
    readings(&partial, &["逐日预报暂不可用，请刷新", "-1°"]);
    assert!(marker(&partial).is_none());
    select(&host, &partial, "逐时");
    let hours = view_after(&host, "count 6");
    readings(&hours, &["00:00", "05:00", "78%"]);
    assert!(!has(&hours, "22:00"));
    click(&host, &hours, "刷新天气");
    step(&host, DAILY);
    step(&host, "24h invalid");
    let stale = view_after(&host, &REALTIME.replace("200", "403"));
    readings(&stale, &["上次 22:37", "更新失败", "05:00", "78%"]);
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn provider_changes_cancel_the_batch_and_clear_cached_cities_without_a_key() {
    let f = files(&format!("{CITIES}{METEO}"), false);
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let first = view_after(&host, REPORT);
    click(&host, &first, "查看北京天气");
    let beijing = view_after(&host, REPORT);
    click(&host, &beijing, "刷新天气");
    let schema = &host.plugins()[0].schema;
    assert!(
        !schema
            .iter()
            .any(|(_, s)| matches!(s.kind, SettingType::SecretRef { .. }))
    );
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let controls = || {
        let page = prefs_page(&session);
        let PrefsNode::Section { children, .. } = page.tabs[0].children.last().unwrap().content()
        else {
            panic!("数据来源应在页底")
        };
        children
            .iter()
            .filter_map(|n| match n.content() {
                PrefsNode::ManagedSetting { key } => Some(key.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(controls(), ["provider"]);
    change(&mut host, toml::toml! { provider = "stoeaves" });
    assert_eq!(controls(), ["provider"]);
    let loading = view_after(&host, "url lat=39.90000&lon=116.40000");
    readings(&loading, &["北京", "正在获取天气…"]);
    assert!(
        !loading
            .primitives
            .iter()
            .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.contains("18°")))
    );
    assert!(step(&host, &format!("!{REPORT}")).is_none());
    step(&host, "count 6");
    step(&host, HOURLY);
    step(&host, DAILY);
    let forecast = view_after(&host, REALTIME);
    readings(&forecast, &["北京", "体感 -4°"]);
    click(&host, &forecast, "刷新天气");
    step(&host, "count 9");
    change(&mut host, toml::toml! { provider = "open_meteo" });
    assert_eq!(controls(), ["provider"]);
    let loading = view_after(&host, "count 10");
    assert!(!has(&loading, "-1°"));
    for old in [HOURLY, DAILY, REALTIME] {
        assert!(step(&host, &format!("!{old}")).is_none());
    }
    let back = view_after(&host, REPORT);
    readings(&back, &["北京", "18°", "雨量 mm"]);
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn stoeaves_recovers_from_start_failures() {
    let f = files(CITIES, false);
    let mut host = f.start();
    step(&host, "fail_start all");
    present(&host, Some(Presentation::Expanded));
    let failed = view_after(&host, "sync");
    readings(&failed, &["暂时无法获取天气，请重试"]);
    step(&host, "fail_start 24h");
    click(&host, &failed, "刷新天气");
    step(&host, "sync");
    present(&host, None);
    step(&host, "idle");
    assert!(step(&host, &format!("!{DAILY}")).is_none());
    present(&host, Some(Presentation::Expanded));
    step(&host, "timer");
    // 实况尚在前一天，首日预报不能填入它的温差，也不能从逐日表中跳过。
    step(&host, &REALTIME.replace("12-31T22:37", "12-30T23:37"));
    let partial = view_after(&host, DAILY);
    readings(&partial, &["逐时预报暂不可用，请刷新", "-1°"]);
    assert!(marker(&partial).is_none());
    select(&host, &partial, "六天");
    readings(&view_after(&host, "sync"), &["12/31", "01/01", "12.3"]);
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn xiaomi_source_parses_china_lookup_hourly_daily_and_bundled_fallback() {
    let f = files(&format!("{CITIES}provider = 'xiaomi'\n"), false);
    let mut host = f.start();
    step(&host, "xiaomi on");
    present(&host, Some(Presentation::Expanded));
    let loading = view_after(&host, "url /location/city/geo?latitude=30.293");
    assert!(has(&loading, "杭州") && has(&loading, "正在获取天气…"));
    step(&host, XIAOMI_GEO);
    assert!(step(&host, "url /weather/forecast/hourly?latitude=30.293").is_none());
    assert!(step(&host, XIAOMI_ALL).is_none());
    let hours = view_after(&host, XIAOMI_HOURLY);
    readings(
        &hours,
        &[
            "杭州",
            "13°",
            "多云",
            "体感 10°",
            "09:00",
            "14:00",
            "10%",
            "35%",
        ],
    );
    assert!(has(&hours, "当地时间") && has(&hours, "气温") && has(&hours, "降水概率"));
    assert!(marker(&hours).is_some());
    assert_eq!(forecast_icons(&hours), 6);
    assert!(!has(&hours, "降水 mm") && !has(&hours, "雨量 mm"));
    readings(&hours, &["风速 m/s", "3.0", "3.1", "3.3", "1012 hPa"]);

    // 逐时接口失败时改用 weather/all 自带的逐小时温度，不换源。
    step(&host, "fail_start xhourly");
    click(&host, &hours, "刷新天气");
    let loading = view_after(&host, "url /location/city/geo?latitude=30.293");
    assert!(refreshing(&loading));
    step(&host, XIAOMI_GEO);
    let bundled = view_after(&host, XIAOMI_ALL);
    readings(&bundled, &["13°", "09:00", "14:00"]);
    assert!(!has(&bundled, "风速 m/s") && !has(&bundled, "降水概率"));
    assert_eq!(forecast_icons(&bundled), 6);

    select(&host, &bundled, "六天");
    let days = view_after(&host, "sync");
    readings(
        &days,
        &[
            "01/01",
            "20°",
            "9°",
            "5%",
            "01/06",
            "17°",
            "6°",
            "20%",
            "降水概率",
        ],
    );
    assert_eq!(forecast_icons(&days), 6);
    assert!(!has(&days, "降水 mm"));
    click(&host, &days, "查看天气详情");
    let detail = view_after(&host, "sync");
    readings(
        &detail,
        &[
            "东风",
            "4.0 m/s",
            "65%",
            "1012 hPa",
            "12.5 km",
            "今日紫外线",
            "3.0",
            "07:00",
            "17:00",
        ],
    );
    button(&detail, "打开天气数据来源 小米天气");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn xiaomi_uses_same_day_aqi_and_only_time_aligned_bundled_wind() {
    let f = files(&format!("{CITIES}provider = 'xiaomi'\n"), false);
    let mut host = f.start();
    step(&host, "xiaomi on");
    step(&host, "fail_start xhourly");
    present(&host, Some(Presentation::Expanded));
    step(&host, XIAOMI_GEO);
    let feed = XIAOMI_ALL
        .replace("\"12.5\"", "\"\"")
        .replace(
            "xall {",
            r#"xall {"aqi":{"aqi":"98","pubTime":"2026-12-31T07:00:00+08:00"},"#,
        )
        .replace(
            r#""forecastHourly":{"#,
            r#""forecastHourly":{"wind":{"value":[
            {"datetime":"2026-12-31T09:00:00+08:00","speed":"0"},
            {"datetime":"2026-12-31T12:00:00+08:00","speed":"36"},
            {"datetime":"2026-12-30T11:00:00+08:00","speed":"36"}]},"#,
        );
    let home = view_after(&host, &feed);
    readings(&home, &["空气质量", "AQI 98", "风速 m/s", "0.0", "10:00"]);
    assert!(!has(&home, "能见度") && !has(&home, "降水概率") && !has(&home, "10.0"));
    click(&host, &home, "刷新天气");
    step(&host, XIAOMI_GEO);
    let stale = view_after(&host, &feed.replace("2026-12-31T07:00", "2026-12-30T07:00"));
    assert!(!has(&stale, "AQI 98"));
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn failed_primary_source_switches_to_xiaomi_then_open_meteo() {
    let f = files(CITIES, false);
    let mut host = f.start();
    step(&host, "xiaomi on");
    step(&host, "fail_start realtime,24h,7d");
    present(&host, Some(Presentation::Expanded));
    let loading = view_after(&host, "url /location/city/geo?latitude=30.293");
    assert!(has(&loading, "杭州") && has(&loading, "正在获取天气…"));
    step(&host, XIAOMI_GEO);
    assert!(step(&host, "url /weather/forecast/hourly?latitude=30.293").is_none());
    assert!(step(&host, XIAOMI_ALL).is_none());
    let xiaomi = view_after(&host, XIAOMI_HOURLY);
    readings(&xiaomi, &["13°", "多云", "10%", "09:00"]);
    select(&host, &xiaomi, "详情");
    let detail = view_after(&host, "sync");
    button(&detail, "打开天气数据来源 小米天气");
    readings(&detail, &["东风", "4.0 m/s", "1012 hPa"]);

    // 小米地点查询也失败时继续切换到最后可用的 Open-Meteo。
    step(&host, "fail_start realtime,24h,7d,xgeo");
    click(&host, &detail, "刷新天气");
    let loading = view_after(
        &host,
        "url https://api.open-meteo.com/v1/forecast?latitude=30.29365",
    );
    assert!(refreshing(&loading));
    let meteo = view_after(&host, REPORT);
    readings(&meteo, &["阵雨", "体感 15°", "18°"]);
    readings(&meteo, &["阵风", "6.3 m/s"]);
    assert!(!has(&meteo, "气压"));
    button(&meteo, "打开天气数据来源 Open-Meteo");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn capsule_background_is_opt_in_and_keeps_white_text_contrast() {
    let f = files(
        &format!("{CITIES}{METEO}capsule_background = true\n"),
        false,
    );
    let mut host = f.start();
    step(&host, "stoeaves off");
    present(&host, Some(Presentation::Compact));
    let _loading = view_after(&host, "url latitude=30.29365&longitude=120.16142");
    let data = step(&host, REPORT).unwrap();
    let small = compact(&data, None);
    let background: Vec<_> = small
        .primitives
        .iter()
        .filter(|p| p.path.slot == Slot::CapsuleBackground)
        .collect();
    assert_eq!(background.len(), 4);
    for layer in &background {
        let Paint::Canvas(canvas) = &layer.paint else {
            panic!("capsule background layer must be a canvas")
        };
        assert_eq!(
            layer.rect,
            Rect::new(0., 0., small.size.width, small.size.height)
        );
        // 每层实际画笔颜色（含渐变端点）都必须足够暗，白字对比度不低于 4.5:1。
        let brightest = canvas.ops.iter().map(op_max_luminance).fold(0., f32::max);
        assert!(
            brightest <= 0.16,
            "capsule background ink is too bright: {brightest}"
        );
        assert!(1.05 / (brightest + 0.05) >= 4.5);
    }
    assert!(data.views.background.is_some());
    let full = expanded(&data);
    assert_eq!(movement(&small), movement(&full));
    present(&host, None);
    step(&host, "idle");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn forecast_keeps_midnight_and_missing_samples_aligned_and_recovers_after_failure() {
    let f = files(&format!("{CITIES}{METEO}"), false);
    let mut host = f.start();
    step(&host, "stoeaves off");
    present(&host, Some(Presentation::Compact));
    let loading = view_after(&host, "url latitude=30.29365&longitude=120.16142");
    assert!(has(&loading, "正在获取天气…") && movement(&loading).is_some());
    let data = step(&host, REPORT).unwrap();
    // 首展和普通重开都应直接使用已发布的预报，不等呈现回调补发内容。
    for mode in [
        Presentation::Expanded,
        Presentation::Compact,
        Presentation::Expanded,
    ] {
        present(&host, Some(mode));
        assert!(step(&host, "count 1").is_none());
    }
    let small = compact(&data, None);
    // 默认不更换收起胶囊背景：不提供主体背景，收起胶囊保持宿主默认黑色。
    let background: Vec<_> = small
        .primitives
        .iter()
        .filter(|p| p.path.slot == Slot::CapsuleBackground)
        .collect();
    assert!(background.is_empty());
    assert!(data.views.background.is_none());
    let sky = small
        .primitives
        .iter()
        .find(|p| p.path.slot == Slot::CompactLeading && matches!(p.paint, Paint::Canvas(_)))
        .unwrap();
    let temp = text_rect(&small, "18°").unwrap();
    assert!(data.views.minimal.is_some());
    // 拖出单独固定时，图标和温度之间只留行内间距，两端各留宿主的 12 DIP 边距。
    assert_eq!(temp.x - sky.rect.right(), 6.);
    assert_eq!(small.size.width, sky.rect.width + 6. + temp.width + 24.);
    let full = expanded(&data);
    assert_eq!(full.size, Size::new(560., 350.));
    let narrow = layout::expanded(&data.views, data.views.expanded.size, 384., &Monospace);
    for view in [&full, &narrow] {
        for layer in &view.primitives[..4] {
            assert_eq!(layer.path.slot, Slot::Background);
            assert_eq!(layer.rect, Rect::new(0., 0., view.size.width, 350.));
        }
        assert_eq!(forecast_icons(view), 6);
        readings(view, &["22:00", "03:00", "9%"]);
        let segments = curves(view);
        assert_eq!(segments.len(), 3);
        // 23:00 缺测，曲线从零点开始连续升温，不能跨过空列连线。
        for ((from, to), (a, b)) in
            segments
                .iter()
                .zip([("00:00", "01:00"), ("01:00", "02:00"), ("02:00", "03:00")])
        {
            assert!(from.y > to.y);
            assert!(
                (from.x - text_rect(view, a).unwrap().center().0).abs() < 0.1,
                "{a}"
            );
            assert!(
                (to.x - text_rect(view, b).unwrap().center().0).abs() < 0.1,
                "{b}"
            );
        }
        assert!((0.6..0.7).contains(&marker(view).unwrap()));
        let body = button(view, "查看天气详情");
        let hit = Contour::new(body.rect, body.radius, 2.);
        for label in ["当地时间", "03:00", "雨量 mm", "0.2"] {
            assert!(
                hit.sdf(text_rect(view, label).unwrap().midpoint()) <= 0.,
                "{label}"
            );
        }
        let refresh = button(view, "刷新天气").rect;
        let switch = tab(view, "逐时").rect;
        readings(
            view,
            &["北风", "3.6 m/s", "79%", "13.8 km", "阵风", "6.3 m/s"],
        );
        assert!(text_rect(view, "79%").unwrap().bottom() <= body.rect.y);
        assert!(refresh.y >= body.rect.bottom() && switch.y >= body.rect.bottom());
        assert!(refresh.right() <= switch.x);
    }
    // 展开体仍铺满全幅天空，雨幕在展开体上滚动；收起胶囊默认没有主体背景。
    let rain = movement(&full).unwrap();
    assert_eq!(movement(&small), None);
    assert!(rain.vertical);
    let y = |value| text_rect(&full, value).unwrap().center().1;
    for (name, value) in [
        ("当地时间", "22:00"),
        ("气温", "17°"),
        ("降水概率", "85%"),
        ("雨量 mm", "2.4"),
    ] {
        assert_eq!(y(name), y(value));
    }
    readings(&full, &["阵雨", "体感 15°", "最低", "10°", "最高", "21°"]);
    assert!(y("最高") < y("最低") && y("21°") < y("10°"));
    readings(&full, &["00:00", "-2°", "0°", "3°"]);
    readings(&full, &["—", "0%", "0.0", "0.2"]);
    assert!(!has(&full, "98%") && !has(&full, "44.0") && !has(&full, "42°"));
    assert!(!has(&full, "Open-Meteo"));
    click(&host, &full, "查看天气详情");
    let detail = view_after(&host, "count 1");
    assert_eq!(
        button(&full, "刷新天气").rect,
        button(&detail, "刷新天气").rect
    );
    readings(&detail, &["北风", "3.6 m/s", "6.3 m/s", "79%"]);
    readings(&detail, &["紫外线指数", "0.0", "13.8 km"]);
    readings(&detail, &["05:22", "18:34", "13时12分", "Open-Meteo"]);
    let attribution = button(&detail, "打开天气数据来源 Open-Meteo").rect;
    assert!(attribution.y >= button(&detail, "查看逐时预报").rect.bottom());
    assert_eq!(movement(&detail), Some(rain));
    click(&host, &detail, "查看逐时预报");
    assert!(has(&view_after(&host, "count 1"), "当地时间"));
    step(&host, "timer");
    let stale = step(&host, "forecast timeout").unwrap();
    let stale_small = compact(&stale, None);
    assert_eq!(text_rect(&stale_small, "18°"), Some(temp));
    assert!(stale_small.size.width > small.size.width);
    let ViewKind::VStack(column) = &stale.views.compact_vertical.as_ref().unwrap().kind else {
        panic!("天气竖排应显示天气图标与读数或警告");
    };
    assert_eq!(column.children[1].common.key, Some("stale".into()));
    let failed = expanded(&stale);
    assert!(has(&failed, "18°"));
    let narrow = layout::expanded(&stale.views, stale.views.expanded.size, 384., &Monospace);
    for value in ["更新失败", "上次 21:45", "滚动选城"] {
        let width = |view| text_rect(view, value).unwrap().width;
        assert_eq!(width(&narrow), width(&failed), "窄屏截断了 {value}");
    }
    assert!(!compact(&stale, Some(&failed)).has_elements());
    click(&host, &failed, "刷新天气");
    let snow = REPORT.replace("80,", "73,").replace("17.5", "-4.2");
    let back = view_after(&host, &snow);
    assert!(has(&back, "中雪") && has(&back, "-4°") && !has(&back, "更新失败"));
    assert!((0.0..0.1).contains(&marker(&back).unwrap()));
    assert!(movement(&back).unwrap().period_ms > rain.period_ms);
    click(&host, &back, "刷新天气");
    let clear = REPORT
        .replace("80,", "0,")
        .replace("\"is_day\":0", "\"is_day\":1")
        .replace("21.2", "9.8");
    let sun = view_after(&host, &clear);
    assert!(has(&sun, "晴") && !movement(&sun).unwrap().vertical);
    assert_eq!(marker(&sun), None);
    click(&host, &sun, "刷新天气");
    let night = view_after(&host, &clear.replace("\"is_day\":1", "\"is_day\":0"));
    assert_ne!(sun.primitives[0].paint, night.primitives[0].paint);
    present(&host, None);
    step(&host, "idle");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn daily_forecast_reuses_the_chart_and_returns_from_details_without_fetching() {
    let f = files(&format!("{CITIES}{METEO}"), false);
    let host = f.start();
    step(&host, "stoeaves off");
    present(&host, Some(Presentation::Expanded));
    let hours = view_after(&host, REPORT);
    select(&host, &hours, "六天");
    let data = step(&host, "count 1").unwrap();
    let days = expanded(&data);
    assert_eq!(days.size, hours.size);
    assert!(!has(&days, "12/31") && !has(&days, "98%") && !has(&days, "雨量 mm"));
    let narrow = layout::expanded(&data.views, data.views.expanded.size, 384., &Monospace);
    for view in [&days, &narrow] {
        assert_eq!(forecast_icons(view), 6);
        readings(view, &["当地日期", "01/04", "01/05", "—", "0%"]);
        assert!(matches!(&tab(view, "六天").paint, Paint::Choice(c) if c.selected));
        let pos = |value| text_rect(view, value).unwrap().center();
        assert!(pos("最高气温").1 < pos("最低气温").1);
        let lines = curves(view);
        // 最高温连续五段，最低温因 01/02 缺测只连三段。
        assert_eq!(lines.len(), 8);
        assert!(lines[2].0.y < lines[5].0.y);
        for (date, row, value) in [
            ("01/01", "最低气温", "-12°"),
            ("01/01", "最高气温", "-1°"),
            ("01/02", "最高气温", "4°"),
            ("01/03", "降水概率", "31%"),
            ("01/06", "最高气温", "13°"),
            ("01/06", "降水概率", "100%"),
        ] {
            assert_eq!(pos(value), (pos(date).0, pos(row).1));
        }
        assert!(tab(view, "逐时").rect.y >= button(view, "查看天气详情").rect.bottom());
    }
    click(&host, &days, "查看天气详情");
    let detail = view_after(&host, "count 1");
    readings(&detail, &["北风", "05:22", "Open-Meteo"]);
    // 隐藏时取消在途刷新，保留详情和返回目标。重开直接复用快照。
    click(&host, &detail, "刷新天气");
    step(&host, "count 2");
    present(&host, None);
    let detail = view_after(&host, "idle");
    readings(&detail, &["北风", "05:22", "Open-Meteo"]);
    assert!(matches!(&button(&detail, "刷新天气").paint, Paint::Button(b) if !b.loading));
    assert!(step(&host, &format!("!{REPORT}")).is_none());
    present(&host, Some(Presentation::Expanded));
    assert!(step(&host, "count 2").is_none());
    click(&host, &detail, "查看未来6天预报");
    let back = view_after(&host, "count 2");
    readings(&back, &["当地日期", "01/06"]);
    click(&host, &back, "刷新天气");
    let stale = view_after(&host, "forecast timeout");
    readings(&stale, &["更新失败", "01/01", "-12°", "100%"]);
    click(&host, &stale, "刷新天气");
    let partial = view_after(&host, &REPORT.replace("2027-01-03", "invalid"));
    assert_eq!(forecast_icons(&partial), 5);
    assert!(!has(&partial, "31%") && !has(&partial, "更新失败"));
    readings(&partial, &["01/04", "42%", "01/06"]);
    select(&host, &partial, "逐时");
    let hours = view_after(&host, "count 4");
    readings(&hours, &["当地时间", "22:00", "雨量 mm"]);
}

#[test]
fn city_pages_cover_all_groups_without_fetching_until_selection() {
    let cities: String = (1..=23)
        .map(|i| format!("{{id='c{i}',name='城市{i}',latitude={i}.0,longitude=120.0}},"))
        .collect();
    let f = files(
        &format!("[plugins.weather.settings]\n{METEO}cities=[{cities}]"),
        false,
    );
    let host = f.start();
    present(&host, Some(Presentation::Expanded));
    let hours = view_after(&host, REPORT);
    assert_eq!(tab(&hours, "六天").page, Some(0));
    select(&host, &hours, "六天");
    let mut view = view_after(&host, "count 1");
    assert_eq!(button(&view, "查看天气详情").page, Some(0));
    for i in 1..=23 {
        if i == 22 {
            click(&host, &view, "下一组");
            view = view_after(&host, "count 1");
            assert_eq!(button(&view, "上一组").page, Some(1));
        }
        let city = button(&view, &format!("查看城市{i}天气"));
        assert_eq!(city.page, Some((i - 1) % 21 / 3 + 1));
    }
    present(&host, Some(Presentation::Minimal));
    let home = view_after(&host, "count 1");
    readings(&home, &["当地日期", "01/06"]);
    present(&host, Some(Presentation::Expanded));
    click(&host, &home, "下一组");
    click(&host, &view_after(&host, "count 1"), "查看城市23天气");
    assert!(has(&view_after(&host, "url latitude=23.00000"), "城市23"));
}

#[test]
fn switching_cities_keeps_each_cache_and_restores_the_default_on_restart() {
    let f = files(&format!("{CITIES}{METEO}"), false);
    let mut host = f.start();
    step(&host, "stoeaves off");
    present(&host, Some(Presentation::Expanded));
    let first = view_after(&host, REPORT);
    assert!(has(&first, "杭州") && !has(&first, "哈尔滨"));
    assert_eq!(button(&first, "查看哈尔滨天气").page, Some(1));
    select(&host, &first, "六天");
    let first = view_after(&host, "count 1");
    click(&host, &first, "查看哈尔滨天气");
    let loading = view_after(&host, "url latitude=45.75000&longitude=126.65000");
    assert!(has(&loading, "哈尔滨") && !has(&loading, "18°"));
    assert!(!movement(&loading).unwrap().vertical);
    click(&host, &loading, "查看杭州天气");
    let again = view_after(&host, "count 2");
    readings(&again, &["杭州", "18°", "01/01", "-12°"]);
    let late = format!("!{REPORT}");
    assert!(step(&host, &late).is_none());

    click(&host, &again, "查看哈尔滨天气");
    let invalid = step(&host, "forecast invalid").unwrap();
    let failed = expanded(&invalid);
    assert!(!compact(&invalid, Some(&failed)).has_elements());
    assert!(
        has(&failed, "哈尔滨") && has(&failed, "暂时无法获取天气，请重试") && !has(&failed, "18°")
    );
    click(&host, &failed, "刷新天气");
    let snapshot = step(&host, &REPORT.replace("17.5", "-8.3")).unwrap();
    present(&host, Some(Presentation::Compact));
    assert!(step(&host, "count 4").is_none());
    assert!(has(&compact(&snapshot, None), "-8°"));
    present(&host, Some(Presentation::Expanded));
    assert!(step(&host, "count 4").is_none());
    let reopened = expanded(&snapshot);
    readings(&reopened, &["哈尔滨", "-8°", "当地日期", "01/06"]);
    assert!(movement(&reopened).unwrap().vertical);
    click(&host, &reopened, "查看杭州天气");
    let cached = view_after(&host, "count 4");
    assert!(has(&cached, "18°"));
    click(&host, &cached, "查看哈尔滨天气");
    assert!(has(&view_after(&host, "count 4"), "-8°"));
    step(&host, "timer");
    step(&host, "url latitude=45.75000&longitude=126.65000");
    let stale = view_after(&host, "forecast denied");
    assert!(has(&stale, "-8°") && !has(&stale, "18°"));
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
    drop(host);

    let mut host = f.start();
    assert!(has(&view_after(&host, "idle"), "杭州"));
    present(&host, Some(Presentation::Expanded));
    step(&host, "count 1");
    change(
        &mut host,
        toml::toml! { cities = [{ id = "nb", name = "宁波", latitude = 29.88, longitude = 121.55 }] },
    );
    let switched = view_after(&host, "url latitude=29.88000&longitude=121.55000");
    assert!(has(&switched, "宁波") && step(&host, &late).is_none());
    assert!(switched.primitives.iter().all(|p| p.page.is_none()));
    present(&host, None);
    let hidden = view_after(&host, "idle");
    assert!(matches!(&button(&hidden, "刷新天气").paint, Paint::Button(b) if !b.loading));
    assert!(step(&host, &late).is_none());
    change(
        &mut host,
        toml::toml! { cities = [{ id = "bad", name = "无效坐标", latitude = 95, longitude = 121.55 }] },
    );
    present(&host, Some(Presentation::Compact));
    assert!(has(&view_after(&host, "idle"), "天气"));
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

fn section(session: &PrefsSession) -> (Vec<PrefsNode>, Action) {
    let page = prefs_page(session);
    let PrefsNode::Section {
        children, actions, ..
    } = page.tabs[0].children[0].content()
    else {
        panic!("缺少选城区")
    };
    (children.clone(), actions[0].clone())
}

fn rows(session: &PrefsSession) -> Vec<PrefsNode> {
    section(session).0
}

fn city_action(row: &PrefsNode) -> &Action {
    let PrefsNode::Row {
        trailing: Some(action),
        ..
    } = row.content()
    else {
        panic!("缺少选城动作")
    };
    let PrefsNode::Action(action) = action.content() else {
        panic!("缺少按钮")
    };
    action
}

type Saved = (Vec<toml::Value>, Option<island_script::Removal>);

fn editable(f: &Fixture) -> (PluginHost, mpsc::Receiver<Saved>) {
    let spec = discover(&f.dir).unwrap().plugins.remove(0);
    let root = f.dir.clone();
    let (tx, rx) = mpsc::channel();
    let mut router = PluginRouter::default();
    router.set_draft_writer(move |draft| {
        assert!(draft.secrets.is_empty());
        let mut settings = discover(&root).unwrap().plugins.remove(0).settings;
        if settings["location_tried"].as_bool() == Some(true) {
            assert!(!draft.settings.contains_key("location_tried"));
        }
        settings.extend(draft.settings);
        assert_eq!(settings["location_tried"].as_bool(), Some(true));
        let config = toml::toml! { plugins.weather.settings = (settings.clone()) };
        fs::write(root.join("config.toml"), toml::to_string(&config).unwrap()).unwrap();
        let loaded = discover(&root).unwrap().plugins.remove(0).settings;
        assert_eq!(loaded, settings);
        let cities = loaded["cities"].as_array().unwrap();
        tx.send((cities.clone(), draft.remove)).unwrap();
        Ok(loaded)
    });
    let mut host = PluginHost::with_router(router).unwrap();
    // SAFETY: 临时插件目录只含本仓库脚本和测试模块。
    unsafe { host.load(spec, None) }.unwrap();
    (host, rx)
}

fn echo_marker(f: &Fixture, host: &mut PluginHost, session: &PrefsSession) {
    // 首次标记写回会在定位结果到达前重建同代 VM 的偏好页。
    let settings = discover(&f.dir).unwrap().plugins.remove(0).settings;
    // SAFETY: 更新只使用同一隔离夹具写回的设置。
    unsafe { host.update_settings("weather", settings, None) }.unwrap();
    rows(session);
    step(host, "fix pending");
    assert!(session.try_take().is_none());
}

#[test]
fn manual_coordinates_validate_before_saving_and_query_the_point_directly() {
    let f = files(&format!("{CITIES}{METEO}"), false);
    let (mut host, rx) = editable(&f);
    present(&host, Some(Presentation::Expanded));
    let _ = view_after(&host, REPORT);
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let page = prefs_page(&session);
    let PrefsNode::Section { actions, .. } = page.tabs[0].children[0].content() else {
        panic!("缺少选城区")
    };
    let open = actions.iter().find(|a| a.label == "输入经纬度").unwrap();
    assert!(session.action(open.on_click.clone(), None));
    let editor = prefs_page(&session);
    let draft = editor.subview.as_ref().unwrap();
    let edit = |id: &str, value: &str| {
        let field = draft.children.iter().find(|n| n.id() == Some(id)).unwrap();
        let PrefsNode::Input { on_change, .. } = field.content() else {
            panic!("缺少坐标输入框")
        };
        assert!(session.action(on_change.clone(), Some(SettingValue::String(value.into()))));
        prefs_page(&session);
    };
    let submit = || {
        assert!(session.action(draft.footer_actions[0].on_click.clone(), None));
        prefs_page(&session)
    };
    for (lon, lat, message) in [
        ("", "0", "经度"),
        ("0x20", "20", "经度"),
        ("180.01", "0", "经度"),
        ("0", "-90.1", "纬度"),
        ("120.16142", "30.29365", "此地点已在关注列表中"),
    ] {
        edit("longitude", lon);
        edit("latitude", lat);
        let result = submit();
        assert!(result.subview.as_ref().unwrap().children.iter().any(|n|
            matches!(n.content(), PrefsNode::Callout { title, .. } if title.starts_with(message))));
        assert!(rx.try_recv().is_err());
    }
    edit("longitude", " -43.172896 ");
    edit("latitude", "-22.906847");
    edit("point_name", " 里约 ");
    step(&host, "count 1");
    assert!(submit().subview.is_none());
    let (saved, _) = rx.try_recv().unwrap();
    assert_eq!(saved.len(), 4);
    assert_eq!(saved[3]["name"].as_str(), Some("里约"));
    assert_eq!(saved[3]["longitude"].as_float(), Some(-43.172896));
    assert_eq!(saved[3]["latitude"].as_float(), Some(-22.906847));
    assert!(saved[3].get("located").is_none());
    let loading = view_after(&host, "url latitude=-22.90685&longitude=-43.17290");
    readings(&loading, &["里约", "正在获取天气…"]);
    step(&host, "count 2");
    step(&host, "attempts 0");
    assert!(has(&view_after(&host, REPORT), "里约"));
    // 不填别名也能直接使用坐标；合法边界和零值不能被当成空输入。
    assert!(session.action(open.on_click.clone(), None));
    prefs_page(&session);
    edit("longitude", "180");
    edit("latitude", "-0");
    assert!(submit().subview.is_none());
    let (saved, _) = rx.try_recv().unwrap();
    assert_eq!(saved[4]["name"].as_str(), Some("坐标点"));
    let loading = view_after(&host, "url latitude=0.00000&longitude=180.00000");
    assert!(has(&loading, "坐标点"));
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn location_dll_loads_and_unloads_without_requesting_access() {
    let f = Fixture::new();
    let libs = ["location"];
    f.install_modules(&cdylib::build(&libs, false), &libs);
    f.plugin(
        "weather",
        r#"
        assert(type(require("island.location").request) == "function")
        island.activity { id = "ready" }
    "#,
    );
    let mut host = f.start();
    assert!(matches!(next(&host), HostCommand::Upsert(s) if s.id.id.as_ref() == "ready"));
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
}

#[test]
fn first_setup_saves_a_fixed_place_and_only_manual_relocation_changes_it() {
    let f = files(&format!("[plugins.weather.settings]\n{METEO}"), false);
    let (mut host, rx) = editable(&f);
    step(&host, "idle");
    preview::check(&host, "weather", "forecast", "杭州");
    step(&host, "attempts 0");
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    assert_eq!(section(&session).1.label, "取消定位");
    assert!(rx.try_recv().unwrap().0.is_empty());
    let loading = step(&host, "attempts 1").unwrap();
    readings(&expanded(&loading), &["正在获取位置…", "添加城市"]);
    assert!(has(&compact(&loading, None), "定位中"));
    echo_marker(&f, &mut host, &session);
    assert!(rx.try_recv().is_err());
    step(&host, "fix 30.3 120.2");
    assert!(rx.try_recv().is_err());
    step(
        &host,
        "url latitude=30.3&longitude=120.2&localityLanguage=zh",
    );
    let fixed = view_after(
        &host,
        r#"reverse {"lookupSource":"coordinates","city":"杭州市","locality":"上城区"}"#,
    );
    assert!(has(&fixed, "杭州市"));
    let (page, update) = section(&session);
    assert!(
        matches!(page[0].content(), PrefsNode::Collection { items, .. }
        if items[0].title == "杭州市" && items[0].subtitle.is_some())
    );
    assert_eq!(update.label, "重新定位");
    let (first, _) = rx.try_recv().unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["latitude"].as_float(), Some(30.3));
    assert_eq!(first[0]["longitude"].as_float(), Some(120.2));
    step(&host, "count 1");
    present(&host, Some(Presentation::Expanded));
    step(&host, "url latitude=30.30000&longitude=120.20000");
    readings(&view_after(&host, REPORT), &["杭州市", "18°"]);
    step(&host, "timer");
    step(&host, "attempts 1");
    step(&host, "count 3");
    assert!(session.action(update.on_click, None));
    rows(&session);
    step(&host, "fix -33.9 151.2");
    step(
        &host,
        "url latitude=-33.9&longitude=151.2&localityLanguage=zh",
    );
    let moved = view_after(
        &host,
        r#"reverse {"lookupSource":"coordinates","city":"","locality":"悉尼"}"#,
    );
    assert!(has(&moved, "悉尼"));
    rows(&session);
    let (second, _) = rx.try_recv().unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0]["id"], first[0]["id"]);
    step(&host, "url latitude=-33.90000&longitude=151.20000");
    assert!(step(&host, &format!("!{REPORT}")).is_none());
    assert_eq!(host.unload("weather"), UnloadResult::Exited);

    let cold = f.start();
    assert!(has(&view_after(&cold, "count 0"), "悉尼"));
}

#[test]
fn city_lookup_can_be_cancelled_and_never_substitutes_an_ip_or_stale_city() {
    let f = files(
        r#"[plugins.weather.settings]
        location_tried = true
        cities = [{id = "gps", name = "上次定位", located = true, latitude = 30.3, longitude = 120.2}]"#,
        false,
    );
    let (host, rx) = editable(&f);
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let relocate = |point| {
        let (_, action) = section(&session);
        assert_eq!(action.label, "重新定位");
        assert!(session.action(action.on_click, None));
        rows(&session);
        step(&host, point);
    };
    step(&host, "count 0");
    relocate("fix 30.3 120.2");
    let (_, cancel) = section(&session);
    assert_eq!(cancel.label, "取消定位");
    assert!(session.action(cancel.on_click, None));
    step(&host, "idle");
    relocate("fix 30.3 120.2");
    step(
        &host,
        r#"!reverse {"lookupSource":"coordinates","city":"旧结果"}"#,
    );
    assert!(rx.try_recv().is_err());
    step(
        &host,
        r#"reverse {"lookupSource":"coordinates","city":"杭州市"}"#,
    );
    assert_eq!(rx.try_recv().unwrap().0[0]["name"].as_str(), Some("杭州市"));

    relocate("fix 30.3 120.2");
    step(&host, "reverse timeout");
    assert_eq!(rx.try_recv().unwrap().0[0]["name"].as_str(), Some("杭州市"));
    relocate("fix 34.8 113.7");
    step(&host, r#"reverse {"lookupSource":"ip","city":"杭州市"}"#);
    let (saved, _) = rx.try_recv().unwrap();
    assert_eq!(saved[0]["name"].as_str(), Some("上次定位"));
    assert_eq!(saved[0]["latitude"].as_float(), Some(34.8));
    step(&host, "fail_start reverse");
    relocate("fix 39.9 116.4");
    assert_eq!(
        rx.try_recv().unwrap().0[0]["latitude"].as_float(),
        Some(39.9)
    );
    step(&host, "idle");
}

#[test]
fn denied_location_is_not_retried_on_restart_and_abandoned_requests_never_save() {
    let f = files("", false);
    let (mut host, rx) = editable(&f);
    step(&host, "deny");
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let (page, _) = section(&session);
    assert!(rx.try_recv().unwrap().0.is_empty());
    assert!(matches!(page[1].content(), PrefsNode::Input { .. }));
    assert!(
        matches!(page[2].content(), PrefsNode::Action(a) if a.label == "搜索城市" && !a.disabled)
    );
    assert!(
        matches!(page[3].content(), PrefsNode::Callout { title, action: Some(action), .. }
            if title.contains("Windows 未允许定位") && action.label == "位置设置")
    );
    step(&host, "attempts 1");
    step(&host, "idle");
    step(&host, "count 0");
    assert!(rx.try_recv().is_err());
    assert_eq!(host.unload("weather"), UnloadResult::Exited);

    let (mut host, rx) = editable(&f);
    step(&host, "idle");
    let retry = || {
        let session = host.router().open_preferences("weather").unwrap().unwrap();
        let (_, locate) = section(&session);
        assert_eq!(locate.label, "使用电脑定位");
        assert!(session.action(locate.on_click, None));
        assert_eq!(section(&session).1.label, "取消定位");
        session
    };
    drop(retry());
    step(&host, "idle");
    let session = retry();
    assert!(has(&view_after(&host, "attempts 2"), "正在获取位置…"));
    assert!(step(&host, "!fix 30.3 120.2").is_none());
    step(&host, "fix unavailable");
    let (_, action) = section(&session);
    assert!(session.action(action.on_click, None));
    rows(&session);
    step(&host, "attempts 3");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);
    assert!(rx.try_recv().is_err());
}

#[test]
fn setup_requires_a_durable_marker_before_touching_location() {
    let f = files("", false);
    let host = f.start();
    step(&host, "idle");
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let (page, locate) = section(&session);
    assert!(matches!(page[1].content(), PrefsNode::Input { .. }));
    assert!(session.action(locate.on_click, None));
    let page = rows(&session);
    assert!(
        matches!(page[3].content(), PrefsNode::Callout { title, .. } if title.contains("无法保存"))
    );
    step(&host, "attempts 0");
}

#[test]
fn setup_skips_saved_cities_and_external_edits_beat_manual_relocation() {
    let f = files(CITIES, false);
    let (mut host, saved) = editable(&f);
    step(&host, "idle");
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let (_, locate) = section(&session);
    step(&host, "attempts 0");
    assert!(session.action(locate.on_click, None));
    let (page, cancel) = section(&session);
    assert_eq!(cancel.label, "取消定位");
    assert_eq!(saved.try_recv().unwrap().0.len(), 3);
    assert!(matches!(page[1].content(), PrefsNode::Collection { .. }));
    echo_marker(&f, &mut host, &session);
    // 点击重建前的取消按钮也必须生效，不能把旧动作当成新的定位请求。
    assert!(session.action(cancel.on_click, None));
    let (page, locate) = section(&session);
    assert!(matches!(page[1].content(), PrefsNode::Input { .. }));
    step(&host, "idle");
    assert!(session.action(locate.on_click, None));
    rows(&session);
    // 顺序和 ID 都没变，改名也不是标记回声。
    let mut edit = discover(&f.dir).unwrap().plugins.remove(0).settings;
    edit.get_mut("cities").unwrap()[0]["name"] = "宁波".into();
    // SAFETY: 本次更新只重用隔离目录中的受信任脚本和 DLL。
    unsafe { host.update_settings("weather", edit, None) }.unwrap();
    rows(&session);
    assert!(has(&view_after(&host, "fix 30.3 120.2"), "宁波"));
    step(&host, "idle");
    assert!(saved.try_recv().is_err());
}

#[test]
#[ignore = "使用公开的 Photon 搜索闵行区，验证可选到区县并显示所属城市"]
fn live_search_reaches_districts() {
    let f = files("[plugins.weather.settings]\nlocation_tried = true", true);
    let host = f.start();
    let session = host.router().open_preferences("weather").unwrap().unwrap();
    let PrefsNode::Input { on_change, .. } = rows(&session)[1].content().clone() else {
        panic!("缺少输入框")
    };
    assert!(session.action(on_change, Some(SettingValue::String("闵行区".into()))));
    let PrefsNode::Action(button) = rows(&session)[2].content().clone() else {
        panic!("缺少搜索按钮")
    };
    assert!(session.action(button.on_click, None));
    rows(&session);
    assert!(rows(&session).iter().any(|row| matches!(row.content(),
        PrefsNode::Row { title, description: Some(region), .. }
            if title == "闵行区" && region.contains("上海市"))));
}

#[test]
fn manual_search_takes_priority_over_location_and_replies_are_scoped_to_the_session() {
    let f = files(&format!("[plugins.weather.settings]\n{METEO}"), false);
    let (mut host, rx) = editable(&f);
    let (open, requests) = mpsc::channel();
    assert!(
        host.router()
            .set_host_action_handler(move |action| open.send(action).unwrap())
    );
    present(&host, Some(Presentation::Expanded));
    click(&host, &view_after(&host, "attempts 0"), "添加城市");
    let island_script::HostAction::Settings(id) =
        requests.recv_timeout(Duration::from_secs(5)).unwrap()
    else {
        panic!("未打开插件设置")
    };
    assert_eq!(&*id, "weather");
    let search = |count| {
        let session = host.router().open_preferences(&id).unwrap().unwrap();
        let mut input = rows(&session);
        if count == 0 {
            assert!(rx.try_recv().unwrap().0.is_empty());
            assert_eq!(input.len(), 1);
            let manual = city_action(&input[0]);
            assert_eq!(manual.label, "手动选城");
            assert!(session.action(manual.on_click.clone(), None));
            input = rows(&session);
            step(&host, "idle");
        }
        step(&host, "attempts 1");
        let PrefsNode::Input { on_change, .. } = input[1].content() else {
            panic!("缺少输入框")
        };
        assert!(session.action(
            on_change.clone(),
            Some(SettingValue::String(" 杭州& ".into()))
        ));
        let page = rows(&session);
        step(&host, &format!("count {count}"));
        let PrefsNode::Action(button) = page[2].content() else {
            panic!("缺少搜索按钮")
        };
        assert!(session.action(button.on_click.clone(), None));
        rows(&session);
        step(
            &host,
            concat!(
                "url /api/?lang=default&layer=city&layer=county&layer=district&layer=locality",
                "&include=osm.place,osm.boundary.administrative&limit=5&q=%E6%9D%AD%E5%B7%9E%26"
            ),
        );
        session
    };
    // 居民点和行政边界可指向同一地点；忽略损坏的几何数据，保留跨省同名结果。
    let response = r#"search {"type":"FeatureCollection","features":[
        {"properties":{"name":"杭州","state":"四川"},"geometry":{"type":"Point","coordinates":[102.19527,30.06517]}},
        {"properties":{"name":"非法"},"geometry":{"type":"Point","coordinates":false}},
        {"properties":{"name":"杭州;Hangzhou","city":"杭州","state":"浙江","country":"中国","postcode":"310000"},
         "geometry":{"type":"Point","coordinates":[120.16142,30.29365]}},
        {"properties":{"name":"杭州","county":"浙江","state":"浙江","country":"中国"},"geometry":{"type":"Point","coordinates":[120.2,30.3]}},
        {"properties":{"name":"越界"},"geometry":{"type":"Point","coordinates":[0,999]}}
    ]}"#;
    drop(search(0));
    for (count, reply, hint) in [
        (1, "search timeout", "搜索失败"),
        (2, r#"search {"features":false}"#, "搜索失败"),
        (3, r#"search {"features":[]}"#, "未找到地点"),
    ] {
        let s = search(count);
        step(&host, reply);
        assert!(matches!(rows(&s)[3].content(),
            PrefsNode::Callout { title, .. } if title.starts_with(hint)));
    }
    let s = search(4);
    step(&host, &format!("!{response}"));
    step(&host, response);
    let results = rows(&s);
    assert_eq!(results.len(), 5);
    assert!(
        matches!(results[4].content(), PrefsNode::Row { description: Some(text), .. } if text == "浙江 · 中国")
    );
    assert!(rx.try_recv().is_err());
    assert!(s.action(city_action(&results[4]).on_click.clone(), None));
    rows(&s);
    let (saved, removed) = rx.try_recv().unwrap();
    assert!(removed.is_none());
    assert_eq!(saved[0]["name"].as_str(), Some("杭州"));
    assert_eq!(saved[0]["longitude"].as_float(), Some(120.16142));
    let view = view_after(&host, "url latitude=30.29365&longitude=120.16142");
    assert!(has(&view, "杭州") && !has(&view, "添加城市"));
    assert!(step(&host, "!fix 39.9 116.4").is_none());
    assert!(rx.try_recv().is_err());
    drop(s);
    let s = search(6);
    step(&host, response);
    let results = rows(&s);
    let existing = city_action(&results[4]);
    assert!(existing.disabled && existing.label == "已添加");
    assert!(s.action(city_action(&results[3]).on_click.clone(), None));
    let both = rows(&s);
    let (pair, _) = rx.try_recv().unwrap();
    assert_eq!(pair[1]["region"].as_str(), Some("四川"));
    let PrefsNode::Collection {
        items,
        on_reorder: Some(reorder),
        ..
    } = both[0].content()
    else {
        panic!("缺少可排序城市列表")
    };
    let ids = items
        .iter()
        .rev()
        .map(|row| SettingValue::String(row.id.clone()))
        .collect();
    assert!(s.action(reorder.clone(), Some(SettingValue::Array(ids))));
    let ordered = rows(&s);
    let (reversed, _) = rx.try_recv().unwrap();
    assert_eq!(reversed[0]["region"].as_str(), Some("四川"));
    assert_eq!(reversed[1]["region"].as_str(), Some("浙江 · 中国"));
    assert!(has(&view_after(&host, "count 7"), "杭州 · 浙江 · 中国"));
    let mut cold = f.start();
    assert!(has(&view_after(&cold, "idle"), "杭州 · 四川"));
    assert_eq!(cold.unload("weather"), UnloadResult::Exited);
    let remove = |row: &PrefsNode, index: usize| {
        let PrefsNode::Collection { items, .. } = row.content() else {
            panic!("缺少城市列表")
        };
        assert!(s.action(items[index].on_delete.clone().unwrap(), None));
        rows(&s)
    };
    let last = remove(&ordered[0], 1);
    let (remaining, removed) = rx.try_recv().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(removed.unwrap().title, "杭州");
    step(&host, "url latitude=30.06517&longitude=102.19527");
    remove(&last[0], 0);
    let (empty, removed) = rx.try_recv().unwrap();
    assert!(empty.is_empty() && removed.is_some());
    button(&view_after(&host, "idle"), "添加城市");
    assert_eq!(host.unload("weather"), UnloadResult::Exited);

    let (restarted, saved) = editable(&f);
    step(&restarted, "idle");
    let session = restarted
        .router()
        .open_preferences("weather")
        .unwrap()
        .unwrap();
    assert_eq!(section(&session).1.label, "使用电脑定位");
    step(&restarted, "attempts 0");
    assert!(saved.try_recv().is_err());
}
