--[[
==IslandPlugin==
@id          media
@name        正在播放
@description 系统媒体播控、音量与同步歌词
@version     0.10.5
@author      NodeLane
@api         1
@min_host    0.4.7
@icon        media.store/icon.png
@tags        影音 音乐 播控 歌词
==/IslandPlugin==

==Settings==
[accent]
type = "color"
label = "媒体强调色"
default = "#FFAD89"

[show_progress]
type = "toggle"
label = "显示播放进度"
default = true

[prevent_auto_hide]
type = "toggle"
label = "播放时保持灵动岛显示"
description = "暂停或停止播放后恢复自动隐藏。需宿主 0.4.14 或更高版本开启「活动进行时保持显示」。"
default = false

[online_lyrics]
type = "toggle"
label = "联网匹配歌词"
description = "开启后，QQ 音乐缺少系统封面时，也会用歌名和歌手在 QQ 音乐匹配专辑图。"
default = true

[compact_lyrics]
type = "toggle"
label = "收起时显示歌词"
default = false

[cover_theme]
type = "toggle"
label = "跟随封面配色并显示壁纸"
default = true
==/Settings==

==Channels==
[playback]
label = "正在播放"
description = "显示当前曲目、播放进度和播控。"
kind     = "activity"
resident = "always"
==/Channels==
]]
local media = require "island.media"
local cover = require "cover"
local lyrics = require "lyrics"
local timing = require "timing"
local render = require "view"
local cfg = island.settings
local activity_id = "playback"
local act, presentation, accent, gap, last_read_error
local boundary, seek_timer, like_timer, tick, period
local track_id, details, prefer_lyrics = 0, true, false

local function valid_time(seconds)
    -- 换算成毫秒后仍须能区分相邻整数；异常时间按未知处理。
    return type(seconds) == "number" and seconds >= 0 and seconds * 1000 < 2^53
end

local function prepare(s)
    if not valid_time(s.position) then s.position = 0 end
    if not valid_time(s.duration) then s.duration = 0 end
    -- 缓冲仍显示暂停按钮，但时钟和波形必须停住。
    local rate = s.playback_rate
    s.playback_rate = s.playing and type(rate) == "number" and rate > 0 and rate < math.huge and rate or 0
    -- 系统会话也可能有查词编号，不能据此启用本地播控。浅合并时须显式清掉旧状态。
    local id = s.netease_id
    s.netease_id = type(id) == "string" and #id <= 20 and id:match("^[1-9]%d*$") or false
    s.is_local_session = s.is_local_session == true
    -- 只有适配器能决定本曲能否收藏，不能从播放器名或跳转权限推断。
    s.supports_like = not s.is_video and s.supports_like == true
    s.can_like = s.supports_like and s.can_like == true
    s.like_known = s.supports_like and type(s.liked) == "boolean"
    s.liked = s.like_known and s.liked
    s.themed = cfg.cover_theme and not s.is_video
    -- cover_url 仅来自网易云日志。便携版须同时开启联网歌词和封面主题才可补图。
    if s.cover_url and os.getenv("ISLAND_CLOUDMUSIC_DIR") and not (cfg.online_lyrics and s.themed) then
        s.cover_url = nil
    end
    -- 本地缓存不需要联网；系统直接提供的当前句也不依赖时间轴。浅合并时清掉旧句。
    s.online_lyrics = cfg.online_lyrics
    s.lyric_line = not s.is_video and s.lyric_line and timing.single_line(s.lyric_line) or false
    s.can_lookup = (s.online_lyrics or s.supports_local_lyrics == true) and not s.is_video and s.duration > 0
        and (s.netease_id ~= false or (s.title ~= "" and s.artist ~= ""))
    s.compact_lyrics = cfg.compact_lyrics and (s.can_lookup or s.lyric_line ~= false)
    s.caption = timing.single_line(s.title ~= "" and s.title or "正在播放")
end

local function same_track(a, b)
    return a.netease_id == b.netease_id and a.app_id == b.app_id
        and a.title == b.title and a.artist == b.artist and a.album == b.album
end

local function wants_lyrics(s)
    return presentation == "expanded" or (presentation == "compact" and s.compact_lyrics)
end

local function playhead(s)
    return math.min(s.duration, s.clock:now_ms() / 1000)
end

local function stop_boundary()
    if boundary then boundary:cancel(); boundary = nil end
end

