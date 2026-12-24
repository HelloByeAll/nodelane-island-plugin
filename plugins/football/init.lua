--[[
==IslandPlugin==
@id          football
@name        足球比分
@description 五大联赛赛程、比分与技术统计，跨联赛关注球队，预约开球和改期提醒，可隐藏比分防剧透
@version     0.2.2
@author      NodeLane
@api         1
@min_host    0.4.13
@icon        football.store/icon.png
@tags        资讯 生活 足球 英超 西甲 德甲 意甲 法甲 赛程 比分 开球提醒 防剧透
==/IslandPlugin==

==Settings==
teams = { type = "tags", item_type = "string", unique = true, label = "关注球队", default = [] }

[league]
type = "select"
label = "默认联赛"
description = "未关注或预约时优先显示。自动预约「整个联赛」只适用于此联赛。"
default = "esp.1"
options = [{ value = "eng.1", label = "英超" }, { value = "esp.1", label = "西甲" }, { value = "ger.1", label = "德甲" }, { value = "ita.1", label = "意甲" }, { value = "fra.1", label = "法甲" }]

[auto]
type = "select"
label = "自动预约"
description = "可以在赛程中单独取消某一场。"
default = "off"
options = [{ value = "off", label = "关闭" }, { value = "teams", label = "关注球队" }, { value = "all", label = "整个联赛" }]

[lead]
type = "number"
label = "开球前提醒"
description = "输入 0–1440 分钟，0 表示开球时提醒。"
default = 15
min = 0
max = 1440
step = 1
unit = "分钟"

[evening]
type = "toggle"
label = "凌晨场改在前一天提醒"
description = "合并次日 00:00–05:59 开球的预约，凌晨不再提醒。"
default = false

[evening_time]
type = "text"
label = "前一天提醒时间"
default = "21:00"
pattern = "^([01][0-9]|2[0-3]):[0-5][0-9]$"

[alert_duration]
type = "slider"
label = "通知停留时间"
description = "适用于开球和赛程变更的横幅、强提醒。轻提示固定显示 1.5 秒。"
default = 8
min = 1
max = 30
step = 1
unit = "秒"

[hide]
type = "toggle"
label = "默认隐藏比分"
description = "每场比赛可单独隐藏或揭晓，完场后仍生效。"
default = false
==/Settings==

==Channels==
scores = { kind = "activity", label = "赛况", resident = "on_demand" }
kickoff = { kind = "alert", label = "开球提醒", level = "banner" }
change = { kind = "alert", label = "赛程变更", level = "banner" }
==/Channels==
]]
local http, source = require "island.http", require "espn"
local leagues, model, view, store = require "league", require "model", require "view", require "store"
local records = store.load()
local s = {
    games = {}, rows = {}, settings = island.settings, feeds = {},
    records = records or {}, unreadable = not records, saveFailed = not records,
}
local actions = {}
local act, timer
for _, league in ipairs(leagues) do
    s.feeds[league.code] = { requests = {}, nextFull = 0, retry = 0, failures = 0 }
end
local lastTick = os.time()
s.now, s.code = lastTick, s.settings.league
s.feed = s.feeds[s.code]

-- 只轮询正在查看、默认、关注和已预约的联赛；重启后从单场记录恢复跨联赛提醒。
local function watched(now)
    local codes = { [s.code] = true, [s.settings.league] = true }
    for _, league in ipairs(leagues) do
        for _, id in ipairs(s.settings.teams) do
            if league.teams[id] then codes[league.code] = true end
        end
    end
    for id, r in pairs(s.records) do
        if r.book and r.date >= now - 86400 then
            local code = id:match("^([^:]+):")
            if leagues[code] then codes[code] = true end
        end
    end
    return codes
end

local function publish(notify)
    local alerts = model.update(s, os.time(), notify)
    -- 「我的」汇总多路数据，一路失败时仍能浏览其他联赛并手动重试。
    s.feed = s.feeds[s.code]
    if s.filter == "mine" then
        for code in pairs(watched(s.now)) do
            local feed = s.feeds[code]
            if feed.failed or (not s.feed.failed and (feed.last or 0) < (s.feed.last or 0)) then
                s.feed = feed
            end
        end
    end
    if s.dirty and not s.unreadable then
        s.saveFailed = not store.save(s.records, s.now)
        s.dirty = s.saveFailed
    end
    act:set {}
    for _, a in ipairs(alerts) do
        island.alert {
            channel = a.channel, accent = view.accent, duration = s.settings.alert_duration,
            view = view.alert(leagues[a.game.code], a, s.now, actions),
            on_click = function()
                actions.pick(a.game)
                island.expand(act)
            end,
        }
    end
end

