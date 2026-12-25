# 剪贴板：找回刚才复制的文字

**首版建议做本次运行内的纯文本历史。** 记得内容就搜几个字，只记得类型就切到「链接」或「已固定」。点摘要核对全文，点「复制」才替换当前剪贴板，最后由用户在目标窗口按 `Ctrl+V`。复制新内容时，岛不展开、不响铃、不显示原文。

`sdk/examples/clipboard-demo.lua` 是适配 Island 0.4.12 的可运行交互原型。下图用宿主预览渲染器绘制，数据均为示例。**原型不监听、不读写系统剪贴板**，点复制会显示「已模拟」。下文把接入 Windows 后的行为单独列出。

![剪贴板六个状态：最近四条记录、全文与固定、单行搜索、命中行与复制反馈、暂停管理、保留固定项的清空确认](../clipboard.png)

## 试用原型

按[运行第一个插件](../guide/index.md)准备 Debug 或 `dev-tools` 宿主，退出托盘中正在运行的实例。在插件仓库根目录执行：

```powershell
$dir = '.\target\clipboard-demo'
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item .\sdk\examples\clipboard-demo.lua $dir
& $island --dev-plugins $dir
```

1. 从 Dock「更多」展开「剪贴板演示」，点「查看记录」。滚轮翻到第二页，再回到首页。也可在宿主「快捷键」中绑定此活动的「展开或收起」。
2. 点第一条摘要 →「固定」→ 返回。切到「已固定」能看到三条；切到「链接」能看到两条，其中一条已固定。切换分组不改变复制顺序。
3. 点放大镜，再点输入区，输入 `设计` 按 `Enter`，得到图中的两条记录。点第二条右侧「复制」，核对反馈只出现在这一行。再搜 `重试`，摘要改为命中的末行，点进去仍能看到全文。
4. 点 `…` →「暂停记录」→「清空未固定」。先取消，再确认，核对只剩三条固定记录。可在详情页单独删除固定项。「恢复示例」重置六条数据；暂停按钮仅演示状态切换。
5. 收起后再展开，先看到遮罩。偏好页预览始终使用初始示例，不跟随刚才的搜索、删除或暂停。

## 哪些需求值得放进岛里

以下是产品文档和公开反馈提供的定性线索，不代表 Island 用户的使用比例。

