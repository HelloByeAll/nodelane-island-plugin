---@meta island.devices

---@alias IslandDeviceKind "headphones"|"speaker"|"microphone"|"phone"|"camera"|"bluetooth"|"mouse"|"keyboard"|"gamepad"|"wireless"

---@class IslandDevicePartBattery
---@field battery integer # 0–100
---@field charging? boolean

---@class IslandDeviceParts
---@field left? IslandDevicePartBattery
---@field right? IslandDevicePartBattery
---@field case? IslandDevicePartBattery

---@class IslandDevice
---@field id string
---@field name string
---@field kind IslandDeviceKind
---@field connected boolean
---@field bluetooth boolean
---@field battery? integer # 0–100；合并自蓝牙 PnP / GATT BAS / AirPods 广播 / 华为耳机 SPP、Xbox 适配器或受支持的 2.4G 接收器。
---@field charging? boolean # 已知充电状态时为布尔值，未知时省略。
---@field approximate? boolean # 电量由分段档位或电压曲线换算时为 true。
---@field parts? IslandDeviceParts # 分体耳机（如 AirPods、HUAWEI FreeClip 2）的左耳、右耳与充电盒独立电量。

---@class IslandDeviceEvent: IslandDevice
---@field action "connected"|"disconnected"

---@class IslandDevices
---@field list fun(refresh_battery?: boolean): IslandDevice[]?, string? # true 时开启后台采集并刷新（首次可能为空）；收到 island.devices.battery 后用 list() 读取缓存。
---@field watch fun(event?: string): IslandSubscription?, string? # Posts event (default "island.devices") when events are queued.
---@field poll fun(): IslandDeviceEvent[]
local devices = {}

return devices
