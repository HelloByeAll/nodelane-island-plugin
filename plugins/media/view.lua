local p = require "island.presentation"
local ui, color = island.ui, p.color
local clear = "#FFFFFF00"
-- 按钮 Key 随播控凭据变化以撤销旧手势，图标独立续接，避免整排重新入场。
local play = ui.symbol("Play", { key = "play_icon", size = 34 })
local pause = ui.symbol("Pause", { key = "play_icon", size = 34 })
local previous = ui.symbol("Previous", { key = "prev_icon", size = 24 })
local following = ui.symbol("Next", { key = "next_icon", size = 24 })

local function colors(accent)
    -- 在宿主黑底上检查 4.5:1 对比度；暗色改用白字，滑块混入白色保留色相。
    local function linear(at)
        local v = tonumber(accent:sub(at, at + 1), 16) / 255
        return v <= 0.04045 and v / 12.92 or ((v + 0.055) / 1.055) ^ 2.4
    end
    local luminance = 0.2126 * linear(2) + 0.7152 * linear(4) + 0.0722 * linear(6)
    if luminance >= 0.175 then return accent, accent .. "BF" end
    local tint = accent:gsub("%x%x", function(channel)
        return string.format("%02X", (tonumber(channel, 16) + 255) / 2)
    end)
    return color.primary, tint .. "BF"
end

local function compact_label(s, live)
    if not s.compact_lyrics then return ui.text(s.caption, { key = "title", color = color.primary }) end
    local row = s.lyrics and s.lyrics[s.line]
    -- 沿用标题的迁移 Key；给封面和间距留出空间，短句按内容收窄。
    return ui.text(row and row.text or live or s.caption, {
        key = "title", style = "title", color = s.images.accent or color.primary, transition = "none",
        frame = { min_w = 34, max_w = 102, h = 20 }, scroll = s.scroll or (live and { mode = "bounce" } or nil),
    })
end

