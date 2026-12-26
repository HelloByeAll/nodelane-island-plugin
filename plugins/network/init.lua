--[[
==IslandPlugin==
@id          network
@name        网络速度
@description 在悬浮岛内快速勾选网卡，查看合计网速和逐卡明细，支持自动跟随主出口
@version     0.2.14
@author      NodeLane
@api         1
@min_host    0.4.13
@icon        network.store/icon.png
@tags        网络 网速 网卡 流量
==/IslandPlugin==

==Settings==
[style]
type = "select"
label = "紧凑样式"
default = "stacked"
options = [
    { value = "stacked", label = "上下排列" },
    { value = "inline", label = "左右排列" },
]

[unit]
type = "select"
label = "速度单位"
default = "auto"
options = [
    { value = "auto", label = "自动" },
    { value = "KB/s", label = "KB/s" },
    { value = "MB/s", label = "MB/s" },
]
==/Settings==

==Channels==
[speed]
label = "网络速度"
description = "显示主出口或所选网卡的上传和下载速度。"
kind     = "activity"
resident = "always"
==/Channels==
]]
local network = require "island.network"
local adapters, meter = require "adapters", require "meter"
local picker, choice = require "picker", require "choice"
local compare, usage = require "compare", require "usage"
local selected, saved, actions = choice.load(), true, {}
local p = require "island.presentation"
local ui, color, gap = island.ui, p.color, p.gap
local blue, mint = "#50AEFF", "#44E3AB"
local act, pending, presentation, latest
local expanded = false
local serial = 0

local function cancel()
    if pending then
        pending:cancel()
        pending = nil
        network.lookup(nil)
    end
end

local function result(at, text)
    local ip, country = (text or ""):match("^([%x.:]+)\n([^\r\n]+)$")
    return { ip = ip or "查询失败", country = country, expires = at + (ip and 300 or 30) }
end

local function query(row, current)
    if not expanded or not row then
        cancel()
        return {}
    end
    -- 只有同一次展开、同一出口的采样才沿用查询结果。
    if current and row.at < current.expires then return current end
    if pending then
        -- 原生查询限时 4 秒；若队列拥塞丢失回执，下一次采样也能解除加载态。
        cancel()
        return result(row.at)
    end

    -- 每次请求单独订阅，切网或收起前已入队的事件不能写回新地址。
    serial = serial + 1
    local event = "island.network." .. serial
    pending = island.on(event, function(text)
        cancel()
        act:set { wan = result(act.state.route.at, text) }
    end)
    if network.lookup(event) then return { loading = true, expires = row.at + 5 } end
    cancel()
    return result(row.at)
end

local function refresh()
    if expanded and act.state.route and not pending then
        act:set { wan = query(act.state.route) }
    end
end

local units = { "", "K", "M", "G", "T", "P", "E" }
local fixed_units = {
    ["KB/s"] = { scale = 1000, metric = { 14, 1.5, 43.5, 27.5 }, caption = { 10, 2, 39, 25 } },
    ["MB/s"] = { scale = 1000000, metric = { p.size.icon, 2, 30, 32 }, caption = { 10, 2, 26, 27 } },
}
local auto_cols = { metric = { p.size.icon, 2, 23, 32 }, caption = { 10, 2, 19.5, 27 } }

local function measure(value, suffix)
    -- 十进制单位，按四舍五入后的读数升档，避免紧凑态出现四位整数。
    local n = 1
    while value >= 999.5 and n < #units do
        value, n = value / 1000, n + 1
    end
    local digits = n > 1 and value < 9.95 and "%.1f" or "%.0f"
    return string.format(digits, value), units[n] .. suffix
end

local function measure_rate(value)
    local unit = island.settings.unit
    local fixed = fixed_units[unit]
    if not fixed then
        local digits, label = measure(value, "B/s")
        return digits, label, auto_cols
    end
    value = value / fixed.scale
    local fmt = value < 9.995 and "%.2f" or value < 99.95 and "%.1f" or "%.0f"
    return string.format(fmt, value), unit, fixed
end

