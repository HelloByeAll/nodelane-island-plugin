local ui, leagues = island.ui, require "league"
local blue, green, amber, gray = "#92CBFF", "#62F2BD", "#FFCA6A", "#A9B9C1"
local mint, lilac = "#65EAC4", "#C4A6FF"
local week = { "周日", "周一", "周二", "周三", "周四", "周五", "周六" }
local status = { over = "完场", half = "中场", postponed = "延期", cancelled = "取消",
    tbd = "待定", delayed = "推迟", suspended = "中断" }
local M = { accent = blue }

local function date(at)
    return os.date("%m/%d ", at) .. week[os.date("*t", at).wday]
end

local function dateLabel(m)
    -- 待定时间只是该轮的占位值，不跨时区推算为本地次日。
    if m.phase == "tbd" then return "暂定 " .. os.date("!%m/%d", m.at) end
    return date(m.at)
end

local function day(at, now)
    local today, target = os.date("*t", now), os.date("%Y%m%d", at)
    if target == os.date("%Y%m%d", now) then return "今天" end
    today.day, today.hour, today.isdst = today.day + 1, 12, nil
    if target == os.date("%Y%m%d", os.time(today)) then return "明天" end
    return os.date("%m/%d", at)
end

local function text(value, color, style, key)
    return ui.text(value, { style = style or "label", color = color, key = key })
end

local function button(content, label, key, width, fn, accent)
    return ui.button(content, fn, { key = key, accessible_name = label,
        accent = accent, selected = accent ~= nil, frame = { w = width, h = 30, min_h = 30 } })
end

local function icon(name, color, key)
    return ui.symbol(name, { color = color, size = 15, key = key })
end

local function pair(league, m)
    return league.teams[m.home][1] .. " vs " .. league.teams[m.away][1]
end

-- 所有布局和读屏名称共用遮罩后的读数，不把真实比分藏在透明图层里。
local function reading(m, now)
    if m.phase == "pre" then
        local notice
        -- 直接显示调度用的时刻，跨日时补上通知日期，已发或已过期的时间不再展示。
        if m.due and m.due > now then
            local format = date(m.due) == date(m.at) and "%H:%M" or "%m/%d %H:%M"
            notice = os.date(format, m.due) .. " 通知"
        end
        return os.date("%H:%M", m.at), m.waiting and "等待开球" or day(m.at, now), blue, notice
    end
    local progress = status[m.phase] or m.minute or "进行中"
    local color = m.live and green or gray
    if m.stale then
        progress, color = math.floor((now - m.synced) / 60) .. " 分钟前", amber
    end
    if m.bookable or m.phase == "cancelled" then return progress, progress, amber end
    return m.hidden and "已隐藏" or m.score or "—", progress, color
end

-- 同队跨场复用解码结果，未随包收录的升班马暂用足球图标。
local crests = {}
local function crest(id, size)
    if not crests[id] then
        local ok, image = pcall(ui.image_source, "football.store/crests/" .. id .. ".png")
        crests[id] = ok and image or ui.image_source("football.store/icon.png")
    end
    return ui.image(crests[id], { size = size or 23, fit = "contain", corner = 0 })
end

local function compact(m, home, away, value, progress, color)
    -- 横排、竖排和精简态的可见图元都要在展开卡上有同 Key 的落点，宿主才会迁移并收起锚点。
    local key = m.id .. ":"
    local concealed = m.hidden and not m.bookable and m.phase ~= "cancelled"
    local symbol = concealed and "Lock" or m.stale and "Warning" or m.live and "⚽"
        or m.phase == "over" and "Check" or "Clock"
    -- Windows 系统图标字体没有足球字形，走文本的字体回退。
    local mark = symbol == "⚽" and text(symbol, color, "caption", key .. "mark") or icon(symbol, color, key .. "mark")
    local vs = concealed or m.bookable or m.phase == "cancelled"
    local center = vs and "vs" or value
    local centerKey = key .. (vs and "separator" or "value")
    local right
    if m.phase == "pre" and not m.waiting then
        right = ui.hstack { spacing = 4, text(progress, color, nil, key .. "detail"),
            text(value, color, nil, key .. "value") }
    elseif vs and not m.waiting then
        right = text(concealed and "比分已隐藏" or value, color, nil, key .. "value")
    else
        right = text(progress, color, nil, key .. "detail")
    end
    local function team(name, side, style)
        return ui.text(name, { key = key .. side, style = style or "label", scroll = { mode = "bounce", speed = 16 } })
    end
    return {
        leading = ui.hstack { spacing = 4, mark, team(home[1], "home"),
            ui.text(center, { key = centerKey, shrink = false }), team(away[1], "away") },
        trailing = right,
        vertical = ui.vstack { spacing = 3, mark, team(home[1], "home", "caption"),
            text(center:gsub(" ", ""), color, "caption", centerKey), team(away[1], "away", "caption") },
    }, mark
