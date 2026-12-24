# 米家开发版

宿主 0.4.13 起。使用方式、支持的设备和模块契约见 [米家](../../docs/modules/mijia.md)。Rust 依赖固定到 [Mijia Desktop c59eb74](https://github.com/ALittlePandaMan/mijia-desktop/tree/c59eb74a5cb076f865882f7ecaab7f67b69218be)，关闭 `desktop` 特性。无需安装桌面客户端。

先按[开发指南](../../docs/guide/index.md)准备 Debug 宿主，从托盘退出当前实例。在插件仓库根目录装配：

```powershell
cargo build --release --locked --target x86_64-pc-windows-msvc -p island-mijia -p island-json
if ($LASTEXITCODE) { throw '原生模块构建失败' }
$entry = '.\target\dev\mijia'
New-Item -ItemType Directory -Force "$entry\island", "$entry\mijia.store" | Out-Null
Copy-Item .\plugins\mijia\*.lua $entry
Copy-Item .\plugins\mijia\assets\* "$entry\mijia.store" -Recurse -Force
foreach ($name in 'mijia','json') {
    Copy-Item ".\target\x86_64-pc-windows-msvc\release\island_$name.dll" "$entry\island\$name.dll"
}
& ..\island\target\debug\island.exe --dev-plugins .\target\dev
```

`assets/icons` 的 20 个 72 × 72 PNG 来自上游 `website/feedback/device-glyphs.json`，按 `device-category-icon.tsx` 的 24 × 24 视口、1.75 圆头描边转换。图标和 Rust 核心共用 [MIT 许可](assets/NOTICE.txt)。实际设备封面只在运行时按需读取。

扩展设备先在 `libs/island-mijia/src/devices.rs` 的 `fields` 中按设备类别、服务角色和字段类型绑定。每个字段必须唯一、可读；写操作还要核对权限、值域和设备联锁。路由器使用上游 `router::load`，水暖毯分区对照 `living-details.ts` 和具体版本的公开规格。`view.lua` 为偏好与桌面共用电源、调节项和读数定义。新增写入项时同步 `control`、模块声明和联测。

根目录 `cargo test --locked -p island-mijia` 验证能力绑定和回读。在 `qa/host` 运行 `cargo test --locked --test plugin_mijia`，使用模拟云端、真实 DLL 和宿主，不发出设备指令。

联网验证入口：在 `qa/host` 运行 `cargo test --locked --test plugin_mijia live_qr_and_cancel_poll -- --ignored`。上游读取或创建本机安装标识，宿主解码小米登录二维码后立即取消轮询。账号确认、家庭目录和设备控制需在开发宿主内扫码实测。
