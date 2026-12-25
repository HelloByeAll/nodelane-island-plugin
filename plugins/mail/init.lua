--[[
==IslandPlugin==
@id          mail
@name        邮箱
@description 合并多个 IMAP 邮箱，支持 Gmail 分类收信、未读与验证码过滤、一键复制验证码、同步已读及 SMTP 发信、回复与转发
@version     0.1.20
@author      NodeLane
@api         1
@min_host    0.4.7
@icon        mail.store/icon.png
@tags        消息 效率 邮箱 Gmail
==/IslandPlugin==

==Settings==
accounts = { type = "custom", label = "邮箱账号", default = [] }
unread_only = { type = "toggle", label = "只显示未读", default = true, description = "只显示近 3 天的未读邮件；打开、复制验证码或关闭通知后从本机隐藏。关闭此选项后也显示预览范围内的已读邮件。" }
code_only = { type = "toggle", label = "只显示验证码", default = false, description = "普通邮件不显示也不弹窗，在本机视为已读；只保留带验证码的邮件。开启期间，打开邮件和复制验证码不会改动邮箱里的已读状态。" }
interval = { type = "number", label = "收信间隔", default = 30, min = 10, max = 600, step = 5, unit = "秒", description = "没有收到服务器推送时的兜底收信间隔；支持 IMAP IDLE 的邮箱有新信会立即刷新。" }
==/Settings==

==Channels==
inbox = { kind = "activity", label = "收件箱", resident = "always" }
newmail = { kind = "alert", label = "普通新邮件", level = "banner" }
code = { kind = "alert", label = "验证码与一键复制", level = "banner" }
feedback = { kind = "alert", label = "复制结果", level = "peek" }
==/Channels==
]]
-- 内置服务图标采用服务商官方图标；授权码与应用专用密码仅保存在 Windows 凭据库。
local mail, clipboard = require "island.mail", require "island.clipboard"
local ui, p = island.ui, require "island.presentation"
local color, blue, mint = p.color, "#64B5FF", "#58E1C2"
local providers = {
    qq = {
        name = "QQ 邮箱", imap = "imap.qq.com", smtp = "smtp.qq.com", smtp_port = 465, smtp_tls = "tls",
        note = "qq.com · foxmail.com", secret = "授权码",
        heading = "先在 QQ 邮箱网页版取得授权码",
        steps = {
            "在 QQ 邮箱网页版点击右上角的“设置”，再点击左侧的“账号与安全”。",
            "在新打开的页面左侧点击“安全设置”。",
            "在“POP3/IMAP/SMTP/Exchange/CardDAV 服务”下点击“开启服务”，按页面提示验证身份后生成授权码。",
            "把 16 位授权码填在下面。",
        },
        code_page = "https://wx.mail.qq.com/account",
    },
    ["163"] = {
        name = "网易 163", imap = "imap.163.com", smtp = "smtp.163.com", smtp_port = 465, smtp_tls = "tls",
        note = "163.com", secret = "授权码",
        heading = "先在网易邮箱网页版取得授权码",
        steps = {
            "在网易邮箱网页版点击页面上方的“设置”，选择“POP3/SMTP/IMAP”。",
            "开启“IMAP/SMTP 服务”，完成短信验证后页面显示授权码；已经开启的，点“新增授权密码”。",
            "授权码只显示一次，把它填在下面。",
        },
        code_page = "https://mail.163.com/",
    },
    ["126"] = {
        name = "网易 126", imap = "imap.126.com", smtp = "smtp.126.com", smtp_port = 465, smtp_tls = "tls",
        note = "126.com", secret = "授权码",
        heading = "先在网易邮箱网页版取得授权码",
        steps = {
            "在网易邮箱网页版点击页面上方的“设置”，选择“POP3/SMTP/IMAP”。",
            "开启“IMAP/SMTP 服务”，完成短信验证后页面显示授权码；已经开启的，点“新增授权密码”。",
            "授权码只显示一次，把它填在下面。",
        },
        code_page = "https://mail.126.com/",
    },
    exmail = {
        name = "腾讯企业邮箱", imap = "imap.exmail.qq.com", smtp = "smtp.exmail.qq.com",
        smtp_port = 465, smtp_tls = "tls", note = "企业自己的域名", secret = "密码或客户端专用密码",
        heading = "先在企业邮箱网页版开启 IMAP 服务",
        steps = {
            "在企业邮箱网页版进入“设置 › 收发信设置”，开启 IMAP 服务。",
            "开启了“安全登录”的账号：在“设置 › 邮箱绑定”的“客户端专用密码”处点“生成新密码”，填这个密码。其他账号填邮箱密码。",
        },
        code_page = "https://exmail.qq.com/",
    },
    outlook = {
        name = "Outlook", imap = "outlook.office365.com", smtp = "smtp-mail.outlook.com",
        smtp_port = 587, smtp_tls = "starttls", note = "outlook.com · hotmail.com · Microsoft 365",
        secret = "密码或应用专用密码",
        heading = "先在 Outlook 网页版开启 IMAP",
        steps = {
            "在 Outlook 网页版右上角打开“设置”，进入“邮件 › 转发和 IMAP”，打开“让设备和应用使用 IMAP”。",
            "个人账户需开启双重验证并创建应用专用密码；Microsoft 365 需管理员允许 IMAP 和 SMTP AUTH 后填写邮箱密码或应用专用密码。",
            "把完整邮箱地址和应用专用密码填在下面；若服务器仍拒绝登录，该账户只接受 Microsoft OAuth，当前版本尚未支持。",
        },
        code_page = "https://outlook.live.com/mail/",
    },
    gmail = {
        name = "Google · Gmail", imap = "imap.gmail.com", smtp = "smtp.gmail.com",
        smtp_port = 465, smtp_tls = "tls", note = "gmail.com", secret = "应用专用密码",
        categories = {
            { value = "primary", label = "主要" },
            { value = "social", label = "社交" },
            { value = "promotions", label = "推广" },
            { value = "updates", label = "动态" },
            { value = "forums", label = "论坛" },
        },
        category_hint = "验证码可能归入“动态”，需要接收时请一并勾选。",
        heading = "先在 Google 账号网站创建应用专用密码",
        steps = {
            "Google 账号需要已开启两步验证。",
            "打开“应用专用密码”页面，创建一个，得到 16 位密码。",
            "把这个密码填在下面。工作或学校账号可能没有这一项。",
        },
        code_page = "https://myaccount.google.com/apppasswords",
    },
    icloud = {
        name = "Apple · iCloud", imap = "imap.mail.me.com", smtp = "smtp.mail.me.com",
        smtp_port = 587, smtp_tls = "starttls", note = "icloud.com · me.com", secret = "App 专用密码",
        heading = "先在 Apple 账户网站生成 App 专用密码",
        steps = {
            "打开 account.apple.com 并登录。Apple 账户需要已开启双重认证。",
            "在“登录和安全”中选择“App 专用密码”，生成一个。",
            "把生成的密码填在下面。",
        },
        code_page = "https://account.apple.com/",
    },
    custom = {
        name = "自定义 IMAP", note = "公司、学校或自建邮箱", secret = "密码或授权码",
        heading = "填写自定义 IMAP 服务器",
        steps = {
            "确认服务器支持标准 IMAP 登录和直接 TLS（常见端口 993）。",
            "在服务商后台取得域名或 IPv4、登录名和密码或授权码。",
            "发信可选填 SMTP 服务器、端口和加密方式；发信与收信使用同一登录名和凭据。",
        },
    },
}
local choices, hosts, smtp_hosts, provider_names = {}, {}, {}, {}
for i, id in ipairs { "qq", "163", "126", "exmail", "outlook", "gmail", "icloud", "custom" } do
    local info = providers[id]
    choices[i] = { value = id, label = info.name }
    hosts[id] = info.imap
    provider_names[id] = info.name
    if info.smtp then
        smtp_hosts[id] = { host = info.smtp, port = info.smtp_port, tls = info.smtp_tls }
    end
end

