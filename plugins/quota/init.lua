--[[
==IslandPlugin==
@id          quota
@name        AI 额度
@description 查看 Codex、Claude Code、Antigravity、Kiro、豆包、TRAE、DeepSeek Harness 和 WorkBuddy 等平台的订阅、积分与余额，支持同平台多账号、额度预警和 Magpie 本机缓存
@version     0.4.1
@author      NodeLane
@api         1
@min_host    0.4.12
@tags        AI 开发 额度
@icon        quota.store/icon.png
==/IslandPlugin==

==Settings==
sync = { type = "toggle", label = "启用额度同步", default = true }
automatic = { type = "toggle", label = "可见时自动刷新", default = true }
background_cli = { type = "toggle", label = "允许自动刷新启动 CLI（Antigravity、Codex 回退）", default = true }
magpie = { type = "toggle", label = "同步 Magpie 额度", default = false }
port = { type = "number", label = "127.0.0.1 端口", default = 3425, min = 1, max = 65535, step = 1 }
linked = { type = "custom", label = "缓存账号", default = [] }
muted = { type = "custom", label = "暂停的缓存平台", default = [] }
env_deepseek = { type = "toggle", label = "DeepSeek", default = true }
env_kimi = { type = "toggle", label = "Kimi", default = true }
env_stepfun = { type = "toggle", label = "阶跃星辰", default = true }
env_mimo = { type = "toggle", label = "小米 MiMo", default = true }
codex = { type = "toggle", label = "Codex", default = true }
claude = { type = "toggle", label = "Claude Code", default = true }
agy = { type = "toggle", label = "Antigravity", default = true }
kiro = { type = "toggle", label = "Kiro（优先读取 IDE，其次 CLI）", default = true }
trae = { type = "toggle", label = "TRAE CN", default = true }
dsh = { type = "toggle", label = "DeepSeek Harness（读取本机授权或已保存的 API Key）", default = false }
workbuddy = { type = "toggle", label = "WorkBuddy", default = true }
environment = { type = "toggle", label = "自动识别环境变量中的平台密钥", default = true }
wallets = { type = "custom", label = "账户余额", default = [] }
quota_warning = { type = "slider", label = "预警阈值", description = "剩余额度不高于此值时使用预警颜色。", default = 30, min = 0, max = 100, step = 1, unit = "%", gte = "quota_critical" }
quota_critical = { type = "slider", label = "告警阈值", description = "剩余额度不高于此值时优先使用告警颜色。", default = 10, min = 0, max = 100, step = 1, unit = "%", lte = "quota_warning" }
quota_color = { type = "color", label = "正常额度颜色", default = "#35DFF6" }
quota_weekly_color = { type = "color", label = "正常周限额颜色", default = "#ACF538" }
quota_warning_color = { type = "color", label = "预警颜色", default = "#FF9F0A" }
quota_critical_color = { type = "color", label = "告警颜色", default = "#FF453A" }
==/Settings==

==Channels==
usage = { kind = "activity", label = "额度与余额", resident = "always", description = "点订阅卡看各周期、重置时间和本机 Token 用量，点金额查看余额。自动刷新可关闭，Magpie 只重读缓存。" }
==/Channels==
]]
local http, json, quota = require "island.http", require "island.json", require "island.quota"
local ui, p, f, prefs = island.ui, require "island.presentation", require "island.forms", island.prefs
local color = p.color
local pink, lime, aqua = "#FF376B", "#ACF538", "#35DFF6"
local native = { "codex", "claude", "agy", "kiro", "trae", "workbuddy", "dsh" }
local plans, wallet_ids
local wallets = { "deepseek", "kimi", "stepfun", "mimo" }
local sources = {
    mimoplan = { name = "MiMo 套餐", direct = true, tint = "#FF8537", logo = "mimo",
        url = "https://token-plan-cn.xiaomimimo.com/v1/platform/token_plan" },
    glm = { name = "GLM 套餐", direct = true, tint = "#507BFF",
        url = "https://open.bigmodel.cn/api/monitor/usage/quota/limit" },
    minimax = { name = "MiniMax", direct = true, tint = pink,
        url = "https://api.minimax.cn/v1/token_plan/remains" },
    doubao = { name = "豆包", direct = true, tint = "#609DFF",
        url = "https://www.doubao.com/alice/commerce/sale/subscription/quota/summary/?aid=1044603" },
    codex = { name = "Codex", tint = pink, url = "https://chatgpt.com/backend-api/wham/usage" },
    claude = { name = "Claude", tint = lime, url = "https://api.anthropic.com/api/oauth/usage" },
    agy = { name = "Antigravity", tint = aqua },
    kiro = { name = "Kiro", tint = "#B389FF" },
    deepseek = { name = "DeepSeek", tint = "#507BFF", env = "DEEPSEEK_API_KEY",
        url = "https://api.deepseek.com/user/balance" },
    kimi = { name = "Kimi", tint = "#238AFF", env = "MOONSHOT_API_KEY",
        url = "https://api.moonshot.cn/v1/users/me/balance" },
    stepfun = { name = "阶跃星辰", tint = "#00A8FF", env = "STEPFUN_API_KEY",
        url = "https://api.stepfun.com/v1/accounts" },
    mimo = { name = "小米 MiMo", tint = "#FF8537", env = "MIMO_API_KEY",
        url = "https://api.xiaomimimo.com/v1/platform/balance" },
    dsh = { name = "DeepSeek Harness", tint = "#507BFF",
        url = "https://platform.deepseek.com/api/v0/users/get_user_summary" },
    trae = { name = "TRAE CN", tint = "#8B5CF6", logo = "trae",
        url = "https://api.trae.cn/trae/api/v2/pay/ide_user_ent_usage" },
    traecn = { name = "TRAE CN 令牌", tint = "#8B5CF6", direct = true, logo = "trae",
        url = "https://api.trae.cn/trae/api/v2/pay/ide_user_ent_usage" },
    traeintl = { name = "TRAE 国际版", tint = "#8B5CF6", direct = true, logo = "trae",
        url = "https://api-sg-central.trae.ai/trae/api/v1/pay/ide_user_ent_usage" },
    workbuddy = { name = "WorkBuddy", tint = "#2E8BFF" },
}
local workbuddy_origin = "https://www.workbuddy.cn"
local workbuddy_slot = "workbuddy.session"
local workbuddy_chunk_size = 1800

local function object(v)
    return type(v) == "table" and v or {}
end

local function number(v)
    if type(v) == "string" and v:match("^%-?%d+%.?%d*$") then v = tonumber(v) end
    if type(v) == "number" and math.abs(v) < 2^53 then return v end
end

-- os.time 会把无效日期顺延到下个月，统计截止日和重置日期都要回读校验。
local function date(value)
    if type(value) ~= "string" then return end
    local y, m, d = value:match("^(20%d%d)%-(%d%d)%-(%d%d)$")
    if not y or m < "01" or m > "12" or d < "01" or d > "31" then return end
    local fields = { year = y, month = m, day = d, hour = 12 }
    local t = os.time(fields)
    if t and os.date("%Y-%m-%d", t) == value then return fields end
end

-- Codex 用 Unix 秒；ISO 时间按标准时反推 UTC 偏移，避免跨夏令时边界时错一小时。
local function timestamp(value)
    if type(value) == "string" then
        local day, h, min, sec, zone = value:match("^([^T]+)T(%d%d):(%d%d):(%d%d)%.?%d*(.*)$")
        local fields = date(day)
        if not fields or h > "23" or min > "59" or sec > "59" then return end
        local sign, zh, zm = zone:match("^([+-])(%d%d):(%d%d)$")
        if zone ~= "Z" and (not sign or zh > "23" or zm > "59") then return end
        local offset = sign and (zh * 60 + tonumber(zm)) * (sign == "+" and 60 or -60) or 0
        fields.hour, fields.min, fields.sec, fields.isdst = h, min, sec, false
        local t = os.time(fields)
        if not t then return end
        local utc = os.date("!*t", t)
        utc.isdst = false
        value = t + (t - os.time(utc)) - offset
    end
    if number(value) and value > 0 and value < 4102444800 then return math.floor(value) end
end

-- 套餐接口可能返回毫秒时间戳。
local function epoch(v)
    local t = number(v)
    if t and t > 1e12 then t = t / 1000 end
    return timestamp(t or v)
end

local function plan_name(value)
    if type(value) ~= "string" or #value > 48 or not value:find("%S") or value:find("%c") then return end
    return ({ plus = "Plus", pro = "Pro", free = "Free", team = "Team", business = "Business",
        enterprise = "Enterprise", edu = "Edu", max = "Max", go = "Go" })[value] or value
end

local function remaining(used)
    used = number(used)
    return used and (100 - used) / 100
end