local function amount(n, suffix)
    local value, unit = measure(n, suffix or "B")
    return value .. " " .. unit
end

local function rate_amount(n)
    local value, unit = measure_rate(n)
    return value .. " " .. unit
end

local function text(value, style, tint, key, width)
    return ui.text(value, { key = key, style = style, color = tint, transition = "none",
        frame = width and { w = width } })
end

local function direction(icon, tint, label)
    return ui.hstack { spacing = 4, ui.symbol(icon, { size = 14, color = tint }),
        text(label, "metric", tint) }
end

local function speed(icon, tint, rate)
    local value, unit, cols = measure_rate(rate)
    -- 按所选单位档位分配固定列宽。数字和单位分别靠右，数值变化时整岛宽度与末位均不移动。
    local function row(style, spec)
        local size, spacing, digits, suffix = unpack(spec)
        return ui.hstack { spacing = spacing,
            ui.symbol(icon, { key = icon, size = size, color = tint }),
            ui.zstack { align = "end", frame = { w = digits },
                text(value, style, color.primary, icon .. ":rate") },
            ui.zstack { align = "end", frame = { w = suffix },
                text(unit, style, color.secondary, icon .. ":unit") },
        }
    end
    local vertical = ui.vstack { spacing = 0,
        ui.symbol(icon, { key = icon, size = 12, color = tint }),
        text(value, "caption", color.primary, icon .. ":rate"),
        text(unit:gsub("/s$", ""), "caption", tint, icon .. ":unit"),
    }
    return row("metric", cols.metric), island.settings.style == "stacked" and row("caption", cols.caption), vertical
end

-- 经纬网只绘制一次，出口变化时只替换地址和位置。
local globe = ui.canvas(64, 64, function(g)
    local glow = g:radial_gradient(23, 19, 51, {{0, "#187FAD"}, {1, "#04152E"}})
    local grid = { width = 1.4, color = g:linear_gradient(9, 6, 49, 59, {{0, "#8BFFE7"}, {1, blue}}) }
    g:rect(4, 4, 56, 56, { color = glow, corner = 28 })
    g:arc(32, 32, 28, 0, 360, grid)
    for _, sign in ipairs({-1, 1}) do
        local x = 32 + sign * 18
        g:bezier({{32,4}, {x,9}, {x,55}, {32,60}}, grid)
        local y = 32 + sign * 13
        g:bezier({{8,y}, {20,y+sign*5}, {44,y+sign*5}, {56,y}}, grid)
    end
    g:line(4, 32, 60, 32, grid)
    g:bezier({{6,43}, {26,40}, {43,3}, {58,17}}, { color = "#FFFFFF", width = 2 })
    g:rect(3, 40, 6, 6, { color = "#FFFFFF", corner = 3 })
    g:rect(54, 13, 8, 8, { color = mint, corner = 4 })
end, { key = "network" })

local function address(ip, key)
    -- 给长 IPv6 留足两行，避免分页内重排时末段被省略。
    local long = #ip > 16 and ip:find(":")
    return ui.text(ip, { key = key, style = long and "metric" or "kpi", lines = long and 2 or 1,
        frame = { w = "fill", h = long and 32 or nil }, transition = "none" })
end

local function choose(preview)
    return ui.button(text("选网卡", "label", blue), preview and function() end or actions.open,
        { key = "choose", accessible_name = "选择统计网卡", accent = blue, frame = { w = 62, h = 27 }, shrink = false })
end

