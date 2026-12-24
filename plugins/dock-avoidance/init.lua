--[[
==IslandPlugin==
@id          dock-avoidance
@name        自动避让
@description 让顶部和右侧的胶囊避开窗口标题栏按钮、浏览器标签按钮和 WPS 标签页与工具栏
@version     0.1.4
@author      NodeLane
@api         1
@min_host    0.4.13
@icon        dock-avoidance.store/icon.png
@tags        系统 效率 窗口 浏览器 WPS
==/IslandPlugin==

==Settings==
detached = { type = "toggle", label = "同时避让脱离胶囊", default = true }
gap = { type = "slider", label = "安全间距", default = 6, min = 0, max = 24, step = 1, unit = "DIP" }
delay = { type = "slider", label = "归位延迟", default = 1000, min = 0, max = 3000, step = 100, unit = "ms" }
browser = { type = "toggle", group = "应用避让", label = "浏览器（Chrome / Edge / 360）", default = true, description = "优先向下避开标签按钮，360 自绘标签栏按可点击区域避让。" }
wps = { type = "toggle", group = "应用避让", label = "WPS Office", default = true, description = "优先向右避开标签页和工具栏，右侧空间不足时向下移动。" }
==/Settings==
]]

local detector = require("island.obstacles")
local policy = require("policy")
local positioning = island.positioning
local context, watcher, screens, submitted
local states = {}

local function supports(t)
    return (t.edge == "top" or t.edge == "right") and not t.pinned
        and (t.kind == "dock" or island.settings.detached)
end

local function cancel(state)
    if state.timer then state.timer:cancel(); state.timer = nil end
end

local function stop()
    if watcher then detector.stop(watcher); watcher = nil end
    for _, state in pairs(states) do cancel(state) end
    states = {}
end

local function update(expired)
    if not watcher then return end
    local windows = assert(detector.snapshot(watcher, unpack(screens)))
    local occupied, points = {}, {}
    for _, t in ipairs(context.targets) do
        local state = states[t.id]
        occupied[t.id] = {target = t, rect = state and state.last or t.home}
    end
    for _, t in ipairs(context.targets) do
        local state = states[t.id]
        if state and t.movable then
            local point, wait = policy.resolve(t, windows, occupied, island.settings.gap, state.last)
            if wait and expired ~= state and island.settings.delay > 0 then
                if not state.timer then
                    state.timer = island.after(island.settings.delay, function()
                        state.timer = nil
                        update(state)
                    end)
                end
            else
                cancel(state)
                if wait then point = nil end
            end
            state.last = point
            occupied[t.id].rect = point or t.home
            if point then points[#points + 1] = point end
        elseif state then
            cancel(state)
        end
    end
    -- 移窗和 UIA 事件可能连续返回相同解。只在版本或落点变化时唤醒宿主。
    if submitted and submitted.revision == context.revision and #submitted == #points then
        local same = true
        for i, p in ipairs(points) do
            local prev = submitted[i]
            if prev.id ~= p.id or prev.x ~= p.x or prev.y ~= p.y then same = false; break end
        end
        if same then return end
    end
    if positioning.place(context.revision, points) then
        submitted = points
        submitted.revision = context.revision
    end
end

island.on("unload", stop)
island.on("island.obstacles.changed", function() update() end)

local function pixel(n) return math.floor(n + 0.5) end
assert(positioning.on_context(function(next_context)
    context = next_context
    screens = {}
    local seen = {}
    for _, t in ipairs(context.targets) do
        if supports(t) and t.compact then
            local m, s = t.monitor, t.scale
            local x, y = pixel(m.x * s), pixel(m.y * s)
            local key = x .. ":" .. y
            if not seen[key] then
                seen[key] = true
                screens[#screens + 1], screens[#screens + 2] = x, y
                screens[#screens + 1], screens[#screens + 2] = x + pixel(m.width * s), y + pixel(m.height * s)
            end
        end
    end
    -- 屏幕变化只更新观察范围；空范围退订，保留工作线程，不同步等待扫描退出。
    if not watcher and #screens > 0 then
        watcher = assert(detector.start { browser = island.settings.browser, wps = island.settings.wps })
    end
    local live = {}
    for _, t in ipairs(context.targets) do
        if supports(t) then
            local state, home = states[t.id] or {}, t.home
            local old = state.target
            if old and (old.home.x ~= home.x or old.home.y ~= home.y or old.scale ~= t.scale
                or old.home.width ~= home.width or old.home.height ~= home.height
                or old.monitor.x ~= t.monitor.x or old.monitor.y ~= t.monitor.y) then
                cancel(state)
                state.last = nil
            end
            state.target = t
            live[t.id] = state
        end
    end
    for id, state in pairs(states) do if not live[id] then cancel(state) end end
    states = live
    if watcher then update() else positioning.restore(context.revision) end
end), "临时定位已由其他插件接管")