local function cancel()
    for _, feed in pairs(s.feeds) do
        for _, stop in pairs(feed.requests) do stop() end
        feed.requests, feed.retry, feed.nextFull = {}, 0, 0
    end
end

local function sync(code, periods, full)
    local feed, league = s.feeds[code], leagues[code]
    local requests = feed.requests
    if next(requests) then return end
    local batches, remaining, failed = {}, #periods, false
    local function done(period, reply)
        requests[period] = nil
        batches[period] = source.decode(league, reply, os.time())
        if not batches[period] then failed = true end
        remaining = remaining - 1
        if remaining > 0 then return end
        local now = os.time()
        if next(batches) then
            feed.last = now
            model.merge(s, code, batches)
        end
        feed.failed = failed
        if failed then
            feed.failures = math.min(feed.failures + 1, 5)
            local later = now + math.min(300, 15 * 2 ^ feed.failures)
            -- 邻月失败不能阻塞本月实况与提醒；整批失败才暂停所有自动请求。
            if full then feed.nextFull = later end
            feed.retry = next(batches) and 0 or later
        else
            feed.failures, feed.retry = 0, 0
            if full then feed.nextFull = now + 1800 end
        end
        publish(true)
    end
    for _, period in ipairs(periods) do
        local stop = http.request_async({
            url = source.url(league, period), accept_encoding = "", timeout_ms = 10000,
        }, function(reply) done(period, reply) end)
        requests[period] = stop
        if not stop then done(period, nil) end
    end
end

local function refresh(code)
    local now = os.time()
    -- 月初保留上月赛果。下月用本月之后的第一个月初定位，不能直接加 30 天。
    local d = tonumber(os.date("!%d", now))
    local months = { os.date("!%Y%m", now), os.date("!%Y%m", now + (33 - d) * 86400) }
    if d <= 7 then months[3] = os.date("!%Y%m", now - 7 * 86400) end
    sync(code, months, true)
end

function actions.refresh()
    if s.filter == "mine" then
        for code in pairs(watched(os.time())) do refresh(code) end
    else refresh(s.code) end
end

