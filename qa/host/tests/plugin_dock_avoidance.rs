#[path = "common/cdylib.rs"]
mod cdylib;
#[allow(dead_code)]
#[path = "common/files.rs"]
mod files;
use island_core::{
    geometry::DockEdge,
    stage::{Input, PositionTarget, StageEvent},
    view::Rect,
};
use island_script::{PluginEvent, PluginRouter, RuntimePaths, Supervisor};
use std::{
    fs,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

const ID: &str = "dock-avoidance";

fn run(mock: bool) {
    // Safe Mode 过滤器由进程独占，两个用例不能同时启动宿主。
    static HOST: Mutex<()> = Mutex::new(());
    let _guard = HOST.lock().unwrap_or_else(|e| e.into_inner());
    let root = files::Files::with_plugins("Island positioning");
    let dir = root.dir.join("plugins").join(ID);
    fs::create_dir_all(dir.join("island")).unwrap();
    let source = std::path::Path::new("../../plugins").join(ID);
    fs::copy(source.join("policy.lua"), dir.join("policy.lua")).unwrap();
    let mut entry = fs::read_to_string(source.join("init.lua")).unwrap();
    if mock {
        let start = entry.find("]]").unwrap() + 2;
        entry.insert_str(
            start,
            r#"
        local clear, blocked, screens = false, false, 0
        island.on("block", function() blocked = true end)
        local tabs = {
            {adapter="wps",left=80,top=0,right=250,bottom=40},
            {adapter="wps",left=250,top=0,right=420,bottom=40}
        }
        island.on("ribbon", function()
            tabs[3] = {adapter="wps",left=0,top=40,right=1600,bottom=150}
        end)
        package.preload["island.obstacles"] = function()
            return {
                start=function(options)
                    assert(type(options.browser) == "boolean" and type(options.wps) == "boolean")
                    return options
                end,
                stop=function() end,
                snapshot=function(options, ...)
                    local count = select('#', ...)
                    assert(count == 0 or count == 4 or count == 8)
                    -- 观察屏幕增减时，原生模块先返回空快照。
                    local restart = screens ~= count and blocked
                    screens = count
                    if restart then return {} end
                    if options.browser and clear and not blocked then return {} end
                    clear = true
                    local regions = {
                        {adapter="windows",left=-1450,top=0,right=-1420,bottom=60}
                    }
                    if options.browser then
                        regions[#regions+1] = {adapter="browser",left=110,top=4,right=136,bottom=36}
                    end
                    if options.wps then
                        for _, tab in ipairs(tabs) do regions[#regions+1] = tab end
                    end
                    return regions
                end
            }
        end
        "#,
        );
    } else {
        let start = entry.find("]]").unwrap() + 2;
        entry.insert_str(
            start,
            r#"
        local module = require("island.obstacles")
        assert(not module.start { wps = 1 })
        local snapshot, previous = module.snapshot, nil
        module.snapshot = function(watcher, ...)
            local regions = assert(snapshot(watcher, ...))
            -- 首次观察、暂停和恢复都不能向新屏幕返回旧快照。
            local count = select('#', ...)
            if count == 0 or count ~= previous then assert(#regions == 0) end
            previous = count
            for _, r in ipairs(regions) do
                assert(r.adapter == "browser" or r.adapter == "wps" or r.adapter == "windows")
            end
            return regions
        end
        "#,
        );
        fs::copy(
            cdylib::build(&["obstacles"], false).join("island_obstacles.dll"),
            dir.join("island/obstacles.dll"),
        )
        .unwrap();
    }
    fs::write(dir.join("init.lua"), entry).unwrap();
    let paths = RuntimePaths {
        config_dir: root.dir.clone(),
        development: Some(root.dir.join("plugins")),
        state_dir: root.dir.join("state"),
        shadow_root: root.dir.join("shadow"),
    };
    let routes = PluginRouter::default();
    let (tx, rx) = mpsc::channel();
    // SAFETY: 只在隔离目录加载本仓库的 Lua 和本次构建的模块。
    let host =
        unsafe { Supervisor::start(paths, routes.clone(), move |i| tx.send(i).is_ok()) }.unwrap();
    let until = |f: &dyn Fn(&Input) -> bool| {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            let i = rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| {
                    panic!("{:?}", routes.diagnostics().plugin(ID).map(|s| &s.health))
                });
            if f(&i) {
                return i;
            }
        }
    };
    let Input::PositionProvider(Some((plugin, generation))) =
        until(&|i| matches!(i, Input::PositionProvider(Some(_))))
    else {
        panic!()
    };
    let dock = PositionTarget {
        id: 0,
        home: Rect::new(100., 8., 160., 34.),
        work_area: Rect::new(0., 0., 1600., 900.),
        monitor: Rect::new(0., 0., 1600., 960.),
        scale: 1.,
        edge: Some(DockEdge::Top),
        pinned: false,
        compact: true,
        hovered: false,
        dragging: false,
        movable: true,
    };
    let second = PositionTarget {
        id: 44,
        monitor: Rect::new(-1100., 0., 1100., 800.),
        scale: 1.5,
        ..dock
    };
    let send = |revision, context| {
        assert!(routes.route(StageEvent::PositionContext {
            plugin: plugin.clone(),
            generation,
            revision,
            context
        }))
    };
    send(1, [dock, second].into());
    let Input::TemporaryPositions { points, .. } =
        until(&|i| matches!(i, Input::TemporaryPositions { revision: 1, .. }))
    else {
        panic!()
    };
    if mock {
        assert_eq!(points.len(), 2);
        // 原位先命中前景浏览器，向下避让时还要越过后方 WPS 露出的标签。
        assert!(
            points
                .iter()
                .any(|(k, p)| *k == 0 && p.x == 100. && p.y == 46.)
        );
        assert!(points.iter().any(|(k, p)| *k == 44 && p.y == 46.));
        send(2, [dock, second].into());
        until(&|i| matches!(i,Input::TemporaryPositions{revision:2,points,..} if points.len()==2));
        until(
            &|i| matches!(i,Input::TemporaryPositions{revision:2,points,..} if points.is_empty()),
        );
        // 不改宿主版本，仅原生变化事件也能再次触发定位。
        for name in ["block", "island.obstacles.changed"] {
            assert!(routes.send(
                ID,
                PluginEvent::Custom {
                    name: name.into(),
                    payload: None
                }
            ));
        }
        until(&|i| matches!(i,Input::TemporaryPositions{revision:2,points,..} if points.len()==2));
        let expanded = PositionTarget {
            compact: false,
            movable: false,
            home: Rect::new(160., 8., 40., 34.),
            ..dock
        };
        send(3, [expanded, second].into());
        until(
            &|i| matches!(i,Input::TemporaryPositions{revision:3,points,..} if points.len()==1 && points[0].0==44),
        );
        send(4, [dock, second].into());
        let Input::TemporaryPositions { points, .. } =
            until(&|i| matches!(i, Input::TemporaryPositions { revision: 4, .. }))
        else {
            panic!()
        };
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].1.y, 46.);
    }
    send(
        5,
        [PositionTarget {
            pinned: true,
            movable: false,
            ..dock
        }]
        .into(),
    );
    until(&|i| matches!(i,Input::TemporaryPositions{revision:5,points,..} if points.is_empty()));
    send(6, [dock].into());
    until(&|i| matches!(i, Input::TemporaryPositions { revision: 6, .. }));
    if mock {
        // 第二条固定在同屏下方，第一条必须越过它，不能只判断窗口控件。
        send(
            7,
            [
                dock,
                PositionTarget {
                    id: 44,
                    home: Rect::new(100., 60., 160., 34.),
                    movable: false,
                    hovered: true,
                    ..dock
                },
            ]
            .into(),
        );
        until(
            &|i| matches!(i,Input::TemporaryPositions{revision:7,points,..} if points.len()==1 && points[0].0==0 && points[0].1.y==110.),
        );
        // 设置切换由宿主换代，只有新观察器能处理后续定位。WPS 先绕过两个完整标签。
        for (revision, browser, wps) in [(8, false, true), (9, false, false), (10, true, false)] {
            fs::write(
                root.dir.join("config.toml"),
                format!("[plugins.dock-avoidance.settings]\nbrowser = {browser}\nwps = {wps}\n"),
            )
            .unwrap();
            let Input::PositionProvider(Some((plugin, generation))) =
                until(&|i| matches!(i, Input::PositionProvider(Some(_))))
            else {
                panic!()
            };
            assert!(routes.route(StageEvent::PositionContext {
                plugin,
                generation,
                revision,
                context: if wps {
                    [dock].into()
                } else {
                    [dock, second].into()
                }
            }));
            if !wps {
                // 关掉两个适配器仍避开副屏标题栏；单独恢复浏览器后，主屏只避开浏览器按钮。
                let Input::TemporaryPositions { points, .. } = until(
                    &|i| matches!(i, Input::TemporaryPositions { revision: r, .. } if *r == revision),
                ) else {
                    panic!()
                };
                assert_eq!(points.len(), 1 + usize::from(browser));
                assert!(points.iter().any(|(k, p)| *k == 44 && p.y == 46.));
                if browser {
                    assert!(
                        points
                            .iter()
                            .any(|(k, p)| *k == 0 && p.x == 100. && p.y == 42.)
                    );
                }
                continue;
            }
            until(
                &|i| matches!(i,Input::TemporaryPositions{revision:8,points,..} if points.len()==1 && points[0].1.x==426. && points[0].1.y==8.),
            );
            // 功能区占满整行后不能落在标签间隙或工具栏内，落在工具栏下沿加间距处。
            for name in ["ribbon", "island.obstacles.changed"] {
                assert!(routes.send(
                    ID,
                    PluginEvent::Custom {
                        name: name.into(),
                        payload: None
                    }
                ));
            }
            until(
                &|i| matches!(i,Input::TemporaryPositions{revision:8,points,..} if points.len()==1 && points[0].1.x==100. && points[0].1.y==156.),
            );
        }
    }
    fs::remove_file(dir.join("init.lua")).unwrap();
    until(&|i| matches!(i, Input::PositionProvider(None)));
    host.shutdown().unwrap();
}

#[test]
fn two_monitors_share_one_observer_and_restore_after_quiet() {
    run(true)
}

#[test]
fn native_observer_stops_restarts_and_unloads() {
    run(false)
}
