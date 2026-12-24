//! 从仓库中的签名包初装，覆盖与开发源码加载不同的影子目录和 DLL 路径。
#[path = "common/appdata.rs"]
mod appdata;
#[path = "common/temp.rs"]
mod temp;

use island_core::{
    activity::ChannelPolicy,
    prefs::{PluginHealth, PreviewRequest},
    stage::{Input, StageEvent},
};
use island_script::{PluginRouter, RuntimePaths, Supervisor, discover, managed, package};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::WaitForSingleObject,
};

#[test]
fn sdk_examples_have_distinct_publishable_headers() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = temp::TempDir::in_temp("Island SDK headers")?;
    let plugins = tmp.dir.join("plugins");
    fs::create_dir(&plugins)?;
    // 只复制入口，让宿主同时校验所有示例的 Header、Settings、Channel 和 ID 冲突，无需编译 DLL。
    for entry in fs::read_dir("../../sdk/examples")? {
        let path = entry?.path();
        let dest = plugins.join(path.file_name().unwrap());
        if path.is_dir() && path.join("init.lua").is_file() {
            fs::create_dir(&dest)?;
            fs::copy(path.join("init.lua"), dest.join("init.lua"))?;
        } else if path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
        {
            fs::copy(path, dest)?;
        }
    }
    let found = discover(&tmp.dir)?;
    assert!(found.rejected.is_empty(), "{:?}", found.rejected);
    assert!(!found.plugins.is_empty());
    for spec in found.plugins {
        // 开发模式也接受部分不可发布的 ID 和版本，示例须能直接作为发布起点。
        package::validate_id(&spec.id)?;
        package::version(&spec.version)?;
    }
    Ok(())
}

// 比较相对路径，既检查嵌套素材，也能发现误装进运行包的商店资料和测试文件。
fn files(root: &Path) -> io::Result<BTreeSet<PathBuf>> {
    let mut result = BTreeSet::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = PathBuf::from(entry.file_name());
        if entry.file_type()?.is_dir() {
            result.extend(
                files(&entry.path())?
                    .into_iter()
                    .map(|file| name.join(file)),
            );
        } else {
            result.insert(name);
        }
    }
    Ok(result)
}