-- 只订阅当前可见的下一次切句或秒读数。回调晚到时直接定位，不逐句补播。
local function sync_clock(patch)
    stop_boundary()
    local s = act.state
    if patch then
        patch.position = patch.position or playhead(s)
        timing.locate(patch, s)
        act:set(patch)
        s = act.state
    end
    if gap or s.playback_rate == 0 or s.position >= s.duration then return end
    local target
    if presentation == "expanded" and not s.show_lyrics then
        if s.details and cfg.show_progress and not s.volume_open then
            target = math.min(s.duration, math.floor(s.position) + 1)
        end
    elseif wants_lyrics(s) and s.lyrics then
        local next_row = s.lyrics[s.line + 1]
        if next_row and next_row.time <= s.duration then target = next_row.time end
    end
    if not target or not valid_time((target - s.position) / s.playback_rate) then return end
    local ticket
    ticket = s.clock:at(target * 1000, function()
        if ticket ~= boundary then return end
        boundary = nil
        sync_clock { position = math.max(target, playhead(act.state)) }
    end)
    boundary = ticket
end

local sample_ms = 60
local quiet = { 3/22, 3/22, 3/22, 3/22, 3/22, 3/22, 3/22 }
local function wave(levels, output)
    if not output or output.volume == 0 then return quiet end
    if output.bands then
        -- 各柱独立响应低音到高音；按紧凑态像素量化，静音时不重复发布。
        local bars, changed = {}, false
        for i, level in ipairs(output.bands) do
            bars[i] = (3 + math.floor(19 * level + 0.5)) / 22
            if bars[i] ~= levels[i] then changed = true end
        end
        return changed and bars or levels
    end
    -- 不支持回环的设备仍显示最近七次实际峰值。
    local h = (3 + math.floor(19 * math.sqrt(output.peak) + 0.5)) / 22
    for i = 1, 7 do
        if levels[i] ~= h then
            return { levels[2], levels[3], levels[4], levels[5], levels[6], levels[7], h }
        end
    end
    return levels
end

local function stop_tick()
    if tick then
        tick:cancel()
        if period == sample_ms then media.output(false) end
        tick, period = nil, nil
    end
end

local start_tick
local function sample()
    local s = act.state
    local analyze = period == sample_ms
    local output = media.output(analyze or nil) or false
    local levels = analyze and wave(s.levels, output) or quiet
    local volume_changed = (output and output.volume) ~= (s.output and s.output.volume)
    if s.volume_open and not output then
        sync_clock { levels = levels, output = false, volume_open = false }
    elseif volume_changed or levels ~= s.levels or (output and output.id) ~= (s.output and s.output.id) then
        act:set { levels = levels, output = output }
    end
    if volume_changed then start_tick(act.state) end
end

start_tick = function(s)
    if gap then return end
    -- 歌词页不采样；静音或设备断开时低频检查恢复，暂停和缓冲时只同步可调音量。
    local controls = presentation == "expanded" and not s.show_lyrics
    local ms
    if s.playback_rate > 0 and (presentation == "compact" or controls) then
        ms = s.output and s.output.volume > 0 and sample_ms or 500
    elseif controls and s.details then
        ms = 500
    end
    -- 高频时间轴事件不能反复重置采样计时器。
    if ms == period then return end
    stop_tick()
    if ms then tick, period = island.every(ms, sample), ms end
end

local function stop_seek()
    if seek_timer then seek_timer:cancel(); seek_timer = nil end
end

local function stop_like()
    if like_timer then like_timer:cancel(); like_timer = nil end
end

local function stop_playback()
    stop_seek()
    stop_boundary()
    stop_tick()
    lyrics.stop()
    cover.stop()
end

local function control(name)
    local busy, revision = name .. "_busy", name .. "_revision"
    return function()
        if gap or not act then return end
        local s = act.state
        if s[busy] or not s["can_" .. name] then return end
        -- 喜欢是切换操作，系统会话也要拦截重复点击。
        local guarded = name == "like" or s.is_local_session
        if guarded then act:set { [busy] = true, control_failed = false } end
        -- 旧版按钮的空心只是显示占位，向原生层传回快照时必须保留「未知」。
        local target = s
        if name == "like" and not s.like_known then
            target = {}
            for k, v in pairs(s) do if k ~= "liked" then target[k] = v end end
        end
        local ok, err = media[name](target)
        if err then island.log.warn("media." .. name .. ": " .. err) end
        -- 只反馈命令结果，播放状态等播放器事件确认。
        local failed = not ok
        if guarded then
            -- 汽水等待回执期间由原生层另行禁用。旧版网易云不报告状态，只防一秒连点。
            local pending = name == "like" and not failed
            if pending then
                like_timer = island.after(s.is_local_session and not s.like_known and 1000 or 2000, function()
                    like_timer = nil
                    act:set { like_busy = false, liked = act.state.like_known and act.state.liked }
                end)
            end
            -- 只撤销本次操作积压的点击，其他按钮保留原 Key 和按压动画。
            act:set { [revision] = (s[revision] or 0) + 1, [busy] = pending, control_failed = failed }
        elseif s.control_failed ~= failed then
            act:set { control_failed = failed }
        end
    end
