--[[
==IslandPlugin==
@id          devices
@name        显示与设备
@description 显示蓝牙与 2.4G 无线鼠标、键盘、耳机、手柄等设备电量，并提示无线外设连接、断开
@version     0.5.4
@author      NodeLane
@api         1
@min_host    0.4.12
@icon        devices.store/icon.png
@tags        设备 蓝牙 电量
==/IslandPlugin==

==Settings==
[accent]
type = "color"
label = "设备强调色"
default = "#0A84FF"

[show_numbers]
type = "toggle"
label = "显示数字"
description = "在收起时的电量圆环旁显示百分比；关闭后只显示圆环。"
default = true

[auto_refresh]
type = "toggle"
label = "自动刷新"
description = "按刷新间隔定时读取蓝牙和 2.4G 无线设备电量；关闭后仅在设备接入、断开或手动刷新时更新。"
default = true

[refresh_interval]
type = "select"
label = "自动刷新间隔"
description = "仅在开启自动刷新时生效。"
default = 30
options = [
    { value = 15, label = "15 秒" },
    { value = 30, label = "30 秒" },
    { value = 60, label = "1 分钟" },
    { value = 300, label = "5 分钟" },
]

[warning]
type = "slider"
label = "预警阈值"
description = "电量不高于此值时使用预警颜色，并触发预警提示。"
default = 25
min = 5
max = 95
step = 1
unit = "%"
gte = "critical"

[critical]
type = "slider"
label = "告警阈值"
description = "电量不高于此值时使用告警颜色，并触发告警提示。"
default = 15
min = 1
max = 90
step = 1
unit = "%"
lte = "warning"

[battery_color]
type = "color"
label = "正常电量颜色"
default = "#30D158"

[warning_color]
type = "color"
label = "预警颜色"
default = "#FF9F0A"

[critical_color]
type = "color"
label = "告警颜色"
default = "#FF453A"

[notify_connect]
type = "toggle"
label = "设备接入时提示"
description = "蓝牙或音频外设连接时在岛上提示。"
default = true

[show_disconnected]
type = "toggle"
label = "提示设备断开"
default = true

[notify_battery]
type = "toggle"
label = "电量提示"
description = "设备电量降至预警或告警阈值时提示。"
default = true

[device_options]
type = "custom"
label = "设备选项"
default = []
==/Settings==

==Channels==
[connected]
label = "设备已连接"
description = "蓝牙或音频外设连接时提示。"
kind  = "alert"
level = "banner"

[disconnected]
label = "设备已断开"
description = "蓝牙或音频外设断开时提示。"
kind  = "alert"
level = "peek"

[battery]
label = "设备电量"
description = "在灵动岛上显示已连接蓝牙与 2.4G 无线设备的电量。"
kind  = "activity"
resident = "always"

[battery_low]
label = "设备电量提醒"
description = "设备电量降至预警或告警阈值时提醒。"
kind  = "alert"
level = "banner"
==/Channels==
]]
local devices = require "island.devices"
local p = require "island.presentation"
local forms = require "island.forms"
local ui, cfg = island.ui, {}
-- 偏好会话关闭时宿主会清空 ctx.settings；运行配置只保留自己的快照。
local function configure(settings)
  for key, value in pairs(settings) do cfg[key] = value end
end
configure(island.settings)
local prefs = island.prefs
local color = p.color

local kinds = {
  headphones = { symbol = "Headphones", label = "耳机" },
  speaker    = { symbol = "Volume",     label = "音频输出" },
  microphone = { symbol = "Mic",        label = "音频输入" },
  phone      = { symbol = "Phone",      label = "手机音频" },
  camera     = { symbol = "Video",      label = "视频设备" },
  bluetooth  = { symbol = "Bluetooth",  label = "蓝牙设备" },
  mouse      = { symbol = string.char(0xEE, 0xA5, 0xA2), label = "无线鼠标" },
  keyboard   = { symbol = string.char(0xEE, 0x9D, 0xA5), label = "无线键盘" },
  gamepad    = { symbol = string.char(0xEE, 0x9F, 0xBC), label = "无线手柄" },
  wireless   = { symbol = "Bluetooth",  label = "无线设备" },
}

local PART_KEYS = {
  { "left",  "左", "L" },
  { "right", "右", "R" },
  { "case",  "盒" },
}

local function normalize_parts(raw)
  if type(raw) ~= "table" then return nil end
  local out, has_any = {}, false
  for _, spec in ipairs(PART_KEYS) do
    local key = spec[1]
    local entry = raw[key]
    if type(entry) == "table" and type(entry.battery) == "number" and entry.battery >= 0 and entry.battery <= 100 then
      out[key] = {
        battery = entry.battery,
        charging = type(entry.charging) == "boolean" and entry.charging or nil,
      }
      has_any = true
    end
  end
  return has_any and out or nil
