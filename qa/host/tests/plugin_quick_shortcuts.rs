//! 快捷打开插件联测：加载与分组翻页排版、Shell 图标异步就绪、失效目标点击提示、偏好新增条目与卸载回收。
#[path = "common/appdata.rs"]
mod appdata;
#[path = "common/cdylib.rs"]
mod cdylib;
#[allow(dead_code)]
#[path = "common/forms.rs"]
mod forms;
#[path = "common/prefs.rs"]
mod prefs;
#[allow(dead_code, reason = "各插件只使用共享夹具中的部分操作")]
#[path = "runtime/support.rs"]
mod support;

use island_core::{
    activity::{ActivitySnapshot, ExpandedSize, HostCommand},
    arbiter::Owner,
    layout::{self, Layout, Monospace, Paint, Primitive},
    prefs::PrefsNode,
    stage::StageEvent,
};
use island_script::{PluginHost, UnloadResult};
use std::{
    fs,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use support::Fixture;

const WAIT: Duration = Duration::from_secs(8);
const WIDTH: f32 = 1920.;
const MODULES: [&str; 1] = ["shortcuts"];

fn plugin_files() -> Fixture {
    let files = Fixture::new();
    let dir = files.dir.join("plugins/quick-shortcuts");
    fs::create_dir_all(dir.join("island")).unwrap();
    static DLLS: OnceLock<PathBuf> = OnceLock::new();
    let dlls = DLLS.get_or_init(|| cdylib::build(&MODULES, false));
    fs::copy(
        dlls.join("island_shortcuts.dll"),
        dir.join("island/shortcuts.dll"),
    )
    .unwrap();
    for file in fs::read_dir("../../plugins/quick-shortcuts").unwrap() {
        let file = file.unwrap();
        if file.path().extension().is_some_and(|ext| ext == "lua") {
            fs::copy(file.path(), dir.join(file.file_name())).unwrap();
        }
    }
    fs::create_dir(dir.join("quick-shortcuts.store")).unwrap();
    fs::copy(
        "../../plugins/quick-shortcuts/assets/icon.png",
        dir.join("quick-shortcuts.store/icon.png"),
    )
    .unwrap();
    files
}

#[track_caller]
fn receive(host: &PluginHost, deadline: Instant, expected: &str) -> HostCommand {
    deadline
        .checked_duration_since(Instant::now())
        .and_then(|left| host.recv_timeout(left))
        .unwrap_or_else(|| panic!("timed out waiting for {expected}"))
}

fn expanded(views: &island_core::activity::ActivityViews) -> Layout {
    layout::expanded(views, views.expanded.size, WIDTH, &Monospace)
}

#[track_caller]
fn button<'a>(view: &'a Layout, label: &str) -> &'a Primitive {
    view.buttons()
        .find(
            |p| matches!(&p.paint, Paint::Button(b) if b.accessible_name.as_deref() == Some(label)),
        )
        .unwrap_or_else(|| panic!("missing button {label}"))
}

fn click(host: &PluginHost, snapshot: &ActivitySnapshot, layout: &Layout, label: &str) {
    let button = button(layout, label);
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner: Owner::Activity(snapshot.id.clone()),
        node: button.id.clone(),
        path: button.path.clone(),
        toggle: None,
    }));
}

fn has_text(layout: &Layout, expected: &str) -> bool {
    layout
        .primitives
        .iter()
        .any(|p| matches!(&p.paint, Paint::Text(run) if run.text.content.contains(expected)))
}

fn tile_has_image(layout: &Layout, label: &str) -> bool {
    let button = button(layout, label);
    layout.primitives.iter().any(|p| {
        p.parent_button.as_ref() == Some(&button.id) && matches!(p.paint, Paint::Image(..))
    })
}