-- 顶行中间始终展示系统路由的出口，避免随下方指标页切换。长地址在本列内滚动。
local function outlet(s, preview)
    local route, wan = s.route, s.wan
    local ip = not route and "未连接网络" or wan.loading and "查询中…" or wan.ip or "外网 IP"
    local subtitle = { spacing = gap.inline, frame = { w = "fill", h = 27 },
        text("系统出口", "subtitle", color.secondary, "outlet-label"),
    }
    if route then
        subtitle[2] = ui.text(wan.country or route.name, {
            key = "country", style = "subtitle", color = mint, transition = "none",
            frame = { w = "fill" }, scroll = { mode = "bounce", speed = 28, delay_ms = 900 },
        })
        subtitle[3] = ui.button(ui.symbol("Refresh", { size = 15 }), preview and function() end or refresh, {
            key = "refresh", accessible_name = "刷新外网信息", loading = wan.loading,
            frame = { w = 27, h = 27 }, shrink = false,
        })
    end
    return ui.vstack { spacing = 6, align = "start", frame = { w = "fill" },
        ui.text(ip, { key = "wan", style = "title", color = color.primary, transition = "none",
            frame = { w = "fill" }, scroll = { mode = "bounce", speed = 32, delay_ms = 1000 } }),
        ui.hstack(subtitle),
    }
end

local function identity(s, preview)
    if s.detail then
        local n, online = #s.detail.items, s.detail.online
        local title = n == 1 and s.detail.items[1].name or n .. " 张网卡合计"
        local status = n == 1 and s.detail.items[1].status or online .. (n >= 10 and "/" or " / ") .. n .. " 在线"
        return ui.hstack { spacing = 14, frame = { w = "fill" },
            ui.vstack { spacing = 6, align = "start", frame = { w = 130 },
                ui.text(title, { key = "selected", style = "title", color = color.primary, transition = "none",
                    frame = { w = "fill" }, scroll = { mode = "bounce", speed = 30, delay_ms = 900 } }),
                ui.hstack { spacing = gap.controls, text(status, "subtitle", online > 0 and mint or color.secondary),
                    choose(preview) },
            },
            outlet(s, preview),
        }
    end
    local message = not s.row and "未连接网络" or s.wan.loading and "查询中…" or s.wan.ip or "外网 IP"
    local country = s.wan.country
    return ui.vstack { spacing = 5, align = "start",
        address(message, "wan"),
        ui.hstack { spacing = gap.inline,
            ui.symbol(country and "Location" or "Globe", { size = 15, color = mint }),
            text(country or (s.row and s.row.name or "离线"), "subtitle", mint, "country", "fill"),
            choose(preview),
        },
    }
end

local function overview(t)
    local function total(label, value, key)
        return ui.vstack { align = "start", spacing = 2, frame = { w = "fill" },
            text(label, "subtitle", color.secondary),
            text(amount(value), "kpi", color.primary, key, "fill"),
        }
    end
    -- 每柱一小时，收发共用刻度并堆叠。空时段只留刻度，不填充虚构流量。
    local bars = ui.canvas(432, 54, function(g)
        local peak = 1
        for _, hour in ipairs(t.hours) do peak = math.max(peak, hour.sent + hour.received) end
        for i, hour in ipairs(t.hours) do
            local x = (i - 1) * 18 + 2
            local up, down = 54 * hour.sent / peak, 54 * hour.received / peak
            g:rect(x, 52, 13, 2, { color = "#FFFFFF38", corner = 1 })
            if down > 0 then g:rect(x, 54-down, 13, down, { color = mint, corner = 3 }) end
            if up > 0 then g:rect(x, 54-down-up, 13, up, { color = blue, corner = 3 }) end
        end
    end, { key = "hours", transition = "none", frame = { w = "fill" } })
    return ui.vstack { key = "overview", spacing = 10,
        ui.hstack { spacing = 24,
            total("近 24 小时", t.day_sent + t.day_received, "day"),
            total(t.persistent and "总流量" or "总流量 · 未保存", t.sent + t.received, "total"),
        },
        bars,
        ui.hstack { spacing = 12,
            text("24 小时前", "caption", color.secondary), ui.spacer(0),
            direction("Upload", blue, amount(t.day_sent)), direction("Download", mint, amount(t.day_received)),
            ui.spacer(0), text("现在", "caption", color.secondary),
        },
    }
end

