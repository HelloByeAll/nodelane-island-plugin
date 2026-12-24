--[[
==IslandPlugin==
@id          mijia
@name        米家
@description 在岛上控制灯光、空调、水暖毯等常用设备，查看路由器、家电和传感器状态
@version     0.3.0
@author      NodeLane
@api         1
@min_host    0.4.13
@tags        实用工具 米家 智能家居
==/IslandPlugin==

==Settings==
account = { type = "custom", label = "本机账号与常用设备", default = {} }
width = { type = "slider", label = "展开宽度", default = 560, min = 380, max = 920, step = 10, unit = "DIP" }
height = { type = "slider", label = "展开高度", default = 340, min = 240, max = 580, step = 10, unit = "DIP" }
==/Settings==

==Channels==
home = { kind = "activity", label = "常用设备", resident = "always" }
==/Channels==
]]
local mi, json, http = require "island.mijia", require "island.json", require "island.http"
local view, p = require "view", island.prefs
local s = { homes = {}, devices = {}, pins = {}, cards = {}, photos = {} }
local ctx, act, worker, pending, timer
local messages = {
    auth = "登录已失效，请退出后重新扫码", expired = "二维码已过期，请重新扫码",
    limited = "请求过于频繁，请稍后再试", withdrawn = "当前客户端已停用，请检查更新",
    network = "无法连接米家，请检查网络后重试", timeout = "请求超时，请刷新确认",
    storage = "无法读写本机凭据", denied = "没有控制权限", offline = "设备离线",
    unconfirmed = "暂未确认设备状态，请刷新", tooLarge = "设备目录过大",
    protocol = "无法解析米家响应", unsupported = "设备不支持此操作",
    stale = "设备已变更，请刷新", closed = "连接已关闭，请刷新",
}

local function publish()
    if act then act:set { data = s } end
    if ctx and ctx.session:is_open() then ctx.session:set {} end
end

local function clear_photos()
    for _, photo in pairs(s.photos) do
        if photo.cancel then photo.cancel(); photo.cancel = nil end
    end
    s.photos = {}
end

local function fetch_photo(urls, photo, index)
    if not urls[index] then return end
    photo.cancel = http.request_async({ url = urls[index], timeout_ms = 5000, follow_redirects = false }, function(reply)
        photo.cancel = nil
        if reply and reply.status == 200 and #reply.body <= 2 * 1024 * 1024 then
            -- 直接按目标大小解码，宿主为高 DPI 最多保留 100×100 像素，不缓存原图。
            local ok, image = pcall(island.ui.image, { bytes = reply.body }, { size = 40, fit = "contain", corner = 10 })
            if ok then
                photo.image = image
                if act then act:set { data = s } end
                return
            end
        end
        fetch_photo(urls, photo, index + 1)
    end)
    if not photo.cancel then fetch_photo(urls, photo, index + 1) end
end

local function load_photos()
    -- 同型号、同封面的设备共用一次下载和一份缩略图；失败后等下一次读取再试。
    local previous, current = {}, {}
    for _, photo in pairs(s.photos) do
        if photo.image or photo.cancel then previous[photo.key] = photo end
    end
    s.photos = {}
    for id, card in pairs(s.cards) do
        local urls = card.artwork
        if urls and urls[1] then
            local key = table.concat(urls, "\0")
            local photo = current[key] or previous[key]
            if not photo then
                photo = { key = key }
                fetch_photo(urls, photo, 1)
            end
            current[key], previous[key] = photo, nil
            s.photos[id] = photo
        end
    end
    for _, photo in pairs(previous) do if photo.cancel then photo.cancel() end end
end

local function stop()
    clear_photos()
    s.detail, s.page = nil, nil
    if timer then timer:cancel(); timer = nil end
    if worker then mi.close(worker); worker = nil end
    pending, s.busy, s.scan, s.qr = nil, nil, nil, nil
end

local function fail(err)
    local op = s.busy
    if s.scan or err == "auth" or err == "closed" then stop() end
    s.busy = nil
    s.error = messages[err] or (op == "write" and "控制结果未知，请刷新确认" or "米家请求失败，请重试")
    if err == "auth" or err == "closed" or op == "homes" then
        clear_photos()
        s.detail, s.page = nil, nil
        s.homes, s.devices, s.pins, s.home, s.title = {}, {}, {}, nil, nil
    end
    -- 写入是否已生效未知，撤下旧开关，等用户主动刷新。
    s.cards = {}
    publish()
