//! 系统时间插件联测：校验 Header、全部 Channel 预览、预设与自定义占位符模板、胶囊排版自由度、首页无边框悬停月历与翻月交互、次页节日倒计时翻组与置顶、农历闰月与调休、复制与整点报时、偏好页及卸载回收。
#[allow(dead_code)]
#[path = "common/activity.rs"]
mod activity;
#[path = "common/appdata.rs"]
mod appdata;
#[allow(dead_code)]
#[path = "common/forms.rs"]
mod forms;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use activity::{button, change, click, expanded, present};
use island_core::{
    activity::{
        ActivityId, ActivitySnapshot, AlertSnapshot, ChannelPolicy, ExpandedSize, HostCommand,
        InterruptionLevel, Presentation, Residency,
    },
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint, Slot, ViewPath},
    prefs::{PrefsInput, PrefsNode, PrefsPage, SelectStyle, SettingType, SettingValue as V},
    stage::{PageChange, StageEvent},
    view::{Color, ViewKind},
};
use island_script::{PluginEvent, PluginHost, UnloadResult, discover, package};
use std::fs;
use support::Fixture;

const INIT_SOURCE: &str = include_str!("../../../plugins/clock/init.lua");
const SIBLING_MODULES: &[(&str, &str)] = &[
    (
        "calendar.lua",
        include_str!("../../../plugins/clock/calendar.lua"),
    ),
    (
        "holidays.lua",
        include_str!("../../../plugins/clock/holidays.lua"),
    ),
    (
        "format.lua",
        include_str!("../../../plugins/clock/format.lua"),
    ),
    (
        "views.lua",
        include_str!("../../../plugins/clock/views.lua"),
    ),
    (
        "skins.lua",
        include_str!("../../../plugins/clock/skins.lua"),
    ),
    (
        "prefs.lua",
        include_str!("../../../plugins/clock/prefs.lua"),
    ),
];

const CLOCK_HARNESS: &str = r#"
local real_time, real_after = os.time, island.after
local now = real_time { year = 2026, month = 12, day = 19, hour = 15, min = 39, sec = 36 }
local pending_cb = nil
local copied_last = ""
local http_fixtures = {}
local http_queue = {}

os.time = function(t)
  if t then return real_time(t) end
  return now
end

island.after = function(ms, fn)
  if ms == 0 then return real_after(ms, fn) end
  pending_cb = fn
  return {
    cancel = function()
      if pending_cb == fn then pending_cb = nil end
    end,
  }
end

package.loaded["island.http"] = {
  request_async = function(opts, cb)
    local job = { url = opts.url or "", cb = cb, cancelled = false }
    http_queue[#http_queue + 1] = job
    return function()
      job.cancelled = true
      job.cb = nil
    end
  end,
}

package.loaded["island.clipboard"] = {
  write = function(text)
    copied_last = text
    return true
  end,
}

island.on("step", function(cmd)
  if cmd == "copied?" then
    island.activity { id = "copied:" .. copied_last }
    return
  elseif cmd:sub(1, 9) == "mock_hol " then
    local yr, payload = cmd:match("^mock_hol (%d%d%d%d) (.+)$")
    http_fixtures[yr] = payload
  elseif cmd == "flush_http" then
    local guard = 0
    while #http_queue > 0 and guard < 32 do
      guard = guard + 1
      local batch = http_queue
      http_queue = {}
      for _, job in ipairs(batch) do
        if not job.cancelled and job.cb then
          local yr = job.url:match("(%d%d%d%d)")
          local body = yr and http_fixtures[yr]
          if body then
            job.cb({ status = 200, body = body, headers = {}, set_cookies = {} }, nil)
          else
            job.cb({ status = 404, body = "", headers = {}, set_cookies = {} }, nil)
          end
        end
      end
    end
  elseif cmd:sub(1, 5) == "goto " then
    local y, m, d, hh, mm, ss = cmd:match("^goto (%d+)%-(%d+)%-(%d+) (%d+):(%d+):(%d+)$")
    now = assert(real_time {
      year = tonumber(y), month = tonumber(m), day = tonumber(d),
      hour = tonumber(hh), min = tonumber(mm), sec = tonumber(ss),
    })
    local fire = assert(pending_cb, "missing scheduled clock timer")
    pending_cb = nil
    fire()
  elseif cmd:sub(1, 5) == "tick " then
    local delta = assert(tonumber(cmd:sub(6)))
    now = now + delta
    local fire = assert(pending_cb, "missing scheduled clock timer")
    pending_cb = nil
    fire()
  end
  island.activity { id = "receipt" }
end)
"#;

fn activity_id() -> ActivityId {
    ActivityId::new("clock", "clock")
}

fn setup(settings_toml: &str) -> Option<Fixture> {
    let f = Fixture::new();
    if !appdata::isolated(&f.dir).unwrap() {
        return None;
    }
    let dir = f.dir.join("plugins/clock");
    fs::create_dir_all(dir.join("clock.store")).unwrap();
    fs::copy(
        "../../plugins/clock/assets/icon.png",
        dir.join("clock.store/icon.png"),
    )
    .unwrap();
    for (name, content) in SIBLING_MODULES {
        fs::write(dir.join(name), content).unwrap();
    }
    let mut init = INIT_SOURCE.to_owned();
    let header_end = init.find("]=]").expect("missing header close") + 3;
    init.insert_str(header_end, CLOCK_HARNESS);
    fs::write(dir.join("init.lua"), init).unwrap();

    if !settings_toml.is_empty() {
        fs::write(
            f.dir.join("config.toml"),
            format!("[plugins.clock.settings]\n{settings_toml}"),
        )
        .unwrap();
    }
    Some(f)
}

#[track_caller]
fn next_upsert(host: &PluginHost) -> Box<ActivitySnapshot> {
    match support::next(host) {
        HostCommand::Upsert(s) if s.id == activity_id() => s,
        other => panic!("expected clock activity upsert, got: {other:?}"),
    }
}

fn step_cmds(host: &PluginHost, cmd: &str) -> Vec<HostCommand> {
    assert!(host.send(
        "clock",
        PluginEvent::Custom {
            name: "step".into(),
            payload: Some(cmd.as_bytes().to_vec()),
        }
    ));
    let mut out = Vec::new();
    loop {
        match support::next(host) {
            HostCommand::Upsert(s) if s.id.id.as_ref() == "receipt" => return out,
            HostCommand::Alert(a) if a.id.plugin.as_ref() == "host" => {
                panic!("clock callback error on {cmd}: {a:?}")
            }
            c => out.push(c),
        }
    }
}

fn latest_clock(cmds: &[HostCommand]) -> &ActivitySnapshot {
    cmds.iter()
        .rev()
        .find_map(|c| match c {
            HostCommand::Upsert(s) if s.id == activity_id() => Some(s.as_ref()),
            _ => None,
        })
        .expect("missing clock activity snapshot")
}

fn find_alert<'a>(cmds: &'a [HostCommand], channel: &str) -> Option<&'a AlertSnapshot> {
    cmds.iter().find_map(|c| match c {
        HostCommand::Alert(a) if a.channel.as_ref() == channel => Some(a.as_ref()),
        _ => None,
    })
}

