local ui, p = island.ui, island.prefs
local accent, muted, warm, blue = "#52E0BB", "#ADC0C4", "#FFBD72", "#73BEFF"
local view = { accent = accent }

-- 两个入口共用同一组能力和电源依赖。独立分区的温度不能跟随另一侧开关。
local switches = { { "power", "电源" }, { "leftPower", "左侧电源" }, { "rightPower", "右侧电源" } }
local adjustments = {
    { "brightness", "亮度", "%" }, { "colorTemperature", "色温", " K" },
    { "targetTemperature", "目标温度", " °C" }, { "targetHumidity", "目标湿度", "%" },
    { "leftTemperature", "左侧", " °C", "leftPower" }, { "rightTemperature", "右侧", " °C", "rightPower" },
    { "upperTemperature", "上部", " °C" }, { "lowerTemperature", "下部", " °C" },
    { "footTemperature", "脚部", " °C" }, { "backTemperature", "背部", " °C" },
    { "speed", "风速", " 档" },
}
local readings = {
    { "temperature", "温度", " °C" }, { "humidity", "湿度", "%" },
    { "pm25", "PM2.5", " μg/m³" }, { "co2", "CO₂", " ppm" },
    { "position", "开合度", "%" }, { "water", "水位", "%" }, { "battery", "电量", "%" },
}
local names = {
    Auto = "自动", Low = "低", Medium = "中", High = "高", Silent = "静音",
    Idle = "空闲", Busy = "运行中", Off = "关机", Standby = "待机", Pause = "暂停",
    Paused = "暂停", Sweeping = "清扫中", Charging = "充电中", Error = "故障",
    ["No One"] = "无人", ["Has One"] = "有人", Moving = "移动中", Static = "静止",
}
local function choice(item)
    local label = item.label or ""
    return names[label] or (label == "" and tostring(item.value) or label:gsub("^Level%s*(%d+)$", "%1 档"))
end

-- 缩写中的 B 是字节、b 是位；无单位时不猜测速结果。
local units = {
    ["B/s"] = 1, Bps = 1, ["KB/s"] = 1e3, ["kB/s"] = 1e3, KBps = 1e3, kBps = 1e3,
    ["MB/s"] = 1e6, MBps = 1e6, ["GB/s"] = 1e9, GBps = 1e9,
    ["KiB/s"] = 1024, ["MiB/s"] = 1024^2, ["GiB/s"] = 1024^3,
    ["byte/s"] = 1, ["bytes/s"] = 1, ["kbyte/s"] = 1e3, ["mbyte/s"] = 1e6, ["gbyte/s"] = 1e9,
    ["b/s"] = 1/8, ["bit/s"] = 1/8, bps = 1/8, ["kb/s"] = 125, ["kbit/s"] = 125, kbps = 125,
    ["mb/s"] = 125000, ["mbit/s"] = 125000, mbps = 125000,
    ["gb/s"] = 125000000, ["gbit/s"] = 125000000, gbps = 125000000,
}
local function speed(rate)
    if not rate or not rate.unit then return "—" end
    local unit = rate.unit:gsub("%s*/%s*[sS]$", "/s")
    local factor = units[unit] or units[unit:lower()]
    if not factor then return "—" end
    local v = rate.value * factor
    for _, suffix in ipairs { "B/s", "KB/s", "MB/s", "GB/s" } do
        if v < 1000 or suffix == "GB/s" then
            return (v > 0 and v < 0.1 and "<0.1" or string.format(v < 10 and "%.1f" or "%.0f", v)) .. " " .. suffix
        end
        v = v / 1000
    end
end

