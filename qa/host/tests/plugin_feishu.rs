#[allow(dead_code)]
#[path = "common/activity.rs"]
mod activity;
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/inbox.rs"]
mod inbox;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use inbox::{AVATAR, click, compact, expanded, step};
use island_core::{
    activity::{ActivityId, AlertEndReason, AlertSnapshot, HostCommand},
    layout::{Layout, Paint},
    stage::StageEvent,
};
use island_script::{PluginEvent, PluginHost, UnloadResult};
use std::{fs, time::Duration};
use support::{Fixture, next};

const SCRIPT: &str = include_str!("../../../plugins/feishu/init.lua");
const MOCK: &str = r#"
local running
package.loaded["island.feishu"] = {
  watch = function() assert(not running); running = {}; return running end,
  cancel = function(worker) assert(worker == running); running = nil end,
}
package.loaded["island.apps"] = { activate = function(source, name)
  assert(source == "com.electron.Feishu" and name == "Feishu")
  island.activity { id = "opened" }
  return "window"
end }
island.notifications.watch = function(filter, send)
  assert(filter.source == "com.electron.Feishu" and filter.default_enabled)
  island.on("step", function(cmd)
    if cmd == "new" then
      send { added = {
        {id="a", texts={"小林","讨论一下加急和会议"}, avatar=png},
        {id="b", texts={"设计组","小林：原型更新了"}},
        {id="c", texts={"飞书日历","周会即将开始"}},
        {id="d", texts={"飞书审批","请审批"}},
        {id="e", texts={"[加急] 设计组","[有人@我] 请确认"}},
      }, updated={}, removed={} }
    elseif cmd == "replace" then
      send { added={}, updated={{id="a", texts={"小林", "新内容"}}}, removed={"c"} }
    elseif cmd == "remove" then
      send { added={}, updated={}, removed={"a"} }
    elseif cmd == "pair" then
      send { added={{id="f", texts={"阿远", "对齐时间"}}}, updated={}, removed={} }
    elseif cmd == "retract" then
      send { added={}, updated={}, removed={"f"} }
    elseif cmd == "off" then assert(not running) end
    island.activity { id="receipt" }
  end)
  return {cancel=function() assert(not running) end}
end
"#;

fn activity_id() -> ActivityId {
    ActivityId::new("feishu", "inbox")
}

fn install(files: &Fixture, script: &str) {
    let dir = files.dir.join("plugins");
    fs::create_dir(dir.join("feishu.store")).unwrap();
    fs::copy(
        "../../plugins/feishu/assets/icon.png",
        dir.join("feishu.store/icon.png"),
    )
    .unwrap();
    fs::write(dir.join("feishu.lua"), script).unwrap();
}

fn labels(view: &Layout) -> Vec<&str> {
    view.primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Text(t) => Some(t.text.content.as_ref()),
            _ => None,
        })
        .collect()
}

fn popup(host: &PluginHost, text: &str) {
    assert!(host.send(
        "feishu",
        PluginEvent::Custom {
            name: "island.feishu.popup".into(),
            payload: Some(text.as_bytes().to_vec()),
        }
    ));
}

fn timeout(host: &PluginHost, alert: &AlertSnapshot) {
    assert!(host.route(StageEvent::AlertEnded(
        alert.id.clone(),
        alert.revision,
        AlertEndReason::Timeout,
    )));
}