local function subscription(id, data, plan)
    local windows, main, by_period = {}, {}, {}
    local low, note, until_at = nil, nil, epoch(data.subscriptionExpiresAt)
    local function add(label, left, reset, model, expires)
        if not left or left < 0 or left > 1 then return end
        local w = { label = label, left = left, reset = epoch(reset), model = model, expires = expires }
        windows[#windows + 1] = w
        -- Antigravity 的卡片和胶囊只看 Gemini；其他模型仅列入详情，不补齐缺失的周期。
        if id == "agy" and model ~= "Gemini" then return end
        if not low or left < low.left then low = w end
        local i = by_period[label] or (#main + 1)
        by_period[label] = i
        -- Claude 单独限制某个模型时，周环仍表示全模型周限额；缺少总周窗才用模型窗。
        local current = main[i]
        if not current or (not model or current.model) and left < current.left then main[i] = w end
    end
    if id == "codex" then
        -- 官方用量接口以秒描述窗口，app-server 用分钟；两者共用同一套周期和剩余量校验。
        local by_id = object(data.rateLimitsByLimitId)
        local limits = object(by_id.codex or data.rateLimits or data.rate_limit)
        plan = limits.planType or object(data.rateLimits).planType or data.plan_type
        for _, key in ipairs({ "primary", "secondary" }) do
            local w = object(limits[key] or limits[key .. "_window"])
            local minutes = number(w.windowDurationMins) or (number(w.limit_window_seconds) or 0) / 60
            -- 免费套餐可能只返回周窗，主窗口不一定是 5 小时。
            local label = key == "primary" and "主周期" or "次周期"
            if minutes > 0 then
                if minutes == 10080 then label = "周限额"
                elseif minutes % 1440 == 0 then label = minutes / 1440 .. " 天"
                elseif minutes % 60 == 0 then label = minutes / 60 .. " 小时"
                else label = minutes .. " 分钟" end
            end
            add(label, remaining(w.usedPercent or w.used_percent), w.resetsAt or w.reset_at)
        end
    elseif id == "claude" then
        local pools = { seven_day_opus = "Opus", seven_day_sonnet = "Sonnet", seven_day_oauth_apps = "应用" }
        for i, key in ipairs({ "five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet", "seven_day_oauth_apps" }) do
            local w = object(data[key])
            add(i == 1 and "5 小时" or "周限额", remaining(w.utilization), w.resets_at, pools[key])
        end
    else
        if data.status and data.status ~= "SUCCESS" then return end
        local groups = object(object(data.command).data).groups or data.groups
        if type(groups) ~= "table" then return end
        for i, group in ipairs(groups) do
            for _, item in ipairs(object(object(group).buckets)) do
                local b = object(item)
                local period = ({ ["5h"] = "5 小时", weekly = "周限额" })[b.window]
                if period and not b.disabled then
                    local family = type(b.id) == "string" and b.id:match("^([%w]+)%-")
                    local model = ({ gemini = "Gemini", ["3p"] = "Claude/GPT" })[family] or "模型组 " .. i
                    add(period, number(b.remaining_fraction or b.remainingFraction), b.reset_time or b.resetTime, model)
                end
            end
        end
    end
    -- 成功查询后若 Gemini 窗口已消失，移除旧卡而非沿用上次的读数。
    if not low and not note then return nil, id == "agy" and "missing" or nil end
    -- 胶囊和卡片最多画两环。
    if #main > 2 then main[3] = nil end
    if main[2] and main[2].label == "5 小时" then main[1], main[2] = main[2], main[1] end
    return { windows = windows, main = main, low = low, plan = plan_name(plan), note = note,
        expiry = until_at and os.date("%Y-%m-%d %H:%M", until_at) }
end

local function money(value, currency)
    local n = number(value)
    local symbol = ({ USD = "$", CNY = "¥" })[currency]
    if symbol and n then return symbol .. string.format("%.2f", n) end
end

local function balance(id, data)
    if data.error or data.status == false or data.success == false then return end
    local amounts = {}
    local function add(currency, total, cash, gift, credit, frozen)
        local value = money(total, currency)
        if not value then return end
        local parts = {}
        local function part(label, n)
            local text = money(n, currency)
            if text then parts[#parts + 1] = label .. " " .. text end
        end
        part("现金", cash)
        part("赠金", gift)
        if credit and credit ~= 0 then part("授信", credit) end
        if frozen and frozen ~= 0 then part("冻结", frozen) end
        amounts[#amounts + 1] = { value = value, detail = table.concat(parts, "   ") }
    end
    if id == "kimi" then
        if data.code and data.code ~= 0 then return end
        local d = object(data.data)
        add(d.currency or "CNY", d.available_balance, d.cash_balance, d.voucher_balance)
    elseif id == "stepfun" then
        -- 阶跃的 total_* 是累计充值/赠送，不能拿来拆分当前余额。
        add("CNY", data.balance)
    else
        for _, entry in ipairs(object(data.balance_infos)) do
            local d = object(entry)
            if id == "deepseek" then
                add(d.currency, d.total_balance, d.topped_up_balance, d.granted_balance)
            else
                -- MiMo 的 total_available 已加回冻结款，与实际可用余额相差 frozen_balance。
                local total = number(d.total_available)
                local frozen = d.frozen_balance == nil and 0 or number(d.frozen_balance)
                if total and frozen then
                    add(d.currency, total - frozen, d.cash_balance, d.gift_balance, number(d.credit_available), frozen)
                end
            end
        end
    end
    -- 余额为零仍是有效读数；不同币种分别显示。
    if #amounts > 0 then return amounts end
end

-- 独立套餐与按量钱包分开。仅用有效的剩余比例画环，明细保留各自单位。
local function allowance()
    return { main = {}, windows = {} }
end

local function append(data, w, aside)
    if not w.left or w.left < 0 or w.left > 1 then return end
    w.external = true
    table.insert(data.windows, w)
    if aside then return end
    if #data.main < 2 then table.insert(data.main, w) end
    if not data.low or w.left < data.low.left then data.low = w end
end

-- TRAE 国区按积分、国际版按美元计量；产品档位和最早过期的积分桶是独立信息。
local function trae_usage(id, body)
    if body.code ~= nil and number(body.code) ~= 0 then return end
    local credits = id == "trae" or id == "traecn" or body.is_credits_billing == true
    local total, left, products, fallback = 0, 0, {}
    for _, item in ipairs(object(body.user_entitlement_pack_list)) do
        local row = object(item)
        local base, usage = object(row.entitlement_base_info), object(row.usage)
        local kind = number(base.product_type) or number(row.product_type)
        if not row.is_hide and kind ~= 3 then
            if kind then products[kind] = true end
            fallback = fallback or plan_name(row.display_desc) or plan_name(base.display_desc)
            local quota = object(base.quota)
            local cap = number(quota[credits and "credits_limit" or "basic_usage_limit"])
            local used = number(usage[credits and "credits_amount" or "basic_usage_amount"])
            if cap and cap > 0 and used and used >= 0 then
                total = total + cap
                left = left + math.max(0, cap - used)
            end
        end
    end
    if credits and number(body.total_balance) and number(body.total_quota) then
        total, left = number(body.total_quota), number(body.total_balance)
    end
    if total <= 0 or left < 0 or left > total then return end
    local names = { [6] = "Ultra", [4] = "Pro+", [1] = "Pro", [8] = "Lite", [100] = "Express", [0] = "Free" }
    local data = allowance()
    for _, kind in ipairs({ 6, 4, 1, 8, 100, 0 }) do
        if products[kind] then data.plan = names[kind]; break end
    end
    data.plan = data.plan or fallback
    local earliest
    for _, bucket in ipairs(object(body.credit_category_summaries)) do
        local ms = number(object(bucket).earliest_expire_time_ms)
        local t = ms and timestamp(ms / 1000)
        if t and (not earliest or t < earliest) then earliest = t end
    end
    data.note = credits and string.format("%g / %g 积分", left, total)
        or string.format("$%.2f / $%.2f", left, total)
    if earliest then data.expiry = os.date("%Y-%m-%d %H:%M", earliest) end
    append(data, { label = credits and "积分" or "美元额度", left = left / total, expires = earliest })
    return data
end

local function direct_plan(id, body)
    if id == "trae" or id == "traecn" or id == "traeintl" then return trae_usage(id, body) end
    local data = allowance()
    if id == "mimoplan" then
        local q, finish = object(body.quota), object(body.period).end_at
        local total, left = number(q.total_credits), number(q.remaining_credits)
        if body.object == "token_plan" and total and total > 0 and left then
            if type(finish) == "string" and finish:find(" ") then finish = finish:gsub(" ", "T") .. "Z" end
            append(data, { label = "积分", points = left, left = left / total, reset = epoch(finish) })
        end
    elseif id == "glm" and body.success ~= false then
        for _, entry in ipairs(object(object(body.data).limits)) do
            local w = object(entry)
            local label = ({ TOKENS_LIMIT = "Token", TIME_LIMIT = "工具" })[w.type]
            if label then
                append(data, { label = label, left = remaining(w.percentage), reset = epoch(w.nextResetTime) })
            end
        end
    elseif id == "minimax" and (object(body.base_resp).status_code or 0) == 0 then
        for _, entry in ipairs(object(body.model_remains)) do
            local w = object(entry)
            local function period(key, label, reset)
                local prefix = "current_" .. key
                local pct = number(w[prefix .. "_remaining_percent"])
                local total, count = number(w[prefix .. "_total_count"]), number(w[prefix .. "_usage_count"])
                -- 旧版 usage_count 表示剩余次数。新版优先采用明确的剩余百分比。
                local fraction = pct and pct / 100 or (total and total > 0 and count and count / total)
                if total ~= 0 then
                    append(data, { label = label, model = plan_name(w.model_name), left = fraction, reset = epoch(reset) })
                end
            end
            period("interval", "当前周期", w.end_time)
            period("weekly", "周限额", w.weekly_end_time)
        end
    end
    if data.low then return data end
end

local labels = { ["Credits"] = "积分", ["Extra credits"] = "额外积分", ["Total credits"] = "总积分",
    ["5 hours"] = "5 小时", ["7 days"] = "周限额", ["Add-on credits"] = "加量积分" }

local function cached(a)
    if not a then return nil, "缓存中未找到" end
    local data, waiting = allowance()
    local doubao = a.provider == "doubao-work" or a.provider == "doubao"
    data.read = timestamp(a.asOf) or timestamp(a.readAt)
    local problem = a.error and "平台异常" or a.readError and "读取失败" or a.asOf and "上次读数" or nil
    local total
    for _, v in ipairs(object(a.windows)) do
        if object(v).name == "Total credits" and not v.notReadSince and not v.text and not v.unlimited and v.balance == nil then
            local pct = number(v.remaining)
            if pct and pct >= 0 and pct <= 100 then total = true end
        end
    end
    for _, v in ipairs(object(a.windows)) do
        local w = object(v)
        local pct = number(w.remaining)
        if w.notReadSince then
            waiting = true
        elseif pct and not w.text and not w.unlimited and w.balance == nil then
            local item = { label = labels[w.name] or plan_name(w.name) or "额度", left = pct / 100,
                reset = timestamp(w.resetsAt), expires = timestamp(w.runsOutAt),
                expiring = number(w.runsOut), kept = number(w.outlasts) }
            local limit, used = number(w.limit), number(w.amount)
            local credits = w.unit == "credits" or doubao and w.unit == "额度"
            if credits and limit and used and used >= 0 and limit >= used then
                item.points = limit - used
            end
            local aside = w.aside
            if a.provider == "workbuddy" or a.provider == "work-buddy" then
                aside = total and w.name ~= "Total credits" or not total and w.name ~= "Credits"
            elseif doubao and w.name == "活动赠送额度" then
                -- Magpie 把赠额截止时间也放在 resetsAt，赠额过期不会自动补充。
                item.expires, item.reset, item.unknown = item.expires or item.reset, nil, "到期时间未知"
                if item.expires and item.expires <= os.time() then item.left = nil end
                aside = aside or data.low ~= nil
            end
            append(data, item, aside)
        end
    end
    if waiting then problem = "重置后未读取" end
    if type(a.balance) == "string" and #a.balance <= 32 and not a.balance:find("%c") and a.balance:find("%d") then
        data.balance = a.balance
    end
    if data.low or data.balance then return data, problem end
    return nil, problem or "暂无缓存读数"
end

-- 同一 pin 可分别返回套餐和钱包记录。按账号挑选可读窗口，保留独立余额，
-- 不让一条失败记录覆盖另一条有效记录，也不依赖网关的返回顺序。
local function account_reading(items, provider, pin)
    local best, problem, balance_text
    if not pin then return nil, "请重新关联" end
    for _, item in ipairs(items or {}) do
        if object(item).pin == pin and item.provider == provider then
            local data, err = cached(item)
            if data and not err and data.balance then balance_text = data.balance end
            if not best or (data and ((problem and not err) or (not err and data.low and not best.low))) then
                best, problem = data, err
            end
        end
    end
    if best then
        best.balance = balance_text or best.balance
        return best, problem
    end
    return nil, problem or "缓存中未找到"
end

local function read_cache(done)
    local port = number(island.settings.port)
    if not port or port % 1 ~= 0 or port < 1 or port > 65535 then return done(nil, "请检查端口") end
    local ok, cancel = pcall(http.request_async, {
        url = "http://127.0.0.1:" .. port .. "/v1/magpie/quotas?kept=1&holds=0",
        proxy = "", follow_redirects = false, timeout_ms = 2500, connect_timeout_ms = 800,
    }, function(r)
        if not r or r.status ~= 200 then return done(nil, "Magpie 离线") end
        local body = object(json.decode(r.body))
        if body.object ~= "list" or type(body.data) ~= "table" then return done(nil, "缓存格式异常") end
        done(body.data)
    end)
    if ok and cancel then return cancel end
    done(nil, "无法连接 Magpie")
end

-- 系统代理只用于官方 HTTPS 查询。省略 proxy 会沿用环境变量，传空串才是真正直连。
local function json_call(url, headers, method, body, done)
    headers.Accept = "application/json"
    local opts = { url = url, headers = headers, method = method, body = body, follow_redirects = false,
        timeout_ms = 10000, connect_timeout_ms = 4000, accept_encoding = "" }
    local proxy = quota.system_proxy()
    if proxy ~= "" then opts.proxy = proxy end
    local cancel
    local function launch()
        local function finish(r, err)
            -- 续期可能轮换凭据，不能在未收到响应时重复提交。
            if not r and opts.proxy and opts.proxy ~= "" and not headers["X-Refresh-Token"] then
                opts.proxy = ""
                return launch()
            end
            if not r then return done(nil, err == "timeout" and "查询超时" or "连接失败") end
            if r.status == 401 or r.status == 403 then return done(nil, "请重新登录", r.status) end
            if r.status == 429 then return done(nil, "请求过于频繁", 429) end
            if r.status ~= 200 then return done(nil, "查询失败", r.status) end
            done(object(json.decode(r.body)), nil, r.status)
        end
        local ok, handle = pcall(http.request_async, opts, finish)
        if ok and handle then cancel = handle else finish(nil) end
    end
    launch()
    return function() if cancel then cancel() end end
end

-- 豆包返回带千分位的积分字符串；“<1”不能当作精确用量。
local function doubao_amount(value)
    if type(value) == "string" and value:find(",") then
        local tail = value:match("^%d%d?%d?(,[^.]+)")
        if not tail or tail:gsub(",%d%d%d", "") ~= "" or value:find("%..*,") then return end
        value = value:gsub(",", "")
    end
    return number(value)
end

local function doubao_usage(body)
    local data = allowance()
    local display = object(object(body.current_subscription).display)
    data.plan = plan_name(display.short_name) or plan_name(display.product_name)
    local labels = { "5 小时", "周限额", "赠额", "套餐" }
    local function add(w, kind, model, exhausted, aside)
        local label, finish = labels[kind], epoch(w.end_time)
        if not label or kind == 3 and finish and finish <= os.time() then return end
        local total, used = doubao_amount(w.total_amount), doubao_amount(w.used_amount)
        if total and total <= 0 or used and used < 0 then return end
        local points
        if total and used then points = exhausted and 0 or math.max(0, total - used) end
        local left = exhausted and 0 or remaining(w.used_percent or w.total_used_percent)
        if not left and points then left = points / total end
        if not left or left < 0 or left > 1 then return end
        if not data.low and points then data.note = string.format("%g / %g 积分", points, total) end
        -- 赠额到期即失效，不能当作下一轮重置；旧版滚动窗口没有时间时也不推算。
        append(data, { label = label, model = model, points = points, left = left,
            reset = kind ~= 3 and finish or nil, expires = kind == 3 and finish or nil,
            unknown = kind == 3 and "到期时间未知" or nil }, aside)
    end
    -- 优先展示个人套餐；不同来源各有上限，企业或赠额用尽不应触发个人套餐预警。
    for _, key in ipairs({ "window_limit_section", "enterprise_window_limit_section", "incentive_quota_section" }) do
        local section, aside = object(body[key]), data.low ~= nil
        for _, entry in ipairs(object(section.window_limit_groups)) do
            local group = object(entry)
            local model = key == "enterprise_window_limit_section" and "企业" or plan_name(group.feature_group_name)
            for _, item in ipairs(object(group.window_limits)) do
                local w = object(item)
                add(w, number(w.window_type), model, section.usage_exhausted == true, aside)
            end
        end
    end
    if not data.low then
        for _, grant in ipairs(object(body.incentive_quota_entitlements)) do
            add(object(grant), 3, "活动", false, false)
        end
    end
    if data.low then return data end
end

-- 豆包「可用额度」明细分项：groups 按套餐 / 创作 / 赠送分组，items 是每个套餐或赠额条目。
local doubao_categories = { [1] = "套餐", [2] = "创作", [3] = "赠送" }

local function doubao_detail_usage(body, summary)
    local data = allowance()
    if type(summary) == "table" then
        local display = object(object(summary.current_subscription).display)
        data.plan = plan_name(display.short_name) or plan_name(display.product_name)
    end
    local now, groups = os.time(), {}
    local total_all, total_remaining = 0, 0
    for _, entry in ipairs(object(body.groups)) do
        local group = object(entry)
        local title = plan_name(group.title) or doubao_categories[number(group.category)]
        if title then
            local items, category_total, category_used, category_remaining = {}, 0, 0, 0
            for _, raw in ipairs(object(group.items)) do
                local item = object(raw)
                local total, used = doubao_amount(item.total_amount), doubao_amount(item.used_amount)
                if total and total > 0 and used and used >= 0 then
                    local name = plan_name(item.display_name) or "额度"
                    local finish, kind = epoch(item.end_time), number(item.time_type)
                    -- 到期类赠额只展示未到期条目；刷新类周期即使刚过刷新点也保留，等待接口更新。
                    if not (kind == 2 and finish and finish <= now) then
                        local points = math.max(0, total - used)
                        local left = math.min(1, math.max(0, points / total))
                        items[#items + 1] = {
                            label = name, model = title, points = points, left = left,
                            total = total, used = used,
                            reset = kind == 1 and finish or nil,
                            expires = kind == 2 and finish or nil,
                            unknown = not finish and (kind == 2 and "到期时间未知" or kind == 1 and "刷新时间未知") or nil,
                        }
                        category_total = category_total + total
                        category_used = category_used + used
                        category_remaining = category_remaining + points
                    end
                end
            end
            if #items > 0 and category_total > 0 then
                local left = math.min(1, math.max(0, category_remaining / category_total))
                groups[#groups + 1] = {
                    title = title, category = number(group.category), total = category_total,
                    used = category_used, remaining = category_remaining, left = left, items = items,
                }
                total_all, total_remaining = total_all + category_total, total_remaining + category_remaining
            end
        end
    end
    if #groups == 0 then return end
    local reported = doubao_amount(body.total_remaining_amount)
    -- 接口偶尔会把已不在明细里的旧额度算进 total_remaining_amount，超过可见总量时以明细合计为准。
    if reported and reported >= 0 and reported <= total_all then total_remaining = reported end
    local categories = {}
    for _, group in ipairs(groups) do
        local window = { label = group.title, points = group.remaining, left = group.left,
            unknown = "共 " .. #group.items .. " 项" }
        group.window = window
        categories[#categories + 1] = window
    end
    -- 第一页先展示套餐 / 创作 / 赠送三类汇总，再列出各分类下的具体明细。
    for _, window in ipairs(categories) do data.windows[#data.windows + 1] = window end
    for _, group in ipairs(groups) do
        for _, item in ipairs(group.items) do data.windows[#data.windows + 1] = item end
    end
    -- 主卡最多两个环：优先展示剩余比例较低的分类，并保持套餐 / 创作 / 赠送的原始顺序。
    local order = {}
    for i, window in ipairs(categories) do order[i] = { window = window, index = i } end
    table.sort(order, function(a, b)
        if a.window.left == b.window.left then return a.index < b.index end
        return a.window.left < b.window.left
    end)
    local chosen = {}
    for i = 1, math.min(2, #order) do chosen[#chosen + 1] = order[i] end
    table.sort(chosen, function(a, b) return a.index < b.index end)
    data.main = {}
    for _, item in ipairs(chosen) do data.main[#data.main + 1] = item.window end
    local left = total_all > 0 and math.min(1, math.max(0, total_remaining / total_all)) or categories[1].left
    data.low = { label = "可用", points = total_remaining, left = left }
    data.note = string.format("%g / %g 积分", total_remaining, total_all)
    data.total = total_all
    data.groups = groups
    return data
end

-- 豆包网页端登录态：允许粘贴整段 Cookie 请求头，也兼容只填 sessionid=…。
local function doubao_cookie(value)
    if type(value) ~= "string" then return nil end
    local text = value:gsub("^%s*[Cc][Oo][Oo][Kk][Ii][Ee]%s*:%s*", "")
    text = text:gsub("[\r\n]+", "; "):match("^%s*(.-)%s*$")
    if text == "" or #text > 2560 or text:find("%c") then return nil end
    local cookies, seen = {}, {}
    for item in text:gmatch("[^;]+") do
        local name, val = item:match("^%s*([%w_%-%.]+)%s*=%s*(.-)%s*$")
        if name and val and #val > 0 and #val <= 2048 and not val:find("[%c%s;]") then
            if not seen[name] then
                seen[name] = true
                cookies[#cookies + 1] = name .. "=" .. val
            end
        end
    end
    if not seen.sessionid then return nil end
    return table.concat(cookies, "; ")
end

local doubao_detail_url = "https://www.doubao.com/alice/commerce/sale/subscription/quota_balance/detail/?aid=1044603"

local function doubao_query(key, done)
    local cookie = doubao_cookie(key)
    if not cookie then
        return done(nil, "请填写豆包 Cookie（可整段粘贴，需含 sessionid=…，也可在设置中扫码登录）")
    end
    -- 带上浏览器身份头，避免纯 Cookie 请求被识别成脚本而触发验证。
    local headers = { Cookie = cookie, ["Content-Type"] = "application/json",
        ["User-Agent"] = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36",
        ["Accept-Language"] = "zh-CN,zh;q=0.9", Origin = "https://www.doubao.com",
        Referer = "https://www.doubao.com/chat/",
        ["sec-ch-ua"] = '"Google Chrome";v="147", "Chromium";v="147", "Not_A Brand";v="24"',
        ["sec-ch-ua-mobile"] = "?0", ["sec-ch-ua-platform"] = '"Windows"' }
    local active
    local function read(reply, err, status)
        local code = number(object(reply).code)
        if status == 401 or status == 403 or code == 710012001 then
            return done(nil, "请更新豆包 Cookie（可在设置中扫码登录）")
        end
        if code == 710022004 then return done(nil, "请在豆包完成验证后重试") end
        if not reply or code ~= 0 or type(reply.data) ~= "table" then return done(nil, err or "豆包查询失败") end
        return reply.data
    end
    local function with_detail(base, summary, finish)
        active = json_call(doubao_detail_url, headers, "POST", '{"product_line":"membership"}', function(reply)
            active = nil
            local detail
            if reply and number(reply.code) == 0 and type(reply.data) == "table" then
                detail = doubao_detail_usage(reply.data, summary)
            end
            finish(detail or base)
        end)
    end
    active = json_call(sources.doubao.url, headers, "POST", '{"product_line":"membership"}', function(...)
        local summary = read(...)
        if not summary then return end
        active = nil
        local data = doubao_usage(summary)
        if data then return with_detail(data, summary, done) end
        -- 部分免费账号的活动赠额只在订阅概览里；展示汇总读数时也尝试读取分项明细。
        active = json_call("https://www.doubao.com/alice/commerce/sale/subscription/overview?aid=1044603",
            headers, "POST", '{"product_line":""}', function(...)
                active = nil
                local overview = read(...)
                if not overview then return end
                local grants = doubao_usage(overview)
                if grants then return with_detail(grants, overview, done) end
                if type(overview.incentive_quota_entitlements) ~= "table" then return done(nil, "暂无读数") end
                local empty = allowance()
                empty.note = "暂无有效额度"
                active = json_call(doubao_detail_url, headers, "POST", '{"product_line":"membership"}', function(reply)
                    active = nil
                    local detail
                    if reply and number(reply.code) == 0 and type(reply.data) == "table" then
                        detail = doubao_detail_usage(reply.data, overview)
                    end
                    done(detail or empty)
                end)
            end)
    end)
    return function() if active then active() end end
end

local function request(id, key, done, login)
    if id == "doubao" then return doubao_query(key, done) end
    if type(key) == "string" and key:find("sessionid=", 1, true) then return done(nil, "请选择豆包") end
    if type(key) ~= "string" or not key:match("^[!-~]+$") then return done(nil, "请检查密钥") end
    local headers = { Authorization = "Bearer " .. key }
    if id == "mimoplan" and not key:match("^tp%-") then return done(nil, "请使用 tp- 套餐密钥") end
    if id == "glm" then headers.Authorization = key end
    local method, body
    if id == "trae" or id == "traecn" or id == "traeintl" then
        headers.Authorization, headers["Content-Type"] = "Cloud-IDE-JWT " .. key, "application/json"
        if id ~= "traeintl" then headers["X-User-Region"] = "CN" end
        method = "POST"
        body = id == "traeintl" and '{"require_usage":true}' or '{"require_usage":true,"req_source":1}'
    end
    if id == "codex" then headers["ChatGPT-Account-Id"] = login.account end
    if id == "claude" then headers["anthropic-beta"] = "oauth-2025-04-20" end
    -- 密钥只发给选中平台的固定官方地址，不跟随跳转，也不回显服务端错误正文。
    return json_call(sources[id].url, headers, method, body, function(data, err, status)
        if not data then
            if not login and (status == 401 or status == 403) then err = "密钥无效" end
            return done(nil, err, status)
        end
        if sources[id].direct or id == "trae" then return done(direct_plan(id, data)) end
        if not login then return done(balance(id, data)) end
        if id == "codex" then
            if data.account_id ~= login.account then return done(nil, "无法确认当前账号") end
            data.subscriptionExpiresAt = data.plan_type == login.plan and login.expiry or nil
        end
        done(subscription(id, data, login.plan))
    end)
end

local function header(v)
    if type(v) == "string" and v:match("^[!-~]+$") then return v end
end

local function kiro_usage(body, source)
    local data = allowance()
    data.source = source
    local plan = plan_name(object(body.subscriptionInfo).subscriptionTitle)
    data.plan = plan and plan:gsub("^[Kk][Ii][Rr][Oo]%s+", "")
    -- 只取积分窗口；总用量可能超过套餐上限，不能把超额消费算成负余额。
    local function credits(w, label, reset, expires)
        local total = number(w.usageLimitWithPrecision or w.usageLimit)
        local used = number(w.currentUsageWithPrecision or w.currentUsage)
        if not total or total <= 0 or not used or used < 0 then return end
        if expires and expires <= os.time() then return end
        local points = math.max(0, total - used)
        if not data.low then data.note = string.format("%g / %g 积分", points, total) end
        -- 试用和赠送积分单列到期时间，不与月额度相加，也不触发月额度预警。
        append(data, { label = label, points = points, left = points / total, reset = reset,
            expires = expires }, data.low ~= nil)
    end
    for _, item in ipairs(object(body.usageBreakdownList)) do
        local w = object(item)
        if w.resourceType == "CREDIT" then
            credits(w, "月积分", epoch(w.nextDateReset) or epoch(body.nextDateReset))
            local trial = object(w.freeTrialInfo)
            if trial.freeTrialStatus == "ACTIVE" then
                credits(trial, "试用积分", nil, epoch(trial.freeTrialExpiry))
            end
            for _, bonus in ipairs(object(w.bonuses)) do
                if object(bonus).status == "ACTIVE" then
                    credits(bonus, plan_name(bonus.displayName) or "赠送积分", nil, epoch(bonus.expiresAt))
                end
            end
            break
        end
    end
    if data.low then return data end
end

local function kiro_query(done)
    local token, arn, source = quota.kiro_token()
    if not token then return done(nil, arn == "missing" and "missing" or "无法读取本机登录") end
    -- 数据区由 profile 决定，不使用登录区拼接域名。Builder ID 可能没有 profile。
    local url, body = "https://codewhisperer.us-east-1.amazonaws.com/", "{}"
    if arn ~= "" then
        local region = arn:match("^arn:aws:codewhisperer:([%w%-]+):%d+:profile/[%w_%-]+$")
        if region == "eu-central-1" then url = "https://q.eu-central-1.amazonaws.com/"
        elseif region ~= "us-east-1" then return done(nil, "请检查 Kiro 配置区域") end
        body = '{"profileArn":' .. json.quote(arn) .. '}'
    end
    return json_call(url, { Authorization = "Bearer " .. token, ["Content-Type"] = "application/x-amz-json-1.0",
        ["X-Amz-Target"] = "AmazonCodeWhispererService.GetUsageLimits" }, "POST", body, function(data, err)
        done(data and kiro_usage(data, source), err)
    end)
end

-- DeepSeek Harness 只有账户余额，没有周期限额：不造百分比环，只显示金额与明细。
local function dsh_summary(data)
    if number(data.code) ~= 0 or number(object(data.data).biz_code) ~= 0 then return end
    local biz = object(object(data.data).biz_data)
    local function sums(key, field)
        local out = {}
        for _, entry in ipairs(object(biz[key])) do
            local row = object(entry)
            local value = number(row[field])
            if (row.currency == "CNY" or row.currency == "USD") and value then
                out[row.currency] = (out[row.currency] or 0) + value
            end
        end
        return out
    end
    local normal, bonus, costs = sums("normal_wallets", "balance"),
        sums("bonus_wallets", "balance"), sums("total_costs", "amount")
    local notes, details, totals = {}, {}, {}
    for _, currency in ipairs({ "CNY", "USD" }) do
        if normal[currency] or bonus[currency] then
            local cash, gift = normal[currency] or 0, bonus[currency] or 0
            local balance = cash + gift
            local value = money(balance, currency)
            if value then
                local spent = costs[currency]
                notes[#notes + 1] = value
                if costs[currency] then
                    totals[#totals + 1] = money(spent, currency)
                end
                local detail = "现金 " .. money(cash, currency) .. "   赠金 " .. money(gift, currency)
                if costs[currency] then
                    detail = detail .. "   累计消费 " .. money(spent, currency)
                end
                details[#details + 1] = detail
            end
        end
    end
    if #notes == 0 then return end
    local balance = table.concat(notes, " · ")
    return { windows = {}, main = {}, balance = balance, note = balance,
        total = #totals > 0 and table.concat(totals, " · ") or nil,
        detail = table.concat(details, "  ·  ") }
end

-- 今日消耗取平台当月逐日费用接口中今天的合计（各模型、各类 Token 费用相加）。
local function dsh_today_cost(data, day)
    if number(data.code) ~= 0 or number(object(data.data).biz_code) ~= 0 then return end
    local amounts = {}
    for _, entry in ipairs(object(object(data.data).biz_data)) do
        local group = object(entry)
        local currency = group.currency == "CNY" and "CNY" or group.currency == "USD" and "USD" or nil
        if currency then
            for _, item in ipairs(object(group.days)) do
                local row = object(item)
                if row.date == day then
                    local sum = amounts[currency] or 0
                    for _, model in ipairs(object(row.data)) do
                        for _, usage in ipairs(object(object(model).usage)) do
                            sum = sum + (number(object(usage).amount) or 0)
                        end
                    end
                    amounts[currency] = sum
                end
            end
        end
    end
    local totals = {}
    for _, currency in ipairs({ "CNY", "USD" }) do
        if amounts[currency] then totals[#totals + 1] = money(amounts[currency], currency) end
    end
    if #totals > 0 then return table.concat(totals, " · ") end
end

local function dsh_key_query(key, done)
    return request("deepseek", key, function(amounts, err)
        if not amounts then return done(nil, err) end
        local values, details = {}, {}
        for _, item in ipairs(amounts) do
            values[#values + 1] = item.value
            if item.detail and item.detail ~= "" then details[#details + 1] = item.detail end
        end
        local note = table.concat(values, " · ")
        local reading = { windows = {}, main = {}, balance = note, plan = "API Key", note = note }
        if #details > 0 then reading.detail = table.concat(details, "  ·  ") end
        done(reading)
    end)
end

local function dsh_query(done)
    local token, key = quota.dsh_token()
    if not token then return done(nil, key == "missing" and "missing" or "无法读取本机登录") end
    -- 未登录账户时退回 Harness Models 页保存的 API Key，只能显示充值与赠送余额。
    if token == "" then
        if key == "" then return done(nil, "missing") end
        return dsh_key_query(key, done)
    end
    local headers = { ["x-dsh-auth-token"] = token }
    local cancel
    cancel = json_call(sources.dsh.url, headers, nil, nil, function(data, err)
        if not data then return done(nil, err) end
        if number(data.code) == 40003 then return done(nil, "请重新登录") end
        local reading = dsh_summary(data)
        if not reading then return done(nil, "暂无读数") end
        -- 今日消耗来自平台当月逐日费用；该接口失败时仍显示余额与累计消耗。
        local now = os.date("*t", os.time())
        local day = string.format("%04d-%02d-%02d", now.year, now.month, now.day)
        local cost_url = "https://platform.deepseek.com/api/v0/usage/cost?month=" .. now.month .. "&year=" .. now.year
        cancel = json_call(cost_url, headers, nil, nil, function(cost)
            reading.today = cost and dsh_today_cost(cost, day) or nil
            done(reading)
        end)
    end)
    return function() if cancel then cancel() end end
end

local function secret(slot)
    local ok, value = pcall(island.secrets.get, slot)
    if ok and type(value) == "string" and value ~= "" then return value end
end

-- 缓存配置只可引用自己创建的槽，避免把其他来源的凭据当成账号标识展示。
local function cache_pin(slot)
    if type(slot) == "string" and slot:match("^magpie%.") then return secret(slot) end
end

-- WorkBuddy 官网给插件的登录只存凭据槽，不进入设置、视图或日志。
local function workbuddy_parts(raw)
    local bank, n = (raw or ""):match("^([ab]):(%d+)$")
    n = tonumber(n)
    if n and n >= 1 and n <= 64 then return workbuddy_slot .. "." .. bank .. ".", n end
end

local function workbuddy_session()
    local prefix, count = workbuddy_parts(secret(workbuddy_slot))
    if not prefix then return end
    local parts = {}
    for i = 1, count do
        parts[i] = secret(prefix .. i)
        if not parts[i] then return end
    end
    local s = object(json.decode(table.concat(parts)))
    local a, u = header(s.a), header(s.u)
    if not a or not u then return end
    return { a = a, r = header(s.r) or "", u = u, d = header(s.d) or "" }
end

-- Windows 单槽上限 2560 字节。先写另一组分片，最后切换索引；续期写到一半失败仍可读旧会话。
local function workbuddy_store(s)
    local a, r, u, d = json.quote(s.a), json.quote(s.r), json.quote(s.u), json.quote(s.d)
    if not (a and r and u and d) then return false, "登录凭据格式无效" end
    local body = '{"a":' .. a .. ',"r":' .. r .. ',"u":' .. u .. ',"d":' .. d .. '}'
    local size = workbuddy_chunk_size
    local count = math.ceil(#body / size)
    if count > 64 then return false, "登录凭据过长，无法保存" end
    local ok, raw = pcall(island.secrets.get, workbuddy_slot)
    if not ok then return false, "无法读取登录凭据" end
    local old, previous = workbuddy_parts(raw)
    local index = (raw and raw:sub(1, 1) == "a" and "b:" or "a:") .. count
    local prefix = workbuddy_parts(index)
    if not pcall(function()
        for i = 1, count do
            island.secrets.set(prefix .. i, body:sub((i - 1) * size + 1, i * size))
        end
        island.secrets.set(workbuddy_slot, index)
    end) then
        for i = 1, count do pcall(island.secrets.delete, prefix .. i) end
        return false, "无法保存登录凭据"
    end
    for i = 1, previous or 0 do pcall(island.secrets.delete, old .. i) end
    return true
end

local function workbuddy_clear()
    -- 退出时也清除曾因异常中断而未切换到的分片。
    for _, slot in ipairs(island.secrets.list()) do
        if slot:match("^workbuddy%.session%.[ab]%.%d+$") then island.secrets.delete(slot) end
    end
    island.secrets.delete(workbuddy_slot)
end

local function workbuddy_reading(data)
    local d = object(data.data)
    local total, left = 0, 0
    local groups = object(d.CreditGroups)
    for _, entry in ipairs(#groups > 0 and groups or object(d.Packages)) do
        local row = object(entry)
        local capacity, remain = number(row.CycleTotalCapacity), number(row.CycleRemainCapacity)
        if not capacity or not remain or capacity < 0 or remain < 0 then return end
        total, left = total + capacity, left + remain
    end
    if total <= 0 or left > total then return end
    local reading = allowance()
    reading.plan = plan_name(d.SubscriptionPackageName) or plan_name(data.SubscriptionPackageName)
        or plan_name(d.PlanName) or plan_name(d.PackageName) or plan_name(d.SubscriptionName)
    reading.note = string.format("%g / %g 积分", left, total)
    append(reading, { label = "积分", left = left / total, points = left })
    return reading
end

local function workbuddy_end(row)
    local until_at = epoch(row.DeductionEndTime)
    if until_at then return until_at end
    local day, time
    if type(row.CycleEndTime) == "string" then
        day, time = row.CycleEndTime:match("^(%d%d%d%d%-%d%d%-%d%d) (%d%d:%d%d:%d%d)$")
    end
    if day and time then return timestamp(day .. "T" .. time .. "+08:00") end
    return epoch(row.CycleEndTime)
end

local function workbuddy_package_expiry(data, code)
    local d = object(data.data)
    local accounts = d.Accounts or object(object(d.Response).Data).Accounts
    local until_at
    for _, entry in ipairs(object(accounts)) do
        local row = object(entry)
        if header(row.PackageCode) == code then
            local at = workbuddy_end(row)
            if at and (not until_at or at > until_at) then until_at = at end
        end
    end
    return until_at
end

local function workbuddy_query(done)
    local session = workbuddy_session()
    if not session then return done(nil, "missing") end
    local current = {}
    local function fetch(s, retried)
        local headers = { Authorization = "Bearer " .. s.a, ["X-User-Id"] = s.u,
            ["Content-Type"] = "application/json" }
        if s.d ~= "" then headers["X-Domain"] = s.d end
        current.cancel = json_call(workbuddy_origin .. "/billing/meter/get-user-resource-summary",
            headers, "POST", "{}", function(data, err, status)
                if data and number(data.code) == 0 then
                    local reading = workbuddy_reading(data)
                    if not reading then return done(nil, "暂无读数") end
                    local d = object(data.data)
                    local code = header(d.SubscriptionPackageCode) or header(data.SubscriptionPackageCode)
                    if code and (d.IsPaidUser == true or data.IsPaidUser == true) then
                        local payload = '{"PageNumber":1,"PageSize":100,"PackageCodes":[' .. json.quote(code) .. '],"Status":[0,3]}'
                        current.cancel = json_call(workbuddy_origin .. "/billing/meter/get-user-resource-paid-packages",
                            headers, "POST", payload, function(list)
                                if list and number(list.code) == 0 then
                                    local until_at = workbuddy_package_expiry(list, code)
                                    if until_at then
                                        reading.expiry = os.date("%Y-%m-%d %H:%M", until_at)
                                        for _, w in ipairs(reading.windows) do
                                            if w.label == "积分" then w.expires = until_at end
                                        end
                                    end
                                end
                                done(reading)
                            end)
                        return
                    end
                    return done(reading)
                end
                -- 令牌过期时用官网返回的刷新令牌续期一次，失败才要求重新授权。
                if not retried and s.r ~= "" and (status == 401 or status == 403) then
                    current.cancel = json_call(workbuddy_origin .. "/v2/plugin/auth/token/refresh",
                        { ["X-Refresh-Token"] = s.r, ["Content-Type"] = "application/json" },
                        "POST", "{}", function(answer, failure)
                            if not answer then return done(nil, failure) end
                            local d = object(object(answer).data)
                            local token = header(d.accessToken)
                            if number(answer.code) ~= 0 or not token then
                                return done(nil, "请重新登录")
                            end
                            local next_session = { a = token, r = header(d.refreshToken) or s.r,
                                u = s.u, d = header(d.domain) or s.d }
                            local saved, why = workbuddy_store(next_session)
                            if not saved then return done(nil, why) end
                            fetch(next_session, true)
                        end)
                    return
                end
                done(nil, err or "查询失败")
            end)
    end
    fetch(session, false)
    return function() if current.cancel then current.cancel() end end
end

local function poll_job(job, done)
    local poll
    poll = island.every(200, function()
        local body, failure = job:poll()
        if not body and not failure then return end
        poll:cancel()
        done(body and object(json.decode(body)), failure)
    end)
    return function() poll:cancel(); job:cancel() end
end

local function cli(id, done)
    local job, err = quota.start(id)
    if not job then return done(nil, err == "missing" and "missing" or "启动失败") end
    return poll_job(job, function(data, failure)
        if data then return done(subscription(id, data)) end
        done(nil, failure == "timeout" and "查询超时" or "请检查 CLI 登录")
    end)
end

local function query(id, account, done, allow_cli)
    if id == "kiro" then return kiro_query(done) end
    if id == "dsh" then return dsh_query(done) end
    if id == "workbuddy" then return workbuddy_query(done) end
    if account then
        -- 手动账户不能引用其他来源的凭据槽。
        local slot = account.key
        if type(slot) ~= "string" or slot:match("^workbuddy%.") or slot:match("^magpie%.") then
            return done(nil, "请检查密钥")
        end
        return request(account.platform, secret(slot), done)
    elseif sources[id].env then
        local key = os.getenv(sources[id].env)
        if not key or key == "" then return done(nil, "missing") end
        return request(id, key, done)
    elseif id == "claude" then
        local token, plan = quota.claude_token()
        if not token then return done(nil, plan == "missing" and "missing" or "请重新登录") end
        return request(id, token, done, { plan = plan })
    elseif id == "trae" then
        local token, failure = quota.trae_token()
        if not token then
            if failure == "missing" then return done(nil, "missing") end
            if failure == "unsupported" then return done(nil, "企业账号暂不支持") end
            return done(nil, "无法读取本机登录")
        end
        return request(id, token, done)
    elseif id == "agy" then
        return cli(id, done)
    end
    -- 桌面端能读到 ChatGPT 登录时不依赖 CLI。凭据由系统托管或需要续期时交给 app-server。
    local token, account_id, plan, expiry = quota.codex_token()
    if not token then
        if allow_cli then return cli(id, done) end
        return done(nil, "需手动刷新")
    end
    local fallback, cancelled
    local cancel = request(id, token, function(data, err, status)
        if cancelled then return end
        local function finish(result)
            if result then return done(result) end
            -- 登录已识别，首次查询失败也显示 Logo 和原因，不伪造额度环。
            done({ main = {}, windows = {} }, err or "暂无读数")
        end
        if data or status == 429 or not allow_cli then return finish(data) end
        fallback = cli(id, finish)
    end, { account = account_id, plan = plan, expiry = expiry })
    return function()
        cancelled = true
        if fallback then fallback() elseif cancel then cancel() end
    end
end

-- 图标与采集来源分开。网关返回的 provider 和用户别名都不能直接拼成文件路径。
local brands = {}
local function brand(icon, name, tint, aliases)
    local b = { icon = icon, name = name, tint = tint }
    brands[icon] = b
    for _, id in ipairs(aliases or {}) do brands[id] = b end
end
brand("workbuddy", "WorkBuddy", "#26DFA3", { "work-buddy" })
brand("trae", "TRAE", "#44ED91", { "trae-cn", "trae-global" })
brand("qoder", "Qoder", "#44DE87", { "qoder-cn", "qoder-global" })
brand("minimax", "MiniMax", "#FF6086", { "minimax-code", "minimax-cn", "minimax-coding-plan" })
brand("mimo", "MiMo", "#FF984A", { "xiaomi", "xiaomimimo", "mimocode" })
brand("volcengine", "火山引擎", "#489CFF", { "ark", "volcengine-code" })
brand("stepfun", "阶跃星辰", "#42AEFF", { "stepfun-cn", "stepfun-global" })
brand("deepseek", "DeepSeek", "#588FFF", { "deepseek-cn" })
brand("modelscope", "魔搭社区", "#9384FF")
brand("kk", "KK API", "#DE76FD", { "kk-api" })
brand("apikey", "APIKEY.FUN", "#FF974C", { "apikey-fun" })
brand("aigcdesk", "AIGCDesk", aqua)
brand("glm", "智谱 GLM", "#7396FF", { "zhipu", "zhipu-code", "bigmodel", "glm-code" })
brand("zai", "Z.ai", aqua, { "zai-code" })
brand("kimi", "Kimi", "#489CFF", { "kimi-code", "moonshot", "kimi-cn" })
brand("bailian", "阿里云百炼", "#38DBE9", { "aliyun", "alibaba", "alibabacloud" })
brand("qwen", "通义千问", "#9282FE", { "qwen-code" })
brand("doubao", "豆包", "#609DFF", { "doubao-work" })
brand("codebuddy", "CodeBuddy", "#9482FF", { "codebuddy-cn", "codebuddy-global" })
brand("hunyuan", "混元", "#47C1FF")
brand("siliconcloud", "硅基流动", "#A382FF", { "siliconflow" })
brand("agy", "Antigravity", aqua, { "antigravity" })
brand("gemini", "Gemini", "#78AAFF", { "google", "gemini-cli" })
brand("codex", "Codex", pink, { "openai-codex" })
brand("claude", "Claude", lime, { "anthropic", "claude-code" })
brand("openai", "OpenAI", aqua)
brand("cursor", "Cursor", aqua)
brand("githubcopilot", "GitHub Copilot", aqua, { "github-copilot", "copilot" })
brand("kiro", "Kiro", "#B389FF")
brand("openrouter", "OpenRouter", lime)
local function provider_name(id)
    if id == "trae-cn" then return "TRAE CN" end
    if id == "qoder-cn" then return "Qoder CN" end
    return brands[id] and brands[id].name or id
end
-- 同品牌的按量钱包和编程套餐可能是两份额度，区服明确时也只互斥对应区服。
local equivalent = { agy = "agy", codex = "codex", claude = "claude", kiro = "kiro", workbuddy = "workbuddy",
    deepseek = "deepseek", mimo = "mimoplan", minimax = "minimax", stepfun = "stepfun", glm = "glm", doubao = "doubao" }
local direct = { "mimoplan", "glm", "minimax", "traecn", "traeintl", "doubao" }
local function muted(settings, provider)
    for _, name in ipairs(object(settings.muted)) do if name == provider then return true end end
end

local function masked_suffix(pin)
    local suffix = pin and #pin > 6 and pin:match("(%w%w%w)$")
    return suffix and " · ***" .. suffix or ""
end

-- pin 留在凭据库。卡片、作用域和分页键都只使用本机生成的随机 ID。
local function selected(settings)
    local links, blocked = {}, {}
    for _, a in ipairs(object(settings.linked)) do
        if type(a) == "table" and type(a.id) == "string" and type(a.provider) == "string" and a.enabled then
            -- 暂停缓存源或平台也不能静默恢复对应 CLI 和密钥请求。
            local icon = object(brands[a.provider]).icon
            local peer = equivalent[icon]
            if peer then blocked[peer] = "缓存优先" end
            if peer == "deepseek" then blocked.dsh = "缓存优先" end
            if icon == "trae" then
                if a.provider ~= "trae-global" then
                    blocked.trae = "缓存优先"
                    blocked.traecn = "缓存优先"
                end
                if a.provider ~= "trae-cn" then blocked.traeintl = "缓存优先" end
            end
            if settings.magpie and not muted(settings, a.provider) then table.insert(links, a) end
        end
    end
    return links, blocked
end

-- 平台只决定请求协议和图标。读数、动效和详情跟随表单实体，改名或删除相邻项不会串号。
local function account_id(a)
    return "api-" .. a.id
end

local logos = {}
local function configure()
    logos = {}
    for id, src in pairs(sources) do if src.cache or src.platform then sources[id] = nil end end
    plans, wallet_ids = { unpack(native) }, {}
    local by_platform = {}
    for _, a in ipairs(object(island.settings.wallets)) do
        local platform = object(a).platform
        local src = sources[platform]
        if src and (src.env or src.direct) and type(a.id) == "string" then
            by_platform[platform] = by_platform[platform] or {}
            table.insert(by_platform[platform], a)
        end
    end
    local function register(platform, list)
        local src, accounts = sources[platform], by_platform[platform] or {}
        -- 固定键供环境变量和预览使用。编号包含暂停项，开关账号不改变其余编号。
        table.insert(list, platform)
        for i, a in ipairs(accounts) do
            local id, alias = account_id(a), plan_name(a.alias) and a.alias
            local suffix = alias and " · " .. alias or #accounts > 1 and " #" .. i or ""
            sources[id] = { name = src.name .. suffix, platform = platform, logo = src.logo or platform,
                tint = src.tint, direct = src.direct, unique = #accounts == 1 }
            table.insert(list, id)
        end
    end
    for _, platform in ipairs(wallets) do register(platform, wallet_ids) end
    for _, platform in ipairs(direct) do register(platform, plans) end
    for _, a in ipairs(selected(island.settings)) do
        local id = "cache-" .. a.id
        local b = brands[a.provider]
        sources[id] = { name = plan_name(a.alias) or provider_name(a.provider),
            cache = true, slot = a.slot, tint = b and b.tint or aqua, logo = b and b.icon or "magpie" }
        if a.pinned then table.insert(plans, 1, id) else table.insert(plans, id) end
    end
end
configure()

local act, refresh, manual, publish, presentation, session
local function logo(id, size, key)
    local icon = sources[id].logo or id
    local cache = icon .. ":" .. size .. ":" .. (key or "")
    if not logos[cache] then
        local file = "quota.store/logos/" .. icon .. ".png"
        logos[cache] = ui.image(file, {
            key = key, fit = "contain", size = size, corner = 0, fallback = "quota.store/icon.png",
        })
    end
    return logos[cache]
end

local function text(value, style, tint, key)
    return ui.text(value, { style = style, color = tint or color.primary, key = key,
        transition = key and "numeric" or "fade" })
end

local function percent(w)
    if w.left > 0 and w.left < 0.01 then return "<1%" end
    return math.floor(w.left * 100 + 0.5) .. "%"
end

local function ring(w, tint, size, width, key, center)
    return ui.ring(w.left, { key = key, frame = { w = size, h = size },
        width = width, color = tint, cap = "round", center = center })
end

local cancel_scan
local function stop_scan()
    if cancel_scan then cancel_scan(); cancel_scan = nil end
end

-- Token 统计不拖慢首次识别，只在查看此订阅的详情时读取。
local function scan(id)
    stop_scan()
    if not island.settings.sync or not act.state.rows[id] then return end
    local job
    if id == "codex" or id == "claude" or id == "agy" then job = quota.tokens(id) end
    -- 进入详情后旧分页器已销毁，不能复用上次返回时的标识。
    act:set { focus = id, offset = 1, doubao_group = false, return_id = false, pager = false, scanning = job ~= nil, stats = false }
    if not job then return end
    cancel_scan = poll_job(job, function(stats)
        cancel_scan = nil
        if act.state.focus == id then act:set { stats = stats or false, scanning = false } end
    end)
end

local function countdown(w, now, key)
    local s = w.reset and w.reset - now
    -- 满额且没有启动重置窗口时，无需等待；已用过但缺少时间的窗口仍是未知。
    local label
    if not s and w.expires then label = os.date("%m/%d 到期", w.expires)
    elseif not s then label = w.unknown or (w.left == 1 and not w.external and "无需重置" or "重置时间未知")
    elseif s <= 0 then label = "等待重置"
    elseif s >= 86400 then
        label = string.format("%d天 %02d:%02d 后重置", s / 86400, s / 3600 % 24, s / 60 % 60)
    else
        label = string.format("%d:%02d:%02d 后重置", s / 3600, s / 60 % 60, s % 60)
    end
    return ui.text(label, { key = key, style = "caption", color = color.secondary, transition = "none" })
end

local function window_tint(row, w)
    if row.error then return color.tertiary end
    local s = island.settings
    -- 按实际剩余比例判断，两个阈值相等时告警优先。
    if w.left <= s.quota_critical / 100 then return s.quota_critical_color end
    if w.left <= s.quota_warning / 100 then return s.quota_warning_color end
    return w.label == "周限额" and s.quota_weekly_color or s.quota_color
end

local function right(width, v)
    return ui.hstack { frame = { w = width }, ui.spacer(0), v }
end

local function card(row, wide, now)
    local id, data = row.id, row.data
    local src = sources[id]
    local width, side = wide and 416 or 202, wide and 102 or 70
    local glass = ui.canvas(width, 136, function(g)
        g:rect(0, 0, width, 136, { corner = 23, color = g:linear_gradient(0, 0, width, 136,
            {{0, "#FFFFFF58"}, {0.6, "#FFFFFF13"}, {1, "#FFFFFF2B"}}) })
        g:rect(1, 1, width - 2, 134, { corner = 22, color = "#10141F" })
        g:rect(1, 1, width - 2, 134, { corner = 22, color = g:radial_gradient(5, 0, width,
            {{0, src.tint .. "36"}, {1, src.tint .. "03"}}) })
    end)
    -- 余额型卡片（DeepSeek Harness）：没有周期环，只展示余额、今日消耗和累计消耗。
    if id == "dsh" and data.balance then
        local heading = ui.hstack { spacing = 7, text(src.name, wide and "title" or "subtitle"),
            (row.error or data.plan) and ui.text(row.error or data.plan, {
                style = "subtitle", color = row.error and color.warning or color.secondary, frame = { w = "fill" } })
                or ui.spacer(0),
            ui.symbol("ChevronRight", { size = 13, color = color.secondary }) }
        local function stat(label, value, style, tint)
            return ui.vstack { align = "start", spacing = 0,
                ui.text(label, { style = "caption", color = color.secondary }),
                text(value or "—", style, (not value or row.error) and color.tertiary or tint) }
        end
        local body
        if wide then
            body = ui.vstack { align = "start", spacing = 10, padding = { x = 18 }, frame = { w = "fill" },
                heading,
                ui.hstack { spacing = 34, frame = { w = "fill" },
                    stat("余额", data.balance, "title", src.tint),
                    stat("今日消耗", data.today, "title"),
                    stat("累计消耗", data.total, "title") } }
        else
            body = ui.vstack { align = "start", spacing = 6, padding = { x = 14 }, frame = { w = "fill" },
                heading,
                stat("余额", data.balance, "title", src.tint),
                ui.hstack { spacing = 18, frame = { w = "fill" },
                    stat("今日消耗", data.today, "label"),
                    stat("累计消耗", data.total, "label") } }
        end
        return ui.button(ui.zstack { glass, body }, function() scan(id) end,
            { key = "show:" .. id, frame = { w = width, h = 136 }, accessible_name = "查看 " .. src.name .. " 详情" })
    end
    local plan = data.plan
    local subtitle = row.error or data.note or (data.expiry and "到期 " .. data.expiry)
    if not subtitle and (src.cache or src.direct) then
        local main = data.main[1]
        subtitle = data.balance or (main and main.points and string.format("剩余 %g 积分", main.points))
            or (src.cache and "Magpie 缓存" or "套餐余量")
    end
    -- 并排卡没有到期日时，第二行放套餐或模型名，让两张卡的标题和圆环保持对齐。
    if not wide and not subtitle and data.main[1] then subtitle, plan = plan or data.main[1].model, nil end
    local title = ui.hstack { spacing = 7, text(src.name, "title"), ui.spacer(0),
        plan and ui.text(plan, { style = "subtitle", color = color.secondary, shrink = false }) or nil,
        ui.symbol("ChevronRight", { size = 13, color = color.secondary, shrink = false }) }
    local meta = ui.vstack { align = "start", spacing = 1, title,
        subtitle and text(subtitle, "caption", row.error and color.warning or color.secondary) }
    local rings, periods = {}, { align = "start", spacing = wide and 8 or 4, frame = { w = "fill" } }
    for i, w in ipairs(data.main) do
        local key, tint = id .. ":" .. i, window_tint(row, w)
        rings[i] = ring(w, tint, side - (i - 1) * (wide and 24 or 18), wide and 10 or 7, key)
        -- 周期放在模型名前，长名称只占余宽，不能挤掉百分比和倒计时。
        local label = wide and w.model and w.label .. " · " .. w.model or w.label
        local line = { spacing = 6, ui.text(label, { style = "label", frame = { w = "fill" } }),
            text(percent(w), "metric", tint, "left:" .. key) }
        local reset = countdown(w, now, "reset:" .. key)
        if wide then
            line[3] = right(96, reset)
            periods[i] = ui.hstack(line)
        else
            periods[i] = ui.vstack { align = "start", spacing = 0, ui.hstack(line), reset }
        end
    end
    rings[#rings + 1] = logo(id, wide and 38 or 26, "dial:" .. id)
    local dial = ui.zstack { frame = { w = side, h = side }, ui.zstack(rings) }
    local content = (wide or not data.low) and ui.hstack {
        padding = { x = 18 }, spacing = wide and 18 or 12, data.low and dial or logo(id, 40),
        ui.vstack { align = "start", spacing = 14, frame = { w = "fill" }, meta, data.low and ui.vstack(periods) },
    } or ui.vstack { align = "start", spacing = subtitle and 8 or 23, padding = { x = 14 }, meta,
        ui.hstack { spacing = 11, dial, ui.vstack(periods) } }
    return ui.button(ui.zstack { glass, content }, function() scan(id) end,
        { key = "show:" .. id, frame = { w = width, h = 136 }, accessible_name = "查看 " .. src.name .. " 详情" })
end

local units = { "", "K", "M", "B", "T", "P" }
local function token_count(n)
    -- 十进制保留至多两位小数，舍入后达到 1000 就升档。
    local i = 1
    while n >= 999.995 and i < #units do
        n, i = n / 1000, i + 1
    end
    return string.format("%.2f", n):gsub("%.?0+$", "") .. units[i]
end

local function tokens(s)
    local stats = object(s.stats)
    local total = number(stats.total)
    local value, note = s.scanning and "统计中…" or "暂无统计"
    if total then
        value = token_count(total)
        if number(stats.sessions) then
            note = stats.sessions .. " 个会话"
        elseif number(stats.input) and number(stats.output) then
            note = "输入 " .. token_count(stats.input) .. "  ·  输出 " .. token_count(stats.output)
        end
    end
    local label = date(stats.date) and "本机 Token 截至 " .. stats.date or "本机累计 Token"
    return ui.hstack { spacing = 9, text(label, "subtitle", color.secondary), text(value, "title", aqua),
        ui.spacer(0), note and text(note, "caption", color.secondary) }
end

local function points_text(value)
    local n = number(value) or 0
    local s = string.format("%d", math.floor(n + 0.5))
    local r = s:reverse():gsub("(%d%d%d)", "%1,")
    r = r:reverse()
    if r:sub(1, 1) == "," then r = r:sub(2) end
    return r
end

-- 豆包额度按官方「可用额度 → 套餐 / 创作 / 赠送 → 具体条目」三级展开。
local function doubao_usage_detail(row, data, src, s)
    local group
    for _, g in ipairs(data.groups or {}) do
        if s.doubao_group == g.title then group = g break end
    end
    local back = ui.button(ui.symbol("ChevronLeft"), function()
        if group then
            act:set { doubao_group = false, offset = 1 }
        else
            stop_scan()
            act:set { focus = false, return_id = row.id, offset = 1, doubao_group = false, stats = false, scanning = false }
        end
    end, { key = "back:" .. row.id, accessible_name = group and "返回分类" or "返回订阅", frame = { w = 38, h = 38 } })
    local title, info
    if group then
        title = src.name .. " · " .. group.title
        info = string.format("剩余 %s / %s 积分 · 共 %d 项",
            points_text(group.remaining), points_text(group.total), #group.items)
    else
        local total_remaining = data.low and data.low.points or 0
        title = data.plan and src.name .. " · " .. data.plan or src.name
        info = string.format("可用 %s / %s 积分 · 共 %d 类",
            points_text(total_remaining), points_text(data.total or 0), #(data.groups or {}))
    end
    local center = ui.hstack { spacing = 10, logo(row.id, 32), p.titles(title, info) }
    local lines = { spacing = 8, align = "start" }
    if not group then
        for _, g in ipairs(data.groups or {}) do
            local tint = window_tint(row, g.window or { left = g.left or 0 })
            lines[#lines + 1] = ui.button(ui.hstack {
                spacing = 8, padding = { x = 14 }, frame = { w = "fill" },
                ui.text(g.title, { style = "title", frame = { w = "fill" } }),
                text("剩余 " .. points_text(g.remaining), "subtitle", tint),
                text("共 " .. #g.items .. " 项", "caption", color.secondary),
                ui.symbol("ChevronRight", { size = 13, color = color.secondary, shrink = false }),
            }, function() act:set { doubao_group = g.title, offset = 1 } end,
                { key = "dgroup:" .. row.id .. ":" .. tostring(g.category or g.title), frame = { w = "fill" },
                    accessible_name = "查看" .. g.title .. "明细" })
        end
    else
        local tint = window_tint(row, group.window or { left = group.left or 0 })
        lines[#lines + 1] = ui.hstack { spacing = 10, padding = { x = 14 },
            text("已用 " .. points_text(group.used), "caption", color.secondary),
            text("总量 " .. points_text(group.total), "caption", color.secondary),
            text("剩余 " .. points_text(group.remaining), "subtitle", tint),
        }
        local start = math.max(1, math.min(tonumber(s.offset) or 1, #group.items))
        if start > #group.items then start = 1 end
        for i = start, math.min(start + 2, #group.items) do
            local item = group.items[i]
            local item_tint = window_tint(row, item)
            local when = item.reset and (os.date("%m/%d %H:%M", item.reset) .. " 刷新")
                or item.expires and (os.date("%m/%d %H:%M", item.expires) .. " 到期")
                or item.unknown or ""
            lines[#lines + 1] = ui.vstack { align = "start", spacing = 1, frame = { w = "fill" }, padding = { x = 14 },
                ui.hstack { spacing = 6, frame = { w = "fill" },
                    ui.text(item.label, { style = "label", frame = { w = "fill" } }),
                    text("剩余 " .. points_text(item.points), "subtitle", item_tint),
                    when ~= "" and text(when, "caption", color.secondary) or nil,
                },
                text(string.format("已用 %s · 总量 %s · 剩余 %s",
                    points_text(item.used), points_text(item.total), points_text(item.points)), "caption", color.secondary),
            }
        end
        if #group.items > 3 then
            local page = math.floor((start - 1) / 3) + 1
            local pages = math.ceil(#group.items / 3)
            lines[#lines + 1] = ui.button(text(string.format("更多明细 %d/%d ›", page, pages), "caption"), function()
                act:set { offset = start + 3 <= #group.items and start + 3 or 1 }
            end, { key = "dgroup-more:" .. row.id, accessible_name = "查看更多明细" })
        end
    end
    return back, center, ui.vstack(lines)
end

local function detail(row, s)
    local data, src = row.data, sources[row.id]
    if data.groups and #data.groups > 0 then
        return doubao_usage_detail(row, data, src, s)
    end
    local back = ui.button(ui.symbol("ChevronLeft"), function()
        stop_scan()
        -- 右卡可能换搭档甚至跨组，返回时跟随账号而不是打开详情时的页键。
        act:set { focus = false, return_id = row.id, stats = false, scanning = false }
    end, { key = "back:" .. row.id, accessible_name = "返回订阅", frame = { w = 38, h = 38 } })
    local info = data.note or (data.expiry and "到期 " .. data.expiry)
    if data.note and data.expiry then info = data.note .. " · 到期 " .. data.expiry end
    local center = ui.hstack { spacing = 10,
        logo(row.id, 32), p.titles(data.plan and src.name .. " · " .. data.plan or src.name, info),
    }
    if row.id == "dsh" then
        local lines = { spacing = 8, align = "start" }
        if row.error then lines[#lines + 1] = text(row.error, "subtitle", color.warning) end
        if data.detail then lines[#lines + 1] = text(data.detail, "caption", color.secondary) end
        lines[#lines + 1] = text("今日消耗 " .. (data.today or "—"), "subtitle")
        return back, center, ui.vstack(lines)
    end
    if src.cache or src.direct or row.id == "workbuddy" or row.id == "trae" or row.id == "kiro" then
        local read = data.read and os.date("%m/%d %H:%M", data.read) or "时间未知"
        local caption = src.cache and "Magpie 缓存 · " .. read or row.id == "trae" and "TRAE CN 客户端"
            or row.id == "kiro" and ("Kiro " .. (data.source or "本机登录"))
            or row.id == "workbuddy" and "WorkBuddy 官网" or "套餐直连"
        if data.balance then caption = caption .. " · " .. data.balance end
        if row.error then caption = caption .. " · " .. row.error end
        local lines = { spacing = 6, align = "start", text(caption, "caption", row.error and color.warning or color.secondary) }
        local start = s.offset or 1
        for i = start, math.min(start + 2, #data.windows) do
            local w = data.windows[i]
            local name = w.model and w.model .. " · " .. w.label or w.label
            local value = w.points and string.format("%g 积分 · %s", w.points, percent(w)) or percent(w)
            local reset = w.reset and os.date("%m/%d %H:%M", w.reset) .. " 重置"
                or w.expires and os.date("%m/%d %H:%M", w.expires) .. " 到期" or w.unknown or "重置时间未知"
            lines[#lines + 1] = ui.hstack { spacing = 8,
                ui.text(name, { style = "label", frame = { w = "fill" } }),
                text(value, "subtitle", window_tint(row, w)), text(reset, "caption", color.secondary) }
        end
        if #data.windows > 3 then
            local more = data.groups and "查看更多明细" or "查看更多周期"
            lines[#lines + 1] = ui.button(text(more, "caption"), function()
                act:set { offset = start + 3 <= #data.windows and start + 3 or 1 }
            end, { key = "more:" .. row.id, accessible_name = more })
        elseif src.cache and data.main[1] and data.main[1].points and (data.main[1].expiring or data.main[1].kept) then
            local w = data.main[1]
            local expiry = w.expires and os.date("%m/%d %H:%M", w.expires) or "未知"
            lines[#lines + 1] = text("最近到期 " .. (w.expiring or "未知") .. " · " .. expiry ..
                "    跨周期保留 " .. (w.kept or "未知"), "caption", color.secondary)
        end
        return back, center, ui.vstack(lines)
    end
    local count = #data.windows
    local lines = { spacing = count <= 3 and 10 or row.error and 2 or 5, align = "start", tokens(s) }
    if row.error then
        lines[2] = text(row.error, "subtitle", color.warning)
    elseif count > 0 and count <= 3 then
        lines[2] = ui.hstack { spacing = 8, text("周期", "caption", color.secondary), ui.spacer(0),
            text("剩余额度", "caption", color.secondary),
            right(100, text("重置倒计时", "caption", color.secondary)),
            right(66, text("重置时间", "caption", color.secondary)) }
    end
    for i, w in ipairs(data.windows) do
        local tint = window_tint(row, w)
        local label = w.model and w.model .. " · " .. w.label or w.label
        lines[#lines + 1] = ui.hstack { spacing = 8,
            ui.text(label, { style = "label", frame = { w = "fill" } }),
            ui.progress(w.left, { color = tint, frame = { w = 54, h = 6 } }),
            right(36, text(percent(w), "metric", tint)),
            right(100, countdown(w, s.now, "detail:" .. i)),
            right(66, text(w.reset and os.date("%m/%d %H:%M", w.reset) or "—", "caption", color.secondary)),
        }
    end
    return back, center, ui.vstack(lines)
end

-- 余额没有固定上限。多平台在同一张钱包卡内按行对照，不按平台拆页。
local function wallet(rows)
    local single = #rows == 1
    local tint = single and sources[rows[1].id].tint or "#384A83"
    local card = ui.canvas(416, 148, function(g)
        g:rect(0, 0, 416, 148, { corner = 24, color = g:linear_gradient(0, 0, 120, 144,
            {{0, "#FFFFFF66"}, {1, "#FFFFFF13"}}) })
        g:rect(1, 1, 414, 146, { corner = 23, color = g:radial_gradient(380, 130, 390,
            {{0, tint .. "D6"}, {0.55, tint .. "68"}, {1, "#10141F"}}) })
        for i = 0, 3 do
            g:arc(410, 184, 105 + i * 20, 199, 72, { width = 1, color = "#FFFFFF20" })
        end
    end)
    local lines = { align = "start", spacing = single and 6 or 12, frame = { w = "fill" }, padding = { x = 20 } }
    for i, row in ipairs(rows) do
        local id, data = row.id, row.data
        local caption = row.error or (single and "可用余额")
        local title = sources[id].name .. (caption and " · " .. caption or "")
        local line = { spacing = 8, logo(id, single and 24 or 21, "wallet:" .. id),
            ui.text(title, { style = "title", color = row.error and color.warning or color.primary,
                frame = { w = "fill" } }) }
        local totals = { spacing = 12 }
        for j, item in ipairs(data or {}) do
            totals[j] = text(item.value, single and "kpi" or "title", row.error and color.secondary, id .. ":total:" .. j)
        end
        if not data then totals[1] = text("—", "title", color.tertiary, id .. ":total:1") end
        if single then
            lines[2] = ui.hstack(totals)
            if data and #data == 1 and data[1].detail ~= "" then lines[3] = text(data[1].detail, "subtitle", color.secondary) end
        else
            totals.frame = { w = "fit" }
            line[3] = ui.hstack(totals)
        end
        lines[i] = ui.hstack(line)
    end
    return ui.zstack { key = "wallets", card, ui.vstack(lines) }
end

local background = ui.canvas(480, 260, function(g)
    g:rect(0, 0, 480, 260, { color = g:linear_gradient(0, 0, 152, 220,
        {{0, "#252534"}, {0.45, "#10111A"}, {1, "#04050A"}}) })
    g:rect(0, 0, 480, 260, { color = g:radial_gradient(440, -52, 255,
        {{0, "#8ACDFF4A"}, {1, "#8ACDFF00"}}) })
end)

local function page_changed(key, group, pager)
    act:set { page = key, group = group, return_id = false, pager = pager }
    -- 只持久化固定平台键，不写入多账号或缓存的实体标识。
    local src = sources[key]
    if key == "overview" or key == "wallets" or src and not src.cache and (not src.platform or src.unique) then
        quota.page(src and src.platform or key)
    end
end

local function subscriptions(rows)
    local summary = { positions = {}, cash = {} }
    for _, id in ipairs(plans) do
        -- 只安装了 CLI 不能证明已登录。
        local row = rows[id]
        if row and row.data then
            summary[#summary + 1] = row
            summary.positions[id] = #summary
            if sources[id].unique then summary.positions[sources[id].platform] = #summary end
        elseif row then
            summary.problem = summary.problem or (sources[id].name .. " · " .. row.error)
        end
    end
    for _, id in ipairs(wallet_ids) do
        if rows[id] then table.insert(summary.cash, rows[id]) end
    end
    -- 胶囊两侧分别容纳六张订阅和四个余额，任一侧超出都能切组。
    summary.groups = math.max(1, math.ceil(#summary / 6), math.ceil(#summary.cash / 4))
    return summary
end

local function page_key(summary, i)
    return i <= 2 and "overview" or summary[i - (i - 1) % 2].id
end

local function view(s)
    local summary, cash = s.summary, {}
    local open, icons, upright, pages = {}, { spacing = 6, frame = { w = "fit" } }, {}, {}
    local header = { spacing = 8 }
    local focus = s.rows[s.focus]
    local groups = summary.groups
    -- 固定页重启后也可能在其他组，或原来的左卡已移到右侧。
    local position = summary.positions[s.return_id or s.page]
    local group = position and math.ceil(position / 6) or s.group or 1
    -- 只有一页钱包时沿用各订阅组共享钱包的行为。
    local start = #summary.cash <= 4 and 1 or (group - 1) * 4 + 1
    for i = start, math.min(start + 3, #summary.cash) do cash[#cash + 1] = summary.cash[i] end
    local initial = position and page_key(summary, position) or s.page
    local first = (group - 1) * 6 + 1
    local single = #summary <= first + 1 and #cash == 0
    local function add(key, page)
        pages[#pages + 1] = page
        if key == initial then pages.initial_page = #pages end
    end
    for j = first, math.min(first + 5, #summary) do
        local i, row = j - first + 1, summary[j]
        local id, page = row.id, page_key(summary, j)
        -- 单页直接迁入对应周期的环。最低读数可能只在模型详情里，不能借用另一个周期的环。
        local low, main = row.data.low, row.data.main
        local dial = single and low and (low == main[1] and 1 or low == main[2] and 2)
        local key = dial and id .. ":" .. dial or "compact:" .. id
        local image = dial and "dial:" .. id or key .. ":logo"
        open[key], open[image] = page, page
        if low then
            icons[i] = ring(low, window_tint(row, low), 22, 2, key, logo(id, 13, image))
            upright[i] = icons[i]
        elseif row.data.balance then
            -- 余额类没有百分比环：横排胶囊显示图标和金额；侧边竖排只有 22 DIP 宽，必须只放居中的图标，不能把图标和金额一起塞进 HStack。
            local mark = logo(id, 18, image)
            icons[i] = ui.hstack { spacing = 4, frame = { w = "fit" },
                mark, text(row.data.balance, "label", row.error and color.tertiary, key) }
            upright[i] = mark
        else
            icons[i] = logo(id, 20, image)
            upright[i] = icons[i]
        end
        if not dial then header[#header + 1] = icons[i] end
        if not focus and i % 2 == 1 then
            local second = summary[j + 1]
            add(page, ui.hstack { key = page, spacing = 12, card(row, not second, s.now),
                second and card(second, false, s.now) })
        end
    end
    -- 同平台的各个账号按钱包顺序在胶囊上独立显示。
    local trailing, balances, coins = nil, nil, {}
    if #cash > 0 then
        local dense = #cash >= 3
        local groups = { spacing = dense and 6 or 10, frame = { w = "fit" } }
        for _, row in ipairs(cash) do
            local id, item = row.id, row.data and row.data[1]
            local image = (#icons == 0 and "wallet:" or "coin:") .. id
            local amount = #icons == 0 and id .. ":total:1" or "amount:" .. id
            local icon = logo(id, dense and 16 or 18, image)
            coins[#coins + 1] = icon
            open[image], open[amount] = "wallets", "wallets"
            local value = text(item and item.value or "—", dense and "caption" or "label", row.error and color.tertiary, amount)
            groups[#groups + 1] = ui.hstack { spacing = 4, frame = { w = "fit" }, icon, value }
        end
        -- 胶囊每侧只有 132 DIP，超过两个钱包分行；展开顶栏复用同一组图标和读数。
        balances = ui.hstack(groups)
        trailing = dense and ui.vstack { spacing = 0, align = "start", frame = { w = "fit" },
            ui.hstack { spacing = 6, groups[1], groups[2] }, ui.hstack { spacing = 6, groups[3], groups[4] },
        } or balances
        if not focus then add("wallets", wallet(cash)) end
    end
    local leading, center, bottom
    local height = 44
    -- 分页内容不参与迁移；在固定中栏复用胶囊图元，钱包较多时另起一行。
    if not focus and #header > 0 then
        local badges = ui.hstack(header)
        if not balances then center = badges
        elseif #cash == 1 and #header <= 4 then center = ui.hstack { spacing = 16, badges, balances }
        else
            height = 56
            center = ui.vstack { spacing = 6, align = "start", badges, balances }
        end
        center = ui.hstack { spacing = 0, ui.spacer(0), center, ui.spacer(0) }
    end
    if focus then
        leading, center, bottom = detail(focus, s)
        -- 详情只显示当前账号，保留概览的迁移身份，避免切入详情时胶囊重新弹出。
        center = ui.zstack { align = "start", center, ui.hstack { opacity = 0, ui.hstack(icons), trailing } }
    elseif #pages > 1 then
        -- 同一分页器展开后不再采纳首显页。换组或迟到的刷新改变返回页键时才重建，
        -- 手动翻页沿用原分页器，让宿主完成手势和动画。
        local pager = s.return_id and initial or s.pager or ""
        pages.key, pages.open_from = "quota:" .. group .. ":" .. pager, open
        pages.on_change = function(_, key) page_changed(key, group, pager) end
        bottom = ui.pager(pages)
    elseif #pages == 1 then
        bottom = pages[1]
    else
        icons[1] = s.loading and ui.spinner { key = "loading" } or ui.symbol("Settings", { key = "settings:icon" })
        if s.loading then center = icons[1] end
        bottom = ui.vstack { key = "empty", spacing = 10,
            text(not island.settings.sync and "额度同步已暂停" or s.loading and "正在识别订阅…"
                or summary.problem or not island.settings.automatic and "点击刷新读取额度" or "尚未检测到订阅", "title"),
            text("登录本机客户端，或在设置中添加平台 API Key", "subtitle", color.secondary) }
    end
    local vertical = { spacing = 5 }
    for i = 1, #icons do vertical[#vertical + 1] = upright[i] or icons[i] end
    for _, icon in ipairs(coins) do vertical[#vertical + 1] = icon end
    local stamp = s.loading and "刷新中…" or s.stamp and (s.stamp .. " 更新")
    if not leading and stamp then leading = text(stamp, "subtitle", color.secondary) end
    if groups > 1 and not focus then
        leading = ui.button(text(group .. "/" .. groups .. " ›", "subtitle"), function()
            local next_group = group % groups + 1
            local index = (next_group - 1) * 6 + 1
            page_changed(summary[index] and page_key(summary, index) or "wallets", next_group, "")
        end, { key = "group", accessible_name = "下一组账号" })
    end
    return {
        compact = { leading = #icons > 0 and ui.hstack(icons) or trailing,
            trailing = #icons > 0 and trailing or nil, vertical = ui.vstack(vertical) },
        minimal = vertical[1],
        expanded = {
            size = "xl", header_height = height, background = background,
            -- 宿主默认居中左栏，右侧弹性留白让返回按钮和更新时间与正文左对齐。
            leading = leading and ui.hstack { spacing = 0, leading, ui.spacer(0) }, center = center,
            trailing = ui.hstack { spacing = 9,
                ui.button(ui.symbol("Refresh"), manual, { key = "refresh", loading = s.loading,
                    accessible_name = "刷新额度与余额", frame = { w = 38, h = 38 } }),
                ui.button(ui.symbol("Settings", { key = "settings:icon" }), island.open_settings, { key = "settings",
                    accessible_name = "打开 AI 额度设置", frame = { w = 38, h = 38 } }),
            },
            bottom = bottom,
        },
    }
end

local rows, batch, timer, stamp, tick = {}

publish = function()
    local expanded = presentation == "expanded"
    local focused = rows[act.state.focus]
    local focus = expanded and focused and focused.data and act.state.focus or false
    if not focus then stop_scan() end
    -- 只有展开且有重置时刻时才走秒钟；每次按绝对时间计算，休眠回来不会累积漂移。
    if tick then tick:cancel(); tick = nil end
    local next_reset
    if expanded then
        -- 仅手动模式越过重置点后不再给同一时刻重挂秒钟。
        local since = island.settings.automatic and stamp or os.time()
        for _, row in pairs(rows) do
            for _, w in ipairs(row.data and row.data.windows or {}) do
                if w.reset and w.reset > since and (not next_reset or w.reset < next_reset) then
                    next_reset = w.reset
                end
            end
        end
    end
    if next_reset then
        tick = island.every(1000, function()
            local now = os.time()
            if now >= next_reset and not batch then
                if island.settings.automatic then return refresh(true) end
                return publish()
            end
            act:set { now = now }
        end)
    end
    local summary = subscriptions(rows)
    local page = act.state.page
    -- 重启后按手动记忆恢复所在组。记忆卡下线时留在该组，整组消失才退到上一组。
    local position = summary.positions[page]
    local group = position and math.ceil(position / 6) or math.min(act.state.group or 1, summary.groups)
    if not position and act.state.summary.positions[page] then page = false end
    -- 返回和刷新完成可能只投递最后一份快照，临时定位保留到用户离开或目标失效。
    local target = act.state.return_id
    act:set { rows = rows, summary = summary, group = group, page = page,
        loading = batch ~= nil, stamp = stamp and os.date("%H:%M", stamp) or false,
        focus = focus, now = os.time(), return_id = expanded and summary.positions[target] and target or false }
    if session and session:is_open() then session:set {} end
end

local function stop()
    stop_scan()
    if tick then tick:cancel(); tick = nil end
    if timer then timer:cancel(); timer = nil end
    local old = batch
    batch = nil
    for _, cancel in ipairs(old or {}) do cancel() end
end

local discover, collect_candidates, clear_discovery
local discovery, candidates, notice

local function schedule()
    local s = island.settings
    if batch or timer or not s.sync or not s.automatic or not (presentation or session) then return end
    local wait = (stamp and stamp + 300 or 0) - os.time()
    if wait <= 0 or wait > 300 then return refresh(true) end
    timer = island.after(wait * 1000, function() timer = nil; refresh(true) end)
end

local function targets(settings)
    local links, blocked = selected(settings)
    local active, accounts = {}, {}
    for _, a in ipairs(object(settings.wallets)) do
        local id = type(object(a).id) == "string" and account_id(a)
        if sources[id] and sources[id].platform == a.platform then
            accounts[a.platform] = true
            if a.enabled ~= false and not blocked[a.platform] then active[id] = a end
        end
    end
    -- 已有国区直连令牌时不再读取桌面端登录。
    if accounts.traecn then blocked.trae = blocked.trae or "分区直连优先" end
    for _, id in ipairs(native) do
        if settings[id] and not blocked[id] then active[id] = true end
    end
    for _, id in ipairs(wallets) do
        if not blocked[id] and not accounts[id] and settings.environment and settings["env_" .. id] then
            active[id] = true
        end
    end
    return active, links, blocked
end

refresh = function(auto)
    local settings = island.settings
    if batch or not settings.sync or auto and (not settings.automatic or not (presentation or session)) then return end
    stop()
    local current, next_rows = {}, {}
    local active, links = targets(settings)
    local allow_cli = not auto or settings.background_cli
    batch = current
    publish()
    if act.state.focus then scan(act.state.focus) end
    -- 同步返回「未安装」不能提前结束整批。
    local pending = 1
    local function complete()
        pending = pending - 1
        if pending > 0 then return end
        batch, rows, stamp = nil, next_rows, os.time()
        publish()
        schedule()
    end
    local function save(id, data, err, environment)
        if err == "missing" then return end
        if not data then err = err or "暂无读数" end
        if err and rows[id] and err ~= "重置后未读取" and (not data or not data.low and not data.balance) then
            data = rows[id].data or data
        end
        if not data and (sources[id].cache or sources[id].direct or id == "kiro") then data = allowance() end
        next_rows[id] = { id = id, data = data, error = err, environment = environment,
            port = settings.port, slot = sources[id].slot or (type(active[id]) == "table" and active[id].key or nil) }
    end
    for id, target in pairs(active) do
        local account = type(target) == "table" and target or nil
        if id == "agy" and not allow_cli then
            if rows[id] then save(id, rows[id].data, "上次手动读数") end
        else
            pending = pending + 1
            local cancel = query(id, account, function(data, err)
                if batch ~= current then return end
                save(id, data, err, sources[id].env and not account)
                complete()
            end, allow_cli)
            if cancel then current[#current + 1] = cancel end
        end
    end
    if #links > 0 then
        -- 在途的发现请求由本批结果替代，避免同一批重复读取缓存。
        clear_discovery()
        current.cache = true
        pending = pending + 1
        local cancel = read_cache(function(items, failure)
            if batch ~= current then return end
            current.cache = nil
            if session then collect_candidates(items, failure) end
            for _, a in ipairs(links) do
                local pin = cache_pin(a.slot)
                local data, err = account_reading(items, a.provider, pin)
                save("cache-" .. a.id, data, failure or err)
                next_rows["cache-" .. a.id].suffix = masked_suffix(pin)
            end
            complete()
        end)
        if cancel then current[#current + 1] = cancel end
    end
    complete()
end

manual = function()
    refresh(false)
    if session and not next(object(island.settings.linked)) then discover() end
end

local function first_discovery()
    local s = island.settings
    if session and s.automatic and not next(object(s.linked)) then discover() end
end

local signin_stop
local function apply_settings()
    clear_discovery()
    stop()
    configure()
    local settings = island.settings
    local active = targets(settings)
    if not settings.sync or not active.workbuddy then signin_stop() end
    -- 切为手动时保留可见读数，换密钥、换端口或关停后立即清除。
    for id, row in pairs(rows) do
        local src, account = sources[id], active[id]
        if not settings.sync or not src or (not src.cache and not account)
            or (src.cache and row.port ~= settings.port)
            or row.slot ~= (src.slot or (type(account) == "table" and account.key or nil)) then
            rows[id] = nil
        end
    end
    stamp = nil
    publish()
    schedule()
    first_discovery()
end

local function status(id)
    local row = rows[id]
    if not row then return batch and "正在识别…" or stamp and "未检测到" or "等待识别" end
    if row.error then return row.error end
    if row.data.note then return row.data.note end
    if row.data.low then return "剩余 " .. percent(row.data.low) end
    return row.data.balance or row.data[1] and row.data[1].value or "暂无读数"
end

local choices = {}
for i, id in ipairs(wallets) do choices[i] = { value = id, label = sources[id].name } end
for _, id in ipairs(direct) do choices[#choices + 1] = { value = id, label = sources[id].name } end
local accounts = f.entities {
    key = "wallets", title = "账户余额与套餐直连", add_label = "添加账号", toggleable = true,
    editor = f.form {
        title = "平台余额与套餐",
        fields = {
            -- 已保存的密钥绑定原平台，防止改选平台后把旧密钥发到别处。
            f.select("platform", "平台", { options = choices, default = "deepseek",
                disabled_when = function(v) return v.key ~= nil end }),
            f.secret("key", "API Key、TRAE 令牌或豆包 Cookie", { required = true,
                placeholder = "豆包可粘贴整段 Cookie（含 sessionid=…），其他平台填密钥或令牌" }),
            f.text("alias", "账号备注（选填）", { placeholder = "例如：工作、个人；同平台留空自动编号" }),
        },
        validate = function(v)
            for _, a in ipairs(island.settings.wallets) do
                if a.id == v.id and a.platform ~= v.platform then return "请单独添加新平台" end
            end
            if v.alias ~= "" and not plan_name(v.alias) then return "请填写有效备注（最多 48 字节）" end
        end,
    },
    item = function(v)
        local id = account_id(v)
        local src = sources[id] or sources[v.platform]
        local _, blocked = selected(island.settings)
        return { title = src and src.name or "未知平台", subtitle = v.enabled == false and "已停用"
            or blocked[v.platform] or status(id) }
    end,
}

-- WorkBuddy 官网授权：在本机订阅的 WorkBuddy 行下方内联登录和退出登录。
local signin, signed

local function signin_update()
    if session and session:is_open() then session:set {} end
end

signin_stop = function()
    local s = signin
    signin = nil
    if s then
        if s.timer then s.timer:cancel() end
        if s.cancel then s.cancel() end
    end
end

local function signin_fail(s, message)
    if signin ~= s then return end
    signin_stop()
    signin = { error = message }
    signin_update()
end

local function signin_call(s, url, headers, method, body, done)
    if signin ~= s or not session or not session:is_open() then return end
    s.cancel = json_call(url, headers, method, body, function(data, _, status)
        -- 关闭事件可能还在排队，过期回执不能再打开浏览器或保存凭据。
        if signin ~= s or not session or not session:is_open() then return end
        s.cancel = nil
        if s.deadline and os.time() >= s.deadline then return signin_fail(s, "登录超时，请重新登录") end
        done(s, data, status)
    end)
end

local function signin_poll(s)
    if signin ~= s then return end
    if os.time() >= s.deadline then return signin_fail(s, "登录超时，请重新登录") end
    local anonymous = { ["X-No-Authorization"] = "true", ["X-No-User-Id"] = "true" }
    signin_call(s, workbuddy_origin .. "/v2/plugin/auth/token?state=" .. s.token, anonymous, nil, nil,
        function(s2, reply, status)
            if status ~= 200 or number(reply.code) == 11217 then
                -- 未完成或暂时取不到回应时继续等待，超时由 deadline 判定。
                s2.timer = s2.timer or island.after(2000, function()
                    s2.timer = nil
                    signin_poll(s2)
                end)
                return
            end
            if number(reply.code) ~= 0 then return signin_fail(s2, "登录失败或已过期，请重新登录") end
            local auth = object(reply.data)
            local token = header(auth.accessToken)
            if not token then return signin_fail(s2, "官网没有返回登录凭据") end
            signin_call(s2, workbuddy_origin .. "/v2/plugin/accounts",
                { Authorization = "Bearer " .. token, ["X-Domain"] = header(auth.domain) or "",
                    Accept = "application/json" }, nil, nil, function(s3, accounts, code)
                    if code ~= 200 or number(accounts.code) ~= 0 then
                        return signin_fail(s3, "登录失败或已过期，请重新登录")
                    end
                    local uid
                    for _, entry in ipairs(object(object(accounts.data).accounts)) do
                        local row = object(entry)
                        if not row.enterpriseId and row.isCurrentOneIdEnterprise ~= true
                            and header(row.uid) then uid = header(row.uid); break end
                    end
                    if not uid then return signin_fail(s3, "请使用 WorkBuddy 个人账号登录") end
                    local saved, why = workbuddy_store { a = token, r = header(auth.refreshToken) or "",
                        u = uid, d = header(auth.domain) or "" }
                    if not saved then return signin_fail(s3, why) end
                    signin_stop()
                    signed, rows.workbuddy = true, nil
                    apply_settings()
                end)
        end)
end

local function signin_start()
    if not session or not island.settings.sync or not targets(island.settings).workbuddy then return end
    signin_stop()
    local s = { stage = "state" }
    signin = s
    signin_update()
    local anonymous = { ["X-No-Authorization"] = "true", ["X-No-User-Id"] = "true",
        Accept = "application/json", ["Content-Type"] = "application/json" }
    signin_call(s, workbuddy_origin .. "/v2/plugin/auth/state?platform=brimdeck", anonymous, "POST", "{}",
        function(s2, answer, status)
            if status ~= 200 or number(answer.code) ~= 0 then
                return signin_fail(s2, "无法开始登录，请稍后重试")
            end
            local d = object(answer.data)
            local token, link = header(d.state), header(d.authUrl)
            -- 链接、二维码和轮询共用唯一完整的 state，不能匹配其他参数的子串。
            local query = link and #link <= 1024 and link:match("^https://www%.workbuddy%.cn/login%?([%w%._~%%=&+%-]+)$")
            local state
            for param in (query or ""):gmatch("[^&]+") do
                local key, value = param:match("^([%w_.~+%-]+)=(.*)$")
                if not key then return signin_fail(s2, "官网返回的登录地址无效") end
                if key == "state" then
                    if state then return signin_fail(s2, "官网返回的登录地址无效") end
                    state = value
                end
            end
            if not token or not token:match("^[%w_%.~%-]+$") or state ~= token then
                return signin_fail(s2, "官网返回的登录地址无效")
            end
            s2.stage, s2.token, s2.link, s2.deadline = "wait", token, link, os.time() + 600
            local ok, opened = pcall(quota.open_url, link)
            s2.open_failed = not (ok and opened)
            s2.timer = island.after(2000, function()
                s2.timer = nil
                signin_poll(s2)
            end)
            signin_update()
        end)
end

local function signin_cancel()
    signin_stop()
    signin_update()
end

local function workbuddy_logout()
    signin_stop()
    if not pcall(workbuddy_clear) then
        signin = { error = "无法清除登录凭据，请重试" }
        return signin_update()
    end
    signed, rows.workbuddy = false, nil
    apply_settings()
end

local function workbuddy_login(enabled)
    local children = {}
    local description, action
    if signin and signin.stage == "state" then
        description = "正在获取 WorkBuddy 登录链接…"
        action = prefs.action { label = "取消登录", style = "secondary", on_click = signin_cancel }
    elseif signin and signin.stage == "wait" then
        description = signin.open_failed
            and "无法自动打开浏览器，请点下方链接在浏览器打开或用手机扫码（10 分钟内有效）。"
            or "等待在浏览器中完成 WorkBuddy 授权（10 分钟内有效）。"
        action = prefs.action { label = "取消登录", style = "secondary", on_click = signin_cancel }
    elseif signed then
        description = signin and signin.error or "已登录 WorkBuddy 官网，凭据加密保存在本机。"
        action = prefs.action { label = "退出登录", style = "secondary", on_click = workbuddy_logout }
    else
        description = signin and signin.error or "点「登录」在浏览器中完成官网授权。"
        action = prefs.action { label = "登录", style = "primary", disabled = not enabled, on_click = signin_start }
    end
    -- 浏览器已打开时页面只保留等待状态；自动打开失败才显示链接和二维码兜底。
    if signin and signin.stage == "wait" and signin.open_failed and signin.link then
        if #signin.link <= 512 then
            children[#children + 1] = prefs.qrcode { value = signin.link, alt = "WorkBuddy 扫码登录" }
        end
        children[#children + 1] = prefs.link { label = "在浏览器中打开 WorkBuddy 登录页", url = signin.link }
    end
    children[#children + 1] = prefs.action_group { actions = { action } }
    -- 详情节点由宿主提供展开/收起箭头，状态说明和操作按钮一并折叠。
    return prefs.detail { title = "WorkBuddy 官网登录", description = description, children = children }
end

-- 豆包扫码登录：走豆包网页端 passport 二维码流程，成功后把 Cookie 写入账户密钥槽。
local dlogin, doubao_ctx
local doubao_web_cancel_helper
local doubao_web_start
local doubao_passport_origin = "https://accounts.doubao.com"
local doubao_www_origin = "https://www.doubao.com"
local doubao_passport_aid = 497858
local doubao_browser_ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36"
local doubao_b64_alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local doubao_b64_lookup
local doubao_cookie_order = { "sessionid", "sessionid_ss", "sid_tt", "uid_tt", "uid_tt_ss", "sid_guard",
    "ttwid", "odin_tt", "passport_csrf_token", "passport_csrf_token_default", "s_v_web_id", "msToken",
    "login_time", "session_tlb_tag", "tea_store", "webid" }

local function doubao_base64_decode(input)
    if type(input) ~= "string" then return end
    if not doubao_b64_lookup then
        doubao_b64_lookup = {}
        for i = 1, #doubao_b64_alphabet do
            doubao_b64_lookup[doubao_b64_alphabet:sub(i, i)] = i - 1
        end
    end
    local clean = input:gsub("%s+", "")
    if clean == "" or #clean % 4 ~= 0 or clean:find("[^%w%+/=]") then return end
    local out = {}
    for i = 1, #clean, 4 do
        local a, b, c, d = clean:sub(i, i), clean:sub(i + 1, i + 1), clean:sub(i + 2, i + 2), clean:sub(i + 3, i + 3)
        local n1, n2 = doubao_b64_lookup[a], doubao_b64_lookup[b]
        local n3 = c == "=" and 0 or doubao_b64_lookup[c]
        local n4 = d == "=" and 0 or doubao_b64_lookup[d]
        if not n1 or not n2 or not n3 or not n4 then return end
        out[#out + 1] = string.char(math.floor(n1 * 4 + n2 / 16))
        if c ~= "=" then out[#out + 1] = string.char(math.floor((n2 % 16) * 16 + n3 / 4)) end
        if d ~= "=" then out[#out + 1] = string.char(math.floor((n3 % 4) * 64 + n4)) end
    end
    return table.concat(out)
end

local function doubao_jar_apply(jar, set_cookies)
    if type(set_cookies) == "string" then set_cookies = { set_cookies } end
    if type(set_cookies) ~= "table" then return end
    for _, raw in ipairs(set_cookies) do
        if type(raw) == "string" then
            local pair = raw:match("^%s*([^;]+)")
            local name, value
            if pair then name, value = pair:match("^%s*([%w_%-%.]+)%s*=%s*(.-)%s*$") end
            if name and value then
                local lower = raw:lower()
                local age = lower:match("max%-age%s*=%s*(%-?%d+)")
                local expired = value == "" or (age and tonumber(age) <= 0)
                    or lower:find("expires%s*=%s*thu, 01 jan 1970", 1, true) ~= nil
                if expired then jar[name] = nil
                elseif #value <= 2048 and not value:find("[%c%s;]") then jar[name] = value end
            end
        end
    end
end

local function doubao_cookie_pairs(jar)
    local parts, seen, rest = {}, {}, {}
    for _, name in ipairs(doubao_cookie_order) do
        local value = jar[name]
        if type(value) == "string" and value ~= "" and not seen[name] then
            seen[name] = true
            parts[#parts + 1] = name .. "=" .. value
        end
    end
    for name, value in pairs(jar) do
        if not seen[name] and type(value) == "string" and value ~= "" then rest[#rest + 1] = name end
    end
    table.sort(rest)
    for _, name in ipairs(rest) do parts[#parts + 1] = name .. "=" .. jar[name] end
    return table.concat(parts, "; ")
end

local function doubao_header_value(reply, wanted)
    local headers = type(reply) == "table" and reply.headers
    if type(headers) ~= "table" then return end
    for name, value in pairs(headers) do
        if type(name) == "string" and name:lower() == wanted then
            if type(value) == "table" then return value[1] end
            if type(value) == "string" then return value end
        end
    end
end

local function doubao_redirect_url(current, location)
    if type(location) ~= "string" then return end
    location = location:match("^%s*(.-)%s*$")
    if location == "" then return end
    local url = location
    if location:sub(1, 2) == "//" then
        url = "https:" .. location
    elseif location:sub(1, 1) == "/" then
        local origin = current:match("^(https://[^/]+)")
        url = origin and origin .. location or nil
    elseif not location:match("^https://") then
        local base = current:match("^(https://[^/]+/[^?]*/)")
        url = base and base .. location or nil
    end
    if not url or #url > 4096 or url:find("[%c%s]") or not url:match("^https://") then return end
    return url
end

local function doubao_host_ok(url)
    local host = type(url) == "string" and url:match("^https://([^/:]+)")
    return host ~= nil and (host == "doubao.com" or host:match("%.doubao%.com$") ~= nil)
end

local function doubao_login_active(s)
    return dlogin == s and session ~= nil and session:is_open() and doubao_ctx ~= nil
end

local function doubao_login_update()
    if session and session:is_open() then session:set {} end
end

local function doubao_login_stop_timers(s)
    if s.timer then pcall(s.timer.cancel, s.timer); s.timer = nil end
    if s.tick then pcall(s.tick.cancel, s.tick); s.tick = nil end
    if s.request_cancel then pcall(s.request_cancel); s.request_cancel = nil end
end

local function doubao_login_fail(s, stage, message)
    if dlogin ~= s then return end
    doubao_login_stop_timers(s)
    s.stage, s.message, s.qr_png, s.token = stage or "error", message, nil, nil
    doubao_login_update()
end

local function doubao_login_cancel()
    if dlogin then
        if doubao_web_cancel_helper then doubao_web_cancel_helper(dlogin) end
        doubao_login_stop_timers(dlogin)
    end
    dlogin = nil
    doubao_login_update()
end

local function doubao_login_close()
    if dlogin then
        if doubao_web_cancel_helper then doubao_web_cancel_helper(dlogin) end
        doubao_login_stop_timers(dlogin)
    end
    dlogin, doubao_ctx = nil, nil
end

local doubao_trace_seq = 0
local function doubao_login_trace_id()
    doubao_trace_seq = doubao_trace_seq + 1
    local seed = (os.time() % 0x7fffffff) * 131 + math.floor((os.clock() % 1000) * 997)
        + math.random(0, 0xfffff) + doubao_trace_seq * 2654435
    return string.format("%08x", math.floor(seed) % 0x100000000)
end

local function doubao_passport_query(s)
    if type(s.trace) ~= "string" or s.trace == "" then return "" end
    return "&biz_trace_id=" .. s.trace
        .. "&passport_jssdk_version=4.4.6&passport_jssdk_type=normal&is_from_ttaccountsdk=1"
        .. "&language=zh&account_app_language=zh-CN&multi_login=1&account_sdk_source=web"
end

local function doubao_login_headers(s, extra)
    local headers = {
        ["User-Agent"] = doubao_browser_ua,
        Accept = "application/json, text/plain, */*",
        ["Accept-Language"] = "zh-CN,zh;q=0.9",
        ["Content-Type"] = "application/json",
        Referer = "https://www.doubao.com/",
        ["sec-ch-ua"] = '"Google Chrome";v="147", "Chromium";v="147", "Not_A Brand";v="24"',
        ["sec-ch-ua-mobile"] = "?0", ["sec-ch-ua-platform"] = '"Windows"',
    }
    if s.trace then
        s.jar.biz_trace_id = s.trace
        headers["x-tt-passport-trace-id"] = s.trace
    end
    local cookie = doubao_cookie_pairs(s.jar)
    if cookie ~= "" then headers.Cookie = cookie end
    -- 官方 SDK 每次请求都从 Cookie 读取最新的 csrf token；扫码后服务端可能轮换它。
    local csrf = s.jar.passport_csrf_token or s.jar.passport_csrf_token_default or s.csrf
    if csrf then headers["x-tt-passport-csrf-token"] = csrf end
    for k, v in pairs(extra or {}) do headers[k] = v end
    return headers
end

local function doubao_login_request(s, url, extra, done)
    if not doubao_login_active(s) then return end
    local opts = {
        url = url, headers = doubao_login_headers(s, extra), method = "GET",
        follow_redirects = false, timeout_ms = 10000, connect_timeout_ms = 4000, accept_encoding = "",
    }
    local proxy = quota.system_proxy()
    if proxy ~= "" then opts.proxy = proxy end
    local cancel
    local function launch()
        if not doubao_login_active(s) then return end
        local function finish(reply, err)
            if not doubao_login_active(s) then return end
            s.request_cancel = nil
            if not reply and opts.proxy and opts.proxy ~= "" then
                opts.proxy = nil
                return launch()
            end
            if not reply then return done(nil, err == "timeout" and "timeout" or "network") end
            doubao_jar_apply(s.jar, reply.set_cookies)
            done(reply)
        end
        local launched, handle = pcall(http.request_async, opts, finish)
        if launched and handle then
            cancel = handle
            s.request_cancel = function() if cancel then cancel() end end
        else
            finish(nil)
        end
    end
    launch()
end

local function doubao_login_json(reply)
    if type(reply) ~= "table" or reply.status ~= 200 or type(reply.body) ~= "string" then return end
    local ok, body = pcall(json.decode, reply.body)
    if ok and type(body) == "table" then return body end
end

local function doubao_login_fail_network(s, message)
    doubao_login_fail(s, "error", message)
end

local function doubao_login_log(text)
    pcall(island.log.warn, "[doubao-qr] " .. tostring(text))
end

local function doubao_login_brief(value, limit)
    if type(value) ~= "string" then return "" end
    local text = value:gsub("[%c]+", " "):gsub("%s+", " ")
    limit = limit or 160
    if #text > limit then
        local cut = limit
        while cut > 0 and cut < #text do
            local next_byte = text:byte(cut + 1)
            if next_byte < 0x80 or next_byte >= 0xC0 then break end
            cut = cut - 1
        end
        text = text:sub(1, cut) .. "…"
    end
    return text
end

local doubao_login_poll
local function doubao_login_schedule_poll(s)
    if not doubao_login_active(s) then return end
    if s.timer then pcall(s.timer.cancel, s.timer); s.timer = nil end
    s.timer = island.after(1500, function()
        s.timer = nil
        if dlogin == s then doubao_login_poll(s) end
    end)
end

local function doubao_login_store(s)
    local has_session = type(s.jar.sessionid) == "string" and s.jar.sessionid ~= ""
        or type(s.jar.sessionid_ss) == "string" and s.jar.sessionid_ss ~= ""
    if not has_session then
        doubao_login_log("store missing sessionid; cookie names=" .. (function()
            local names = {}
            for name in pairs(s.jar) do names[#names + 1] = name end
            table.sort(names)
            return table.concat(names, ",")
        end)())
        return doubao_login_fail(s, "error", "登录确认成功，但未获取到会话凭据，请刷新二维码后重试。")
    end
    local cookie = doubao_cookie(doubao_cookie_pairs(s.jar))
    if not cookie then
        return doubao_login_fail(s, "error", "登录成功但未获取到有效豆包凭据，请重新扫码。")
    end
    local ctx = doubao_ctx
    if not ctx or not session or not session:is_open() then
        return doubao_login_fail(s, "error", "设置窗口已关闭，请重新扫码登录。")
    end
    local list, owned = {}, {}
    for _, raw in ipairs(object(ctx.settings.wallets)) do
        local a = {}
        for k, v in pairs(raw) do a[k] = v end
        list[#list + 1] = a
        if a.platform == "doubao" then owned[#owned + 1] = a end
    end
    local target, slot, updated_existing
    if #owned == 1 and type(owned[1].key) == "string" and owned[1].key ~= "" then
        target, slot, updated_existing = owned[1], owned[1].key, true
        target.enabled = true
    else
        slot = "forms." .. ctx.new_id()
        target = { id = ctx.new_id(), platform = "doubao", key = slot, enabled = true, alias = "" }
        list[#list + 1] = target
    end
    local committed = pcall(ctx.config.commit, { settings = { wallets = list }, secrets = { [slot] = cookie } })
    if not committed then
        return doubao_login_fail(s, "error", "保存登录凭据失败，请重试或检查 Windows 凭据管理器。")
    end
    -- 设置页默认会关闭“新添加的直连账号”；扫码后应立即生效，再显式打开一次。
    local current, again, need = object(ctx.settings.wallets), {}, false
    for i, raw in ipairs(current) do
        local a = {}
        for k, v in pairs(raw) do a[k] = v end
        if a.id == target.id and a.enabled ~= true then a.enabled, need = true, true end
        again[i] = a
    end
    if need then pcall(ctx.config.commit, { settings = { wallets = again } }) end
    doubao_login_stop_timers(s)
    s.stage = "done"
    s.message = updated_existing and "已更新豆包账号，凭据加密保存在本机。" or "已添加豆包账号，凭据加密保存在本机。"
    s.qr_png, s.token = nil, nil
    apply_settings()
    doubao_login_update()
end

local function doubao_login_finish(s, redirect)
    local first
    if type(redirect) == "string" and redirect ~= "" then
        first = doubao_redirect_url(doubao_passport_origin .. "/", redirect)
        if not first or not doubao_host_ok(first) then
            doubao_login_log("finish bad redirect host=" .. tostring(first and first:match("^https://([^/]+)") or "?"))
            return doubao_login_fail(s, "error", "登录跳转地址异常，请刷新二维码后重试。")
        end
    else
        doubao_login_log("finish confirmed without redirect_url; refreshing homepage for cookies")
    end
    local hops = 0
    local function after_cookies()
        if not doubao_login_active(s) then return end
        doubao_login_store(s)
    end
    if not first then
        return doubao_login_request(s, doubao_www_origin .. "/", nil, function(reply)
            if not doubao_login_active(s) then return end
            after_cookies()
        end)
    end
    local function step(url)
        if not doubao_login_active(s) then return end
        hops = hops + 1
        if hops > 10 then
            return doubao_login_fail(s, "error", "登录跳转次数过多，请刷新二维码后重试。")
        end
        doubao_login_request(s, url, nil, function(reply, err)
            if not doubao_login_active(s) then return end
            if not reply then
                return doubao_login_fail(s, "error", err == "timeout" and "完成登录超时，请刷新二维码后重试。" or "完成登录失败，请刷新二维码后重试。")
            end
            local location = doubao_header_value(reply, "location")
            doubao_login_log("finish hop=" .. tostring(hops) .. " status=" .. tostring(reply.status)
                .. " location=" .. tostring(type(location) == "string" and #location > 0) .. " sessionid=" .. tostring(s.jar.sessionid ~= nil))
            if reply.status >= 300 and reply.status < 400 and location then
                local next_url = doubao_redirect_url(url, location)
                if not next_url or not doubao_host_ok(next_url) then
                    return doubao_login_fail(s, "error", "登录跳转地址异常，请刷新二维码后重试。")
                end
                return step(next_url)
            end
            after_cookies()
        end)
    end
    step(first)
end

doubao_login_poll = function(s)
    if not doubao_login_active(s) or (s.stage ~= "wait" and s.stage ~= "scanned") then return end
    if os.time() >= (s.expire_at or 0) then
        return doubao_login_fail(s, "expired", "二维码已过期，请刷新二维码。")
    end
    local token = s.token
    if type(token) ~= "string" or not token:match("^[%w_%-]+$") then
        return doubao_login_fail(s, "error", "二维码状态异常，请刷新二维码。")
    end
    local url = doubao_passport_origin .. "/passport/web/check_qrconnect/?next=https%3A%2F%2Fwww.doubao.com&token="
        .. token .. "&aid=" .. doubao_passport_aid .. doubao_passport_query(s)
    doubao_login_request(s, url, nil, function(reply, err)
        if not doubao_login_active(s) then return end
        if not reply then
            doubao_login_log("poll network err=" .. tostring(err) .. " try=" .. tostring((s.errors or 0) + 1))
            s.errors = (s.errors or 0) + 1
            if s.errors >= 3 then
                return doubao_login_fail(s, "error", err == "timeout" and "扫码状态查询超时，请刷新二维码后重试。" or "网络异常，请刷新二维码后重试。")
            end
            return doubao_login_schedule_poll(s)
        end
        local body = doubao_login_json(reply)
        local data = body and object(body.data)
        local code = number(data and data.error_code)
        if code == nil and body then code = number(body.error_code) end
        local message = body and type(body.message) == "string" and body.message or ""
        local description = type(data and data.description) == "string" and data.description
            or type(body and body.description) == "string" and body.description
            or message
        if not data or code and code ~= 0 or (message ~= "" and message ~= "success") then
            local lower = tostring(description):lower()
            doubao_login_log(string.format("poll bad reply status=%s json=%s code=%s message=%s desc=%s len=%s csrf=%s",
                tostring(reply.status), tostring(body ~= nil), tostring(code), doubao_login_brief(message, 80),
                doubao_login_brief(description, 160), tostring(type(reply.body) == "string" and #reply.body or 0),
                tostring((s.jar.passport_csrf_token or s.jar.passport_csrf_token_default or s.csrf) == s.csrf)))
            if not body then
                doubao_login_log("poll non-json body=" .. doubao_login_brief(reply.body, 160))
            else
                doubao_login_log("poll bad body=" .. doubao_login_brief(reply.body, 200))
            end
            if lower:find("过期", 1, true) or lower:find("失效", 1, true) or lower:find("expired", 1, true) then
                return doubao_login_fail(s, "expired", "二维码已过期，请刷新二维码。")
            end
            if code == 2035 then
                return doubao_login_fail(s, "error", "登录会话已失效，请刷新二维码后重试。")
            end
            s.errors = (s.errors or 0) + 1
            if s.errors >= 3 then
                local suffix = code and code ~= 0 and ("（错误码 " .. tostring(code) .. "）") or ""
                return doubao_login_fail(s, "error", "查询扫码状态失败" .. suffix .. "，请刷新二维码后重试。")
            end
            return doubao_login_schedule_poll(s)
        end
        s.errors = 0
        local status = type(data.status) == "string" and data.status or ""
        if status ~= "new" then
            local names = {}
            if type(reply.set_cookies) == "table" then
                for _, raw in ipairs(reply.set_cookies) do
                    local name = type(raw) == "string" and raw:match("^%s*([%w_%-%.]+)=")
                    if name then names[#names + 1] = name end
                end
            end
            doubao_login_log("poll status=" .. status .. " redirect=" .. tostring(type(data.redirect_url) == "string" and #data.redirect_url > 0)
                .. " set=" .. table.concat(names, ","))
        end
        if status == "confirmed" then
            local redirect = type(data.redirect_url) == "string" and data.redirect_url or ""
            s.stage = "confirming"
            doubao_login_update()
            return doubao_login_finish(s, redirect)
        elseif status == "expired" then
            return doubao_login_fail(s, "expired", "二维码已过期，请刷新二维码。")
        elseif status == "canceled" or status == "cancelled" then
            return doubao_login_fail(s, "error", "已取消扫码登录，请刷新二维码后重试。")
        elseif status == "scanned" then
            local has_session = type(s.jar.sessionid) == "string" and s.jar.sessionid ~= ""
                or type(s.jar.sessionid_ss) == "string" and s.jar.sessionid_ss ~= ""
            if has_session then
                doubao_login_log("scanned response already carries sessionid; storing")
                s.stage = "confirming"
                doubao_login_update()
                return doubao_login_store(s)
            end
            if s.stage ~= "scanned" then s.stage = "scanned"; doubao_login_update() end
        elseif status == "new" then
            if s.stage ~= "wait" then s.stage = "wait"; doubao_login_update() end
        end
        doubao_login_schedule_poll(s)
    end)
end

local function doubao_login_tick(s)
    if not doubao_login_active(s) then return end
    local stage = s.stage
    if stage == "wait" or stage == "scanned" or stage == "confirming" then
        if os.time() >= (s.expire_at or 0) then
            return doubao_login_fail(s, "expired", "二维码已过期，请刷新二维码。")
        end
        doubao_login_update()
    end
end

local function doubao_login_fetch(s)
    doubao_login_request(s, doubao_www_origin .. "/", nil, function(reply, err)
        if not doubao_login_active(s) then return end
        if not reply then
            return doubao_login_fail_network(s, err == "timeout" and "连接豆包超时，请稍后重试。" or "无法连接豆包，请检查网络后重试。")
        end
        doubao_login_request(s, doubao_passport_origin .. "/passport/safe/csrf_token/?aid=" .. doubao_passport_aid,
            nil, function(reply2, err2)
                if not doubao_login_active(s) then return end
                if not reply2 then
                    return doubao_login_fail_network(s, err2 == "timeout" and "连接豆包超时，请稍后重试。" or "无法连接豆包，请检查网络后重试。")
                end
                local body = doubao_login_json(reply2)
                local token = body and object(body.data).passport_csrf_token or s.jar.passport_csrf_token
                if type(token) ~= "string" or #token > 256 or not token:match("^[%w_%-]+$") then
                    return doubao_login_fail(s, "error", "获取豆包登录参数失败，请稍后重试。")
                end
                s.csrf = token
                doubao_login_request(s,
                    doubao_passport_origin .. "/passport/web/get_qrcode/?next=https%3A%2F%2Fwww.doubao.com&aid="
                        .. doubao_passport_aid .. doubao_passport_query(s),
                    nil, function(reply3, err3)
                        if not doubao_login_active(s) then return end
                        if not reply3 then
                            return doubao_login_fail_network(s, err3 == "timeout" and "获取二维码超时，请重试。" or "获取二维码失败，请检查网络后重试。")
                        end
                        local qbody = doubao_login_json(reply3)
                        local data = qbody and object(qbody.data)
                        local code = number(data and data.error_code)
                        local qr_token = data and data.token
                        if not data or code and code ~= 0 or type(qr_token) ~= "string"
                            or #qr_token > 256 or not qr_token:match("^[%w_%-]+$") then
                            return doubao_login_fail(s, "error", "获取二维码失败，请稍后重试。")
                        end
                        local png
                        if type(data.qrcode) == "string" then
                            local encoded = data.qrcode:match("^data:image/png;base64,(.+)$")
                            if encoded then
                                local bytes = doubao_base64_decode(encoded)
                                if bytes and bytes:sub(1, 4) == "\137PNG" then png = bytes end
                            end
                        end
                        if not png then
                            return doubao_login_fail(s, "error", "获取二维码失败，请稍后重试。")
                        end
                        -- 服务端 copywriting 目前误写为「抖音 APP」，实测必须用豆包 App 扫码；
                        -- 登录提示统一以豆包 App 为准，不再按文案改成抖音。
                        local guide, app_hint = nil, "豆包 App"
                        if type(data.copywriting) == "string" and #data.copywriting <= 4096 then
                            local ok, copy = pcall(json.decode, data.copywriting)
                            if ok and type(copy) == "table" then
                                local title = type(copy.title) == "string" and copy.title or ""
                                local desc = type(copy.desc) == "string" and copy.desc or ""
                                desc = desc:gsub("%[color=[^%]]*%]", ""):gsub("%[/%]", ""):gsub("抖音", "豆包")
                                guide = desc ~= "" and desc or (title ~= "" and title or nil)
                            end
                        end
                        s.guide, s.app_hint = guide, app_hint
                        local now = os.time()
                        local expire = epoch(data.expire_time) or (now + 60)
                        if expire <= now + 2 then expire = now + 60 end
                        if expire > now + 600 then expire = now + 600 end
                        s.qr_png, s.token, s.errors = png, qr_token, 0
                        s.expire_at, s.total = expire, math.max(1, expire - now)
                        doubao_login_log("qr ready expire_in=" .. tostring(s.total) .. " app=" .. app_hint
                            .. " guide=" .. doubao_login_brief(s.guide, 120))
                        s.stage = "wait"
                        s.timer = island.after(1500, function()
                            s.timer = nil
                            if dlogin == s then doubao_login_poll(s) end
                        end)
                        s.tick = island.every(1000, function()
                            if dlogin == s then doubao_login_tick(s) end
                        end)
                        doubao_login_update()
                    end)
            end)
    end)
end

local function doubao_login_start()
    if not session or not session:is_open() or not doubao_ctx then return end
    if dlogin then
        if doubao_web_cancel_helper then doubao_web_cancel_helper(dlogin) end
        doubao_login_stop_timers(dlogin)
    end
    local s = { stage = "loading", jar = {}, trace = doubao_login_trace_id(), message = "正在获取二维码…" }
    dlogin = s
    doubao_login_update()
    doubao_login_fetch(s)
end

-- ------------------------------------------------ 浏览器授权登录（类似 WorkBuddy 官网授权）
-- 由 PowerShell 启动一个独立的 Edge/Chrome 授权窗口，通过 DevTools 协议等待用户
-- 在官网完成登录（豆包 App 扫码、手机号等都可以），拿到 sessionid 后自动写入凭据。
do
local auth = {}
auth.dir = (os.getenv("LOCALAPPDATA") or ((os.getenv("USERPROFILE") or ".") .. "\\AppData\\Local")) .. "\\IslandQuotaAuth"
auth.script = auth.dir .. "\\doubao-auth.ps1"
auth.profile = auth.dir .. "\\profile"
auth.port = 9334
auth.ps1 = [==[
param(
  [int]$Port = 9334,
  [string]$ProfileDir,
  [string]$ResultFile,
  [string]$StatusFile,
  [string]$CancelFile,
  [int]$TimeoutSec = 600,
  [switch]$Headless
)
$ErrorActionPreference = 'Stop'
function Write-Status([string]$state, [string]$message) {
  try {
    $json = @{ state = $state; message = $message; at = [DateTimeOffset]::Now.ToUnixTimeSeconds() } | ConvertTo-Json -Compress
    $tmp = "$StatusFile.tmp"
    [IO.File]::WriteAllText($tmp, $json, (New-Object Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tmp -Destination $StatusFile -Force
  } catch {}
}
function Write-Result($obj) {
  try {
    $json = $obj | ConvertTo-Json -Compress
    $tmp = "$ResultFile.tmp"
    [IO.File]::WriteAllText($tmp, $json, (New-Object Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tmp -Destination $ResultFile -Force
  } catch {}
}
function Find-Browser {
  $c = @(
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Google\Chrome\Application\chrome.exe",
    "${env:ProgramFiles(x86)}\Google\Chrome\Application\chrome.exe",
    "$env:LOCALAPPDATA\Google\Chrome\Application\chrome.exe"
  )
  foreach ($p in $c) { if ($p -and (Test-Path -LiteralPath $p)) { return $p } }
  return $null
}
function Receive-Cdp($ws) {
  $buf = New-Object byte[] 131072
  $sb = New-Object Text.StringBuilder
  do {
    $seg = New-Object 'System.ArraySegment[byte]' -ArgumentList @(,$buf)
    $res = $ws.ReceiveAsync($seg, [Threading.CancellationToken]::None).GetAwaiter().GetResult()
    if ($res.MessageType -eq [System.Net.WebSockets.WebSocketMessageType]::Close) { return $null }
    [void]$sb.Append([Text.Encoding]::UTF8.GetString($buf, 0, $res.Count))
  } while (-not $res.EndOfMessage)
  return $sb.ToString()
}
function Send-Cdp($ws, $id, $method, $params) {
  $msg = @{ id = $id; method = $method; params = $params } | ConvertTo-Json -Depth 8 -Compress
  $bytes = [Text.Encoding]::UTF8.GetBytes($msg)
  $seg = New-Object 'System.ArraySegment[byte]' -ArgumentList @(,$bytes)
  [void]$ws.SendAsync($seg, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, [Threading.CancellationToken]::None).GetAwaiter().GetResult()
}
$script:respId = 0
function Invoke-Cdp($ws, [string]$method, $params) {
  $script:respId++
  $want = $script:respId
  Send-Cdp $ws $want $method $params
  while ($true) {
    $raw = Receive-Cdp $ws
    if ($null -eq $raw) { throw 'CDP 连接已断开' }
    $obj = $raw | ConvertFrom-Json
    if ($obj.id -eq $want) { return $obj }
  }
}
$ws = $null
$final = $false
try {
  $browser = Find-Browser
  if (-not $browser) { Write-Result @{ ok = $false; error = 'no_browser' }; Write-Status 'error' '未找到浏览器'; exit 1 }
  try {
    Get-CimInstance Win32_Process -Filter "Name='msedge.exe' OR Name='chrome.exe'" | Where-Object { $_.CommandLine -like "*$ProfileDir*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 300
  } catch {}
  New-Item -ItemType Directory -Force -Path $ProfileDir | Out-Null
  $args = @(
    "--remote-debugging-port=$Port",
    "--user-data-dir=$ProfileDir",
    '--no-first-run', '--no-default-browser-check',
    '--disable-features=msEdgeWelcomePage,msEdgeOnRamp',
    '--window-size=1100,800'
  )
  if ($Headless) { $args += '--headless=new' }
  $args += 'https://www.doubao.com/'
  Write-Status 'opening' '正在打开浏览器…'
  Start-Process -FilePath $browser -ArgumentList $args | Out-Null
  $wsUrl = $null
  $deadline = (Get-Date).AddSeconds(25)
  while ((Get-Date) -lt $deadline) {
    try {
      $v = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/version" -TimeoutSec 2
      if ($v.webSocketDebuggerUrl) { $wsUrl = $v.webSocketDebuggerUrl; break }
    } catch { Start-Sleep -Milliseconds 300 }
  }
  if (-not $wsUrl) { Write-Result @{ ok = $false; error = 'browser_start_failed' }; Write-Status 'error' '浏览器启动失败'; exit 1 }
  $ws = New-Object System.Net.WebSockets.ClientWebSocket
  $ws.Options.KeepAliveInterval = [TimeSpan]::FromSeconds(20)
  [void]$ws.ConnectAsync([Uri]$wsUrl, [Threading.CancellationToken]::None).GetAwaiter().GetResult()
  Write-Status 'waiting' '等待在浏览器中登录豆包…'
  $until = (Get-Date).AddSeconds($TimeoutSec)
  $last = Get-Date
  $order = @('sessionid','sessionid_ss','sid_tt','uid_tt','uid_tt_ss','sid_guard','ttwid','odin_tt','passport_csrf_token','passport_csrf_token_default','login_time','session_tlb_tag','tea_store','webid','s_v_web_id','sso_uid_tt','sso_uid_tt_ss','tt_scid','doubao_web_id','msToken')
  while ((Get-Date) -lt $until) {
    if ($CancelFile -and (Test-Path -LiteralPath $CancelFile)) {
      Write-Result @{ ok = $false; error = 'cancelled' }
      Write-Status 'cancelled' '已取消'
      $final = $true
      break
    }
    try {
      $r = Invoke-Cdp $ws 'Storage.getCookies' @{}
      $cookies = @($r.result.cookies)
      $now = [DateTimeOffset]::Now.ToUnixTimeSeconds()
      $sess = @($cookies | Where-Object {
        $_.name -in @('sessionid', 'sessionid_ss') -and $_.value -and
        ($_.domain -eq 'doubao.com' -or $_.domain -like '*.doubao.com') -and
        (($_.expires -le 0) -or ($_.expires -gt $now))
      })
      if ($sess.Count -gt 0) {
        Start-Sleep -Milliseconds 900
        $r = Invoke-Cdp $ws 'Storage.getCookies' @{}
        $cookies = @($r.result.cookies)
        $now = [DateTimeOffset]::Now.ToUnixTimeSeconds()
        $use = @($cookies | Where-Object {
          ($_.domain -eq 'doubao.com' -or $_.domain -eq 'www.doubao.com' -or $_.domain -eq '.doubao.com' -or $_.domain -like '*.doubao.com') -and
          ($_.name -ne 'biz_trace_id') -and
          (($_.expires -le 0) -or ($_.expires -gt $now))
        } | Sort-Object @{Expression = { if ($_.domain -eq 'www.doubao.com') { 0 } elseif ($_.domain -eq '.doubao.com') { 1 } else { 2 } }}, @{Expression = { $_.path.Length }; Descending = $true })
        $byName = @{}
        foreach ($c in $use) { if (-not $byName.ContainsKey($c.name)) { $byName[$c.name] = $c.value } }
        $seen = @{}
        $parts = New-Object System.Collections.Generic.List[string]
        $total = 0
        foreach ($name in $order) {
          if ($byName.ContainsKey($name)) {
            $piece = "$name=$($byName[$name])"
            if ($total + $piece.Length + 2 -le 2400) { $seen[$name] = $true; $parts.Add($piece); $total += $piece.Length + 2 }
          }
        }
        foreach ($name in ($byName.Keys | Sort-Object)) {
          if (-not $seen.ContainsKey($name)) {
            $piece = "$name=$($byName[$name])"
            if ($total + $piece.Length + 2 -le 2400) { $seen[$name] = $true; $parts.Add($piece); $total += $piece.Length + 2 }
          }
        }
        $cookie = [string]::Join('; ', $parts)
        $names = [string]::Join(',', @($seen.Keys | Sort-Object))
        Write-Result @{ ok = $true; cookie = $cookie; names = $names; count = $parts.Count }
        Write-Status 'done' '已获取豆包登录凭据'
        $final = $true
        break
      }
    } catch {
      if ($ws.State -ne [System.Net.WebSockets.WebSocketState]::Open) {
        Write-Result @{ ok = $false; error = 'browser_closed' }
        Write-Status 'error' '浏览器授权窗口已关闭'
        $final = $true
        break
      }
    }
    if (((Get-Date) - $last).TotalSeconds -ge 5) {
      $last = Get-Date
      Write-Status 'waiting' '等待在浏览器中登录豆包…'
    }
    Start-Sleep -Milliseconds 900
  }
  if (-not $final) {
    Write-Result @{ ok = $false; error = 'timeout' }
    Write-Status 'timeout' '等待登录超时'
  }
  try { if ($ws.State -eq [System.Net.WebSockets.WebSocketState]::Open) { Invoke-Cdp $ws 'Browser.close' @{} | Out-Null } } catch {}
  try { $ws.Dispose() } catch {}
  exit 0
} catch {
  $msg = $_.Exception.Message
  if (-not $final) { Write-Result @{ ok = $false; error = $msg } }
  Write-Status 'error' $msg
  try { if ($ws -and $ws.State -eq [System.Net.WebSockets.WebSocketState]::Open) { Invoke-Cdp $ws 'Browser.close' @{} | Out-Null } } catch {}
  try { if ($ws) { $ws.Dispose() } } catch {}
  exit 1
}
]==]

local ffi_ok, ffi = pcall(require, "ffi")
local shell32, kernel32
if ffi_ok then
    pcall(ffi.cdef, [[
        void* ShellExecuteW(void* hwnd, const wchar_t* op, const wchar_t* file, const wchar_t* params, const wchar_t* dir, int show);
        int MultiByteToWideChar(unsigned int cp, unsigned long flags, const char* mb, int cchmb, wchar_t* wide, int cchwide);
        int CreateDirectoryW(const wchar_t* path, void* security);
    ]])
    pcall(function() shell32 = ffi.load("shell32") end)
    pcall(function() kernel32 = ffi.load("kernel32") end)
end
local function wide(text)
    if not (ffi_ok and kernel32) then return nil end
    local n = kernel32.MultiByteToWideChar(65001, 0, text, #text, nil, 0)
    if not n or n <= 0 then return nil end
    local buf = ffi.new("wchar_t[?]", n + 1)
    kernel32.MultiByteToWideChar(65001, 0, text, #text, buf, n)
    return buf
end
local function read_text(path)
    local f = io.open(path, "rb")
    if not f then return nil end
    local data = f:read("*a")
    f:close()
    return data
end
local function web_launch(s)
    local ps = (os.getenv("SystemRoot") or "C:\\Windows") .. "\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"
    local probe = io.open(ps, "rb")
    if not probe then return false, "找不到 Windows PowerShell，无法打开浏览器授权" end
    probe:close()
    if not (ffi_ok and shell32 and kernel32) then return false, "浏览器授权组件不可用" end
    pcall(function() kernel32.CreateDirectoryW(wide(auth.dir), nil) end)
    local out = io.open(auth.script, "wb")
    if not out then return false, "无法写入浏览器授权脚本" end
    out:write("\239\187\191" .. auth.ps1)
    out:close()
    os.remove(s.result_file)
    os.remove(s.status_file)
    os.remove(s.cancel_file)
    local params = string.format('-NoLogo -NoProfile -ExecutionPolicy Bypass -File "%s" -Port %d -ProfileDir "%s" -ResultFile "%s" -StatusFile "%s" -CancelFile "%s" -TimeoutSec 600',
        auth.script, auth.port, auth.profile, s.result_file, s.status_file, s.cancel_file)
    local ok = pcall(function()
        shell32.ShellExecuteW(nil, wide("open"), wide(ps), wide(params), wide(auth.dir), 0)
    end)
    if not ok then return false, "无法启动浏览器授权" end
    return true
end
doubao_web_cancel_helper = function(s)
    if type(s) == "table" and s.mode == "web" and (s.stage == "opening" or s.stage == "wait_browser") then
        if type(s.cancel_file) == "string" and s.cancel_file ~= "" then
            local f = io.open(s.cancel_file, "wb")
            if f then f:write("1"); f:close() end
        end
    end
end
local function web_tick(s)
    if dlogin ~= s or s.stage ~= "wait_browser" then return end
    if not session or not session:is_open() or not doubao_ctx then return end
    local raw = read_text(s.result_file)
    if not raw or raw == "" then return end
    local ok, res = pcall(json.decode, raw)
    if not ok or type(res) ~= "table" then return end
    if res.ok == true and type(res.cookie) == "string" then
        local cookie = doubao_cookie(res.cookie)
        if not cookie then
            return doubao_login_fail(s, "error", "已读取浏览器登录信息，但凭据不完整，请重新授权。")
        end
        local jar = {}
        for item in cookie:gmatch("[^;]+") do
            local name, value = item:match("^%s*([%w_%-%.]+)%s*=%s*(.-)%s*$")
            if name and value and value ~= "" then jar[name] = value end
        end
        s.jar, s.qr_png, s.token = jar, nil, nil
        if s.tick then pcall(s.tick.cancel, s.tick); s.tick = nil end
        doubao_login_store(s)
        return
    end
    local err = tostring(res.error or "")
    if err == "timeout" then
        return doubao_login_fail(s, "error", "等待浏览器登录超时，请重新授权。")
    elseif err == "browser_closed" then
        return doubao_login_fail(s, "error", "浏览器授权窗口已关闭，请重新授权。")
    elseif err == "no_browser" then
        return doubao_login_fail(s, "error", "未找到 Edge 或 Chrome 浏览器，无法打开授权窗口。")
    elseif err == "browser_start_failed" then
        return doubao_login_fail(s, "error", "浏览器授权窗口启动失败，请重试。")
    elseif err == "cancelled" then
        return doubao_login_cancel()
    end
    return doubao_login_fail(s, "error", "浏览器授权失败，请重新授权。")
end
doubao_web_start = function()
    if not session or not session:is_open() or not doubao_ctx then return end
    if dlogin then
        if doubao_web_cancel_helper then doubao_web_cancel_helper(dlogin) end
        doubao_login_stop_timers(dlogin)
    end
    local auth_id = tostring(os.time()) .. "-" .. tostring(math.random(100000, 999999))
    local s = { stage = "opening", mode = "web", jar = {}, message = "正在打开浏览器…",
        auth_id = auth_id,
        result_file = auth.dir .. "\\result-" .. auth_id .. ".json",
        status_file = auth.dir .. "\\status-" .. auth_id .. ".json",
        cancel_file = auth.dir .. "\\cancel-" .. auth_id .. ".flag",
    }
    dlogin = s
    doubao_login_update()
    local ok, err = web_launch(s)
    if not ok then return doubao_login_fail(s, "error", err or "无法启动浏览器授权") end
    s.stage = "wait_browser"
    doubao_login_update()
    s.tick = island.every(1000, function()
        if dlogin == s then web_tick(s) end
    end)
end
end

local function doubao_login_count()
    local count = 0
    for _, a in ipairs(object(island.settings.wallets)) do
        if a.platform == "doubao" then count = count + 1 end
    end
    return count
end

local function doubao_login_panel()
    local count = doubao_login_count()
    local children = {}
    local description, s = nil, dlogin
    if not s then
        description = count > 0 and "点「浏览器授权登录」在浏览器中登录豆包，可更新当前豆包账号的登录凭据。"
            or "点「浏览器授权登录」在浏览器中登录豆包，登录成功后自动保存凭据，凭据仅加密保存在本机。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = count > 0 and "浏览器授权更新" or "浏览器授权登录", style = "primary", on_click = doubao_web_start },
            prefs.action { label = "扫码登录", style = "secondary", on_click = doubao_login_start },
        } }
    elseif s.mode == "web" and s.stage == "opening" then
        description = "正在打开浏览器授权窗口…"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "取消登录", style = "secondary", on_click = doubao_login_cancel },
        } }
    elseif s.mode == "web" and s.stage == "wait_browser" then
        description = "请在已打开的浏览器窗口中登录豆包（豆包 App 扫码或手机号登录都可以），登录成功后会自动保存凭据。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "重新打开浏览器", style = "secondary", on_click = doubao_web_start },
            prefs.action { label = "取消登录", style = "secondary", on_click = doubao_login_cancel },
        } }
    elseif s.mode == "web" and s.stage == "done" then
        description = s.message or "已登录豆包，凭据加密保存在本机。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "重新授权", style = "primary", on_click = doubao_web_start },
            prefs.action { label = "扫码登录", style = "secondary", on_click = doubao_login_start },
        } }
    elseif s.mode == "web" and s.stage == "error" then
        description = s.message or "浏览器授权失败，请重新授权。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "重新授权", style = "primary", on_click = doubao_web_start },
            prefs.action { label = "扫码登录", style = "secondary", on_click = doubao_login_start },
        } }
    elseif s.stage == "loading" then
        description = "正在获取二维码…"
        children[#children + 1] = prefs.progress { value = 1, max = 1, text = "正在获取二维码…" }
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "取消", style = "secondary", on_click = doubao_login_cancel },
        } }
    elseif s.stage == "wait" or s.stage == "scanned" or s.stage == "confirming" then
        local left = math.max(0, (s.expire_at or os.time()) - os.time())
        local total = math.max(1, s.total or 60)
        description = s.guide and (s.guide .. " · 二维码 1 分钟内有效，过期后可刷新。")
            or "二维码 1 分钟内有效，过期后可刷新。"
        if s.stage ~= "confirming" and s.qr_png then
            children[#children + 1] = prefs.image { bytes = s.qr_png, alt = "豆包扫码登录二维码" }
        end
        local minutes, seconds = math.floor(left / 60), math.floor(left % 60)
        local text
        if s.stage == "scanned" then
            text = "已扫码，请在手机上确认登录 · 剩余 " .. string.format("%02d:%02d", minutes, seconds)
        elseif s.stage == "confirming" then
            text = "正在完成登录…"
        else
            text = "请用" .. (s.app_hint or "豆包 App") .. "扫码登录 · 剩余 " .. string.format("%02d:%02d", minutes, seconds)
        end
        children[#children + 1] = prefs.progress { value = math.min(left, total), max = total, text = text }
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "刷新二维码", style = "secondary", on_click = doubao_login_start },
            prefs.action { label = "取消", style = "secondary", on_click = doubao_login_cancel },
        } }
    elseif s.stage == "expired" then
        description = s.message or "二维码已过期，请刷新二维码。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "重新获取二维码", style = "primary", on_click = doubao_login_start },
            prefs.action { label = "取消", style = "secondary", on_click = doubao_login_cancel },
        } }
    elseif s.stage == "done" then
        description = s.message or "已登录豆包，凭据加密保存在本机。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = count > 0 and "重新扫码" or "扫码登录", style = "primary", on_click = doubao_login_start },
        } }
    else
        description = s.message or "扫码登录失败，请重试。"
        children[#children + 1] = prefs.action_group { actions = {
            prefs.action { label = "重新获取二维码", style = "primary", on_click = doubao_login_start },
        } }
    end
    return prefs.detail { title = "豆包登录", description = description, children = children }
end

-- 发现结果只在设置会话内有效。只提交用户选中的账号，页面没有原始 pin。
clear_discovery = function()
    local old = discovery
    discovery, candidates, notice = nil, nil, nil
    if old and old.cancel then old.cancel() end
end

local function preview_value(data, err)
    if err then return err end
    local w = data.low
    if w and w.points then return string.format("剩余 %g 积分 · %s", w.points, percent(w)) end
    return w and "剩余 " .. percent(w) or data.balance
end

-- pin 只在同一平台内标识账号；不同平台可恰好返回同一个值。
local function linked_pins(links)
    local seen = {}
    for _, a in ipairs(object(links)) do
        local pin = cache_pin(object(a).slot)
        if pin and type(a.provider) == "string" then seen[a.provider .. ":" .. pin] = true end
    end
    return seen
end

collect_candidates = function(items, failure)
    local settings = island.settings
    candidates = {}
    local seen, missing, counts, usable = linked_pins(settings.linked), 0, {}, 0
    for _, item in ipairs(items or {}) do
        local provider, pin = object(item).provider, object(item).pin
        if type(provider) == "string" and provider:match("^[%w_%-]+$") and #provider <= 40 then
            counts[provider] = (counts[provider] or 0) + 1
            if type(pin) ~= "string" or pin == "" or #pin > 1024 then
                missing = missing + 1
            elseif not seen[provider .. ":" .. pin] and not muted(settings, provider) then
                seen[provider .. ":" .. pin] = true
                local name = provider_name(provider) .. " " .. counts[provider]
                local data, err = account_reading(items, provider, pin)
                local ready = data ~= nil and not err
                if ready then usable = usable + 1 end
                candidates[#candidates + 1] = { pin = pin, provider = provider, alias = name,
                    label = name .. masked_suffix(pin), ready = ready,
                    value = preview_value(data, err) }
            end
        end
    end
    notice = failure or ("已发现 " .. #candidates .. " 个未关联账号，" .. usable .. " 个有可用额度" ..
        (missing > 0 and "，跳过 " .. missing .. " 个无稳定标识的账号" or ""))
end

discover = function()
    local settings = island.settings
    if discovery or batch and batch.cache or not session or not settings.sync or not settings.magpie then return end
    local task = {}
    discovery = task
    task.cancel = read_cache(function(items, failure)
        if discovery ~= task then return end
        discovery = nil
        collect_candidates(items, failure)
        if session then session:set {} end
    end)
end

-- 页面仅保留导航状态，账号开关、别名和置顶始终从宿主生效设置读取。
local panel, editing, feedback
local function cache_settings(ctx)
    local s = ctx.settings
    local links = object(s.linked)
    local online = s.sync and s.magpie
    local function show(next_panel, id)
        panel, editing, feedback = next_panel, id, nil
        ctx.session:set {}
    end
    local function back()
        return prefs.action { label = "返回账号", icon = "ChevronLeft", on_click = function() show(nil) end }
    end
    local function save(changes, secrets, done)
        local ok = pcall(ctx.config.commit, { settings = { linked = changes }, secrets = secrets })
        if ok then
            feedback = nil
            if done then panel, editing = nil, nil end
        else
            feedback = "保存失败，原设置已保留。请重试或检查 Windows 凭据管理器。"
        end
        ctx.session:set {}
    end
    local function update(id, field, value)
        -- 移除最后一个账号时也要按数组提交，避免空表继承旧值。
        local changes, secrets, found = setmetatable({}, { __island_array = true }), {}
        for _, a in ipairs(object(ctx.settings.linked)) do
            if a.id ~= id then
                changes[#changes + 1] = a
            else
                found = true
                if field then
                    local copy = {}
                    for k, v in pairs(a) do copy[k] = v end
                    copy[field] = value
                    changes[#changes + 1] = copy
                elseif type(a.slot) == "string" and a.slot:match("^magpie%.") then
                    secrets[a.slot] = false
                end
            end
        end
        if found then save(changes, secrets, not field) end
    end
    local function connect(chosen)
        if not island.settings.sync or not island.settings.magpie then return end
        local changes, secrets, seen = {}, {}, linked_pins(ctx.settings.linked)
        for _, saved in ipairs(object(ctx.settings.linked)) do
            changes[#changes + 1] = saved
        end
        for _, a in ipairs(chosen) do
            local identity = a.provider .. ":" .. a.pin
            if not seen[identity] and not muted(ctx.settings, a.provider) then
                local id = ctx.new_id()
                local slot = "magpie." .. ctx.new_id()
                changes[#changes + 1] = { id = id, slot = slot, provider = a.provider, alias = a.alias, enabled = true }
                secrets[slot], seen[identity] = a.pin, true
            end
        end
        if next(secrets) then save(changes, secrets, true) end
    end
    local function platform_toggle(provider)
        return prefs.toggle { label = provider_name(provider), value = not muted(s, provider),
            on_change = function(on)
                local paused = setmetatable({}, { __island_array = true })
                for _, v in ipairs(object(ctx.settings.muted)) do
                    if v ~= provider then paused[#paused + 1] = v end
                end
                if not on then paused[#paused + 1] = provider end
                ctx.config.set("muted", paused)
            end }
    end
    local function section(title, description, actions, children)
        if feedback then table.insert(children, 1, prefs.callout { title = feedback, tone = "warning" }) end
        return prefs.section { title = title, description = description, actions = actions, children = children }
    end

    if panel == "manage" then
        local platforms, seen = {}, {}
        for _, a in ipairs(links) do
            local provider = object(a).provider
            if type(provider) == "string" and not seen[provider] then
                seen[provider] = true
                platforms[#platforms + 1] = platform_toggle(provider)
            end
        end
        -- 解除最后一个关联后仍可恢复暂停的平台，否则发现列表会一直过滤它。
        for _, provider in ipairs(object(s.muted)) do
            if type(provider) == "string" and not seen[provider] then
                platforms[#platforms + 1] = platform_toggle(provider)
            end
        end
        local children = { prefs.setting { key = "port" } }
        if #platforms > 0 then
            children[#children + 1] = prefs.section { title = "平台开关",
                description = "暂停整个平台会保留各账号的选择。", children = platforms }
        end
        return section("连接与平台", "仅访问本机 127.0.0.1，默认端口 3425。", { back() }, children)
    end
    local items, counts, enabled, paused = {}, {}, 0, 0
    for _, a in ipairs(links) do
        local provider = object(a).provider
        if type(provider) == "string" then counts[provider] = (counts[provider] or 0) + 1 end
    end
    for _, a in ipairs(links) do
        local provider, id = object(a).provider, object(a).id
        if type(provider) == "string" and type(id) == "string" then
            local name = plan_name(a.alias) or provider_name(provider)
            local off = muted(s, provider)
            if panel == "edit" and editing == id then
                return section(name, provider_name(provider) .. " · 修改后自动保存", { back() }, {
                    prefs.text { id = "alias-" .. id, label = "显示名称", value = name,
                        on_change = function(v)
                            if plan_name(v) then update(id, "alias", v)
                            else feedback = "名称不能为空或过长，请换一个短名称。"; ctx.session:set {} end
                        end },
                    prefs.toggle { label = "置顶显示", value = a.pinned == true,
                        on_change = function(on) update(id, "pinned", on) end },
                    prefs.confirm { label = "解除关联", title = "解除 " .. name .. " 的关联？",
                        message = "将从灵动岛移除这个账号，Magpie 中的登录不受影响。",
                        on_click = function() update(id) end },
                })
            end
            if off then paused = paused + 1 end
            local active = online and not off and a.enabled
            if active then enabled = enabled + 1 end
            local row = rows["cache-" .. id]
            local suffix = counts[provider] > 1 and row and row.suffix or ""
            local value = not online and "同步已暂停" or off and "平台已暂停" or not a.enabled and "已隐藏"
                or row and preview_value(row.data, row.error) or batch and "读取中…" or "等待读取"
            local badges = {}
            if a.pinned then badges[1] = prefs.badge { text = "置顶", tone = "accent" } end
            items[#items + 1] = prefs.entity_item { id = id, title = name .. suffix, subtitle = value, badges = badges,
                status_tone = active and row and row.error and "warning" or "neutral",
                enabled = a.enabled == true, on_edit = function() show("edit", id) end,
                on_toggle = function(on) update(id, "enabled", on) end }
        end
    end

    local function find()
        if discovery or not online then return end
        panel, feedback = "add", nil
        discover()
        ctx.session:set {}
    end
    local manage = prefs.action { label = "连接与平台", on_click = function() show("manage") end }
    local list = { prefs.setting { key = "magpie" } }
    if not online then
        return section("Magpie 账号", not s.sync and "请先在 AI 额度页启用同步。" or "开启后从本机读取额度，已关联账号会保留。",
            { manage }, list)
    end
    if #items > 0 and panel ~= "add" then
        local hint = "已开启同步 " .. enabled .. " / " .. #items .. " 个账号"
        if paused > 0 then hint = hint .. "    " .. paused .. " 个账号随平台暂停" end
        if not s.automatic then hint = hint .. "    请在 AI 额度页手动刷新" end
        list[#list + 1] = prefs.collection { id = "linked", items = items }
        return section("Magpie 账号", hint, {
            prefs.action { label = "添加账号", on_click = find, disabled = batch ~= nil }, manage,
        }, list)
    end

    local ready, available, other = {}, {}, {}
    for i, a in ipairs(candidates or {}) do
        local target = a.ready and available or other
        if a.ready then ready[#ready + 1] = a end
        target[#target + 1] = prefs.entity_item { id = "found-" .. i, title = a.label, subtitle = a.value,
            enabled = false, on_toggle = function(on) if on then connect({ a }) end end }
    end
    if #items > 0 then list = {} end
    local actions = { #items > 0 and back() or manage,
        prefs.action { label = "读取账号", on_click = find, loading = discovery ~= nil, disabled = batch ~= nil } }
    if #ready > 0 then
        list[#list + 1] = prefs.action { label = "一键显示可用账号（" .. #ready .. "）", style = "primary",
            on_click = function() connect(ready) end }
        list[#list + 1] = prefs.collection { id = "available", items = available }
    end
    if #other > 0 then
        list[#list + 1] = prefs.section { title = "暂时没有新读数",
            children = { prefs.collection { id = "unavailable", items = other } } }
    end
    local hint = discovery and "正在读取本机账号…" or notice or "点读取账号查看本机缓存，选择要显示的账号。"
    if notice == "Magpie 离线" then hint = "无法连接 Magpie，请检查运行状态及端口后重新读取。" end
    return section("添加 Magpie 账号", hint, actions, list)
end

local mount = f.page {
    close = function()
        signin_stop()
        doubao_login_close()
        clear_discovery()
        panel, editing, feedback = nil, nil, nil
        session = nil
        if not presentation then stop(); publish() end
    end,
    tabs = { { id = "quota", title = "AI 额度", children = {
        function(ctx)
            local items, found = { prefs.setting { key = "sync" }, prefs.setting { key = "automatic" },
                prefs.setting { key = "background_cli" } }, {}
            local _, _, blocked = targets(ctx.settings)
            for _, id in ipairs(native) do
                items[#items + 1] = prefs.setting { key = id }
                if ctx.settings[id] then found[#found + 1] = sources[id].name .. " " .. (blocked[id] or status(id)) end
                if id == "workbuddy" and (signed or ctx.settings[id] and not blocked[id]) then
                    items[#items + 1] = workbuddy_login(ctx.settings.sync and ctx.settings[id] and not blocked[id])
                end
            end
            return prefs.section { title = "同步与本机订阅", description = table.concat(found, "   "),
                actions = { prefs.action { label = "刷新", icon = "Refresh", loading = batch ~= nil,
                    disabled = not ctx.settings.sync, on_click = manual } },
                children = items }
        end,
        accounts,
        function() return doubao_login_panel() end,
        function()
            local list = { prefs.setting { key = "environment" } }
            for _, id in ipairs(wallets) do
                if island.settings.environment then list[#list + 1] = prefs.setting { key = "env_" .. id } end
                if rows[id] and rows[id].environment then
                    list[#list + 1] = prefs.key_value { label = sources[id].name, value = status(id) }
                end
            end
            return prefs.section { title = "环境变量", children = list }
        end,
    } }, { id = "cache", title = "Magpie", children = { cache_settings } },
    { id = "display", title = "额度显示", children = {
        prefs.settings_section { title = "剩余额度阈值", keys = { "quota_warning", "quota_critical" } },
        prefs.settings_section { title = "额度颜色", keys = {
            "quota_color", "quota_weekly_color", "quota_warning_color", "quota_critical_color",
        } },
    } } },
}

island.preferences { mount = function(ctx)
    -- 从托盘直接打开设置时可能还没有呈现过胶囊。
    session, doubao_ctx = ctx.session, ctx
    signed = workbuddy_parts(secret(workbuddy_slot)) ~= nil
    schedule()
    first_discovery()
    -- 只替换密钥时槽名不变，宿主会合并相同的 settings。提交成功后立即清掉旧账号的余额。
    local commit = ctx.config.commit
    ctx.config.commit = function(draft)
        local before = ctx.settings.wallets
        for _, a in ipairs(object(draft.settings.wallets)) do
            if object(sources[a.platform]).direct then
                local existing = false
                for _, old in ipairs(before) do if a.id == old.id then existing = true end end
                if not existing then a.enabled = false end
            end
        end
        commit(draft)
        for _, a in ipairs(before) do
            if draft.secrets and draft.secrets[a.key] then
                rows[account_id(a)] = nil
                return apply_settings()
            end
        end
    end
    return mount(ctx)
end }

island.preview(function(request)
    if request.kind ~= "activity" or request.channel ~= "usage" then return end
    local now = os.time { year = 2026, month = 12, day = 16, hour = 14, min = 32, sec = 0 }
    local function sample_plan(id, plan, expiry, short, weekly, model)
        local a = { label = "5 小时", left = short, reset = now + (id == "codex" and 7052 or 12780), model = model }
        local b = { label = "周限额", left = weekly, reset = now + (id == "codex" and 201600 or 398580), model = model }
        return { id = id, data = { plan = plan, expiry = expiry, main = {a,b}, windows = {a,b}, low = a.left < b.left and a or b } }
    end
    local sample = {
        codex = sample_plan("codex", "Plus", "2027-01-09 16:00", 0.76, 0.09),
        claude = sample_plan("claude", "Max 5x", nil, 0.56, 0.82),
        agy = sample_plan("agy", nil, nil, 0.28, 0.74, "Gemini"),
        traecn = { id = "traecn", data = trae_usage("traecn", {
            user_entitlement_pack_list = { { product_type = 4 } }, total_balance = 720, total_quota = 1000,
            credit_category_summaries = { { earliest_expire_time_ms = (now + 19 * 86400) * 1000 } },
        }) },
        deepseek = { id = "deepseek", data = { { value = "¥128.36", detail = "现金 ¥100.00   赠金 ¥28.36" } } },
    }
    return { view = view { rows = sample, summary = subscriptions(sample), now = now, stamp = "14:32", page = "agy" }, accent = aqua }
end)

act = island.activity { id = "usage", channel = "usage", accent = aqua, view = view,
    state = { rows = rows, summary = subscriptions(rows), page = quota.page() } }
island.on("presentation", function(id, mode)
    if id ~= "usage" or mode == presentation then return end
    local expanded = presentation == "expanded"
    presentation = mode
    if not mode and not session then stop() end
    if expanded or mode == "expanded" or not mode then publish() end
    if mode then schedule() end
end)
-- 宿主每次回推都会重建账号数组。只调整配色或拖动阈值时就地重绘，避免反复启动 CLI 和网络请求。
local function same(a, b)
    if a == b then return true end
    if type(a) ~= "table" or type(b) ~= "table" then return false end
    for k, v in pairs(a) do if not same(v, b[k]) then return false end end
    for k in pairs(b) do if a[k] == nil then return false end end
    return true
end
local previous = island.settings
island.on("settings", function(settings)
    local old = previous
    previous = settings
    for k, v in pairs(settings) do
        if not k:match("^quota_") and not same(v, old[k]) then return apply_settings() end
    end
    act:set {}
end)
island.on("unload", function() signin_stop(); doubao_login_close(); clear_discovery(); stop() end)
