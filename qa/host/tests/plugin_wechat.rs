//! 验证微信消息插件的类型开关（服务号与公众号默认静默）、横幅右上角直接关闭、实时设置、已读撤回、点击直达、预览与真实 DLL 卸载。
#[path = "common/cdylib.rs"]
mod cdylib;
#[allow(dead_code)]
#[path = "common/inbox.rs"]
mod inbox;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code)]
#[path = "runtime/support.rs"]
mod support;

use inbox::{AVATAR, click, compact, expanded, press, step};
use island_core::{
    activity::{
        ActivityId, AlertEndReason::*, AlertSnapshot, ChannelPolicy, DEFAULT_ALERT_TTL,
        HostCommand, Residency,
    },
    arbiter::Owner,
    layout::{Layout, Paint},
    stage::StageEvent,
    view::{Color, ImageFit},
};
use island_script::{PluginHost, SettingsUpdate, UnloadResult};
use std::{fs, time::Duration};
use support::{Fixture, next};

const ICON: &[u8] = include_bytes!("../../../plugins/wechat/assets/icon.png");
const SCRIPT: &str = include_str!("../../../plugins/wechat/init.lua");

const MOCK_MODULE: &str = r#"
local M = {}
local listener
local outcomes = {}

function M.watch(fn)
  listener = fn
  island.on("step", function(cmd)
    if cmd == "initial" then
      _G.__mock_time = "10:41"
      listener {
        added = {
          { id = "xiaolin", kind = "message", title = "小林", body = "明天一起去骑车吗？", unread = 1, muted = false, mention = false, foreground = false, avatar = png },
          { id = "ayuan", kind = "message", title = "阿远", body = "点右上角直接关掉", unread = 1, muted = false, mention = false, foreground = false },
          { id = "ride@chatroom", kind = "group", title = "周末骑行群", sender = "阿远", body = "明早八点集合", unread = 2, muted = true, mention = true, foreground = false, avatar = png:sub(1, -2) },
          { id = "noisy@chatroom", kind = "group", title = "闲聊大群", sender = "路人", body = "刷屏消息", unread = 5, muted = true, mention = false, foreground = false },
          { id = "service_box", kind = "service", title = "服务号", sender = "顺丰速运", body = "您的快件已签收", unread = 1, muted = false, mention = false, foreground = false },
          { id = "gh_weekly", kind = "official", title = "技术周刊", body = "第 42 期已发布", unread = 1, muted = false, mention = false, foreground = false },
        },
        updated = {},
        removed = {},
      }
    elseif cmd == "group_joins" then
      listener {
        added = {
          { id = "trip@chatroom", kind = "group", body = '"小林"邀请"小王"加入了群聊' },
          { id = "team@chatroom", kind = "group", body = '你邀请“小王”加入了群聊' },
          { id = "session:123:骑行社", title = "骑行社", kind = "message", body = '"小林"通过扫描你分享的二维码加入群聊' },
        },
        updated = {
          { id = "ride@chatroom", kind = "group", muted = true, mention = true,
            body = '“小林” 通过扫描 “小王” 分享的二维码加入了群聊。' },
        },
      }
    elseif cmd == "join_discussion" then
      listener {
        updated = {
          { id = "trip@chatroom", kind = "group", title = "旅行群", sender = "阿远", body = '"小林"邀请"小王"加入了群聊' },
          { id = "session:123:骑行社", title = "骑行社", kind = "message", body = '怎么通过扫描二维码加入群聊？' },
        },
      }
    elseif cmd == "service_and_official" then
      _G.__mock_time = "10:42"
      listener {
        added = {
          { id = "notify_msg", kind = "service", title = "服务通知", sender = "顺丰速运", body = "您的快件已签收", unread = 1, muted = false, mention = false, foreground = false },
          { id = "gh_weekly", kind = "official", title = "技术周刊", body = "第 42 期已发布", unread = 1, muted = false, mention = true, foreground = false },
        },
        updated = {},
        removed = {},
      }
    elseif cmd == "update_in_flight" then
      _G.__mock_time = "10:43"
      listener {
        added = {},
        removed = {},
        updated = {
          { id = "xiaolin", kind = "message", title = "小林", body = "记得带头盔", unread = 2, muted = false, mention = false, foreground = false, avatar = png },
          { id = "gh_weekly", kind = "official", title = "技术周刊", body = "勘误更新", unread = 2, muted = false, mention = false, foreground = false },
        },
      }
    elseif cmd == "group_and_fg_filter" then
      _G.__mock_time = "10:44"
      listener {
        added = {
          { id = "unmuted@chatroom", kind = "group", title = "项目讨论组", sender = "小王", body = "普通群聊消息", unread = 1, muted = false, mention = false, foreground = false },
          { id = "at_me@chatroom", kind = "group", title = "项目讨论组", sender = "小王", body = "请确认排期", unread = 1, muted = false, mention = true, foreground = false },
          { id = "fg_friend", kind = "message", title = "前台好友", body = "前台静默时不弹窗", unread = 1, muted = false, mention = false, foreground = true },
        },
        updated = {},
        removed = {},
      }
    elseif cmd == "read_xiaolin" then
      listener { added = {}, updated = {}, removed = { "xiaolin" } }
    elseif cmd == "dual" then
      listener { added = {
        { id = "session:123:小林", kind = "message", title = "小林", body = "账号一" },
        { id = "session:456:小林", kind = "message", title = "小林", body = "账号二" },
        { id = "flash:456:2", kind = "message", title = "微信", body = "有新消息" },
      } }
    elseif cmd == "flash" then
      _G.__mock_time = "10:45"
      listener {
        added = {
          { id = "flash:123:1", kind = "message", title = "微信", body = "有新消息", unread = 1, muted = false, mention = false, foreground = false },
        },
        updated = {},
        removed = {},
      }
    elseif cmd == "flash_content" then
      _G.__mock_time = "10:46"
      listener {
        added = {
          { id = "real_chat", kind = "message", title = "小林", body = "刚才那条", unread = 1, muted = false, mention = false, foreground = false },
        },
        updated = {},
        removed = { "flash:123:1" },
      }
    end
    island.activity { id = "receipt" }
  end)
  return function() listener = nil end
