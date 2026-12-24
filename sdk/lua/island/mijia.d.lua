---@meta island.mijia

local mi = {}

---@class MijiaWorker

---启动本代专用工作线程。完成时投递无载荷事件 island.mijia.ready。
---@return MijiaWorker? worker
---@return string? err
function mi.start() end

---每次只受理一个请求，先 take 再提交下一项。homes 的参数只从插件凭据槽读取。
---@param worker MijiaWorker
---@param op "login"|"poll"|"homes"|"devices"|"read"|"write"
---@param arg? string # homes: 首次传会话，刷新时省略；devices: 家庭 ID；read: 最多 8 个设备 ID 的 JSON 数组；write: 设备 ID
---@param key? "power"|"leftPower"|"rightPower"|"brightness"|"colorTemperature"|"targetTemperature"|"targetHumidity"|"speed"|"leftTemperature"|"rightTemperature"|"upperTemperature"|"lowerTemperature"|"footTemperature"|"backTemperature"
---@param value? string # 写入目标，JSON 布尔值或数字
---@return integer? started
---@return string? err
function mi.request(worker, op, arg, key, value) end

---未完成无返回值。login 返回图片，poll 返回只可用于保存的会话字节，其余返回 JSON。
---devices 的 glyph 为本地分类图标名，read 的 artwork 为常用设备封面候选地址；可能含签名，不落盘或记录。
---@param worker MijiaWorker
---@return string? body
---@return string? err
function mi.take(worker) end

---取消在途请求，清除未领取回执并回收线程；可重复调用。
---@param worker MijiaWorker
function mi.close(worker) end

return mi