end

local function row(s, m, actions)
    local league = leagues[m.code]
    local home, away = league.teams[m.home], league.teams[m.away]
    local value, progress, color, notice = reading(m, s.now)
    local selected = m == s.current
    local tint = selected and mint or nil
    local content = ui.hstack { spacing = 7, padding = { 8, 0 },
        ui.hstack { frame = { w = "fill" }, ui.spacer(), text(home[2], tint) },
        crest(m.home), ui.zstack { frame = { w = 62 }, text(value, color, "metric") }, crest(m.away),
        ui.hstack { frame = { w = "fill" }, text(away[2], tint), ui.spacer() } }
    local name = home[2] .. "对" .. away[2]
    local action
    if m.bookable then
        local label = m.booked and "取消预约" or "提醒"
        action = button(m.booked and text("已约", mint, "caption") or icon("Bell", gray),
            label .. name, label .. m.id, 46, function() actions.book(m, not m.booked) end, m.booked and mint or nil)
    elseif m.hidden and m.phase ~= "cancelled" then
        action = button(text("揭晓", nil, "caption"), "揭晓" .. name, "reveal:" .. m.id, 46, function() actions.hide(m, false) end)
    elseif m.phase ~= "cancelled" then
        action = button(icon("Lock", gray), "隐藏" .. name .. "比分", "mask:" .. m.id, 46,
            function() actions.hide(m, true) end)
    else action = ui.zstack { frame = { w = 46 }, text("—", gray) } end
    local state = m.phase == "pre" and not m.waiting and "未赛" or m.stale and "过期" or progress
    if notice then progress = progress .. " " .. notice end
    local label = league.name .. " " .. dateLabel(m) .. " " .. name .. " " .. value .. " " .. progress
    local match = ui.button(content, function() actions.pick(m) end, {
        key = "match:" .. m.id, accessible_name = label, frame = { w = "fill", h = 36, min_h = 30 },
        accent = selected and mint or "#C0D4E466", selected = selected })
    local left = text(state, m.live and color or gray, "caption")
    if s.filter == "mine" then left = ui.vstack { text(league.name, gray, "caption"), left } end
    return ui.hstack { spacing = 6, ui.zstack { frame = { w = 46 }, left }, match, action }
end

