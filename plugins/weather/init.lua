--[[
==IslandPlugin==
@id          weather
@name        天气
@description 电脑定位、搜索地名或输入经纬度，查看实况、逐时和未来 6 天预报。可单独订阅多地气象预警，在岛上阅读正文和防御指南。
@version     0.5.0
@author      NodeLane
@api         1
@min_host    0.4.13
@icon        weather.store/icon.png
@tags        生活 天气预报 气温 降水 气象预警
==/IslandPlugin==

==Settings==
cities = { type = "custom", label = "天气城市", default = [] }
location_tried = { type = "custom", label = "已尝试电脑定位", default = false }

[provider]
type = "select"
label = "天气数据源"
default = "stoeaves"
style = "dropdown"
options = [{ value = "stoeaves", label = "StoneLeaves · 和风天气" }, { value = "xiaomi", label = "小米天气" }, { value = "open_meteo", label = "Open-Meteo" }]

[capsule_background]
type = "toggle"
label = "收起胶囊跟随天气显示背景"
description = "默认关闭，收起胶囊保持宿主默认黑色；开启后在胶囊上显示随天气变化的深色背景，已保证白色读数清晰可读。"
default = false

[warnings]
type = "toggle"
label = "接收气象预警"
default = false

[warning_regions]
type = "tags"
item_type = "string"
unique = true
label = "订阅地区"
description = "每个地区添加一个标签，如杭州市、北京市朝阳区。填入后只接收指定地区，留空跟随所有天气城市。"
default = []
==/Settings==

==Channels==
forecast = { kind = "activity", label = "天气与降水", resident = "always" }
warning = { kind = "alert", label = "多地气象预警", level = "banner", description = "合并提醒订阅地区新发布的预警。点按阅读正文和防御指南，可跳转中央气象台原文。" }
==/Channels==
]]
local ui, p = island.ui, require "island.presentation"
local warnings = require "warnings"
local color, gap = p.color, p.gap
local sky_blue, gold, ice = "#85D9FF", "#FFD479", "#D9F2FF"
local act, refresh, activate, providers
local cache = {}
local conditions = {
    [0] = "晴", [1] = "晴间少云", [2] = "多云", [3] = "阴", [5] = "霾", [6] = "浮尘", [7] = "扬沙",
    [9] = "沙尘暴", [10] = "薄雾", [34] = "强沙尘暴", [38] = "暴雪", [45] = "雾", [47] = "浓雾", [48] = "雾凇",
    [51] = "毛毛雨", [53] = "毛毛雨", [55] = "毛毛雨", [56] = "冻毛毛雨", [57] = "冻毛毛雨",
    [61] = "小雨", [63] = "中雨", [65] = "大雨", [66] = "冻雨", [67] = "强冻雨", [68] = "雨夹雪",
    [71] = "小雪", [73] = "中雪", [75] = "大雪", [77] = "米雪", [80] = "阵雨",
    [81] = "较强阵雨", [82] = "强阵雨", [85] = "阵雪", [86] = "强阵雪",
    [95] = "雷暴", [96] = "雷暴伴冰雹", [97] = "强雷暴", [99] = "雷暴伴强冰雹",
}
local winds = { "北风", "东北风", "东风", "东南风", "南风", "西南风", "西风", "西北风" }

local function scene(code)
    if not conditions[code] then return "unknown" end
    if code <= 1 then return "clear" end
    if code == 2 then return "cloud" end
    if code == 3 then return "overcast" end
    if code <= 48 then return "fog" end
    if code >= 95 then return "storm" end
    if code == 38 or code >= 85 or code >= 71 and code <= 77 then return "snow" end
    return "rain"
end

local function disc(g, x, y, r, tint)
    g:rect(x - r, y - r, r * 2, r * 2, { corner = r, color = tint })
end