end

local function receive()
    if not pending then return end
    local body, err = mi.take(worker)
    if not body and not err then return end
    timer:cancel()
    local done, op = pending, s.busy
    timer, pending = nil, nil
    -- 关窗先撤销租约，close 可能排在登录回执后面。
    if s.scan and (not ctx or not ctx.session:is_open()) then stop(); return publish() end
    if not body then return fail(err) end
    if op ~= "login" and op ~= "poll" then
        body = json.decode(body)
        if type(body) ~= "table" then return fail("protocol") end
    end
    s.busy = nil
    done(body)
end

local function request(op, done, ...)
    if pending then return end
    if not worker then worker = mi.start() end
    if not worker then return fail("unavailable") end
    local ok, err = mi.request(worker, op, ...)
    if not ok then return fail(err) end
    s.busy, s.error, pending = op, nil, done
    -- 峰值时宿主可淘汰唤醒事件，回执留在 DLL；仅有请求在途时兜底检查。
    timer = island.every(1000, receive)
    publish()
end
island.on("island.mijia.ready", receive)
island.on("unload", stop)

local function selected()
    local by_id, pins = {}, {}
    for _, d in ipairs(s.devices) do by_id[d.id] = d end
    for _, id in ipairs(s.account.pins or {}) do
        if by_id[id] and #pins < 8 then
            pins[#pins + 1], by_id[id] = by_id[id], nil
        end
    end
    return pins
end

local function read()
    local ids = {}
    for _, d in ipairs(s.pins) do ids[#ids + 1] = json.quote(d.id) end
    if #ids == 0 then clear_photos(); return publish() end
    request("read", function(cards)
        s.cards, s.updated = cards, os.time()
        load_photos()
        publish()
    end, "[" .. table.concat(ids, ",") .. "]")
end

local function load_devices()
    s.devices, s.pins, s.cards, s.home, s.title = {}, {}, {}, nil, nil
    for _, home in ipairs(s.homes) do
        if home.value == s.account.home or (not s.account.home and #s.homes == 1) then
            s.home, s.title = home.value, home.label
            break
        end
    end
    if not s.home then clear_photos(); return publish() end
    request("devices", function(devices)
        s.devices = devices
        s.pins = selected()
        read()
    end, s.home)
end

local function refresh()
    if pending or not s.account.slot then return end
    -- 切换凭据槽时会先关闭旧线程；普通刷新复用本代会话。
    local saved
    if not worker then
        local ok, credential = pcall(island.secrets.get, s.account.slot)
        if not ok or not credential then return fail("storage") end
        saved = credential
    end
    request("homes", function(homes)
        s.homes = homes
        load_devices()
    end, saved)
end

local function change(id, key, value)
    local card = s.cards[id]
    if pending or not card or not card[key] or not card[key].writable or card[key].value == value then return end
    request("write", function(cards)
        s.cards[id] = cards[id]
        publish()
    end, id, key, tostring(value))
end

local function apply(settings)
    local old, raw = s.account, settings.account
    local resized = s.width ~= settings.width or s.height ~= settings.height
    s.width, s.height = settings.width, settings.height
    local account = { pins = {} }
    if type(raw) == "table" and type(raw.slot) == "string" and raw.slot ~= "" then
        account.slot = raw.slot
        if type(raw.home) == "string" then account.home = raw.home end
        if account.home and type(raw.pins) == "table" then
            for _, id in ipairs(raw.pins) do
                if type(id) == "string" and #account.pins < 8 then account.pins[#account.pins + 1] = id end
            end
        end
    end
    s.account = account
    if not old or old.slot ~= account.slot then
        stop()
        s.homes, s.devices, s.pins, s.cards = {}, {}, {}, {}
        s.title, s.home, s.error, s.updated = nil, nil, nil, nil
        if account.slot then return refresh() end
        publish()
    elseif old.home ~= account.home or table.concat(old.pins, "\0") ~= table.concat(account.pins, "\0") then
        s.detail, s.page = nil, nil
        clear_photos()
        if pending then stop(); return refresh() end
        if account.home ~= s.home then return load_devices() end
        s.pins, s.cards, s.error = selected(), {}, nil
        read()
    elseif resized then
        publish()
    end
end

local function save(account, secrets)
    if not ctx or not ctx.session:is_open() then return end
    if not pcall(ctx.config.commit, { settings = { account = account }, secrets = secrets }) then
        return fail("storage")
    end
    apply(ctx.settings)
end

local function login()
    if pending or s.account.slot then return end
    s.scan = true
    request("login", function(image)
        -- 小米返回的是二维码图片，不能将其 data URL 再编码成另一个二维码。
        local ok, node = pcall(p.image, { bytes = image, alt = "用米家 App 扫码登录" })
        if not ok then return fail("protocol") end
        s.qr = node
        request("poll", function(credential)
            local slot = ctx.new_id()
            save({ slot = slot }, { [slot] = credential })
        end)
    end)
end

local function preferences()
    local slot, rows = s.account.slot, {}
    local function account_action()
        if slot then save({}, { [slot] = false })
        elseif s.scan then stop(); publish()
        else login() end
    end
    rows[1] = p.section {
        title = "米家 · 中国大陆",
        description = s.scan and (s.qr and "用米家 App 扫码并在手机上确认" or "正在获取二维码…")
            or (slot and "本机已保存登录凭据" or "登录后选择家庭和常用设备，凭据保存在 Windows 凭据库。"),
        actions = {
            p.action { label = slot and "退出登录" or s.scan and "取消登录" or "扫码登录",
                style = (slot or s.scan) and "secondary" or "primary", on_click = account_action },
            slot and p.action { label = "刷新设备", loading = s.busy ~= nil, on_click = refresh } or nil,
        },
        children = { s.qr },
    }
    if s.error then rows[#rows + 1] = p.callout { title = s.error, tone = "warning" } end
    if #s.homes > 0 then
        rows[#rows + 1] = p.search_select { id = "home", label = "家庭", options = s.homes,
            value = s.home, disabled = s.busy ~= nil, on_change = function(home)
                if home ~= s.home then save({ slot = slot, home = home }) end
            end }
    elseif slot and not s.busy and not s.error then
        rows[#rows + 1] = p.callout { title = "此账号没有可用的家庭" }
    end
    if #s.devices > 0 then
        local options, values = {}, {}
        for i, d in ipairs(s.devices) do
            local suffix = not d.online and " · 离线" or d.readonly and " · 只读" or ""
            options[i] = { value = d.id, label = d.room .. " / " .. d.name .. suffix }
        end
        for i, d in ipairs(s.pins) do values[i] = d.id end
        rows[#rows + 1] = p.multiselect { id = "pins:" .. s.home, label = "常用设备（最多 8 台）",
            options = options, value = values, disabled = s.busy ~= nil, on_change = function(ids)
                if #ids > 8 then s.error = "最多可选择 8 台设备"; return publish() end
                save({ slot = slot, home = s.home, pins = ids })
            end }
        for _, d in ipairs(s.pins) do
            rows[#rows + 1] = view.preference(d, s.cards[d.id], change, s.busy)
        end
    elseif s.home and not s.busy and not s.error then
        rows[#rows + 1] = p.callout { title = "这个家庭还没有设备" }
    end
    return p.page { tabs = {
        { id = "devices", title = "家庭与设备", children = rows },
        { id = "layout", title = "展开外观", children = {
            p.setting { key = "width" }, p.setting { key = "height" },
        } },
    } }
end

island.preferences { mount = function(context)
    ctx = context
    return { view = preferences, close = function()
        if ctx ~= context then return end
        ctx = nil
        if s.scan then stop(); publish() end
    end }
end }
island.on("settings", apply)
island.preview(function(r)
    if r.kind == "activity" and r.channel == "home" then return view.preview(s) end
end)
local function show(id, page)
    s.detail, s.page = id, page or s.page
    act:set { data = s }
end
apply(island.settings)
act = island.activity { id = "home", channel = "home", accent = view.accent, state = { data = s },
    view = function(state) return view.island(state.data, refresh, change, show) end }
island.on("presentation", function(id, mode)
    if id == "home" and mode ~= "expanded" and s.detail then show(nil) end
    if id == "home" and mode == "expanded" and not pending and #s.pins > 0
        and not s.error and os.time() - (s.updated or 0) >= 30 then read() end
end)
