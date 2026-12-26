--[[
==IslandPlugin==
@id          resources
@name        资源占用
@description 查看 CPU、GPU、内存和磁盘负载、各逻辑处理器频率及高占用进程
@version     0.2.7
@author      NodeLane
@api         1
@min_host    0.4.2
@icon        resources.store/icon.png
@tags        系统 CPU GPU 内存 磁盘
==/IslandPlugin==

==Settings==
[style]
type = "select"
label = "紧凑样式"
default = "rings"
options = [
    { value = "rings", label = "圆环" },
    { value = "percent", label = "圆环和百分比" },
]

[cpu]
type = "toggle"
label = "CPU"
default = true

[gpu]
type = "toggle"
label = "GPU"
description = "显示最忙的 GPU 引擎的使用率。"
default = true

[memory]
type = "toggle"
label = "内存"
default = true

[disk]
type = "toggle"
label = "磁盘"
description = "显示所有物理磁盘的平均活动时间占比。"
default = true
==/Settings==

==Channels==
[usage]
label = "资源占用"
description = "可见时每秒刷新已开启的读数。隐藏或关闭全部项目后停止采样。"
kind = "activity"
resident = "always"
==/Channels==
]]
local resources = require "island.resources"
local p = require "island.presentation"
local ui, cfg, color = island.ui, island.settings, p.color
local act, sampler, tick
local visible, expanded, idle_pages = false, false, nil
local order = { "cpu", "gpu", "memory", "disk" }
local labels = { cpu = "CPU", gpu = "GPU", memory = "内存", disk = "磁盘" }
local letters = { cpu = "C", gpu = "G", memory = "M", disk = "D" }
local palette = { cpu = "#55C9FF", gpu = "#B69AFF", memory = "#FF739B", disk = "#FFB54C" }

