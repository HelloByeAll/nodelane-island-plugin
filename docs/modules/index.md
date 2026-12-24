# 随包模块

模块按需打包，只带用到的 x64 DLL 和依赖，不带 `lua51.dll`。宿主内置 `island.http`，用法见[表单测试连接](http.md)。

| 需要的能力 | 模块 |
| --- | --- |
| [解析 JSON 和转义文本](http.md#json) | `island.json` |
| [B 站响应与消息入口](http.md#b-站响应与消息入口) | `island.bilibili` |
| [NodeSeek 登录、签到与站内消息](nodeseek.md) | `island.nodeseek` |
| [本机 AI 订阅、Token 统计与分页记忆](http.md#本机-ai-订阅) | `island.quota` |
| [IMAP 收信、已读同步与验证码](mail.md) | `island.mail` |
| [米家扫码、家庭目录和设备控制（开发版）](mijia.md) | `island.mijia`、`island.json` |
| [文本、复制与进程](tools.md) | `island.utf8`、`island.clipboard`、`island.process` |
| [文本选区](selection.md) | `island.selection` |
| [输入法与大小写](ime.md) | `island.ime` |
| [窗口、标签页与工具栏边界](obstacles.md) | `island.obstacles` |
| [应用图标、焦点与唤醒](apps.md) | `island.apps` |
| [本机快捷方式与 Shell 图标](shortcuts.md) | `island.shortcuts` |
| [微信 4.x 会话未读与直达](wechat.md) | `island.wechat` |
| [播放、音量与歌词](media.md) | `island.media` |
| [Windows 单次定位](system.md#单次定位) | `island.location` |
| [电源、设备与系统采样](system.md) | `island.power`、`island.devices`、`island.resources`、`island.network` |

## 装配调试目录

模块 `island.<名称>` 的 Cargo 包名是 `island-<名称>`，将编译出的 `island_<名称>.dll` 放为 `island/<名称>.dll`。

先[准备开发宿主](../guide/index.md)。切换开发目录前从托盘退出当前实例。以下命令在插件仓库根目录装配[正在播放](../examples/plugins.md#正在播放)的 Lua 模块、资源和 DLL：

```powershell
cargo build --release --locked -p island-media -p island-json -p island-apps
if ($LASTEXITCODE) { throw '编译失败' }
$entry = '.\target\dev\media'
New-Item -ItemType Directory -Force "$entry\island", "$entry\media.store" | Out-Null
Copy-Item .\plugins\media\*.lua $entry
Copy-Item .\plugins\media\assets\* "$entry\media.store" -Recurse
Copy-Item .\target\release\island_media.dll "$entry\island\media.dll"
Copy-Item .\target\release\island_json.dll "$entry\island\json.dll"
Copy-Item .\target\release\island_apps.dll "$entry\island\apps.dll"
& $island --dev-plugins .\target\dev
```

播放支持 Windows 媒体会话的音频，检查状态和控制动作。已安装同 ID 插件时，先改调试副本的 `@id`。

`package.cpath` 只查当前插件本代的影子目录。修改源码或重新编译后，再复制对应文件即可热重载。`target/` 是调试副本，持久改动写回源文件。

打包时把 `$entry` 作为 `pack` 的输入。各模块类型声明在 `sdk/lua/island/`。

[开发指南](../index.md) · [打包与发布](../guide/publish.md)