#[test]
fn loads_groups_icons_failed_open_notice_and_unloads() {
    let files = plugin_files();
    if !appdata::isolated(&files.dir).unwrap() {
        return;
    }
    let folder = files.dir.join("项目 文件夹");
    fs::create_dir(&folder).unwrap();
    let missing = files.dir.join("missing-target.bin");
    fs::write(
        files.dir.join("config.toml"),
        format!(
            "[plugins.quick-shortcuts.settings]\n\
             columns = 6\n\
             groups = [ {{ id = \"g1\", name = \"常用\" }}, {{ id = \"g2\", name = \"其他\" }} ]\n\
             items = [\n\
               {{ id = \"folder\", name = \"项目文件夹\", kind = \"folder\", path = '{}', group = \"g1\", icon_mode = \"auto\" }},\n\
               {{ id = \"missing\", name = \"失效链接\", kind = \"file\", path = '{}', group = \"g1\", icon_mode = \"auto\" }},\n\
               {{ id = \"emoji\", name = \"火箭\", kind = \"url\", url = \"https://example.com\", group = \"g2\", icon_mode = \"emoji\", icon_emoji = \"🚀\" }},\n\
             ]\n",
            folder.display(),
            missing.display()
        ),
    )
    .unwrap();

    let mut host = files.start();
    let deadline = Instant::now() + WAIT;
    let snapshot = loop {
        let HostCommand::Upsert(s) = receive(&host, deadline, "quick-shortcuts activity") else {
            panic!("expected activity snapshot")
        };
        if s.id.plugin.as_ref() != "quick-shortcuts" || s.id.id.as_ref() != "main" {
            continue;
        }
        assert_eq!(s.views.expanded.size, ExpandedSize::Xl);
        let view = expanded(&s.views);
        if tile_has_image(&view, "打开 项目文件夹") {
            break s;
        }
    };
    let view = expanded(&snapshot.views);

    // 收起胶囊与展开头部
    assert!(has_text(&view, "快捷打开"));
    assert!(has_text(&view, "常用 · 第 1/2 页"));
    assert!(matches!(
        button(&view, "刷新全部图标").paint,
        Paint::Button(_)
    ));
    assert!(matches!(
        button(&view, "管理快捷方式与分组").paint,
        Paint::Button(_)
    ));

    // 每个图标格的名称都必须水平居中在图标正下方，不能因固定文字宽度而偏左。
    for label in ["打开 项目文件夹", "打开 失效链接", "打开 火箭"] {
        let tile = button(&view, label);
        let name = view
            .primitives
            .iter()
            .find(|p| {
                p.parent_button.as_ref() == Some(&tile.id) && matches!(p.paint, Paint::Text(_))
            })
            .unwrap_or_else(|| panic!("missing name label for {label}"));
        assert!(
            (name.rect.center().0 - tile.rect.center().0).abs() < 0.5,
            "{label} name is not centered under its icon: {:?} vs {:?}",
            name.rect,
            tile.rect
        );
    }
    // 两行网格与第二组页的条目均被宿主预排
    assert!(has_text(&view, "项目文件夹"));
    assert!(has_text(&view, "失效链接"));
    assert!(has_text(&view, "火箭"));
    assert!(has_text(&view, "🚀"));
    // 文件夹图标已异步解码为图像；缺失目标退回占位符号
    assert!(tile_has_image(&view, "打开 项目文件夹"));
    assert!(!tile_has_image(&view, "打开 失效链接"));

    // 点击失效目标不会启动外部程序，只更新副标题提示
    click(&host, &snapshot, &view, "打开 失效链接");
    let HostCommand::Upsert(notified) = receive(&host, deadline, "failed open notice") else {
        panic!("expected notice snapshot")
    };
    let notified_view = expanded(&notified.views);
    assert!(has_text(&notified_view, "找不到目标文件或文件夹"));
    assert_eq!(host.unload("quick-shortcuts"), UnloadResult::Exited);
}

