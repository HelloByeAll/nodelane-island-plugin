# 自动避让

要求宿主 0.4.13 及以上。插件本身不显示胶囊。顶部和右侧的停靠区与脱离胶囊会避开 Windows 提供的整组标题栏按钮（最小化、最大化／还原、关闭等）。没有系统按钮组的自绘窗口会补查右上角关闭键。

设置中的「应用避让」有两个默认开启的开关，关闭后仍保留通用标题栏避让：

- **浏览器（Chrome / Edge / 360）**：优先向下避开顶部标签页的关闭键和新建按钮。360 极速浏览器 X 等未提供独立按钮边界时，避开标签栏的可点击区域，保留可拖动的空白。
- **WPS Office**：避开文字、表格和演示的完整标签页、标签栏操作按钮和整个功能区。优先在原行向右移动；右侧没有足够空间时，再向下寻找安全位置。

还可关闭脱离胶囊参与，调整间距（默认 6 DIP）和归位延迟（默认 1 秒）。同屏胶囊之间预留 16 DIP，跨屏独立计算。停用后恢复手动位置。

`init.lua` 将设置传给观察器，管理各胶囊的参与状态和归位计时；`policy.lua` 根据原位命中的适配器决定搜索方向。[island.obstacles](../../docs/modules/obstacles.md) 的 `source.rs` 和 `watch.rs` 负责窗口与缓存，`uia.rs` 共用控件遍历和订阅。应用匹配在 `adapters.rs`，浏览器与 WPS 的规则分别放在 `adapters/browser.rs` 和 `adapters/wps.rs`。

在插件仓库根目录装配调试目录：

```powershell
cargo build --locked -p island-obstacles
if ($LASTEXITCODE) { throw '编译失败' }
$entry = '.\target\dev\dock-avoidance'
New-Item -ItemType Directory -Force "$entry\island", "$entry\dock-avoidance.store" | Out-Null
Copy-Item .\plugins\dock-avoidance\*.lua $entry
Copy-Item .\plugins\dock-avoidance\assets\icon.png "$entry\dock-avoidance.store"
Copy-Item .\target\debug\island_obstacles.dll "$entry\island\obstacles.dll"
..\island\target\debug\island.exe --dev-plugins .\target\dev
```

在 `qa/host` 执行 `cargo test --locked --test plugin_dock_avoidance`。实机验证时同时启用一个常驻活动，在不同缩放的屏幕间移动窗口，检查切换前台、增删标签、悬停冻结、归位与卸载。