#[test]
fn signed_packages_start_in_an_empty_installation() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = temp::TempDir::in_temp("Island packages")?;
    if !appdata::isolated(&tmp.dir)? {
        return Ok(());
    }
    let paths = RuntimePaths {
        config_dir: tmp.dir.join("config"),
        development: None,
        state_dir: tmp.dir.join("state"),
        shadow_root: tmp.dir.join("shadow"),
    };
    let root = paths.packages_dir();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = repo.join("plugins");
    // 用宿主解析全部入口，未发行的插件也须满足目录名、ID 和版本约定。
    let found = discover(&repo)?;
    assert!(found.rejected.is_empty(), "{:?}", found.rejected);
    assert_eq!(found.plugins.len(), fs::read_dir(&source)?.count());
    // 仅发行插件需要签名包，依赖与装配脚本共用各自的构建清单。
    let mut missing = BTreeMap::new();
    for spec in found.plugins {
        package::validate_id(&spec.id)?;
        package::version(&spec.version)?;
        let path = source.join(&spec.id);
        assert!(spec.source.ends_with(Path::new(&spec.id).join("init.lua")));
        let build: serde_json::Value = serde_json::from_slice(&fs::read(path.join("build.json"))?)?;
        let modules: Vec<String> = serde_json::from_value(build["modules"].clone())?;
        let mut binaries: Vec<PathBuf> = modules
            .iter()
            .map(|name| format!("island/{name}.dll").into())
            .collect();
        if let Some(files) = build.get("artifacts") {
            binaries.extend(serde_json::from_value::<Vec<PathBuf>>(files.clone())?);
        }
        if build["release"].as_bool().expect("release 必须是布尔值") {
            missing.insert(spec.id, binaries);
        }
    }
    let ids: BTreeSet<_> = missing.keys().cloned().collect();
    assert!(!ids.is_empty());
    // 正式插件可以默认接收通知。按签名身份显式关闭，预览联测不读本机消息。
    let mut config = String::from("[notification_sources]\n");
    for file in fs::read_dir(repo.join("packages"))? {
        let file = file?;
        let bytes = package::read_file(&file.path())?;
        let verified = package::verify_package(&bytes)?;
        let r = &verified.release;
        let fingerprint = package::sha256(verified.key.as_bytes());
        config.push_str(&format!("\"{}@Island-key-{fingerprint}\" = []\n", r.id));
        let binaries = missing
            .remove(&r.id)
            .unwrap_or_else(|| panic!("重复或未配置发行的包：{}", r.id));
        assert_eq!(
            file.file_name().to_str().unwrap(),
            format!("{}-{}.island", r.id, r.version)
        );
        assert_eq!(package::incompatibility(r.api, r.min_host.as_deref()), None);
        // 用本地原图核对线上取回并签入包的字节，防止误用其他插件或旧版本的截图。
        let dir = source.join(&r.id);
        let assets = dir.join("assets");
        assert_eq!(
            r.store.icon.as_ref().unwrap().sha256,
            package::sha256(&fs::read(assets.join("icon.png"))?)
        );
        let [shot] = r.store.screenshots.as_slice() else {
            panic!("{} 缺少展开截图或数量不符", r.id);
        };
        // 旧包绑定官网版本路径；新包绑定开发者平台的不可变原图摘要。
        let legacy = format!(
            "https://island.nodelane.net/store/{}/{}/expanded.png",
            r.id, r.version
        );
        let hosted = format!(
            "https://island-dev.nodelane.net/screenshots/{}.png",
            shot.sha256
        );
        assert!(shot.url == legacy || shot.url == hosted, "{}", shot.url);
        assert_eq!(
            shot.sha256,
            package::sha256(&fs::read(dir.join("store/expanded.png"))?)
        );
        let release = managed::Release {
            id: r.id.clone(),
            version: r.version.clone(),
            sha256: r.sha256.clone(),
            key: verified.key.clone(),
            manifest: verified.token.clone(),
            source: "local".into(),
        };
        assert!(managed::install(
            &root,
            release,
            managed::Mode::Initial,
            |dest| {
                fs::create_dir(dest)?;
                package::extract(&bytes, &verified, dest).map_err(io::Error::other)?;
                let mut expected = BTreeSet::new();
                for entry in fs::read_dir(&dir)? {
                    let path = entry?.path();
                    if path.extension().is_some_and(|ext| ext == "lua") {
                        let name = path.file_name().unwrap();
                        assert_eq!(fs::read(dest.join(name))?, fs::read(&path)?, "{path:?}");
                        expected.insert(PathBuf::from(name));
                    }
                }
                let runtime = PathBuf::from(format!("{}.store", r.id));
                assert_eq!(
                    Path::new(r.icon.as_ref().unwrap()),
                    runtime.join("icon.png")
                );
                for asset in files(&assets)? {
                    let name = runtime.join(&asset);
                    assert_eq!(
                        fs::read(dest.join(&name))?,
                        fs::read(assets.join(asset))?,
                        "{name:?}"
                    );
                    expected.insert(name);
                }
                for path in binaries {
                    assert!(expected.insert(path));
                }
                assert_eq!(files(dest)?, expected, "安装内容不符：{}", r.id);
                Ok(())
            }
        )?);
    }
    assert!(missing.is_empty(), "缺少签名包：{missing:?}");
    fs::create_dir_all(&paths.config_dir)?;
    fs::write(paths.config_dir.join("config.toml"), config)?;
    let routes = PluginRouter::default();
    let (tx, rx) = mpsc::channel();
    let positions = move |input| match input {
        Input::PositionProvider(_) | Input::TemporaryPositions { .. } => tx.send(input).is_ok(),
        _ => true,
    };
    // SAFETY: 临时目录只包含本仓库受信任的发行包，未配置开发目录。
    let host = unsafe { Supervisor::start(paths, routes.clone(), positions) }?;
    let changes = routes.subscribe_diagnostics()?;
    let end = Instant::now() + Duration::from_secs(15);
    // 纯定位插件只有宿主补齐的隐含渠道，用真实的定位回执检查签名包是否就绪。
    let next_position = || rx.recv_timeout(end.saturating_duration_since(Instant::now()));
    let Input::PositionProvider(Some((provider, generation))) = next_position()? else {
        panic!("未注册定位提供者")
    };
    assert!(routes.route(StageEvent::PositionContext {
        plugin: provider.clone(),
        generation,
        revision: 1,
        context: [].into(),
    }));
    assert!(matches!(next_position()?,
        Input::TemporaryPositions { generation: g, revision: 1, points }
        if g == generation && points.is_empty()
    ));
    let next_scan = || loop {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
        assert!(left > 0, "插件未在时限内完成加载或卸载");
        let handle = HANDLE(changes.wake_handle().as_raw_handle());
        // SAFETY: 订阅持有事件，只有扫描结束时才可以判断是否缺失插件。
        assert_eq!(unsafe { WaitForSingleObject(handle, left) }, WAIT_OBJECT_0);
        let view = changes.try_take(None).unwrap();
        if !view.scanning {
            assert!(
                view.rejected.is_empty() && view.config_error.is_none(),
                "{view:?}"
            );
            break view;
        }
    };
    // 扫描结束时 VM 可能仍在执行顶层代码。通过预览回执确认每一代都能处理事件。
    let plugins = loop {
        let view = next_scan();
        let mut ready = true;
        for id in &ids {
            let plugin = view.plugin(id).unwrap();
            assert_eq!(plugin.health, PluginHealth::Running, "{id}");
            ready &= id == provider.as_ref() || plugin.capabilities.preview;
            // 离线或缺少硬件计数器时也应有常驻单元，不能只验证预览。
            if matches!(id.as_str(), "network" | "resources") {
                ready &= !plugin.activities.is_empty();
                for a in &plugin.activities {
                    assert_eq!(
                        plugin.spec.policy.channels[&a.channel],
                        ChannelPolicy::DEFAULT_ACTIVITY
                    );
                }
            }
        }
        if ready {
            break view.plugins;
        }
    };
    for plugin in &plugins {
        let spec = &plugin.spec;
        assert!(
            spec.decode_icon(32.)?.is_some(),
            "无法解码图标：{}",
            spec.id
        );
        if spec.id == provider.as_ref() && !plugin.capabilities.preview {
            assert_eq!(plugin.generation, Some(generation));
            assert_eq!(spec.policy.channels.len(), ChannelPolicy::IMPLICIT.len());
            for (name, policy) in ChannelPolicy::IMPLICIT {
                assert_eq!(spec.policy.channels[name], policy);
            }
            continue;
        }
        for (name, policy) in &spec.policy.channels {
            let channel = name.to_string();
            let request = match policy {
                ChannelPolicy::Activity { .. } => PreviewRequest::Activity { channel },
                ChannelPolicy::Alert { level, .. } => PreviewRequest::Alert {
                    channel,
                    level: *level,
                },
            };
            routes
                .request_preview(&spec.id, request)?
                .wait()
                .unwrap_or_else(|e| panic!("{}/{name}: {e:?}", spec.id));
        }
    }
    for plugin in routes.diagnostics().plugins {
        assert!(plugin.notification_sources.values().all(|enabled| !enabled));
    }
    for id in &ids {
        assert!(managed::uninstall(&root, id)?);
    }
    host.refresh_preferences();
    // 卸载后须等本轮扫描和退役清理结束，防止旧快照误报。
    while !next_scan().plugins.is_empty() {}
    for plugin in plugins {
        assert!(routes.generation(&plugin.spec.id).is_none());
        assert!(!plugin.spec.source.try_exists()?);
    }
    host.shutdown()?;
    Ok(())
}