end
local actions = {
    previous = control("previous"), next = control("next"), like = control("like"),
    play = control("play"), pause = control("pause"), toggle = control("toggle"),
}

local function view(s)
    return render(s, cfg, actions)
end

local function refresh(reason)
    local s, err = media.current()
    if err and err ~= last_read_error then island.log.warn(err) end
    last_read_error = err
    local previous = act and act.state
    local missing = not s or s.status == "closed"
    if not missing then prepare(s) end
    -- 窗口隐藏会撤销跳转并更新会话凭据，手势须失效，歌词仍可按曲目和时长复用。
    local track = previous and not missing and same_track(previous, s)
    local same = track and previous.session_id == s.session_id
    if seek_timer then
        -- 仅保护同一曲目的在途跳转，播放器回读接近目标后立即交还控制权。
        local expected = same and s.can_seek and s.duration == previous.duration
            and s.status == previous.status and playhead(previous)
        if reason == "seek" then
            seek_timer = nil
            if expected and expected == s.position then return end
        elseif expected and math.abs(s.position - expected) > 1 then
            s.position = expected
        else
            stop_seek()
        end
    end
    -- 切歌会短暂撤销会话或清空元数据。保留展开档位和页码，连续空事件不延长宽限期。
    if previous and reason ~= "gap" and (missing or s.status == "changing" or s.status == "opened"
        or (s.title == "" and previous.title ~= "") or (track and s.duration == 0 and previous.duration > 0)) then
        if not gap then
            stop_playback()
            gap = island.after(1800, function() refresh("gap") end)
            -- 取消订阅不会冻结宿主仍在采样的进度和歌词，须同时替换绑定时钟。
            if previous.playback_rate > 0 and previous.duration > 0 then
                local seconds = playhead(previous)
                sync_clock { position = seconds, clock = island.clock { position_ms = seconds * 1000, rate = 0 } }
            end
        end
        return
    end
    local resumed = gap ~= nil
    if gap then gap:cancel(); gap = nil end
    if missing then
        stop_playback()
        stop_like()
        if act then act:finish(); act = nil end
        return
    end

    -- 即使恢复后曲名相同，也撤销断开前的手势。普通进度和电平更新保留操作 Key。
    if not same or resumed then track_id = track_id + 1 end
    if like_timer then
        -- 窗口隐藏或重连会更新会话编号，同一播放器同曲仍要防连点。按钮消失不代表取消喜欢。
        if s.like_error or not track or not s.supports_like or s.like_known and previous.liked ~= s.liked then
            stop_like()
        elseif not s.like_known then
            s.liked = previous.liked
        end
    elseif same and previous.can_like and (not s.can_like
        or previous.like_known ~= s.like_known or previous.liked ~= s.liked) then
        -- 在客户端操作也会改变按钮含义，丢弃岛上排队中的旧手势。
        s.like_revision = (previous.like_revision or 0) + 1
    end
    s.like_busy = like_timer ~= nil
    s.track_id, s.details, s.show_lyrics = track_id, details, prefer_lyrics
    s.clock = island.clock { position_ms = s.position * 1000, rate = s.playback_rate }
    s.lyrics = lyrics.update(s, track and previous, wants_lyrics(s), sync_clock)
    timing.locate(s, s)
    s.output = media.output() or false
    s.levels = track and s.playback_rate > 0 and s.output and s.output.volume > 0 and previous.levels or quiet
    -- 异步收藏在后台复核后才知道是否送达；失败时立即解除本次防连点。
    s.control_failed = s.like_error ~= nil
    if s.like_error then island.log.warn("media.like: " .. s.like_error) end
    s.like_error = nil
    -- 红心或本地跳转临时失效会换发 session_id，系统音量不依赖这份凭据。
    s.volume_open = presentation == "expanded" and track and previous.volume_open and details
        and cfg.show_progress and s.output and s.duration > 0 or false
    s.images = cover.update(s, previous, presentation ~= nil, function(patch) act:set(patch) end)
    if not act or accent ~= cfg.accent then
        accent = cfg.accent
        act = island.activity {
            id = activity_id, channel = "playback", priority = 70, accent = accent,
            state = s, view = view,
        }
    else
        act:set(s)
    end
    sync_clock()
    start_tick(s)
