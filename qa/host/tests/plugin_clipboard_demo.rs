//! 只回放示例数据，验证遮罩、搜索、固定和清理走真实宿主路由。
#[allow(dead_code)]
#[path = "common/activity.rs"]
mod activity;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    activity::{ActivityId, HostCommand, Presentation},
    layout::{Layout, Paint, Slot},
    stage::{StageEvent, TextEdit},
    view::EditorEvent,
};
use island_script::{PluginHost, UnloadResult};

const ID: &str = "clipboard-demo";

fn activity_id() -> ActivityId {
    ActivityId::new(ID, "history")
}

fn next(host: &PluginHost) -> Layout {
    let HostCommand::Upsert(s) = support::next(host) else {
        panic!("未收到剪贴板快照")
    };
    assert_eq!(s.id, activity_id());
    activity::expanded(&s)
}

fn contains(view: &Layout, needle: &str) -> bool {
    view.primitives
        .iter()
        .any(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.contains(needle)))
}

#[test]
fn search_pin_clear_and_hide() {
    let files = support::Fixture::new();
    std::fs::copy(
        "../../sdk/examples/clipboard-demo.lua",
        files.dir.join("plugins/clipboard-demo.lua"),
    )
    .unwrap();
    let mut host = files.start();
    let mut view = next(&host);
    assert!(!contains(&view, "设计"));
    activity::present(&host, Some(Presentation::Expanded));
    let tap = |view: &Layout, label| {
        activity::click(&host, view, label);
        next(&host)
    };
    view = tap(&view, "查看记录");
    assert_eq!(activity::button(&view, "查看第 5 条").page, Some(1));
    view = tap(&view, "搜索全部记录");
    let editor = view
        .primitives
        .iter()
        .find(|p| p.path.slot == Slot::Bottom)
        .unwrap();
    // 搜索词只在第一条的末行，列表应显示命中行，而非首行。
    assert!(host.route(StageEvent::TextEditor(TextEdit {
        id: activity_id(),
        node: editor.id.clone(),
        path: editor.path.clone(),
        text: "重试".into(),
        selection: Default::default(),
        kind: EditorEvent::Submit,
    })));
    view = next(&host);
    assert!(contains(&view, "复制失败时如何重试"));
    view = tap(&view, "模拟复制第 1 条");
    assert!(contains(&view, "已模拟"));
    for action in [
        "查看第 1 条",
        "固定",
        "返回",
        "管理记录",
        "清空未固定",
        "确认删除",
    ] {
        view = tap(&view, action);
    }
    assert!(contains(&view, "松林会议室") && !contains(&view, "cargo test"));
    activity::present(&host, Some(Presentation::Compact));
    let cover = next(&host);
    assert!(!contains(&cover, "松林会议室"));
    activity::button(&cover, "查看记录");
    // 清理不应影响设置里的独立演示数据。
    preview::check(&host, ID, "history", "cargo test");
    assert_eq!(host.unload(ID), UnloadResult::Exited);
}