local function cumulative(t)
    local sum = t.sent + t.received
    local share = sum > 0 and t.received / sum or 0
    return ui.hstack { key = "cumulative", spacing = 26,
        ui.zstack { frame = { w = 122, h = 122 },
            ui.ring(sum > 0 and 1 or 0, { frame = { w = 118, h = 118 }, width = 10, color = blue }),
            ui.ring(share, { frame = { w = 118, h = 118 }, width = 10, color = mint,
                center = ui.vstack { spacing = 2,
                    text(sum > 0 and math.floor(share * 100 + 0.5) .. "%" or "—", "kpi", color.primary),
                    text("下载占比", "caption", color.secondary),
                } }),
        },
        ui.vstack { align = "start", spacing = 12, frame = { w = "fill" },
            ui.hstack { spacing = 10, direction("Download", mint, "累计下载"),
                text(amount(t.received), "kpi", color.primary, "received", "fill") },
            ui.hstack { spacing = 10, direction("Upload", blue, "累计上传"),
                text(amount(t.sent), "kpi", color.primary, "sent", "fill") },
            text("自 " .. os.date("%Y-%m-%d", t.since) .. " 起 · 仅统计插件运行期间", "caption", color.secondary),
        },
    }
end

local function trend(icon, label, tint, history)
    -- 两个方向分别按最近峰值缩放，上传量很小时也能读出变化。
    local samples, peak = {}, math.max(unpack(history))
    for i, v in ipairs(history) do samples[i] = v / math.max(1, peak) end
    return ui.vstack { frame = { w = "fill" }, spacing = 8, align = "start",
        direction(icon, tint, label),
        text(rate_amount(peak), "kpi", color.primary, icon .. ":peak", "fill"),
        ui.sparkline(samples, { key = icon .. ":trend", transition = "none",
            color = tint, frame = { w = "fill", h = 48 } }),
    }
end

local function utilization(load)
    if not load then return "—" end
    if load == 0 then return "0%" end
    if load < 0.001 then return "<0.1%" end
    return string.format(load < 0.1 and "%.1f%%" or "%.0f%%", load * 100)
end

local function connection(s, preview)
    local row = s.row
    if not row then
        return ui.vstack { key = "connection", spacing = gap.controls, frame = { w = "fill" },
            ui.symbol("History", { size = 28, color = color.secondary }),
            text("流量统计已暂停", "title", color.primary),
            text("联网后自动继续统计，已记录的流量会保留。", "subtitle", color.secondary),
        }
    end

    -- 按实际间隔加权，忽略趋势图左侧补零，保留真实的空闲时段。
    local elapsed, tx, rx, count = 0, 0, 0, 0
    for i, dt in ipairs(s.durations) do
        if dt > 0 then
            elapsed, count = elapsed + dt, count + 1
            tx, rx = tx + s.uploads[i] * dt, rx + s.downloads[i] * dt
        end
    end
    local function average(icon, tint, bytes)
        return ui.hstack { spacing = gap.inline, frame = { w = "fill" },
            ui.symbol(icon, { size = p.size.icon, color = tint }),
            text(elapsed > 0 and rate_amount(bytes / elapsed) or "—", "title", tint, icon .. ":mean"),
        }
    end
    -- 网卡只报告下行链路位速率。瞬时下载按字节计，不能把上传也算进来。
    local link = row and row.link
    local load = link and elapsed > 0 and math.min(1, s.down * 8 / link)
    local title = row.ip:find(":") and "内网 IPv6" or "内网 IPv4"
    return ui.hstack { key = "connection", spacing = 24,
        ui.vstack { spacing = 2,
            ui.gauge(load or 0, { key = "link", frame = { w = 108, h = 108 }, width = 9,
                cap = "round", color = mint,
                center = ui.vstack { spacing = 2,
                    text(utilization(load), "kpi", color.primary, "utilization"),
                    text("下行占用", "subtitle", color.secondary),
                } }),
            text(link and "链路 " .. amount(link, "bps") or "链路速率未知", "subtitle", color.secondary),
        },
        ui.vstack { spacing = 16, align = "start", frame = { w = "fill" },
            ui.vstack { align = "start", spacing = 0,
                ui.hstack { spacing = gap.inline,
                    text(title .. "  ·", "subtitle", color.secondary),
                    text(row.name, "subtitle", color.secondary, "adapter", "fill"),
                    (s.route or preview) and ui.button(ui.symbol("Refresh", { size = p.size.icon }), preview and function() end or refresh,
                        { key = "refresh", accessible_name = "刷新外网信息", loading = s.wan.loading }) or nil,
                },
                address(row.ip, "lan"),
            },
            ui.vstack { spacing = 5, align = "start",
                text(count > 0 and "近 " .. count .. " 次采样均速" or "正在采样…", "subtitle", color.secondary),
                ui.hstack { spacing = gap.columns, average("Upload", blue, tx), average("Download", mint, rx) },
            },
        },
    }