local function tick()
    local now = os.time()
    -- 睡眠或系统校时后先重新核对赛程，避免拿休眠前的预约直接补报。
    local resumed = now < lastTick or now - lastTick > 75
    if resumed then cancel() end
    lastTick = now
    local days = {}
    local redraw = os.date("%Y%m%d", s.now) ~= os.date("%Y%m%d", now)
    for _, m in ipairs(s.games) do
        local delta, age = m.at - now, now - m.synced
        local imminent = m.due and m.due <= now + 60 and (delta > 0 or (m.due == m.at and delta > -60))
        local playing = m.live or (m.phase == "pre" and delta <= 120 and delta > -10800)
        if (playing and age >= 25) or (imminent and age >= 60) then
            local date = os.date("!%Y%m%d", m.at)
            local dates = days[m.code] or {}
            if dates[#dates] ~= date then dates[#dates + 1] = date end
            days[m.code] = dates
        end
        if (imminent and m.due <= now) or (m.live and age >= 120 and math.floor(age / 60) ~= math.floor((s.now - m.synced) / 60))
            or (m.phase == "pre" and ((delta <= 900 and m.at - s.now > 900) or (delta <= 0 and not m.waiting))) then
            redraw = true
        end
        if m.ended and now >= m.ended + 600 then
            if s.pick == m.id then s.pick = nil end
            m.ended, redraw = nil, true
        end
    end
    if redraw then publish(not resumed) end
    for code in pairs(watched(now)) do
        local feed = s.feeds[code]
        if now >= feed.retry then
            if now >= feed.nextFull then refresh(code)
            elseif days[code] then sync(code, days[code], false) end
        end
    end
    -- 对齐半分钟边界，整分提醒不会继承网络请求耗时。
    timer = island.after((30 - now % 30) * 1000, tick)
end

function actions.pick(m)
    s.pick, s.group = m.id, nil
    if s.filter ~= "mine" or not m.mine then s.filter = m.code end
    publish()
end

function actions.filter(key, listHeight)
    -- 切换时保留原列表占位，避免加载、失败或较短赛程让卡片缩到鼠标之外。
    s.minListHeight = listHeight
    s.filter, s.group, s.pick = key, nil, nil
    publish()
    if s.now - (s.feed.last or 0) > 300 or s.feed.failed then actions.refresh() end
end

function actions.group(group)
    s.group, s.minListHeight = group, nil
    publish()
end

function actions.book(m, value)
    model.edit(s, m, "book", value)
    publish(true)
    if value and s.now - m.synced > 90 then refresh(m.code) end
end

function actions.hide(m, value)
    model.edit(s, m, "hide", value)
    publish()
end

function actions.conceal(games)
    for _, m in ipairs(games) do model.edit(s, m, "hide", true) end
    publish()
end

act = island.activity {
    id = "main", channel = "scores", accent = view.accent, priority = 45,
    view = function() return view.activity(s, actions) end,
}

island.on("settings", function(settings)
    if settings.league ~= s.settings.league or table.concat(settings.teams, ",") ~= table.concat(s.settings.teams, ",") then
        s.filter, s.pick, s.minListHeight = nil, nil, nil
    end
    s.settings, s.group = settings, nil
    publish(true)
    for code in pairs(watched(s.now)) do
        if s.feeds[code].nextFull <= s.now then refresh(code) end
    end
end)
island.on("presentation", function(id, mode)
    if id ~= "main" then return end
    local feed = s.feeds[s.code]
    if mode ~= "expanded" and (s.filter or s.group) then
        -- 查阅历史赛果后，下次打开仍定位到正在踢或即将开球的场次。
        if not s.current or not (s.current.live or s.current.bookable) then s.pick = nil end
        s.filter, s.group, s.minListHeight = nil, nil, nil
        publish()
    elseif mode == "expanded" and os.time() >= feed.retry and os.time() - (feed.last or 0) > 300 then
        actions.refresh()
    end
end)
island.on("unload", function()
    if timer then timer:cancel() end
    cancel()
end)

island.preferences {
    mount = function(ctx)
        local p = island.prefs
        return { view = function()
            local options, selected = {}, {}
            local known = {}
            for _, league in ipairs(leagues) do
                for id, team in pairs(league.teams) do
                    local name = team[2] == team[1] and team[1] or team[2] .. "（" .. team[1] .. "）"
                    options[#options + 1] = { value = id, label = league.name .. " · " .. name }
                    known[id] = true
                end
            end
            table.sort(options, function(a, b) return a.label < b.label end)
            for _, id in ipairs(ctx.settings.teams) do
                if known[id] then selected[#selected + 1] = id end
            end
            return p.page { tabs = { { id = "football", title = "赛程与提醒", children = {
                p.multiselect { id = "teams", label = "关注球队", options = options,
                    value = selected, on_change = function(value) ctx.config.set("teams", value) end },
                p.section { title = "提醒与比分", children = {
                    p.setting { key = "league" },
                    p.setting { key = "auto" },
                    p.setting { key = "lead" },
                    p.setting { key = "evening" },
                    p.time_picker { id = "evening_time", label = "前一天提醒时间",
                        value = ctx.settings.evening_time, disabled = not ctx.settings.evening,
                        on_change = function(value)
                            if value == "" then ctx.config.reset("evening_time")
                            else ctx.config.set("evening_time", value) end
                        end },
                    p.setting { key = "alert_duration" },
                    p.setting { key = "hide" },
                } },
                p.callout { title = "赛程和比分来自 ESPN", message = "时间按电脑时区显示，数据可能延迟。提醒需要电脑唤醒并运行 Island。" },
            } } } }
        end }
    end,
    preview = function(request)
        local now = os.time()
        local league = leagues[s.settings.league]
        local function sample(i, at)
            local pair = league.demo[i]
            return { id = "demo:" .. i, code = league.code, home = pair[1], away = pair[2], at = at, phase = "pre", synced = now }
        end
        local m = sample(1, now + s.settings.lead * 60)
        if request.kind == "activity" then
            -- 预览用一整页示例，固定展示直播场，不读取用户的预约记录。
            m.at, m.phase, m.score, m.minute, m.period = now - 4800, "live", "2 – 1", "67′", 2
            if league.code == "eng.1" then
                m.homeGoals, m.awayGoals = "B. Saka 18′ · M. Ødegaard 61′", "D. Solanke 34′"
                m.venue = "Emirates Stadium"
            end
            m.homeStats = { possessionPct = "58.4%", totalShots = "13", shotsOnTarget = "6", wonCorners = "5" }
            m.awayStats = { possessionPct = "41.6%", totalShots = "7", shotsOnTarget = "3", wonCorners = "2" }
            local nextHour = now - now % 3600 + 3600
            local booked = sample(2, nextHour)
            local final = sample(3, now - 10800)
            final.phase, final.score = "over", "1 – 1"
            local demo = { games = { final, m, booked, sample(4, nextHour + 3600), sample(5, nextHour + 9000) },
                pick = m.id, feed = { last = now },
                settings = s.settings, records = { [booked.id] = { book = true } } }
            model.update(demo, now)
            return { view = view.activity(demo, actions), accent = view.accent }
        end
        local a = { channel = request.channel, game = m, old = tostring(m.at - 3600), games = { m } }
        return { view = view.alert(league, a, now, actions), accent = view.accent }
    end,
}

tick()