-- 标题和行分别占 22、40 DIP。按本地日期整组排入，避免跨周的稀疏赛程撑高窗口。
local function paginate(s)
    local pages, selected, i = {}, 1, 1
    while i <= #s.rows do
        local first, height = i, 0
        while i <= #s.rows and i < first + 10 do
            local day = dateLabel(s.rows[i])
            local last = i
            while last < i + 9 and s.rows[last + 1] and dateLabel(s.rows[last + 1]) == day do last = last + 1 end
            local h = 22 + (last - i + 1) * 40
            if last >= first + 10 or height + h > 466 then break end
            height, i = height + h, last + 1
        end
        pages[#pages + 1] = { first, i - 1, height }
        if s.index >= first and s.index < i then selected = #pages end
    end
    return pages, selected
end

local metrics = { { "possessionPct", "控球率" }, { "totalShots", "射门" },
    { "shotsOnTarget", "射正" }, { "wonCorners", "角球" } }
local records = { { "points", "联赛积分" }, { "wins", "胜场" }, { "draws", "平局" }, { "losses", "负场" } }

local function duel(label, a, b)
    -- 按双方合计量分配长度，零比零只画底轨。
    local x, y = tonumber(a:match("[%d.]+")), tonumber(b:match("[%d.]+"))
    local bar = ui.canvas(270, 4, function(g)
        g:rect(0, 0, 270, 4, { color = "#FFFFFF20", corner = 2 })
        if x + y == 0 then return end
        local width = x * y == 0 and 270 or 266
        if x > 0 then g:rect(0, 0, width * x / (x + y), 4, { color = mint, corner = 2 }) end
        if y > 0 then
            local away = width * y / (x + y)
            g:rect(270 - away, 0, away, 4, { color = lilac, corner = 2 })
        end
    end, { frame = { w = "fill", h = 4 } })
    return ui.vstack { spacing = 5, frame = { w = "fill" },
        ui.hstack { text(a, mint, "caption"), ui.spacer(), text(label, gray, "caption"),
            ui.spacer(), text(b, lilac, "caption") }, bar }
end

local results = { W = { "胜", mint }, D = { "平", gray }, L = { "负", "#FF9099" } }
local function form(value)
    local items = { spacing = 4 }
    for code in value:gmatch(".") do
        local label, color = unpack(results[code])
        items[#items + 1] = ui.text({ { text = label, color = color, highlight = true } }, { style = "caption" })
    end
    return ui.hstack(items)
end

local function detail(m)
    local panel = { spacing = 7 }
    local a, b = m.homeStats or m.homeRecord, m.awayStats or m.awayRecord
    -- 隐藏时完全省去战绩、进球和图表，避免通过颜色和条长推断赛果。
    if not m.hidden and a and b then
        local bars = { spacing = 12, frame = { h = 24 } }
        for _, item in ipairs(m.homeStats and metrics or records) do
            local x, y = a[item[1]], b[item[1]]
            if x and y then bars[#bars + 1] = duel(item[2], x, y) end
        end
        if #bars > 0 then panel[1] = ui.hstack(bars) end
    end
    local function line(...)
        panel[#panel + 1] = ui.hstack { frame = { h = 16 }, spacing = 6, ... }
    end
    if m.hidden then
        line(icon("Lock", gray), text("防剧透已开启", gray, "caption"))
    elseif a and b and a.form and b.form then
        line(form(a.form), text("近五场", gray, "caption"), form(b.form))
    elseif (m.homeGoals or "") ~= "" or (m.awayGoals or "") ~= "" then
        local function goals(names, color)
            return ui.zstack { frame = { w = "fill" }, ui.text(names or "", {
                color = color, style = "caption", scroll = { mode = "bounce", speed = 18 } }) }
        end
        line(goals(m.homeGoals, mint), text("进球", gray, "caption"), goals(m.awayGoals, lilac))
    end
    if #panel == 0 then line(text("暂无比赛数据", gray, "caption")) end
    return ui.vstack(panel)
end

local function fixtures(s, actions, first, last, page)
    local rows = { key = page, frame = { w = "fill" }, spacing = 4 }
    local prev
    for i = first, last do
        local m = s.rows[i]
        local label = dateLabel(m)
        if label ~= prev then
            rows[#rows + 1] = ui.hstack { spacing = 8, frame = { h = 18 },
                text(label, gray, "caption"), ui.canvas(1, 1, function(g)
                    g:rect(0, 0, 1, 1, { color = "#FFFFFF20" })
                end, { frame = { w = "fill", h = 1 } }) }
            prev = label
        end
        rows[#rows + 1] = row(s, m, actions)
    end
    rows[#rows + 1] = ui.spacer()
    return ui.vstack(rows)
end

local function schedule(s, actions)
    local filter = s.filter or s.code
    local height = s.minListHeight
    local tabs = { spacing = 5 }
    local function tab(key, label)
        tabs[#tabs + 1] = button(text(label, filter == key and mint or nil), label, "filter:" .. key,
            "fill", function() actions.filter(key, height) end, filter == key and mint or nil)
    end
    for _, league in ipairs(leagues) do tab(league.code, league.name) end
    tab("mine", "我的")
    if not s.current then return ui.hstack(tabs), nil, height end

    -- 顶栏不参与翻页，切组时换 Key 让宿主重新定位。
    local ranges, selected = paginate(s)
    local count = math.ceil(#ranges / 4)
    local group = math.min(count, s.group or math.ceil(selected / 4))
    local start = (group - 1) * 4
    local key = filter .. ":" .. group
    local arrows = { spacing = 4, frame = { h = 30 } }
    if group > 1 then
        arrows[#arrows + 1] = button(icon("ChevronLeft"), "更早比赛", key .. ":prev", 30,
            function() actions.group(group - 1) end)
    end
    if count == 1 then arrows[1] = text(#s.rows .. " 场", gray, "caption") end
    if group < count then
        arrows[#arrows + 1] = button(icon("ChevronRight"), "更晚比赛", key .. ":next", 30,
            function() actions.group(group + 1) end)
    end
    local pages = { key = key }
    for i = start + 1, math.min(start + 4, #ranges) do
        local first, last, h = unpack(ranges[i])
        height = math.max(height or 0, h)
        pages[#pages + 1] = fixtures(s, actions, first, last, key .. ":" .. i)
    end
    pages.initial_page = math.max(1, math.min(#pages, selected - start))
    return ui.hstack(tabs), ui.pager(pages), height, ui.hstack(arrows)
end

local width = 640
local function background(h)
    return ui.canvas(width, h, function(g)
        g:rect(0, 0, width, h, { color = g:linear_gradient(0, 0, 0, 230,
            { {0, "#123C35"}, {0.65, "#0E2024"}, {1, "#090E15"} }) })
        if h < 200 then return end
        local line = { color = "#94EBD51B", width = 1 }
        g:line(320, 0, 320, 76, line)
        g:arc(320, 34, 41, 0, 360, line)
        g:path({ {0,8}, {78,8}, {78,76}, {0,76} }, line)
        g:path({ {640,8}, {562,8}, {562,76}, {640,76} }, line)
    end)
end

function M.activity(s, actions)
    local m, feed = s.current, s.feed
    local tabs, matches, height, arrows = schedule(s, actions)
    local stamp = feed.failed and "重试" or feed.last and os.date("%H:%M", feed.last) or "同步中"
    local refresh = button(s.saveFailed and text("记录异常", amber) or ui.hstack {
        spacing = 4, icon("Refresh", gray), text(stamp, feed.failed and amber or gray, "caption") },
        "刷新赛程", "refresh", 64, actions.refresh)
    local settings = button(ui.hstack { spacing = 4, icon("Settings"), text("设置") },
        "关注球队与提醒设置", "settings", 64, island.open_settings)
    -- 各列锁定相同行高，选场、翻页时赛程不随统计项目增减而跳动。
    local function header(first, second, third)
        return ui.vstack { spacing = 10, padding = { bottom = 4 },
            ui.zstack { frame = { h = 50 }, first },
            ui.zstack { frame = { h = 48 }, second }, third }
    end
    local headerHeight = height and 152 or 72
    local h = height and height + 208 or 112
    local expanded = { size = { tier = "xl", w = width, h = h },
        header_height = headerHeight, background = background(h), bottom = matches }
    local league = leagues[s.code]
    if not m then
        local msg = feed.failed and "赛程获取失败" or not feed.last and "正在同步赛程"
            or s.filter == "mine" and "暂无关注或预约比赛" or "等待赛程公布"
        local mark = icon(feed.failed and "Warning" or "Calendar", mint, "empty:mark")
        -- 与有赛程时共用按钮基线；首次启动没有旧列表，仍用短卡。
        local function empty(info, controls)
            return ui.vstack { spacing = 8, padding = { bottom = 4 },
                ui.zstack { frame = { h = headerHeight - 42 }, info }, controls }
        end
        local title = s.filter == "mine" and "我的比赛" or league.name
        local message = text(msg, gray, "label", "empty:msg")
        if height then expanded.bottom = ui.zstack { frame = { w = "fill", h = height }, message } end
        expanded.leading = empty(mark, refresh)
        expanded.center = empty(height and text(title, nil, "title") or message, tabs)
        expanded.trailing = empty(button(text("选队", mint), "选择关注球队", "choose", 64, island.open_settings), settings)
        return { active = s.active, compact = { leading = mark, trailing = text(title .. " · " .. msg, nil, nil, "empty:msg") },
            minimal = mark, expanded = expanded }
    end
    local home, away = league.teams[m.home], league.teams[m.away]
    local value, progress, color, notice = reading(m, s.now)
    local strip, mark = compact(m, home, away, value, progress, color)
    local key = m.id .. ":"
    local function team(name, side)
        return ui.zstack { frame = { w = "fill" }, text(name, nil, "title", key .. side) }
    end
    local when = dateLabel(m)
    if m.phase == "live" and not m.stale then
        when = (m.period == 1 and "上半场 " or m.period == 2 and "下半场 " or "") .. progress
    elseif not m.bookable or m.waiting then
        when = when .. " · " .. progress
    end
    local meta = { spacing = 5, mark, text(league.name, gray, "caption"),
        text("·", gray, "caption", key .. "separator"), text(when, color, "caption", key .. "detail") }
    -- 长场馆名可以滚动，预约通知时间始终完整显示。
    if m.venue then
        meta[#meta + 1] = ui.text("· " .. m.venue, { style = "caption", color = gray, scroll = { speed = 18 } })
    end
    if notice then
        meta[#meta + 1] = ui.text("· " .. notice, { style = "caption", color = blue, shrink = false })
    end
    local focus = ui.vstack { spacing = 5,
        ui.hstack { spacing = 8, team(home[2], "home"),
            ui.text(value, { key = key .. "value", style = value:match("^%d") and "kpi" or "title",
                color = color, transition = "numeric", shrink = false }), team(away[2], "away") },
        ui.hstack(meta) }
    local hide = text("已取消", gray, "caption")
    if m.phase ~= "cancelled" then
        local label = m.hidden and "揭晓本场" or "隐藏本场比分"
        hide = button(text(m.hidden and label or "隐藏比分", nil, "caption"), label, label .. m.id, 64,
            function() actions.hide(m, not m.hidden) end)
    end
    expanded.leading = header(crest(m.home, 46), hide, refresh)
    expanded.center = header(focus, detail(m), tabs)
    expanded.trailing = header(crest(m.away, 46), arrows, settings)
    return { active = s.active, compact = strip, minimal = mark, expanded = expanded }
end

function M.alert(league, a, now, actions)
    local m, change = a.game, a.channel == "change"
    local color, name = change and amber or blue, pair(league, m)
    local title, line = "即将开球", date(m.at) .. os.date(" %H:%M", m.at)
    local action
    if change then
        local old = tonumber(a.old)
        if m.phase ~= "pre" then
            title, line = "赛程变更", m.phase == "cancelled" and "比赛已取消" or "开球" .. status[m.phase]
        elseif old then
            title = "开球改期"
            line = date(old) == date(m.at) and date(m.at) .. os.date(" %H:%M", old) .. " → " .. os.date("%H:%M", m.at)
                or os.date("%m/%d %H:%M", old) .. " → " .. os.date("%m/%d %H:%M", m.at)
        else title = "时间确认" end
        if m.phase ~= "cancelled" then
            action = button(text("取消预约"), "取消预约", "cancel", 78, function() actions.book(m, false) end)
        end
    else
        local mins = math.ceil((m.at - now) / 60)
        local last = a.games[#a.games].at
        if #a.games > 1 then
            name = name .. "等 " .. #a.games .. " 场"
            if last ~= m.at then
                line = line .. os.date(date(last) == date(m.at) and "–%H:%M" or "–%m/%d %H:%M", last)
            end
        end
        -- 提前超过一小时也可能仍是当天的比赛。
        if mins > 60 then
            title = day(m.at, now) == "明天" and os.date("*t", last).hour < 6 and "明晨比赛" or "赛前提醒"
        elseif mins > 0 then line = line .. " · 还剩 " .. mins .. " 分钟"
        else title = "开球时间到" end
        if not m.hidden or #a.games > 1 then
            local label = #a.games > 1 and "全部隐藏" or "隐藏比分"
            action = button(text(label), label, "hide", 78, function() actions.conceal(a.games) end)
        end
    end
    local symbol = change and "Calendar" or "Bell"
    return { compact = { leading = text(name), trailing = text(line, color, "caption") },
        expanded = { size = "s", leading = ui.symbol(symbol, { size = 26, color = color }),
            center = ui.vstack { align = "start", spacing = 5,
                ui.text(name .. " · " .. title, { style = "title", scroll = { speed = 38 } }),
                text(line, color, "caption") }, trailing = action } }
end

return M