local function lyrics_page(s, xl, live, accent)
    local page = { key = "lyrics", frame = { w = "fill" }, align = "center" }
    local lines = s.lyrics
    if not lines or #lines == 0 then
        local message = live or (not lines and s.can_lookup and "正在匹配歌词…")
            or (not s.online_lyrics and "已关闭联网歌词" or "暂无同步歌词")
        page[1] = ui.text(message, { style = live and "title" or "subtitle", color = live and accent or color.secondary,
            scroll = live and { mode = "bounce" } or nil,
            padding = { bottom = xl and 80 or 20 } })
        return ui.vstack(page)
    end
    -- 分页器只占 bottom，前两行借用顶栏，抵消两个 Slot 之间的固定间隙。
    -- 滚动按行框裁剪，给每个位置预留 kpi / title 的完整行高。
    local top = { frame = { w = "fill" }, padding = { top = xl and 2 or 8 },
        align = "center", spacing = xl and 6 or 8 }
    local count = xl and 7 or 4
    page.spacing = xl and 2 or 0
    local first = math.max(1, math.min(s.line - (xl and 3 or 1), #lines - count + 1))
    if #lines < count then
        -- 短歌居中；M 仅有一句时也要落在 bottom，避免分页器失去第二页。
        local blanks = (count - #lines) / 2
        first = 1 - (xl and math.floor(blanks) or math.ceil(blanks))
    end
    -- XL 的 bottom 只有 140，首尾两对各从非当前行借 4 给行距；
    -- 同侧加内边距固定行心，切句时其余行不跳，中间步距仍为 30。
    local padding = {}
    if xl then
        local current = s.line - first + 1
        if current == 3 then padding[4] = { bottom = 4 } else padding[3] = { top = 4 } end
        if current == 7 then padding[6] = { top = 4 } else padding[7] = { bottom = 4 } end
    end
    for slot = s.show_lyrics and 1 or 3, count do
        local row = slot <= 2 and top or page
        local i = first + slot - 1
        local height = xl and (padding[slot] and 24 or 28) or 20
        if not lines[i] then
            row[#row + 1] = ui.spacer(height, { frame = { h = height } })
        else
            local distance = math.abs(i - s.line)
            -- 行号随歌词移动，宿主插值位置和字号；长句保持当前字号横向滚动。
            local style = xl and "title" or "label"
            if distance == 0 then style = xl and "kpi" or "title" end
            row[#row + 1] = ui.text(lines[i].text, {
                key = s.track_id .. ":line:" .. i, frame = { h = height }, padding = padding[slot], style = style,
                color = distance == 0 and accent or "#C4C4CB",
                opacity = distance <= 1 and 1 or (distance == 2 and 0.82 or 0.65),
                scroll = distance == 0 and s.scroll or nil,
            })
        end
    end
    return ui.vstack(page), s.show_lyrics and ui.vstack(top) or nil
end

local function timestamp(seconds)
    if seconds >= 3600 then
        return string.format("%d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60)
    end
    return string.format("%d:%02d", seconds / 60, seconds % 60)
end

local function meter(s, volume, tint, actions)
    local duration = s.duration
    local left, bar, right, key
    if volume then
        local output = s.output
        key = "volume:" .. output.id
        left = output.volume == 0 and "静音" or "音量"
        bar = ui.slider(output.volume, actions.set_volume, { key = key, color = color.secondary })
        right = math.floor(output.volume * 100 + 0.5) .. "%"
    else
        local position = math.min(s.position, duration)
        key = s.can_seek and s.track_id .. ":seek" or "bar"
        -- 可拖动滑块只接收数值，跟读数按秒更新；只读灰条由宿主连续采样。
        bar = s.can_seek and ui.slider(position / duration, actions.seek, { key = key, color = tint })
            or ui.progress(s.clock:progress(0, duration * 1000), { key = key, color = color.tertiary })
        left = timestamp(math.floor(position))
        right = "-" .. timestamp(math.ceil(duration - position))
    end
    -- 按总时长预留等宽，跨分钟或切换音量时拖动目标不跳。
    local width = 8 * (#timestamp(math.ceil(duration)) + 1)
    local function label(text, suffix)
        return ui.zstack { frame = { w = width },
            ui.text(text, { key = key .. suffix, style = "metric", color = color.secondary, transition = "numeric" }),
        }
    end
    return ui.hstack { spacing = 10, label(left, ":pos"), bar, label(right, ":left") }
end

local function controls_page(s, xl, timeline, accent, tint, actions)
    -- 优先发明确的播放或暂停命令；有些播放器只提供切换。
    local command = s.playing and "pause" or "play"
    if not s["can_" .. command] then command = "toggle" end
    -- 五列等分，能力变化只切换禁用态，不增删按钮。
    local frame = { w = "fill", h = xl and 56 or 40 }
    local function button(key, name, icon, action)
        local run = s["can_" .. action] and not s[action .. "_busy"] and actions[action] or nil
        local revision = s[action .. "_revision"]
        if revision then key = key .. ":" .. revision end
        return ui.button(icon, run, { key = s.track_id .. key, accessible_name = name, disabled = not run,
            accent = clear, frame = frame })
    end
    -- 只按客户端回读点亮红心，命令送达不代表喜欢成功。
    local heart = ui.symbol(s.liked and "HeartFill" or "Heart", {
        key = "like_icon", size = 22, color = s.liked and color.destructive or color.primary,
    })
    local name = s.liked and "取消喜欢" or (s.like_known and "喜欢" or "切换喜欢")
    local volume = xl and s.output and (s.volume_open or not timeline)
    local speaker = ui.symbol(s.output and s.output.volume == 0 and "Mute" or "Volume", {
        key = "volume_icon", size = 22, color = volume and accent or color.primary,
    })
    local row = ui.hstack { spacing = 0,
        button(":like", name, heart, "like"),
        button(":prev", "上一首", previous, "previous"),
        s.playing and button(":pause", "暂停", pause, command) or button(":play", "播放", play, command),
        button(":next", "下一首", following, "next"),
        ui.button(speaker, s.output and actions.toggle_volume or nil, {
            key = volume and (timeline and "show_progress" or "fold_volume") or "show_volume",
            frame = frame, accent = clear, disabled = not s.output,
            accessible_name = volume and (timeline and "返回播放进度" or "收起音量条") or "调节系统音量",
        }),
    }
    if xl and (timeline or s.output) then
        return ui.vstack { key = "controls", spacing = 28,
            meter(s, volume, tint, actions), row }
    end
    return ui.vstack { key = "controls", row }
end

return function(s, cfg, actions)
    local accent, tint = colors(s.images.accent or cfg.accent)
    local function waveform(width, height)
        return ui.waveform(s.levels, {
            key = "spectrum", frame = { w = width, h = height }, color = s.playing and accent or color.tertiary,
        })
    end
    local timeline = cfg.show_progress and s.duration > 0
    -- 没有整首时间轴时直接跟随播放器切句，不能把实时句写入可复用的查词结果。
    local live = (not s.lyrics or #s.lyrics == 0) and s.lyric_line
    local expandable = timeline or s.output or s.can_lookup or live
    local xl = s.details and expandable
    local lyrics, center = lyrics_page(s, xl, live, accent)
    local leading = s.images.expanded or p.badge("Music", accent, "cover_icon")
    local trailing = waveform(34, 16)
    if s.show_lyrics then
        -- 保留 Compact 的迁移 Key，避免翻页后再冒出一条胶囊。两侧等宽让歌词居中。
        leading = ui.zstack { opacity = 0, leading, ui.text(s.caption, { key = "title" }) }
        trailing = ui.zstack { opacity = 0, frame = { w = xl and 64 or 56 }, trailing }
    else
        local artist = s.artist ~= "" and s.artist or (s.album ~= "" and s.album or "未知艺术家")
        center = ui.vstack { spacing = p.gap.title, align = "start",
            ui.text(s.caption, { key = "title", style = xl and "kpi" or "title",
                scroll = { mode = "bounce", delay_ms = 800, end_delay_ms = 800 } }),
            ui.text(s.control_failed and "播控失败，请在播放器中重试" or artist,
                { key = "sub", style = xl and "title" or "subtitle", color = color.tertiary }),
        }
        if expandable then
            trailing = ui.button(trailing, actions.toggle_details, { key = s.details and "fold" or "expand",
                frame = { w = 54, h = 44 }, accent = clear,
                accessible_name = s.details and "收起详情" or "展开详情" })
        end
    end
    local cover = s.images.minimal or ui.symbol("Music", { key = "cover_icon", color = s.playing and accent or color.secondary })
    local icon = s.images.compact or ui.symbol("Music", { key = "cover_icon", color = accent })
    return {
        -- 收为小黑条时仍按播放状态请求恢复显示，不依赖当前呈现档位。
        prevent_auto_hide = cfg.prevent_auto_hide and s.playing,
        compact = {
            leading = ui.hstack { spacing = s.compact_lyrics and 6 or p.gap.inline, icon, compact_label(s, live) },
            trailing = waveform(26, 22),
            vertical = ui.vstack { spacing = 4, cover, waveform(22, 16) },
        },
        minimal = cover,
        expanded = {
            size = xl and "xl" or "m", background = s.images.background,
            leading = leading, center = center, trailing = trailing,
            bottom = ui.pager { key = "pages", on_change = actions.page_changed, initial_page = s.show_lyrics and 2 or 1,
                controls_page(s, xl, timeline, accent, tint, actions), lyrics },
        },
    }
end