-- 两段圆弧围成新月，留空处透出当前天色。
local function moon(g, x, y, r)
    local points = {}
    local function arc(cx, cy, from, to)
        for i = 0, 19 do
            local a = from + (to - from) * i / 20
            points[#points + 1] = { cx + r * math.cos(a), cy + r * math.sin(a) }
        end
    end
    local angle, half = -math.pi / 4, math.acos(0.6 / math.sqrt(2))
    arc(x, y, angle + half, angle + math.pi * 2 - half)
    arc(x + r * 0.6, y - r * 0.6, angle + math.pi + half, angle + math.pi - half)
    g:fill(points, { color = ice })
end

local function wind(g)
    local pen = { color = sky_blue, width = 1.4 }
    g:line(2, 5, 9, 5, pen)
    g:arc(9, 3, 2, 90, -250, pen)
    g:line(1, 8, 12, 8, pen)
    g:arc(12, 10, 2, -90, 245, pen)
    g:line(4, 11, 7, 11, pen)
end

-- 天空图标共用 64×64 坐标系，同一云底高度只需一支渐变画刷。
local cloud_brushes = {}
local function icon(kind, day, size, key)
    if kind == "wind" then return ui.canvas(16, 14, wind, { key = key, frame = { w = size, h = size * 7 / 8 } }) end
    return ui.canvas(64, 64, function(g)
        if kind == "clear" or kind == "cloud" then
            local x, y, r = 22, 20, 12
            if kind == "clear" then x, y, r = 32, 32, 18 end
            if day then
                for i = 1, 8 do
                    local a = math.pi * i / 4
                    local dx, dy = math.cos(a), math.sin(a)
                    g:line(x + (r + 4) * dx, y + (r + 4) * dy, x + (r + 9) * dx, y + (r + 9) * dy,
                        { color = gold, width = 3 })
                end
                disc(g, x, y, r, g:linear_gradient(0, y - r, 0, y + r, {{0, "#FFF6BD"}, {1, "#FFAE36"}}))
            else
                moon(g, x, y, r + 3)
                disc(g, x + 10, y - 9, 2.5, ice)
            end
            if kind == "clear" then return end
        end
        local y = kind == "cloud" and 46 or kind == "overcast" and 42 or 36
        local cloud = cloud_brushes[y] or g:linear_gradient(0, 8, 0, y + 8, {{0, color.primary}, {1, "#B4CFE5"}})
        cloud_brushes[y] = cloud
        disc(g, 18, y - 3, 12, cloud)
        disc(g, 34, y - 10, 17, cloud)
        disc(g, 49, y - 2, 11, cloud)
        g:rect(18, y - 5, 31, 14, { color = cloud })
        if kind == "storm" then
            g:fill({{32, 37}, {23, 51}, {32, 51}, {28, 62}, {43, 45}, {35, 45}, {41, 37}}, { color = gold })
        elseif kind == "fog" then
            for i = 0, 1 do g:rect(10 + i * 8, 49 + i * 7, 36, 4, { corner = 2, color = ice }) end
        elseif kind == "snow" or kind == "rain" then
            for x = 20, 48, 14 do
                if kind == "snow" then disc(g, x, x == 34 and 57 or 52, 3.5, ice)
                else g:line(x, 48, x - 4, 59, { color = sky_blue, width = 4 }) end
            end
        end
    end, { key = key or "sky", frame = { w = size, h = size } })
end

local skies = {
    clear = { "#1169B0", "#58B0E9", "#102653", "#424784" },
    cloud = { "#236BA1", "#87ACCA", "#172C52", "#4B5B8B" },
    overcast = { "#435C78", "#8CA5B7", "#232F48", "#495F7B" },
    fog = { "#657E88", "#B2C4C3", "#253B49", "#57707C" },
    rain = { "#174568", "#4484A2", "#0F1C3F", "#28526B" },
    storm = { "#272954", "#75577F", "#16152F", "#574070" },
    snow = { "#36668B", "#ABD4E6", "#182D4E", "#55749E" },
}

-- 收起胶囊的深色天气背景（可选，默认关闭）。全部画笔颜色相对亮度不超过 0.16，
-- 经透明叠加与渐变后最亮也只有 0.16：白字对比度 >= 1.05 / (0.16 + 0.05) = 5.0:1，高于 WCAG AA 的 4.5:1。
local CAPSULE_MAX_LUMINANCE = 0.16
local capsule_skies = {
    clear = { day = { "#0A2A4D", "#123E68" }, night = { "#050D24", "#0E1938" } },
    cloud = { day = { "#12293F", "#1D3B55" }, night = { "#081223", "#131F36" } },
    overcast = { day = { "#1A2738", "#243447" }, night = { "#0B111C", "#161F2D" } },
    fog = { day = { "#1D2C33", "#2A3B42" }, night = { "#0C1418", "#162126" } },
    rain = { day = { "#0A2236", "#113450" }, night = { "#06101F", "#0D1E33" } },
    storm = { day = { "#13122B", "#241F3D" }, night = { "#07061A", "#151129" } },
    snow = { day = { "#142A40", "#1E3D58" }, night = { "#0A1729", "#12263D" } },
}
local capsule_ink = {
    end_base = "#06101F",
    horizon_a = "#05101E",
    horizon_b = "#030A14",
    veil = "#00050C",
    star = "#4C6887",
    moon = "#4C6887",
    cloud = "#2B4560",
    cloud_rain = "#1F3450",
    haze = "#243C55",
    glow_day = "#6B5732",
    glow_night = "#39456E",
    storm_glow = "#4A3F78",
    lightning = "#6F659E",
    snow_a = "#486E88",
    snow_b = "#3D5D75",
    rain_a = "#3F6E8C",
    rain_b = "#2F536B",
    fog = "#3D5C6B",
}

local function relative_luminance(hex)
    local r, g, b = hex:match("^#(%x%x)(%x%x)(%x%x)$")
    local function channel(value)
        local v = tonumber(value, 16) / 255
        return v <= 0.03928 and v / 12.92 or ((v + 0.055) / 1.055) ^ 2.4
    end
    return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
end

-- 加载时核对全部深色背景与装饰色，避免以后调色时无意引入过亮颜色。
for kind, by_day in pairs(capsule_skies) do
    for phase, colors in pairs(by_day) do
        for _, hex in ipairs(colors) do
            assert(relative_luminance(hex) <= CAPSULE_MAX_LUMINANCE,
                "capsule sky too bright: " .. kind .. " " .. phase .. " " .. hex)
        end
    end
end
for name, hex in pairs(capsule_ink) do
    assert(relative_luminance(hex) <= CAPSULE_MAX_LUMINANCE, "capsule ink too bright: " .. name)
end

local function capsule_backdrop(kind, day)
    local colors = (capsule_skies[kind] or capsule_skies.overcast)[day and "day" or "night"]
    local ink = capsule_ink
    local zenith, horizon = colors[1], colors[2]
    local clear, snow, rain = kind == "clear", kind == "snow", kind == "rain" or kind == "storm"
    local seed = 7919
    local function random(n)
        seed = seed * 48271 % 2147483647
        return seed % n
    end
    local function haze(g, x, y, r, tint)
        g:rect(x - r, y - r, r * 2, r * 2, { color = g:radial_gradient(x, y, r, {{0, tint}, {1, ink.end_base .. "00"}}) })
    end
    local sky = ui.canvas(640, 34, function(g)
        g:rect(0, 0, 640, 34, { color = g:linear_gradient(0, 0, 0, 34,
            {{0, zenith}, {0.7, horizon}, {1, ink.end_base}}) })
        if not day and (clear or kind == "cloud") then
            for i = 1, 28 do disc(g, random(640), random(32), i % 4 == 0 and 0.8 or 0.5, ink.star) end
        end
        if clear or kind == "cloud" then
            local glow = g:radial_gradient(330, 4, 120,
                {{0, day and ink.glow_day or ink.glow_night},
                    {0.45, day and ink.glow_day .. "99" or ink.glow_night .. "99"}, {1, ink.end_base .. "00"}})
            g:rect(0, 0, 640, 34, { color = glow })
            if not day then disc(g, 330, 9, 6, ink.moon) end
        elseif kind == "storm" then
            g:rect(0, 0, 640, 34, { color = g:radial_gradient(360, 12, 90,
                {{0, ink.storm_glow}, {1, ink.end_base .. "00"}}) })
            g:fill({{392, 0}, {376, 17}, {385, 15}, {371, 34}, {395, 12}, {385, 14}, {400, 0}},
                { color = ink.lightning })
        end
        g:fill({{0, 27}, {82, 22}, {170, 26}, {260, 21}, {356, 27}, {470, 22}, {560, 25}, {640, 21},
            {640, 34}, {0, 34}}, { color = ink.horizon_a })
        g:fill({{0, 30}, {110, 26}, {230, 30}, {360, 25}, {500, 29}, {640, 25},
            {640, 34}, {0, 34}}, { color = ink.horizon_b })
    end, { key = "capsule-sky" })
    local clouds = ui.canvas(640, 34, function(g)
        local tint = clear and ink.cloud or rain and ink.cloud_rain or ink.haze
        for i = 1, clear and 9 or 14 do
            local x, y, r = 30 + random(580), 4 + random(24), 8 + random(7)
            for j = -1, 1 do
                local cx, cy, radius = x + j * 7, y + math.abs(j) * 3, r - math.abs(j) * 3
                haze(g, cx, cy, radius, tint)
                if cx < radius then haze(g, cx + 640, cy, radius, tint) end
                if cx + radius > 640 then haze(g, cx - 640, cy, radius, tint) end
            end
        end
    end, { key = "capsule-clouds", scroll = { axis = "x", period_ms = rain and 16000 or 36000 } })
    local air = ui.canvas(640, 34, function(g)
        if snow or rain then
            for i = 1, 72 do
                local x, y = 6 + random(628), random(34)
                if snow then
                    disc(g, x, y, 0.6 + random(10) / 10, i % 3 == 0 and ink.snow_a or ink.snow_b)
                else
                    local length = 5 + random(5)
                    local stroke = { width = 0.8 + i % 2 * 0.4, color = i % 3 == 0 and ink.rain_a or ink.rain_b }
                    g:line(x, y, x - 2, y + length, stroke)
                    if y + length > 34 then g:line(x, y - 34, x - 2, y + length - 34, stroke) end
                end
            end
        else
            for i = 1, 10 do
                local x, y, r = 30 + random(580), 4 + random(26), 7 + random(7)
                haze(g, x, y, r, ink.haze)
            end
            if kind == "fog" then
                for i = 1, 14 do g:rect(random(560), random(28), 80 + random(60), 1.5 + random(2),
                    { corner = 1.5, color = ink.fog }) end
            end
        end
    end, { key = "capsule-air", scroll = { axis = (snow or rain) and "y" or "x",
        period_ms = snow and 7300 or rain and 1400 or clear and 55000 or 24000 } })
    local veil = ui.canvas(640, 34, function(g)
        g:rect(0, 0, 640, 34, { color = g:linear_gradient(0, 0, 640, 0,
            {{0, ink.veil .. "73"}, {0.5, ink.veil .. "38"}, {1, ink.veil .. "73"}}) })
    end, { key = "capsule-veil" })
    return ui.zstack { sky, clouds, air, veil }
end

-- 只保留当前天色，切换预报和详情时复用同一组画布与渐变。
local sky_kind, sky_day, background, body_background
local function backdrop(kind, day)
    local same_sky = sky_kind == kind and sky_day == day
    -- 设置热更新不重载插件；天色未变时只增删胶囊背景，复用展开体画布。
    if not island.settings.capsule_background then
        body_background = nil
    elseif not same_sky or not body_background then
        body_background = capsule_backdrop(kind, day)
    end
    if same_sky then return background, body_background end
    local clear, snow, rain = kind == "clear", kind == "snow", kind == "rain" or kind == "storm"
    local palette = skies[kind] or skies.overcast
    local zenith, horizon = palette[day and 1 or 3], palette[day and 2 or 4]
    local seed = 1583
    local function random(n)
        seed = seed * 48271 % 2147483647
        return seed % n
    end
    local sky = ui.canvas(480, 260, function(g)
        g:rect(0, 0, 480, 260, { color = g:linear_gradient(0, 0, 0, 260,
            {{0, zenith}, {0.6, horizon}, {1, "#142641"}}) })
        if not day and (clear or kind == "cloud") then
            for i = 1, 42 do disc(g, random(480), random(130), i % 4 == 0 and 1 or 0.6, "#D9F2FFBB") end
        end
        if clear or kind == "cloud" then
            local glow = g:radial_gradient(222, 17, 118,
                {{0, day and "#FFF6BD" or "#BAD0FF99"}, {0.06, day and "#FFF2B2EF" or "#BAD0FF85"},
                    {0.14, day and "#FFE19A99" or "#BAD0FF60"}, {0.4, day and "#FFE19A33" or "#BAD0FF28"}, {1, "#00000000"}})
            g:rect(0, 0, 480, 150, { color = glow })
            if not day then moon(g, 222, 17, 12) end
        elseif kind == "storm" then
            g:rect(0, 0, 480, 260, { color = g:radial_gradient(270, 65, 130,
                {{0, "#DBB8FF72"}, {1, "#DBB8FF00"}}) })
            g:fill({{295, 0}, {250, 59}, {270, 53}, {232, 108}, {283, 44}, {263, 50}, {303, 0}},
                { color = "#E5D6FF55" })
        end
        g:fill({{0, 186}, {62, 132}, {128, 176}, {177, 150}, {245, 179}, {325, 126}, {357, 144},
            {404, 117}, {480, 164}, {480, 260}, {0, 260}}, { color = "#0A213646" })
        g:fill({{0, 162}, {73, 197}, {133, 188}, {212, 212}, {283, 177}, {370, 194}, {480, 159},
            {480, 260}, {0, 260}}, { color = "#081B324D" })
    end, { key = "horizon" })
    -- 径向渐变在半径外已完全透明，不再给每团云单独裁圆。
    local function haze(g, x, y, r, tint)
        g:rect(x - r, y - r, r * 2, r * 2, { color = g:radial_gradient(x, y, r, {{0, tint}, {1, "#00000000"}}) })
    end
    local clouds = ui.canvas(480, 260, function(g)
        local tint = clear and "#F4FBFF30" or rain and "#09183199" or "#E7F1FF61"
        for i = 1, clear and 5 or 9 do
            local x, y, r = 72 + random(336), random(158), 32 + random(34)
            for j = -1, 1 do
                local cx, cy, radius = x + j * 35, y + math.abs(j) * 18, r - math.abs(j) * 16
                haze(g, cx, cy, radius, tint)
                if cx < radius then haze(g, cx + 480, cy, radius, tint) end
                if cx + radius > 480 then haze(g, cx - 480, cy, radius, tint) end
            end
        end
    end, { key = "clouds", scroll = { axis = "x", period_ms = rain and 16000 or 36000 } })
    local air = ui.canvas(480, 260, function(g)
        if snow or rain then
            for i = 1, 84 do
                local x, y = 9 + random(466), 3 + random(255)
                if snow then
                    disc(g, x, y, 0.8 + random(16) / 10, i % 3 == 0 and "#F5FBFFB8" or "#D9F2FF70")
                else
                    local length = 10 + random(13)
                    local stroke = { width = 1 + i % 2 * 0.5, color = i % 3 == 0 and "#A3D9FF87" or "#A3D9FF52" }
                    g:line(x, y, x - 5, y + length, stroke)
                    if y + length > 260 then g:line(x, y - 260, x - 5, y + length - 260, stroke) end
                end
            end
        else
            for i = 1, 8 do
                local x, y, r = 55 + random(370), random(180), 28 + random(27)
                haze(g, x, y, r, "#C9E6FF33")
            end
            if kind == "fog" then
                for i = 1, 14 do g:rect(random(300), random(200), 180, 3 + random(10),
                    { corner = 6, color = "#E1F5F832" }) end
            end
        end
    end, { key = "air", scroll = { axis = (snow or rain) and "y" or "x",
        period_ms = snow and 7300 or rain and 1400 or clear and 55000 or 24000 } })
    -- 保留顶部天光，将读数与移动图层隔开。轮廓由宿主按实时岛形裁剪。
    local shade = ui.canvas(480, 260, function(g)
        g:rect(0, 0, 480, 260, { color = g:linear_gradient(0, 0, 0, 260,
            {{0, "#0714233A"}, {0.14, "#0211227A"}, {0.28, "#02112281"},
                {0.48, "#000B1A99"}, {1, "#000713DB"}}) })
        g:rect(0, 0, 480, 260, { color = g:linear_gradient(0, 0, 480, 0,
            {{0, "#0007176B"}, {0.30, "#00071740"}, {0.46, "#00071724"}, {0.66, "#00071740"}, {1, "#00071766"}}) })
    end, { key = "shade" })
    sky_kind, sky_day = kind, day
    background = ui.zstack { sky, clouds, air, shade }
    return background, body_background
end

local function number(x, low, high)
    if type(x) == "number" and x >= low and x <= high then return x end
end

local function label(value)
    return type(value) == "string" and #value <= 160 and value:find("%S") and not value:find("%c") and value
end

local function hhmm(value)
    if type(value) == "string" and value:match("^[0-2]%d:[0-5]%d$") and value < "24" then return value end
end

local function clock(value)
    if type(value) ~= "string" then return end
    -- 各源均给出城市当地时间，带时区偏移和秒的读数也不转换为设备时间。
    local stamp = value:gsub("[+-][01]%d:[0-5]%d$", "")
    local time = stamp:match("^%d%d%d%d%-%d%d%-%d%dT(.+)$")
    return time and hhmm(time:sub(1, 5))
end

-- 接口已按城市时区给出日期，不能用设备时区推算明天。
local function future_date(value, today)
    if type(value) ~= "string" or value <= today then return end
    local m, d = value:match("^%d%d%d%d%-(%d%d)%-(%d%d)$")
    if m and m >= "01" and m <= "12" and d >= "01" and d <= "31" then return m .. "/" .. d end
end

local function celsius(value)
    return number(value, -150, 100)
end

local function degrees(value)
    return celsius(value) and ("%.0f°"):format(value):gsub("^-0°", "0°")
end

local function speed(value)
    return value and ("%.1f m/s"):format(value)
end

local function set_range(s, temp, low, high)
    s.low, s.high = degrees(low), degrees(high)
    -- 实况与日预报可能来自不同轮次；用原始温度定位，超界贴边，缺测或等温时不画温标。
    if s.low and s.high and high > low then
        s.position = math.max(0, math.min(1, (temp - low) / (high - low)))
    end
end

-- JSON 缺测会留下空位，按原下标读取各列；时间无效时整组读数留空。
local function row(index)
    return function(column)
        if index and type(column) == "table" then return column[index] end
    end
end

local function decode_meteo(data)
    local c = data and data.current
    local time = type(c) == "table" and clock(c.time)
    local temperature = time and degrees(c.temperature_2m)
    if not temperature then return end
    local direction, velocity = number(c.wind_direction_10m, 0, 360), number(c.wind_speed_10m, 0, 200)
    local visibility = number(c.visibility, 0, 1000000)
    local daily = type(data.daily) == "table" and data.daily or {}
    local date = c.time:sub(1, 10)
    local today = row(type(daily.time) == "table" and daily.time[1] == date and 1)
    local s = {
        at = time, day = c.is_day == 1, kind = scene(c.weather_code),
        weather = conditions[c.weather_code] or "天气未知", temperature = temperature,
        feels = degrees(c.apparent_temperature),
        sunrise = clock(today(daily.sunrise)), sunset = clock(today(daily.sunset)), uv = number(c.uv_index, 0, 100),
        wind = velocity == 0 and "静风" or direction and winds[math.floor(direction / 45 + 0.5) % 8 + 1],
        speed = velocity, extra = "阵风", extra_value = speed(number(c.wind_gusts_10m, 0, 200)),
        humidity = number(c.relative_humidity_2m, 0, 100), visibility = visibility and visibility / 1000,
        hours = { amount_label = "雨量 mm" }, days = {},
    }
    set_range(s, c.temperature_2m, today(daily.temperature_2m_min), today(daily.temperature_2m_max))
    local h = type(data.hourly) == "table" and data.hourly or {}
    -- 首列分别是当前小时和今天，预报从下一整点和明天开始。
    for i = 2, 7 do
        local at = type(h.time) == "table" and clock(h.time[i])
        local read = row(at and i)
        local rain, showers = number(read(h.rain), 0, 1000), number(read(h.showers), 0, 1000)
        s.hours[i - 1] = { at = at or "—", chance = number(read(h.precipitation_probability), 0, 100),
            amount = rain and showers and rain + showers, temperature = celsius(read(h.temperature_2m)),
            kind = scene(read(h.weather_code)), day = read(h.is_day) == 1 }
        local when = type(daily.time) == "table" and future_date(daily.time[i], date)
        local day = row(when and i)
        s.days[i - 1] = { at = when or "—", chance = number(day(daily.precipitation_probability_max), 0, 100),
            low = celsius(day(daily.temperature_2m_min)), high = celsius(day(daily.temperature_2m_max)),
            kind = scene(day(daily.weather_code)), day = true }
    end
    return s
end

-- 和风的晴、多云图标区分昼夜；其余天气按当地日出日落选择背景。
local function stone_scene(icon, at, sunrise, sunset)
    local code = tonumber(icon) or -1
    if code == 100 or code == 150 then return "clear", code == 100 end
    if code >= 101 and code <= 103 or code >= 151 and code <= 153 then return "cloud", code < 150 end
    -- shortcut: 缺日照数据时以当地 6–18 点估算昼夜，接口提供昼夜标志后改用标志。
    local day = at and at >= (sunrise or "06:00") and at < (sunset or "18:00")
    if code == 104 then return "overcast", day end
    if code >= 302 and code <= 304 then return "storm", day end
    if code >= 300 and code < 400 then return "rain", day end
    if code >= 400 and code < 500 then return "snow", day end
    if code >= 500 and code <= 515 then return "fog", day end
    return "unknown", day
end

local function stone_data(reply)
    if reply and tonumber(reply.code) == 200 and type(reply.data) == "table" then return reply.data end
    return {}
end

local function record(list, i)
    return type(list[i]) == "table" and list[i] or {}
end

local function decode_stoeaves(realtime, hourly, daily)
    local c, hours, days = stone_data(realtime), stone_data(hourly), stone_data(daily)
    local at, temp = clock(c.obsTime), tonumber(c.temp)
    local temperature = at and degrees(temp)
    if not temperature then return end
    local date, stamp = c.obsTime:sub(1, 10), c.obsTime:sub(1, 16)
    -- 三份数据可跨整点或午夜更新。只认同日的温差和日照，不把明天当今天。
    local today, offset = {}, 0
    for i = 1, 7 do
        local d = record(days, i)
        if d.fxDate == date then today, offset = d, i; break end
    end
    -- 和风风速是 km/h，统一换算为 m/s；能见度已是 km。
    local velocity, pressure = number(tonumber(c.windSpeed), 0, 720), number(tonumber(c.pressure), 0, 1200)
    local s = {
        at = at, temperature = temperature, feels = degrees(tonumber(c.feelsLike)),
        weather = label(c.text) or "天气未知", wind = velocity == 0 and "静风" or label(c.windDir),
        speed = velocity and velocity / 3.6, extra = "气压", extra_value = pressure and ("%.0f hPa"):format(pressure),
        humidity = number(tonumber(c.humidity), 0, 100), visibility = number(tonumber(c.vis), 0, 1000),
        sunrise = hhmm(today.sunrise), sunset = hhmm(today.sunset),
        uv = number(tonumber(today.uvIndex), 0, 100), uv_label = "今日紫外线",
    }
    s.kind, s.day = stone_scene(c.icon, at, s.sunrise, s.sunset)
    set_range(s, temp, tonumber(today.tempMin), tonumber(today.tempMax))
    -- 24h 通常从下一整点开始，只跳过已过期的开头，缺测不挪动后续列。
    local first = 1
    while first <= 24 do
        local value = record(hours, first).fxTime
        if not clock(value) or value:sub(1, 16) > stamp then break end
        first = first + 1
    end
    local hcols, dcols = { amount_label = "降水 mm" }, { amount_label = "降水 mm" }
    for i = 1, 6 do
        local h, d = record(hours, first + i - 1), record(days, offset + i)
        local time, when = clock(h.fxTime), future_date(d.fxDate, date)
        if time and h.fxTime:sub(1, 16) > stamp then s.hours = hcols else h, time = {}, nil end
        if when then s.days = dcols else d = {} end
        local kind, day = stone_scene(h.icon, time)
        hcols[i] = { at = time or "—", temperature = celsius(tonumber(h.temp)), kind = kind, day = day,
            chance = number(tonumber(h.pop), 0, 100), amount = number(tonumber(h.precip), 0, 1000) }
        dcols[i] = { at = when or "—", low = celsius(tonumber(d.tempMin)), high = celsius(tonumber(d.tempMax)),
            kind = stone_scene(d.iconDay), day = true, amount = number(tonumber(d.precip), 0, 3000) }
    end
    return s
end

-- 小米天气（weatherapi.market.xiaomi.com/wtr-v3）只服务中国大陆的地点。天气代码与中国天气网一致。
local xiaomi_codes = {
    [0] = 0, [1] = 2, [2] = 3, [3] = 80, [4] = 95, [5] = 96, [6] = 68,
    [7] = 61, [8] = 63, [9] = 65, [10] = 65, [11] = 65, [12] = 65, [13] = 85, [14] = 71,
    [15] = 73, [16] = 75, [17] = 38, [18] = 45, [19] = 66, [20] = 9, [21] = 63, [22] = 65,
    [23] = 65, [24] = 65, [25] = 65, [26] = 73, [27] = 75, [28] = 38, [29] = 6, [30] = 7,
    [31] = 34, [32] = 47, [49] = 47, [53] = 5, [54] = 5, [55] = 5, [56] = 5, [57] = 47, [58] = 47,
    [301] = 61, [302] = 71,
}

local function xiaomi_number(value)
    if type(value) == "number" then
        return value == value and value ~= math.huge and value ~= -math.huge and value or nil
    end
    if type(value) ~= "string" then return end
    local text = value:match("^%s*(.-)%s*$")
    if text == "" or text:find("%s") then return end
    local parsed = tonumber(text)
    return parsed and parsed == parsed and parsed ~= math.huge and parsed ~= -math.huge and parsed or nil
end

local function xiaomi_values(parent, name)
    local box = type(parent) == "table" and parent[name] or nil
    local values = type(box) == "table" and box.value or nil
    return type(values) == "table" and values or {}
end

local function xiaomi_code(value)
    if type(value) == "number" then value = tostring(value) end
    if type(value) ~= "string" then return end
    local text = value:match("^%s*(.-)%s*$")
    if text == "" then return end
    local first = text:sub(1, 1)
    if first == "d" or first == "n" then text = text:sub(2) end
    local code = tonumber(text)
    return code and xiaomi_codes[code] or nil
end

local function xiaomi_percent(value)
    local n = xiaomi_number(value)
    if n and n >= 0 and n <= 100 then return math.floor(n + 0.5) end
end

local function date_only(value)
    return type(value) == "string" and value:match("^(%d%d%d%d%-%d%d%-%d%d)") or nil
end

local function add_days(date, offset)
    local y, m, d = date:match("^(%d%d%d%d)%-(%d%d)%-(%d%d)$")
    if not y then return end
    return os.date("%Y-%m-%d", os.time {
        year = tonumber(y), month = tonumber(m), day = tonumber(d) + offset, hour = 12,
    })
end

local function day_part(at, sunrise, sunset)
    if type(at) ~= "string" then return true end
    if sunrise and sunset and sunrise < sunset then return at >= sunrise and at < sunset end
    local hour = tonumber(at:sub(1, 2))
    return hour ~= nil and hour >= 6 and hour < 18 or false
end

local function xiaomi_hours(source, sunrise, sunset)
    local box = type(source) == "table" and source.temperature or nil
    if type(box) ~= "table" then return {} end
    local start = clock(box.pubTime)
    local temps = xiaomi_values(source, "temperature")
    if not start or #temps == 0 then return {} end
    local weathers = xiaomi_values(source, "weather")
    local chances = xiaomi_values(source, "precipitationProbability")
    local winds = xiaomi_values(source, "wind")
    local start_hour, start_minute = tonumber(start:sub(1, 2)), tonumber(start:sub(4, 5))
    if not start_hour or not start_minute then return {} end
    local rows, date = {}, date_only(box.pubTime)
    for i = 1, math.min(#temps, 6) do
        local wind = type(winds[i]) == "table" and winds[i] or nil
        if start_hour + i - 1 == 24 then date = add_days(date, 1) end
        local at = ("%02d:%02d"):format((start_hour + i - 1) % 24, start_minute)
        local code = xiaomi_code(weathers[i])
        -- 风速和温度可能不同步，不能用风的时间覆盖温度列。小米风速由 km/h 换算为 m/s。
        local kmh = wind and date_only(wind.datetime) == date and clock(wind.datetime) == at
            and number(xiaomi_number(wind.speed), 0, 720)
        rows[#rows + 1] = {
            at = at, chance = xiaomi_percent(chances[i]),
            speed = kmh and kmh / 3.6,
            temperature = celsius(xiaomi_number(temps[i])), kind = scene(code),
            day = day_part(at, sunrise, sunset),
        }
    end
    return rows
end

local function decode_xiaomi(all, hourly)
    if type(all) ~= "table" then return end
    local c = type(all.current) == "table" and all.current or {}
    local function value(name)
        local box = c[name]
        return type(box) == "table" and xiaomi_number(box.value) or nil
    end
    local at = clock(c.pubTime)
    local temp = value("temperature")
    local temperature = at and temp and degrees(temp)
    if not temperature then return end
    local daily = type(all.forecastDaily) == "table" and all.forecastDaily or {}
    local start_date = date_only(c.pubTime) or date_only(daily.pubTime)
    if not start_date then return end
    local d_temps = xiaomi_values(daily, "temperature")
    local d_weather = xiaomi_values(daily, "weather")
    local d_sun = xiaomi_values(daily, "sunRiseSet")
    local d_rain = xiaomi_values(daily, "precipitationProbability")
    local count = math.max(#d_temps, #d_weather, #d_sun)
    local function sun_of(i)
        local row = type(d_sun[i]) == "table" and d_sun[i] or {}
        return clock(row.from), clock(row.to)
    end
    local function date_of(i)
        local row = type(d_sun[i]) == "table" and d_sun[i] or {}
        return date_only(row.from) or add_days(start_date, i - 1)
    end
    local sunrise, sunset, low, high
    for i = 1, count do
        if date_of(i) == start_date then
            local row = type(d_temps[i]) == "table" and d_temps[i] or {}
            sunrise, sunset = sun_of(i)
            high, low = xiaomi_number(row.from), xiaomi_number(row.to)
            break
        end
    end
    local wind = type(c.wind) == "table" and c.wind or {}
    local direction = type(wind.direction) == "table" and xiaomi_number(wind.direction.value) or nil
    local kmh = type(wind.speed) == "table" and xiaomi_number(wind.speed.value) or nil
    local speed = number(kmh and kmh / 3.6, 0, 200)
    local code = xiaomi_code(c.weather)
    local raw = type(c.weather) == "string" and c.weather:match("^%s*([dn])") or nil
    local day
    if raw then day = raw == "d" else day = day_part(at, sunrise, sunset) end
    local humidity = number(value("humidity"), 0, 100)
    local pressure = number(value("pressure"), 0, 1200)
    local visibility = number(value("visibility"), 0, 1000)
    local uv = number(xiaomi_number(c.uvIndex), 0, 100)
    local s = {
        at = at, day = day, kind = scene(code),
        weather = conditions[code] or "天气未知", temperature = temperature,
        feels = degrees(value("feelsLike")),
        sunrise = sunrise, sunset = sunset, uv = uv, uv_label = "今日紫外线",
        wind = kmh == 0 and "静风" or direction and winds[math.floor(direction / 45 + 0.5) % 8 + 1],
        speed = speed, extra = "气压", extra_value = pressure and ("%.0f hPa"):format(pressure),
        humidity = humidity, visibility = visibility,
    }
    set_range(s, temp, low, high)
    -- 小米有时返回空能见度，优先用同日发布的空气质量指数补位。
    local air = all.aqi
    if not visibility and type(air) == "table" and date_only(air.pubTime) == start_date and clock(air.pubTime) then
        s.aqi = number(xiaomi_number(air.aqi), 0, 500)
    end
    local hours = xiaomi_hours(hourly, sunrise, sunset)
    if #hours == 0 then hours = xiaomi_hours(all.forecastHourly, sunrise, sunset) end
    if #hours > 0 then s.hours = hours end
    local days = {}
    for i = 1, count do
        local when = future_date(date_of(i), start_date)
        if when and #days < 6 then
            local t = type(d_temps[i]) == "table" and d_temps[i] or {}
            local w = type(d_weather[i]) == "table" and d_weather[i] or {}
            days[#days + 1] = {
                at = when, low = celsius(xiaomi_number(t.to)), high = celsius(xiaomi_number(t.from)),
                kind = scene(xiaomi_code(w.from)), day = true, chance = xiaomi_percent(d_rain[i]),
            }
        end
    end
    if #days > 0 then s.days = days end
    return s
end

local function location(place)
    return place and ("%.5f,%.5f"):format(place.latitude, place.longitude)
end

local function caption(value, tint)
    return ui.text(value, { style = "caption", color = tint or ice })
end

local function metric(value, tint)
    return ui.text(value, { style = "metric", color = tint or color.primary, transition = "numeric" })
end

local function temperature_range(d)
    local function row(label, value, tint)
        return ui.hstack { frame = { w = "fill" }, caption(label, tint), ui.spacer(), metric(value or "—") }
    end
    return ui.hstack { spacing = gap.inline, frame = { w = 78 },
        ui.vstack { spacing = gap.inline, frame = { w = "fill" },
            row("最高", d.high, gold), row("最低", d.low, sky_blue) },
        d.position and ui.canvas(8, 38, function(g)
            g:rect(2, 2, 4, 34, { corner = 2, color = g:linear_gradient(0, 0, 0, 38,
                {{0, gold}, {0.5, ice}, {1, sky_blue}}) })
            local y = 34 - 30 * d.position
            disc(g, 4, y, 4, "#10243F")
            disc(g, 4, y, 2.75, color.primary)
        end, { key = "range", shrink = false }) or nil,
    }
end

-- 四项实况固定在预报上方。用数据本身决定第四项，故障回退时也能跟随实际来源。
local function observations(d)
    local function reading(name, value, draw)
        return ui.vstack { spacing = 3, frame = { w = "fill" },
            ui.hstack { spacing = 4, ui.canvas(16, 14, draw), caption(name) },
            metric(value or "—") }
    end
    local pen = { color = sky_blue, width = 1.4 }
    local function gauge(g)
        g:arc(8, 8, 5.8, 150, 240, pen)
        g:line(8, 9, 11, 5, pen)
        disc(g, 8, 9, 1.5, sky_blue)
    end
    return ui.zstack { key = "observations", frame = { w = "fill", h = 48 },
        ui.canvas(512, 48, function(g)
            g:rect(0, 0, 512, 48, { corner = 16, color = "#DBF2FF13" })
            for x = 128, 384, 128 do g:line(x, 12, x, 36, { color = "#DBF2FF29", width = 1 }) end
        end, { frame = { w = "fill" } }),
        ui.hstack { frame = { w = "fill" },
            reading(d.wind or "风速", speed(d.speed), wind),
            reading("相对湿度", d.humidity and ("%.0f%%"):format(d.humidity), function(g)
                g:bezier({{8, 1}, {-6, 16}, {22, 16}, {8, 1}}, pen)
            end),
            d.aqi and reading("空气质量", ("AQI %.0f"):format(d.aqi), function(g)
                for i = 1, 3 do g:rect(i * 4 - 1, 13 - 4 * i, 2, 4 * i, { corner = 1, color = sky_blue }) end
            end) or reading("能见度", d.visibility and ("%.1f km"):format(d.visibility), function(g)
                g:bezier({{1, 7}, {5, 1}, {11, 1}, {15, 7}}, pen)
                g:bezier({{1, 7}, {5, 13}, {11, 13}, {15, 7}}, pen)
                disc(g, 8, 7, 2, sky_blue)
            end),
            reading(d.extra, d.extra_value, d.extra == "阵风" and wind or gauge) },
    }
end

local function trend(series, daily)
    -- 按原始温度共用纵轴，等温时居中。横坐标与等宽的预报列一一对应。
    local fields = daily and { "high", "low" } or { "temperature" }
    local low, high = math.huge, -math.huge
    for _, item in ipairs(series) do
        for _, field in ipairs(fields) do
            local t = item[field]
            if t then low, high = math.min(low, t), math.max(high, t) end
        end
    end
    return ui.canvas(420, 36, function(g)
        local step = 420 / #series
        for i = 1, #series do
            local x = (i - 0.5) * step
            g:line(x, 0, x, 36, { color = "#D9F2FF25", width = 1 })
        end
        for _, field in ipairs(fields) do
            local tint = field == "low" and sky_blue or gold
            local prev
            for i, item in ipairs(series) do
                local t = item[field]
                local x = (i - 0.5) * step
                local y = t and (high == low and 18 or 5 + 26 * (high - t) / (high - low))
                -- 相邻点之间用水平切线，避免曲线超出预报范围；缺测处断开。
                if prev and y then
                    local mid = x - step / 2
                    g:bezier({{x - step, prev}, {mid, prev}, {mid, y}, {x, y}}, { width = 2, color = tint })
                end
                if y then disc(g, x, y, 3, tint) end
                prev = y
            end
        end
    end, { key = "trend", frame = { w = "fill" }, padding = { left = 60 } })
end

local function chart(d, daily)
    local series = d[daily and "days" or "hours"]
    if not series then return ui.text((daily and "逐日" or "逐时") .. "预报暂不可用，请刷新") end
    local top, bottom = { frame = { w = "fill" } }, { frame = { w = "fill" } }
    -- 整行没有读数就省略；单个时段缺测则在原列占位。零降水也是有效数据。
    local chance, amount, wind
    for _, item in ipairs(series) do
        chance, amount, wind = chance or item.chance, amount or item.amount, wind or item.speed
    end
    local last_label = amount and series.amount_label or wind and "风速 m/s" or daily and chance and "降水概率"
    local function column(at, sky, first, second, last)
        local header = #top == 0
        local frame = { w = header and 60 or "fill" }
        top[#top + 1] = ui.vstack { frame = frame, shrink = not header, spacing = 4,
            caption(at), sky, metric(first, gold) }
        bottom[#bottom + 1] = ui.vstack { frame = frame, shrink = not header, spacing = 4,
            second and metric(second, sky_blue) or nil, last and caption(last) or nil }
    end
    local weather = ui.text("天气", { style = "caption", color = ice, frame = { h = 26 } })
    if daily then column("当地日期", weather, "最高气温", "最低气温", last_label)
    else column("当地时间", weather, "气温", chance and "降水概率", last_label) end
    for i, item in ipairs(series) do
        local sky = item.kind ~= "unknown" and icon(item.kind, item.day, 26, (daily and "day:" or "hour:") .. i)
            or ui.text("—", { frame = { h = 26 } })
        local pop = item.chance and ("%.0f%%"):format(item.chance) or "—"
        local value = item.amount or item.speed
        local last
        if amount or wind then last = value and ("%.1f"):format(value) or "—"
        elseif daily and chance then last = pop end
        if daily then column(item.at, sky, degrees(item.high) or "—", degrees(item.low) or "—", last)
        else column(item.at, sky, degrees(item.temperature) or "—", chance and pop, last) end
    end
    -- 窄屏末列比行标题窄，右侧多留空，保证首末行读数中心仍在圆角按钮内。
    return ui.vstack { frame = { w = "fill" }, padding = { left = 12, right = 26 }, spacing = 4,
        ui.hstack(top), trend(series, daily), (daily or chance or last_label) and ui.hstack(bottom) or nil }
end

local function open(url)
    -- 只打开固定链接或按已校验的预警编号构造的官网链接。
    local ffi = require "ffi"
    ffi.cdef[[intptr_t __stdcall ShellExecuteA(void *, const char *, const char *, const char *, const char *, int);]]
    return ffi.load("shell32").ShellExecuteA(nil, "open", url, nil, nil, 1) > 32
end

local function details(d)
    local function minutes(time)
        return tonumber(time:sub(1, 2)) * 60 + tonumber(time:sub(4, 5))
    end
    local duration, arc
    -- 用同一天的当地日出日落和实况时间标记白昼进度；夜间不虚构太阳位置。
    if d.sunrise and d.sunset and d.sunrise < d.sunset then
        local start = minutes(d.sunrise)
        duration = minutes(d.sunset) - start
        local t = (minutes(d.at) - start) / duration
        arc = ui.canvas(512, 64, function(g)
            -- 两端对齐下方日出、日落列，亮点沿同一条二次贝塞尔曲线定位。
            g:line(30, 56, 482, 56, { color = "#D9F2FF40", width = 1 })
            g:bezier({{64, 56}, {256, -36}, {448, 56}}, { color = gold .. "B3", width = 2 })
            for _, x in ipairs { 64, 448 } do disc(g, x, 56, 3, gold) end
            if t >= 0 and t <= 1 then
                local x, y = 64 + 384 * t, 56 - 184 * t * (1 - t)
                disc(g, x, y, 10, gold .. "44")
                disc(g, x, y, 6, gold)
            end
        end, { key = "daylight", frame = { w = "fill" } })
    end
    local function reading(label, value)
        return ui.vstack { spacing = 5, frame = { w = "fill" }, caption(label), metric(value or "—") }
    end
    return ui.vstack { spacing = 16, frame = { w = "fill" },
        arc,
        ui.hstack { frame = { w = "fill" },
            reading("日出", d.sunrise),
            duration and reading("白昼时长", ("%d时%02d分"):format(math.floor(duration / 60), duration % 60)) or nil,
            reading(d.uv_label or "紫外线指数", d.uv and ("%.1f"):format(d.uv)),
            reading("日落", d.sunset) },
    }
end

local function city_page(s, first)
    local last = math.min(first + 2, #s.cities)
    -- 首页留给预报，其余七页每页三城。相邻两组的交界页共用 Key，换组后停在相接的那一端。
    local edge = first == s.group_start + 18
    local jump
    if edge and last < #s.cities then jump = last + 1
    elseif first == s.group_start and first > 1 then jump = first - 21 end
    local rows = { key = "cities:" .. (edge and first + 3 or first), spacing = gap.title, frame = { w = "fill" },
        ui.hstack { spacing = gap.controls, padding = { x = gap.columns }, frame = { h = 24 },
            caption("切换城市"), ui.spacer(), caption(("%d–%d / %d"):format(first, last, #s.cities)),
            jump and ui.button(caption(edge and "下一组" or "上一组"), function() act:set { group_start = jump } end,
                { key = "group:" .. jump, frame = { w = 56, h = 24 }, accent = "#FFFFFF55" }) or nil },
    }
    for i = first, last do
        local city, current = s.cities[i], i == s.index
        local last_report = cache[location(city)]
        local d = last_report and last_report.data
        local row = ui.hstack { spacing = gap.controls, padding = { x = 12 }, frame = { w = "fill" },
            ui.symbol(current and "Check" or "Location", { size = 14, color = current and sky_blue or ice }),
            ui.text(city.name, { style = "title", layout_priority = 1 }),
            ui.text(city.region or "", { style = "caption", color = ice, frame = { w = "fill" } }),
            current and caption("当前", sky_blue) or d and caption("上次 " .. d.at .. " · " .. d.temperature) or nil }
        rows[#rows + 1] = ui.button(row, function() activate(s.cities, i) end, {
            key = "city:" .. city.id, accessible_name = "查看" .. city.name .. (city.region or "") .. "天气",
            frame = { w = "fill", h = 52 }, accent = current and "#85D9FF80" or "#FFFFFF40" })
    end
    return ui.vstack(rows)
end

local function footnote(symbol, text, action, opts)
    opts.frame, opts.accent = { h = 30 }, "#FFFFFF38"
    return ui.button(ui.hstack { spacing = gap.inline, padding = { x = gap.controls },
        ui.symbol(symbol, { size = 12, color = ice }), caption(text) }, action, opts)
end

local function pages(s)
    local d, revision = s.data, ":" .. (s.revision or 0)
    -- 点读数查看详情或返回原表，切换预报不占选城页。
    local body = d and ui.button(s.details and details(d) or chart(d, s.daily), function()
        act:set { details = not act.state.details }
    end, { key = (s.details and "forecast" or "details") .. revision,
        accessible_name = s.details and (s.daily and "查看未来6天预报" or "查看逐时预报") or "查看天气详情",
        frame = { w = "fill", h = 146 }, accent = "#FFFFFF00" })
        or ui.zstack { frame = { w = "fill", h = 204 },
            ui.text(s.failed or "正在获取天气…") }
    local stamp = d and (s.failed and "上次 " .. d.at or d.at .. " 更新") or "重试"
    local update = footnote("Refresh", stamp, function() refresh(true) end,
        { key = "refresh" .. revision, accessible_name = "刷新天气", loading = s.loading, shrink = false })
    local switch
    if d then
        local mode = s.details and "details" or s.daily and "days" or "hours"
        switch = ui.segmented(mode, function(tab)
            -- 从详情点回读数时仍回到上一次预报，不丢失逐日选择。
            if tab == "details" then act:set { details = true }
            else act:set { details = false, daily = tab == "days" } end
        end, { key = "period" .. revision, color = sky_blue, frame = { w = 174, min_w = 120, h = 30 },
            { key = "hours", label = "逐时" }, { key = "days", label = "六天" }, { key = "details", label = "详情" } })
    end
    local note
    if d and s.details then
        local source = d.source
        note = footnote("Globe", s.source_error and "见插件偏好" or source.name, function()
            if not open(source.url) then act:set { source_error = true } end
        end, { key = "source" .. revision, accessible_name = "打开天气数据来源 " .. source.name })
    elseif #s.cities > 1 then
        note = caption("滚动选城")
    elseif d then
        note = caption(d.source.name)
    end
    -- 窄屏优先保留刷新时间和三个选项，允许长来源名称截断。
    local footer = ui.hstack { frame = { w = "fill", h = 30 }, spacing = 5, shrink = false,
        ui.hstack { frame = { min_w = 90 }, update, ui.spacer() }, switch,
        ui.hstack { frame = { min_w = 50 }, layout_priority = 1, ui.spacer(), note } }
    local home = ui.vstack { key = "overview", spacing = 10, frame = { w = "fill" },
        d and observations(d) or nil, body, footer }
    if #s.cities == 1 then return home end
    -- 翻页只切换宿主预排的视图，不触发网络请求。点选城市再换分页器 Key，回首页并同步整片天空。
    local list = { key = "weather" .. revision, home }
    for i = s.group_start, math.min(s.group_start + 18, #s.cities), 3 do
        list[#list + 1] = city_page(s, i)
    end
    return ui.pager(list)
end

local panel = { tier = "xl", w = 560, h = 350 }
local function view(s)
    local city, d = s.cities[s.index], s.data
    -- 切换预报、预警列表和正文时共用外形，避免读一条消息反复缩放。
    local bulletin = s.bulletin and warnings.bulletin(s, icon)
    if bulletin then bulletin.size = panel end
    if not city then
        local empty = p.activity { size = "s", icon = "Location", color = sky_blue, title = "天气",
            subtitle = s.locating and "正在获取位置…" or "电脑定位或手动选城",
            status = ui.text(s.locating and "定位中" or "选城市"),
            trailing = s.signals and warnings.button(s) or ui.button(ui.text("添加城市"), island.open_settings,
                { key = "add-city", accessible_name = "添加城市", accent = sky_blue, frame = { w = 88, h = 36 } }) }
        if bulletin then empty.expanded = bulletin end
        return empty
    end
    local title = city.name
    for i, other in ipairs(s.cities) do
        if i ~= s.index and other.name == city.name and city.region then
            title = title .. " · " .. city.region
            break
        end
    end
    local warning = s.failed and ui.symbol("Warning", { key = "stale", size = 14, color = color.warning }) or nil
    local badge = s.alert_tint and warnings.icon(s.alert_tint, 14) or warning
    local function sky(size)
        return d and icon(d.kind, d.day, size) or ui.symbol("Cloud", { key = "sky", size = size, color = sky_blue })
    end
    local fallback = s.failed and "暂无数据" or "更新中"
    local function temperature(style)
        return ui.text(d and d.temperature or fallback,
            { key = "temperature", style = style, transition = "numeric", shrink = false })
    end
    local small = sky(p.size.cover)
    -- 展开体始终铺满全幅天空；收起胶囊背景默认关闭，开启后使用经过对比度校验的深色版本。
    local sky_bg, body_bg
    -- 阅读预警时胶囊也停用滚动天空，避免正文静止后仍持续重绘。
    if not s.bulletin then sky_bg, body_bg = backdrop(d and d.kind or "unknown", d and d.day or false) end
    return {
        background = body_bg,
        compact = {
            -- 横排只占一个槽，拖出单独固定时胶囊才能按内容收拢。
            leading = ui.hstack { frame = { w = "fit" }, spacing = gap.inline, small, temperature("metric"), badge },
            vertical = ui.vstack { spacing = 4, small, badge or d and temperature("caption") or ui.spinner() },
        }, minimal = small,
        expanded = bulletin or {
            size = panel, header_height = 50, leading = sky(50), bottom = pages(s),
            background = sky_bg,
            center = ui.vstack { spacing = gap.title, align = "start",
                ui.hstack { spacing = s.signals and 5 or gap.columns,
                    ui.text(title, { key = "title", style = "title", frame = { min_w = 36 } }),
                    d and temperature("kpi") or nil,
                    -- 分页内容不参与胶囊迁移，预警入口常驻顶栏。
                    s.signals and warnings.button(s) or nil },
                ui.hstack { spacing = gap.controls,
                    d and ui.text(d.weather, { style = "subtitle", layout_priority = 1 }) or temperature("subtitle"),
                    d and not warning and d.feels and metric("体感 " .. d.feels, ice) or nil,
                    warning and ui.hstack { spacing = 4, warning, caption("更新失败", gold), shrink = false } or nil } },
            trailing = d and temperature_range(d) or nil },
    }
end

island.preview(function(r)
    if r.kind == "alert" and r.channel == "warning" then return warnings.preview() end
    if r.kind ~= "activity" or r.channel ~= "forecast" then return end
    local current = { weather_code = 80, is_day = 1, temperature_2m = 23.1, time = "2026-06-12T14:15",
        wind_speed_10m = 3.6, wind_direction_10m = 135, apparent_temperature = 24.3,
        relative_humidity_2m = 78, visibility = 12600, wind_gusts_10m = 6.2, uv_index = 3 }
    local hourly = {
        time = {"2026-06-12T14:00", "2026-06-12T15:00", "2026-06-12T16:00", "2026-06-12T17:00",
            "2026-06-12T18:00", "2026-06-12T19:00", "2026-06-12T20:00"},
        temperature_2m = {23, 23, 22, 21, 21, 20, 19}, weather_code = {80, 63, 65, 80, 2, 1, 0},
        is_day = {1, 1, 1, 1, 1, 0, 0}, precipitation_probability = {70, 85, 90, 65, 45, 30, 15},
        rain = {1.5, 2.1, 2.6, 1.2, 0.7, 0.2, 0}, showers = {0, 0.3, 1, 0, 0.1, 0, 0},
    }
    local daily = {
        time = {"2026-06-12", "2026-06-13", "2026-06-14", "2026-06-15", "2026-06-16", "2026-06-17", "2026-06-18"},
        sunrise = {"2026-06-12T04:56"}, sunset = {"2026-06-12T19:01"},
        temperature_2m_min = {18, 19, 20, 21, 23, 22, 20}, temperature_2m_max = {27, 25, 28, 30, 31, 29, 26},
        weather_code = {80, 61, 2, 0, 1, 95, 80}, precipitation_probability_max = {90, 75, 30, 5, 15, 80, 60},
    }
    local data = decode_meteo { current = current, hourly = hourly, daily = daily }
    data.source = providers.open_meteo
    return { accent = sky_blue, view = view { cities = {{ name = "杭州" }}, index = 1, data = data } }
end)

local http, json = require "island.http", require "island.json"

local function request(url, done, timeout_ms, decode)
    local active = true
    local function receive(reply)
        if not active then return end
        active = false
        local value = reply and reply.status == 200 and (decode or json.decode)(reply.body)
        done(type(value) == "table" and value or nil, reply and reply.status)
    end
    local ok, cancel = pcall(http.request_async, { url = url, timeout_ms = timeout_ms or 10000 }, receive)
    if not ok or not cancel then receive(); return end
    return function() if active then active = false; cancel() end end
end

local function city(value)
    if type(value) == "table" and label(value.name) and number(value.latitude, -90, 90)
        and number(value.longitude, -180, 180) then return value end
    return false
end

local function cities(value)
    local list, indices, by_id, located = {}, {}, {}
    if type(value) ~= "table" then return list, indices, by_id end
    for _, item in ipairs(value) do
        local key = location(city(item))
        if key and not indices[key] and label(item.id) and not by_id[item.id] then
            local place = { id = item.id, name = item.name, region = label(item.region) or nil,
                latitude = item.latitude, longitude = item.longitude }
            list[#list + 1] = place
            if item.located == true and not located then located, place.located = #list, true end
            indices[key], by_id[item.id] = #list, place
        end
    end
    return list, indices, by_id, located
end

local visible, pending, timer
local forecast = "https://api.open-meteo.com/v1/forecast?latitude=%.5f&longitude=%.5f"
    .. "&current=temperature_2m,weather_code,is_day,wind_speed_10m,wind_direction_10m,"
    .. "apparent_temperature,relative_humidity_2m,uv_index,visibility,wind_gusts_10m"
    .. "&hourly=temperature_2m,weather_code,is_day,precipitation_probability,rain,showers"
    .. "&daily=temperature_2m_max,temperature_2m_min,sunrise,sunset,weather_code,precipitation_probability_max"
    .. "&timezone=auto&wind_speed_unit=ms&forecast_hours=7&forecast_days=7"

-- 数据源定义署名、请求和解码。主源失败时按顺序自动改试其他源，实际给出数据的源写在 result.source。
local function batch_fetch(source, place, done)
    local urls = source.requests(place)
    local remaining, replies, cancels, reason = #urls, {}, {}
    for i, url in ipairs(urls) do
        cancels[i] = request(url, function(data, status)
            if status == 429 then reason = "请求受限，请稍后重试" end
            replies[i], remaining = data, remaining - 1
            if remaining == 0 then
                done(source.decode(unpack(replies, 1, #urls)), reason)
            end
        end)
    end
    -- 启动失败会同步回调，不能留下假的在途请求，也不能因中间空位漏取消。
    if remaining > 0 then
        return function() for _, cancel in pairs(cancels) do cancel() end end
    end
end

local xiaomi_host = "https://weatherapi.market.xiaomi.com/wtr-v3/"
local xiaomi_fixed = "appKey=weather20151024&sign=zUFJoAR2ZVrDy1vF3D07&isGlobal=false&locale=zh_cn"

local function xiaomi_fetch(place, done)
    local stopped, cancels = false, {}
    local function stop()
        stopped = true
        for i = #cancels, 1, -1 do
            local cancel = cancels[i]
            cancels[i] = nil
            if cancel then cancel() end
        end
    end
    local function fail(reason)
        if stopped then return end
        stop()
        done(nil, reason)
    end
    local function drop(handle)
        for i = #cancels, 1, -1 do
            if cancels[i] == handle then table.remove(cancels, i) end
        end
    end
    local function geo_url()
        return xiaomi_host .. "location/city/geo?latitude=" .. ("%.4f"):format(place.latitude)
            .. "&longitude=" .. ("%.4f"):format(place.longitude) .. "&locale=zh_cn"
    end
    local function key_of(data)
        if type(data) ~= "table" then return end
        for _, item in ipairs(data) do
            if type(item) == "table" then
                local key = item.locationKey
                if type(key) ~= "string" then key = item.key end
                if type(key) == "string" and key:match("^weathercn:") then return key end
            end
        end
    end
    local geo
    geo = request(geo_url(), function(data, status)
        drop(geo)
        if stopped then return end
        local key = key_of(data)
        if not key then
            if status == 429 then return fail("请求受限，请稍后重试") end
            return fail()
        end
        local location = ("latitude=%.4f&longitude=%.4f&locationKey=%s"):format(place.latitude, place.longitude, key)
        local replies, remaining, reason = {}, 2, nil
        local function finish()
            if stopped or remaining > 0 then return end
            if not replies.all then return fail(reason) end
            local result = decode_xiaomi(replies.all, replies.hourly)
            if not result then return fail(reason) end
            stopped = true
            cancels = {}
            done(result)
        end
        local function issue(name, url)
            local cancel
            cancel = request(url, function(data, status)
                drop(cancel)
                if stopped then return end
                remaining = remaining - 1
                if name == "all" then
                    if data then replies.all = data
                    elseif status == 429 then reason = "请求受限，请稍后重试" end
                elseif data then
                    replies.hourly = data
                end
                finish()
            end)
            if not stopped and cancel then cancels[#cancels + 1] = cancel end
        end
        issue("all", xiaomi_host .. "weather/all?" .. location .. "&days=15&" .. xiaomi_fixed)
        if stopped then return end
        issue("hourly", xiaomi_host .. "weather/forecast/hourly?" .. location .. "&" .. xiaomi_fixed)
    end)
    if not stopped and geo then cancels[#cancels + 1] = geo end
    return stop
end

providers = {
    open_meteo = {
        name = "Open-Meteo", url = "https://open-meteo.com/", decode = decode_meteo,
        requests = function(place) return { forecast:format(place.latitude, place.longitude) } end,
    },
    stoeaves = {
        name = "StoneLeaves · 和风天气", url = "https://www.qweather.com/", decode = decode_stoeaves,
        requests = function(place)
            local function url(path)
                return ("https://api.stoeaves.com/weather/%s?lat=%.5f&lon=%.5f"):format(path, place.latitude, place.longitude)
            end
            return { url("realtime"), url("24h"), url("7d") }
        end,
    },
    xiaomi = {
        name = "小米天气", url = "https://weather.mi.com/", fetch = xiaomi_fetch,
    },
}
for id, source in pairs(providers) do
    if not source.fetch then
        source.fetch = function(place, done) return batch_fetch(source, place, done) end
    end
end

local function selected(settings)
    return providers[settings.provider] or providers.stoeaves
end

local provider = selected(island.settings)
local function fetch(place, done)
    local order = { provider }
    for _, id in ipairs { "xiaomi", "stoeaves", "open_meteo" } do
        if providers[id] ~= provider then order[#order + 1] = providers[id] end
    end
    local index, cancelled, active, last_reason = 1, false, nil, nil
    local start
    start = function()
        if cancelled then return end
        local source = order[index]
        if not source then
            cancelled = true
            done(nil, last_reason)
            return
        end
        local settled = false
        local handle = source.fetch(place, function(result, reason)
            if cancelled or settled then return end
            settled = true
            active = nil
            if result then
                cancelled = true
                result.source = source
                done(result, reason)
            else
                if reason then last_reason = reason end
                index = index + 1
                start()
            end
        end)
        if settled then
            if handle then handle() end
        elseif not cancelled then
            active = handle
        end
    end
    start()
    if cancelled then return end
    return function()
        if cancelled then return end
        cancelled = true
        local handle = active
        active = nil
        if handle then handle() end
    end
end

local function stop()
    if pending then pending(); pending = nil end
    if timer then timer:cancel(); timer = nil end
end

refresh = function(force)
    local s = act.state
    local key = location(s.cities[s.index])
    if not visible or not key or pending or (timer and not force) then return end
    if timer then stop() end
    local last = cache[key]
    local wait = last and last.due - os.time() or 0
    if not force and wait > 0 and wait <= 900 then
        timer = island.after(wait * 1000, function() timer = nil; refresh() end)
        return
    end
    act:set { loading = true, source_error = false }
    pending = fetch(s.cities[s.index], function(result, reason)
        pending = nil
        local report = result or last and last.data or false
        local failed = not result and (reason or "暂时无法获取天气，请重试")
        cache[key] = { due = os.time() + 900, data = report, failed = failed }
        act:set { data = report, failed = failed, loading = false }
        refresh()
    end)
end

activate = function(list, index, changed)
    local s = act.state
    local key = location(list[index])
    local next_state = { cities = list, index = index, revision = s.revision + 1, group_start = 1 }
    if changed or key ~= location(s.cities[s.index]) then
        stop()
        local last = cache[key]
        next_state.data, next_state.failed = last and last.data or false, last and last.failed or false
        next_state.loading, next_state.source_error = false, false
    end
    act:set(next_state)
    refresh()
end

local function apply(settings, preferred)
    local list, indices, _, located = cities(settings.cities)
    local source = selected(settings)
    local changed = provider ~= source
    -- 换源时同一坐标也必须重新查询，城市列表和失败回退都不能借用旧源读数。
    if changed then provider, cache = source, {} end
    for key in pairs(cache) do if not indices[key] then cache[key] = nil end end
    local current = act.state.cities[act.state.index]
    local index = indices[preferred] or current and current.located and located or indices[location(current)] or 1
    activate(list, index, changed)
    warnings.watch(settings, act, request, open)
end

act = island.activity {
    id = "forecast", channel = "forecast", accent = sky_blue, view = view,
    state = { cities = cities(island.settings.cities), index = 1, revision = 0, group_start = 1 },
}
warnings.watch(island.settings, act, request, open)
island.on("settings", apply)
island.on("presentation", function(id, mode)
    if id ~= "forecast" then return end
    visible = mode
    if not visible then stop() end
    -- 收起只复位选城分组，保留预报类型和详情；完全隐藏时清除已取消的加载状态。
    local s = act.state
    if mode ~= "expanded" and (s.group_start ~= 1 or not visible and s.loading) then
        act:set { loading = visible and s.loading or false, group_start = 1 }
    end
    refresh()
end)
island.on("unload", stop)

local prefs = island.prefs
local function mount(ctx)
    local query, results, notice, search = "", {}
    local fix, tick, reverse, denied
    local draft
    local function cancel_location()
        if not fix then return end
        if tick then tick:cancel() end
        if reverse then reverse() end
        fix:cancel()
        fix, tick, reverse = nil, nil, nil
        if act.state.locating then act:set { locating = false } end
    end
    local function reset()
        cancel_location()
        if search then search(); search = nil end
        notice, denied, results = nil, nil, {}
    end
    local function save(items, removed, preferred)
        cancel_location()
        -- 已经手选过的用户删除最后一项，也不应重新触发自动定位。
        local settings = { cities = items }
        if ctx.settings.location_tried ~= true then settings.location_tried = true end
        local ok = pcall(ctx.config.commit, { settings = settings,
            remove = removed and { title = removed, slots = {} } or nil })
        if ok then
            reset()
            query, draft = "", nil
            apply(ctx.settings, preferred)
        else notice, denied = "无法保存城市，请重试", nil end
        ctx.session:set {}
    end
    -- 只接受十进制度，空白不能当成零；负零与零用同一个地点键。
    local function coordinate(text, limit)
        if #text > 40 then return end
        local decimal = text:match("^%s*([+-]?%d*%.?%d+)%s*$")
        local value = number(tonumber(decimal), -limit, limit)
        return value == 0 and 0 or value
    end
    local function add_point()
        local lon, lat = coordinate(draft.longitude, 180), coordinate(draft.latitude, 90)
        local name = draft.name:match("^%s*(.-)%s*$")
        if not lon then notice = "经度请输入 -180 到 180 之间的十进制数"
        elseif not lat then notice = "纬度请输入 -90 到 90 之间的十进制数"
        elseif name ~= "" and not label(name) then notice = "地点名称不能包含控制字符，最多 160 字节"
        else
            -- 不经地名搜索或反查；手填点和搜索、定位结果按同一精度去重。
            local list, indices = cities(ctx.settings.cities)
            local point = { longitude = lon, latitude = lat, name = name ~= "" and name or "坐标点",
                region = ("经度 %.5f · 纬度 %.5f"):format(lon, lat) }
            local key = location(point)
            if not indices[key] then
                point.id = ctx.new_id()
                list[#list + 1] = point
                return save(list, nil, key)
            end
            notice = "此地点已在关注列表中"
        end
        ctx.session:set {}
    end
    local function point_editor()
        return prefs.subview { title = "输入经纬度", on_close = "cancel_point", children = {
            prefs.text { id = "longitude", label = "经度（东正西负）", placeholder = "例如 120.16142",
                value = draft.longitude, on_change = "longitude" },
            prefs.text { id = "latitude", label = "纬度（北正南负）", placeholder = "例如 30.29365",
                value = draft.latitude, on_change = "latitude" },
            prefs.text { id = "point_name", label = "地点名称（可选）", placeholder = "例如 西湖区",
                value = draft.name, on_change = "point_name" },
            prefs.text { value = "请填写 WGS84 十进制度。坐标保存在本机，查询时发送给天气数据源，失败时会尝试备用源。" },
            notice and prefs.callout { title = notice, tone = "warning" } or nil,
        }, footer_actions = {
            prefs.action { label = "添加并查看", style = "primary", on_click = "add_point" },
        } }
    end
    local function empty(items) return type(items) == "table" and not next(items) end
    local function privacy()
        if not open("ms-settings:privacy-location") then
            notice, denied = "请在 Windows 设置 → 隐私和安全性 → 位置中开启定位", nil
            ctx.session:set {}
        end
    end
    local function locate()
        reset()
        local before = ctx.settings.cities
        -- 自动和手动共用首次标记，写入失败时不能访问位置。
        if ctx.settings.location_tried ~= true then
            local ok = pcall(ctx.config.commit, { settings = { location_tried = true } })
            if not ok or ctx.settings.location_tried ~= true then
                notice = "无法保存设置，请手动选城"
                return ctx.session:set {}
            end
        end
        -- 标记写回会重建城市表（包括已有城市的首次手动定位），只接受内容未变的回声。
        local function unchanged()
            local items = ctx.settings.cities
            if items == before then return true end
            if type(items) ~= "table" or type(before) ~= "table" or #items ~= #before then return false end
            if #items == 0 then return empty(items) and empty(before) end
            for i, a in ipairs(before) do
                local b = items[i]
                if not city(a) or not city(b) or a.id ~= b.id or a.name ~= b.name or a.region ~= b.region
                    or a.located ~= b.located or a.latitude ~= b.latitude or a.longitude ~= b.longitude then return false end
            end
            before = items
            return true
        end
        if not ctx.session:is_open() then return end
        if not unchanged() then return ctx.session:set {} end
        local function failed(err)
            denied = err == "denied"
            notice = denied and "Windows 未允许定位，仍可手动选城" or "暂时无法定位，请重试或手动选城"
            ctx.session:set {}
        end
        local ok, gps = pcall(require, "island.location")
        if not ok then return failed() end
        local job, err = gps.request()
        if not job then return failed(err) end
        fix = job
        -- 取点和查名期间都可能取消或修改列表，写入前再次核对同一请求和设置。
        local function current()
            if fix ~= job or not ctx.session:is_open() then return false end
            if ctx.settings.location_tried == true and unchanged() then return true end
            cancel_location()
            ctx.session:set {}
            return false
        end
        tick = island.every(250, function()
            if not tick or not current() then return end
            local point, reason = job:poll()
            if not point and not reason then return end
            if not point then cancel_location(); return failed(reason) end
            local list, indices, _, index = cities(ctx.settings.cities)
            local duplicate = indices[location(point)]
            if duplicate and duplicate ~= index then
                cancel_location()
                notice = "此地点已在关注列表中"
                return ctx.session:set {}
            end
            tick:cancel()
            tick = nil
            -- 只用本次设备定位的大致坐标查名；查不到时仅同一坐标可沿用旧名。
            local previous = duplicate and list[duplicate].name
            point.id, point.located = index and list[index].id or ctx.new_id(), true
            point.region = "定位于 " .. os.date("%Y-%m-%d %H:%M")
            list[index or #list + 1] = point
            local url = "https://api.bigdatacloud.net/data/reverse-geocode-client?latitude=%.1f&longitude=%.1f&localityLanguage=zh"
            reverse = request(url:format(point.latitude, point.longitude), function(data)
                if not current() then return end
                -- 不接受接口的 IP 回退，也不用返回的中心点替换天气坐标。
                point.name = data and data.lookupSource == "coordinates" and (label(data.city) or label(data.locality))
                    or previous or "上次定位"
                save(list)
            end, 3000)
            if reverse then ctx.session:set {} end
        end)
        if empty(before) then act:set { locating = true } end
        ctx.session:set {}
    end
    if ctx.settings.location_tried == false and empty(ctx.settings.cities) then locate() end
    local function collection(list, by_id)
        if #list == 0 then return prefs.row { title = "未选择城市", icon = "Location", visible = not fix } end
        local rows = {}
        for i, place in ipairs(list) do
            rows[i] = prefs.entity_item {
                id = place.id, title = place.name, subtitle = place.region,
                badges = i == 1 and { prefs.badge { text = "启动默认", tone = "accent" } } or nil,
                on_delete = function() table.remove(list, i); save(list, place.name) end,
            }
        end
        return prefs.collection { items = rows, reorderable = #list > 1, on_reorder = function(ids)
            if type(ids) ~= "table" or #ids ~= #list then return end
            local ordered, used = {}, {}
            for i, id in ipairs(ids) do
                if not by_id[id] or used[id] then return end
                ordered[i], used[id] = by_id[id], true
            end
            save(ordered)
        end }
    end
    local function lookup()
        reset()
        local term = label(query:match("^%s*(.-)%s*$"))
        if not term then
            notice = "请输入地名，最多 160 字节"
            return ctx.session:set {}
        end
        local encoded = term:gsub("[^A-Za-z0-9_.~-]", function(c) return ("%%%02X"):format(c:byte()) end)
        -- Photon 公共服务不支持 lang=zh。使用当地名称，限定居民点和行政区，排除同名商铺等。
        local url = "https://photon.komoot.io/api/?lang=default&layer=city&layer=county&layer=district&layer=locality"
            .. "&include=osm.place,osm.boundary.administrative&limit=5&q=" .. encoded
        search = request(url, function(data)
            if not ctx.session:is_open() then return end
            search = nil
            -- 多语地名以分号分隔，只取第一种写法。
            local function first(value)
                return label(value) and label(value:match("^%s*([^;]*)"):match("^(.-)%s*$"))
            end
            local features = data and type(data.features) == "table" and data.features
            local seen = {}
            for i = 1, 5 do
                local item = features and type(features[i]) == "table" and features[i] or {}
                local props, geom = item.properties, item.geometry
                -- GeoJSON 的点按经度、纬度排列，边界框不是天气查询坐标。
                local point = type(geom) == "table" and geom.type == "Point" and geom.coordinates
                local place = type(props) == "table" and type(point) == "table" and city {
                    name = first(props.name), latitude = point[2], longitude = point[1] }
                if place then
                    -- 地址从近到远，省略自身和重复层级；过长时先省略最近的一级。
                    local region, used = {}, { [place.name] = true }
                    for _, field in ipairs({"locality", "district", "city", "county", "state", "country"}) do
                        local part = first(props[field])
                        if part and not used[part] then used[part], region[#region + 1] = true, part end
                    end
                    while #table.concat(region, " · ") > 160 do table.remove(region, 1) end
                    place.region = table.concat(region, " · ")
                    -- 同一地点可能同时返回居民点和行政边界，只保留第一条。
                    local key = place.name .. "\n" .. place.region
                    if not seen[key] then seen[key], results[#results + 1] = true, place end
                end
            end
            if #results == 0 then notice = features and "未找到地点，试试加上省市或“区”“镇”" or "搜索失败，请重试" end
            ctx.session:set {}
        end)
        ctx.session:set {}
    end
    return {
        actions = {
            locate = locate, privacy = privacy,
            coordinates = function()
                reset()
                draft = { longitude = "", latitude = "", name = "" }
                ctx.session:set {}
            end,
            longitude = function(text) draft.longitude, notice = text, nil; ctx.session:set {} end,
            latitude = function(text) draft.latitude, notice = text, nil; ctx.session:set {} end,
            point_name = function(text) draft.name, notice = text, nil; ctx.session:set {} end,
            cancel_point = function() draft, notice = nil, nil; ctx.session:set {} end,
            add_point = add_point,
            cancel = function() cancel_location(); ctx.session:set {} end,
            edit = function(text) reset(); query = text; ctx.session:set {} end,
            search = lookup,
        },
        view = function()
            local list, indices, by_id, located = cities(ctx.settings.cities)
            -- 输入在失焦时才提交，定位期间先提供切换入口，避免结果覆盖编辑中的文字。
            local rows = {
                prefs.row { visible = fix ~= nil, title = reverse and "正在识别城市…" or "正在获取电脑位置…", icon = "Location",
                    trailing = prefs.action { label = "手动选城", style = "subtle", on_click = "cancel" } },
                collection(list, by_id),
                prefs.text { visible = not fix, id = "query", label = "地名", value = query, placeholder = "例如 杭州、闵行区", on_change = "edit" },
                prefs.action { visible = not fix, label = "搜索城市", icon = "Search", on_click = "search", loading = search ~= nil },
            }
            if notice and not draft then
                rows[#rows + 1] = prefs.callout { title = notice, tone = "warning",
                    action = denied and prefs.action { label = "位置设置", on_click = "privacy" } or nil }
            end
            for _, item in ipairs(results) do
                local added = indices[location(item)] ~= nil
                rows[#rows + 1] = prefs.row { title = item.name, description = label(item.region) or nil,
                    trailing = prefs.action { label = added and "已添加" or "添加", disabled = added,
                        on_click = function()
                            item.id = ctx.new_id()
                            list[#list + 1] = item
                            save(list)
                        end } }
            end
            return prefs.page { subview = draft and point_editor(), tabs = {{ id = "weather", title = "天气城市", children = {
                prefs.section { title = "关注的城市", children = rows,
                    actions = { prefs.action { label = fix and "取消定位" or located and "重新定位" or "使用电脑定位",
                        icon = fix and "Dismiss" or "Location", on_click = fix and "cancel" or "locate" },
                        prefs.action { label = "输入经纬度", on_click = "coordinates" } },
                    description = "拖动排序，启动时显示第一项。电脑定位时将大致坐标发给 BigDataCloud 查询城市名，不随设备移动而更新。" },
                prefs.section { title = "收起胶囊背景", description = "默认不更换胶囊背景，保持宿主默认的纯黑外观。开启后在收起胶囊上显示随天气变化的深色天空，所有颜色都经过校验，白色读数对比度不低于 4.5:1。", children = {
                    prefs.setting { key = "capsule_background" },
                } },
                prefs.section { title = "多地气象预警", description = "每 5 分钟查询中央气象台全国列表，在本机匹配近 1 小时发布的预警。预警按地名匹配，手填坐标时可在下方指定订阅地区。", children = {
                    prefs.setting { key = "warnings" },
                    prefs.setting { key = "warning_regions" },
                    prefs.link { label = "中央气象台 · 预警信号", url = warnings.url },
                } },
                prefs.section { title = "数据来源", description = "天气查询将手填坐标、城市中心坐标或电脑定位的大致位置发送给所选数据源；获取失败时按顺序尝试备用源。天气值已取整或换算。搜索只把输入的地名发给 Photon。", children = {
                    prefs.setting { key = "provider" },
                    prefs.link { label = "天气数据 · StoneLeaves · 和风天气", url = providers.stoeaves.url },
                    prefs.link { label = "天气数据 · 小米天气（中国大陆）", url = providers.xiaomi.url },
                    prefs.link { label = "Open-Meteo 天气数据 · CC BY 4.0", url = "https://creativecommons.org/licenses/by/4.0/" },
                    prefs.link { label = "Open-Meteo 使用条款与隐私（仅限非商业使用）", url = "https://open-meteo.com/en/terms" },
                    prefs.link { label = "定位城市名 · BigDataCloud", url = "https://www.bigdatacloud.com/free-api/free-reverse-geocode-to-city-api" },
                    prefs.link { label = "地名数据 · © OpenStreetMap 贡献者 · ODbL", url = "https://www.openstreetmap.org/copyright" },
                } },
            } }} }
        end,
        close = reset,
    }
end
island.preferences { mount = mount }