local function metrics(card)
    local list = {}
    local r = card and card.router
    if r then
        list = { { "↓ 下载", speed(r.download), blue }, { "↑ 上传", speed(r.upload), accent } }
        if r.connectedDeviceCount then list[3] = { "已连接", r.connectedDeviceCount .. " 台" } end
    elseif card then
        for _, item in ipairs(readings) do
            local f = card[item[1]]
            if f then list[#list + 1] = { item[2], f.label and choice(f) or f.value .. item[3] } end
        end
    end
    return list
end

local function status(d, c, values)
    if not d.online then return "离线" end
    if d.readonly then return "只读" end
    if not c then return "等待读取" end
    if c.router then
        return (c.router.network == "ok" and "网络正常" or "路由器在线") .. (c.router.wifi7 and " · Wi-Fi 7" or "")
    end
    if c.locked then return "远程控制已锁定" end
    if c.power then return c.power.value and "已开启" or "已关闭" end
    if c.contact then return c.contact.value and "已关闭" or "已打开" end
    if c.occupied then return c.occupied.value and "有人" or "无人" end
    if c.state then return choice(c.state) end
    if c.leftPower or c.rightPower then return "分区控制" end
    if #values > 0 then return "在线" end
    return c.supported and "暂无实时读数" or "在线 · 暂无适配"
end

local function controls(card, add)
    if not card then return end
    for _, spec in ipairs(switches) do
        local f = card[spec[1]]
        if f then add(spec[1], spec[2], f) end
    end
    for _, spec in ipairs(adjustments) do
        local f, power = card[spec[1]], card[spec[4]] or card.power
        if f and power and power.value then add(spec[1], spec[2], f, spec[3]) end
    end
end

function view.preference(d, card, change, busy)
    local values = metrics(card)
    local parts = { status(d, card, values) }
    for _, item in ipairs(values) do parts[#parts + 1] = item[1] .. " " .. item[2] end
    local rows = { p.row { title = d.room, description = table.concat(parts, "  ·  ") } }
    controls(card, function(key, label, f, unit)
        local opts = { id = key, label = label, value = f.value,
            on_change = function(value) change(d.id, key, value) end }
        local row
        if not f.writable then
            row = p.row { title = label, description = unit and (f.label and choice(f) or f.value .. unit)
                or (f.value and "开" or "关") }
        elseif not unit then row = p.toggle(opts)
        elseif f.choices then
            opts.options = {}
            for i, v in ipairs(f.choices) do opts.options[i] = { label = choice(v), value = v.value } end
            row = p.select(opts)
        else
            opts.min, opts.max, opts.step = unpack(f.range)
            opts.unit = unit
            row = p.slider(opts)
        end
        rows[#rows + 1] = row
    end)
    return p.card { id = "device:" .. d.id, title = d.name, disabled = busy ~= nil, children = rows }
end

local function adjust(id, label, f, unit, color, send, disabled)
    local row = { spacing = 10, ui.text(label, { color = muted }) }
    local opts = { key = id, color = color }
    if disabled then
        row[2], row[3] = ui.spacer(), ui.text(f.label and choice(f) or f.value .. unit)
    elseif f.choices and #f.choices <= 4 then
        opts.frame = { w = "fill" }
        for i, v in ipairs(f.choices) do opts[i] = { key = tostring(v.value), label = choice(v) } end
        row[2] = ui.segmented(tostring(f.value), function(key) send(tonumber(key)) end, opts)
    elseif f.range and (unit == " °C" or unit == " 档" and f.range[2] <= 10) then
        opts.min, opts.max, opts.step = unpack(f.range)
        opts.frame = { w = "fill", max_w = 210 }
        -- MIoT 允许浮点回报有微小误差，宿主要求读数精确落在十进制刻度上。
        local tick = math.floor(f.value * 10 + 0.5) / 10
        row[2], row[3] = ui.stepper(tick, send, opts), ui.text(unit)
    else
        -- 只在松手时提交一次。枚举按选项序号定位，不能把序号当作实际档位。
        local min, max, step, value = 1, 1, 1, f.value
        if f.choices then
            max = #f.choices
            for i, v in ipairs(f.choices) do if v.value == value then value = i; break end end
        else min, max, step = unpack(f.range) end
        row[2] = ui.slider((value - min) / (max - min), function(v)
            local n = min + math.floor(v * (max - min) / step + 0.5) * step
            send(f.choices and f.choices[n].value or n)
        end, opts)
        row[3] = ui.text(f.label and choice(f) or value .. unit, { style = "metric", color = color })
    end
    if label == "" then table.remove(row, 1) end
    return ui.hstack(row)
end

local glyphs = {}
local function badge(d, photo)
    local kind = d.glyph or "device"
    local color = (kind == "light" or kind == "living") and warm
        or (kind == "router" or kind == "air-conditioner" or kind == "fan") and blue or accent
    local image = photo and photo.image
    if not image and not glyphs[kind] then
        glyphs[kind] = ui.image("mijia.store/icons/" .. kind .. ".png", { size = 29, fit = "contain" })
    end
    return ui.zstack { shrink = false, ui.canvas(40, 40, function(g)
        g:rect(0, 0, 40, 40, { corner = 10, color = image and "#F3F6F7" or color .. "38" })
    end), image or glyphs[kind] }, color
end

local function device(d, card, busy, change, height, photo)
    local c = card or {}
    local values = metrics(c)
    local icon, color = badge(d, photo)
    local header = { spacing = 12, icon,
        ui.vstack { align = "start", spacing = 4, frame = { w = "fill" },
            ui.text(d.name, { style = "title" }),
            ui.text(d.room .. " · " .. status(d, card, values), { style = "caption", color = c.locked and warm or muted }),
        } }
    local rows = { key = "device:" .. d.id, spacing = math.min(20, 8 + (height - 240) / 6) }
    local buttons = { spacing = 10 }
    controls(card, function(key, label, f, unit)
        local id = key .. ":" .. d.id
        local function send(v) change(d.id, key, v) end
        local disabled = busy or not f.writable
        if unit then
            rows[#rows + 1] = adjust(id, label, f, unit, color, send, disabled)
        else
            local toggle = disabled and ui.text(f.value and "开" or "关", { color = muted })
                or ui.toggle(f.value, send, { key = id, color = color })
            if key == "power" then header[3] = toggle
            else
                buttons[#buttons + 1] = ui.text(key == "leftPower" and "左" or "右", { style = "caption" })
                buttons[#buttons + 1] = toggle
            end
        end
    end)
    if #buttons > 0 then header[3] = ui.hstack(buttons) end
    if #values > 0 then
        if #rows > 0 or #values > 3 then
            local parts = {}
            for i, v in ipairs(values) do parts[i] = v[1] .. " " .. v[2] end
            table.insert(rows, 1, ui.text(table.concat(parts, "    "), { style = "caption", color = muted,
                scroll = { mode = "bounce", delay_ms = 800, end_delay_ms = 800 } }))
        else
            local strip = { spacing = 8 }
            for i, v in ipairs(values) do
                strip[i] = ui.vstack { spacing = 5, frame = { w = "fill" },
                    ui.text(v[2], { style = "metric", color = v[3] or color }),
                    ui.text(v[1], { style = "caption", color = muted }) }
            end
            rows[1] = ui.hstack(strip)
        end
    end
    table.insert(rows, 1, ui.hstack(header))
    return ui.vstack(rows)
end

local function summary(d, card, values)
    local state = status(d, card, values)
    if not card or card.locked or not d.online or d.readonly then return state end
    local parts = {}
    if card.contact or card.occupied or card.state then parts[1] = state end
    controls(card, function(key, label, f, unit)
        if unit and #parts < 2 then
            local zone = key:find("Temperature") and key ~= "targetTemperature" and key ~= "colorTemperature"
            parts[#parts + 1] = (zone and label or "") .. (f.label and choice(f) or f.value .. unit)
        end
    end)
    for i, v in ipairs(values) do
        if #parts >= 2 then break end
        local prefix = card.router and (i == 1 and "↓ " or "↑ ") or v[1] .. " "
        parts[#parts + 1] = prefix .. v[2]
    end
    return #parts > 0 and table.concat(parts, "  ·  ") or state
end

local function tile(s, d, width, height, page, change, show)
    local c = s.cards[d.id]
    local values, power = metrics(c), c and c.power
    local roomy = height >= 100
    local small = width < 210
    local image, color = badge(d, s.photos[d.id])
    local on = d.online and (not power or power.value)
    if not on then color = muted end
    local pad = small and 8 or 12
    local info = { align = "start", spacing = 4, frame = { w = "fill" },
        ui.text(d.name, { style = small and "label" or "title", scroll = { mode = "bounce", delay_ms = 900 } }),
        ui.text(roomy and d.room or summary(d, c, values), { style = "caption", color = roomy and muted or color }),
    }
    local quick = power and power.writable and not s.busy
    local content = ui.hstack { spacing = small and 6 or 10, frame = { w = "fill" }, image, ui.vstack(info),
        not quick and not small and ui.symbol("ChevronRight", { size = 13, color = muted }) or nil }
    local header = { spacing = 4, frame = { w = "fill" },
        ui.button(content, function() show(d.id, page) end, { key = "details:" .. d.id,
            frame = { w = "fill", h = 44 }, accent = "#00000000",
            accessible_name = d.room .. " " .. d.name .. "，查看详情" }) }
    if quick then
        header[2] = ui.toggle(power.value, function(v) change(d.id, "power", v) end,
            { key = "quick:" .. d.id, color = color })
    end
    local rows = { spacing = math.min(16, height * 0.09), frame = { w = "fill" }, padding = { x = pad },
        ui.hstack(header) }
    if roomy then
        if c and power and power.value and c.brightness and c.brightness.writable and not s.busy then
            rows[2] = adjust("brightness:" .. d.id, "", c.brightness, "%", color,
                function(v) change(d.id, "brightness", v) end)
        else
            rows[2] = ui.text(summary(d, c, values), { style = "caption", color = c and c.locked and warm or color,
                scroll = { mode = "bounce", delay_ms = 800, end_delay_ms = 800 } })
        end
    end
    return ui.zstack { key = "tile:" .. d.id, frame = { w = "fill", h = height },
        ui.canvas(width, height, function(g)
            local tint = g:linear_gradient(0, 0, width, height, { { 0, color .. (on and "24" or "10") }, { 1, "#FFFFFF0D" } })
            g:rect(0, 0, width, height, { corner = 16, color = tint })
        end, { frame = { w = "fill", h = height } }), ui.vstack(rows) }
end

local function grid(s, change, show)
    -- L 档横向留白 40，纵向留白 36 + 顶栏 40 + 间隔 14。最窄也保留两列，按整组翻页。
    local n, w, h, gap = #s.pins, s.width - 40, s.height - 90, 10
    local cols = math.min(n, math.max(2, math.floor((w + gap) / 210)))
    local rows = math.min(math.ceil(n / cols), math.max(2, math.floor((h + gap) / 106)))
    local width = (w + gap) / cols - gap
    local height = math.min(156, (h + gap) / rows - gap)
    local count = math.ceil(n / (cols * rows))
    local pages = { key = "grid", initial_page = math.min(s.page or 1, count) }
    local index = 1
    for page = 1, count do
        local group = { key = "group:" .. page, spacing = gap, frame = { w = "fill" } }
        -- 平分尾组，避免仅剩一台设备占据整屏。
        local last = index + math.ceil((n - index + 1) / (count - page + 1)) - 1
        while index <= last do
            local line = { spacing = gap, frame = { w = "fill" } }
            for col = 1, cols do
                if index <= last then
                    line[col] = tile(s, s.pins[index], width, height, page, change, show)
                    index = index + 1
                else
                    line[col] = ui.spacer()
                end
            end
            group[#group + 1] = ui.hstack(line)
        end
        pages[page] = ui.vstack(group)
    end
    return ui.pager(pages)
end

function view.island(s, refresh, change, show)
    local icon = ui.symbol("\u{E80F}", { key = "home", color = accent })
    local n = #s.pins
    local hint = s.error or (s.busy and (s.busy == "write" and "正在核对设备状态…" or "正在同步…"))
        or (not s.account.slot and "打开设置，用米家 App 扫码登录")
        or (not s.home and "在设置中选择家庭") or (n == 0 and "在设置中选择常用设备")
        or ("常用设备 · " .. n)
    local detail
    for _, d in ipairs(s.pins) do if d.id == s.detail then detail = d; break end end
    local function settings() island.open_settings() end
    local back = detail and ui.button(ui.symbol("ChevronLeft", { size = 18 }), function() show(nil) end,
        { key = "back", frame = { w = 36, h = 36 }, accessible_name = "返回设备卡片" })
    local actions = ui.hstack { spacing = 6,
        ui.button(ui.symbol("Settings", { size = 17 }), settings,
            { key = "settings", frame = { w = 32, h = 32 }, accessible_name = "打开米家设置" }),
        s.account.slot and ui.button(ui.symbol("Refresh", { size = 17 }), refresh, {
            key = "refresh", frame = { w = 32, h = 32 }, loading = s.busy ~= nil, accessible_name = "刷新设备",
        }) or nil,
    }
    return {
        minimal = icon, compact = { leading = icon, trailing = ui.text(n > 0 and tostring(n) or "米家") },
        expanded = {
            size = { tier = "l", w = s.width, h = s.height }, header_height = 40,
            background = ui.canvas(s.width, s.height, function(g)
                local tint = g:linear_gradient(0, 0, s.width, s.height, { { 0, "#12362F" }, { 0.66, "#0D171C" }, { 1, "#0B1118" } })
                g:rect(0, 0, s.width, s.height, { color = tint })
                g:rect(20, 65, s.width - 40, 1, { color = "#FFFFFF19" })
            end),
            leading = back or icon, trailing = actions,
            center = ui.vstack { align = "start", spacing = 3,
                ui.text(s.title or "米家", { style = "title" }),
                ui.text(hint, { style = "caption", color = s.error and warm or muted }),
            },
            bottom = detail and device(detail, s.cards[detail.id], s.busy, change, s.height, s.photos[detail.id])
                or n > 0 and grid(s, change, show) or ui.button(ui.text(s.account.slot and "管理常用设备" or "前往扫码登录"),
                settings, { key = "setup", accent = accent, disabled = s.busy ~= nil }),
        },
    }
end

function view.preview(s)
    local function noop() end
    local sample = {
        title = "我的家", home = "home", account = { slot = "preview" }, width = s.width, height = s.height,
        photos = {}, pins = {
            { id = "lamp", glyph = "light", room = "书房", name = "阅读灯", online = true },
            { id = "wifi", glyph = "router", room = "客厅", name = "路由器", online = true },
            { id = "bed", glyph = "living", room = "卧室", name = "水暖毯", online = true },
            { id = "fan", glyph = "fan", room = "客厅", name = "循环扇", online = true },
        },
        cards = {
            lamp = { power = { value = true, writable = true }, brightness = { value = 60, writable = true, range = { 1, 100, 1 } } },
            wifi = { router = { download = { value = 12, unit = "MB/s" }, upload = { value = 580, unit = "KB/s" } } },
            bed = { power = { value = true, writable = true }, targetTemperature = { value = 34 } },
            fan = { power = { value = false, writable = true }, speed = { value = 2 } },
        },
    }
    return { view = view.island(sample, noop, noop, noop), accent = accent }
end

return view
