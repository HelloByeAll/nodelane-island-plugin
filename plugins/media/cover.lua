local http = require "island.http"
local json = require "island.json"
local p = require "island.presentation"
local ui = island.ui
local M = {}
local pending, timer

local sizes = {
    compact  = { key = "cover", size = p.size.cover, corner = 6, fit = "cover", shrink = false },
    minimal  = { key = "cover", size = p.size.minimal, corner = 11, fit = "cover" },
    expanded = { key = "cover", size = 64, corner = 13, fit = "cover" },
}

function M.decode(source, themed)
    local ok, image = pcall(ui.image_source, source)
    if not ok then return {} end
    local images = {}
    for name, opts in pairs(sizes) do
        local ok, view = pcall(ui.image, image, opts)
        if not ok then return {} end
        images[name] = view
    end
    if themed then
        -- 宿主按 2.5 倍预缩放，模糊底图长边用 480 像素即可，避免大图滤镜阻塞插件线程。
        local ok, background = pcall(ui.image, image, {
            key = "artwork", size = 192, fit = "contain", blur = 24, brightness = 0.24, saturation = 0.85,
        })
        if ok then
            images.background = background
            -- 按调暗后最亮的背景校验文字对比度，灰阶图用浅灰强调色。
            images.accent = image:accent { background = "#3E3E3E", fallback = "#E4E4E9" }
        end
    end
    return images
end

function M.stop()
    local cancel = pending
    pending = nil
    if cancel then cancel() end
    if timer then timer:cancel(); timer = nil end
end

local function backoff()
    -- 失败后只放开下一次媒体事件的重试，不自行轮询。
    timer = island.after(5000, function() timer = nil end)
end

local function get(url, headers, receive)
    local cancel
    cancel = http.request_async({ url = url, headers = headers, timeout_ms = 5000, follow_redirects = false }, function(reply)
        if not cancel or pending ~= cancel then return end
        pending = nil
        if reply and reply.status == 200 and type(reply.body) == "string" and #reply.body <= 512 * 1024 then
            return receive(reply.body)
        end
        backoff()
    end)
    pending = cancel
    if not cancel then backoff() end
end

local function singers(list)
    if type(list) ~= "table" then return end
    local names = {}
    for _, singer in ipairs(list) do
        if type(singer) ~= "table" or type(singer.name) ~= "string" then return end
        names[#names + 1] = singer.name
    end
    return table.concat(names, "/")
end

local function qq_album(s, body)
    local result = json.decode(body)
    local data = type(result) == "table" and result.code == 0 and result.data
    local song = type(data) == "table" and data.song
    local list = type(song) == "table" and song.list
    if type(list) ~= "table" then return end
    local artist = s.artist:gsub("%s*/%s*", "/")
    -- 只用同曲、同专辑的封面，不能取搜索首项或预加载的下一首。图片地址只拼入专辑编号。
    for i = 1, 10 do
        local item = list[i]
        if type(item) == "table" and item.songname == s.title and (s.album == "" or item.albumname == s.album)
            and type(item.interval) == "number" and math.abs(item.interval - s.duration) <= 2
            and type(item.albummid) == "string" and #item.albummid == 14 and item.albummid:match("^%w+$")
            and singers(item.singer) == artist then
            return "https://y.gtimg.cn/music/photo_new/T002R300x300M000" .. item.albummid .. ".jpg"
        end
    end
    return false
end

function M.update(s, previous, visible, publish)
    local app = ((s.app_id or ""):match("[^/\\]+$") or ""):lower():gsub("%.exe$", "")
    local qq = not s.is_video and (app == "tencent.qqmusic" or app == "qqmusic" or app == "qq音乐") and s.duration > 0
        and #s.title + #s.artist <= 1024 and s.title:find("%S") ~= nil and s.artist:find("%S") ~= nil
    local track = previous and previous.track_id == s.track_id and math.abs(previous.duration - s.duration) <= 2
    -- QQ 音乐重发同曲属性时可能暂时清空缩略图；只保留本曲已成功显示的系统封面。
    if qq and track and not previous.is_video and previous.images.compact then s.cover = s.cover or previous.cover end
    -- 状态浅合并，来源消失也要显式清掉。系统封面优先于网络补图。
    s.cover, s.cover_url = s.cover or false, s.cover_url or false
    s.qq_cover = qq and s.online_lyrics and not s.cover and not s.cover_url
    local same = previous and previous.cover == s.cover and previous.cover_url == s.cover_url
        and previous.qq_cover == s.qq_cover and (not s.qq_cover or track)
    -- 换曲撤销在途请求；同专辑仍可复用已完成的封面，切换主题也无需重新下载。
    if not same or previous.track_id ~= s.track_id then M.stop() end
    local download = same and previous.images.download
    if s.cover or download then
        if same and previous.themed == s.themed then return previous.images end
        local images = M.decode({ bytes = s.cover or download }, s.themed)
        images.download = download
        return images
    end
    if same and previous.images.unmatched then return previous.images end
    if not visible or pending or timer or not (s.cover_url or s.qq_cover) then return {} end
    local function download(url)
        get(url, nil, function(bytes)
            local images = M.decode({ bytes = bytes }, s.themed)
            if not images.compact then return backoff() end
            images.download = bytes
            publish { images = images }
        end)
    end
    if s.cover_url then
        download(s.cover_url)
    else
        -- QQ 22.92 通常先报标题，随后才报封面。等一轮属性更新，连续切歌不发请求。
        timer = island.after(600, function()
            timer = nil
            local query = (s.artist .. " " .. s.title):gsub("[^%w%-._~]", function(c)
                return string.format("%%%02X", c:byte())
            end)
            get("https://c.y.qq.com/soso/fcgi-bin/client_search_cp?format=json&w=" .. query .. "&p=1&n=10",
                { Referer = "https://y.qq.com/" }, function(body)
                    local url = qq_album(s, body)
                    if url then return download(url) end
                    -- 曲库正常返回但没有同曲时不反复搜索；无效响应跟随网络错误退避。
                    if url == nil then return backoff() end
                    publish { images = { unmatched = true } }
                end)
        end)
    end
    return {}
end

return M
