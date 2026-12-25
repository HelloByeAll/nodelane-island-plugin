# 可运行示例

示例在 `sdk/examples/`。先[准备开发宿主](../guide/index.md)。切换开发目录前，从托盘退出当前实例，否则新命令只会激活它。以番茄钟为例，在插件仓库根目录执行：

```powershell
New-Item -ItemType Directory -Force .\target\examples | Out-Null
Copy-Item .\sdk\examples\pomodoro.lua .\target\examples\
& $island --dev-plugins .\target\examples
```

## 桌面交互

| 文件 | 可以验证什么 |
| --- | --- |
| `my-status.lua` | 修改「显示文字」，核对桌面和预览。两者复用同一个 View 构建函数 |
| `pomodoro.lua` | 暂停、继续、完成提醒和偏好预览 |
| `tasks.lua` | 点「模拟」推进下载、构建和导出。测试批量进度、取消、失败重试和迟到回执 |
| [`clipboard-demo.lua`](clipboard.md) | 剪贴板交互原型：用六条示例文本体验查找、全文阅读、模拟复制、固定、暂停和清理 |
| `power_ffi.lua` | 通过 LuaJIT FFI 调用 `GetSystemPowerStatus`，区分无电池、未知和有效读数 |

`tasks.lua` 按同源同批合并 Activity。下载按总完成量计算，已完成的项目仍计入分母；总量未知或单位混合时显示项数和阶段。进度达到 100% 仍等校验成功。取消不报成功，重试撤回旧提醒。

## FluxDown

`plugins/fluxdown/` 按本机分段位置绘制下载进度，支持按任务暂停、继续及完成或失败提醒。见[安装、配置和离线验证](fluxdown.md)。

## 随手记

宿主 0.4.7 起可在插件商店搜索「随手记」，也可[导入](../guide/publish.md#本地导入) `packages/notes-0.2.2.island`。用 Debug 或 `dev-tools` 宿主联调 `ui.text_editor` 时，复制入口和图标：

```powershell
$dir = '.\target\dev\notes'
New-Item -ItemType Directory -Force "$dir\notes.store" | Out-Null
Copy-Item .\plugins\notes\*.lua $dir
Copy-Item .\plugins\notes\assets\icon.png "$dir\notes.store"
& $island --dev-plugins .\target\dev
```

- **记录**：空列表单击或用键盘展开即可输入。点「＋」按默认类型连续新建，长按新建另一种。打开已有记录时点正文开始写，出现黄色边框和「编辑中」即表示正文已获得焦点。`Enter` 换行，`Ctrl+Enter` 保存并返回列表，`Tab`、`Esc` 或失焦也会保存。
- **翻页**：多条记录时，顶栏显示记录和待办数量或置顶内容。下方列表每页最多三行，滚轮或上下拖动翻页。记录较多时，在末页点「更早记录」或「较新记录」切换分组。从编辑或提醒页返回时恢复原页。
- **置顶**：点任一行的图钉即可换钉，再点取消。横排胶囊默认显示未完成待办数，没有待办时显示便签数；置顶后显示首行，过长时往返滚动，可在设置中隐藏。
- **提醒**：长按记录、点已有时间或编辑页的铃铛。只选时间提醒一次，已过的时刻顺延到明天。多选星期即每周重复，可快捷选择周一至五、周末或每天。点「保存」生效；空白草稿要写入正文才会计时。
- **到点**：横幅显示首行，可选「10 分钟后再提醒」。重复待办点「完成本次」保留置顶和后续提醒。可在「到点提醒」渠道调整打扰等级。宿主退出或电脑睡眠期间不弹出，重启或唤醒后每条记录最多补发一次。
- **修改与恢复**：点条目编辑或切换便签与待办。勾选后可原地撤勾，收起后从「已完成」恢复。清空正文不会删掉原记录。点垃圾桶删除后有 5 秒可撤销。

记录与提醒保存在本机 `%LOCALAPPDATA%\Island\state\notes.sqlite3`，使用 Windows 自带的 SQLite，首次运行自动升级 0.1.0 的数据库。已完成待办默认保留 30 天，可在设置中调整。渠道预览使用示例内容。

## 系统通知

宿主 0.4.7 起可[导入](../guide/publish.md#本地导入) `packages/notifications-0.1.5.island`。插件接收未被专属插件或指定来源订阅处理的 Windows 通知，首次加载不补发历史消息。开发时按以下命令装配[应用辅助模块](../modules/apps.md)、剪贴板模块和图标：

```powershell
cargo build --release --locked -p island-apps -p island-clipboard
if ($LASTEXITCODE) { throw '编译失败' }
$dir = '.\target\dev\notifications'
New-Item -ItemType Directory -Force "$dir\island", "$dir\notifications.store" | Out-Null
Copy-Item .\plugins\notifications\*.lua $dir
Copy-Item .\plugins\notifications\assets\icon.png "$dir\notifications.store"
Copy-Item .\target\release\island_apps.dll "$dir\island\apps.dll"
Copy-Item .\target\release\island_clipboard.dll "$dir\island\clipboard.dll"
& $island --dev-plugins .\target\dev
```

- **收件箱**：展开铃铛，每页两条，超过 16 条时点「更早」或「最新」切换，最多保留 32 条。点通知查看全文、复制或打开应用；「仅应用」模式下直接打开应用。点验证码按钮即可复制。
- **一键清理**：点列表右上角「清空」，或点齿轮进入「通知设置」后选「清空收件箱」。一次清理所有页的待处理通知，铃铛自动隐藏。只影响岛上收件箱，不删除 Windows 通知或标记原应用已读。
- **提醒方式**：在「通知设置」调整预览、验证码识别、前台静默和连续通知合并。关闭「保留待处理通知」会清空收件箱，前台静默和「仅收件箱」的通知将不在岛上显示。三个设置页都会提示，重新开启后原有规则继续生效。
- **规则优先级**：通知到达或更新时，只执行首条匹配的「内容规则」，支持关键词、正则表达式和跨午夜时段。未匹配时才使用「应用规则」。例如，应用设为「忽略」后，仍可用内容规则让紧急告警弹出横幅，超时后也能进入已开启的收件箱。

## 偏好页

把命令中的 `pomodoro.lua` 换成下列文件名。进入「NodeLane Island 插件与偏好 → 插件 → 已安装」选择示例。这四项只提供偏好页，使用本地模拟数据。

- **`account.lua` · AI 额度**：添加服务，模拟密钥填 `demo` 测试成功，其他值失败。把阈值调到 35% 以上再保存。试试取消草稿、删除后 5 秒内撤销。接入网络见[测试连接](../modules/http.md)，实际查询见 [AI 额度发行插件](quota.md)。
- **`bilibili.lua` · B 站动态**：首次授权自动过期，点「重新授权」即可。切换账号会取消旧请求、清空失效分组，最终只保存所选 ID。真实扫码和消息提醒见[发行插件](plugins.md#哔哩哔哩)。
- **`nodeseek.lua` · NodeSeek 规则**：点「测试规则」，交换顺序可将「包含」改判为「排除」。可批量启停筛选结果，清空搜索后再排序。网页登录、每日签到、消息提醒和新帖监控见 [NodeSeek 发行插件](nodeseek.md)。
- **`mijia.lua` · 米家设备**：开关台灯，观察亮度控件和趋势图；离线插座不可操作。「模拟统计」展示折线图和柱状图。

## 目录插件

`lua_c/` 和 `native_counter/` 需要先[编译原生示例](native.md)。不要直接监听整个 `sdk/examples/`。

[开发指南](../index.md) · [发行插件](plugins.md)
