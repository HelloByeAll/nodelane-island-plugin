# 窗口、标签页与工具栏边界

`island.obstacles` 随插件打包。模块提供桌面物理像素边界和适配器标识，由 Lua 决定哪些目标参与、选取落点和归位时间。

```lua
local detector = require("island.obstacles")
local watcher = assert(detector.start { browser = true, wps = true })
local function refresh()
    local controls = assert(detector.snapshot(watcher, 0, 0, 1920, 1080))
    -- 按名称读取 controls[i].adapter、left、top、right、bottom
end
island.on("island.obstacles.changed", refresh)
island.on("unload", function() detector.stop(watcher) end)
refresh()
```

每代只创建一个观察器。`start(options?)` 的 `browser` 和 `wps` 均为布尔值，省略时默认开启。关闭某项后保留通用标题栏避让，不再为该应用订阅标签和工具栏。`snapshot(watcher, ...)` 按每屏四个整数 `left, top, right, bottom` 传入完整观察范围；负原点有效。省略所有边界时清空观察范围，保留工作线程。无效输入或已停止时返回 `nil, err`。`stop` 可重复调用。

| `adapter` | 返回的区域 |
| --- | --- |
| `windows` | Windows 提供的整组标题栏按钮，或自绘窗口右上角的关闭键。浏览器和 WPS 的窗口按钮也归入此类。 |
| `browser` | Chrome、Edge、360 的顶部标签页关闭键和新建按钮；不提供标签控件时返回自绘标签栏的可点击区域。 |
| `wps` | WPS 文字、表格和演示的完整标签、标签栏操作按钮及整块功能区。标签之间的可用空白不计入。 |

`snapshot` 只读取最近的快照。首次读取或换屏时先返回空表，后台有结果后通过 `island.obstacles.changed` 通知重读。窗口事件、桌面枚举和窗口属性查询在独立线程执行，不占用插件消息泵。

窗口显示、还原、关闭、切换前台或桌面重排时，按实际叠放顺序核对可见窗口，不依赖事件送达时的前台句柄。已知窗口单独移动时只更新该窗口。窗口事件合并后再核对一次，覆盖窗口已显示但边界还没稳定的情况。全局透明度为零的分层窗口不参与检测；半透明、逐像素透明或色键镂空的分层窗口不按外框遮挡下层控件。

后台按窗口类和进程名选择适配器，使用 UI Automation 识别控件并监听变化。应用控件树首次未就绪时，在事件静默后补查一次。异步结果到达时发送变化通知；查询失败仍可使用系统按钮组。旧窗口、旧代次与被完全遮挡的控件不参与。静止时没有采样定时器。

360 极速浏览器 X 等自绘浏览器不提供标签树时，后台依据系统标题栏的位置向目标窗口发送限时命中查询，区分可点击区域与可拖动空白。此时监听主窗的名称变化事件，关闭后台标签也会更新。关闭浏览器避让后仍检测系统标题栏按钮。

结合宿主 `island.positioning` 使用时，每块屏的矩形要乘本屏 `scale` 后四舍五入。反向转换示例：`x = r.left / t.scale - t.monitor.x`。不要将不同 DPI 的桌面坐标直接相减。