end

function actions.seek(value)
    if gap or not act then return end
    local s = act.state
    if not s.can_seek or not s.details or not cfg.show_progress or s.volume_open then return end
    local seconds = value * s.duration
    local ok, err = media.seek(s, seconds)
    if err then island.log.warn("media.seek: " .. err) end
    if ok then
        stop_seek()
        sync_clock { position = seconds, control_failed = false,
            clock = island.clock { position_ms = seconds * 1000, rate = s.playback_rate } }
        -- 给每秒上报一次的播放器留一轮采样；没有回执时也要恢复实际进度。
        seek_timer = island.after(1250, function() refresh("seek") end)
    else
        act:set { control_failed = true }
    end
end

function actions.set_volume(value)
    if gap or not act then return end
    local s = act.state
    if not s.output then return end
    local updated, err = media.set_volume(s.output.id, value)
    if err then island.log.warn(err) end
    -- 设备切换或拒绝写入时回读实际值，取消宿主的拖动预览。
    local output = updated or media.output() or false
    sync_clock { output = output, volume_open = output and s.volume_open, control_failed = not updated,
        levels = output and output.volume > 0 and s.levels or quiet }
    start_tick(act.state)
end

function actions.toggle_volume()
    if gap or not act or not act.state.output then return end
    -- M 点扬声器直接展开音量；没有进度条可返回时再点收起。
    local timeline = cfg.show_progress and act.state.duration > 0
    details = not details or timeline
    sync_clock { details = details, volume_open = timeline and not act.state.volume_open }
    start_tick(act.state)
end

function actions.toggle_details()
    if gap or not act then return end
    details = not details
    refresh()
end

function actions.page_changed(_, key)
    if not act then return end
    prefer_lyrics = key == "lyrics"
    sync_clock { show_lyrics = prefer_lyrics, volume_open = false }
    start_tick(act.state)
end

island.preview(function(request)
    if request.kind ~= "activity" or request.channel ~= activity_id then return end
    local track = {
        title = "海岸线", artist = "岛屿乐队", album = "沿途",
        supports_like = true, can_like = true, liked = true,
        track_id = 0, position = 96, duration = 243, playing = true, details = true,
        clock = island.clock { position_ms = 96000, rate = 0 },
        can_previous = true, can_toggle = true, can_next = true, can_seek = true,
        output = { id = "preview", volume = 0.65 }, levels = { 0.55, 1, 0.32, 0.78, 0.46, 0.88, 0.23 },
        line = 4, lyrics = cfg.online_lyrics and {
            { text = "落日沉进了海面" }, { text = "风从远处来" }, { text = "掠过安静的站台" },
            { text = "沿着海岸线" }, { text = "灯塔在雾里亮起来" }, { text = "等一艘船靠岸" },
            { text = "听见潮声说晚安" },
        },
    }
    prepare(track)
    track.images = cover.decode("media.store/coast.jpg", track.themed)
    return { view = view(track), accent = cfg.accent }
end)

island.on("presentation", function(id, mode)
    if id ~= activity_id or mode == presentation then return end
    -- 热重载时宿主可能先重放呈现，稍后才交付首份媒体快照。
    presentation = mode
    if not act then return end
    local s = act.state
    if not mode then cover.stop() end
    if wants_lyrics(s) or (mode and (s.cover_url or s.qq_cover) and not s.images.compact) then
        refresh()
    else
        stop_boundary()
        lyrics.stop()
        if s.volume_open then act:set { volume_open = false } end
        start_tick(s)
    end
end)
island.on("settings", function(settings)
    -- 补图回调捕获了旧主题；其余请求由 refresh 按新权限和可见性决定是否撤销。
    if cfg.cover_theme ~= settings.cover_theme then cover.stop() end
    cfg = settings
    if act then refresh() end
end)
island.on("island.media", function() refresh() end)
local watch, err = media.watch()
-- 订阅成功会投递首份快照，失败时才单独读取。
if not watch then
    island.log.warn(err)
    refresh()
end
island.on("unload", function()
    stop_playback()
    stop_like()
    if gap then gap:cancel() end
    if watch then watch:cancel() end
end)