end

local function pages(s, preview)
    if s.detail then
        return compare.pages(s, amount, rate_amount, utilization)
    end
    local list = { key = "pages", overview(s.traffic), cumulative(s.traffic),
        ui.vstack { key = "rates", spacing = gap.columns, align = "start",
            ui.hstack { spacing = 24,
                trend("Upload", "上传峰值", blue, s.uploads),
                trend("Download", "下载峰值", mint, s.downloads),
            },
            text("最近 30 次采样 · 上传与下载分别按峰值缩放", "caption", color.secondary),
        },
        connection(s, preview),
    }
    return ui.pager(list)
end

local function view(s, preview)
    local up, small_up, vertical_up = speed("Upload", s.row and blue or color.tertiary, s.up)
    local down, small_down, vertical_down = speed("Download", s.row and mint or color.tertiary, s.down)
    local compact = small_up and { leading = ui.vstack { frame = { w = "fit" }, spacing = 0, small_up, small_down } }
        or { leading = up, trailing = down }
    compact.vertical = ui.vstack { spacing = 4, vertical_up, vertical_down }
    return {
        compact = compact,
        minimal = ui.symbol("Globe", { key = "network", color = s.row and color.accent or color.tertiary }),
        expanded = s.picker and picker.view(s.picker, selected, saved, actions) or {
            size = s.detail and compare.size(#s.detail.items) or "xl",
            leading = globe,
            center = identity(s, preview),
            trailing = ui.vstack { spacing = gap.controls, up, down },
            bottom = (expanded or preview) and pages(s, preview) or nil,
        },
    }
end

local history = meter.history

-- 计量和发布分开：未发布的最新样本仍是下一次差分的基线。
local function publish()
    act:set(latest or {})
    latest = nil
end

local function rate_changed(a, b)
    if a == b then return false end
    local digits, unit = measure_rate(a)
    local other, suffix = measure_rate(b)
    return digits ~= other or unit ~= suffix
end

local function read(s, reset)
    local route = network.sample() or false
    local row, detail, tx, rx, dt
    local previous = not reset and s
    if #selected == 0 then
        row, detail = route, false
        tx, rx, dt = meter.delta(previous and previous.row, row)
    else
        row, detail, tx, rx, dt = meter.combine(selected, adapters.read(selected), previous and previous.detail)
    end
    local now = os.time()
    local minute = math.floor(now / 60)
    -- 断网也要让过期流量移出 24 小时窗口。
    if not detail and not row and previous and not previous.row and minute == s.minute then return end
    usage.record(now, detail, route, tx, rx)
    local same = route and s and s.route and route.id == s.route.id and route.ip == s.route.ip
    local up, down = dt and tx / dt or 0, dt and rx / dt or 0
    if not same then cancel() end
    return {
        row = row, detail = detail, route = route, wan = query(route, same and s.wan),
        up = up, down = down, traffic = network.traffic(tx, rx), minute = minute,
        uploads = history(dt and s.uploads, up), downloads = history(dt and s.downloads, down),
        durations = history(dt and s.durations, dt or 0),
    }
end

-- 点击一行即切换该卡。面板一直留在岛内，直到点「完成」、恢复自动或收起。
function actions.open()
    act:set { picker = picker.open(selected) }
end
actions.refresh = actions.open

local function apply(cards, done)
    local changed = not meter.same_selection(selected, cards)
    selected = cards
    saved = choice.save(cards)
    if changed then
        latest = read(latest or act.state, true)
    end
    latest = latest or {}
    if done and saved then latest.picker = false end
    publish()
end
function actions.toggle(card) apply(picker.toggle(selected, card), false) end
function actions.automatic() apply({}, true) end
function actions.done()
    act:set { picker = false }
end

local function sample()
    local value = read(latest or act.state)
    if not value then return end
    latest = value
    -- 精简态只有连接图标；紧凑态以屏幕上的单位和精度判重，展开后仍逐次更新趋势图。
    local shown = act.state
    if expanded or (presentation and ((not value.row) ~= (not shown.row)
        or presentation == "compact" and (rate_changed(value.up, shown.up) or rate_changed(value.down, shown.down)))) then
        publish()
    end
end

island.preview(function(request)
    if request.kind == "activity" and request.channel == "speed" then
        local uploads, downloads, durations = {}, {}, {}
        local t = { hours = {}, day_sent = 0, day_received = 0, persistent = true,
            since = os.time { year = 2026, month = 8, day = 12 }, sent = 28600000000, received = 168000000000 }
        for i, mb in ipairs({ 62, 32, 24, 68, 186, 312, 123, 245, 450, 332, 176, 86,
                              165, 324, 506, 374, 625, 272, 92, 216, 386, 442, 186, 257 }) do
            local tx, rx = (i % 4 + 1) * mb * 90000, mb * 1000000
            t.hours[i] = { sent = tx, received = rx }
            t.day_sent, t.day_received = t.day_sent + tx, t.day_received + rx
        end
        for i = 1, 30 do
            uploads[i], downloads[i] = (i * 7) % 17 * 65000, (i * i) % 23 * 550000
            durations[i] = 1
        end
        uploads[30], downloads[30] = 680000, 8400000
        -- 设置页预览只使用示例名称、地址和计数，预览不枚举本机接口。
        local demo = { name = "以太网", ip = "192.0.2.18", link = 1000000000 }
        local cards = selected
        local detail
        if #cards > 0 then
            detail = { online = #cards, items = {} }
            for i = 1, #cards do
                detail.items[i] = {
                    name = i == 1 and demo.name or "WLAN " .. (i - 1), status = "在线",
                    ip = "192.0.2." .. (17 + i % 230), up = 680000 / #cards, down = 8400000 / #cards,
                    link = demo.link, mean_up = 420000 / #cards, mean_down = 5500000 / #cards,
                    traffic = { since = t.since, sent = t.sent / #cards, received = t.received / #cards,
                        day_sent = t.day_sent / #cards, day_received = t.day_received / #cards, hours = t.hours,
                        persistent = true },
                    uploads = {}, downloads = {},
                }
                for j = 1, 30 do
                    detail.items[i].uploads[j] = uploads[j] / #cards
                    detail.items[i].downloads[j] = downloads[j] / #cards
                end
            end
        end
        return { accent = color.accent, view = view({
            row = demo, route = demo, detail = detail,
            wan = { ip = "203.0.113.42", country = "新加坡" },
            up = 680000, down = 8400000, traffic = t,
            uploads = uploads, downloads = downloads, durations = durations,
        }, true) }
    end
end)

act = island.activity {
    id = "speed", channel = "speed", priority = 20, accent = color.accent, view = view,
    state = read(nil),
}
-- 即使暂时不可见也按秒计量，避免把隐藏期间的切网误算成流量。
local tick = island.every(1000, sample)
island.on("presentation", function(id, mode)
    if id ~= "speed" or presentation == mode then return end
    local was_expanded = expanded
    presentation, expanded = mode, mode == "expanded"
    if expanded or was_expanded then
        local row = (latest or act.state).route
        latest = latest or {}
        latest.picker = false
        latest.wan = query(row)
        publish()
    elseif mode and latest then
        publish()
    end
end)
island.on("settings", publish)
island.on("unload", function()
    tick:cancel()
    cancel()
    network.traffic(0, 0, true)
    usage.flush()
    act:finish()
end)
