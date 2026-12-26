-- 从插件仓库根目录执行。全部计数和外网查询在内存中模拟。
package.path = "plugins/network/?.lua;../island/sdk/lua/?.lua;" .. package.path
local cards = {
    { id = "a", name = "WLAN", online = true },
    { id = "b", name = "以太网", online = true },
    { id = "c", name = "VPN", online = false },
}
local function reading(id, at, sent, received, address, name)
    return { id = id, name = name or id, online = true, network = "home",
        ip = address or "192.0.2.8", at = at, sent = sent, received = received, link = 1000000000 }
end
local data, route, lookups, enum, timers = {}, reading("main", 1, 1, 2), 0, 0, {}
local pending, flush, sent, received = nil, false, 0, 0
local persisted, persist_ok, list_ok = {}, true, true
local saved_ledgers = {}
package.loaded.storage = {
    read = function(key) return saved_ledgers[key] end,
    write = function(key, body) saved_ledgers[key] = body; return true end,
}
package.loaded.choice = {
    load = function() return persisted end,
    save = function(choices)
        if persist_ok then persisted = choices end
        return persist_ok
    end,
}
package.loaded.adapters = {
    list = function() return cards, list_ok end,
    read = function() enum = enum + 1; return data end,
}
package.loaded["island.network"] = {
    sample = function() return route end,
    lookup = function(name)
        assert(not name or not pending)
        pending = name
        if name then lookups = lookups + 1 end
        return true
    end,
    traffic = function(tx, rx, save)
        sent, received = sent + tx, received + rx
        flush = save
        local hours = {}
        for i = 1, 24 do hours[i] = { sent = 0, received = 0 } end
        return { sent = sent, received = received, day_sent = sent, day_received = received,
            since = 1700000000, persistent = true, hours = hours }
    end,
}

local events, settings = {}, { style = "stacked", unit = "auto" }
local count, opened, activity, preview = 0, 0
local function on(name, cb)
    events[name] = cb
    return { cancel = function() events[name] = nil end }
end
local function node(kind)
    return function(...) return { kind = kind, ... } end
