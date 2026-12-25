# 飞书桌面弹窗

`island/feishu.dll` 用 Windows UI Automation 读取当前桌面上 `Feishu.exe` 的通知小窗。适用于飞书使用自有弹窗、消息不进入 Windows 通知中心的情况。无需配置飞书应用或机器人。

```lua
local feishu = require "island.feishu"
island.on("island.feishu.popup", function(payload)
  if not payload then
    island.log.warn("飞书弹窗监听初始化失败")
    return
  end
  local texts = {}
  for text in payload:gmatch("[^%z]+") do texts[#texts + 1] = text end
  -- 按通知类型发布提醒；不要把 texts 写入日志。
end)
local worker = assert(feishu.watch())
island.on("unload", function() feishu.cancel(worker) end)
```

- `watch()` 返回监听句柄，线程创建失败返回 `nil, err`。先注册事件，再启动监听。`cancel(worker)` 等待线程退出，可重复调用。
- 工作线程从可见、无标题的 Chromium 弹窗按样式、逻辑尺寸与进程名筛选。UIA 文本按控件顺序以 NUL 分隔，每次最多 8 段，每段最多 512 个字符。常见前两段为标题和正文。单段无法区分标题和正文；空串表示重试后仍无可读文字。收到 `nil` 表示 COM 或 UIA 初始化失败，取消后可重新启动。
- 同一小窗连续显示相同内容只投递一次。小窗消失不代表已读，不会发出移除事件。只能看到客户端实际弹出的通知，无法补取历史、免打扰或短于采样间隔的消息。
- 飞书消息插件还通过 `island.notifications.watch` 接收 `com.electron.Feishu` 的 Windows 通知，点击时用 [island.apps](apps.md) 唤醒飞书。

[随包模块](index.md)