#[test]
fn live_filters_privacy_replacement_and_inbox_actions() {
    let files = Fixture::new();
    let (header, body) = SCRIPT.split_once("]]").unwrap();
    install(&files, &format!("{header}]]{AVATAR}{MOCK}{body}"));
    let mut host = files.start();
    let events = step(&host, "new");
    let alerts: Vec<_> = events
        .iter()
        .map(|event| {
            let HostCommand::Alert(a) = event else {
                panic!("缺少通知")
            };
            assert!(a.clickable);
            a.as_ref()
        })
        .collect();
    assert_eq!(
        alerts.iter().map(|a| &*a.channel).collect::<Vec<_>>(),
        ["message", "group", "calendar", "app", "urgent"]
    );
    // 系统先到时忽略同文小窗；小窗先到时原位更新，系统撤回仍能命中。
    popup(&host, "飞书审批\0请审批");
    assert!(step(&host, "sync").is_empty());
    popup(&host, "阿远\0对齐时间");
    let HostCommand::Alert(first) = next(&host) else {
        panic!("缺少小窗提醒")
    };
    assert!(matches!(&step(&host, "pair")[..], [HostCommand::Alert(a)] if a.id == first.id));
    assert_eq!(
        step(&host, "retract"),
        [HostCommand::Dismiss(first.id.clone())]
    );
    let friend = alerts[0];
    assert_eq!(labels(&compact(&friend.views, None)), ["小林"]);
    assert!(matches!(&expanded(&friend.views).primitives[0].paint,
        Paint::Image(i, _) if i.bgra.as_ref() == [0,0,255,255]));
    timeout(&host, friend);
    timeout(&host, alerts[1]);
    let events = step(&host, "replace");
    let list = expanded(&inbox::activity(&events).views);
    assert!(labels(&list).contains(&"新内容"));
    assert!(
        events
            .iter()
            .any(|cmd| matches!(cmd, HostCommand::Dismiss(id) if id == &alerts[2].id))
    );

    // 隐私开关即时覆盖横幅、积压内容和可访问名称。
    activity::change(
        &mut host,
        toml::toml! { hide_content=true group=false urgent=false alert_duration=8 },
    );
    let events = step(&host, "sync");
    let list = expanded(&inbox::activity(&events).views);
    assert_eq!(
        &labels(&list)[..4],
        ["飞书通知", "1 条待处理", "飞书", "有新消息"]
    );
    activity::button(&list, "打开 飞书");
    assert!(
        events
            .iter()
            .any(|cmd| matches!(cmd, HostCommand::Dismiss(id) if id == &alerts[4].id))
    );
    assert!(events.iter().any(|cmd| matches!(cmd, HostCommand::Alert(a)
        if &*a.channel == "app" && labels(&expanded(&a.views)) == ["飞书","有新消息"])));
    popup(&host, "设计组\0小林：普通消息");
    popup(&host, "设计组\0小林：[有人@我] 私密内容");
    let HostCommand::Alert(mention) = next(&host) else {
        panic!("未提醒提及")
    };
    assert_eq!(&*mention.channel, "mention");
    assert_eq!(mention.duration, Some(Duration::from_secs(8)));
    assert_eq!(labels(&compact(&mention.views, None)), ["飞书"]);
    assert_eq!(labels(&expanded(&mention.views)), ["飞书", "有新消息"]);
    timeout(&host, &mention);
    let events = step(&host, "sync");
    let list = expanded(&inbox::activity(&events).views);
    assert_eq!(labels(&list)[1], "2 条待处理 · 1 条提到我");
    assert!(!labels(&list).iter().any(|text| text.contains("私密")));
    click(&host, &list, &format!("open:{}", mention.id.id));
    assert!(matches!(next(&host), HostCommand::Upsert(s) if &*s.id.id == "opened"));
    assert!(matches!(next(&host), HostCommand::Upsert(_)));
    assert_eq!(step(&host, "remove"), [HostCommand::End(activity_id())]);

    activity::change(&mut host, toml::toml! { hide_content=false popup=false });
    popup(&host, "关闭后\0不再显示");
    let events = step(&host, "off");
    assert!(
        matches!(&events[..], [HostCommand::Alert(a)] if labels(&expanded(&a.views)) == ["飞书审批", "请审批"])
    );
    activity::change(&mut host, toml::toml! { popup=true });
    for text in ["", "仅一段正文"] {
        popup(&host, text);
        let HostCommand::Alert(a) = next(&host) else {
            panic!("缺少通用提醒")
        };
        assert_eq!(labels(&compact(&a.views, None)), ["飞书"]);
        timeout(&host, &a);
        let HostCommand::Upsert(snapshot) = next(&host) else {
            panic!("缺少积压通知")
        };
        if !text.is_empty() {
            let list = expanded(&snapshot.views);
            assert!(labels(&list).contains(&text));
            click(&host, &list, "clear");
            assert_eq!(next(&host), HostCommand::End(activity_id()));
        }
    }
    let events = step(&host, "sync");
    assert!(events.is_empty());
    assert_eq!(host.unload("feishu"), UnloadResult::Exited);
}

#[test]
fn native_listener_and_all_channel_previews() {
    let files = Fixture::shadow();
    let modules = ["feishu", "apps"];
    files.install_modules(&cdylib::build(&modules, false), &modules);
    // 冷加载 DLL 不占用每次预览的 300ms 预算；同时确认实际线程随设置启停。
    install(
        &files,
        &format!(
            r#"{SCRIPT}
island.on("step", function(cmd)
  assert((worker ~= nil) == (cmd == "on"))
  island.activity {{ id="receipt" }}
end)
"#
        ),
    );
    let mut host = files.start();
    step(&host, "on");
    for (channel, text) in [
        ("inbox", "飞书通知"),
        ("message", "小林"),
        ("group", "项目组"),
        ("mention", "有人@我"),
        ("urgent", "加急"),
        ("calendar", "飞书日历"),
        ("app", "飞书审批"),
    ] {
        preview::check(&host, "feishu", channel, text);
    }
    activity::change(&mut host, toml::toml! { popup=false });
    step(&host, "off");
    activity::change(&mut host, toml::toml! { popup=true });
    step(&host, "on");
    assert_eq!(host.unload("feishu"), UnloadResult::Exited);
}