local function enabled()
    local items = {}
    for _, id in ipairs(order) do
        if cfg[id] then items[#items + 1] = id end
    end
    return items
end

local function tint(v)
    if not v then return color.tertiary end
    if v >= 0.85 then return color.destructive end
    if v >= 0.60 then return color.warning end
    return color.positive
end

local function text(value, style, tint, key, width)
    return ui.text(value or "—", { style = style, key = key, transition = "none",
        frame = width and { w = width }, color = value and (tint or color.primary) or color.tertiary })
end

local function percent(v)
    return v and math.floor(v * 100 + 0.5) .. "%"
end

local function meters(s)
    local numbered = s.style == "percent"
    local function row()
        return { spacing = numbered and p.gap.controls or p.gap.inline, frame = { w = "fit" } }
    end
    local left, right, column = row(), nil, { spacing = 4 }
    local peak, highest = nil, -1
    for i, id in ipairs(s.items) do
        local v = s.data[id]
        local accent = tint(v)
        -- 横竖排共用同一枚环；Minimal 取最忙的一项，全部不可用时保留首项。
        local item = ui.ring(v or 0, { key = id, color = accent, cap = "round",
            center = text(letters[id], "caption", accent) })
        column[i] = item
        if not peak or (v or -1) > highest then peak, highest = item, v or -1 end
        if numbered then
            -- 每侧最多两组，2 × (22 + 6 + 34) + 8 = 132 DIP。
            if i == 3 then right = row() end
            item = ui.hstack { spacing = p.gap.inline, item,
                text(percent(v), "caption", color.primary, id .. ":pct", 34),
            }
        end
        local slot = right or left
        slot[#slot + 1] = item
    end
    return { leading = ui.hstack(left), trailing = right and ui.hstack(right),
        vertical = ui.vstack(column) }, peak
end

local function elapsed(seconds)
    if not seconds then return end
    local days, hours = math.floor(seconds / 86400), math.floor(seconds / 3600) % 24
    local minutes = math.floor(seconds / 60) % 60
    if days > 0 then return string.format("%d天 %02d:%02d", days, hours, minutes) end
    return string.format("%02d:%02d:%02d", hours, minutes, seconds % 60)
end

local function bytes(n, speed)
    if not n then return end
    local unit = "B"
    for _, next_unit in ipairs({ "KiB", "MiB", "GiB", "TiB" }) do
        if n < 1024 then break end
        n, unit = n / 1024, next_unit
    end
    return string.format((unit == "B" or n >= 100) and "%.0f %s" or "%.1f %s", n, unit)
        .. (speed and "/s" or "")
end

local function watts(value)
    return value and string.format("%.1f W", value)
end

local function frequency(mhz)
    return mhz and string.format("%.2f GHz", mhz / 1000)
end

local function summary(s)
    local rings, row = {}, { spacing = 6, frame = { w = "fill" } }
    -- 紧凑态用颜色预警，展开后四环由外到内与右侧同色图例一一对应。
    for i, id in ipairs(s.items) do
        local side, v = 64 - (i - 1) * 14, s.data[id]
        local accent = v and palette[id] or color.tertiary
        rings[i] = ui.ring(v or 0, { key = id, frame = { w = side, h = side }, width = 5,
            cap = "round", color = accent })
        row[i] = ui.vstack { spacing = 5, frame = { w = "fill" },
            text(labels[id], "subtitle", accent),
            text(percent(v), "title", color.primary, id .. ":pct"),
        }
    end
    return ui.zstack(rings), ui.hstack(row)
end

local function heading(label, accent)
    return text(label, "title", accent)
end

local function kpi(value)
    return text(value, "kpi", color.primary, nil, "fill")
end

local function top(items, id)
    local cpu = id == "cpu"
    local rows = { spacing = 10, align = "start", frame = { w = "fill" },
        heading(cpu and "CPU 占用最高" or "私有工作集最高", color.secondary) }
    if not items or #items == 0 then
        rows[2] = text("暂无进程读数", "subtitle", color.tertiary)
    else
        -- 短条表示榜内相对大小，右侧始终给出整机占比或实际字节数。
        local peak = items[1].usage or items[1].bytes
        for i, item in ipairs(items) do
            local value = item.usage or item.bytes
            rows[i + 1] = ui.vstack { spacing = 4,
                ui.hstack { spacing = 6,
                    text(item.name, "subtitle", color.primary, nil, "fill"),
                    text(cpu and percent(value) or bytes(value), "metric", color.secondary),
                },
                ui.progress(peak > 0 and value / peak or 0, { frame = { h = 3 }, color = palette[id] }),
            }
        end
    end
    return ui.vstack(rows)
end

local function load_graph(cores)
    -- 多处理器组按连续区间取峰值；逐项数值在明细里可完整查看。
    if not cores or #cores == 0 then
        return text("暂无逻辑处理器读数", "subtitle", color.tertiary)
    end
    -- 首次采样可能只有请求频率，缺失的占用率不等于空闲。
    local measured = false
    local graph = ui.canvas(200, 36, function(g)
        local n = math.min(#cores, 40)
        local stride = 200 / n
        local fill = g:linear_gradient(0, 36, 0, 0, {{0, "#0A84FF"}, {1, "#64FFDB"}})
        for i = 1, n do
            local peak = 0
            for j = math.floor((i - 1) * #cores / n) + 1, math.floor(i * #cores / n) do
                local usage = cores[j].usage
                if usage then measured = true; peak = math.max(peak, usage) end
            end
            local x, w = (i - 1) * stride, stride * 0.72
            g:rect(x, 0, w, 36, { corner = 3, color = color.surface })
            if peak > 0 then g:rect(x, 36 * (1 - peak), w, 36 * peak, { corner = 3, color = fill }) end
        end
    end, { frame = { w = "fill" } })
    return measured and graph or text("正在采样占用率…", "subtitle", color.secondary)
end

local function show(group)
    return function() act:set { group = group } end
end

local function core_row(core)
    return ui.hstack { spacing = 6, frame = { w = "fill" },
        text(core.id, "caption", color.secondary, nil, 40),
        ui.progress(core.usage or 0, { color = palette.cpu }),
        text(percent(core.usage), "metric", color.primary, nil, 37),
        text(frequency(core.mhz or core.requested_mhz), "metric",
            core.mhz and color.primary or color.warning, nil, 68),
    }
end

local function core_details(cores, group)
    -- 每组两列三行，处理器数变化时夹到最后一组，不改变外层分页器的页码。
    local count = math.ceil(#cores / 6)
    group = math.min(group, count)
    local rows = { key = "cpu:page", spacing = 12, align = "start" }
    local requested = false
    for i = (group - 1) * 6 + 1, math.min(group * 6, #cores), 2 do
        local a, b = cores[i], cores[i + 1]
        requested = requested or a.requested_mhz or (b and b.requested_mhz)
        rows[#rows + 1] = ui.hstack { spacing = 24,
            core_row(a), b and core_row(b) or ui.spacer(0) }
    end
    rows[#rows + 1] = ui.hstack { spacing = 8,
        ui.button(ui.symbol("ChevronLeft", { size = 16 }), show(0),
            { key = "back", accessible_name = "返回 CPU 概览" }),
        text(requested and "组,编号 · 橙色为请求频率" or "组,编号 · 占用与实际频率", "caption", color.secondary, nil, "fill"),
        text(group .. " / " .. count, "metric", color.primary),
        ui.button(ui.symbol("ChevronUp", { size = 16 }), group > 1 and show(group - 1) or nil,
            { key = "prev", disabled = group == 1, accessible_name = "上一组逻辑处理器" }),
        ui.button(ui.symbol("ChevronDown", { size = 16 }), group < count and show(group + 1) or nil,
            { key = "next", disabled = group == count, accessible_name = "下一组逻辑处理器" }),
    }
    return ui.vstack(rows)
end

local function cpu(s)
    local d = s.data
    local ready = d.cores and #d.cores > 0
    if ready and s.group > 0 then return core_details(d.cores, s.group) end
    local title = d.requested_mhz and "CPU · 请求频率" or "CPU · 实际频率"
    return ui.hstack { key = "cpu:page", spacing = 28,
        ui.vstack { align = "start", spacing = 6, frame = { w = "fill" },
            heading(title, palette.cpu),
            ui.hstack { spacing = 4, kpi(frequency(d.cpu_mhz or d.requested_mhz)),
                d.cpu_watts and text(watts(d.cpu_watts), "metric", color.secondary) },
            load_graph(d.cores),
            ui.button(ui.hstack { spacing = 6,
                text(d.processors and d.processors .. " 个逻辑处理器" or "逻辑处理器", "label", color.primary),
                ui.symbol("ChevronRight", { size = 12 }) }, ready and show(1) or nil,
                { key = "cores", disabled = not ready, accessible_name = "查看各逻辑处理器频率和占用",
                    frame = { w = "fill" } }),
        },
        top(d.cpu_top, "cpu"),
    }
end

local function trend(title, tint, value, history, scale)
    local samples = {}
    if history and #history > 1 then
        local peak = scale or math.max(1, unpack(history))
        for i, n in ipairs(history) do samples[i] = n / peak end
    end
    return ui.vstack { spacing = 10, align = "start", frame = { w = "fill" },
        heading(title, tint), kpi(value),
        #samples > 0 and ui.sparkline(samples, { frame = { w = "fill", h = 46 }, color = tint })
            or text(value and "正在采样…" or "暂无读数", "subtitle", color.tertiary),
    }
end

local function gpu(s)
    local d = s.data
    local a, b = d.gpu_dedicated, d.gpu_shared
    return ui.hstack { key = "gpu:page", spacing = 28,
        trend("GPU · 最忙引擎", palette.gpu, percent(d.gpu), s.gpu, 1),
        ui.vstack { spacing = 12, frame = { w = "fill" }, align = "start",
            heading("显存构成", color.secondary),
            ui.progress(a and b and a + b > 0 and a / (a + b) or 0, {
                color = palette.gpu, track = a and b and a + b > 0 and palette.cpu or color.surface,
                frame = { h = 10 } }),
            ui.hstack { text("专用显存", "subtitle", palette.gpu, nil, "fill"), text(bytes(a), "metric") },
            ui.hstack { text("共享显存", "subtitle", palette.cpu, nil, "fill"), text(bytes(b), "metric") },
        },
    }
end

local function memory(s)
    local d = s.data
    local free = d.memory_total and d.memory_used and d.memory_total - d.memory_used
    return ui.hstack { key = "memory:page", spacing = 28,
        ui.vstack { spacing = 12, frame = { w = "fill" }, align = "start",
            heading("内存 · 已用", palette.memory), kpi(bytes(d.memory_used)),
            ui.progress(d.memory or 0, { color = palette.memory, segments = 20, frame = { h = 14 } }),
            text(free and "可用 " .. bytes(free) .. "  /  共 " .. bytes(d.memory_total), "subtitle", color.secondary),
        },
        top(d.memory_top, "memory"),
    }
end

local function disk(s)
    return ui.hstack { key = "disk:page", spacing = 28,
        trend("磁盘 · 读取", palette.disk, bytes(s.data.disk_read, true), s.disk_read),
        trend("磁盘 · 写入", palette.cpu, bytes(s.data.disk_write, true), s.disk_write),
    }
end

local function system(d)
    local function stat(icon, label, value, tint)
        return ui.vstack { spacing = 8, align = "start", frame = { w = "fill" },
            ui.symbol(icon, { color = tint, size = 22 }), heading(label, color.secondary), kpi(value) }
    end
    return ui.hstack { key = "system", spacing = 18,
        stat("Clock", "开机时间", d.boot_time and os.date("%m-%d %H:%M", d.boot_time), palette.cpu),
        stat("BatteryCharging", "硬件功率计", watts(d.meter_watts), palette.disk),
        d.battery_watts and stat("Battery", "电池放电", watts(d.battery_watts), palette.memory),
    }
end

local builders = { cpu = cpu, gpu = gpu, memory = memory, disk = disk }
local function pages(s)
    local pages = { key = "pages", open_from = {} }
    for i, id in ipairs(s.items) do
        pages[i] = builders[id](s)
        pages.open_from[id] = id .. ":page"
        if s.style == "percent" then pages.open_from[id .. ":pct"] = id .. ":page" end
    end
    pages[#pages + 1] = system(s.data)
    return ui.pager(pages)
end

local function view(s, preview)
    local compact, minimal = meters(s)
    local rings, legend = summary(s)
    -- 单击圆环时宿主先按 open_from 定位，再通知展开。收起期间只复用无读数的分页骨架，
    -- 保留首帧目标页与实时概览，不为不可见的趋势图、进程榜逐秒建树。
    local bottom
    if expanded or preview then
        bottom = pages(s)
    else
        idle_pages = idle_pages or pages { items = s.items, style = s.style, group = 0, data = {
            processors = s.data.processors, boot_time = s.data.boot_time } }
        bottom = idle_pages
    end
    return {
        compact = compact, minimal = minimal,
        expanded = {
            size = "xl",
            leading = rings,
            center = legend,
            trailing = ui.vstack { spacing = p.gap.inline, align = "end", frame = { w = 88 },
                text("已运行", "subtitle", color.secondary),
                text(elapsed(s.data.uptime), "metric", color.primary, "uptime"),
            },
            bottom = bottom,
        },
    }
end

local function stop()
    if tick then tick:cancel(); tick = nil end
    if sampler then sampler:close(); sampler = nil end
end

local function sample()
    -- 缺失的字段必须随整份快照一起移除，避免计数器重置后继续显示旧值。
    local data = sampler:sample(expanded)
    local state, patch = act.state, { data = data }
    for _, key in ipairs({ "gpu", "disk_read", "disk_write" }) do
        local values = state[key] or {}
        if data[key] then
            if #values == 30 then table.remove(values, 1) end
            values[#values + 1] = data[key]
            patch[key] = values
        else
            patch[key] = false
        end
    end
    act:set(patch)
end

-- 首次发布只提供布局，让宿主决定是否呈现。每次重新可见都建新基线，
-- 避免把隐藏期间的平均负载当成当前一秒的读数。
local function start()
    if not visible then return {} end
    sampler = resources.open { cpu = cfg.cpu, gpu = cfg.gpu, memory = cfg.memory,
        disk = cfg.disk, defer_details = true }
    local data = sampler:sample(false)
    tick = island.every(1000, sample)
    return data
end

local function configure(settings)
    cfg = settings
    idle_pages = nil
    local items = enabled()
    if act and table.concat(items) == table.concat(act.state.items) then
        act:set { style = cfg.style }
        return
    end
    stop()
    if #items == 0 then
        if act then act:finish(); act = nil end
        return
    end
    local state = { items = items, style = cfg.style, data = start(),
        group = 0, gpu = false, disk_read = false, disk_write = false }
    if act then
        act:set(state)
    else
        act = island.activity {
            id = "usage", channel = "usage", priority = 20, accent = color.accent,
            state = state, view = view,
        }
    end
end

island.on("presentation", function(id, mode)
    if id ~= "usage" then return end
    local was_expanded = expanded
    expanded = mode == "expanded"
    if visible ~= (mode ~= nil) then
        visible = mode ~= nil
        -- 关闭全部读数期间仍记录宿主的呈现，快速重开可能合并 End 与下一次发布。
        if not act then return end
        stop()
        idle_pages = nil
        act:set { data = start(), group = 0, gpu = false, disk_read = false, disk_write = false }
    elseif act and expanded ~= was_expanded then
        -- 先用最近一次总览和历史填入目标页；按原一秒节拍预热详情，不插入短间隔的差分。
        if expanded then act:set {} else act:set { group = 0 } end
    end
end)
island.on("settings", configure)
island.on("unload", stop)
configure(cfg)
island.preview(function(request)
    if request.kind ~= "activity" or request.channel ~= "usage" then return end
    local items = enabled()
    local example = {
        cpu = 0.32, gpu = 0.86, memory = 0.625, disk = 0.08, processors = 16,
        cpu_mhz = 4200, cpu_watts = 56.8, gpu_dedicated = 3.5 * 2^30, gpu_shared = 384 * 2^20,
        memory_used = 20 * 2^30, memory_total = 32 * 2^30, disk_read = 24 * 2^20, disk_write = 5 * 2^20,
        uptime = 31563, boot_time = os.time { year = 2026, month = 8, day = 12, hour = 9, min = 16 },
        meter_watts = 112.4, cores = {},
        cpu_top = { { name = "剪辑工作室", usage = 0.154 }, { name = "浏览器", usage = 0.082 },
            { name = "桌面窗口管理器", usage = 0.031 } },
        memory_top = { { name = "浏览器", bytes = 4.6 * 2^30 }, { name = "剪辑工作室", bytes = 2.8 * 2^30 },
            { name = "文件资源管理器", bytes = 768 * 2^20 } },
    }
    for i, v in ipairs({ 22, 45, 12, 28, 55, 83, 38, 52, 24, 12, 32, 16, 19, 40, 21, 13 }) do
        example.cores[i] = { id = "0," .. (i - 1), mhz = 3800 + (i % 5) * 180, usage = v / 100 }
    end
    return { view = view({ items = #items > 0 and items or order, data = example, style = cfg.style, group = 0,
        gpu = { .25, .32, .48, .41, .28, .32, .34, .62, .76, .58, .65, .83, .77, .86 },
        disk_read = { 1, 3, 12, 8, 32, 22, 18, 5, 6, 15, 26, 20, 16, 24 },
        disk_write = { 8, 6, 14, 7, 6, 9, 2, 3, 4, 2, 9, 8, 6, 5 } }, true),
        accent = color.accent }
end)