end
local ui = setmetatable({}, { __index = function(_, key) return node(key) end })
-- 岛上用原生控件，不能向栈传入 false 占位。
for _, kind in ipairs { "vstack", "hstack", "zstack", "pager" } do
    ui[kind] = function(stack)
        assert(#stack > 0)
        for i = 1, #stack do
            assert(type(stack[i]) == "table" and stack[i].kind, kind .. " invalid child " .. i)
        end
        return node(kind)(stack)
    end
end
function ui.canvas(_, _, draw, opts)
    draw(setmetatable({}, { __index = function() return function() return {} end end }))
    return { kind = "canvas", opts }
end
island = {
    settings = settings, ui = ui, on = on,
    open_settings = function() opened = opened + 1 end,
    preview = function(cb) preview = cb end,
    every = function(ms, fn)
        assert(ms == 1000)
        timers.sample = fn
        return { cancel = function() timers.sample = nil end }
    end,
    activity = function(spec)
        activity = spec
        function spec:set(patch)
            for k, v in pairs(patch) do self.state[k] = v end
            self.visible = self.view(self.state)
            count = count + 1
        end
        function spec:finish() self.finished = true end
        spec:set {}
        return spec
    end,
}
local function find(t, key)
    if type(t) ~= "table" then return end
    if t.kind == "button" and t[3].key == key then return t[2] end
    if t.kind == "text" and t[2].key == key then return t[1] end
    for _, child in pairs(t) do
        local x = find(child, key)
        if x then return x end
    end
end
local function visible(key)
    return assert(find(activity.visible.expanded, key), key)
end
local function setting(key, value)
    settings[key] = value
    events.settings(settings)
end
local function show(mode) events.presentation("speed", mode) end
local function rate(tx, rx)
    assert(activity.state.up == tx and activity.state.down == rx, "rate mismatch")
end

require "init"
assert(enum == 0 and not pending and not activity.visible.expanded.bottom)
local fake = preview { kind = "activity", channel = "speed" }.view
find(fake.expanded, "choose")()
assert(lookups == 0 and opened == 0 and enum == 0)
route = reading("main", 3, 1001, 8002)
timers.sample()
assert(count == 1 and sent == 1000 and received == 8000)
show("expanded")
rate(500, 4000)
assert(enum == 0 and pending and #activity.visible.expanded.bottom[1] == 4)
visible("choose")()
assert(opened == 0 and visible("pick-count") == "自动跟随主出口")
assert(activity.visible.expanded.header_height == 0)
assert(not find(activity.visible.expanded, "pick-next"))
local previous_query = pending
data = { a = reading("a", 10, 1e9, 2e9, nil, "WLAN") }
visible("pick:a")()
assert(#persisted == 1 and persisted[1].id == "a" and visible("pick-count") == "已选 1 张")
assert(activity.state.picker and opened == 0)
visible("pick-done")()
rate(0, 0)
assert(pending == previous_query and visible("card:1") == "WLAN")
assert(#activity.visible.expanded.bottom[1] == 5)
assert(find(activity.visible.expanded.center, "wan") == "查询中…")
assert(find(activity.visible.expanded.center, "outlet-label") == "系统出口")
events[pending]("203.0.113.17\n新加坡")
assert(find(activity.visible.expanded.center, "country") == "新加坡")
assert(find(activity.visible.expanded.center, "wan") == "203.0.113.17")
assert(not find(activity.visible.expanded.bottom, "wan") and not find(activity.visible.expanded.bottom, "refresh"))
find(activity.visible.expanded.center, "refresh")()
assert(pending and visible("wan") == "查询中…")
local v6 = "2001:0db8:0000:0000:1234:5678:9abc:def0"
events[pending](v6 .. "\n测试地区")
assert(visible("wan") == v6)
data.a = reading("a", 12, 1e9 + 1000, 2e9 + 4000, nil, "无线")
timers.sample()
rate(500, 2000)
assert(visible("card:1") == "无线" and visible("card:1Download") == "2.0 KB/s")
assert(sent == 2000 and received == 12000)
print("PASS auto, hidden sampling, preview, in-island selection, rename, per-card rate")

data.b = reading("b", 12, 1e10, 5e10)
visible("choose")()
visible("pick:b")()
assert(#persisted == 2 and visible("pick-count") == "已选 2 张")
visible("pick-done")()
assert(visible("selected") == "2 张网卡合计" and visible("card:2") == "b")
local center = activity.visible.expanded.center
assert(center.kind == "hstack" and find(center[1][1], "choose") and find(center[1][2], "wan") == v6)
assert(find(center[1][2], "refresh") and find(center[1][2], "country") == "测试地区")
visible("refresh")()
events[pending]("")
assert(visible("wan") == "查询失败")
visible("refresh")()
events[pending]("203.0.113.42\n新加坡")
assert(visible("wan") == "203.0.113.42")
print("PASS fixed header: selection on left, IP and region in middle, refresh, IPv6, retry")
visible("choose")()
visible("pick:c")()
visible("pick-done")()
rate(0, 0)
assert(#activity.state.detail.items == 3 and visible("selected") == "3 张网卡合计")
local demo = preview { kind = "activity", channel = "speed" }.view
assert(find(demo.expanded, "selected") == "3 张网卡合计")
assert(find(demo.expanded, "card:1") == "以太网")
local calls = lookups
find(demo.expanded.center, "refresh")()
assert(calls == lookups and not pending)
assert(not find(demo.expanded, "cards:2"))
assert(visible("card:1") == "无线")
assert(not find(activity.visible.expanded, "cards:2"))
assert(visible("card:3:ip") == "未找到")
data.a = reading("a", 14, 1e9 + 3000, 2e9 + 4400)
data.b = reading("b", 14, 1e10 + 10000, 5e10 + 6000)
timers.sample()
rate(6000, 3200)
assert(sent == 14000 and received == 18400)
assert(visible("overview:card:1Upload") == "3.0 KB")
assert(visible("overview:card:2Upload") == "10 KB")
assert(visible("cumulative:card:1Download") == "4.4 KB")
assert(visible("cumulative:card:2Download") == "6.0 KB")
assert(visible("rates:card:1Download") == "200 B/s")
assert(visible("rates:card:2Download") == "3.0 KB/s")
assert(visible("connection:card:1Upload") == "1.0 KB/s")
assert(visible("connection:card:2Upload") == "5.0 KB/s")
assert(visible("selected-total") == "23 KB" and visible("total") == "32 KB")
print("PASS per-interface day, cumulative, peak, mean, selected vs all-time history")
assert(visible("card:2Download") == "3.0 KB/s")
setting("unit", "MB/s")
assert(visible("card:2Download") == "0.00 MB/s")
setting("style", "inline")
assert(activity.visible.compact.trailing)
data.a, data.b = nil, reading("b", 15, 1e10 + 10500, 5e10 + 6300)
timers.sample()
rate(500, 300)
data.a, data.b = reading("a", 16, 9e9, 1e10), reading("b", 16, 50, 80)
timers.sample()
rate(0, 0)
data.a, data.b = reading("a", 17, 9e9 + 100, 1e10 + 200, "192.0.2.18"), reading("b", 17, 60, 100)
timers.sample()
rate(10, 20)
assert(sent == 14510 and received == 18720)
data.a, data.b = reading("a", 18, 9e9 + 200, 1e10 + 300, "192.0.2.18"), nil
data.a.network = "other"
timers.sample()
rate(0, 0)
print("PASS deduplication, independent resets, rejoin, IP change, network change, total")

cards = { cards[1] }
visible("choose")()
visible("pick-refresh")()
assert(#activity.state.picker.rows == 3 and activity.state.picker.rows[2].missing)
visible("pick-done")()
data, route = nil, false
timers.sample()
assert(not pending and not activity.state.row and visible("card:1:ip") == "读取失败")
data = { a = reading("a", 20, 100, 200) }
timers.sample()
rate(0, 0)
data.a = reading("a", 21, 300, 400)
timers.sample()
rate(200, 200)
assert(not pending and visible("wan") == "未连接网络")
assert(not find(activity.visible.expanded.center, "refresh"))
route = reading("main", 22, 2000000, 8000000)
visible("choose")()
visible("pick-auto")()
rate(0, 0)
assert(not activity.state.detail and #persisted == 0 and pending)
events[pending]("203.0.113.7\n测试")
assert(visible("wan") == "203.0.113.7")
visible("choose")()
visible("pick:a")()
visible("pick:a")()
assert(not activity.state.detail and #persisted == 0 and visible("pick-count") == "自动跟随主出口")
for i = 2, 11 do cards[i] = { id = tostring(i), name = "测试 " .. i, online = true } end
visible("pick-refresh")()
assert(visible("pick-total") == "共 11 张")
assert(not find(activity.visible.expanded, "pick-next") and not find(activity.visible.expanded, "pick-prev"))
for _, card in ipairs(cards) do assert(visible("pick:" .. card.id)) end
visible("pick:a")()
visible("pick:5")()
visible("pick:11")()
assert(visible("pick-count") == "已选 3 张" and #persisted == 3 and persisted[3].id == "11")

visible("pick:5")()
assert(#persisted == 2 and persisted[2].id == "11")
show("compact")
show("expanded")
assert(not activity.state.picker and visible("selected") == "2 张网卡合计")
visible("choose")()
assert(activity.state.picker.rows[2].id == "11")
for i = 2, 10 do visible("pick:" .. i)() end
assert(#persisted == 11)
visible("pick-done")()
assert(#activity.visible.expanded.bottom[1] == 5 and activity.visible.expanded.size.h < 640)
for i = 1, 11 do
    for _, prefix in ipairs { "", "overview:", "cumulative:", "rates:", "connection:" } do
        assert(visible(prefix .. "card:" .. i))
    end
end
visible("choose")()
persist_ok = false
visible("pick-auto")()
assert(visible("pick-hint"):find("未能保存") and #persisted == 11)
persist_ok = true
visible("pick-auto")()
assert(#persisted == 0 and not activity.state.picker)
cards, list_ok = {}, false
visible("choose")()
assert(#activity.state.picker.rows == 0)
visible("pick-done")()
assert(opened == 0)
print("PASS 11 choices all visible, 11 rows on all 5 pages, multi-check, deselect, persistence failure, collapse, no settings UI")
show("compact")
events.unload()
assert(flush and not timers.sample and not pending and activity.finished)
print("PASS preserved missing selections, API error, no default route, automatic restore, unload")