end

function M.activate(id)
  if id == nil then
    island.activity { id = "opened_main" }
    return true
  end
  if id == "ride@chatroom" and not outcomes[id] then
    outcomes[id] = true
    island.activity { id = "wake-failed" }
    return false
  end
  island.activity { id = "opened:" .. id }
  return true
end

return M
"#;

const TIME_PATCH: &str = r#"
_G.__mock_time = "10:40"
os.date = function(fmt) assert(fmt == "%H:%M"); return _G.__mock_time end
"#;

fn labels(view: &Layout) -> Vec<&str> {
    view.primitives
        .iter()
        .filter_map(|p| match &p.paint {
            Paint::Text(t) => Some(t.text.content.as_ref()),
            _ => None,
        })
        .collect()
}

#[derive(Clone, Copy)]
struct WeChatPrefs {
    message: bool,
    group: bool,
    mention: bool,
    service: bool,
    official: bool,
    alert_duration: i64,
    hide_content: bool,
    ignore_muted: bool,
    suppress_foreground: bool,
}

impl Default for WeChatPrefs {
    fn default() -> Self {
        Self {
            message: true,
            group: true,
            mention: true,
            service: false,
            official: false,
            alert_duration: 15,
            hide_content: false,
            ignore_muted: true,
            suppress_foreground: false,
        }
    }
}

