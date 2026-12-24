//! 真宿主回放扫码、保存、选设备和回读。仅显式启用的二维码测试会联网。
#[path = "common/cdylib.rs"]
mod cdylib;
#[allow(dead_code)]
#[path = "common/forms.rs"]
mod forms;
#[allow(dead_code)]
#[path = "common/inbox.rs"]
mod inbox;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use forms::{change, input, press, rows};
use inbox::step;
use island_core::{
    activity::HostCommand,
    arbiter::Owner,
    layout::Paint,
    prefs::{PrefsInput, PrefsNode, SettingValue as V},
    stage::StageEvent,
};
use island_script::UnloadResult;
use prefs::page;
use std::fs;

fn files() -> support::Fixture {
    let files = support::Fixture::new();
    let modules = ["mijia", "json"];
    files.install_modules(&cdylib::build(&modules, false), &modules);
    files
}

#[test]
fn invalid_session_wakes_vm_and_worker_is_reclaimed() {
    let files = files();
    files.plugin(
        "worker-test",
        r#"
        local mi = require "island.mijia"
        local worker = assert(mi.start())
        island.on("island.mijia.ready", function()
            local value, reason = mi.take(worker)
            assert(not value and reason == "auth")
            mi.close(worker)
            mi.close(worker)
            assert(not mi.request(worker, "poll"))
            island.activity { id = "checked" }
        end)
        assert(not mi.request(worker, "read", "123"))
        assert(mi.request(worker, "homes", "invalid"))
        local ok, err = mi.request(worker, "poll")
        assert(not ok and err == "busy")
    "#,
    );
    let mut host = files.start();
    assert!(matches!(support::next(&host),HostCommand::Upsert(s) if &*s.id.id == "checked"));
    assert_eq!(host.unload("worker-test"), UnloadResult::Exited);
}

fn plugin(mock: bool) -> support::Fixture {
    let files = files();
    let mut entry = fs::read_to_string("../../plugins/mijia/init.lua").unwrap();
    if mock {
        let start = entry.find("]]").unwrap() + 2;
        entry.insert_str(
            start,
            &format!(
                "\n{}\n{}\n",
                inbox::AVATAR,
                include_str!("../../../plugins/mijia/tests/cloud.lua")
            ),
        );
    }
    let dir = files.dir.join("plugins/mijia");
    fs::create_dir(&dir).unwrap();
    fs::rename(files.dir.join("plugins/island"), dir.join("island")).unwrap();
    fs::write(dir.join("init.lua"), entry).unwrap();
    fs::copy("../../plugins/mijia/view.lua", dir.join("view.lua")).unwrap();
    files
}

#[test]
#[ignore = "访问小米登录服务，并由上游创建或读取本机安装标识"]
fn live_qr_and_cancel_poll() {
    use island_script::PrefsUpdate;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::Threading::WaitForSingleObject,
    };
    let files = plugin(false);
    let (mut host, drafts) = files.start_with_drafts();
    let s = host.router().open_preferences("mijia").unwrap().unwrap();
    press(&s, &page(&s), "扫码登录");
    loop {
        // SAFETY: 等待期间 s 持有事件。只断言图片已解码，不输出二维码或会话内容。
        let wake = unsafe { WaitForSingleObject(HANDLE(s.wake_handle().as_raw_handle()), 50000) };
        assert_eq!(wake, WAIT_OBJECT_0);
        let Some(PrefsUpdate::Page(p)) = s.try_take() else {
            panic!("偏好页加载失败")
        };
        if let Some(PrefsNode::Image(_)) = forms::section(&p).first().map(PrefsNode::content) {
            press(&s, &p, "取消登录");
            assert!(forms::section(&page(&s)).is_empty());
            break;
        }
        for row in rows(&p) {
            if let PrefsNode::Callout { title, .. } = row.content() {
                panic!("{title}");
            }
        }
    }
    assert!(drafts.try_recv().is_err());
    drop(s);
    assert_eq!(host.unload("mijia"), UnloadResult::Exited);
}