fn compact_text(s: &ActivitySnapshot) -> String {
    layout::compact(&s.views, 1280., CompactKind::Single, None, &Monospace)
        .primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Text(t) => Some(t.text.content.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_text(layout: &Layout, needle: &str) -> bool {
    layout.primitives.iter().any(|p| match &p.paint {
        Paint::Text(t) => t.text.content.contains(needle),
        Paint::ScrollText(st) => st.content.contains(needle),
        _ => false,
    })
}

fn background_key(s: &ActivitySnapshot) -> Option<String> {
    let view = s.views.expanded.background.as_ref()?;
    Some(view.common.key.as_ref()?.0.to_string())
}

fn background_ops(s: &ActivitySnapshot) -> usize {
    match &s
        .views
        .expanded
        .background
        .as_ref()
        .expect("missing backdrop")
        .kind
    {
        ViewKind::Canvas(c) => c.ops.len(),
        other => panic!("expected canvas backdrop, got {other:?}"),
    }
}

fn capsule_key(s: &ActivitySnapshot, vertical: bool) -> Option<String> {
    let view = if vertical {
        s.views.background_vertical.as_ref()?
    } else {
        s.views.background.as_ref()?
    };
    Some(view.common.key.as_ref()?.0.to_string())
}

fn capsule_ops(s: &ActivitySnapshot, vertical: bool) -> usize {
    let view = if vertical {
        s.views
            .background_vertical
            .as_ref()
            .expect("missing vertical capsule background")
    } else {
        s.views
            .background
            .as_ref()
            .expect("missing capsule background")
    };
    match &view.kind {
        ViewKind::Canvas(c) => c.ops.len(),
        other => panic!("expected canvas capsule background, got {other:?}"),
    }
}

fn setting_keys(nodes: &[PrefsNode]) -> Vec<String> {
    nodes
        .iter()
        .filter_map(|node| match node.content() {
            PrefsNode::ManagedSetting { key } => Some(key.clone()),
            _ => None,
        })
        .collect()
}

fn skin_section(page: &PrefsPage) -> (Vec<String>, bool) {
    let PrefsNode::Stack { children, .. } = page.tabs[2].children[0].content() else {
        panic!("expected appearance stack");
    };
    let nodes = children
        .iter()
        .find_map(|node| match node.content() {
            PrefsNode::Section {
                title, children, ..
            } if title == "节日皮肤" => Some(children.as_slice()),
            _ => None,
        })
        .expect("missing 节日皮肤 section");
    let preview = nodes
        .iter()
        .any(|n| matches!(n.content(), PrefsNode::IslandPreview(_)));
    (setting_keys(nodes), preview)
}

fn probe(host: &PluginHost, query: &str, prefix: &str) -> String {
    assert!(host.send(
        "clock",
        PluginEvent::Custom {
            name: "step".into(),
            payload: Some(query.as_bytes().to_vec()),
        }
    ));
    match support::next(host) {
        HostCommand::Upsert(s) => {
            s.id.id
                .strip_prefix(prefix)
                .unwrap_or_else(|| panic!("unexpected probe id: {}", s.id.id))
                .to_owned()
        }
        other => panic!("unexpected probe response: {other:?}"),
    }
}

fn turn_page(host: &PluginHost, snap: &ActivitySnapshot, index: u8) -> Box<ActivitySnapshot> {
    let pager = snap.views.expanded.bottom.as_ref().unwrap();
    let ViewKind::Pager {
        pages, generation, ..
    } = &pager.kind
    else {
        panic!("expected pager in expanded.bottom");
    };
    assert_eq!(pages.len(), 2);
    assert!(host.route(StageEvent::PageChanged(PageChange {
        id: activity_id(),
        node: NodeId::Stable(Identity::Key(pager.common.key.clone().unwrap())),
        path: ViewPath {
            slot: Slot::Bottom,
            children: [].into(),
            generation: *generation,
        },
        index,
        key: pages[usize::from(index)].common.key.clone(),
    })));
    next_upsert(host)
}

#[test]
fn headers_residency_and_all_three_channel_previews_render_valid_layouts() {
    let Some(f) = setup("") else { return };
    let found = discover(&f.dir).unwrap();
    assert!(found.rejected.is_empty(), "{:?}", found.rejected);
    assert_eq!(found.plugins.len(), 1);
    let spec = &found.plugins[0];
    package::validate_id(&spec.id).unwrap();
    package::version(&spec.version).unwrap();
    assert_eq!(
        package::incompatibility(spec.api, spec.min_host.as_deref()),
        None
    );
    assert_eq!(
        spec.policy.channels["clock"],
        ChannelPolicy::Activity {
            resident: Residency::Always
        }
    );
    assert_eq!(
        spec.policy.channels["chime"],
        ChannelPolicy::Alert {
            enabled: true,
            level: InterruptionLevel::Peek
        }
    );
    assert_eq!(
        spec.policy.channels["feedback"],
        ChannelPolicy::Alert {
            enabled: true,
            level: InterruptionLevel::Peek
        }
    );

    assert!(spec.decode_icon(32.).unwrap().is_some());
    for (key, item) in spec.schema.iter() {
        if let SettingType::Select { style, .. } = &item.kind {
            let expected = if key == "week_start" {
                SelectStyle::Segmented
            } else {
                SelectStyle::Dropdown
            };
            assert_eq!(*style, expected, "unexpected select style for {key}");
        }
    }

    let mut host = f.start();
    let initial = next_upsert(&host);
    assert_eq!(initial.views.expanded.size, ExpandedSize::Xl);
    assert!(compact_text(&initial).contains("15:39"));
    assert!(compact_text(&initial).contains("冬月十一"));

    preview::check(&host, "clock", "clock", "农历丙午马年冬月十一");
    preview::check(&host, "clock", "chime", "整点报时");
    preview::check(&host, "clock", "feedback", "已复制当前时间");

    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}

#[test]
fn formats_presets_custom_templates_colon_blink_and_compact_layouts() {
    let Some(f) = setup("") else { return };

    let mut host = f.start();
    let _ = next_upsert(&host);

    for (fmt_val, expected) in [
        ("hms_24", "15:39:36"),
        ("hm_12", "下午 3:39"),
        ("hm_12_en", "03:39 PM"),
        ("shichen_24", "申时 15:39"),
        ("period_24", "下午 15:39"),
    ] {
        let mut t = toml::Table::new();
        t.insert("time_format".into(), fmt_val.into());
        change(&mut host, t);
        let snap = next_upsert(&host);
        let c = compact_text(&snap);
        assert!(c.contains(expected), "format {fmt_val} => {c}");
    }

    let mut custom = toml::Table::new();
    custom.insert("time_format".into(), "custom".into());
    custom.insert(
        "custom_format".into(),
        "[CST] YYYY/MM/DD W E AA hh:mm:ss LMD NEXT [D]DOY".into(),
    );
    custom.insert("compact_extra".into(), "none".into());
    custom.insert("leading_style".into(), "none".into());
    change(&mut host, custom);
    let custom_snap = next_upsert(&host);
    let c_txt = compact_text(&custom_snap);
    assert_eq!(
        c_txt,
        "CST 2026/12/19 周六 Sat 下午 03:39:36 冬月十一 冬至3天 D353"
    );
    assert!(custom_snap.views.compact_trailing.is_none());

    for layout_mode in ["split", "tight", "stacked"] {
        for lead in ["analog", "period", "icon"] {
            let mut patch = toml::Table::new();
            patch.insert("time_format".into(), "hm_24".into());
            patch.insert("compact_extra".into(), "countdown".into());
            patch.insert("compact_layout".into(), layout_mode.into());
            patch.insert("leading_style".into(), lead.into());
            patch.insert("blink_colon".into(), true.into());
            change(&mut host, patch);
            let snap = next_upsert(&host);
            let txt = compact_text(&snap);
            assert!(txt.contains("15:39") && txt.contains("冬至 3天"), "{txt}");
        }
    }

    let odd_cmds = step_cmds(&host, "tick 1");
    let odd_snap = latest_clock(&odd_cmds);
    assert!(compact_text(odd_snap).contains("15:39"));

    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}

#[test]
fn home_clickable_dual_calendars_and_second_page_festival_countdown() {
    let Some(f) = setup(r#"compact_extra = "countdown""#) else {
        return;
    };

    let mut host = f.start();
    let boot = next_upsert(&host);
    assert!(compact_text(&boot).contains("冬至 3天"));

    // 1. 展开即进入首页默认「三周全景双行大格日历」，直观呈现公历、农历、节气与跨年元旦休假
    present(&host, Some(Presentation::Expanded));
    let exp_snap = next_upsert(&host);
    let exp = expanded(&exp_snap);
    assert!(has_text(&exp, "2026.12–27.01"));
    assert!(has_text(&exp, "大雪第13天  ·  距冬至 3天"));
    assert!(has_text(&exp, "平安夜"));
    assert!(has_text(&exp, "圣诞节"));
    assert!(has_text(&exp, "元旦"));

    // 点击日历格子「1月1日 元旦」，锁定选中并展示农历、法定休假时长与距今天数
    click(&host, &exp, "1月1日 元旦");
    let clicked_snap = next_upsert(&host);
    let clicked_exp = expanded(&clicked_snap);
    assert!(has_text(
        &clicked_exp,
        "1/1 周五 · 冬月廿四 · 元旦 · 休3天 · 13天后"
    ));

    // 再次点击同一已选格子，便捷取消选中恢复今日状态
    click(&host, &clicked_exp, "1月1日 元旦");
    let unclicked_snap = next_upsert(&host);
    assert!(has_text(
        &expanded(&unclicked_snap),
        "大雪第13天  ·  距冬至 3天"
    ));

    // 前后翻页三周日历：严格断言 [<] 与 [>] 按钮坐标像素级静止，绝不随月份文字长短跑位
    let prev_rect_0 = button(&expanded(&unclicked_snap), "上一页日历").rect;
    let next_rect_0 = button(&expanded(&unclicked_snap), "下一页日历").rect;
    click(&host, &expanded(&unclicked_snap), "下一页日历");
    let next_3w = next_upsert(&host);
    let next_3w_exp = expanded(&next_3w);
    assert!(has_text(&next_3w_exp, "2027.01"));
    assert_eq!(button(&next_3w_exp, "上一页日历").rect, prev_rect_0);
    assert_eq!(button(&next_3w_exp, "下一页日历").rect, next_rect_0);
    let today_rect = button(&next_3w_exp, "回到今天").rect;

    // 再翻一页跨入 1–2 月，按钮位置依然纹丝不动
    click(&host, &next_3w_exp, "下一页日历");
    let next2_3w = next_upsert(&host);
    let next2_exp = expanded(&next2_3w);
    assert_eq!(button(&next2_exp, "上一页日历").rect, prev_rect_0);
    assert_eq!(button(&next2_exp, "下一页日历").rect, next_rect_0);
    assert_eq!(button(&next2_exp, "回到今天").rect, today_rect);

    click(&host, &next2_exp, "回到今天");
    let home_3w = next_upsert(&host);
    assert!(has_text(&expanded(&home_3w), "2026.12–27.01"));

    // 2. 热切换为「精致日历页卡片 + 整月全景紧凑双历」，校验翻月按钮同样固定不跑位
    let mut month_mode = toml::Table::new();
    month_mode.insert("calendar_view".into(), "full_month".into());
    month_mode.insert("leading_style".into(), "calendar".into());
    change(&mut host, month_mode);
    let m_snap = next_upsert(&host);
    let m_exp = expanded(&m_snap);
    assert!(has_text(&m_exp, "2026.12"));
    let m_prev_rect = button(&m_exp, "上一个月").rect;
    let m_next_rect = button(&m_exp, "下一个月").rect;
    click(&host, &m_exp, "12月22日 冬至");
    let m_sel = next_upsert(&host);
    assert!(has_text(
        &expanded(&m_sel),
        "12/22 周二 · 冬月十四 · 冬至 · 3天后"
    ));
    click(&host, &expanded(&m_sel), "下一个月");
    let m_jan = next_upsert(&host);
    let m_jan_exp = expanded(&m_jan);
    assert!(has_text(&m_jan_exp, "2027.01"));
    assert_eq!(button(&m_jan_exp, "上一个月").rect, m_prev_rect);
    assert_eq!(button(&m_jan_exp, "下一个月").rect, m_next_rect);
    click(&host, &m_jan_exp, "回到今天");
    let back_snap = next_upsert(&host);
    assert!(has_text(&expanded(&back_snap), "2026.12"));

    // 3. 翻到次页（第 2 页：节假日倒计时），点选「关注节日 元旦」并校验翻组到末组时按钮不跑位
    let page2_snap = turn_page(&host, &back_snap, 1);
    let p2_exp0 = expanded(&page2_snap);
    let cd_prev_rect = button(&p2_exp0, "上一组节日").rect;
    let cd_next_rect = button(&p2_exp0, "下一组节日").rect;
    click(&host, &p2_exp0, "关注节日 元旦");
    let pinned_snap = next_upsert(&host);
    assert!(compact_text(&pinned_snap).contains("元旦 13天"));
    let pinned_exp = expanded(&pinned_snap);
    assert!(has_text(&pinned_exp, "2027-01-01 周五  ·  农历冬月廿四"));
    assert!(has_text(&pinned_exp, "休3天"));
    assert!(has_text(&pinned_exp, "距元旦 13天"));

    click(&host, &pinned_exp, "下一组节日");
    let next_grp = next_upsert(&host);
    let next_grp_exp = expanded(&next_grp);
    assert_eq!(button(&next_grp_exp, "上一组节日").rect, cd_prev_rect);
    assert_eq!(button(&next_grp_exp, "下一组节日").rect, cd_next_rect);
    assert!(has_text(&next_grp_exp, "小年") || has_text(&next_grp_exp, "除夕"));
    click(&host, &next_grp_exp, "上一组节日");
    let prev_grp = next_upsert(&host);
    click(&host, &expanded(&prev_grp), "关注节日 元旦");
    let auto_snap = next_upsert(&host);
    assert!(compact_text(&auto_snap).contains("冬至 3天"));

    // 顶栏一键复制当前时间
    click(&host, &expanded(&auto_snap), "复制当前时间");
    let fb = support::next(&host);
    assert!(matches!(fb, HostCommand::Alert(ref a) if a.channel.as_ref() == "feedback"));
    assert!(probe(&host, "copied?", "copied:").contains("2026年12月19日 星期六 15:39:36"));

    present(&host, Some(Presentation::Compact));
    let _ = next_upsert(&host);
    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}

#[test]
fn lunar_leap_months_statutory_workdays_custom_events_chime_and_preferences() {
    let config = r#"
hourly_chime = true
chime_quiet_night = true
custom_events = [
  { id = "ev_bday", name = "妈妈农历生日", calendar = "lunar", month = 11, day = 15, enabled = true },
  { id = "ev_exam", name = "年度发布日", calendar = "once", once_date = "2026-12-20", enabled = true },
]
"#;
    let Some(f) = setup(config) else { return };

    let mut host = f.start();
    let _ = next_upsert(&host);
    present(&host, Some(Presentation::Expanded));
    let exp = expanded(&next_upsert(&host));

    assert!(has_text(&exp, "年度发布日"));
    assert!(has_text(&exp, "妈妈农历生日"));

    let chime_cmds = step_cmds(&host, "goto 2026-12-19 16:00:00");
    let chime = find_alert(&chime_cmds, "chime").expect("expected 16:00 hourly chime alert");
    assert_eq!(chime.channel.as_ref(), "chime");
    let repeat_cmds = step_cmds(&host, "goto 2026-12-19 16:00:05");
    assert!(find_alert(&repeat_cmds, "chime").is_none());

    let night_cmds = step_cmds(&host, "goto 2026-12-19 23:00:00");
    assert!(find_alert(&night_cmds, "chime").is_none());

    let leap_cmds = step_cmds(&host, "goto 2025-07-25 09:30:00");
    let leap_snap = latest_clock(&leap_cmds);
    assert!(compact_text(leap_snap).contains("闰六月初一"));

    let work_cmds = step_cmds(&host, "goto 2026-02-14 10:00:00");
    let work_snap = latest_clock(&work_cmds);
    assert!(compact_text(work_snap).contains("·班"));

    let eve_cmds = step_cmds(&host, "goto 2026-02-16 20:00:00");
    let eve_snap = latest_clock(&eve_cmds);
    assert!(eve_snap.active);
    assert!(compact_text(eve_snap).contains("除夕·休"));
    assert!(has_text(&expanded(eve_snap), "农历乙巳蛇年腊月廿九"));

    let spring_cmds = step_cmds(&host, "goto 2026-02-17 08:00:00");
    let spring_snap = latest_clock(&spring_cmds);
    assert!(spring_snap.active);
    assert!(compact_text(spring_snap).contains("春节·休"));
    assert!(has_text(&expanded(spring_snap), "农历丙午马年正月初一"));

    let session = host.router().open_preferences("clock").unwrap().unwrap();
    let page = prefs::page(&session);
    let titles: Vec<&str> = page.tabs.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["胶囊与格式", "节假日与倒计时", "外观与报时"]);
    let PrefsNode::Stack { children, .. } = page.tabs[0].children[0].content() else {
        panic!("expected display stack");
    };
    let PrefsNode::Section {
        children: preview_children,
        ..
    } = children[0].content()
    else {
        panic!("expected preview section");
    };
    assert!(matches!(
        preview_children[0].content(),
        PrefsNode::IslandPreview(_)
    ));
    drop(session);

    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}

#[test]
fn preferences_validates_and_commits_custom_lunar_anniversary() {
    let Some(f) = setup("") else { return };
    let (mut host, writes) = f.start_with_drafts();
    let _ = next_upsert(&host);

    let session = host.router().open_preferences("clock").unwrap().unwrap();
    let p0 = prefs::page(&session);

    let add_action = p0.tabs[1]
        .children
        .iter()
        .find_map(|n| match n.content() {
            PrefsNode::Section { actions, .. } => actions.iter().find(|a| a.label == "添加纪念日"),
            _ => None,
        })
        .expect("missing 添加纪念日 button");
    assert!(session.action(add_action.on_click.clone(), None));

    let draft_page = prefs::page(&session);
    assert!(draft_page.subview.is_some());
    let (cal_node, _) =
        forms::input(forms::rows(&draft_page), "历法与重复方式").expect("missing calendar select");
    assert!(matches!(
        cal_node.content(),
        PrefsNode::Input {
            field: PrefsInput::SearchSelect {
                searchable: false,
                ..
            },
            ..
        }
    ));

    let edit = forms::change(
        &session,
        forms::rows(&draft_page),
        "名称",
        V::String("外婆寿辰".into()),
    );
    let edit = forms::change(&session, forms::rows(&edit), "月份 (1–12)", V::Integer(2));
    let edit = forms::change(&session, forms::rows(&edit), "日期 (1–31)", V::Integer(30));
    forms::press(&session, &edit, "保存");
    let rejected = prefs::page(&session);
    assert!(rejected.subview.is_some());
    assert!(forms::notice(forms::rows(&rejected), "2 月最多 29 天"));
    assert!(writes.try_recv().is_err());

    let edit = forms::change(
        &session,
        forms::rows(&rejected),
        "历法与重复方式",
        V::String("lunar".into()),
    );
    let edit = forms::change(&session, forms::rows(&edit), "月份 (1–12)", V::Integer(12));
    let edit = forms::change(&session, forms::rows(&edit), "日期 (1–31)", V::Integer(8));
    forms::press(&session, &edit, "保存");

    let saved_page = prefs::page(&session);
    assert!(saved_page.subview.is_none());
    let committed = writes
        .try_recv()
        .expect("expected committed custom_events draft");
    let ev = &committed.settings["custom_events"][0];
    assert_eq!(ev["name"].as_str(), Some("外婆寿辰"));
    assert_eq!(ev["calendar"].as_str(), Some("lunar"));
    assert_eq!(ev["month"].as_integer(), Some(12));
    assert_eq!(ev["day"].as_integer(), Some(8));

    drop(session);
    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}

#[test]
fn online_holiday_sync_applies_new_year_and_persists_in_local_cache() {
    let Some(f) = setup("sync_holidays = false") else {
        return;
    };

    let mut host = f.start();
    let _ = next_upsert(&host);

    // 注入 2028 年 (holiday-cn 格式) 与 2029 年 (timor.tech 备用源格式) 线上节假日调休安排
    let mock_2028 = r#"mock_hol 2028 {"year":2028,"days":[{"name":"元旦","date":"2028-01-01","isOffDay":true},{"name":"元旦","date":"2028-01-02","isOffDay":true},{"name":"元旦","date":"2028-01-03","isOffDay":true},{"name":"元旦","date":"2028-01-04","isOffDay":false},{"name":"春节","date":"2028-01-26","isOffDay":true},{"name":"春节","date":"2028-01-27","isOffDay":true}]}"#;
    let mock_2029 = r#"mock_hol 2029 {"code":0,"holiday":{"01-01":{"holiday":true,"name":"元旦","date":"2029-01-01"},"01-02":{"holiday":false,"name":"元旦前补班","date":"2029-01-02"},"02-12":{"holiday":true,"name":"春节","date":"2029-02-12"},"02-13":{"holiday":true,"name":"春节","date":"2029-02-13"},"02-14":{"holiday":true,"name":"春节","date":"2029-02-14"}}}"#;
    let _ = step_cmds(&host, mock_2028);
    let _ = step_cmds(&host, mock_2029);
    let _ = step_cmds(&host, "goto 2028-01-04 09:00:00");

    // 开启联网同步开关，派发异步 HTTP 回执，自动拉取 2028/2029 年国务院调休数据并写入本机缓存
    let mut enable_sync = toml::Table::new();
    enable_sync.insert("sync_holidays".into(), true.into());
    change(&mut host, enable_sync);
    let _ = next_upsert(&host);
    let flush_cmds = step_cmds(&host, "flush_http");
    let synced_snap = latest_clock(&flush_cmds);
    assert!(
        compact_text(synced_snap).contains("·班"),
        "expected 2028-01-04 makeup workday from online sync"
    );
    assert_eq!(host.unload("clock"), UnloadResult::Exited);

    // 关闭联网同步后重启宿主，应直接从 %LOCALAPPDATA%\Island\state\clock-holidays.tsv 零延迟恢复 2028/2029 调休标记
    fs::write(
        f.dir.join("config.toml"),
        "[plugins.clock.settings]\nsync_holidays = false\n",
    )
    .unwrap();
    let mut host2 = f.start();
    let _ = next_upsert(&host2);
    let cached_cmds = step_cmds(&host2, "goto 2028-01-04 09:00:00");
    assert!(compact_text(latest_clock(&cached_cmds)).contains("·班"));
    let holiday_cmds = step_cmds(&host2, "goto 2028-01-02 09:00:00");
    assert!(compact_text(latest_clock(&holiday_cmds)).contains("·休"));
    let timor_cmds = step_cmds(&host2, "goto 2029-01-02 09:00:00");
    assert!(compact_text(latest_clock(&timor_cmds)).contains("·班"));
    assert_eq!(host2.unload("clock"), UnloadResult::Exited);
}

#[test]
fn holiday_skins_follow_festival_days_and_restore_default_accent() {
    let Some(f) = setup("") else { return };
    let mut host = f.start();
    let initial = next_upsert(&host);
    assert_eq!(initial.accent, Some(Color::rgb(0x5AC8FA)));
    assert_eq!(background_key(&initial).as_deref(), Some("clock_bg"));
    assert_eq!(background_ops(&initial), 1);
    assert_eq!(capsule_key(&initial, false), None);
    assert_eq!(capsule_key(&initial, true), None);

    let cases: [(&str, u32, &str, &str, &str); 9] = [
        (
            "2026-01-01 09:00:00",
            0x64B5FF,
            "new_year",
            "clock_bg:new_year",
            "元旦",
        ),
        (
            "2026-02-16 20:00:00",
            0xFF453A,
            "spring",
            "clock_bg:spring",
            "除夕",
        ),
        (
            "2026-02-17 08:00:00",
            0xFF453A,
            "spring",
            "clock_bg:spring",
            "春节",
        ),
        (
            "2026-03-03 09:00:00",
            0xFF9F0A,
            "lantern",
            "clock_bg:lantern",
            "元宵",
        ),
        (
            "2026-06-19 09:00:00",
            0x30D158,
            "dragon_boat",
            "clock_bg:dragon_boat",
            "端午",
        ),
        (
            "2026-08-19 09:00:00",
            0xBF5AF2,
            "qixi",
            "clock_bg:qixi",
            "七夕",
        ),
        (
            "2026-09-25 09:30:00",
            0xFF9F0A,
            "mid_autumn",
            "clock_bg:mid_autumn",
            "中秋",
        ),
        (
            "2026-10-01 09:00:00",
            0xFF3B30,
            "national",
            "clock_bg:national",
            "国庆",
        ),
        (
            "2026-12-25 09:00:00",
            0x30D158,
            "christmas",
            "clock_bg:christmas",
            "圣诞",
        ),
    ];
    for (when, accent, skin, key, festival) in cases {
        let cmds = step_cmds(&host, &format!("goto {when}"));
        let snap = latest_clock(&cmds);
        assert_eq!(snap.accent, Some(Color::rgb(accent)), "{festival} accent");
        assert_eq!(
            background_key(snap).as_deref(),
            Some(key),
            "{festival} backdrop key"
        );
        assert!(
            background_ops(snap) > 1,
            "{festival} expected decorations in backdrop"
        );
        assert_eq!(
            capsule_key(snap, false),
            Some(format!("clock_capsule:h:{skin}")),
            "{festival} capsule background"
        );
        assert!(
            capsule_ops(snap, false) >= 4,
            "{festival} expected capsule motif strokes"
        );
        assert_eq!(
            capsule_key(snap, true),
            Some(format!("clock_capsule:v:{skin}")),
            "{festival} vertical capsule background"
        );
        assert!(capsule_ops(snap, true) >= 4);
        assert!(
            has_text(&expanded(snap), festival),
            "{festival} should be shown"
        );
    }

    let cmds = step_cmds(&host, "goto 2026-12-19 15:39:36");
    let normal = latest_clock(&cmds);
    assert_eq!(normal.accent, Some(Color::rgb(0x5AC8FA)));
    assert_eq!(background_key(normal).as_deref(), Some("clock_bg"));
    assert_eq!(background_ops(normal), 1);
    assert_eq!(capsule_key(normal, false), None);
    assert_eq!(capsule_key(normal, true), None);
    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}

#[test]
fn holiday_skin_toggles_and_preferences_preview() {
    let Some(f) = setup(
        "skin_mode = \"fixed\"\nskin_holiday = \"christmas\"\nskin_accent = true\nskin_card = false\nskin_capsule = true\n",
    ) else {
        return;
    };
    let mut host = f.start();
    let initial = next_upsert(&host);
    assert_eq!(initial.accent, Some(Color::rgb(0x30D158)));
    assert_eq!(background_key(&initial).as_deref(), Some("clock_bg"));
    assert_eq!(background_ops(&initial), 1);
    assert_eq!(
        capsule_key(&initial, false),
        Some("clock_capsule:h:christmas".to_owned())
    );

    let session = host.router().open_preferences("clock").unwrap().unwrap();
    let page = prefs::page(&session);
    assert_eq!(
        skin_section(&page),
        (
            vec![
                "skin_mode".to_owned(),
                "skin_holiday".to_owned(),
                "skin_accent".to_owned(),
                "skin_card".to_owned(),
                "skin_capsule".to_owned(),
            ],
            true
        )
    );
    drop(session);

    let mut card = toml::Table::new();
    card.insert("skin_card".into(), true.into());
    change(&mut host, card);
    let card_snap = next_upsert(&host);
    assert_eq!(
        background_key(&card_snap).as_deref(),
        Some("clock_bg:christmas")
    );
    assert!(background_ops(&card_snap) > 1);
    assert_eq!(
        capsule_key(&card_snap, false),
        Some("clock_capsule:h:christmas".to_owned())
    );

    let mut no_capsule = toml::Table::new();
    no_capsule.insert("skin_capsule".into(), false.into());
    change(&mut host, no_capsule);
    let no_capsule_snap = next_upsert(&host);
    assert_eq!(no_capsule_snap.accent, Some(Color::rgb(0x30D158)));
    assert_eq!(
        background_key(&no_capsule_snap).as_deref(),
        Some("clock_bg:christmas")
    );
    assert_eq!(capsule_key(&no_capsule_snap, false), None);
    assert_eq!(capsule_key(&no_capsule_snap, true), None);

    let mut no_accent = toml::Table::new();
    no_accent.insert("skin_accent".into(), false.into());
    change(&mut host, no_accent);
    let no_accent_snap = next_upsert(&host);
    assert_eq!(no_accent_snap.accent, Some(Color::rgb(0x5AC8FA)));
    assert_eq!(
        background_key(&no_accent_snap).as_deref(),
        Some("clock_bg:christmas")
    );
    assert_eq!(capsule_key(&no_accent_snap, false), None);

    let mut auto = toml::Table::new();
    auto.insert("skin_mode".into(), "auto".into());
    change(&mut host, auto);
    let auto_snap = next_upsert(&host);
    assert_eq!(auto_snap.accent, Some(Color::rgb(0x5AC8FA)));
    assert_eq!(background_key(&auto_snap).as_deref(), Some("clock_bg"));
    assert_eq!(capsule_key(&auto_snap, false), None);
    let session = host.router().open_preferences("clock").unwrap().unwrap();
    let page = prefs::page(&session);
    assert_eq!(
        skin_section(&page),
        (
            vec![
                "skin_mode".to_owned(),
                "skin_accent".to_owned(),
                "skin_card".to_owned(),
                "skin_capsule".to_owned(),
            ],
            true
        )
    );
    drop(session);

    let mut off = toml::Table::new();
    off.insert("skin_mode".into(), "off".into());
    change(&mut host, off);
    let off_snap = next_upsert(&host);
    assert_eq!(off_snap.accent, Some(Color::rgb(0x5AC8FA)));
    assert_eq!(background_key(&off_snap).as_deref(), Some("clock_bg"));
    assert_eq!(capsule_key(&off_snap, false), None);
    let session = host.router().open_preferences("clock").unwrap().unwrap();
    let page = prefs::page(&session);
    assert_eq!(skin_section(&page), (vec!["skin_mode".to_owned()], false));
    drop(session);

    let cmds = step_cmds(&host, "goto 2026-02-17 08:00:00");
    let spring = latest_clock(&cmds);
    assert_eq!(spring.accent, Some(Color::rgb(0x5AC8FA)));
    assert_eq!(background_key(spring).as_deref(), Some("clock_bg"));
    assert_eq!(capsule_key(spring, false), None);
    assert_eq!(host.unload("clock"), UnloadResult::Exited);
}
