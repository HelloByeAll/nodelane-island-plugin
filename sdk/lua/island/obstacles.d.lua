---@meta island.obstacles

local obstacles = {}

---@class IslandObstacleWatcher: userdata

---@class IslandObstacleOptions
---@field browser? boolean # Chrome 和 Edge 标签按钮，默认开启。
---@field wps? boolean # WPS 标签页和工具栏，默认开启。

---@class IslandObstacleRect
---@field adapter "windows"|"browser"|"wps" # 标题栏统一为 windows。
---@field left integer
---@field top integer
---@field right integer
---@field bottom integer

---每代一个观察器。变化通知为 island.obstacles.changed，在插件线程重新读取。
---@param options? IslandObstacleOptions
---@return IslandObstacleWatcher?
---@return string? err
function obstacles.start(options) end

---读取桌面物理像素矩形。空范围暂停观察，切屏复用后台线程。
---@param watcher IslandObstacleWatcher
---@param ... integer # 每屏按 left, top, right, bottom 传入。
---@return IslandObstacleRect[]?
---@return string? err
function obstacles.snapshot(watcher, ...) end

---@param watcher IslandObstacleWatcher
function obstacles.stop(watcher) end

return obstacles
