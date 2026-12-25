---@meta island.feishu

---@class IslandFeishuWorker : userdata

---@class IslandFeishu
---@field watch fun(): IslandFeishuWorker?, string? # 监听本机飞书通知小窗。island.feishu.popup 事件为 NUL 分隔的文本段，空串表示无可用文字，nil 表示 UIA 初始化失败。
---@field cancel fun(worker: IslandFeishuWorker) # 停止监听并回收线程；可重复调用。
local feishu = {}

return feishu