end

-- 分体读数优先。连接提示或首次采样可能只有名称，不能把所有蓝牙耳机都当成耳塞。
local function is_earbuds(dev, parts)
  if parts then return true end
  if dev.kind ~= "headphones" and dev.kind ~= "bluetooth" and dev.kind ~= "wireless" then return false end
  local name = type(dev.name) == "string" and dev.name:lower() or ""
  local model = name:gsub("[%s_%-]", "")
  if model:find("airpodsmax") or model:find("freebudsstudio")
      or model:find("头戴") or model:find("頭戴") then return false end
  return (model:find("freeclip") or model:find("freearc") or model:find("airpods")
    or model:find("buds") or model:find("openfit") or model:find("opendots")
    or model:find("真无线") or model:find("真無線") or name:find("%f[%a]tws%f[%A]")
    or name:find("%f[%a]wf[%s%-]?%d")) ~= nil
end

-- 两只耳塞的短柄朝内，最小的 12 DIP 图标也保留中间的间隙。
local function earbud_icon(key, size, tint)
  local u = size / 20
  return ui.canvas(size, size, function(g)
    local head = { corner = 4 * u, color = tint }
    local stem = { corner = 1.25 * u, color = tint }
    g:rect(0, 2 * u, 8 * u, 8 * u, head)
    g:rect(5.5 * u, 6 * u, 2.5 * u, 12 * u, stem)
    g:rect(12 * u, 2 * u, 8 * u, 8 * u, head)
    g:rect(12 * u, 6 * u, 2.5 * u, 12 * u, stem)
  end, { key = key })
end

local function device_icon(item, id, size, tint)
  local key = "icon:" .. id
  if item.earbuds then return earbud_icon(key, size, color.primary) end
  return ui.symbol(item.symbol, { key = key, size = size, color = tint })
end

local function same_parts(a, b)
  if a == nil and b == nil then return true end
  if a == nil or b == nil then return false end
  for _, spec in ipairs(PART_KEYS) do
    local key = spec[1]
    local pa, pb = a[key], b[key]
    if (pa == nil) ~= (pb == nil) then return false end
    if pa and (pa.battery ~= pb.battery or pa.charging ~= pb.charging) then
      return false
    end
  end
  return true
end

