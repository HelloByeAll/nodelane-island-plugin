# 快捷打开（quick-shortcuts）

把常用网址、文件和快捷方式收进灵动岛。收起胶囊只显示一枚纸飞机图标，展开后按分组翻页展示图标网格，点击即可用系统默认程序打开。

## 功能

- **网址**：抓取页面声明的 `rel="icon"` / `apple-touch-icon` 图标，失败后依次读取站点根目录 `/favicon.ico`、上级域名的 `/favicon.ico`；开启「在线图标服务兜底」时再尝试 DuckDuckGo 与 Google 的 favicon 接口。
- **文件、文件夹、快捷方式与程序**：通过随包模块 `island.shortcuts`（`libs/island-shortcuts`）异步提取 Windows Shell 图标。编辑条目选择「文件夹」类型时，路径选择器切换为系统文件夹对话框。
- **自定义图标**：每个条目可改用本地图片、图片网址或 Emoji；自定义来源失败时自动回退到自动图标。
- **分组**：在偏好页管理分组与顺序；展开面板按分组翻页，每页 2 行（列数可在偏好页选择 4–6），最多显示 8 页。
- **缓存**：自动图标与网址图标缓存在 `%LOCALAPPDATA%\Island\state\quick-shortcuts\icons\`，并在「外观与图标」页提供「清除并重取」。

## 目录

```text
plugins/quick-shortcuts/
├── init.lua          入口、Header、Activity 与设置事件接线
├── model.lua         设置归一化、图标获取与磁盘缓存、分页计算、打开动作
├── view.lua          收起胶囊与展开图标网格
├── prefs.lua         偏好页（快捷方式 / 分组 / 外观与图标）
├── winfs.lua         宽字符路径读写与本机缓存目录
├── assets/icon.png   插件图标（纸飞机与稳定底座）
├── store/            商店展开截图与托管清单
└── build.json        发行配置，随包模块 shortcuts
```

## 装配调试

在仓库根目录构建并装配开发目录（宿主使用 Debug 或带 `dev-tools` 的构建）：

```powershell
cargo build --locked -p island-shortcuts --target x86_64-pc-windows-msvc
$entry = '.\target\dev\quick-shortcuts'
New-Item -ItemType Directory -Force "$entry\island", "$entry\quick-shortcuts.store" | Out-Null
Copy-Item .\plugins\quick-shortcuts\*.lua $entry
Copy-Item .\plugins\quick-shortcuts\assets\icon.png "$entry\quick-shortcuts.store\icon.png"
Copy-Item .\target\x86_64-pc-windows-msvc\debug\island_shortcuts.dll "$entry\island\shortcuts.dll"
& $island --dev-plugins .\target\dev
```

## 验证

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
Push-Location qa\host
cargo test --locked --test lib_shortcuts --test plugin_quick_shortcuts
Pop-Location
```
