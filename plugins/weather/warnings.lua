local ui, json = island.ui, require "island.json"
local M = { url = "https://www.nmc.cn/publish/alarm.html" }
local act, request, open, subscriptions
local timer, pending, alert, headlines
local records, seen, details, failed = {}, {}, {}, false
local levels = {
    ["红色"] = { 4, "#FF827B" }, ["橙色"] = { 3, "#FFAF61" },
    ["黄色"] = { 2, "#FFE16A" }, ["蓝色"] = { 1, "#78C9FF" },
}

-- 只在行政区划边界匹配。关注市可收到辖区台站消息，关注区县不订阅相邻区县。
local function matches(area, place)
    local name, region = place.name, place.region or ""
    local pos = area:find(name, 1, true)
    -- 乡镇和区县可收到所属区县、市本级的发布；上级地名只能在发布地末尾命中。
    if not pos then
        for part, tail in region:gmatch("([^ ]+)()") do
            if (part:match("市$") or part:match("县$") or part:match("区$") and not part:match("自治区$"))
                and area:sub(-#part) == part then
                pos, name, region = #area - #part + 1, part, region:sub(tail)
                break
            end
        end
    end
    if not pos then return false end
    local before, after = area:sub(1, pos - 1), area:sub(pos + #name)
    if pos > 1 and not (before:match("省$") or before:match("市$") or before:match("自治区$")
        or before:match("自治州$") or before:match("地区$") or before:match("盟$")) then return false end
    if after ~= "" and not (name:match("市$") or name:match("省$") or name:match("自治区$")
        or after:match("^市") or after:match("^省") or after == "区" or after == "县") then
        return false
    end
    -- Photon 的上级地区从近到远排列。用省市排除异地同名的西湖区、朝阳区等。
    for part in region:gmatch("[^ ]+") do
        if (part:match("省$") or part:match("市$") or part:match("自治区$")) and not before:find(part, 1, true) then
            return false
        end
    end
    return true
end

local scenes = { ["暴雨"] = "rain", ["雷电"] = "storm", ["雷雨大风"] = "storm", ["大风"] = "wind",
    ["大雾"] = "fog", ["暴雪"] = "snow", ["高温"] = "clear" }
local function parse(row)
    if type(row) ~= "table" or type(row.alertid) ~= "string" or #row.alertid ~= 29
        or not row.alertid:match("^%d+_%d+$") or row.alertid:sub(15, 15) ~= "_"
        or type(row.issuetime) ~= "string" or not row.issuetime:match("^%d%d%d%d/%d%d/%d%d %d%d:[0-5]%d$")
        or row.issuetime:sub(12, 13) > "23" or type(row.title) ~= "string"
        or #row.title > 300 or row.title:find("%c") or not row.title:find("预警", 1, true)
        or row.title:find("解除", 1, true) or row.title:find("取消", 1, true) then return end
    -- LuaJIT 模式按字节匹配，等级首字为三个 UTF-8 字节。
    local station, hazard, level = row.title:match("^(.+)发布(.+)(...色)预警")
    -- 非标准标题保留原文，不猜测等级；仍需识别发布地才能进入订阅。
    station = station or row.title:match("^(.-)发布") or row.title:match("^(.-气象台)")
    if not station or station == "" then return end
    local style = levels[level]
    return { id = row.alertid, time = row.issuetime, station = station, area = station:match("^(.-)气象") or station,
        raw = row.title, title = style and hazard .. level .. "预警" or row.title, scene = scenes[hazard],
        rank = style and style[1] or 0, tint = style and style[2] or "#C2D9F2" }
end

local function article_url(item)
    -- 不信任响应中的 URL；只有校验过的数字编号能进入路径。
    return "https://www.nmc.cn/publish/alarm/" .. item.id .. ".html"
end

local entities = { nbsp = " ", amp = "&", lt = "<", gt = ">", quot = '"', apos = "'", ["#39"] = "'" }
local function decode_article(html)
    if type(html) ~= "string" or #html > 262144 then return end
    -- 官网正文和防御指南共用 alarmtext。只取这些段落，避免将导航或错误页当作预警。
    local parts = {}
    for block in html:gmatch([[<div%s+[^>]-id%s*=%s*["']?alarmtext["']?[^>]*>(.-)</div>]]) do
        local text = block:gsub("<br%s*/?>", "\n"):gsub("</p>", "\n"):gsub("<[^>]*>", "")
            :gsub("&([#%w]+);", entities):gsub("[ \t\r]+", " "):gsub(" *\n *", "\n")
            :match("^%s*(.-)%s*$")
        if text ~= "" then parts[#parts + 1] = text end
    end
    local text = table.concat(parts, "\n\n")
    if text == "" or #text > 32768 or text:find("%z") or not json.quote(text) then return end
    -- 横幅省略重复的台站、时间和标题；阅读页保留完整措辞和分段。
    local summary = parts[1]:match("^.-预警信号：(.*)") or parts[1]:match("^.-预警：(.*)") or parts[1]
    return { text = text, summary = summary ~= "" and summary or parts[1] }
end

-- 警戒线与底色合成一张静态画布，阅读期间不需要逐帧刷新。
local function backdrop(tint)
    return ui.canvas(560, 350, function(g)
        g:rect(0, 0, 560, 350, { color = "#101622" })
        g:rect(0, 0, 560, 350, { color = g:radial_gradient(64, 46, 290,
            {{0, tint .. "36"}, {1, tint .. "00"}}) })
        for r = 56, 148, 46 do g:arc(64, 46, r, -90, 270, { width = 1, color = tint .. "18" }) end
        for x = 0, 540, 20 do
            g:fill({{x, 4}, {x + 4, 0}, {x + 14, 0}, {x + 10, 4}}, { color = tint })
        end
    end, { key = "radar" })
end

local read_article
local function rows(items, first, summary, icon)
    local list = { key = "signals:" .. first, spacing = summary and 4 or 14, frame = { w = "fill" } }
    local height = 72
    if summary then
        -- 按 L 档横幅排版，三条合并时为摘要留出一行。
        height = #items >= 3 and 26 or 32
        list[1] = ui.text(summary, { lines = math.max(1, 4 - #items), style = "label",
            frame = { w = "fill" }, color = "#F0F5FF" })
    end
    for i = first, math.min(first + 2, #items) do
        local item = items[i]
        local station = ui.text(item.station, { frame = { w = "fill" }, truncate = "head",
            style = summary and "label" or "subtitle", color = "#DFE9F6" })
        local leading, label
        if summary then
            leading = station
            label = ui.text(#items == 1 and "阅读详情" or item.title, { style = "caption", color = item.tint })
        else
            leading = item.scene and icon(item.scene, true, 36, "hazard:" .. item.id)
                or ui.symbol("Warning", { size = 30, color = item.tint, frame = { w = 36 } })
            label = ui.vstack { align = "start", spacing = 4, frame = { w = "fill" },
                ui.text(item.title, { style = "title", color = item.tint, truncate = "head" }), station }
        end
        local row = ui.hstack { spacing = summary and 8 or 12, padding = { x = summary and 10 or 20 },
            frame = { w = "fill" }, leading, label,
            ui.text(item.time:sub(12), { style = "metric", shrink = false }),
            ui.symbol("ChevronRight", { size = 11, color = item.tint }) }
        list[#list + 1] = ui.button(row, function() read_article(item, summary ~= nil) end, {
            key = "article:" .. item.id, accessible_name = "阅读预警：" .. item.raw,
            frame = { w = "fill", h = height }, accent = item.tint .. "58" })
    end
    if not summary then
        list.frame.h = 244
        if #list < 3 then list[#list + 1] = ui.spacer() end
    end
    return ui.vstack(list)
end

local function source()
    return ui.vstack { align = "end", spacing = 4,
        ui.text("中央气象台", { style = "caption" }), ui.text("北京时间", { style = "caption" }) }
end

-- 胶囊和展开体共用稳定 Key，交给宿主移动同一枚图标。
function M.icon(tint, size)
    return ui.symbol("Warning", { key = "signal", size = size, color = tint })
end

-- 宿主点击普通按钮后自动结束横幅。只清本批提醒，保留近一小时的记录和去重标记。
local function end_banner(items)
    if headlines ~= items then return end
    alert, headlines = nil, nil
    if act.state.alert_tint then act:set { alert_tint = false } end
end

local function banner(items, preview)
    local top = items[1]
    local label = preview and "预警示例" or "突发预警"
    if #items > 1 then label = label .. " · " .. #items .. " 条" end
    local summary = preview or details[top.id] and details[top.id].summary or top.raw
    return { compact = {
        leading = ui.hstack { spacing = 5, M.icon(top.tint, 16),
            ui.text(top.area, { truncate = "head" }) },
        trailing = ui.text(top.title, { color = top.tint, style = "metric" }) },
        expanded = { size = "l", header_height = 48, background = backdrop(top.tint),
            leading = M.icon(top.tint, 38),
            center = ui.vstack { align = "start", spacing = 4,
                ui.hstack { spacing = 8, ui.text(label, { style = "caption", color = top.tint }),
                    ui.text("中央气象台", { style = "caption" }) },
                ui.text(top.title, { style = "kpi" }) },
            trailing = ui.button(ui.symbol("Dismiss", { size = 16 }), function() end_banner(items) end,
                { key = "ignore:" .. top.id, accessible_name = "忽略本次预警", frame = { w = 36, h = 36 } }),
            bottom = rows(items, 1, summary) } }
end

local function back(label, tint, action)
    -- leading 默认居中，撑满该栏后把空白留在按钮右侧。
    return ui.hstack { frame = { w = "fill" },
        ui.button(ui.symbol("ChevronLeft", { size = 17, color = tint }), action,
            { key = label, accessible_name = label, frame = { w = 36, h = 36 } }), ui.spacer(), M.icon(tint, 18) }
end

local function reading(item, index)
    local data = details[item.id]
    local body = data and data.text or item.raw .. (data and data.failed and "\n\n正文暂不可用，请查看官网原文。" or "\n\n正在获取正文…")
    return { header_height = 50, background = backdrop(item.tint),
        leading = back("返回预警列表", item.tint, function()
            -- 新预警可能改变排序，按当前记录的位置返回所在页。
            act:set { article = false, bulletin = math.ceil(index / 3) }
        end),
        center = ui.vstack { align = "start", spacing = 4,
            ui.text(item.title, { style = "title", color = item.tint, truncate = "head" }),
            ui.text(item.station .. " · " .. item.time:sub(12), { style = "caption", color = "#DFE9F6", truncate = "head" }) },
        trailing = ui.button(ui.text("官网原文"), function() open(article_url(item)) end, {
            key = "source:" .. item.id, frame = { w = 84, h = 32 }, accent = item.tint .. "60" }),
        bottom = ui.scroll_text(body, { key = "body:" .. item.id, style = "subtitle", color = "#F0F5FF" }) }
end

-- 横幅只预取首条。点开时复用同一请求，迟到的正文只能刷新对应编号的视图。
local function load(item)
    local id = item.id
    if details[id] then return end
    local job = {}
    details[id] = job
    job.cancel = request(article_url(item), function(data)
        details[id] = data or { failed = true }
        if alert and headlines[1].id == id and data then alert:update { view = banner(headlines) } end
        if act.state.article == id then act:set {} end
    end, 6000, decode_article)
end

read_article = function(item, from_alert)
    act:set { bulletin = 1, article = item.id, alert_tint = false }
    -- 提醒点击后会收起，须在本次操作内展开天气，不能等正文请求返回。
    if from_alert then island.expand(act) end
    load(item)
end

function M.preview()
    local items = {
        parse { alertid = "33010041600000_20260612141500", title = "杭州市气象台发布暴雨橙色预警信号", issuetime = "2026/06/12 14:15" },
        parse { alertid = "31000041600000_20260612141000", title = "上海市气象台发布雷电黄色预警信号", issuetime = "2026/06/12 14:10" },
    }
    return { accent = items[1].tint, view = banner(items, "预计未来 3 小时部分地区雨量可达 50 毫米以上，请注意防范低洼地带积水。") }
end

function M.button(s)
    local n = #s.signals
    local text = n == 0 and "预警查询失败" or ("预警 %d"):format(n)
    local tint = n == 0 and "#FFD479" or s.alert_tint or "#D9F2FF"
    return ui.button(ui.hstack { spacing = 3, padding = { x = 6 },
        s.alert_tint and M.icon(tint, 14) or nil, ui.text(text, { style = "caption", color = tint }) },
        function()
            if n == 0 then open(M.url) else act:set { bulletin = 1, alert_tint = false } end
        end, { key = "warnings", accessible_name = n == 0 and "打开中央气象台" or "查看多地预警",
            accent = tint .. "52", frame = { h = 26 }, shrink = false })
end

function M.bulletin(s, icon)
    if s.article then
        for i, item in ipairs(s.signals) do
            if item.id == s.article then return reading(item, i) end
        end
    end
    local n, tint = #s.signals, s.signals[1].tint
    -- 宿主最多预排八页。仅翻到还有记录的边界时移动窗口，保留相邻页的 Key 续接动效。
    local count = math.ceil(n / 3)
    local offset = math.max(0, math.min(s.bulletin - 4, count - 8))
    local pages = { key = "bulletin", initial_page = s.bulletin - offset }
    for page = offset + 1, math.min(offset + 8, count) do
        pages[#pages + 1] = rows(s.signals, page * 3 - 2, nil, icon)
    end
    if count > 8 then
        pages.on_change = function(page)
            if page == 1 and offset > 0 or page == 8 and offset + 8 < count then
                act:set { bulletin = offset + page }
            end
        end
    end
    return { header_height = 50, background = backdrop(tint),
        leading = back("返回天气", tint, function() act:set { bulletin = false } end),
        center = ui.vstack { align = "start", spacing = 4,
            ui.text("多地预警 · " .. n .. " 条", { style = "title", color = tint }),
            ui.text(s.warning_failed and "更新失败" or "近 1 小时发布", { style = "caption" }) },
        trailing = source(), bottom = ui.pager(pages) }
end

-- 官网按北京时间列出发布记录，没有统一解除时间。只展示近一小时的快讯，不推断生效状态。
local function beijing(offset)
    return os.date("!%Y/%m/%d %H:%M", os.time() + 8 * 3600 + offset)
end

local function publish()
    local earliest, now = beijing(-3600), beijing(0)
    local items, fresh, matched = {}, {}, {}
    for id, time in pairs(seen) do if time < earliest then seen[id] = nil end end
    for _, item in pairs(records) do
        if item.time >= earliest and item.time <= now then
            for _, city in ipairs(subscriptions) do
                if matches(item.area, city) then
                    items[#items + 1] = item
                    matched[item.id] = true
                    break
                end
            end
        end
    end
    -- 换订阅时即使总数相同也要按编号撤回，避免迟到的正文回填到旧地区。
    if alert then
        for _, item in ipairs(headlines) do
            if not matched[item.id] then
                alert:dismiss()
                alert, headlines = nil, nil
                break
            end
        end
    end
    for id, detail in pairs(details) do
        if not matched[id] then
            if detail.cancel then detail.cancel() end
            details[id] = nil
        end
    end
    table.sort(items, function(a, b)
        if a.rank ~= b.rank then return a.rank > b.rank end
        if a.time ~= b.time then return a.time > b.time end
        return a.id < b.id
    end)
    for _, item in ipairs(items) do
        if not seen[item.id] then
            fresh[#fresh + 1], seen[item.id] = item, item.time
        end
    end
    if #items > 0 or failed or act.state.signals then
        local page = act.state.bulletin
        act:set { signals = (#items > 0 or failed) and items or false, warning_failed = failed,
            alert_tint = fresh[1] and fresh[1].tint or alert and act.state.alert_tint or false,
            article = matched[act.state.article] and act.state.article or false,
            bulletin = page and #items > 0 and math.min(page, math.ceil(#items / 3)) or false }
    end
    -- 每轮只发一条，避免同一预警命中多个关注地点、或多台同时发布造成刷屏。
    if #fresh > 0 then
        headlines = fresh
        alert = island.alert { id = "signals", channel = "warning", accent = fresh[1].tint,
            duration = 10, ttl = 60, view = banner(fresh),
            on_click = function() read_article(fresh[1], true) end,
            on_end = function() end_banner(fresh) end }
        load(fresh[1])
    end
end

local function stop()
    if pending then pending(); pending = nil end
    if timer then timer:cancel(); timer = nil end
    if alert then alert:dismiss(); alert = nil end
    for _, detail in pairs(details) do if detail.cancel then detail.cancel() end end
    records, seen, details, failed, headlines = {}, {}, {}, false, nil
end
island.on("unload", stop)

function M.watch(settings, activity, get, browse)
    act, request, open = activity, get, browse
    subscriptions = act.state.cities
    -- 地区标签独立于预报城市；只有未指定地区时才跟随天气列表。
    if #settings.warning_regions > 0 then
        subscriptions = {}
        for _, region in ipairs(settings.warning_regions) do
            local name = region:match("^%s*(.-)%s*$")
            if name ~= "" and #name <= 160 then subscriptions[#subscriptions + 1] = { name = name } end
        end
    end
    if not settings.warnings or #subscriptions == 0 then
        stop()
        if act.state.signals then act:set { signals = false, bulletin = false, article = false, alert_tint = false } end
        return
    end
    -- 换城和修改偏好不重启轮询；用最新关注列表重新匹配和处理在途响应。
    if timer then return publish() end
    local function poll()
        if pending then return end
        local batch, since = {}, beijing(-3600)
        local function fetch(page)
            local url = "https://www.nmc.cn/rest/findAlarm?pageNo=" .. page .. "&pageSize=200"
            pending = request(url, function(reply)
                pending = nil
                local data = reply and reply.code == 0 and reply.data
                local result = type(data) == "table" and data.page
                local list = type(result) == "table" and result.pageNo == page and result.list
                failed = type(list) ~= "table"
                if not failed then
                    local older = false
                    for _, row in ipairs(list) do
                        local item = parse(row)
                        if item then
                            if item.time < since then older = true else batch[item.id] = item end
                        end
                    end
                    -- 官网按发布时间降序。限制单轮页数，防止异常分页让后台请求无限循环。
                    if not older and #list == 200 and result.next == page + 1 and page < 20 then
                        return fetch(page + 1)
                    end
                    records = batch
                end
                publish()
            end)
        end
        fetch(1)
    end
    timer = island.every(300000, poll)
    poll()
end

return M