#[test]
fn preferences_add_item_and_group_through_entities() {
    let files = plugin_files();
    if !appdata::isolated(&files.dir).unwrap() {
        return;
    }
    let (mut host, writes) = files.start_with_drafts();
    let deadline = Instant::now() + WAIT;
    loop {
        let HostCommand::Upsert(s) = receive(&host, deadline, "quick-shortcuts activity") else {
            panic!("expected activity snapshot")
        };
        if s.id.plugin.as_ref() == "quick-shortcuts" && s.id.id.as_ref() == "main" {
            break;
        }
    }

    let session = host
        .router()
        .open_preferences("quick-shortcuts")
        .unwrap()
        .unwrap();
    let page = prefs::page(&session);
    assert_eq!(page.tabs.len(), 3);
    assert_eq!(page.tabs[0].title, "快捷方式");
    assert_eq!(page.tabs[1].title, "分组");
    assert_eq!(page.tabs[2].title, "外观与图标");

    // 快捷方式页签添加网址条目
    let add_item = page.tabs[0]
        .children
        .iter()
        .find_map(|node| match node.content() {
            PrefsNode::Section { actions, .. } => {
                actions.iter().find(|action| action.label == "添加快捷方式")
            }
            _ => None,
        })
        .expect("missing 添加快捷方式 action");
    assert!(session.action(add_item.on_click.clone(), None));

    let draft = prefs::page(&session);
    assert!(draft.subview.is_some());
    let edit = forms::change(
        &session,
        forms::rows(&draft),
        "名称",
        island_core::prefs::SettingValue::String("示例网站".into()),
    );
    let edit = forms::change(
        &session,
        forms::rows(&edit),
        "网址",
        island_core::prefs::SettingValue::String("example.org".into()),
    );
    let edit = forms::change(
        &session,
        forms::rows(&edit),
        "图标来源",
        island_core::prefs::SettingValue::String("emoji".into()),
    );
    let edit = forms::change(
        &session,
        forms::rows(&edit),
        "Emoji 或字符",
        island_core::prefs::SettingValue::String("🚀".into()),
    );
    forms::press(&session, &edit, "保存");
    let committed = writes
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("expected committed item draft");
    let saved = prefs::page(&session);
    assert!(saved.subview.is_none());
    let item = &committed.settings["items"][0];
    assert_eq!(item["name"].as_str(), Some("示例网站"));
    assert_eq!(item["kind"].as_str(), Some("url"));
    assert_eq!(item["url"].as_str(), Some("example.org"));
    assert_eq!(item["icon_mode"].as_str(), Some("emoji"));
    assert_eq!(item["icon_emoji"].as_str(), Some("🚀"));
    assert!(item["id"].as_str().is_some_and(|id| !id.is_empty()));

    // 添加文件夹条目时，路径字段切换为系统文件夹选择器
    assert!(session.action(add_item.on_click.clone(), None));
    let draft = prefs::page(&session);
    let edit = forms::change(
        &session,
        forms::rows(&draft),
        "名称",
        island_core::prefs::SettingValue::String("项目文件夹".into()),
    );
    let edit = forms::change(
        &session,
        forms::rows(&edit),
        "类型",
        island_core::prefs::SettingValue::String("folder".into()),
    );
    let path_label = "文件、文件夹或快捷方式路径";
    let field = forms::rows(&edit)
        .iter()
        .find_map(|node| match node.content() {
            PrefsNode::Input {
                label: Some(label),
                field,
                ..
            } if label == path_label => Some(field),
            _ => None,
        });
    assert!(matches!(
        field,
        Some(island_core::prefs::PrefsInput::FilePicker {
            directory: true,
            ..
        })
    ));
    let edit = forms::change(
        &session,
        forms::rows(&edit),
        path_label,
        island_core::prefs::SettingValue::String(r"C:\Users\asus\项目 文件夹".into()),
    );
    forms::press(&session, &edit, "保存");
    let committed = writes
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("expected committed folder item draft");
    let folder = &committed.settings["items"][1];
    assert_eq!(folder["name"].as_str(), Some("项目文件夹"));
    assert_eq!(folder["kind"].as_str(), Some("folder"));
    assert_eq!(folder["path"].as_str(), Some(r"C:\Users\asus\项目 文件夹"));

    // 分组页签添加分组
    let saved = prefs::page(&session);
    let add_group = saved.tabs[1]
        .children
        .iter()
        .find_map(|node| match node.content() {
            PrefsNode::Section { actions, .. } => {
                actions.iter().find(|action| action.label == "添加分组")
            }
            _ => None,
        })
        .expect("missing 添加分组 action");
    assert!(session.action(add_group.on_click.clone(), None));
    let draft = prefs::page(&session);
    let edit = forms::change(
        &session,
        forms::rows(&draft),
        "分组名称",
        island_core::prefs::SettingValue::String("常用".into()),
    );
    forms::press(&session, &edit, "保存");
    let committed = writes
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("expected committed group draft");
    assert_eq!(
        committed.settings["groups"][0]["name"].as_str(),
        Some("常用")
    );

    drop(session);
    assert_eq!(host.unload("quick-shortcuts"), UnloadResult::Exited);
}
