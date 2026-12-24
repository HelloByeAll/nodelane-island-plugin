local ui, p = island.ui, island.prefs
local accent, muted = "#45DBBA", "#A9AFB9"
local view = { accent = accent }

local function status(d, card)
    if not d.online then return "离线" end
    if d.readonly then return "只读" end
    if not card then return "等待读取" end
    local parts = {}
    if card.power then parts[1] = card.power.value and "已开启" or "已关闭" end
    if card.temperature then parts[#parts + 1] = card.temperature.value .. " °C" end
    if card.humidity then parts[#parts + 1] = card.humidity.value .. "%" end
    if #parts > 0 then return table.concat(parts, "  ·  ") end
    return card.supported and "暂无实时读数" or "在线 · 暂无适配"
end

function view.preference(d, card, change, busy)
    local rows = { p.row { title = d.room, description = status(d, card) } }
    if card and card.power and card.power.writable then
        rows[#rows + 1] = p.toggle { id = "power", label = "电源", value = card.power.value,
            on_change = function(value) change(d.id, "power", value) end }
        local level = card.brightness
        if card.power.value and level and level.writable then
            local r = level.range
            rows[#rows + 1] = p.slider { id = "brightness", label = "亮度", value = level.value,
                min = r[1], max = r[2], step = r[3], unit = "%",
                on_change = function(value) change(d.id, "brightness", value) end }
        end
    end
    return p.card { id = "device:" .. d.id, title = d.name, disabled = busy ~= nil, children = rows }
end

local function device(d, card, busy, change)
    local power, level = card and card.power, card and card.brightness
    local on = power and power.value
    local line = ui.hstack { spacing = 12,
        ui.symbol(level and "Brightness" or "Wifi", { size = 23, color = on and "#FFCF69" or muted }),
        ui.vstack { align = "start", spacing = 4,
            ui.text(d.name, { style = "title", frame = { max_w = 186 } }),
            ui.text(d.room .. " · " .. status(d, card), { style = "caption", color = muted }),
        }, ui.spacer(),
        power and power.writable and not busy and ui.toggle(on, function(value)
            change(d.id, "power", value)
        end, { key = "power:" .. d.id, color = accent }) or nil,
    }
    local rows = { key = "device:" .. d.id, spacing = 14, line }
    if on and level and level.writable and not busy then
        local min, max, step = unpack(level.range)
        rows[2] = ui.hstack { spacing = 10,
            ui.slider((level.value - min) / (max - min), function(v)
                -- 宿主提交 0..1，按设备真实步长对齐，不假定亮度从零开始。
                local n = math.min(math.floor((max - min) / step), math.floor(v * (max - min) / step + 0.5))
                change(d.id, "brightness", min + n * step)
            end, { key = "level:" .. d.id, color = "#FFCF69" }),
            ui.text(level.value .. "%", { style = "caption", frame = { w = 40 } }),
        }
    end
    return ui.vstack(rows)
end

function view.island(s, refresh, change)
    local icon = ui.symbol("\u{E80F}", { key = "home", color = accent })
    local n = #s.pins
    local hint = s.error or (s.busy and (s.busy == "write" and "正在核对设备状态…" or "正在同步…"))
        or (not s.account.slot and "打开设置，用米家 App 扫码登录")
        or (not s.home and "在设置中选择家庭") or (n == 0 and "在设置中选择常用设备")
        or ("常用设备 · " .. n)
    local pages = { key = "devices" }
    for i, d in ipairs(s.pins) do pages[i] = device(d, s.cards[d.id], s.busy, change) end
    local settings = ui.button(ui.symbol("Settings", { size = 17 }), function() island.open_settings() end,
        { key = "settings", frame = { w = 32, h = 32 }, accessible_name = "打开米家设置" })
    local actions = ui.hstack { spacing = 6, settings,
        s.account.slot and ui.button(ui.symbol("Refresh", { size = 17 }), refresh, {
            key = "refresh", frame = { w = 32, h = 32 }, loading = s.busy ~= nil, accessible_name = "刷新设备",
        }) or nil,
    }
    return {
        minimal = icon, compact = { leading = icon, trailing = ui.text(n > 0 and tostring(n) or "米家") },
        expanded = {
            size = n > 0 and "l" or "s", leading = icon, trailing = actions,
            center = ui.vstack { align = "start", spacing = 3,
                ui.text(s.title or "米家", { style = "title" }),
                ui.text(hint, { style = "caption", color = s.error and "#FFB056" or muted }),
            },
            bottom = n > 0 and ui.pager(pages) or nil,
        },
    }
end

function view.preview()
    local function noop() end
    local sample = {
        title = "我的家", home = "home", account = { slot = "preview" },
        pins = { { id = "lamp", room = "书房", name = "阅读灯", online = true } },
        cards = { lamp = { power = { value = true, writable = true },
            brightness = { value = 60, writable = true, range = { 1, 100, 1 } } } },
    }
    return { view = view.island(sample, noop, noop), accent = accent }
end

return view