-- 省略分类表示全选。按服务商声明的顺序回显和比较，损坏的配置不能当作全选。
local function category_selection(provider, values)
    local info = providers[provider]
    if not info or not info.categories then return end
    local ids, labels, selected, count = {}, {}, {}, 0
    if values ~= nil then
        if type(values) ~= "table" then return {}, "请检查分类" end
        for i, id in pairs(values) do
            if type(i) ~= "number" or i < 1 or i > #values or i % 1 ~= 0 or type(id) ~= "string" then
                return {}, "请检查分类"
            end
            selected[id], count = true, count + 1
        end
    end
    for _, item in ipairs(info.categories) do
        if values == nil or selected[item.value] then
            ids[#ids + 1], labels[#labels + 1] = item.value, item.label
        end
    end
    if values ~= nil and (#ids == 0 or #ids ~= count or count ~= #values) then return {}, "请检查分类" end
    return ids, #ids == #info.categories and "全部分类" or table.concat(labels, "、")
end

-- 白底图标只用于插件列表。岛内按天气插件的 64×64 画布绘制透明信封。
local function envelope(size)
    return ui.canvas(64, 64, function(g)
        local paper = g:linear_gradient(0, 6, 0, 42, {{0, color.primary}, {1, "#C0E3FF"}})
        local fold = g:linear_gradient(0, 36, 0, 58, {{0, "#90E4FF"}, {1, "#429BFF"}})
        g:fill({{3, 24}, {32, 8}, {61, 24}, {61, 40}, {3, 40}}, { color = "#236DD3" })
        g:rect(11, 6, 42, 38, { corner = 5, color = paper })
        g:rect(18, 15, 28, 4, { corner = 2, color = blue })
        g:rect(18, 23, 18, 4, { corner = 2, color = blue })
        g:rect(3, 44, 58, 14, { corner = 7, color = fold })
        g:fill({{3, 24}, {32, 43}, {61, 24}, {61, 51}, {3, 51}}, { color = "#318AFA" })
        -- 前折面伸入同色圆角底边，避免缩放时露出抗锯齿接缝。
        g:fill({{3, 51}, {28, 37}, {32, 36}, {36, 37}, {61, 51}, {32, 57}}, { color = fold })
    end, { frame = { w = size, h = size } })
end

local images = {}
local function logo(provider, size, unread, key)
    -- 只有内置服务能选取包内图片，网易两种域名共用官方图标。
    local name = hosts[provider] and provider or "envelope"
    if name == "163" or name == "126" then name = "netease" end
    if name == "outlook" then name = "envelope" end
    local id = name .. ":" .. size
    if not images[id] then
        images[id] = name == "envelope" and envelope(size) or ui.image("mail.store/" .. name .. ".png", {
            size = size, corner = 0, fit = "contain" })
    end
    return ui.zstack { key = key, align = "end", frame = { w = "fit" }, shrink = false, images[id],
        unread and ui.progress(1, { color = color.destructive, frame = { w = 8, h = 8 } }) or nil }
end

local function login(a)
    local user = a.username
    if not user or user == "" then
        -- iCloud 默认用 @ 前的账号；别名和自定义域可另填真实登录名。
        user = a.provider == "icloud" and a.email:match("^[^@]+") or a.email
    end
    return user
end

local function password_for(a, password)
    if a.provider == "gmail" then return (password:gsub(" ", "")) end
    return password
end

local function options(a, password)
    local custom = a.provider == "custom"
    local host = custom and a.host or hosts[a.provider]
    return { host = host, port = custom and a.port or 993, user = login(a),
        provider = a.provider, categories = a.categories,
        password = password_for(a, password), timeout_ms = 15000 }
end

local function smtp_options(a, password)
    local preset = smtp_hosts[a.provider]
    local host = preset and preset.host or (a.provider == "custom" and a.smtp_host)
    if type(host) ~= "string" or host == "" then return nil, "请先在邮箱设置中填写 SMTP 服务器" end
    local port = preset and preset.port or (a.provider == "custom" and a.smtp_port or 465)
    local mode = preset and preset.tls or (a.smtp_tls == "starttls" and "starttls" or "tls")
    return { host = host, port = port, tls = mode, user = login(a),
        password = password_for(a, password), timeout_ms = 15000 }
end

-- 每个会话至多一轮待取结果，收信和连接测试共用这张表判断忙碌并取消兜底定时器。
local waiting = {}
local function cancel(session)
    local watch = waiting[session]
    if watch then watch.timer:cancel(); waiting[session] = nil end
end
local function close(session)
    if session then cancel(session); session:close() end
end
local function close_watch(box)
    if box.watcher then box.watcher:close(); box.watcher = nil end
end
local function check(session, watch, expired)
    if waiting[session] ~= watch then return end
    local result, err = session:poll()
    if not result and not err and not expired then return end
    cancel(session)
    if not result then err = err or "timeout" end
    watch.done(result, err)
end
local function await(session, done)
    local watch = { done = done }
    waiting[session] = watch
    -- 原生事件只负责唤醒，队列满丢事件时仍取最后一次结果。
    watch.timer = island.after(16000, function() check(session, watch, true) end)
end

local errors = {
    auth = "登录被拒，请检查授权码和 IMAP 开关", invalid = "请检查收信设置",
    secret = "无法读取授权码，请重新填写", timeout = "连接超时", network = "网络连接失败",
    proxy = "系统代理连接失败，请检查代理设置和端口限制",
    tls = "TLS 握手失败，请检查证书和端口", mailbox = "已登录，无法打开收件箱",
    mark_read = "无法同步已读，请检查邮箱权限",
    category = "分类过滤不可用，请检查收信分类",
    protocol = "IMAP 响应异常", unavailable = "无法启动收信服务，请重载插件",
}
local function problem(err) return errors[err] or "连接中断，请重试" end

local function send_problem(err)
    return ({
        auth = "发信登录被拒，请检查 SMTP 授权码和 SMTP 开关",
        sender = "发件地址被拒绝，请检查邮箱设置",
        recipient = "收件人被服务器拒绝，请检查地址",
        rejected = "邮件被服务器拒收，请稍后重试",
        invalid = "请检查发件地址、收件人和邮件内容",
        timeout = "发信超时，请稍后重试",
        network = "网络连接失败，请稍后重试",
        proxy = errors.proxy,
        tls = "TLS 握手失败，请检查 SMTP 加密方式和端口",
        protocol = "SMTP 响应异常，请检查服务器设置",
        unavailable = "无法启动发信服务，请重载插件",
    })[err] or "发信失败，请稍后重试"
end

local function trim(value)
    return type(value) == "string" and value:match("^%s*(.-)%s*$") or ""
end

local compose = {
    account = "", to = "", cc = "", bcc = "", subject = "", body = "",
    in_reply_to = "", references = "", pending = false, sending = false, error = nil, result = nil,
}

local function stage_compose(fields)
    if compose.sending then return end
    compose.account = fields.account or compose.account or ""
    compose.to, compose.cc, compose.bcc = fields.to or "", fields.cc or "", fields.bcc or ""
    compose.subject, compose.body = fields.subject or "", fields.body or ""
    compose.in_reply_to, compose.references = fields.in_reply_to or "", fields.references or ""
    compose.error, compose.result, compose.pending = nil, nil, true
    island.open_settings()
end

local function prefixed(subject, prefix)
    subject = type(subject) == "string" and subject or ""
    if prefix == "回复" then
        if subject:match("^%s*回复%s*[:：]") then return subject end
        local rest = subject:match("^%s*[Rr][Ee]%s*[:：]%s*(.*)$")
        if rest then return "回复: " .. rest end
    elseif prefix == "Fwd" and subject:match("^%s*[Ff][Ww][Dd]?%s*[:：]") then
        return subject
    end
    return prefix .. ": " .. subject
end

local start_island_draft

local function reply_draft(row)
    local reply_to = type(row.reply_to) == "string" and row.reply_to or ""
    local target = reply_to ~= "" and reply_to or row.address or ""
    local message_id = type(row.message_id) == "string" and row.message_id or ""
    local refs = type(row.references) == "string" and row.references or ""
    if message_id ~= "" then
        refs = refs ~= "" and (refs .. " " .. message_id) or message_id
    end
    if not start_island_draft then return end
    start_island_draft {
        kind = "reply", account = row.account and row.account.id or "",
        to = target, subject = prefixed(row.subject, "回复"),
        body = "",
        in_reply_to = message_id, references = refs,
    }
end

local function forward_draft(row)
    local time = type(row.time) == "number" and row.time or 0
    local date = time > 0 and os.date("%Y-%m-%d %H:%M", time) or "未知"
    local sender = type(row.sender) == "string" and row.sender or ""
    local address = type(row.address) == "string" and row.address or ""
    if address ~= "" then sender = sender .. " <" .. address .. ">" end
    local recipient = type(row.recipient) == "string" and row.recipient or ""
    local header = "---------- 转发邮件 ----------\n发件人: " .. sender
        .. "\n时间: " .. date .. "\n主题: " .. (row.subject or "")
        .. "\n收件人: " .. (recipient ~= "" and recipient or row.account.email) .. "\n\n"
    if not start_island_draft then return end
    start_island_draft {
        kind = "forward", account = row.account and row.account.id or "",
        to = "", subject = prefixed(row.subject, "Fwd"),
        body = "\n\n" .. header .. (row.body or ""),
    }
end

local function compose_account(settings, id)
    for _, a in ipairs(type(settings.accounts) == "table" and settings.accounts or {}) do
        if type(a) == "table" and a.id == id and a.enabled ~= false and type(a.email) == "string" then
            return a
        end
    end
end

local function send_compose(ctx)
    if compose.sending then return end
    local function fail(message)
        compose.error, compose.result = message, nil
        ctx.session:set {}
    end
    local a = compose_account(ctx.settings, compose.account)
    if not a then return fail("请选择已启用的发件邮箱") end
    if trim(compose.to) == "" then return fail("请填写收件人") end
    if #compose.body > 256 * 1024 then return fail("正文过长，最多 256 KiB") end
    local ok, password = pcall(island.secrets.get, a.password)
    if not ok or not password then return fail("无法读取授权码，请重新填写") end
    local options, why = smtp_options(a, password)
    if not options then return fail(why) end
    local job, err = mail.send(options, {
        from = a.email, to = compose.to, cc = compose.cc, bcc = compose.bcc,
        subject = compose.subject, body = compose.body,
        in_reply_to = compose.in_reply_to or "", references = compose.references or "",
    })
    if not job then return fail(err == "invalid" and send_problem("invalid") or send_problem(err)) end
    compose.sending, compose.error, compose.result = true, nil, nil
    ctx.session:set {}
    await(job, function(result, reason)
        pcall(job.close, job)
        compose.sending = false
        if result then
            compose.to, compose.cc, compose.bcc, compose.subject, compose.body = "", "", "", "", ""
            compose.in_reply_to, compose.references = "", ""
            compose.result, compose.error = "邮件已发送", nil
        else
            compose.error, compose.result = send_problem(reason or "network"), nil
        end
        if ctx.session and ctx.session:is_open() then ctx.session:set {} end
    end)
end

local function payload_text(value)
    if type(value) == "string" then return value end
    if type(value) == "number" then return tostring(value) end
    return ""
end

local function valid_email(value)
    return type(value) == "string" and #value <= 320 and value:match("^[^@%s%c]+@[^@%s%c]+$") ~= nil
end

local function valid_host(value)
    return type(value) == "string" and #value > 0 and #value <= 253
        and value:match("^[%w.%-]+$") ~= nil and not value:find("%.%.")
        and not value:match("^%.") and not value:match("%.$")
end

local prefs_ctx, editor, prefs_feedback, connect_gen = nil, nil, nil, 0

local function prefs_update(session)
    local s = session or (prefs_ctx and prefs_ctx.session)
    if s and s:is_open() then s:set {} end
end

local function prefs_fail(message)
    prefs_feedback = { title = message, tone = "warning" }
    prefs_update()
end

local function slot_exists(slot)
    if type(slot) ~= "string" or slot == "" then return false end
    local ok, has = pcall(island.secrets.has, slot)
    return ok and has == true
end

local function cancel_connect()
    if editor and editor.attempt then
        local attempt = editor.attempt
        editor.attempt = nil
        if attempt.cancel then pcall(attempt.cancel) end
    end
end

local function editor_has_secret()
    if not editor then return false end
    if type(editor.secret) == "string" and trim(editor.secret) ~= "" then return true end
    return not editor.cleared and editor.existing ~= nil and slot_exists(editor.existing.password)
end

local function open_provider(provider)
    if not providers[provider] then return end
    connect_gen = connect_gen + 1
    editor = {
        serial = connect_gen, provider = provider, email = "",
        categories = category_selection(provider),
        imap_host = "", imap_port = 993, username = "",
        smtp_host = "", smtp_port = 465, smtp_tls = "tls",
        secret = nil, cleared = false, busy = false, error = nil, notice = nil, tested = false, from_chooser = true,
    }
end

local function open_existing(a)
    cancel_connect()
    connect_gen = connect_gen + 1
    local preset = smtp_hosts[a.provider]
    editor = {
        serial = connect_gen, existing = a, provider = a.provider or "custom", email = a.email or "",
        categories = category_selection(a.provider, a.categories),
        imap_host = a.host or "", imap_port = tonumber(a.port) or 993, username = a.username or "",
        smtp_host = a.smtp_host or "", smtp_port = tonumber(a.smtp_port) or (preset and preset.port or 465),
        smtp_tls = a.smtp_tls or (preset and preset.tls or "tls"),
        secret = nil, cleared = false, busy = false, error = nil, notice = nil, tested = false, from_chooser = false,
    }
end

local function open_chooser()
    cancel_connect()
    editor = { choosing = true }
end

local function copy_accounts(ctx)
    local out = {}
    for _, a in ipairs(type(ctx.settings.accounts) == "table" and ctx.settings.accounts or {}) do
        if type(a) == "table" then out[#out + 1] = a end
    end
    if #out == 0 then setmetatable(out, { __island_array = true }) end
    return out
end

local function copy_table(value)
    local out = {}
    for k, v in pairs(value) do out[k] = v end
    return out
end

local function commit_accounts(ctx, accounts, extra)
    if #accounts == 0 then setmetatable(accounts, { __island_array = true }) end
    local draft = { settings = { accounts = accounts } }
    if extra then
        for k, v in pairs(extra) do draft[k] = v end
    end
    return pcall(ctx.config.commit, draft)
end

local actions = {}

actions.add_account = function(_, session)
    prefs_feedback = nil
    open_chooser()
    prefs_update(session)
end

actions.editor_back = function(_, session)
    cancel_connect()
    if editor then
        if editor.choosing then
            editor = nil
        elseif editor.from_chooser then
            editor = { choosing = true }
        else
            editor = nil
        end
    end
    prefs_update(session)
end

actions.choose_provider = function(value, session)
    if not editor or not editor.choosing then return end
    open_provider(payload_text(value))
    prefs_update(session)
end

local function edit_editor(key)
    return function(value, session)
        if not editor or editor.busy then return end
        if key == "categories" then
            editor.categories = category_selection(editor.provider, value)
        elseif key == "imap_port" or key == "smtp_port" then
            editor[key] = tonumber(value) or editor[key]
        else
            editor[key] = payload_text(value)
        end
        editor.error, editor.notice, editor.tested = nil, nil, false
        prefs_update(session)
    end
end
for _, key in ipairs { "email", "imap_host", "imap_port", "username", "smtp_host", "smtp_port", "smtp_tls", "categories" } do
    actions["edit_" .. key] = edit_editor(key)
end

actions.edit_secret = function(value, session)
    if not editor or editor.busy then return end
    editor.secret = payload_text(value)
    editor.cleared = false
    editor.error, editor.notice, editor.tested = nil, nil, false
    prefs_update(session)
end

actions.clear_secret = function(_, session)
    if not editor or editor.busy then return end
    editor.secret = nil
    editor.cleared = true
    editor.error, editor.notice, editor.tested = nil, nil, false
    prefs_update(session)
end

local function prepare_editor(ctx)
    if not editor then return nil, "请选择邮箱服务。" end
    local info = providers[editor.provider]
    if not info then return nil, "请选择邮箱服务。" end
    if info.categories and #editor.categories == 0 then return nil, "请至少选择一个收信分类。" end
    local email = editor.existing and editor.existing.email or trim(editor.email)
    if not valid_email(email) then
        return nil, "请填写完整的邮箱地址，例如 name@example.com。"
    end
    local custom = editor.provider == "custom"
    local host, port = info.imap, 993
    if custom then
        host, port = trim(editor.imap_host), tonumber(editor.imap_port)
        if not valid_host(host) then
            return nil, "IMAP 服务器只填主机名，例如 imap.example.com。"
        end
        if not port or port < 1 or port > 65535 or port % 1 ~= 0 then
            return nil, "请填写有效的 IMAP 端口。"
        end
        local smtp_host = trim(editor.smtp_host)
        if smtp_host ~= "" and not valid_host(smtp_host) then
            return nil, "SMTP 服务器只填主机名，例如 smtp.example.com。"
        end
        local smtp_port = tonumber(editor.smtp_port)
        if smtp_port and (smtp_port < 1 or smtp_port > 65535 or smtp_port % 1 ~= 0) then
            return nil, "请填写有效的 SMTP 端口。"
        end
    end
    local password = type(editor.secret) == "string" and trim(editor.secret) or ""
    local using_saved = false
    if password == "" and not editor.cleared and editor.existing and slot_exists(editor.existing.password) then
        local ok, saved = pcall(island.secrets.get, editor.existing.password)
        if ok and type(saved) == "string" then
            password, using_saved = saved, true
        end
    end
    if password == "" then
        return nil, "请填写" .. info.secret .. "。"
    end
    for _, a in ipairs(type(ctx.settings.accounts) == "table" and ctx.settings.accounts or {}) do
        if type(a) == "table" and type(a.email) == "string"
            and a.email:lower() == email:lower()
            and (not editor.existing or a.id ~= editor.existing.id) then
            return nil, "这个邮箱已经添加。"
        end
    end
    local account = editor.existing and copy_table(editor.existing) or {}
    account.id = account.id or ctx.new_id()
    account.provider = editor.provider
    account.categories = info.categories and #editor.categories < #info.categories and editor.categories or nil
    account.email = email
    if account.enabled == nil then account.enabled = true end
    if type(account.password) ~= "string" or account.password == "" then
        account.password = "forms." .. ctx.new_id()
    end
    if custom then
        account.host, account.port = host, port
        account.username = trim(editor.username)
        local smtp_host = trim(editor.smtp_host)
        account.smtp_host = smtp_host ~= "" and smtp_host or nil
        account.smtp_port = tonumber(editor.smtp_port) or 465
        account.smtp_tls = editor.smtp_tls == "starttls" and "starttls" or "tls"
    end
    return { account = account, password = password, using_saved = using_saved, email = email }
end

actions.test_connect = function(_, session)
    if not editor or editor.busy or not prefs_ctx then return end
    local ctx = prefs_ctx
    local prepared, failure = prepare_editor(ctx)
    if not prepared then
        editor.error, editor.notice = failure, nil
        prefs_update(session)
        return
    end
    local probe, err = mail.test(options(prepared.account, prepared.password))
    if not probe then
        editor.error, editor.notice = problem(err), nil
        prefs_update(session)
        return
    end
    local current = editor
    current.busy, current.error, current.notice, current.tested = "test", nil, nil, false
    local attempt = { session = session, probe = probe, cancel = function() close(probe) end }
    current.attempt = attempt
    prefs_update(session)
    await(probe, function(result, reason)
        probe:close()
        if not prefs_ctx or prefs_ctx ~= ctx or editor ~= current or current.attempt ~= attempt
            or not ctx.session:is_open() then
            return
        end
        current.attempt = nil
        current.busy = false
        if result then
            current.tested, current.notice, current.error = true, "连接成功", nil
        else
            current.tested, current.notice, current.error = false, nil, problem(reason)
        end
        prefs_update(ctx.session)
    end)
end

actions.save_account = function(_, session)
    if not editor or editor.busy or not prefs_ctx then return end
    local ctx = prefs_ctx
    local prepared, failure = prepare_editor(ctx)
    if not prepared then
        editor.error, editor.notice = failure, nil
        prefs_update(session)
        return
    end
    local account = prepared.account
    local accounts, replaced = {}, false
    for _, a in ipairs(type(ctx.settings.accounts) == "table" and ctx.settings.accounts or {}) do
        if type(a) == "table" and a.id == account.id then
            accounts[#accounts + 1], replaced = account, true
        elseif type(a) == "table" then
            accounts[#accounts + 1] = a
        end
    end
    if not replaced then accounts[#accounts + 1] = account end
    local secrets = {}
    if not editor.existing or not prepared.using_saved then secrets[account.password] = prepared.password end
    if not commit_accounts(ctx, accounts, next(secrets) and { secrets = secrets } or nil) then
        editor.error, editor.notice = "保存失败，请重试。", nil
        prefs_update(session)
        return
    end
    prefs_feedback = { title = "已保存 " .. prepared.email, tone = "positive" }
    editor = nil
    prefs_update(ctx.session)
end

local function toggle_account(id, enabled, session)
    local ctx = prefs_ctx
    if not ctx then return end
    local list, found = copy_accounts(ctx), false
    for i, a in ipairs(list) do
        if a.id == id then
            local copy = copy_table(a)
            copy.enabled = enabled
            list[i], found = copy, true
            break
        end
    end
    if not found then return end
    if commit_accounts(ctx, list) then prefs_feedback = nil else prefs_fail("保存失败，请重试。") end
    prefs_update(session)
end

local function remove_account(id, session)
    local ctx = prefs_ctx
    if not ctx then return end
    local list, removed, slots = {}, nil, {}
    for _, a in ipairs(type(ctx.settings.accounts) == "table" and ctx.settings.accounts or {}) do
        if type(a) == "table" and a.id == id then
            removed = a
            if type(a.password) == "string" then slots[#slots + 1] = a.password end
        elseif type(a) == "table" then
            list[#list + 1] = a
        end
    end
    if not removed then return end
    if not commit_accounts(ctx, list, { remove = { title = removed.email or "邮箱账号", slots = slots } }) then
        return prefs_fail("删除失败，请重试。")
    end
    if editor and editor.existing and editor.existing.id == id then
        cancel_connect()
        editor = nil
    end
    prefs_feedback = nil
    prefs_update(session)
end

local function compose_edit(key)
    return function(value, session)
        if compose.sending then return end
        compose[key] = payload_text(value)
        compose.error, compose.result = nil, nil
        prefs_update(session)
    end
end
for _, key in ipairs { "account", "to", "cc", "bcc", "subject", "body" } do
    actions["compose_" .. key] = compose_edit(key)
end
actions.compose_send = function(_, session)
    if prefs_ctx then send_compose(prefs_ctx) end
    prefs_update(session)
end

local function compose_tab()
    local list = {}
    for _, a in ipairs(type(prefs_ctx.settings.accounts) == "table" and prefs_ctx.settings.accounts or {}) do
        if type(a) == "table" and a.enabled ~= false and type(a.id) == "string" and type(a.email) == "string" then
            list[#list + 1] = { value = a.id,
                label = a.email .. " · " .. (provider_names[a.provider] or a.provider or "邮箱") }
        end
    end
    local children = {}
    if #list == 0 then
        children[1] = island.prefs.callout { title = "请先在「收信」页添加并启用邮箱账号", tone = "warning" }
    else
        local known = false
        for _, option in ipairs(list) do if option.value == compose.account then known = true end end
        if not known then compose.account = list[1].value end
        children[#children + 1] = island.prefs.select { id = "compose-account", label = "发件邮箱",
            value = compose.account, options = list, disabled = compose.sending, on_change = "compose_account" }
        children[#children + 1] = island.prefs.text { id = "compose-to", label = "收件人",
            value = compose.to, placeholder = "多个地址用逗号分隔", disabled = compose.sending, on_change = "compose_to" }
        children[#children + 1] = island.prefs.text { id = "compose-cc", label = "抄送（Cc）",
            value = compose.cc, disabled = compose.sending, on_change = "compose_cc" }
        children[#children + 1] = island.prefs.text { id = "compose-bcc", label = "密送（Bcc）",
            value = compose.bcc, disabled = compose.sending, on_change = "compose_bcc" }
        children[#children + 1] = island.prefs.text { id = "compose-subject", label = "主题",
            value = compose.subject, disabled = compose.sending, on_change = "compose_subject" }
        children[#children + 1] = island.prefs.textarea { id = "compose-body", label = "正文",
            value = compose.body, placeholder = "写点什么…", disabled = compose.sending, on_change = "compose_body" }
    end
    if compose.result then
        children[#children + 1] = island.prefs.callout { title = compose.result, tone = "positive" }
    end
    if compose.error then
        children[#children + 1] = island.prefs.callout { title = compose.error, tone = "destructive" }
    end
    children[#children + 1] = island.prefs.action {
        label = compose.sending and "正在发送…" or "发送邮件", style = "primary",
        loading = compose.sending, disabled = compose.sending, on_click = "compose_send",
    }
    return { id = "compose", title = "写信", children = {
        island.prefs.section {
            title = "写邮件",
            description = "通过已保存账号的 SMTP 发信；回复与转发会自动填入收件人和引用内容，密送地址不写入邮件头。",
            children = children,
        },
    } }
end

local function mail_tab()
    local items = {}
    for _, a in ipairs(type(prefs_ctx.settings.accounts) == "table" and prefs_ctx.settings.accounts or {}) do
        if type(a) == "table" and type(a.id) == "string" then
            local account = a
            local provider = provider_names[account.provider] or account.host or "请检查服务器"
            local _, summary = category_selection(account.provider, account.categories)
            if summary then provider = provider .. " · " .. summary end
            items[#items + 1] = island.prefs.entity_item {
                id = account.id, title = account.email or "请检查邮箱地址", icon = "Mail",
                subtitle = provider .. (account.provider == "custom" and account.host and (" · " .. account.host) or ""),
                enabled = account.enabled ~= false,
                on_toggle = function(enabled, session) toggle_account(account.id, enabled, session) end,
                on_edit = function(_, session) open_existing(account); prefs_update(session) end,
                on_delete = function(_, session) remove_account(account.id, session) end,
            }
        end
    end
    local children = {}
    if prefs_feedback then
        children[#children + 1] = island.prefs.callout {
            id = "mail-feedback", title = prefs_feedback.title, tone = prefs_feedback.tone or "neutral" }
    end
    children[#children + 1] = island.prefs.row {
        id = "mail-intro",
        title = "连接邮箱后，新邮件显示在通知页和岛上，邮件里的验证码可以直接复制。",
        description = "邮件客户端或网页邮箱已经发出 Windows 通知的，不需要再连接。",
    }
    children[#children + 1] = island.prefs.section {
        id = "mail-accounts", title = "邮箱账号",
        description = "收发信自动跟随 Windows 系统代理。只读取收件箱里的新邮件，不改变已读状态。授权码或登录凭据加密保存在本机。",
        actions = { island.prefs.action { id = "mail-add", label = "添加邮箱", icon = "Add",
            style = "primary", on_click = "add_account" } },
        children = { island.prefs.collection {
            id = "mail-accounts-list", items = items,
            empty = island.prefs.empty { icon = "Mail", title = "还没有连接邮箱",
                description = "支持 QQ、网易、Gmail、iCloud 等邮箱，以及任何提供 IMAP 的公司或学校邮箱。" },
        } },
    }
    children[#children + 1] = island.prefs.settings_section { keys = { "unread_only", "code_only", "interval" } }
    children[#children + 1] = island.prefs.section { title = "阅读与提醒", children = {
        island.prefs.row { title = "每个账号只同步近 3 天的邮件", description = "预览最近 12 封邮件和最近 12 封未读。首次收信时，已有未读会亮红点，但不弹提醒。默认只显示未读，打开邮件或成功复制验证码后同步为已读。" },
        island.prefs.row { title = "关闭通知与删除账号", description = "点 × 只在本机隐藏通知并标为已读，不会删除服务器邮件；删除邮箱账号会一并清除已保存的授权码。" },
    } }
    return { id = "mail", title = "收信", children = children }
end

local function provider_items()
    local items = {}
    for _, id in ipairs { "qq", "163", "126", "exmail", "outlook", "gmail", "icloud", "custom" } do
        local info = providers[id]
        items[#items + 1] = { id = id, title = info.name, description = info.note, icon = "Mail" }
    end
    return items
end

local function editor_view()
    if not editor then return nil end
    if editor.choosing then
        return island.prefs.subview {
            title = "添加邮箱", on_close = "editor_back",
            children = { island.prefs.section {
                title = "选择邮箱服务",
                description = "选择要连接的邮箱服务，下一步会显示该服务获取授权码或专用密码的步骤。",
                children = { island.prefs.template_picker {
                    id = "mail-provider-picker", items = provider_items(), on_select = "choose_provider",
                } },
            } },
        }
    end
    local info = providers[editor.provider] or providers.custom
    local serial = tostring(editor.serial or 0)
    local busy = editor.busy ~= false
    local children = {}
    if editor.existing then
        children[#children + 1] = island.prefs.row {
            id = "connect-identity", icon = "Mail", title = editor.existing.email or "请检查邮箱地址",
            description = info.name .. (info.imap and (" · " .. info.imap) or ""),
        }
    end
    local steps = {}
    for i, step in ipairs(info.steps or {}) do
        steps[#steps + 1] = island.prefs.row { id = "connect-step-" .. i, title = i .. ". " .. step }
    end
    if info.code_page then
        local host = info.code_page:match("^https://([^/]+)") or ""
        steps[#steps + 1] = island.prefs.link { id = "connect-open-page", label = "打开 " .. host .. " ↗", url = info.code_page }
    end
    children[#children + 1] = island.prefs.card { id = "connect-steps", title = info.heading, children = steps }
    if not editor.existing then
        children[#children + 1] = island.prefs.text {
            id = "connect-email-" .. serial, label = "邮箱地址", value = editor.email or "",
            placeholder = "name@example.com", disabled = busy, on_change = "edit_email",
        }
    end
    if editor.provider == "custom" then
        children[#children + 1] = island.prefs.text {
            id = "connect-host-" .. serial, label = "IMAP 服务器", value = editor.imap_host or "",
            placeholder = "imap.example.com", disabled = busy, on_change = "edit_imap_host",
        }
        children[#children + 1] = island.prefs.number {
            id = "connect-port-" .. serial, label = "IMAP TLS 端口", value = tonumber(editor.imap_port) or 993,
            min = 1, max = 65535, step = 1, disabled = busy, on_change = "edit_imap_port",
        }
        children[#children + 1] = island.prefs.text {
            id = "connect-user-" .. serial, label = "登录名（可选）", value = editor.username or "",
            placeholder = "按邮箱地址自动填写", disabled = busy, on_change = "edit_username",
        }
        children[#children + 1] = island.prefs.text {
            id = "connect-smtp-host-" .. serial, label = "SMTP 服务器（发信，可选）",
            value = editor.smtp_host or "", placeholder = "smtp.example.com", disabled = busy,
            on_change = "edit_smtp_host",
        }
        children[#children + 1] = island.prefs.number {
            id = "connect-smtp-port-" .. serial, label = "SMTP 端口", value = tonumber(editor.smtp_port) or 465,
            min = 1, max = 65535, step = 1, disabled = busy, on_change = "edit_smtp_port",
        }
        children[#children + 1] = island.prefs.select {
            id = "connect-smtp-tls-" .. serial, label = "SMTP 加密",
            value = editor.smtp_tls == "starttls" and "starttls" or "tls",
            options = { { value = "tls", label = "直接 TLS（常见 465）" }, { value = "starttls", label = "STARTTLS（常见 587）" } },
            disabled = busy, on_change = "edit_smtp_tls",
        }
    end
    local saved = editor_has_secret()
    children[#children + 1] = island.prefs.secret {
        id = "connect-secret-" .. serial, label = info.secret or "授权码", has_value = saved,
        masked_hint = saved and "已保存在本机" or nil,
        placeholder = editor.existing and ("留空沿用已保存的" .. (info.secret or "授权码"))
            or ("粘贴" .. (info.secret or "授权码")),
        disabled = busy, on_change = "edit_secret", on_clear = "clear_secret",
    }
    if info.categories then
        children[#children + 1] = island.prefs.multiselect {
            id = "connect-categories-" .. serial, label = "收信分类", options = info.categories,
            value = editor.categories, searchable = false, disabled = busy, on_change = "edit_categories",
        }
        children[#children + 1] = island.prefs.row {
            title = "仅显示和提醒所选分类的邮件，全选则不限制分类。",
            description = info.category_hint,
        }
        if #editor.categories == 0 then
            children[#children + 1] = island.prefs.callout {
                title = "请至少选择一个收信分类。", tone = "warning" }
        end
    end
    if editor.notice then
        children[#children + 1] = island.prefs.callout { id = "connect-notice", title = editor.notice, tone = "positive" }
    end
    if editor.error then
        children[#children + 1] = island.prefs.callout { id = "connect-error", title = editor.error, tone = "destructive" }
    end
    local servers = editor.provider == "custom" and "你填写的服务器"
        or ((info.imap or "") .. (info.smtp and (" 和 " .. info.smtp) or ""))
    children[#children + 1] = island.prefs.row {
        id = "connect-privacy", icon = "Lock",
        title = (info.secret or "授权码") .. "加密保存在本机，只发往 " .. servers .. "。",
        description = "只读取新到的邮件，不改变已读状态。",
    }
    local ready = not busy and (not info.categories or #editor.categories > 0)
    if ready then
        local email = editor.existing and editor.existing.email or trim(editor.email)
        if email == "" or not saved or (editor.provider == "custom" and trim(editor.imap_host) == "") then ready = false end
    end
    return island.prefs.subview {
        title = (editor.existing and "重新连接 " or "连接 ") .. info.name,
        on_close = "editor_back", children = children,
        footer_actions = {
            island.prefs.action {
                id = "connect-test", label = editor.busy == "test" and "正在测试…" or "测试连接",
                style = "secondary", loading = editor.busy == "test", disabled = not ready,
                on_click = "test_connect",
            },
            island.prefs.action {
                id = "connect-save", label = editor.busy == "save" and "正在保存…" or "保存",
                style = "primary", loading = editor.busy == "save", disabled = not ready,
                on_click = "save_account",
            },
        },
    }
end

island.preferences { mount = function(ctx)
    prefs_ctx = ctx
    editor = nil
    cancel_connect()
    local first = compose.pending
    compose.pending = false
    return {
        state = {},
        actions = actions,
        view = function()
            local mail, write = mail_tab(), compose_tab()
            return island.prefs.page {
                tabs = first and { write, mail } or { mail, write },
                subview = editor_view(),
            }
        end,
        close = function()
            cancel_connect()
            editor = nil
            prefs_ctx = nil
        end,
    }
end }

local boxes, scope, alerts = {}, 0, {}
local act, timer, current, unread_only
local island_draft, island_serial = nil, 0
local draft_close, draft_send, start_new_mail
local publish, refresh, start

local function box_of(row)
    for _, box in ipairs(boxes) do
        if row.account and box.a == row.account then return box end
    end
end

-- 宿主主动结束和插件撤回共用清理逻辑，旧回调不能清掉同渠道的新提醒。
local function dismiss(kind, ended)
    local entry = alerts[kind]
    if not entry or (ended and entry ~= ended) then return end
    alerts[kind] = nil
    if entry.timer then entry.timer:cancel() end
    if not ended then entry.handle:dismiss() end
end

local function retract(row)
    local kind = row.code and "code" or "newmail"
    if alerts[kind] and alerts[kind].key == row.key then dismiss(kind) end
end

-- 沿用原记录的第三项保存最高 UID，旧版的静默水位也可作为起点。
local function load_reads(box, rows)
    local fields = {}
    box.seen = {}
    box.saved = mail.read_state(box.key)
    for n in (box.saved or ""):gmatch("%d+") do fields[#fields + 1] = tonumber(n) end
    if fields[1] == rows.validity then
        box.baseline, box.high = fields[2], fields[3]
        for i = 4, #fields do box.seen[fields[i]] = true end
    else
        box.baseline = math.max(rows.high or 0, rows[1] and rows[1].uid or 0)
        box.high = box.baseline
    end
end

-- 本机静默不改 IMAP 未读标志。
local function apply_reads(box)
    if not box.high then return end
    local quiet = island.settings.code_only
    local fields = { box.rows.validity, box.baseline, box.high }
    -- 分类切换不清掉其他分类中已关闭的通知。每个分类最多预留一窗未读。
    local categories = box.categories and providers[box.a.provider].categories
    local limit = 12 * (categories and #categories or 1)
    if not categories then box.seen = {} end
    for _, row in ipairs(box.rows) do
        -- 开启静默时把尚在排队的已读改为本地处理，旧快照回来也不再提交。
        if quiet then
            if row.pending then row.pending, row.seen, row.unread = nil, true, true end
            -- 静默普通邮件和首次接入前的验证码，仍允许新验证码提醒。
            if not row.code or row.uid <= box.baseline then row.seen = true end
        end
        -- 只给服务器仍未读的邮件留本机记录，避免已读预览挤掉已关闭的通知。
        box.seen[row.uid] = row.seen and (row.unread or row.pending) or nil
    end
    local uids = {}
    for uid in pairs(box.seen) do uids[#uids + 1] = uid end
    table.sort(uids, function(a, b) return a > b end)
    for i, uid in ipairs(uids) do
        if i <= limit then fields[#fields + 1] = uid else box.seen[uid] = nil end
    end
    local data = table.concat(fields, ":")
    -- 不覆盖无法读取的原记录；存盘失败仍可使用本轮的本机已读。
    if box.saved and data ~= box.saved then
        box.saved = mail.read_state(box.key, data)
    end
end

local function flagged(row) return row.unread and not row.seen end

local function read(row)
    retract(row)
    if not row.unread then return end
    local box = box_of(row)
    if not box then return end
    if island.settings.code_only then
        row.seen = true
        apply_reads(box)
    else
        -- 先消除红点；收信占用连接时，由该账号的下一份快照继续提交。
        row.unread, row.pending = false, true
        start(box, false, row)
    end
end

local function dismiss_mail(row)
    retract(row)
    -- 只撤回本机通知，不发送 IMAP 请求，也不取消此前阅读排队的已读同步。
    row.dismissed, row.seen = true, true
    if current == row then current = nil end
    local box = box_of(row)
    if box then apply_reads(box) end
    publish()
end

local function feedback(ok)
    return p.feedback { kind = ok and "success" or "error", title = ok and "验证码已复制" or "复制失败，请重试" }
end

local function copy(row)
    local ok, written = pcall(clipboard.write, row.code)
    local copied = ok and written
    if copied then read(row) end
    row.mark = copied and "Check" or "Warning"
    publish()
    island.alert { id = "copied", channel = "feedback", view = feedback(copied) }
end

local function code_button(row, height)
    if not row.code then return nil end
    -- 混合码可能含多个宽字母，给 8 位验证码、图标和内边距预留完整宽度。
    local wide = #row.code > 6 or row.code:find("%a")
    return ui.button(ui.hstack { spacing = 4, padding = { x = 6 },
        ui.text(row.code, { style = wide and "caption" or "label", color = mint, shrink = false }),
        ui.symbol(row.mark or "Copy", { size = 15, color = row.mark == "Warning" and color.warning or mint }),
    }, function() copy(row) end, { key = "copy:" .. row.key, accent = mint, frame = { w = wide and 120 or nil, h = height or 36 }, shrink = false,
        accessible_name = "复制验证码 " .. row.code })
end

local function dismiss_button(row)
    return ui.button(ui.symbol("Dismiss", { size = 16, color = color.secondary }), function()
        dismiss_mail(row)
    end, { key = "dismiss:" .. row.key, accessible_name = "关闭邮件通知",
        frame = { w = 36, h = 36 }, shrink = false })
end

local function banner(row)
    local label = row.code and "验证码" or "新邮件"
    local tint = row.code and mint or blue
    return {
        compact = { leading = logo(row.account.provider, 22), trailing = ui.text(label, { color = tint }) },
        expanded = { size = "m", leading = logo(row.account.provider, 44),
            center = ui.hstack { spacing = 6, frame = { w = "fill" },
                p.titles(row.sender, row.address ~= "" and row.address or row.account.email),
                ui.spacer(), code_button(row),
            },
            bottom = ui.text(row.code and "点击复制验证码" or row.subject, { lines = 2, color = color.secondary }) },
    }
end

local function notify(row)
    local kind = row.code and "code" or "newmail"
    dismiss(kind)
    local entry = { key = row.key }
    alerts[kind] = entry
    entry.handle = island.alert { id = row.key, channel = kind, view = banner(row), accent = row.code and mint or blue,
        duration = row.code and 10 or 4, on_click = row.code and function() copy(row) end,
        on_end = function() dismiss(kind, entry) end }
    -- 验证码主动撤回，避免自然超时后留在宿主的待阅列表。
    if row.code then
        entry.timer = island.after(8000, function() if alerts[kind] == entry then dismiss(kind) end end)
    end
end

local function stamp(row)
    if row.time > 0 and row.time < 4102444800 then return os.date("%m-%d %H:%M", row.time) end
    return ""
end

local function list(s)
    local pages = { key = "mail:" .. s.scope }
    for i = 1, math.min(#s.rows, 16), 2 do
        local page = { key = "page:" .. i, spacing = 8, frame = { w = "fill" } }
        for j = i, math.min(i + 1, #s.rows) do
            local row = s.rows[j]
            local item = ui.hstack { spacing = 8, padding = { x = 10 }, frame = { w = "fill" },
                logo(row.account.provider, 22, flagged(row)),
                ui.vstack { align = "start", spacing = 2, frame = { w = "fill" },
                    ui.hstack { spacing = 4, frame = { w = "fill" },
                        ui.text(row.sender), ui.spacer(),
                        ui.text(stamp(row), { color = color.secondary, style = "caption", shrink = false }),
                    },
                    ui.text(row.subject, { style = "subtitle", color = color.secondary }),
                },
            }
            page[#page + 1] = ui.hstack { spacing = 6, frame = { w = "fill" },
                ui.button(item, function()
                    read(row)
                    current = row
                    publish()
                end, { key = "open:" .. row.key, frame = { w = "fill", h = 46 },
                    accessible_name = (flagged(row) and "未读，" or "") .. "阅读 " .. row.sender .. "，" .. row.subject }),
                code_button(row),
                dismiss_button(row),
            }
        end
        pages[#pages + 1] = ui.vstack(page)
    end
    return #pages > 1 and ui.pager(pages) or pages[1]
end

local function circle(key, symbol, label, click, loading)
    return ui.button(ui.symbol(symbol, { size = 16 }), click, { key = key, accessible_name = label,
        frame = { w = 36, h = 36 }, shrink = false, loading = loading })
end

-- XL 的正文从 y=100 开始；阅读和写信共用一条分隔线，正文占满可用宽度。
local mail_divider = ui.canvas(480, 260, function(g)
    g:rect(24, 92, 432, 1, { color = "#FFFFFF22" })
end)

-- 手动配置的地址可能包含硬换行，宿主只接受单行滚动。
local function email_scroll(value)
    if value:match("^[!-~]+$") then return { mode = "bounce", delay_ms = 900, end_delay_ms = 900 } end
end

local draft_labels = { to = "收件人", cc = "抄送", bcc = "密送", subject = "主题", body = "正文" }

local function select_field(d, field)
    return function()
        if island_draft ~= d or d.sending or d.field == field then return end
        d.field = field
        publish()
    end
end

-- XL 左栏固定宽 64 DIP。把字段名排到正文左沿，跨栏的标签和值共用一次切换动作。
local function draft_row(d, field)
    local active, label, value = d.field == field, draft_labels[field], d[field]
    local activate = select_field(d, field)
    local title = ui.button(ui.hstack { frame = { w = "fill" },
        ui.text(label, { color = active and blue or color.secondary, frame = { w = "fill" } }),
        ui.symbol("Edit", { size = 12, color = active and blue or color.tertiary }),
    }, activate, { key = "draft-label-" .. field, accessible_name = "编辑" .. label, accent = "#FFFFFF00",
        disabled = d.sending, frame = { w = "fill", h = 22 } })
    local empty = value == ""
    if empty then value = "未填写" end
    local content = ui.button(ui.text(value, {
        frame = { w = "fill" }, padding = { x = 9 }, truncate = "middle", transition = "none",
        color = empty and color.secondary or color.primary,
    }), activate, { key = "draft-field-" .. field, accessible_name = label .. "：" .. value,
        disabled = d.sending, selected = active, accent = active and blue or "#FFFFFF38", frame = { w = "fill", h = 22 } })
    return title, content
end

local function cc_button(d, field)
    local active, label, value = d.field == field, draft_labels[field], d[field]
    return ui.button(ui.hstack { spacing = 2,
        ui.text(label, { style = "caption", color = active and blue or color.secondary }),
        value ~= "" and ui.symbol("Check", { size = 10, color = blue }) or nil,
    }, select_field(d, field), { key = "draft-field-" .. field, selected = active, accent = active and blue or "#FFFFFF76",
        disabled = d.sending, frame = { w = 42, h = 22 }, shrink = false,
        accessible_name = label .. (value ~= "" and ("：" .. value) or "") })
end

local function draft_view(d)
    local a = compose_account(island.settings, d.account)
    local provider = a and a.provider
    local sender = a and a.email or "未选择发件邮箱"
    local icon = logo(provider, 22, nil, "mail")
    local kind = d.kind == "reply" and "回复邮件" or d.kind == "forward" and "转发邮件" or "写邮件"
    local title = ui.text(kind, { key = "draft-title", style = "metric", frame = { h = 18 } })
    local field = d.field
    local multiline = field == "body"
    -- 地址确认后只补空主题；回复或转发已有主题时直接回到正文。
    local next_field = field ~= "subject" and trim(d.subject) == "" and "subject" or "body"
    local placeholder = multiline and (d.kind == "reply" and "点击这里写下回复…" or "点击这里输入正文…")
        or field == "subject" and "点击输入邮件主题" or "点击输入" .. draft_labels[field] .. "邮箱，多个地址用逗号或分号分隔"
    local function sync(text)
        if island_draft ~= d or d.sending or (d[field] == text and not d.error) then return end
        -- 同一 Key 刷新保留原生选区；正文不出现在头部，输入时无需逐字重排。
        local redraw = not multiline or d.error
        d[field], d.error = text, nil
        if redraw then publish() end
    end
    local editor = ui.text_editor(d[field], {
        key = "mail-draft:" .. d.serial .. ":" .. field,
        multiline = multiline,
        max_length = multiline and 32767 or 4096,
        enter_behavior = multiline and "newline" or "submit",
        autofocus = true, readonly = d.sending == true,
        placeholder = placeholder,
        on_change = sync, on_commit = sync,
        -- Esc 会回传进入编辑前的值。只允许撤销单行字段，正文失焦时仍保留输入。
        on_cancel = not multiline and sync or nil,
        on_submit = function(text)
            if island_draft ~= d or d.sending then return end
            d[field] = text
            if multiline then
                draft_send()
            else
                d.error, d.field = nil, next_field
                publish()
            end
        end,
    })
    local to_label, to = draft_row(d, "to")
    local subject_label, subject = draft_row(d, "subject")
    -- 左、中两栏共享 18 + 22 + 22 的行高和两个 1 DIP 间距。
    local leading = ui.vstack { align = "start", spacing = 1, frame = { w = "fill" }, title, to_label, subject_label }
    local hint = multiline and "Ctrl+Enter 发送" or "Enter → " .. draft_labels[next_field]
    local center = ui.vstack { frame = { w = "fill" }, spacing = 1,
        ui.hstack { spacing = 10, padding = { left = 9 }, frame = { w = "fill", h = 18 },
            ui.hstack { spacing = 5, frame = { w = "fill" },
                logo(provider, 16, nil, "mail"),
                ui.text(sender, { style = "caption", color = color.secondary, truncate = "middle", scroll = email_scroll(sender) }),
            },
            ui.text(d.error or (d.sending and "正在发送…" or "编辑" .. draft_labels[field]),
                { style = "caption", color = d.error and color.warning or blue, frame = { max_w = 170 },
                    shrink = false, scroll = { mode = "bounce" } }),
            not d.error and not d.sending and ui.text(hint, { style = "caption", color = color.secondary, shrink = false }) or nil,
        },
        ui.hstack { spacing = 4, frame = { w = "fill" }, to, cc_button(d, "cc"), cc_button(d, "bcc") },
        ui.hstack { spacing = 4, frame = { w = "fill" },
            subject,
            not multiline and ui.button(ui.hstack { spacing = 4,
                ui.symbol("ChevronDown", { size = 12, color = blue }),
                ui.text(d.kind == "new" and d.body == "" and "写正文" or "回到正文", { style = "caption", color = blue }),
            }, select_field(d, "body"), { key = "draft-field-body", disabled = d.sending,
                frame = { w = 88, h = 22 }, shrink = false }) or nil,
        },
    }
    local trailing = ui.vstack { align = "end", spacing = 10,
        ui.button(ui.symbol("Dismiss", { size = 13 }), draft_close, { key = "draft-close", accessible_name = "取消写信",
            disabled = d.sending, frame = { w = 24, h = 24 } }),
        ui.button(ui.hstack { spacing = 5, ui.symbol("\u{E724}", { size = 15, color = blue }), ui.text("发送") },
            draft_send, { key = "draft-send", accent = blue, loading = d.sending, accessible_name = "发送邮件",
                disabled = d.sending, frame = { w = 64, h = 30 } }),
    }
    return {
        active = true,
        minimal = icon,
        compact = { leading = icon, trailing = title },
        expanded = {
            size = "xl", background = mail_divider,
            leading = leading, center = center, trailing = trailing, bottom = editor,
        },
    }
end

local function view(s)
    if island_draft then return draft_view(island_draft) end
    local icon = logo(s.provider, 22, s.unread, "mail")
    local expanded
    local row = s.current
    if row then
        local from = row.address ~= "" and row.address or row.sender
        expanded = { size = "xl", background = mail_divider,
            leading = ui.vstack { align = "start", frame = { w = "fill" }, spacing = 2,
                ui.button(ui.hstack { spacing = 4, ui.symbol("ChevronLeft", { size = 13 }), ui.text("返回") },
                    function() current = nil; publish() end,
                    { key = "back", accessible_name = "返回收件箱", frame = { w = "fill", h = 28 } }),
                ui.text("发件人", { color = color.secondary }),
                ui.hstack { frame = { w = "fill" }, ui.text("收件人", { color = color.secondary }),
                    ui.spacer(), logo(row.account.provider, 16, nil, "mail") },
            },
            center = ui.vstack { frame = { w = "fill" }, spacing = 2,
                -- 验证码只与标题共用一行，长码也不挤占收发地址。
                ui.hstack { frame = { w = "fill", h = 28 }, spacing = 8,
                    ui.text(row.subject, { style = "title", frame = { w = "fill" }, scroll = { mode = "bounce" } }),
                    code_button(row, 28),
                    ui.text(stamp(row), { style = "caption", color = color.secondary, shrink = false }),
                },
                ui.hstack { frame = { w = "fill" }, spacing = 4,
                    ui.vstack { frame = { w = "fill" }, align = "start", spacing = 2,
                        ui.hstack { spacing = 6,
                            ui.text(from, { truncate = "middle", layout_priority = 1 }),
                            row.sender ~= from and ui.text(row.sender, { style = "caption", color = color.secondary }) or nil,
                        },
                        ui.text(row.recipient ~= "" and row.recipient or row.account.email, { truncate = "middle" }),
                    },
                    ui.button(ui.text("回复"), function() reply_draft(row) end,
                        { key = "reply:" .. row.key, accessible_name = "回复邮件",
                            frame = { w = 42, h = 30 }, shrink = false }),
                    ui.button(ui.text("转发"), function() forward_draft(row) end,
                        { key = "forward:" .. row.key, accessible_name = "转发邮件",
                            frame = { w = 42, h = 30 }, shrink = false }),
                },
            },
            trailing = ui.vstack { frame = { h = 64 }, dismiss_button(row), ui.spacer() },
            bottom = ui.scroll_text(row.body, { key = "body:" .. row.key }),
        }
    else
        local bottom = list(s)
        -- 设置占右栏，与列表的关闭按钮对齐；其余按钮沿用宿主固定的 12 DIP 栏间距。
        local header = { frame = { w = "fill" }, spacing = 12,
            ui.vstack { frame = { w = "fill", min_w = 48 }, align = "start", spacing = 2,
                ui.text(s.title, { key = "title", style = s.provider and "label" or "title",
                    truncate = "middle", scroll = email_scroll(s.title) }),
                ui.text(s.status, { key = "sub", style = "caption", color = color.secondary, scroll = { mode = "bounce" } }),
            },
        }
        if s.multiple then
            header[#header + 1] = circle("next", "ChevronRight", "切换邮箱", function()
                scope = (scope + 1) % (#boxes + 1)
                publish()
            end)
        end
        local trailing
        if s.empty then
            trailing = ui.button(ui.text("添加邮箱"), island.open_settings,
                { key = "settings", frame = { w = 88, h = 36 } })
        else
            header[#header + 1] = circle("compose", "Edit", "写邮件", start_new_mail)
            header[#header + 1] = circle("refresh", "Refresh", "立即收信", function() refresh(true) end, s.loading)
            trailing = circle("settings", "Settings", "邮箱设置", island.open_settings)
        end
        expanded = { size = bottom and "l" or "s", leading = logo(s.provider, 44, s.unread, "mail"),
            center = ui.hstack(header), trailing = trailing, bottom = bottom }
    end
    return { active = s.unread, minimal = icon, compact = { leading = icon, vertical = icon }, expanded = expanded }
end

function publish()
    local selected = boxes[scope] or (#boxes == 1 and boxes[1])
    local s = { scope = scope, rows = {}, unread = false, current = current, empty = #boxes == 0, multiple = #boxes > 1,
        title = selected and selected.a.email or "收件箱", provider = selected and selected.a.provider }
    local codes_only = island.settings.code_only
    for _, box in ipairs(boxes) do
        if box.loading then s.loading = true end
        if not selected or box == selected then
            s.problem = box.problem or s.problem
            if box.high and not box.saved then s.problem = s.problem or "本机已读未保存" end
            for _, row in ipairs(box.rows) do
                if not row.dismissed and (not codes_only or row.code)
                    and (not unread_only or flagged(row)) then
                    s.rows[#s.rows + 1] = row
                    if flagged(row) then s.unread = true end
                end
            end
        end
    end
    if not selected then
        table.sort(s.rows, function(a, b)
            if a.time ~= b.time then return a.time > b.time end
            if a.uid ~= b.uid then return a.uid > b.uid end
            return a.key < b.key
        end)
    end
    local empty_text
    if unread_only then
        empty_text = codes_only and "暂无未读验证码" or "暂无未读邮件"
    else
        empty_text = codes_only and "暂无验证码" or "暂无邮件"
    end
    s.status = s.empty and "请添加或启用邮箱" or s.problem or (s.loading and "正在收信…")
        or (#s.rows == 0 and empty_text or (s.unread and "有未读邮件" or "暂无新邮件"))
    if act then act:set { inbox = s }
    else
        act = island.activity { id = "inbox", channel = "inbox", accent = blue,
            state = { inbox = s }, view = function(state) return view(state.inbox) end }
    end
end

start_island_draft = function(fields)
    if not fields then return end
    island_serial = island_serial + 1
    island_draft = {
        serial = island_serial, kind = fields.kind or "new", account = fields.account or "",
        in_reply_to = fields.in_reply_to or "", references = fields.references or "",
        to = fields.to or "", cc = fields.cc or "", bcc = fields.bcc or "",
        subject = fields.subject or "", body = fields.body or "",
        field = trim(fields.to) == "" and "to" or "body", sending = false, error = nil,
    }
    publish()
end

start_new_mail = function()
    local selected = boxes[scope] or (#boxes == 1 and boxes[1]) or boxes[1]
    if not selected then island.open_settings(); return end
    start_island_draft { kind = "new", account = selected.a.id }
end

draft_close = function()
    if not island_draft or island_draft.sending then return end
    island_draft = nil
    publish()
end

draft_send = function()
    local d = island_draft
    if not d or d.sending then return end
    local to, cc, bcc, subject = trim(d.to or ""), trim(d.cc or ""), trim(d.bcc or ""), trim(d.subject or "")
    local body = (d.body or ""):gsub("^\n+", "")
    if to == "" then
        d.error = "请填写收件人"
        d.field = "to"
        publish()
        return
    end
    if #body > 256 * 1024 then
        d.error = "正文过长，最多 256 KiB"
        d.field = "body"
        publish()
        return
    end
    local a = compose_account(island.settings, d.account)
    if not a then
        d.error = "请选择已启用的发件邮箱"
        publish()
        return
    end
    local ok, password = pcall(island.secrets.get, a.password)
    if not ok or not password then
        d.error = "无法读取授权码，请检查邮箱设置"
        publish()
        return
    end
    local options, why = smtp_options(a, password)
    if not options then
        d.error = why
        publish()
        return
    end
    local job, err = mail.send(options, {
        from = a.email, to = to, cc = cc, bcc = bcc,
        subject = subject, body = body,
        in_reply_to = d.in_reply_to, references = d.references,
    })
    if not job then
        d.error = send_problem(err)
        publish()
        return
    end
    d.sending, d.error = true, nil
    publish()
    await(job, function(result, reason)
        pcall(job.close, job)
        if island_draft ~= d then return end
        d.sending = false
        if result then
            island_draft = nil
            publish()
            island.alert { id = "sent", channel = "feedback", view = p.feedback { kind = "success", title = "邮件已发送" } }
        else
            d.error = send_problem(reason or "network")
            publish()
        end
    end)
end

local function merge(box, rows)
    local known, fresh, pending = {}, nil, nil
    local changed = #rows ~= #box.rows
    for _, row in ipairs(box.rows) do known[row.uid] = row end
    -- 红点按未读状态显示；弹窗只看本次运行中新到的邮件，重连、删信都不回退。
    local same = box.rows.validity == rows.validity
    if not same then load_reads(box, rows) end
    local high = same and box.high
    local top = math.max(box.high, rows.high or 0)
    for i, row in ipairs(rows) do
        local old = same and known[row.uid]
        if old then
            -- 收信中的旧快照不能点亮刚清除的红点。服务器确认后，其他客户端的改动再次生效。
            if not row.unread then old.pending = nil; retract(old) end
            if old.pending then pending = old end
            local unread = row.unread and not old.pending
            if old.unread ~= unread then old.unread, changed = unread, true end
            rows[i], known[row.uid] = old, nil
        else
            row.seen = box.seen[row.uid]
            row.account = box.a
            row.key = box.a.id .. ":" .. rows.validity .. ":" .. row.uid
            changed = true
            if high and row.uid > high and row.unread and (not fresh or (row.code and not fresh.code)) then fresh = row end
        end
        top = math.max(top, row.uid)
    end
    for _, old in pairs(known) do
        if current == old then current = nil end
        retract(old)
    end
    local advanced = top ~= box.high
    box.high, box.rows = top, rows
    if changed or not same or advanced then apply_reads(box) end
    if fresh and flagged(fresh) then notify(fresh) end
    return changed, pending
end

local function receive(box, result, err)
    local visible = box.loading or box.problem
    box.loading, box.blocked, box.problem = nil, nil, nil
    if result then
        local changed, pending = merge(box, result)
        -- 同一连接串行提交，合并后仍在当前 UID 有效期内的邮件才可重试。
        if pending then start(box, false, pending) end
        if not changed and not visible then return end
    else
        close(box.session)
        box.session = nil
        close_watch(box)
        box.blocked = err == "auth" or err == "secret" or err == "invalid"
        box.problem = problem(err)
        -- 刷新失败保留可读邮件，标明是上次结果；相同故障不反复刷新界面。
        if err == "mark_read" then
            -- 服务器明确拒绝写入时恢复红点，避免反复尝试只读邮箱。
            for _, row in ipairs(box.rows) do
                if row.pending then row.pending, row.unread = nil, true end
            end
        elseif #box.rows > 0 then
            box.problem = box.problem .. " · 显示上次结果"
        end
        if visible == box.problem then return end
    end
    publish()
end

function start(box, manual, mark)
    if waiting[box.session] or (box.blocked and not manual) then return end
    local a = box.a
    if box.session then
        local ok
        if mark then ok = box.session:mark_read(box.rows.validity, mark.uid)
        else ok = box.session:refresh() end
        if not ok then close(box.session); box.session = nil; close_watch(box) end
    end
    if not box.session then
        local ok, password = pcall(island.secrets.get, a.password)
        if not ok or not password then return receive(box, nil, "secret") end
        local opts = options(a, password)
        local session, err = mail.open(opts)
        if not session then return receive(box, nil, err) end
        -- 同一条配置更换登录名也要重新建立起点，换授权码则沿用。
        box.key = table.concat({ a.id, opts.host, opts.port, opts.user }, "\0")
        box.session = session
        -- 独立的 IDLE 连接只负责推送“有新信”的唤醒，正文与已读仍走上面的主连接。
        if mail.watch and not box.watcher then box.watcher = mail.watch(opts) end
    end
    box.loading = manual or not box.rows.validity
    await(box.session, function(result, err) receive(box, result, err) end)
end

function refresh(manual)
    for _, box in ipairs(boxes) do start(box, manual) end
    if manual then publish() end
end

local function stop()
    if timer then timer:cancel(); timer = nil end
    for _, box in ipairs(boxes) do close(box.session); close_watch(box) end
    for kind in pairs(alerts) do dismiss(kind) end
    boxes, scope, current = {}, 0, nil
end

island.on("island.mail.ready", function()
    for session, watch in pairs(waiting) do check(session, watch) end
    for _, box in ipairs(boxes) do
        -- poll 会清除推送标记。主连接空闲后再取，避免收信中的旧快照吞掉新推送。
        if box.watcher and not waiting[box.session] and box.watcher:poll() then start(box, false) end
    end
end)

local function configure(cfg)
    local active, changed = {}, not act
    local filter_changed = unread_only ~= cfg.unread_only
    unread_only = cfg.unread_only
    for _, a in ipairs(cfg.accounts) do
        if type(a) == "table" and a.enabled ~= false and type(a.id) == "string" and type(a.email) == "string" then
            local ids = category_selection(a.provider, a.categories)
            active[#active + 1] = { a = a, rows = {}, categories = ids and table.concat(ids, ",") }
            local old = boxes[#active]
            for _, key in ipairs { "id", "provider", "host", "port", "email", "username", "password" } do
                if not old or old.a[key] ~= a[key] then changed = true; break end
            end
        end
    end
    if changed or #active ~= #boxes then
        stop()
        boxes = active
        refresh(true)
    else
        -- 仅替换过滤范围发生变化的账号，撤回旧快照和提醒，保留整箱 IDLE 监听。
        for i, box in ipairs(active) do
            local old = boxes[i]
            if old.categories ~= box.categories then
                close(old.session)
                for _, row in ipairs(old.rows) do
                    if current == row then current = nil end
                    retract(row)
                end
                box.watcher, boxes[i] = old.watcher, box
                start(box, true)
            end
        end
        -- 只改提醒或间隔时保留连接、收信水位与当前详情，立即撤回普通邮件提醒。
        if timer then timer:cancel() end
        if cfg.code_only then
            dismiss("newmail")
            for _, box in ipairs(boxes) do apply_reads(box) end
        end
        -- 切换列表范围时恢复临时隐藏的行；本机已读仍由 seen 保留。
        if filter_changed then
            for _, box in ipairs(boxes) do
                for _, row in ipairs(box.rows) do row.dismissed = nil end
            end
        end
        if current and ((cfg.code_only and not current.code)
            or (filter_changed and unread_only and not flagged(current))) then
            current = nil
        end
        publish()
    end
    if #boxes > 0 then timer = island.every(cfg.interval * 1000, refresh) end
end

island.preview(function(r)
    local row = { key = "demo", sender = "云端相册", subject = "登录验证码", account = { email = "demo@example.com" },
        address = "login@example.com", time = os.time(), unread = true, code = "028641" }
    local note = { key = "note", sender = "小林", subject = "周末的骑行路线", address = "lin@example.com",
        account = row.account, time = row.time - 3600 }
    if r.channel == "inbox" then
        return { accent = blue, view = view { rows = { row, note }, title = "收件箱", status = "有未读邮件",
            scope = 0, unread = true, multiple = true } }
    elseif r.channel == "newmail" then return { accent = blue, view = banner(note) }
    elseif r.channel == "code" then return { accent = mint, view = banner(row) }
    elseif r.channel == "feedback" then return { accent = mint, view = feedback(true) } end
end)
island.on("presentation", function(id, mode)
    if id == "inbox" and mode ~= "expanded" then
        if island_draft then return end
        if current then current = nil; publish() end
    end
end)
island.on("settings", configure)
island.on("unload", function()
    stop()
    for session in pairs(waiting) do close(session) end
    if act then act:finish() end
end)
configure(island.settings)