fn apply_settings(host: &mut PluginHost, prefs: WeChatPrefs) {
    let settings = [
        ("message".into(), toml::Value::Boolean(prefs.message)),
        ("group".into(), toml::Value::Boolean(prefs.group)),
        ("mention".into(), toml::Value::Boolean(prefs.mention)),
        ("service".into(), toml::Value::Boolean(prefs.service)),
        ("official".into(), toml::Value::Boolean(prefs.official)),
        (
            "hide_content".into(),
            toml::Value::Boolean(prefs.hide_content),
        ),
        (
            "alert_duration".into(),
            toml::Value::Integer(prefs.alert_duration),
        ),
        (
            "ignore_muted".into(),
            toml::Value::Boolean(prefs.ignore_muted),
        ),
        (
            "suppress_foreground".into(),
            toml::Value::Boolean(prefs.suppress_foreground),
        ),
    ]
    .into_iter()
    .collect();
    // SAFETY: 同一受信任插件与临时目录，验证当前代实时监听 settings 事件而不触发重载。
    let updated = unsafe { host.update_settings("wechat", settings, None) }.unwrap();
    assert_eq!(updated, SettingsUpdate::Applied);
}

#[test]
fn wechat_plugin_routes_uia_batches_previews_settings_and_activation() {
    let files = Fixture::new();
    let dir = files.dir.join("plugins");
    fs::create_dir_all(dir.join("island")).unwrap();
    fs::create_dir_all(dir.join("wechat.store")).unwrap();
    fs::write(dir.join("wechat.store/icon.png"), ICON).unwrap();
    fs::write(
        dir.join("island/wechat.lua"),
        format!("{AVATAR}\n{MOCK_MODULE}"),
    )
    .unwrap();

    let (header, body) = SCRIPT.split_once("]]").unwrap();
    fs::write(
        dir.join("wechat.lua"),
        format!("{header}]]{TIME_PATCH}{body}"),
    )
    .unwrap();

    let mut host = files.start();
    let loaded = &host.plugins()[0].settings;
    for (k, expected) in [
        ("message", true),
        ("group", true),
        ("mention", true),
        ("service", false),
        ("official", false),
        ("hide_content", false),
    ] {
        assert_eq!(loaded.get(k), Some(&toml::Value::Boolean(expected)), "{k}");
    }
    assert_eq!(
        loaded.get("alert_duration"),
        Some(&toml::Value::Integer(15))
    );

    let inbox_id = ActivityId::new("wechat", "inbox");
    let channels = host.plugins()[0].policy.channels.clone();
    assert_eq!(
        channels["inbox"],
        ChannelPolicy::Activity {
            resident: Residency::OnDemand
        }
    );
    for ch in ["message", "group", "service", "official"] {
        assert_eq!(channels[ch], ChannelPolicy::DEFAULT_ALERT);
    }

    let wx_icon = island_script::decode_image(ICON, None).unwrap();
    let expect_activity = |host: &PluginHost, id: &str| {
        let HostCommand::Upsert(s) = next(host) else {
            panic!("预期 Activity {id}");
        };
        assert_eq!(s.id, ActivityId::new("wechat", id));
        s
    };

    // 启动即发布 active = false 的空闲单元：按需模式下隐藏，设为常驻后无消息也保留微信图标（无红点）并支持一键打开微信。
    let idle = expect_activity(&host, "inbox");
    assert!(!idle.active);
    let idle_folded = compact(&idle.views, None);
    let [idle_icon] = idle_folded.primitives.as_slice() else {
        panic!("无消息常驻紧凑态应仅展示无红点微信图标");
    };
    assert!(matches!(&idle_icon.paint, Paint::Image(i, _) if i.source_hash == wx_icon.source_hash));
    let idle_expanded = expanded(&idle.views);
    assert_eq!(
        labels(&idle_expanded),
        ["微信通知", "暂无待处理消息", "打开微信"]
    );
    click(&host, &idle_expanded, "open_main");
    expect_activity(&host, "opened_main");

    let check_alert = |batch_cmd: &HostCommand,
                       expected_id: &str,
                       channel: &str,
                       title: &str,
                       body: &str,
                       expected_secs: u64|
     -> AlertSnapshot {
        let HostCommand::Alert(a) = batch_cmd else {
            panic!("预期提醒 {expected_id}，实际收到 {batch_cmd:?}");
        };
        assert_eq!((&*a.id.id, &*a.channel), (expected_id, channel));
        let expected_ttl = DEFAULT_ALERT_TTL.max(Duration::from_secs(expected_secs * 2));
        assert_eq!(
            (a.duration, a.ttl, a.clickable),
            (Some(Duration::from_secs(expected_secs)), expected_ttl, true)
        );
        let c = compact(&a.views, None);
        let e = expanded(&a.views);
        assert_eq!(labels(&c), [title]);
        assert_eq!(labels(&e), [title, body]);
        let Paint::Image(img, ImageFit::Cover) = &c.primitives[0].paint else {
            panic!("缺少微信图标");
        };
        if expected_id == "xiaolin" {
            assert_eq!(img.bgra.as_ref(), [0, 0, 255, 255]);
        } else {
            assert_eq!(img.source_hash, wx_icon.source_hash);
        }
        (**a).clone()
    };

    // 首轮：服务号与公众号默认关闭不提示，免打扰且无 @我 的群聊默认过滤。
    let initial = step(&host, "initial");
    assert_eq!(initial.len(), 3);
    let a_friend = check_alert(
        &initial[0],
        "xiaolin",
        "message",
        "小林",
        "明天一起去骑车吗？",
        15,
    );
    let a_closeable = check_alert(
        &initial[1],
        "ayuan",
        "message",
        "阿远",
        "点右上角直接关掉",
        15,
    );
    let a_group = check_alert(
        &initial[2],
        "ride@chatroom",
        "group",
        "[有人@我] 阿远 · 周末骑行群",
        "[2条] 明早八点集合",
        15,
    );
    // 系统消息即使带着旧的 @我 标记，也不能刷新或撤掉上一条真实提醒。
    assert!(step(&host, "group_joins").is_empty());

    // 点横幅右上角 × 关闭按钮：直接撤回该条横幅，不唤醒微信，也不进入积压列表。
    press(
        &host,
        Owner::Alert(a_closeable.id.clone()),
        &expanded(&a_closeable.views),
        "close:ayuan",
    );
    assert_eq!(next(&host), HostCommand::Dismiss(a_closeable.id.clone()));

    let finish = |host: &PluginHost, a: &AlertSnapshot, reason| {
        assert!(host.route(StageEvent::AlertEnded(a.id.clone(), a.revision, reason)));
    };

    // 自然超时与被抢占的消息仍正常进入积压列表（仅 2 条，刚点 × 关闭的 ayuan 不在列表中）。
    finish(&host, &a_friend, Timeout);
    assert!(expect_activity(&host, "inbox").active);
    finish(&host, &a_group, Preempted);
    let snap = expect_activity(&host, "inbox");

    let folded = compact(&snap.views, None);
    let [icon_prim, dot_prim] = folded.primitives.as_slice() else {
        panic!("紧凑态应仅展示微信图标与红点");
    };
    assert!(matches!(&icon_prim.paint, Paint::Image(i, _) if i.source_hash == wx_icon.source_hash));
    assert!(
        matches!(dot_prim.paint, Paint::Progress(p) if p.color == Some(Color::SEMANTIC_DESTRUCTIVE))
    );
    assert_eq!(
        &labels(&expanded(&snap.views))[..3],
        ["微信通知", "2 条待处理 · 1 条提到我", "全部忽略"]
    );

    // 开启服务号通知与公众号后，新通知正常提醒；公众号伪造 mention 标记不显示 [@我]。
    apply_settings(
        &mut host,
        WeChatPrefs {
            service: true,
            official: true,
            ..Default::default()
        },
    );
    let enabled_batch = step(&host, "service_and_official");
    assert_eq!(enabled_batch.len(), 2);
    let a_service = check_alert(
        &enabled_batch[0],
        "notify_msg",
        "service",
        "顺丰速运",
        "您的快件已签收",
        15,
    );
    let a_official = check_alert(
        &enabled_batch[1],
        "gh_weekly",
        "official",
        "技术周刊",
        "第 42 期已发布",
        15,
    );
    finish(&host, &a_service, Expired);
    assert_eq!(
        labels(&expanded(&expect_activity(&host, "inbox").views))[1],
        "3 条待处理 · 1 条提到我"
    );

    // 积压会话再次来消息重新弹窗；在途横幅以稳定 ID 原位更新且无前置 Dismiss。
    let rev = step(&host, "update_in_flight");
    let xiaolin_alert = rev
        .iter()
        .find_map(|c| match c {
            HostCommand::Alert(a) if &*a.id.id == "xiaolin" => Some((**a).clone()),
            _ => None,
        })
        .expect("同一未读会话收到第 2 条消息时必须再次弹出横幅提醒");
    assert_eq!(
        labels(&expanded(&xiaolin_alert.views)),
        ["小林", "[2条] 记得带头盔"]
    );
    assert!(
        !rev.iter()
            .any(|c| matches!(c, HostCommand::Dismiss(id) if &*id.id == "gh_weekly"))
    );
    assert!(
        rev.iter()
            .any(|c| matches!(c, HostCommand::Alert(a) if a.id == a_official.id))
    );

    finish(&host, &xiaolin_alert, Timeout);
    expect_activity(&host, "inbox");

    // 关闭服务号与公众号开关时，在途 gh_weekly 横幅立即撤回，积压中的 notify_msg 同步移除。
    apply_settings(&mut host, WeChatPrefs::default());
    let (mut saw_dismiss, mut updated_inbox) = (false, None);
    for _ in 0..2 {
        match next(&host) {
            HostCommand::Dismiss(id) if &*id.id == "gh_weekly" => saw_dismiss = true,
            HostCommand::Upsert(s) if s.id == inbox_id => updated_inbox = Some(expanded(&s.views)),
            other => panic!("意外指令: {other:?}"),
        }
    }
    assert!(saw_dismiss);
    let updated_inbox = updated_inbox.unwrap();
    let rev_text = labels(&updated_inbox);
    assert_eq!(rev_text[1], "2 条待处理 · 1 条提到我");
    assert_eq!(&rev_text[3..6], ["小林", "[2条] 记得带头盔", "10:43"]);

    // 点击积压消息直接唤醒微信；首次失败保留重试，第二次成功后移出积压。
    click(&host, &updated_inbox, "open:ride@chatroom");
    expect_activity(&host, "wake-failed");
    click(&host, &updated_inbox, "open:ride@chatroom");
    expect_activity(&host, "opened:ride@chatroom");
    assert_eq!(
        labels(&expanded(&expect_activity(&host, "inbox").views))[1],
        "1 条待处理"
    );

    // 关闭常规群消息但保留「群聊 @我」+ 3 秒时长 + 前台静默；随后再关「群聊 @我」立即清理积压。
    apply_settings(
        &mut host,
        WeChatPrefs {
            group: false,
            mention: true,
            alert_duration: 3,
            hide_content: true,
            suppress_foreground: true,
            ..Default::default()
        },
    );
    let group_filtered = step(&host, "group_and_fg_filter");
    assert_eq!(group_filtered.len(), 1);
    let a_mention = check_alert(
        &group_filtered[0],
        "at_me@chatroom",
        "group",
        "[有人@我] 小王 · 项目讨论组",
        "有新消息",
        3,
    );
    finish(&host, &a_mention, Timeout);
    // 隐私模式只遮住提醒正文，手动展开时仍能看到原文。
    let inbox = expanded(&expect_activity(&host, "inbox").views);
    assert_eq!(labels(&inbox)[1], "2 条待处理 · 1 条提到我");
    assert!(labels(&inbox).contains(&"请确认排期"));

    apply_settings(
        &mut host,
        WeChatPrefs {
            group: false,
            mention: false,
            ..Default::default()
        },
    );
    assert_eq!(
        labels(&expanded(&expect_activity(&host, "inbox").views))[1],
        "1 条待处理"
    );

    // 读掉最后一条消息后回到 active = false 的空闲快照（而非销毁 Activity），确保常驻模式下仍保留微信图标。
    let cleared = step(&host, "read_xiaolin");
    let [HostCommand::Upsert(cleared_inbox)] = cleared.as_slice() else {
        panic!("清空消息后应更新为空闲 Activity 而非结束: {cleared:?}");
    };
    assert_eq!(cleared_inbox.id, inbox_id);
    assert!(!cleared_inbox.active);

    // 双开同名会话不能覆盖；横幅和积压的激活都要带上原实例，兜底也不能变成无参打开。
    let dual = step(&host, "dual");
    let [
        HostCommand::Alert(first),
        HostCommand::Alert(second),
        HostCommand::Alert(fallback),
    ] = dual.as_slice()
    else {
        panic!("应收到两个实例的同名会话和闪烁提醒")
    };
    finish(&host, first, Activated(1));
    expect_activity(&host, "opened:session:123:小林");
    finish(&host, second, Timeout);
    let list = expanded(&expect_activity(&host, "inbox").views);
    click(&host, &list, "open:session:456:小林");
    expect_activity(&host, "opened:session:456:小林");
    assert!(!expect_activity(&host, "inbox").active);
    finish(&host, fallback, Activated(2));
    expect_activity(&host, "opened:flash:456:2");

    // 任务栏闪烁兜底只显示“有新消息”；读到真实会话后同一兜底项被真实消息替换。
    let flash = step(&host, "flash");
    assert_eq!(flash.len(), 1);
    let a_flash = check_alert(&flash[0], "flash:123:1", "message", "微信", "有新消息", 15);
    let replaced = step(&host, "flash_content");
    assert!(
        replaced
            .iter()
            .any(|c| matches!(c, HostCommand::Dismiss(id) if &*id.id == "flash:123:1"))
    );
    let a_real = replaced
        .iter()
        .find_map(|c| match c {
            HostCommand::Alert(a) if &*a.id.id == "real_chat" => Some((**a).clone()),
            _ => None,
        })
        .expect("真实消息应替换任务栏闪烁兜底提醒");
    assert_eq!(labels(&expanded(&a_real.views)), ["小林", "刚才那条"]);
    assert!(!labels(&compact(&a_flash.views, None)).is_empty());
    finish(&host, &a_real, Timeout);
    expect_activity(&host, "inbox");
    apply_settings(&mut host, WeChatPrefs::default());
    let discussion = step(&host, "join_discussion");
    assert!(
        matches!(&discussion[..], [HostCommand::Alert(a), HostCommand::Alert(b)]
        if &*a.id.id == "trip@chatroom" && &*b.id.id == "session:123:骑行社")
    );
    assert_eq!(host.unload("wechat"), UnloadResult::Exited);
}