#[test]
fn scan_pin_control_readback_and_logout() {
    let files = plugin(true);
    let (mut host, drafts) = files.start_with_drafts();
    let first = host.recv_timeout(std::time::Duration::from_secs(5));
    assert!(
        matches!(first, Some(HostCommand::Upsert(a)) if &*a.id.id == "home"),
        "{:?}",
        host.router().diagnostics().plugins[0].recent_log
    );
    preview::check(&host, "mijia", "home", "阅读灯");
    let s = host.router().open_preferences("mijia").unwrap().unwrap();
    press(&s, &page(&s), "扫码登录");
    step(&host, "login qr");
    let qr = page(&s);
    assert!(matches!(
        forms::section(&qr)[0].content(),
        PrefsNode::Image(_)
    ));
    press(&s, &qr, "取消登录");
    step(&host, "idle session-test");
    assert!(drafts.try_recv().is_err());
    press(&s, &page(&s), "扫码登录");
    step(&host, "login qr");
    step(&host, "poll session-test");
    let login = drafts.try_recv().unwrap();
    let slot = login.settings["account"]["slot"].as_str().unwrap();
    assert_eq!(
        login.secrets[slot].as_deref(),
        Some(b"session-test".as_slice())
    );
    assert!(!login.settings.to_string().contains("session-test"));
    step(
        &host,
        r#"restore [{"value":"1","label":"家"},{"value":"2","label":"办公室"}]"#,
    );
    change(&s, rows(&page(&s)), "家庭", V::String("1".into()));
    assert_eq!(
        drafts.try_recv().unwrap().settings["account"]["home"].as_str(),
        Some("1")
    );
    step(
        &host,
        r#"devices:1 [{"id":"lamp","name":"阅读灯","room":"书房","online":true},{"id":"env","name":"温湿度计","room":"客厅","online":true}]"#,
    );
    change(
        &s,
        rows(&page(&s)),
        "常用设备（最多 8 台）",
        V::Array(vec![V::String("lamp".into()), V::String("env".into())]),
    );
    assert_eq!(
        drafts.try_recv().unwrap().settings["account"]["pins"][0].as_str(),
        Some("lamp")
    );
    let updates = step(
        &host,
        r#"read:["lamp","env"] {"lamp":{"power":{"value":true,"writable":true},"brightness":{"value":60,"range":[5,100,5],"writable":true}},"env":{"temperature":{"value":21.5,"writable":false}}}"#,
    );
    let activity = updates
        .iter()
        .rev()
        .find_map(|cmd| match cmd {
            HostCommand::Upsert(a) if &*a.id.id == "home" => Some(a),
            _ => None,
        })
        .unwrap();
    let layout = inbox::expanded(&activity.views);
    let slider = layout
        .primitives
        .iter()
        .find(|p| matches!(p.paint, Paint::Slider(_)))
        .unwrap();
    assert!(host.route(StageEvent::SliderCommit {
        serial: 1,
        owner: Owner::Activity(activity.id.clone()),
        node: slider.id.clone(),
        path: slider.path.clone(),
        value: 0.51,
    }));
    step(
        &host,
        r#"write:lamp:brightness:55 {"lamp":{"power":{"value":true,"writable":true},"brightness":{"value":55,"range":[5,100,5],"writable":true}}}"#,
    );
    let toggle = layout
        .primitives
        .iter()
        .find(|p| matches!(p.paint, Paint::Toggle(_)))
        .unwrap();
    assert!(host.route(StageEvent::Click {
        serial: 2,
        owner: Owner::Activity(activity.id.clone()),
        node: toggle.id.clone(),
        path: toggle.path.clone(),
        toggle: Some(false)
    }));
    step(
        &host,
        r#"write:lamp:power:false {"lamp":{"power":{"value":false,"writable":true}}}"#,
    );
    let off = page(&s);
    // 写入单台设备不能覆盖同批传感器的只读卡片。
    assert!(format!("{off:?}").contains("21.5 °C"));
    let PrefsNode::Card { children, .. } = rows(&off)[3].content() else {
        panic!()
    };
    assert!(input(children, "亮度").is_none());
    let (power, _) = input(children, "电源").unwrap();
    assert!(matches!(
        power.content(),
        PrefsNode::Input {
            field: PrefsInput::Toggle(false),
            ..
        }
    ));
    change(&s, children, "电源", V::Bool(true));
    step(&host, "write:lamp:power:true timeout");
    step(&host, "idle");
    let failed = page(&s);
    assert!(forms::notice(rows(&failed), "超时"));
    press(&s, &failed, "刷新设备");
    step(&host, r#"homes [{"value":"1","label":"家"}]"#);
    step(
        &host,
        r#"devices:1 [{"id":"lamp","name":"阅读灯","room":"书房","online":false}]"#,
    );
    step(&host, r#"read:["lamp"] {}"#);
    let recovered = page(&s);
    assert!(format!("{recovered:?}").contains("离线"));
    press(&s, &recovered, "退出登录");
    step(&host, "idle");
    assert_eq!(drafts.try_recv().unwrap().secrets[slot], None);
    drop(s);
    assert_eq!(host.unload("mijia"), UnloadResult::Exited);
}