local function preference_subtitle(item)
  local text = item.kind_label
  if item.battery then
    text = text .. " · " .. (item.approximate and "≈" or "") .. item.battery .. "%"
  end
  local parts, charging = {}, false
  for _, spec in ipairs(PART_KEYS) do
    local part = item.parts and item.parts[spec[1]]
    if part then
      parts[#parts + 1] = spec[2] .. " " .. part.battery .. "%" .. (part.charging and " 充电" or "")
      charging = charging or part.charging
    end
  end
  if #parts > 0 then text = text .. "（" .. table.concat(parts, " · ") .. "）" end
  return text .. (item.charging and not charging and " · 充电中" or "")
end

local function base_device_id(id)
  if type(id) == "string" and id:sub(1, 4) == "usb:" then
    local sharp = id:find("#", 5, true)
    if sharp then return id:sub(1, sharp - 1) end
  end
  return id
end

local function digest(value)
  local hash = 5381
  for i = 1, #value do
    hash = (hash * 33 + value:byte(i)) % 0x80000000
  end
  return string.format("%08x", hash)
end

local function battery_tone(level)
  if level == nil then return cfg.battery_color end
  if level <= cfg.critical then return cfg.critical_color end
  if level <= cfg.warning then return cfg.warning_color end
  return cfg.battery_color
end

local function battery_text(battery, tint)
  return ui.text(battery .. "%", { key = "bat", style = "metric", color = tint, transition = "numeric" })
end

local function battery_ring(level, tint, size, width, key, center)
  return ui.ring(level / 100, {
    key = key, frame = { w = size, h = size }, width = width, color = tint, cap = "round", center = center,
  })
end

local function bolt(key, badge)
  -- 胶囊里把闪电叠在环右下角，关掉数字也能看出是哪台设备在充电。
  local w, h = badge and 22 or 12, badge and 22 or 16
  return ui.canvas(w, h, function(g)
    if badge then g:rect(12, 10, 10, 12, { corner = 5, color = "#000000" }) end
    g:fill(badge and {{18.5, 11}, {13, 17}, {16.5, 17}, {15.5, 22}, {21, 15}, {17.5, 15}}
      or {{8, 0}, {0, 9}, {5, 9}, {4, 16}, {12, 6}, {7, 6}}, { color = cfg.battery_color })
  end, { key = key })
end

local function charging_only(id)
  -- 部分手柄只报充电状态，直接把闪电迁入读数区，不画虚假的电量环。
  return ui.symbol("BatteryCharging", { key = "bolt:" .. id, size = 22, color = cfg.battery_color })
end

local function compact_ring(item)
  local id = item.id
  if not item.battery then
    if item.charging and not item.earbuds then return charging_only(id) end
    -- 只有充电盒读数时保留设备图标，不把盒电量当作耳机电量或充电状态。
    local icon = device_icon(item, id, 16, cfg.accent)
    if item.charging then return ui.zstack { icon, bolt("bolt:" .. id, true) } end
    return icon
  end
  local ring = battery_ring(item.battery, battery_tone(item.battery), 22, 3, "ring:" .. id,
    device_icon(item, id, 12, cfg.accent))
  if not item.charging then return ring end
  return ui.zstack { ring, bolt("bolt:" .. id, true) }
end

local function connection_alert(dev, spec)
  if not is_earbuds(dev, normalize_parts(dev.parts)) then return p.alert(spec) end
  -- p.alert 的 icon 只接收系统符号，耳塞在提示中也使用与电量卡片相同的图形。
  local background = spec.background or spec.color
  return {
    compact = {
      leading = ui.hstack { spacing = p.gap.inline, earbud_icon("icon", p.size.icon, spec.color),
        ui.text(spec.title, { key = "title", color = color.primary, transition = "fade" }) },
      trailing = spec.status,
    },
    expanded = {
      size = spec.size, center = p.titles(spec.title, spec.subtitle), trailing = spec.trailing,
      leading = ui.zstack {
        ui.canvas(52, 52, function(g)
          g:rect(0, 0, 52, 52, { corner = 14, color = background })
        end, { opacity = spec.background and 1 or 0.2 }),
        earbud_icon("icon", 24, spec.color),
      },
    },
  }
end

local function connected_view(dev, kind)
  local compact_trailing, expanded_trailing
  local battery = dev.battery
  if battery ~= nil then
    local tone = battery_tone(battery)
    compact_trailing = battery_text(battery, tone)
    expanded_trailing = ui.hstack {
      spacing = p.gap.inline,
      ui.ring(battery / 100, { color = tone }),
      battery_text(battery, color.primary),
    }
  else
    compact_trailing = ui.text("已连接", { color = color.positive })
    expanded_trailing = ui.symbol("Check", { size = 20, color = color.positive })
  end
  return connection_alert(dev, {
    size = "s", icon = kind.symbol or "Bluetooth", color = cfg.accent, compact_title = true,
    title = dev.name, subtitle = "已连接 · " .. kind.label .. (dev.charging == true and " · 充电中" or ""),
    status = compact_trailing, trailing = expanded_trailing,
  })
end

local function disconnected_view(dev, kind)
  return connection_alert(dev, {
    size = "s", icon = kind.symbol or "Bluetooth", color = color.secondary, background = color.surface,
    title = dev.name, subtitle = kind.label .. "已断开连接", compact_title = true,
    status = ui.text("已断开", { color = color.tertiary }),
  })
end

local function device_options()
  local map = {}
  for _, opt in ipairs(type(cfg.device_options) == "table" and cfg.device_options or {}) do
    if type(opt) == "table" and type(opt.id) == "string" then map[opt.id] = opt end
  end
  return map
end

local function battery_items(rows)
  local options = device_options()
  local list = {}
  for _, dev in ipairs(rows or {}) do
    local parts = type(dev) == "table" and normalize_parts(dev.parts) or nil
    if type(dev) == "table" and dev.connected ~= false
      and (type(dev.battery) == "number" or (dev.battery == nil and (dev.charging == true or parts))) then
      local info = kinds[dev.kind] or kinds.wireless
      local name = type(dev.name) == "string" and dev.name ~= "" and dev.name or info.label
      local id = tostring(dev.id or name)
      local opt = options[id] or {}
      local earbuds = is_earbuds(dev, parts)
      -- 偏好列表只支持系统符号，仅明确通过蓝牙连接的耳塞才显示蓝牙标识。
      local symbol = earbuds and dev.bluetooth and "Bluetooth" or info.symbol
      list[#list + 1] = {
        id = id, name = name, kind = dev.kind, symbol = symbol,
        kind_label = earbuds and "真无线耳机" or dev.kind == "headphones" and "头戴式耳机" or info.label,
        battery = dev.battery,
        charging = type(dev.charging) == "boolean" and dev.charging or nil,
        approximate = dev.approximate == true,
        parts = parts, earbuds = earbuds,
        show = opt.show ~= false,
      }
    end
  end
  table.sort(list, function(a, b)
    if a.battery ~= b.battery then return (a.battery or 101) < (b.battery or 101) end
    if a.name ~= b.name then return a.name < b.name end
    return a.id < b.id
  end)
  return list
end

local function same_battery(a, b)
  if #a ~= #b then return false end
  for i = 1, #a do
    local x, y = a[i], b[i]
    if x.id ~= y.id or x.name ~= y.name or x.kind ~= y.kind or x.symbol ~= y.symbol
      or x.kind_label ~= y.kind_label or x.battery ~= y.battery
      or x.charging ~= y.charging or x.approximate ~= y.approximate
      or not same_parts(x.parts, y.parts) or x.show ~= y.show then
      return false
    end
  end
  return true
end

local function active_items(list)
  local out = {}
  for _, item in ipairs(list) do
    if item.show ~= false then out[#out + 1] = item end
  end
  return out
end

local function circle(key, symbol, label, click, loading)
  return ui.button(ui.symbol(symbol, { size = 16 }), click, {
    key = key, accessible_name = label, frame = { w = 32, h = 32 }, shrink = false, loading = loading,
  })
end

local refresh_devices

local function device_reading(item, id)
  local level = item.battery
  local tone = battery_tone(level)
  local value = level and (item.approximate and "≈" or "") .. level .. "%"
  local reading = { spacing = 5, frame = { w = "fit" }, shrink = false }
  if item.charging then
    -- 流光由宿主在可见时推进，不改变代表真实电量的圆环。静态预览仍保留闪电。
    reading[1] = ui.canvas(24, 10, function(g)
      local glow = g:linear_gradient(0, 0, 22, 0, {{0, "#00000000"}, {1, cfg.battery_color}})
      for x = 1, 17, 8 do
        g:fill({{x, 9}, {x + 3, 1}, {x + 6, 1}, {x + 3, 9}}, { color = glow })
      end
    end, { key = "row:flow:" .. id, scroll = { axis = "x", period_ms = 1600 } })
    reading[2] = level and bolt("bolt:" .. id) or charging_only(id)
  end
  if value then
    reading[#reading + 1] = ui.text(value, { key = "battery:" .. id, style = "kpi",
      color = tone, transition = "numeric" })
  end
  return ui.hstack(reading)
end

local function part_readings(parts, id, height)
  local column_width, divider = 38, math.min(32, height - 12)
  local charging = false
  -- 胶囊的总读数由整组接收，不能把总电量迁到某一只耳机或充电盒。
  local columns = { key = "battery:" .. id, spacing = 3, frame = { w = "fit" }, shrink = false }
  for i, spec in ipairs(PART_KEYS) do
    local key = spec[1] .. ":" .. id
    local part = parts[spec[1]]
    local level = part and part.battery
    if i > 1 then
      columns[#columns + 1] = ui.canvas(1, divider, function(g)
        g:rect(0, 0, 1, divider, { color = "#FFFFFF26" })
      end, { key = "part:divider:" .. key })
    end
    local label
    if spec[1] == "case" then
      -- 盒盖与盒身之间留一条透明缝，随卡片底色变化。
      label = ui.canvas(12, 10, function(g)
        g:rect(0, 0, 12, 4, { corner = 2, color = color.secondary })
        g:rect(0, 2, 12, 2, { color = color.secondary })
        g:rect(0, 5, 12, 5, { corner = 2.5, color = color.secondary })
        g:rect(0, 5, 12, 2.5, { color = color.secondary })
      end, { key = "part:label:" .. key })
    else
      label = ui.text(spec[3], { key = "part:label:" .. key, style = "label", color = color.secondary })
    end
    if part and part.charging then
      charging = true
      label = ui.hstack { spacing = 2, frame = { w = "fit" }, label, bolt("part:bolt:" .. key) }
    end
    -- 固定三列和标签行高度，缺失读数与真实的 0% 分开处理。
    columns[#columns + 1] = ui.vstack { spacing = height <= 40 and 0 or 1, frame = { w = column_width },
      ui.text(level and level .. "%" or "--", { key = "part:value:" .. key,
        style = "title", transition = "numeric", color = level and battery_tone(level) or color.secondary }),
      ui.zstack { frame = { w = column_width, h = 16 }, label },
    }
  end
  return ui.hstack(columns), charging
end

local function device_row(item, height, paged)
  -- 单页让胶囊图元按设备 ID 迁入对应行；分页时固定顶栏接收迁移，页内副本另用 Key。
  local id, level = (paged and "page:" or "") .. item.id, item.battery
  local side = math.min(height - 8, 38)
  -- 系统符号自带留白，实心耳塞占满画布，按可见轮廓对齐大小。
  local icon = device_icon(item, id, side * (item.earbuds and 0.46 or 0.56), color.primary)
  if level then
    icon = battery_ring(level, battery_tone(level), side, 3, "ring:" .. id, icon)
  else
    icon = ui.zstack { frame = { w = side, h = side }, icon }
  end
  local subtitle, reading
  local charging = not item.parts and item.charging
  if item.parts then
    local part_charging
    reading, part_charging = part_readings(item.parts, id, height)
    subtitle = ui.hstack { key = part_charging and "bolt:" .. id or nil, spacing = 5,
      ui.text(item.kind_label, { key = "row:kind:" .. id, style = "caption", color = color.secondary }),
      -- 只有整机上报充电时保留设备级提示，避免给未确认的部件加闪电。
      item.charging and not part_charging and bolt("bolt:" .. id) or nil,
    }
  else
    local label = { item.kind_label }
    if charging then label[2] = { text = " · 充电中", color = cfg.battery_color } end
    subtitle = ui.text(label, { key = "row:kind:" .. id, style = "caption", color = color.secondary,
      scroll = { mode = "bounce", speed = 20, delay_ms = 1200 } })
    reading = device_reading(item, id)
  end
  return ui.zstack { key = "row:" .. id, frame = { w = "fill", h = height },
    ui.canvas(340, height, function(g)
      g:rect(0, 0, 340, height, { corner = 13, color = charging and cfg.battery_color or color.primary })
    end, { frame = { w = "fill", h = height }, opacity = charging and 0.11 or 0.08 }),
    ui.hstack { spacing = 10, padding = { left = 10, right = item.parts and 10 or 14 },
      frame = { w = "fill" },
      icon,
      ui.vstack { align = "start", spacing = 1, frame = { w = "fill" },
        ui.text(item.name:gsub("[\r\n]+", " "), { key = "row:name:" .. id, style = "title", color = color.primary,
          frame = { w = "fill" }, scroll = { mode = "bounce", speed = 24, delay_ms = 1200 } }),
        subtitle,
      },
      reading,
    },
  }
end

local function device_list(items)
  -- 32 DIP 顶栏下，M/L/XL 正文分别余 64/122/172 DIP。宿主最多八页，每页四台。
  local count = math.min(#items, 4)
  local height = ({64, 58, 52, 40})[count]
  local pages = { key = "devices" }
  for first = 1, math.min(#items, 32), 4 do
    local rows = { key = "devices:" .. first, spacing = count == 4 and 4 or 6, frame = { w = "fill" } }
    for i = first, math.min(first + 3, #items) do
      rows[#rows + 1] = device_row(items[i], height, #items > 4)
    end
    pages[#pages + 1] = ui.vstack(rows)
  end
  return #pages == 1 and pages[1] or ui.pager(pages)
end

local function battery_views(state)
  local active = state.devices
  if #active == 0 then
    local icon = ui.symbol("Battery", { key = "icon", color = cfg.accent })
    return {
      compact = { leading = icon }, minimal = icon,
      expanded = { size = "s", leading = icon, center = p.titles("设备电量", "暂无设备") },
    }
  end
  -- 横排、侧边和极简复用同一组图元，+N 展开时移到连接总数。
  local rings = {}
  for i = 1, math.min(#active, 5) do rings[i] = compact_ring(active[i]) end
  local row = { spacing = 6, frame = { w = "fit" } }
  for i = 1, math.min(#active, 2) do
    local item = active[i]
    local tone = battery_tone(item.battery)
    row[#row + 1] = ui.hstack { spacing = 3, frame = { w = "fit" },
      rings[i],
      cfg.show_numbers and item.battery and ui.text(item.battery .. "%", { key = "battery:" .. item.id,
        style = "label", color = tone, transition = "numeric" }) or nil,
    }
  end
  if #active > 2 then
    row[#row + 1] = ui.text("+" .. (#active - 2), { key = "count", style = "caption",
      color = color.secondary })
  end
  local compact = { leading = ui.hstack(row) }
  -- 侧边竖排宽 22 DIP、内容至多 128 DIP：列出所有设备，而不是只画第一台。
  -- 带百分比时每台占 40 DIP（三台正好 128）；超过三台时省略百分比但保留全部图标（最多五台，多于五台用 +N 收口）。
  local vertical = { spacing = 4, align = "center" }
  local numbers = cfg.show_numbers and #active <= 3
  local shown = numbers and math.min(#active, 3) or math.min(#active, #active > 5 and 4 or 5)
  for i = 1, shown do
    local item = active[i]
    local tone = battery_tone(item.battery)
    vertical[#vertical + 1] = rings[i]
    if numbers and item.battery then
      vertical[#vertical + 1] = ui.text(item.battery .. "%", { key = "battery:" .. item.id,
        style = "caption", color = tone, transition = "numeric" })
    end
  end
  if #active > shown then
    vertical[#vertical + 1] = ui.text("+" .. (#active - shown), { key = "count",
      style = "caption", color = color.secondary })
  end
  compact.vertical = ui.vstack(vertical)
  local center = ui.text("共 " .. #active .. " 台设备", { key = "count", style = "label", color = color.secondary })
  if #active > 4 then
    local summary = { spacing = 6, row[1], row[2] }
    for i = 3, shown do summary[#summary + 1] = rings[i] end
    summary[#summary + 1] = ui.text("共 " .. #active .. " 台", { key = "count", style = "caption", color = color.secondary })
    center = ui.hstack(summary)
  end
  return {
    active = true,
    compact = compact,
    minimal = rings[1],
    expanded = {
      size = #active == 1 and "m" or #active == 2 and "l" or "xl", header_height = 32,
      leading = ui.text("设备电量", { style = "subtitle", color = color.primary }),
      center = center,
      trailing = ui.hstack { spacing = 6, frame = { w = "fit" },
        circle("refresh", "Refresh", "刷新设备电量", refresh_devices, state.refreshing == true),
        circle("settings", "Settings", "设备设置", island.open_settings),
      },
      bottom = device_list(active),
    },
  }
end

local function sample_items()
  return battery_items {
    { id = "preview-gamepad", name = "Xbox 无线手柄", kind = "gamepad",
      connected = true, bluetooth = false, battery = 20, approximate = true },
    { id = "preview-headphones", name = "AirPods Pro", kind = "headphones",
      connected = true, bluetooth = true, battery = 70, approximate = true,
      parts = {
        left = { battery = 80, charging = false },
        right = { battery = 70, charging = false },
        case = { battery = 95, charging = true },
      } },
    { id = "preview-mouse", name = "2.4G 无线鼠标", kind = "mouse",
      connected = true, bluetooth = false, battery = 86 },
    { id = "preview-keyboard", name = "无线机械键盘", kind = "keyboard",
      connected = true, bluetooth = false, battery = 58, charging = true },
  }
end

local known, pending, alerts = {}, {}, {}
local battery_act, battery_timer, page, save_failed, refreshing, refresh_timeout = nil, nil, nil, nil, false, nil
local last_rows, last_items
local low_state, low_alerts = {}, {}
local have_baseline = false

local function dismiss_low_alert(id)
  local entry = low_alerts[id]
  if not entry then return end
  low_alerts[id] = nil
  if entry.handle then entry.handle:dismiss() end
end

local function low_alert_view(item, stage)
  local tone = battery_tone(item.battery)
  local label = stage >= 2 and "电量告急" or "电量偏低"
  return p.alert {
    size = "s", icon = "BatteryLow", color = tone, compact_title = true,
    title = item.name, subtitle = label .. " · 剩余 " .. item.battery .. "%",
    status = ui.text(item.battery .. "%", { style = "metric", color = tone, transition = "numeric" }),
    trailing = ui.hstack { spacing = p.gap.inline,
      battery_ring(item.battery, tone, 22, 3, "low:ring", nil),
      ui.text(item.battery .. "%", { style = "metric", color = tone, transition = "numeric" }),
    },
  }
end

local function update_low_alerts(items, quiet)
  local present = {}
  for _, item in ipairs(items) do
    if item.show ~= false then
      present[item.id] = true
      local previous = low_state[item.id]
      local level = item.battery
      local stage
      -- 充电中不触发低电量告警，并在接入充电时撤回已存在的提醒；放电时回升超过阈值 3 个百分点才解除。
      if level == nil or item.charging == true then
        stage = 0
      elseif level <= cfg.critical + ((previous == 2) and 3 or 0) then
        stage = 2
      elseif level <= cfg.warning + ((previous == 1) and 3 or 0) then
        stage = 1
      else
        stage = 0
      end
      low_state[item.id] = stage
      if previous ~= nil then
        if stage > previous and cfg.notify_battery and not quiet then
          dismiss_low_alert(item.id)
          local entry = {}
          entry.handle = island.alert {
            id = "battery-low:" .. digest(item.id),
            channel = "battery_low",
            accent = battery_tone(item.battery),
            view = low_alert_view(item, stage),
            on_end = function() if low_alerts[item.id] == entry then low_alerts[item.id] = nil end end,
          }
          low_alerts[item.id] = entry
        elseif not cfg.notify_battery or stage ~= previous then
          dismiss_low_alert(item.id)
        end
      end
    end
  end
  for id in pairs(low_state) do
    if not present[id] then
      low_state[id] = nil
      dismiss_low_alert(id)
    end
  end
end

local function sync_battery(rows, force, quiet)
  local list = battery_items(rows)
  local changed = not last_items or not same_battery(last_items, list)
  last_items, last_rows = list, rows
  if changed and page and page:is_open() then page:set {} end
  if not changed and not force then return false end
  update_low_alerts(list, quiet)
  local active = active_items(list)
  if #active == 0 then
    if battery_act then battery_act:finish(); battery_act = nil end
    return changed
  end
  local state = { devices = active, refreshing = refreshing }
  if battery_act then
    battery_act:set(state)
  else
    battery_act = island.activity {
      id = "battery", channel = "battery", priority = 25, accent = cfg.accent,
      state = state, view = battery_views,
    }
  end
  return true
end

island.preview(function(request)
  if request.kind == "activity" and request.channel == "battery" then
    return { view = battery_views { devices = sample_items() }, accent = cfg.accent }
  end
  if request.kind ~= "alert" then return end
  local dev = { name = "蓝牙耳机", battery = 82 }
  if request.channel == "connected" then
    return { view = connected_view(dev, kinds.headphones), accent = cfg.accent }
  elseif request.channel == "disconnected" then
    return { view = disconnected_view(dev, kinds.headphones), accent = cfg.accent }
  elseif request.channel == "battery_low" then
    local item = { id = "preview-low", name = "无线鼠标", kind = "mouse", battery = 15 }
    return { view = low_alert_view(item, 2), accent = cfg.accent }
  end
end)

local function read_devices(refresh, settling_id)
  local rows, err = devices.list(refresh)
  if not rows then
    island.log.warn("读取设备列表失败", err)
    return
  end
  -- 后台首轮尚未返回时可能是空数组，此时仍需根据首次连接事件推断旧状态。
  if not have_baseline and #rows > 0 then
    for _, dev in ipairs(rows) do
      -- 仅有待结算的设备需要保留防抖窗前的状态；多槽位 USB 接收器同步登记物理根 ID。
      if dev.id ~= settling_id and not pending[dev.id] then
        known[dev.id] = dev.connected ~= false or nil
      end
      local base_id = base_device_id(dev.id)
      if base_id ~= dev.id and base_id ~= settling_id and not pending[base_id] and dev.connected ~= false then
        known[base_id] = true
      end
    end
    have_baseline = true
  end
  return rows
end

local function set_refreshing(value, rows)
  local changed = refreshing ~= value
  refreshing = value
  if rows and sync_battery(rows) then return end
  if not changed then return end
  if battery_act then battery_act:set { refreshing = refreshing } end
  if page and page:is_open() then page:set {} end
end

refresh_devices = function()
  -- list(true) 返回的设备列表可能还没有电量。采集期间只更新刷新按钮。
  if refreshing or not read_devices(true) then return end
  set_refreshing(true)
  refresh_timeout = island.after(8000, function()
    refresh_timeout = nil
    set_refreshing(false)
  end)
end

local function settle(event)
  local id = event.id
  pending[id] = nil
  local rows = read_devices(true, id)
  if not rows then
    if not have_baseline and not pending[id] then known[id] = nil end
    return
  end

  -- 断开的设备可能已经移出列表，此时用末次事件中的名称与类别。
  -- 多槽位 2.4G 接收器在电量快照中可能展开为 `usb:...#<slot>`，按物理根 ID 归并在线状态。
  local dev, online, slot_matches = event, false, 0
  local slot_dev
  for _, row in ipairs(rows) do
    if row.id == id then
      dev, online = row, row.connected ~= false
      slot_matches = 0
      break
    elseif base_device_id(row.id) == id and row.connected ~= false then
      online = true
      slot_matches = slot_matches + 1
      slot_dev = row
    end
  end
  if slot_matches == 1 and slot_dev then
    dev = slot_dev
  end
  local was_online = known[id] == true
  known[id] = online or nil
  if online == was_online then return end

  if alerts[id] then
    alerts[id]:dismiss()
    alerts[id] = nil
  end
  if not online and not cfg.show_disconnected then return end
  if online and not cfg.notify_connect then return end
  local kind = kinds[dev.kind] or kinds.bluetooth
  alerts[id] = island.alert {
    id = (online and "device:on:" or "device:off:") .. id,
    channel = online and "connected" or "disconnected",
    accent = cfg.accent,
    view = online and connected_view(dev, kind) or disconnected_view(dev, kind),
    on_end = function() alerts[id] = nil end,
  }
end

-- 连接防抖和周期查询都不发布中间结果。收到回执后，读数和按钮一次更新。
island.on("island.devices.battery", function()
  if refresh_timeout then refresh_timeout:cancel(); refresh_timeout = nil end
  set_refreshing(false, read_devices(false))
end)
set_refreshing(false, read_devices(true))
local subscription = island.on("island.devices", function()
  for _, event in ipairs(devices.poll()) do
    local id = event.id
    if not have_baseline and known[id] == nil then
      -- watch 只为真实连接变化投递事件：首次断开前在线，首次连接前离线。
      known[id] = event.action == "disconnected"
    end
    if pending[id] then pending[id]:cancel() end
    pending[id] = island.after(250, function() settle(event) end)
  end
end)

local watch, err = devices.watch()
if not watch then
  subscription:cancel()
  island.log.warn("订阅设备事件失败", err)
end

-- 连接事件不可用时，仍可按周期刷新电量、修改设置并正常卸载。
local function refresh_seconds()
  local seconds = tonumber(cfg.refresh_interval)
  return (seconds == 15 or seconds == 30 or seconds == 60 or seconds == 300) and seconds or 30
end

local function schedule_battery_timer()
  if battery_timer then battery_timer:cancel(); battery_timer = nil end
  if cfg.auto_refresh == false then return end
  battery_timer = island.every(refresh_seconds() * 1000, function()
    if not refreshing then read_devices(true) end
  end)
end
schedule_battery_timer()

island.on("settings", function(settings)
  local previous_accent, previous_auto, previous_interval = cfg.accent, cfg.auto_refresh, cfg.refresh_interval
  -- 旧阈值的滞回区不适用于新阈值，按当前电量静默重建基线。
  if cfg.warning ~= settings.warning or cfg.critical ~= settings.critical then
    for id in pairs(low_alerts) do dismiss_low_alert(id) end
    low_state = {}
  end
  configure(settings)
  if cfg.auto_refresh ~= previous_auto or cfg.refresh_interval ~= previous_interval then
    schedule_battery_timer()
  end
  if battery_act and previous_accent ~= cfg.accent then
    battery_act:finish()
    battery_act = nil
  end
  if previous_auto == false and cfg.auto_refresh ~= false and not refreshing then
    read_devices(true)
  end
  if last_rows then sync_battery(last_rows, true, true) end
end)

local function update_device_option(id, show)
  local options = {}
  -- 只保存偏离默认值的隐藏项，保留暂时断开的设备选择。
  for key, opt in pairs(device_options()) do
    if key ~= id and opt.show == false then
      options[#options + 1] = opt
    end
  end
  if not show then options[#options + 1] = { id = id, show = false } end
  return options
end

local function device_section(ctx)
  page = ctx.session
  local items = last_items or {}
  if #items == 0 then
    return prefs.section {
      title = "设备",
      description = "连接蓝牙或 2.4G 无线鼠标、键盘、耳机、手柄等设备后，可在这里单独选择是否显示。",
      children = { prefs.row { title = "尚未发现带电量数据的设备", icon = "Battery" } },
    }
  end
  local rows = {}
  for _, item in ipairs(items) do
    rows[#rows + 1] = prefs.entity_item {
      id = digest(item.id),
      title = item.name,
      subtitle = preference_subtitle(item),
      icon = item.symbol,
      enabled = item.show,
      on_toggle = function(value)
        local options = update_device_option(item.id, value)
        local ok = pcall(ctx.config.commit, { settings = { device_options = options } })
        save_failed = not ok
        if ok then
          cfg.device_options = options
          sync_battery(last_rows or {}, true, true)
        else
          ctx.session:set {}
        end
      end,
    }
  end
  local children = { prefs.collection { items = rows } }
  if save_failed then
    table.insert(children, 1, prefs.callout { title = "保存失败，已保留原来的设备设置。", tone = "warning" })
  end
  return prefs.section {
    title = "设备",
    description = "关闭后不显示该设备，也不再提醒它的低电量。",
    children = children,
  }
end

local function refresh_section(ctx)
  page = ctx.session
  return prefs.section {
    title = "刷新",
    description = "自动刷新按间隔读取设备电量；关闭后仍会响应设备接入、断开，也可随时手动刷新。",
    actions = { prefs.action { label = "立即刷新", icon = "Refresh", loading = refreshing,
      on_click = function() refresh_devices() end } },
    children = {
      prefs.setting { key = "auto_refresh" },
      prefs.setting { key = "refresh_interval" },
    },
  }
end

island.preferences { mount = forms.page { tabs = { {
  id = "devices", title = "显示与设备", children = {
    device_section,
    refresh_section,
    prefs.settings_section { title = "电量显示", keys = { "show_numbers" } },
    prefs.settings_section {
      title = "电量阈值与颜色",
      keys = { "warning", "critical", "battery_color", "warning_color", "critical_color" },
    },
    prefs.settings_section {
      title = "提示",
      keys = { "notify_connect", "show_disconnected", "notify_battery" },
    },
    prefs.settings_section { title = "外观", keys = { "accent" } },
  },
} } } }

island.on("unload", function()
  if battery_timer then battery_timer:cancel() end
  if refresh_timeout then refresh_timeout:cancel() end
  if watch then watch:cancel() end
  for _, timer in pairs(pending) do timer:cancel() end
  for id in pairs(low_alerts) do dismiss_low_alert(id) end
end)