| 场景与证据 | 首版决定 |
| --- | --- |
| [Windows 剪贴板历史](https://www.microsoft.com/zh-cn/windows/tips/clipboard-history)已有 25 条、固定、单删和清空；[PowerToys #30547](https://github.com/microsoft/PowerToys/issues/30547) 希望按文字和类型筛选 | 搜索和分组放首屏。保留熟悉的「清空不删固定」，明确这里清的是插件记录 |
| [PowerToys #41931](https://github.com/microsoft/PowerToys/issues/41931) 描述了连续搬运片段时反复打开窗口的问题；[CopyQ](https://copyq.readthedocs.io/en/latest/basic-usage.html) 区分放回剪贴板和粘贴到前台窗口 | 操作后原位反馈，不主动关闭或重排。宿主仍决定何时收起。避免切换前台或注入按键误粘到聊天框 |
| [PowerToys 高级粘贴](https://learn.microsoft.com/zh-cn/windows/powertoys/advanced-paste) 提供去格式粘贴；[Raycast](https://manual.raycast.com/clipboard-history) 可按类型筛选并选择粘贴格式 | 只取纯文本。网页文字、链接、邮箱、代码都能复用；链接仅供筛选，不访问网址或加载网页图标 |
| [Bitwarden #2621](https://github.com/bitwarden/clients/issues/2621) 记录过当前剪贴板已清空、历史仍留有密码的问题；Raycast 支持排除应用 | 用户主动开始、随时暂停、尊重来源的禁止记录标志。默认遮住正文；警示未标记的密码仍可能被收录 |
| [PowerToys #47866](https://github.com/microsoft/PowerToys/issues/47866) 希望跨重启找回片段、快速定位固定项 | 先给固定项独立入口。跨重启保存只在明确选择、按用户加密、可设期限和彻底删除的方案验证后考虑 |

图片和文件历史需要缩略图、容量管理和对应的原格式写回，不能把路径当成文件复制。留到第二阶段验证。编辑后复制、连续粘贴和多选合并也先观察实际需求；云同步、AI 改写不进入首版。

## 页面与宿主契约

目标 `@id clipboard`，`@api 1`，`@min_host 0.4.12`。单个 `island.activity`，`id` 和 `channel` 均为 `history`，渠道 `resident = "on_demand"`，`active = false`。由宿主提供快捷键，默认不占用 `Win+V`。用户可改为常驻或拖出 Dock。**渠道隐藏只改变可见性**，停止记录用插件的「暂停记录」或停用插件。

| 页面 | 布局与动作 |
| --- | --- |
| 收起 / 侧边 / 精简 | 横排 `compact.leading` 用 `fit`，仅图标和总数；`compact.vertical` 在 22 DIP 宽内上下排，`minimal` 只留图标。暂停时改用琥珀色暂停符号。无正文、来源、搜索词或带内容的读屏名 |
| 首次 / 遮罩 · M | 正式版首次显示「仅记录接下来复制的文字，退出后清除」和「开始记录」。之后展开先显示数量和「查看记录」，防止悬停意外露出内容。暂停时仍可查看。原型直接提供六条示例 |
| 列表 · XL 480 × 260 | `header_height = 40`；左侧总数，中间 `ui.segmented` 最近 / 已固定 / 链接，右侧搜索和管理。`bottom` 高 `220 − 40 − 16 = 164` DIP，放 4 条 35 DIP 行和 3 个 8 DIP 间距。`ui.list` 最多两行且每行只支持一个动作，因此用 `ui.pager` 包 `vstack`，每行两个并列按钮，最多 8 页、32 条 |
| 搜索 · M 380 × 144 | 直接用 `bottom = ui.text_editor`，单行、最多 80 个 UTF-16 单元。搜全部记录，按字面匹配，英文字母忽略大小写。`on_submit` 或按钮确认；`on_commit` 只更新草稿，失焦不搜索，`on_cancel` 让 Esc 放弃。结果回到 XL，显示命中行及条数，× 清除回最近；零命中仍可改词 |
| 全文 · XL | `bottom = ui.scroll_text` 保留换行，取代分页器。顶行返回、时间、固定 / 取消固定、删除、复制。翻页用滚轮或宿主键盘导航的 `PageUp` / `PageDown`；详情里同样的操作滚正文。`on_change` 记页，返回用 `initial_page`，删除末页后限制到有效页 |
| 管理 · L 380 × 204 | 暂停 / 恢复、清空未固定及数量。正式版以「记录与隐私设置」替代「恢复示例」，按钮回调调用 `island.open_settings()`。无未固定项时禁用清空。单删和批量删除均切 M 确认，取消回原页；批量操作跨筛选，不影响当前 Windows 剪贴板或 `Win+V` |

**布局限制直接决定搜索交互。** 正式版 Activity 的编辑框和滚动正文都必须独占 `expanded.bottom`，都不能与分页器并存。临时岛内嵌单行输入和输入时上下键选项属于试验能力。原型切页后由用户点击输入区取得焦点，不依赖刷新触发 `autofocus`。按钮用 `accessible_name` 描述动作和序号，支持宿主的 Tab、Enter 和空格；固定、暂停及失败都配合图标或文字。

**刷新与关闭。** 事件更新状态，`view` 只构建快照。记录 ID 与动作组成 Key，不用正文或行号作身份。页内复制不改变选中项；切换对象、固定变取消固定、删除变确认时换 Key。`presentation` 离开 `expanded` 就清空搜索词、选中项和确认状态，回到遮罩。`island.preview` 在 300 ms 内用独立样本构建，不调用系统接口。过渡、焦点、收起和动效均交给宿主。

依据：宿主 `island` 仓库 `docs/plugin-api/` 下的 `header.md`、`publication.md`、`commands.md`、`views/{index,navigation,content,controls}.md`、`preferences/index.md`、`runtime.md`、`native.md`。本仓库见[选择 API](../guide/api.md)。

## 临时岛方案：快速取用

建议保留 Activity 做历史管理，新增一个「快速取用」自定义命令和同名按钮。两者共用同一份记录，**快速取用只选一条复制**，不用先打开管理页。下图是试验构建的交互草图，尚未接入上面的原型。

```text
╭──────────────────────────────────────────────╮
│  ⌕  设计│                           2 条     │
│                                              │
│  ▸ 周四下午三点，设计评审改到松林会议室。  14:32 │
│    设计稿请在周三下班前发到项目群。       11:40 │
│                                              │
│  ↑ ↓ 选择          Enter 复制       Esc 关闭  │
╰──────────────────────────────────────────────╯
```

**正式契约现在就能优化的部分**

- 快捷键在指针所在屏居中偏上打开，`anchor = { align_y = 0.24, pivot_y = 0 }`，结果变少时只收短下沿；从岛上点按钮则 `anchor = act`，贴着原胶囊展开。显式操作的同步回调里直接发 `initial = "expanded"`，不先闪一帧胶囊。快捷命令描述注明「直接显示历史内容」；悬停仍走遮罩，后台复制事件不弹窗。
- 用 `expanded.root` 横纵栈，首选宽 520 DIP、高 `fit`，按 `on_layout` 报告的可用空间显示 3–6 条。上方切「最近 / 已固定 / 链接」，整行带复制图标，底部用前后组按钮换一批。这里是普通按钮行，不能假设支持滚轮连续滚动。鼠标移出保留，点行成功后 `dismiss()`；失败原位提示，允许重试。搜索、全文与删除仍在 Activity。
- 再按快捷键主动关闭；外按、Esc、切换前台或被抢占由宿主关闭。只能同时存在一个临时岛，不能再叠浮层。`on_end` 与主动关闭、替换、卸载共用清理逻辑，避免迟到的回调覆盖下一次选择。关闭不会自动将管理页重新展开。

**试验构建可验证的键盘路径**

1. 顶栏换成唯一的 `ui.text_editor`，`multiline = false`、`autofocus = true`。空词列最近记录，`on_change` 即时过滤并标出命中行。始终用同一编辑框 Key 和同一句柄 `update`，保留光标、选区和输入法状态。
2. 结果区用普通按钮栈。`on_previous` / `on_next` 移动高亮，超出可见范围时替换这一组。按记录 ID 保持选择，新增不抢选，筛选词改变才默认选中第一条。输入法组词时按键归输入法。
3. `on_submit` 核对最终草稿和选中 ID，列表已变化时先刷新候选，空结果不关闭。点击或 Enter 复制成功即关闭、归还焦点，用户在目标应用按 `Ctrl+V`。Tab、Esc 或失焦会关闭，不能依赖 Tab 在各行间导航。

**值得宿主优先补齐的契约**

| 优先级 | 现有限制 | 建议验收条件 |
| --- | --- | --- |
| P0 | 临时岛编辑框与方向键仍属试验，普通临时岛没有键盘导航 | 稳定单行输入、候选切换和焦点归还；中文选字不会误复制，关闭后不会执行积压确认 |
| P1 | `ui.list` 最多两行，`ui.pager` 最多八页且不能和编辑框共存 | 提供可嵌套的候选列表，固定搜索栏，滚轮、键盘、指针共用选中 ID，选中项自动滚入视口。32 条是原型的分页选择，不是宿主存储上限 |
| P2 | `ui.scroll_text` 独占正文或根，不能直接做右侧独立滚动预览 | 宽屏左右分栏，列表和正文按指针位置分别滚动；窄屏保留详情切页 |

单纯放大 XL 无法解决上述组合限制。系统剪贴板读取属于随包模块能力，和临时岛布局分开处理。契约依据另见宿主 `island` 仓库 `docs/design/plugin-presentation.md`「从活动进入临时岛」及 `docs/design/visual-and-motion.md` §3.2。

## 正式接入 Windows 时的行为

当前[剪贴板模块](../modules/tools.md#islandclipboard)只有 `write(text)`。以下是待实现的读取、记录与错误处理契约，原型不依赖 DLL。

1. **开始与暂停。** 默认未监听。「开始记录」后才订阅新变化，不回读当前值或导入 [Windows 历史](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.datatransfer.clipboard.gethistoryitemsasync)。暂停立即注销、丢弃在途读取，保留已有记录；恢复从新变化开始，不补采。订阅失败显示「无法开始记录 · 重试」，不能误报正在记录。重载、停用或退出清除本次记录，固定项也不例外。
2. **来源和隐私。** 设置页提供「忽略的应用」进程名列表，默认排除常用密码管理器（如 `KeePass.exe`、`KeePassXC.exe`、`1Password.exe`、`Bitwarden.exe`）。按剪贴板所有者核对，不能识别来源时跳过。读取正文前按 [Windows 格式约定](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats#cloud-clipboard-and-clipboard-history-formats)检查 `ExcludeClipboardContentFromMonitorProcessing`、`CanIncludeInClipboardHistory = 0`。`CanUploadToCloudClipboard = 0` 仅禁止同步，但普通写回会丢失此标志，首版也跳过；标志损坏同样跳过。应用排除无法区分浏览器内的扩展，不能保证识别所有口令和验证码。正文和查询只在内存中处理，不进设置、日志、诊断或网络。
3. **收录。** 取 `CF_UNICODETEXT`，跳过空白、无效编码、纯图片、文件对象和超出 32 KiB UTF-8 的记录，不截断。只统一换行用于去重，保留缩进和首尾空格。相同全文复用 ID，外部再次复制更新时间并置前，保留固定状态。最多 32 条，满时淘汰最旧的未固定项；全部固定时提示「已满，取消一条固定后可继续记录」。仅完整的单行 HTTP(S) 地址归入「链接」。
4. **浏览中收到新内容。** 保持当前页和手下的目标不变，提示「有更新」，点提示或重新进入时刷新。已被淘汰的 ID 不可复制或删除，提示「记录已更新」。确认清空时只删除进入确认页时列出的未固定 ID，新到和后来固定的项不删。
5. **复制。** 仅点击「复制」时写入整条纯文本，成功才显示「已复制 · Ctrl+V」，不自动粘贴。`busy` 显示「剪贴板正忙，点此重试」，`invalid` 显示「内容无效」，`unavailable` 显示「写入失败，请重新复制」。失败保留插件记录；Windows 已清空后写入失败时无法保证恢复原值。写回可能进入系统历史或云同步，取决于 Windows 设置。

### 原生边界与验收

建议在 `libs/island-clipboard` 复用现有 Unicode 写入逻辑，保留现有调用者的 `write(text)` 返回约定。新增显式订阅及可识别本次写回的接口，只有主动订阅才启动监听。用 [AddClipboardFormatListener](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-addclipboardformatlistener) 接收 `WM_CLIPBOARDUPDATE`，根据剪贴板序列号合并重复通知、排除本插件写回；不能用「忽略下一条」误吞其他应用的复制。忙时仅对同一序列做有限重试，快速连续变化可能只读到最后一项。

原生线程只用 ABI 2 `IslandApi::post` 投递变化信号；模块保留有界结果，由插件线程按订阅代次取回，队列拥塞后可在展开时补取。卸载时注销监听、停止并回收线程，清掉待取数据。新增接口须同步 `sdk/lua/island/clipboard.d.lua`、模块文档及联测，插件按[运行目录](../modules/index.md)装配，开发期 `release: false`。

原型联测：在 `qa/host` 运行 `cargo test --locked --test plugin_clipboard_demo`，覆盖加载、跨页数据、末行搜索、模拟复制、固定后清理、收起遮罩、独立预览和卸载。正式版还需用隔离数据验证禁止记录标志、来源排除、超长文本、忙后恢复、暂停时迟到事件、自写回环、清空期间新复制和卸载回收。

[可运行示例](index.md) · [插件开发指南](../index.md)