#[test]
fn wechat_plugin_loads_previews_and_unloads_with_real_native_dll() {
    let files = Fixture::shadow();
    let dir = files.dir.join("plugins");
    let dll_dir = cdylib::build(&["wechat"], false);
    files.install_modules(&dll_dir, &["wechat"]);
    fs::create_dir_all(dir.join("wechat.store")).unwrap();
    fs::write(dir.join("wechat.store/icon.png"), ICON).unwrap();
    // 宿主异步启动，首个 inbox 在 UIA 初始化前发出。等顶层脚本返回后再开始预览计时。
    let script = format!("{SCRIPT}\nisland.activity {{ id = 'ready' }}");
    fs::write(dir.join("wechat.lua"), script).unwrap();

    let mut host = files.start();
    for id in ["inbox", "ready"] {
        assert!(
            matches!(next(&host), HostCommand::Upsert(s) if s.id == ActivityId::new("wechat", id))
        );
    }
    for (ch, expected) in [
        ("inbox", "微信通知"),
        ("message", "小林"),
        ("group", "周末骑行群"),
        ("service", "顺丰速运"),
        ("official", "技术周刊"),
    ] {
        preview::check(&host, "wechat", ch, expected);
    }
    apply_settings(
        &mut host,
        WeChatPrefs {
            service: true,
            alert_duration: 8,
            ignore_muted: false,
            suppress_foreground: true,
            ..Default::default()
        },
    );

    let start = std::time::Instant::now();
    assert_eq!(host.unload("wechat"), UnloadResult::Exited);
    assert!(start.elapsed() < Duration::from_millis(500));
}
