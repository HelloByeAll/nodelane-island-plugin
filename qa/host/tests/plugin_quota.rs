//! 在真实宿主中回放 CLI、余额接口、翻页和偏好操作，不访问本机账号。
#[path = "common/activity.rs"]
mod activity;
#[path = "common/appdata.rs"]
mod appdata;
#[path = "common/cdylib.rs"]
mod cdylib;
#[path = "common/prefs.rs"]
mod prefs;
#[path = "common/preview.rs"]
mod preview;
#[allow(dead_code, reason = "复用插件夹具和有界接收")]
#[path = "runtime/support.rs"]
mod support;

use activity::{button, change, click, expanded, present, step, view_after};
use island_core::{
    Stage,
    activity::{ActivityId, ActivitySnapshot, HostCommand, Presentation},
    geometry::Viewport,
    layout::{self, CompactKind, Identity, Layout, Monospace, NodeId, Paint},
    prefs::{PrefsNode, SettingValue},
    stage::{Gesture, Input, NavigationKey},
    view::{Color, Rect, Size, ViewKind},
};
use island_script::{PluginHost, UnloadResult};
use prefs::page;
use std::{
    fs,
    path::PathBuf,
    sync::{LazyLock, Mutex, MutexGuard},
    time::Duration,
};
use support::{Fixture, next};

const HTTP: &str = r#"
local native = require "island.quota"
assert(native.start("unknown") == nil and native.start("trae") == nil)
assert(native.tokens("unknown") == nil)
local jobs, polls, pending, timer, tick = {}, {}, {}
local time, now = os.time, 1800000000 - 3601
os.time = function(t) if t then return time(t) end return now end
native.codex_token = function() return nil, "missing" end
native.claude_token = function() return "login", "Max 5x" end
assert(type(native.kiro_token) == "function")
native.kiro_token = function() return nil, "missing" end
native.trae_token = function() return nil, "missing" end
-- 只回放授权和代理，不读取真实登录、凭据或代理设置，也不打开浏览器。
assert(native.open_url("https://example.invalid/") == nil)
local proxy, wb_timer, opened, fail_write = "", nil, false, false
native.system_proxy = function() return proxy end
native.dsh_token = function() return "grant", "" end
native.open_url = function(url)
    assert(url == "https://www.workbuddy.cn/login?platform=brimdeck&state=mock")
    opened = true
    return 1
end
local function job(id, body)
    assert(not jobs[id])
    jobs[id] = true
    return { poll = function() jobs[id] = nil; return body end, cancel = function() jobs[id] = nil end }
end
native.start = function(id)
    if id == "trae" then return nil, "invalid" end
    if not island.settings.codex then
        -- 只剩其他模型的额度时，旧 Gemini 卡不能继续占位。
        local gemini = now < 1800000000 and [[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.7,"reset_time":"2027-01-15T08:00:00Z"},]] or ""
        return job(id, [[{"status":"SUCCESS","groups":[{"buckets":[]] .. gemini .. [[{"id":"3p-5h","window":"5h","remaining_fraction":0.3}]}]}]])
    end
    if not island.settings.claude then
        if id == "agy" then return job(id, [[{"status":"ERROR"}]]) end
        return job(id, [[{"rateLimits":{"planType":"free","primary":{"usedPercent":70,"windowDurationMins":10080,"resetsAt":1800000000}}}]])
    end
    return job(id, id == "codex" and [[{"subscriptionExpiresAt":"2027-02-15T16:00:00Z","rateLimitsByLimitId":{"codex":{"planType":"plus","primary":{"usedPercent":9,"windowDurationMins":300,"resetsAt":1800000000},"secondary":{"usedPercent":70,"windowDurationMins":10080,"resetsAt":1800200000}}}}]]
        or [[{"status":"SUCCESS","command":{"data":{"groups":[
            {"buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":0.25},{"id":"3p-5h","window":"5h","remaining_fraction":0.64}]},
            {"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.93,"reset_time":"2027-01-15T08:00:00Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":1}]}
        ]}}}]])
end
native.tokens = function(id)
    assert(id == "codex" or id == "claude" or id == "agy")
    return job("tokens:" .. id, [[{"total":1245300,"input":1200000,"output":45300}]])
end
island.every = function(ms, fn)
    if ms == 1000 then
        assert(not tick)
        tick = fn
        return {cancel = function() tick = nil end}
    end
    assert(ms == 200)
    polls[fn] = true
    return {cancel = function() polls[fn] = nil end}
end
island.after = function(ms, fn)
    if ms == 2000 then
        assert(not wb_timer)
        wb_timer = fn
        return {cancel = function() wb_timer = nil end}
    end
    assert(not timer and ms > 0 and ms <= 300000)
    timer = fn
    return {cancel = function() timer = nil end}
end
os.getenv = function(k) if k == "MIMO_API_KEY" then return "mimo" end end
island.secrets.has = function() return true end
local saved = {}
island.secrets.get = function(slot)
    if slot == "member" or slot == "free" then return "sessionid=" .. slot end
    if slot:match("^workbuddy%.") then return saved[slot] end
    if slot:match("^magpie%.") then return slot:sub(8) end
    return slot:match("^forms%.") and "deepseek" or slot
end
island.secrets.set = function(slot, value)
    -- 模拟分片已写完、最后切换索引时失败。
    assert(#value <= 2560 and not (fail_write and slot == "workbuddy.session"))
    saved[slot] = value
end
island.secrets.list = function()
    local slots = {}
    for slot in pairs(saved) do slots[#slots + 1] = slot end
    return slots
end
island.secrets.delete = function(slot) saved[slot] = nil end
local wb = "https://www.workbuddy.cn"
local expected = {
    ["https://www.doubao.com/alice/commerce/sale/subscription/quota/summary/?aid=1044603"] = "doubao",
    ["https://www.doubao.com/alice/commerce/sale/subscription/overview?aid=1044603"] = "grants",
    ["https://www.doubao.com/alice/commerce/sale/subscription/quota_balance/detail/?aid=1044603"] = "detail",
    ["https://q.eu-central-1.amazonaws.com/"] = "kiro",
    ["https://codewhisperer.us-east-1.amazonaws.com/"] = "kiro-us",
    ["https://chatgpt.com/backend-api/wham/usage"] = "desktop",
    ["https://api.anthropic.com/api/oauth/usage"] = "login",
    ["https://api.deepseek.com/user/balance"] = "deepseek",
    ["https://api.moonshot.cn/v1/users/me/balance"] = "kimi",
    ["https://api.stepfun.com/v1/accounts"] = "stepfun",
    ["https://api.xiaomimimo.com/v1/platform/balance"] = "mimo",
    ["https://token-plan-cn.xiaomimimo.com/v1/platform/token_plan"] = "tp-test",
    ["https://open.bigmodel.cn/api/monitor/usage/quota/limit"] = "glm",
    ["https://api.minimax.cn/v1/token_plan/remains"] = "minimax",
    ["https://api.trae.cn/trae/api/v2/pay/ide_user_ent_usage"] = "traecn",
    ["https://api-sg-central.trae.ai/trae/api/v1/pay/ide_user_ent_usage"] = "traeintl",
    ["https://platform.deepseek.com/api/v0/users/get_user_summary"] = "summary",
    [wb .. "/v2/plugin/auth/state?platform=brimdeck"] = "state",
    [wb .. "/v2/plugin/auth/token?state=mock"] = "wb_token",
    [wb .. "/v2/plugin/accounts"] = "wb_accounts",
    [wb .. "/v2/plugin/auth/token/refresh"] = "renew",
    [wb .. "/billing/meter/get-user-resource-summary"] = "billing",
    [wb .. "/billing/meter/get-user-resource-paid-packages"] = "wb_packages",
}
island.on("step", function(mode)
    if mode == "idle" then
        assert(not next(jobs) and not next(polls) and not next(pending) and not timer and not tick and not wb_timer)
    elseif mode == "doubao" or mode == "doubao_cancel" then
        pending.free({status=200,body=[[{"code":0,"data":{"window_limit_section":{"window_limit_groups":[]}}}]]})
        assert(pending.grants)
        if mode == "doubao" then
            pending.grants({status=200,body=[[{"code":0,"data":{"incentive_quota_entitlements":[
                {"total_amount":"1,600","used_amount":"800","end_time":1800000000000},
                {"total_amount":"300","used_amount":"99","end_time":1700000000000},
                {"total_amount":"2,0010","used_amount":"1"}]}}]]})
            pending.member({status=200,body=[[{"code":0,"data":{"current_subscription":{"display":{"short_name":"标准版"}},
                "window_limit_section":{"window_limit_groups":[{"window_limits":[false,
                    {"window_type":4,"total_amount":"9,000","used_amount":"449","used_percent":4,"end_time":1800000000000}]}]},
                "enterprise_window_limit_section":{"window_limit_groups":[{"window_limits":[
                    {"window_type":4,"total_amount":"1,000","used_amount":"500"}]}]},
                "incentive_quota_section":{"window_limit_groups":[{"window_limits":[
                    {"window_type":3,"total_amount":"100","used_amount":"95","end_time":1800000100000}]}]}}}]]})
            -- 明细不可用时仍保留会员汇总和免费账号的赠额。
            pending.detailmember({status=503,body="unavailable"})
            pending.detailfree({status=200,body=[[{"code":0,"data":{"groups":[]}}]]})
            assert(not next(pending))
        end
    elseif mode == "doubao_detail" then
        pending.member({status=200,body=[[{"code":0,"data":{"window_limit_section":{"window_limit_groups":[
            {"window_limits":[{"window_type":4,"used_percent":25}]}]}}}]]})
        pending.detailmember({status=200,body=[[{"code":0,"data":{"total_remaining_amount":99999,"groups":[
            {"category":1,"items":[{"display_name":"会员","total_amount":"2,000","used_amount":"500","time_type":1,"end_time":1800000000000}]},
            {"category":2,"items":[{"display_name":"视频","total_amount":50,"used_amount":30}]},
            {"category":3,"items":[{"display_name":"已过期","total_amount":50,"used_amount":0,"time_type":2,"end_time":1700000000000},
                {"display_name":"活动","total_amount":100,"used_amount":75,"time_type":2,"end_time":1800000000000}]}
        ]}}]]})
        assert(not next(pending))
    elseif mode == "doubao_expired" then
        pending.member({status=200,body=[[{"code":710012001,"msg":"private-response"}]]})
        pending.free({status=200,body=[[{"code":0,"data":{"window_limit_section":{"window_limit_groups":[
            {"window_limits":[{"window_type":1,"used_percent":30},{"window_type":2,"used_percent":75}]}]}}}]]})
        pending.detailfree(nil, "timeout")
        assert(not next(pending))
    elseif mode == "doubao_cache" then
        assert(not pending.member and not pending.free)
        pending.cache({status=200,body=[[{"object":"list","data":[{"provider":"doubao-work","pin":"cached",
            "windows":[{"name":"本月","remaining":80,"amount":20,"limit":100,"unit":"额度"},
                {"name":"活动赠送额度","remaining":6,"amount":94,"limit":100,"unit":"额度","resetsAt":"2027-01-16T08:00:00Z"}]}]}]]})
    elseif mode == "kiro_login" then
        native.kiro_token = function() return "kiro", "arn:aws:codewhisperer:eu-central-1:123456789012:profile/mock", "IDE" end
    elseif mode == "kiro" then
        pending.kiro({status=200,body=[[{"subscriptionInfo":{"subscriptionTitle":"KIRO PRO"},"nextDateReset":1800000000,
            "usageBreakdownList":[{"resourceType":"OTHER","currentUsage":1,"usageLimit":2},
            {"resourceType":"CREDIT","currentUsage":1,"currentUsageWithPrecision":12.5,"usageLimitWithPrecision":50,
             "freeTrialInfo":{"freeTrialStatus":"ACTIVE","usageLimit":20,"currentUsage":3,"freeTrialExpiry":1800001000},
             "bonuses":[{"status":"ACTIVE","usageLimit":40,"currentUsage":2,"expiresAt":1800002000},
                        {"status":"ACTIVE","usageLimit":10,"currentUsage":5,"expiresAt":1700000000}]}]}]]})
        native.kiro_token = function() return "kiro", "", "CLI" end
    elseif mode == "kiro_expired" then
        pending["kiro-us"]({status=403,body="private-response"})
    elseif mode == "kiro_recovered" then
        pending["kiro-us"]({status=200,body=[[{"usageBreakdownList":[{"resourceType":"CREDIT","currentUsage":52,"usageLimit":50}]}]]})
    elseif mode == "multi" or mode == "paused" or mode == "one_failed" then
        for i = 5, 1, -1 do
            local key = "deepseek" .. i
            if mode == "paused" and i == 1 then assert(not pending[key])
            elseif mode == "one_failed" and i == 2 then pending[key]({status=401})
            else pending[key]({status=200,body='{"balance_infos":[{"currency":"CNY","total_balance":' .. i .. '}]}'}) end
        end
        pending.glm2({status=200,body=[[{"data":{"limits":[{"type":"TOKENS_LIMIT","percentage":60}]}}]]})
        pending.glm({status=200,body=[[{"data":{"limits":[{"type":"TOKENS_LIMIT","percentage":26}]}}]]})
        assert(not next(pending))
    elseif mode == "recolor" then
        -- 调色不重启查询，也不取消已排定的刷新。
        assert(not jobs.codex and not next(pending) and timer and tick)
    elseif mode == "trae_token" then
        native.trae_token = function() return "trae-token" end
    elseif mode == "trae" then
        assert(not next(jobs) and pending.trae)
        pending.trae({status=200,body=[[{"is_credits_billing":true,"user_entitlement_pack_list":[
            {"product_type":4,"entitlement_base_info":{"product_type":4,"quota":{"credits_limit":100}},
             "usage":{"credits_amount":25}}
        ],"credit_category_summaries":[{"earliest_expire_time_ms":1800000000000}],
        "total_balance":75,"total_quota":100}]]})
        assert(not next(pending))
    elseif mode == "regions" or mode == "regional_cache" then
        assert(not next(jobs))
        if mode == "regions" then
            pending.traecn({status=200,body=[[{"user_entitlement_pack_list":[{"product_type":0},{"product_type":4}],
                "credit_category_summaries":[{"earliest_expire_time_ms":1800000000000}],
                "total_balance":75,"total_quota":100}]]})
        else
            assert(not pending.traecn)
            local accounts = {}
            for i = 1, 6 do
                accounts[i] = ([[{"provider":"trae-cn","pin":"pin%d","windows":[{"name":"Credits","remaining":%d}]}]]):format(i, i)
            end
            pending.cache({status=200,body='{"object":"list","data":[' .. table.concat(accounts, ",") .. ']}'})
        end
        pending.traeintl({status=200,body=[[{"user_entitlement_pack_list":[
            {"entitlement_base_info":{"quota":{"basic_usage_limit":20}},"usage":{"basic_usage_amount":10}}]}]]})
        assert(not next(pending))
    elseif mode == "proxy" then
        proxy = "http://127.0.0.1:8888"
    elseif mode == "harness" or mode == "cost_error" then
        pending.proxy(nil, "timeout")
        pending.summary({status=200,body=[[{"code":0,"data":{"biz_code":0,"biz_data":{
            "normal_wallets":[{"currency":"CNY","balance":8.25}],"total_costs":[{"currency":"CNY","amount":12.5}]}}}]]})
        if mode == "cost_error" then
            pending.today({status=429})
        else
            local day = os.date("%Y-%m-%d", now)
            pending.today({status=200,body=([[{"code":0,"data":{"biz_code":0,"biz_data":[
                {"currency":"CNY","days":[{"date":"%s","data":[{"usage":[{"amount":1.25}]},{"usage":[{"amount":2}]}]}]}
            ]}}]]):format(day)})
        end
        assert(not next(pending))
    elseif mode == "wrong_state" then
        pending.state({status=200,body=[[{"code":0,"data":{"state":"mock","authUrl":"https://www.workbuddy.cn/login?state=mock-extra"}}]]})
        assert(not opened and not wb_timer)
    elseif mode == "authorize" or mode == "wait" then
        pending.state({status=200,body=[[{"code":0,"data":{"state":"mock","authUrl":"https://www.workbuddy.cn/login?platform=brimdeck&state=mock"}}]]})
        assert(opened and wb_timer)
        if mode == "authorize" then
            local poll = wb_timer
            wb_timer = nil
            poll()
            pending.wb_token({status=200,body=([[{"code":0,"data":{"accessToken":"%s","refreshToken":"wb-refresh"}}]]):format(("t"):rep(2700))})
            pending.wb_accounts({status=200,body=[[{"code":0,"data":{"accounts":[{"uid":"person"}]}}]]})
            assert(#island.secrets.list() >= 3 and not next(pending))
        end
    elseif mode == "renew" or mode == "write_error" then
        pending.billing({status=401})
        fail_write = mode == "write_error"
        pending.renew({status=200,body=[[{"code":0,"data":{"accessToken":"wb-new"}}]]})
        fail_write = false
        if mode == "renew" then
            pending.billing({status=200,body=[[{"code":0,"data":{"SubscriptionPackageName":"专业版",
                "SubscriptionPackageCode":"pkg-plan","IsPaidUser":true,
                "CreditGroups":[{"CycleTotalCapacity":200,"CycleRemainCapacity":72}]}}]]})
            assert(pending.wb_packages)
            pending.wb_packages({status=200,body=[[{"code":0,"data":{"Accounts":[
                {"PackageCode":"pkg-plan","CycleEndTime":"2027-01-15 08:00:00","DeductionEndTime":1800000000000}
            ]}}]]})
        else
            assert(#island.secrets.list() == 3)
        end
        assert(not next(pending))
    elseif mode == "expiry_string" or mode == "expiry_error" then
        local code = [[{"code":0,"data":{"SubscriptionPackageName":"专业版",
            "SubscriptionPackageCode":"pkg-plan","IsPaidUser":true,
            "CreditGroups":[{"CycleTotalCapacity":200,"CycleRemainCapacity":72}]}}]]
        pending.billing({status=200,body=code})
        assert(pending.wb_packages)
        if mode == "expiry_string" then
            pending.wb_packages({status=200,body=[[{"code":0,"data":{"Accounts":[
                {"PackageCode":"other","DeductionEndTime":1900000000000},
                {"PackageCode":"pkg-plan","CycleEndTime":"2027-02-15 08:00:00"}
            ]}}]]})
        else
            pending.wb_packages({status=500})
        end
        assert(not next(pending))
    elseif mode == "logged_out" then
        assert(not next(saved) and not next(pending) and not wb_timer)
    elseif mode == "domestic" then
        pending["tp-test"]({status=200, body=[[{"object":"token_plan","quota":{"total_credits":200,"remaining_credits":130},"period":{"end_at":"2027-02-15 08:00:00"}}]]})
        pending.glm({status=200, body=[[{"data":{"limits":[{"type":"TOKENS_LIMIT","percentage":26}]}}]]})
        pending.minimax({status=200, body=[[{"model_remains":[{"current_interval_total_count":100,"current_interval_usage_count":75,"current_interval_remaining_percent":25}]}]]})
        assert(not next(pending))
    elseif mode == "unread" then
        pending.cache({status=200, body=[[{"object":"list","data":[
            {"provider":"antigravity","pin":"first","windows":[{"name":"5 hours","remaining":100,"notReadSince":"2027-01-15T08:00:00Z"}]}
        ]}]]})
        assert(not next(jobs))
    elseif mode == "discover" then
        assert(not next(jobs))
        pending.cache({status=200, body=[[{"object":"list","data":[
            {"provider":"workbuddy","pin":"private-one","windows":[
                {"name":"Total credits","unit":"credits","limit":200,"amount":60,"remaining":70}]},
            {"provider":"workbuddy","pin":"private-two","windows":[{"name":"Credits","remaining":30}]},
            {"provider":"trae-cn","pin":"private-two","windows":[{"name":"Credits","remaining":32}]},
            {"provider":"volcengine","pin":"private-error","error":"offline","windows":[]},
            {"provider":"stepfun-cn","pin":"private-duplicate","kind":"plan","error":"offline","windows":[]},
            {"provider":"stepfun-cn","pin":"private-duplicate","kind":"balance","balance":"¥8.12","windows":[]}
        ]}]]})
    elseif mode == "cards" then
        for fn in pairs(polls) do fn() end
        pending.login({status=200,body=[[{"five_hour":{"utilization":20}}]]})
        pending.deepseek({status=200,body=[[{"balance_infos":[{"currency":"CNY","total_balance":"8.00"}]}]]})
        pending.cache({status=200,body=[[{"object":"list","data":[
            {"provider":"workbuddy","pin":"first","windows":[{"name":"Credits","remaining":70}]},
            {"provider":"cursor","pin":"balance","balance":"¥7.23"},
            {"provider":"workbuddy","pin":"second","windows":[{"name":"Credits","remaining":30}]},
            {"provider":"gemini","pin":"tail","windows":[{"name":"Credits","remaining":25}]}
        ]}]]})
        if pending.trae then
            pending.trae({status=200,body=[[{"is_credits_billing":true,"user_entitlement_pack_list":[
                {"product_type":4,"entitlement_base_info":{"product_type":4,"quota":{"credits_limit":100}}}
            ],"credit_category_summaries":[{"earliest_expire_time_ms":1800000000000}],
            "total_balance":75,"total_quota":100}]]})
        end
        assert(not next(jobs) and not next(pending))
    elseif mode == "cache" then
        assert(not next(jobs))
        pending.cache({status=200, body=[[{"object":"list","data":[
            {"provider":"workbuddy","pin":"first","windows":[
                {"name":"Credits","remaining":80,"aside":true},
                {"name":"Extra credits","remaining":60,"aside":true},
                {"name":"Total credits","unit":"credits","limit":200,"amount":60,"remaining":70}]},
            {"provider":"workbuddy","pin":"second","balance":"¥7.23"},
            {"provider":"workbuddy","pin":"second","windows":[{"name":"Credits","remaining":30}]},
            {"provider":"workbuddy","pin":"off","windows":[{"name":"Credits","remaining":99}]}
        ]}]]})
        assert(not timer and not next(pending))
    elseif mode == "signin" then
        native.codex_token = function() return "desktop", "current", "plus", "2027-02-15T16:00:00Z" end
    elseif pending.desktop and mode ~= "sync" then
        assert(not jobs.codex)
        local reply = pending.desktop
        local retry = mode == "other" or mode == "expired"
        pending.login({status=200, body=[[{"five_hour":{"utilization":20,"resets_at":"2027-02-30T08:00:00Z"}}]]})
        if mode == "offline" then
            local start = native.start
            native.start = function() return nil, "missing" end
            reply(nil, "timeout")
            native.start = start
        elseif mode == "limited" then
            reply({status=429})
        elseif mode == "direct" then
            reply({status=200, body=[[{"account_id":"current","plan_type":"plus","rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":604800,"reset_at":1800000000},"secondary_window":null}}]]})
        else
            assert(retry)
            reply({status=mode == "expired" and 401 or 200, body=[[{"account_id":"other","plan_type":"plus","rate_limit":{"primary_window":{"used_percent":1,"limit_window_seconds":18000}}}]]})
        end
        assert((jobs.codex ~= nil) == retry)
    elseif mode == "tick" or mode == "reset" then
        now = mode == "tick" and now + 1 or 1800000000
        tick()
    elseif mode == "solo" or mode == "tokens" then
        if mode == "tokens" then assert(jobs["tokens:agy"]) else assert(jobs.codex or jobs.agy) end
        for fn in pairs(polls) do fn() end
        assert(timer and not next(jobs) and not next(pending))
    elseif mode == "single" then
        pending.deepseek({status=200,body=[[{"balance_infos":[{"currency":"CNY","total_balance":"8.00","topped_up_balance":"7","granted_balance":"1"}]}]]})
        assert(not next(jobs) and not next(pending))
    elseif mode == "bad" or mode == "ok" or mode == "plans" then
        assert(not jobs["tokens:agy"] and not jobs["tokens:codex"])
        for fn in pairs(polls) do fn() end
        pending.login({status=200,body=[[{"five_hour":{"utilization":0},"seven_day":{"utilization":65,"resets_at":"2027-01-15T10:00:00.000+02:00"}}]]})
        if mode ~= "plans" then
            pending.kimi({status=200,body=[[{"code":0,"status":true,"data":{"available_balance":92,"cash_balance":80,"voucher_balance":12}}]]})
            pending.stepfun({status=200,body=[[{"balance":0,"total_cash_balance":888}]]})
            pending.mimo({status=200,body=[[{"balance_infos":[{"currency":"CNY","cash_balance":25,"total_available":"36.00","frozen_balance":"2.50"}]}]]})
            pending.deepseek({status=mode == "bad" and 401 or 200,body=[[{"balance_infos":[{"currency":"CNY","total_balance":"18.60"},{"currency":"USD","total_balance":2}]}]]})
        end
        assert(timer and not next(pending))
    else
        assert(mode == "sync")
    end
    island.activity { id = "receipt" }
end)
return { request_async = function(opts, callback)
    if opts.url == "http://127.0.0.1:3425/v1/magpie/quotas?kept=1&holds=0" then
        assert(not pending.cache and opts.proxy == "" and not opts.follow_redirects and not opts.headers)
        pending.cache = function(...) pending.cache = nil; callback(...) end
        return function() pending.cache = nil end
    end
    local id = expected[opts.url]
    if opts.url:match("^https://platform%.deepseek%.com/api/v0/usage/cost%?month=%d+&year=%d+$") then id = "today" end
    if id == "traecn" and opts.headers.Authorization == "Cloud-IDE-JWT trae-token" then id = "trae" end
    assert(id and not opts.follow_redirects)
    local auth = opts.headers.Authorization
    if id == "doubao" or id == "grants" or id == "detail" then
        assert(not auth and opts.method == "POST" and opts.headers["Content-Type"] == "application/json")
        assert(opts.body == (id == "grants" and '{"product_line":""}' or '{"product_line":"membership"}'))
        local who = opts.headers.Cookie:match("^sessionid=(%a+)$")
        if id == "detail" then id = id .. who
        elseif id == "doubao" then id = who else assert(who == "free") end
    elseif id == "kiro" or id == "kiro-us" then
        assert(auth == "Bearer kiro" and opts.method == "POST")
        assert(opts.headers["X-Amz-Target"] == "AmazonCodeWhispererService.GetUsageLimits")
        assert(opts.headers["Content-Type"] == "application/x-amz-json-1.0")
        assert(opts.body == (id == "kiro-us" and "{}" or '{"profileArn":"arn:aws:codewhisperer:eu-central-1:123456789012:profile/mock"}'))
    elseif id == "deepseek" and auth:match("^Bearer deepseek%d$") then id = auth:sub(8)
    elseif id == "glm" and auth == "glm2" then id = auth
    elseif id == "trae" or id == "traecn" or id == "traeintl" then
        local expected_auth = id == "trae" and "trae-token" or id
        assert(auth == "Cloud-IDE-JWT " .. expected_auth and opts.method == "POST")
        assert(opts.headers["Content-Type"] == "application/json")
        assert(opts.headers["X-User-Region"] == (id ~= "traeintl" and "CN" or nil))
        assert(opts.body == (id == "traeintl" and '{"require_usage":true}' or '{"require_usage":true,"req_source":1}'))
    elseif id == "summary" or id == "today" then
        assert(not auth and opts.headers["x-dsh-auth-token"] == "grant")
        if id == "summary" and opts.proxy == proxy then id = "proxy"
        elseif id == "summary" then assert(opts.proxy == "") end
    elseif id == "state" or id == "wb_token" then assert(not auth)
    elseif id == "wb_accounts" then assert(auth == "Bearer " .. ("t"):rep(2700))
    elseif id == "billing" or id == "wb_packages" then
        assert(opts.headers["X-User-Id"] == "person" and (auth == "Bearer " .. ("t"):rep(2700) or auth == "Bearer wb-new"))
        if id == "wb_packages" then
            assert(opts.method == "POST" and opts.headers["Content-Type"] == "application/json"
                and opts.body == '{"PageNumber":1,"PageSize":100,"PackageCodes":["pkg-plan"],"Status":[0,3]}')
        end
    elseif id == "renew" then assert(not auth and opts.headers["X-Refresh-Token"] == "wb-refresh")
    else assert(auth == (id == "glm" and id or "Bearer " .. id)) end
    if id == "desktop" then assert(opts.headers["ChatGPT-Account-Id"] == "current") end
    if id == "login" then assert(opts.headers["anthropic-beta"] == "oauth-2025-04-20") end
    assert(not pending[id])
    pending[id] = function(...) pending[id] = nil; callback(...) end
    return function() pending[id] = nil end
end }
"#;

fn fixture(settings: &str) -> (MutexGuard<'static, ()>, Fixture) {
    // 同进程并发加载十多套影子 DLL 会阻塞消息泵超过 2 秒。串行回放，保留宿主看门狗检查。
    static REPLAY: Mutex<()> = Mutex::new(());
    let guard = REPLAY.lock().unwrap_or_else(|e| e.into_inner());
    const LIBS: [&str; 2] = ["json", "quota"];
    static DLL: LazyLock<PathBuf> = LazyLock::new(|| cdylib::build(&LIBS, false));
    let f = Fixture::new();
    f.install_with_http("quota", Some(HTTP));
    fs::write(
        f.dir.join("config.toml"),
        format!("[plugins.quota.settings]\n{settings}"),
    )
    .unwrap();
    let root = f.dir.join("plugins");
    fs::create_dir_all(root.join("quota.store/logos")).unwrap();
    for entry in fs::read_dir("../../plugins/quota/assets/logos").unwrap() {
        let entry = entry.unwrap();
        let path = root.join("quota.store/logos").join(entry.file_name());
        fs::copy(entry.path(), path).unwrap();
    }
    fs::copy(
        "../../plugins/quota/assets/icon.png",
        root.join("quota.store/icon.png"),
    )
    .unwrap();
    f.install_modules(&DLL, &LIBS);
    (guard, f)
}

fn activity_id() -> ActivityId {
    ActivityId::new("quota", "usage")
}

fn labels(view: &Layout) -> impl Iterator<Item = (Option<u8>, &str)> {
    view.primitives.iter().filter_map(|p| match &p.paint {
        Paint::Text(t) if p.opacity > 0. => Some((p.page, t.text.content.as_ref())),
        _ => None,
    })
}

fn has(view: &Layout, label: &str) -> bool {
    labels(view).any(|(_, text)| text.contains(label))
}

fn on_page(view: &Layout, page: u8, label: &str) -> bool {
    labels(view).any(|item| item == (Some(page), label))
}

fn rings(view: &Layout, page: Option<u8>) -> usize {
    view.primitives
        .iter()
        .filter(|p| p.page == page && matches!(p.paint, Paint::Ring(_)))
        .count()
}

fn compact(s: &ActivitySnapshot, anchor: Option<&Layout>) -> Layout {
    layout::compact(&s.views, 1280., CompactKind::Single, anchor, &Monospace)
}

#[track_caller]
fn check_anchor(s: &ActivitySnapshot) {
    let full = expanded(s);
    assert!(!compact(s, Some(&full)).has_elements());
    assert!(!layout::minimal(&s.views, Some(&full), &Monospace).has_elements());
    // 只移除胶囊还不够：每个可见图元都要有同类型、同身份的固定落点。
    for item in compact(s, None).primitives {
        assert!(
            full.primitives.iter().any(|p| {
                p.page.is_none()
                    && p.opacity > 0.
                    && p.id == item.id
                    && std::mem::discriminant(&p.paint) == std::mem::discriminant(&item.paint)
            }),
            "未迁移 {:?}",
            item.id
        );
    }
}

// 预排布局包含隐藏页。只点击宿主当前能命中的图元，翻页和展开也走真实事件。
struct Island {
    stage: Stage<Monospace>,
    now: Duration,
}

impl Island {
    fn new(host: &PluginHost, first: Box<ActivitySnapshot>) -> Self {
        let screen = Rect::new(0., 0., 1920., 1080.);
        let mut stage = Stage::new(
            Viewport {
                monitor: screen,
                work: screen,
            },
            false,
            Monospace,
        );
        stage.handle(
            Input::Configure("quota".into(), host.plugins()[0].policy.clone()),
            Duration::ZERO,
        );
        let mut island = Self {
            stage,
            now: Duration::ZERO,
        };
        island.show(first);
        island
    }

    fn show(&mut self, snapshot: Box<ActivitySnapshot>) {
        self.stage
            .handle(Input::Command(HostCommand::Upsert(snapshot)), self.now);
        for _ in 0..40 {
            self.now += Duration::from_millis(35);
            self.stage.advance(0.035, self.now);
        }
    }

    #[track_caller]
    fn sync(&mut self, host: &PluginHost, action: &str) -> Box<ActivitySnapshot> {
        for (id, mode) in self.stage.drain_presentations() {
            assert_eq!(id, activity_id());
            present(host, mode);
        }
        for event in self.stage.drain_events() {
            assert!(host.route(event));
        }
        // 返回和刷新完成若在同一批，只能依赖最后送达的快照。
        let snapshot = step(host, action).expect("缺少额度快照");
        self.show(snapshot.clone());
        snapshot
    }

    #[track_caller]
    fn tap(&mut self, key: &str) {
        let node = NodeId::Stable(Identity::Key(key.into()));
        let mut point = None;
        self.stage.draw_commands(|c| {
            if c.interactive && c.node == &node {
                point = Some(c.rect.midpoint());
            }
        });
        let point = point.unwrap_or_else(|| panic!("当前页无法点击 {key}"));
        self.stage
            .handle(Input::Down(point, Gesture::Left), self.now);
        self.stage.handle(Input::Up(point), self.now);
    }

    #[track_caller]
    fn click(&mut self, host: &PluginHost, key: &str, action: &str) -> Box<ActivitySnapshot> {
        self.tap(key);
        self.sync(host, action)
    }

    fn check_motion(&mut self) {
        self.now += Duration::from_millis(70);
        self.stage.advance(0.07, self.now);
        let mut moving = vec![];
        self.stage.draw_commands(|c| {
            if c.migrating
                && c.opacity > 0.
                && let NodeId::Stable(Identity::Key(k)) = c.node
            {
                moving.push(k.0.as_ref());
            }
        });
        for key in [
            "compact:agy",
            "compact:agy:logo",
            "coin:api-a",
            "amount:api-a",
        ] {
            assert!(moving.contains(&key), "{key} 未随展开体移动：{moving:?}");
        }
    }

    fn wheel(&mut self, host: &PluginHost, delta: i32) {
        let point = self.stage.frame().blobs.last().unwrap().contour.center;
        self.stage.handle(Input::Wheel { point, delta }, self.now);
        self.sync(host, "sync");
    }

    #[track_caller]
    fn check(&self, page: u8, cards: &[&str]) {
        let mut index = None;
        let mut visible = vec![];
        self.stage.draw_commands(|c| {
            if let Paint::PageIndicator { count, .. } = c.paint
                && c.opacity > 0.99
            {
                index = Some((c.progress.unwrap() * f32::from(count - 1)).round() as u8 + 1);
            }
            if c.interactive
                && matches!(c.paint, Paint::Button(_))
                && let NodeId::Stable(Identity::Key(k)) = c.node
                && let Some(id) = k.0.strip_prefix("show:")
            {
                visible.push(id);
            }
        });
        assert_eq!(index, Some(page));
        assert_eq!(visible, cards);
    }
}

#[test]
fn subscriptions_wallets_remember_page_and_cancel() {
    let (_guard, f) = fixture(
        r#"
    wallets = [{ id="a", platform="deepseek", key="deepseek" }, { id="b", platform="kimi", key="kimi" }, { id="c", platform="stepfun", key="stepfun" }]
    "#,
    );
    if !appdata::isolated(&f.dir).unwrap() {
        return;
    }
    let mut host = f.start();
    // 预览从入队起只有 300 ms，先等插件加载 DLL 并发布首次状态。
    assert!(matches!(next(&host), HostCommand::Upsert(_)));
    preview::check(&host, "quota", "usage", "Codex");
    step(&host, "idle");
    present(&host, Some(Presentation::Expanded));
    let first = step(&host, "ok").unwrap();
    check_anchor(&first);
    let view = expanded(&first);
    for (page, expected) in [
        (0, &["Plus", "Max 5x", "91%", "30%", "100%", "35%"][..]),
        (
            1,
            &[
                "Antigravity",
                "5 小时 · Gemini",
                "周限额 · Gemini",
                "100%",
                "无需重置",
                "93%",
            ],
        ),
        (2, &["¥18.60", "$2.00", "¥92.00", "¥0.00", "¥33.50"]),
    ] {
        for value in expected {
            assert!(on_page(&view, page, value), "第 {page} 页缺少 {value}");
        }
    }
    // 首屏只放两个订阅，第三个使用独立宽卡，钱包没有额度环。
    assert_eq!([0, 1, 2].map(|i| rings(&view, Some(i))), [4, 2, 0]);
    assert!(has(&view, "到期 2027-02-"));
    assert!(!has(&view, "AI 额度") && !has(&view, "未提供"));
    assert!(!has(&view, "重置时间未知"));
    assert!(!on_page(&view, 1, "25%") && !on_page(&view, 1, "64%"));
    assert!(compact(&first, None).primitives.iter().any(|p| {
        p.id == NodeId::Stable(Identity::Key("compact:agy".into()))
            && matches!(p.paint, Paint::Ring(r) if r.value == 0.93)
    }));
    // Unix 秒和两种时区的 ISO 时间都指向同一秒，倒计时变化无需重查。
    for (v, label) in [
        (&view, "1:00:01 后重置"),
        (&view_after(&host, "tick"), "1:00:00 后重置"),
    ] {
        assert_eq!(labels(v).filter(|(_, text)| *text == label).count(), 3);
    }
    let pager = first.views.expanded.bottom.as_ref().unwrap();
    let ViewKind::Pager { open_from, .. } = &pager.kind else {
        panic!()
    };
    // 恢复钱包、从详情返回和重新展开只能改首显位置，不能把目标页移到首位。
    let check_pages = |s: &ActivitySnapshot, expected: u8| {
        let ViewKind::Pager {
            pages,
            initial_page,
            ..
        } = &s.views.expanded.bottom.as_ref().unwrap().kind
        else {
            panic!()
        };
        assert_eq!(*initial_page, expected);
        assert_eq!(
            pages
                .iter()
                .map(|page| page.common.key.as_ref().unwrap().0.as_ref())
                .collect::<Vec<_>>(),
            ["overview", "agy", "wallets"]
        );
    };
    check_pages(&first, 0);
    assert_eq!(open_from[&"compact:agy".into()].0.as_ref(), "agy");
    assert_eq!(open_from[&"compact:claude".into()].0.as_ref(), "overview");
    assert_eq!(open_from[&"amount:api-a".into()].0.as_ref(), "wallets");
    let mut island = Island::new(&host, first);
    island.sync(&host, "sync");
    island.tap("compact:agy");
    island.check_motion();
    island.sync(&host, "sync");
    island.check(2, &["agy"]);
    island.wheel(&host, -120);
    island.check(3, &[]);
    island.stage.handle(Input::OutsideDown, island.now);
    island.check_motion();
    check_pages(&island.sync(&host, "sync"), 2);
    check_pages(&island.click(&host, "compact:agy", "sync"), 2);
    island.check(2, &["agy"]);
    let detail = island.click(&host, "show:agy", "tokens");
    let v = expanded(&detail);
    assert!(!compact(&detail, Some(&v)).has_elements());
    for expected in [
        "Antigravity",
        "Gemini · 周限额",
        "Claude/GPT · 5 小时",
        "64%",
        "25%",
        "93%",
        "无需重置",
        "重置时间未知",
        "1.25M",
        "输入 1.2M  ·  输出 45.3K",
    ] {
        assert!(has(&v, expected), "详情缺少 {expected}");
    }
    assert!(!has(&v, "¥18.60") && !has(&v, "到期") && !has(&v, "套餐"));
    let back = button(&v, "返回订阅");
    let tokens = v
        .primitives
        .iter()
        .find(|p| matches!(&p.paint, Paint::Text(t) if t.text.content.contains("本机累计 Token")))
        .unwrap();
    assert_eq!(back.rect.x, tokens.rect.x);
    check_pages(&island.click(&host, "back:agy", "sync"), 1);
    island.check(2, &["agy"]);
    island.stage.handle(Input::OutsideDown, island.now);
    check_pages(&island.sync(&host, "sync"), 2);
    island.stage.handle(Input::BeginNavigation, island.now);
    island
        .stage
        .handle(Input::Key(NavigationKey::Enter), island.now);
    let back = island.sync(&host, "sync");
    check_pages(&back, 2);
    island.check(3, &[]);
    click(&host, &expanded(&back), "刷新额度与余额");
    let failed = view_after(&host, "bad");
    assert!(on_page(&failed, 2, "DeepSeek · 密钥无效") && on_page(&failed, 2, "¥18.60"));
    click(&host, &failed, "刷新额度与余额");
    let recovered = view_after(&host, "ok");
    assert!(!has(&recovered, "密钥无效"));
    click(&host, &recovered, "刷新额度与余额");
    present(&host, None);
    step(&host, "idle");
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
    let mut host = f.start();
    // 重启后在首批数据返回前就展开，也能恢复钱包页。
    present(&host, Some(Presentation::Expanded));
    let initial = step(&host, "ok").unwrap();
    check_pages(&initial, 2);
    click(&host, &expanded(&initial), "刷新额度与余额");
    // 切换设置应取消尚未完成的旧批次。
    change(&mut host, toml::toml! { wallets = [] environment = false });
    let no_wallet = step(&host, "plans").unwrap();
    assert!(matches!(
        no_wallet.views.expanded.bottom.as_ref().unwrap().kind,
        ViewKind::Pager {
            initial_page: 0,
            ..
        }
    ));
    change(&mut host, toml::toml! { agy = false });
    let only_plans = step(&host, "plans").unwrap();
    check_anchor(&only_plans);
    assert!(only_plans.views.expanded.center.is_none());
    assert!(!matches!(
        only_plans.views.expanded.bottom.as_ref().unwrap().kind,
        ViewKind::Pager { .. }
    ));
    assert!(only_plans.views.compact_trailing.is_none());
    click(&host, &expanded(&only_plans), "刷新额度与余额");
    step(&host, "sync");
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn remaining_colors_update_in_place_at_both_thresholds() {
    let (_guard, f) =
        fixture("agy=false\nenvironment=false\nwallets=[{id='a',platform='kimi',enabled=false}]");
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let initial = view_after(&host, "plans");
    assert!(initial.primitives.iter().any(|p| matches!(p.paint,
        Paint::Ring(r) if r.value == 0.30 && r.color == Some(Color::SEMANTIC_WARNING))));
    change(
        &mut host,
        toml::toml! {
            quota_warning = 35
            quota_critical = 30
            quota_color = "#3399FF"
            quota_warning_color = "#FFCC33"
            quota_critical_color = "#FF1166"
        },
    );
    let updated = step(&host, "recolor").unwrap();
    let full = expanded(&updated);
    let small = compact(&updated, None);
    for (value, label, rgb) in [
        (0.30, "30%", 0xFF1166),
        (0.35, "35%", 0xFFCC33),
        (0.91, "91%", 0x3399FF),
    ] {
        let tint = Some(Color::rgb(rgb));
        let ring = |v: &Layout| {
            v.primitives
                .iter()
                .any(|p| matches!(p.paint, Paint::Ring(r) if r.value == value && r.color == tint))
        };
        assert!(ring(&full));
        assert_eq!(ring(&small), value <= 0.35);
        assert!(full.primitives.iter().any(|p| matches!(&p.paint,
            Paint::Text(t) if t.text.content.as_ref() == label && t.text.color == tint)));
    }
    click(&host, &full, "查看 Claude 详情");
    let detail = view_after(&host, "sync");
    assert!(detail.primitives.iter().any(|p| matches!(p.paint,
        Paint::Progress(r) if r.value == 0.35 && r.color == Some(Color::rgb(0xFFCC33)))));
    change(
        &mut host,
        toml::toml! { quota_warning = 30 quota_weekly_color = "#B2E060" },
    );
    let updated = step(&host, "recolor").unwrap();
    let small = compact(&updated, None);
    assert!(small.primitives.iter().any(|p| matches!(p.paint,
        Paint::Ring(r) if r.value == 0.30 && r.color == Some(Color::rgb(0xFF1166)))));
    assert!(small.primitives.iter().any(|p| matches!(p.paint,
        Paint::Ring(r) if r.value == 0.35 && r.color == Some(Color::rgb(0xB2E060)))));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn detail_returns_to_the_account_across_refreshes_and_groups() {
    let (_guard, f) = fixture(
        r#"
environment=false
trae=false
wallets=[{id="d", platform="deepseek", key="deepseek"}]
magpie=true
linked=[
    {id="one", provider="workbuddy", slot="magpie.first", enabled=true},
    {id="b", provider="cursor", slot="magpie.balance", enabled=true},
    {id="two", provider="workbuddy", slot="magpie.second", enabled=true}
]
"#,
    );
    if !appdata::isolated(&f.dir).unwrap() {
        return;
    }
    let mut host = f.start();
    step(&host, "trae_token");
    present(&host, Some(Presentation::Compact));
    let mut island = Island::new(&host, step(&host, "cards").unwrap());
    // 余额文字与图标都能直达订阅，而不是默认页或记忆的钱包。
    island.click(&host, "compact:cache-b", "sync");
    island.check(3, &["cache-b", "cache-two"]);
    island.wheel(&host, -120);
    island.check(4, &[]);
    island.stage.handle(Input::OutsideDown, island.now);
    island.sync(&host, "sync");
    island.click(&host, "compact:cache-b:logo", "sync");
    island.check(3, &["cache-b", "cache-two"]);
    island.stage.handle(Input::OutsideDown, island.now);
    island.sync(&host, "sync");
    island.click(&host, "compact:cache-one", "sync");
    island.check(2, &["agy", "cache-one"]);
    island.click(&host, "show:cache-one", "sync");
    island.click(&host, "refresh", "sync");
    island.click(&host, "back:cache-one", "cards");
    island.check(2, &["agy", "cache-one"]);

    // 同页左卡消失，右卡还在。之后插入 TRAE，原页键仍在但不再包含目标。
    island.click(&host, "show:cache-one", "sync");
    change(&mut host, toml::toml! { agy = false });
    island.sync(&host, "cards");
    island.click(&host, "back:cache-one", "sync");
    island.check(2, &["cache-one", "cache-b"]);
    change(&mut host, toml::toml! { agy = true });
    island.sync(&host, "cards");
    island.check(2, &["agy", "cache-one"]);
    island.click(&host, "show:cache-one", "sync");
    change(&mut host, toml::toml! { trae = true });
    island.sync(&host, "sync");
    island.click(&host, "back:cache-one", "sync");
    island.check(2, &["agy", "cache-one"]);
    island.sync(&host, "cards");
    island.check(3, &["cache-one", "cache-b"]);
    change(&mut host, toml::toml! { trae = false });
    island.sync(&host, "cards");
    island.check(2, &["agy", "cache-one"]);

    // 第六张卡跨到第二组。缓存账号的页键不能写入持久化文件。
    island.wheel(&host, -120);
    island.check(3, &["cache-b", "cache-two"]);
    let memory = std::env::var_os("LOCALAPPDATA").unwrap();
    assert_eq!(
        fs::read_to_string(PathBuf::from(memory).join("Island/state/quota-page")).unwrap(),
        "wallets"
    );
    island.click(&host, "show:cache-two", "sync");
    change(&mut host, toml::toml! { trae = true });
    island.sync(&host, "cards");
    let back = island.click(&host, "back:cache-two", "sync");
    assert!(has(&expanded(&back), "2/2"));
    island.check(1, &["cache-two"]);
    island.wheel(&host, -120);
    island.check(2, &[]);
    island.click(&host, "group", "sync");
    island.check(1, &["codex", "claude"]);

    // 返回后主动向上翻页，迟到的刷新不能再把用户拉回详情来源页。
    island.wheel(&host, -120);
    island.wheel(&host, -120);
    island.click(&host, "show:cache-one", "sync");
    island.click(&host, "refresh", "sync");
    island.click(&host, "back:cache-one", "sync");
    island.wheel(&host, 120);
    island.sync(&host, "cards");
    island.check(2, &["agy", "trae"]);
    // 目标本身下线时结束详情，回到有效的手动记忆页。
    island.click(&host, "show:trae", "sync");
    change(&mut host, toml::toml! { trae = false });
    island.sync(&host, "cards");
    island.check(2, &["agy", "cache-one"]);

    // 第二次查看同一张卡后它才下线，旧分页器不能阻止恢复之前手动选中的钱包。
    island.click(&host, "show:cache-one", "sync");
    island.click(&host, "back:cache-one", "sync");
    island.wheel(&host, -120);
    island.wheel(&host, -120);
    island.check(4, &[]);
    island.stage.handle(Input::OutsideDown, island.now);
    island.sync(&host, "sync");
    island.click(&host, "compact:cache-one", "sync");
    island.click(&host, "show:cache-one", "sync");
    island.click(&host, "refresh", "sync");
    island.click(&host, "back:cache-one", "sync");
    island.check(2, &["agy", "cache-one"]);
    change(&mut host, toml::toml! { muted = ["workbuddy"] });
    island.sync(&host, "cards");
    island.check(3, &[]);
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn remembered_fixed_page_restores_its_group_until_the_group_disappears() {
    let (_guard, f) = fixture(
        r#"
environment=false
trae=true
wallets=[{id="d", platform="deepseek", key="deepseek"}]
magpie=true
linked=[
    {id="one", provider="workbuddy", slot="magpie.first", enabled=true, pinned=true},
    {id="b", provider="cursor", slot="magpie.balance", enabled=true, pinned=true},
    {id="two", provider="workbuddy", slot="magpie.second", enabled=true, pinned=true},
    {id="tail", provider="gemini", slot="magpie.tail", enabled=true}
]
"#,
    );
    if !appdata::isolated(&f.dir).unwrap() {
        return;
    }
    let mut host = f.start();
    step(&host, "trae_token");
    present(&host, Some(Presentation::Compact));
    let mut island = Island::new(&host, step(&host, "cards").unwrap());
    island.click(&host, "compact:agy", "sync");
    island.click(&host, "group", "sync");
    island.check(1, &["trae", "cache-tail"]);
    island.wheel(&host, -120);
    island.wheel(&host, 120);
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
    let mut host = f.start();
    step(&host, "trae_token");
    present(&host, Some(Presentation::Compact));
    let mut island = Island::new(&host, step(&host, "cards").unwrap());
    island.stage.handle(Input::BeginNavigation, island.now);
    island
        .stage
        .handle(Input::Key(NavigationKey::Enter), island.now);
    let reopened = island.sync(&host, "sync");
    assert!(has(&expanded(&reopened), "2/2"));
    island.check(1, &["trae", "cache-tail"]);
    // 记忆的订阅下线时优先留在该组，整个组消失才退回前一组。
    change(&mut host, toml::toml! { trae = false });
    island.sync(&host, "cards");
    island.check(1, &["cache-tail"]);
    change(&mut host, toml::toml! { muted = ["gemini"] });
    island.sync(&host, "cards");
    island.check(1, &["cache-two", "cache-b"]);
    change(&mut host, toml::toml! { trae = true });
    island.sync(&host, "cards");
    island.check(1, &["cache-two", "cache-b"]);
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn trae_cn_desktop_login_ignores_cli_switch_and_explicit_token_takes_precedence() {
    let (_guard, f) = fixture(
        "codex=false\nclaude=false\nagy=false\nenvironment=false\ntrae=true\nbackground_cli=false",
    );
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let initial = view_after(&host, "sync");
    step(&host, "trae_token");
    click(&host, &initial, "刷新额度与余额");
    let local = view_after(&host, "trae");
    for label in ["TRAE CN", "Pro+", "75 / 100 积分", "到期", "75%"] {
        assert!(has(&local, label), "缺少 {label}");
    }
    assert_eq!(rings(&local, None), 1);
    click(&host, &local, "查看 TRAE CN 详情");
    let detail = view_after(&host, "sync");
    assert!(
        has(&detail, "TRAE CN 客户端") && !has(&detail, "查看更多周期") && !has(&detail, "Token")
    );
    click(&host, &detail, "返回订阅");
    change(&mut host, "automatic=false".parse().unwrap());
    step(&host, "idle");
    change(
        &mut host,
        r#"
automatic=true
background_cli=true
wallets=[
    {id="cn", platform="traecn", key="traecn", enabled=true},
    {id="intl", platform="traeintl", key="traeintl", enabled=true}
]
"#
        .parse()
        .unwrap(),
    );
    let v = view_after(&host, "regions");
    let all: Vec<String> = labels(&v).map(|(_, text)| text.to_string()).collect();
    for label in [
        "TRAE CN 令牌",
        "Pro+",
        "75 / 100 积分",
        "到期",
        "TRAE 国际版",
        "$10.00 / $20.00",
        "50%",
    ] {
        assert!(has(&v, label), "缺少 {label}: {all:?}");
    }
    assert!(!has(&v, "TRAE CN 客户端"));
    // 国区改用缓存后依然查询国际版。七张卡分两组，最后一张可独立打开。
    let accounts = (1..=6)
        .map(|i| {
            format!(
                r#"{{id="t{i}", provider="trae-cn", alias="国区{i}", slot="magpie.pin{i}", enabled=true}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    change(
        &mut host,
        format!("magpie=true\nlinked=[{accounts}]").parse().unwrap(),
    );
    let v = view_after(&host, "regional_cache");
    assert!(on_page(&v, 0, "TRAE 国际版") && on_page(&v, 0, "国区1"));
    assert!(on_page(&v, 2, "国区5") && !has(&v, "国区6"));
    click(&host, &v, "下一组账号");
    let v = view_after(&host, "sync");
    assert!(has(&v, "国区6") && has(&v, "6%") && !has(&v, "国区5"));
    click(&host, &v, "查看 国区6 详情");
    assert!(has(&view_after(&host, "sync"), "Magpie 缓存"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn harness_retries_direct_and_keeps_the_balance_when_cost_fails() {
    let (_guard, f) = fixture("codex=false\nclaude=false\nagy=false\nenvironment=false\ndsh=true");
    let mut host = f.start();
    step(&host, "proxy");
    present(&host, Some(Presentation::Expanded));
    let v = view_after(&host, "harness");
    for label in ["DeepSeek Harness", "¥8.25", "¥12.50", "¥3.25"] {
        assert!(has(&v, label), "缺少 {label}");
    }
    assert_eq!(rings(&v, None), 0);
    click(&host, &v, "刷新额度与余额");
    let v = view_after(&host, "cost_error");
    assert!(has(&v, "¥8.25") && has(&v, "¥12.50") && !has(&v, "¥3.25"));
    click(&host, &v, "查看 DeepSeek Harness 详情");
    let detail = view_after(&host, "sync");
    assert!(has(&detail, "现金") && !has(&detail, "Token"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn side_vertical_balance_source_shows_only_its_centered_icon() {
    let (_guard, f) = fixture(
        "codex=false\nclaude=false\nagy=false\ntrae=false\nworkbuddy=false\nenvironment=false\ndsh=true",
    );
    let mut host = f.start();
    step(&host, "proxy");
    present(&host, Some(Presentation::Expanded));
    let snapshot = step(&host, "harness").unwrap();
    check_anchor(&snapshot);
    let vertical = snapshot
        .views
        .compact_vertical
        .as_ref()
        .expect("side vertical view");
    let ViewKind::VStack(column) = &vertical.kind else {
        panic!("vertical compact must be a VStack");
    };
    assert_eq!(column.spacing, 5.);
    assert_eq!(column.children.len(), 1);
    let child = &column.children[0];
    assert_eq!(child.common.key, Some("compact:dsh:logo".into()));
    assert!(
        matches!(&child.kind, ViewKind::Image(image) if image.size == Some(Size::new(18., 18.))),
        "{child:?}"
    );
    // 横排胶囊仍保留余额金额，不能因竖排修复被删掉。
    let compact = compact(&snapshot, None);
    assert!(compact.primitives.iter().any(|p| matches!(
        &p.paint,
        Paint::Text(t) if t.text.content.contains("¥8.25")
    )));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

fn workbuddy_action(session: &island_script::PrefsSession, label: &str) {
    let p = page(session);
    assert!(!format!("{p:?}").contains("wb-refresh"));
    let PrefsNode::Section { children, .. } = p.tabs[0].children[0].content() else {
        panic!()
    };
    for node in children {
        if let PrefsNode::Section {
            title, children, ..
        } = node.content()
            && title == "WorkBuddy 官网登录"
            && let PrefsNode::ActionGroup(actions) = children.last().unwrap().content()
        {
            assert_eq!(actions[0].label, label);
            assert!(session.action(actions[0].on_click.clone(), None));
            return;
        }
    }
    panic!("找不到 WorkBuddy 授权操作");
}

#[test]
fn workbuddy_authorization_renews_atomically_and_logout_erases_manual_readings() {
    let (_guard, f) =
        fixture("codex=false\nclaude=false\nagy=false\nenvironment=false\nautomatic=false");
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let initial = view_after(&host, "sync");
    let session = host.router().open_preferences("quota").unwrap().unwrap();
    workbuddy_action(&session, "登录");
    step(&host, "wrong_state");
    workbuddy_action(&session, "登录");
    step(&host, "authorize");
    click(&host, &initial, "刷新额度与余额");
    let failed = view_after(&host, "write_error");
    assert!(has(&failed, "无法保存登录凭据"));
    // 写入失败没有删除旧登录，下一次刷新仍能续期。
    click(&host, &failed, "刷新额度与余额");
    let v = view_after(&host, "renew");
    assert!(has(&v, "专业版") && has(&v, "72 / 200 积分") && has(&v, "36%") && has(&v, "到期"));
    click(&host, &v, "查看 WorkBuddy 详情");
    let detail = view_after(&host, "sync");
    assert!(has(&detail, "到期 2027-01-"));
    click(&host, &detail, "返回订阅");
    let v = view_after(&host, "sync");
    click(&host, &v, "刷新额度与余额");
    let fallback = view_after(&host, "expiry_string");
    assert!(has(&fallback, "36%") && has(&fallback, "到期"));
    click(&host, &fallback, "查看 WorkBuddy 详情");
    let fallback_detail = view_after(&host, "sync");
    assert!(has(&fallback_detail, "到期 2027-02-"));
    click(&host, &fallback_detail, "返回订阅");
    let fallback = view_after(&host, "sync");
    click(&host, &fallback, "刷新额度与余额");
    let detail_failed = view_after(&host, "expiry_error");
    assert!(has(&detail_failed, "36%") && !has(&detail_failed, "到期"));
    change(
        &mut host,
        r#"
magpie=true
linked=[{id="one", provider="workbuddy", slot="magpie.first", enabled=true}]
"#
        .parse()
        .unwrap(),
    );
    let empty = view_after(&host, "sync");
    click(&host, &empty, "刷新额度与余额");
    let cache = view_after(&host, "cache");
    assert!(has(&cache, "70%") && !has(&cache, "36%"));
    change(&mut host, "linked=[]".parse().unwrap());
    let empty = view_after(&host, "sync");
    click(&host, &empty, "刷新额度与余额");
    // 设置页仍开着，解除最后一个关联后，手动刷新同时触发缓存发现。
    step(&host, "discover");
    assert!(has(&view_after(&host, "renew"), "36%"));
    workbuddy_action(&session, "退出登录");
    assert!(!has(&view_after(&host, "logged_out"), "36%"));
    workbuddy_action(&session, "登录");
    step(&host, "wait");
    change(&mut host, "sync=false".parse().unwrap());
    step(&host, "idle");
    drop(session);
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn first_open_discovers_accounts_and_can_enable_readable_ones_together() {
    let (_guard, f) =
        fixture("codex=false\nclaude=false\nagy=false\nenvironment=false\nmagpie=true");
    let (mut host, rx) = f.start_with_drafts();
    let session = host.router().open_preferences("quota").unwrap().unwrap();
    let _initial = page(&session);
    step(&host, "discover");
    let discovered = page(&session);
    let PrefsNode::Section { children, .. } = discovered.tabs[1].children[0].content() else {
        panic!()
    };
    let labels = format!("{children:?}");
    assert!(labels.contains("140 积分") && labels.contains("30%"));
    assert!(labels.contains("¥8.12"));
    assert!(labels.contains("***one") && labels.contains("***two"));
    assert!(!labels.contains("private-"));
    assert!(rx.try_recv().is_err());
    let PrefsNode::Action(enable) = children[1].content() else {
        panic!()
    };
    assert!(session.action(enable.on_click.clone(), None));
    let saved = page(&session);
    let PrefsNode::Section { children, .. } = saved.tabs[1].children[0].content() else {
        panic!()
    };
    let PrefsNode::Collection { items, .. } = children[1].content() else {
        panic!()
    };
    assert_eq!(items.len(), 4);
    assert!(items[0].on_toggle.is_some());
    assert!(session.action(items[1].on_edit.clone().unwrap(), None));
    let editor = page(&session);
    let PrefsNode::Section { title, actions, .. } = editor.tabs[1].children[0].content() else {
        panic!()
    };
    assert_eq!(title, "WorkBuddy 2");
    assert!(session.action(actions[0].on_click.clone(), None));
    let _accounts = page(&session);
    let draft = rx.try_recv().unwrap();
    let linked = draft.settings["linked"].as_array().unwrap();
    assert_eq!(linked.len(), 4);
    assert!(linked.iter().all(|a| a["enabled"].as_bool() == Some(true)));
    assert_eq!(draft.secrets.len(), 4);
    assert!(!draft.settings.to_string().contains("private-"));
    drop(session);
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn domestic_plans_have_separate_credentials_and_remaining_semantics() {
    let (_guard, f) = fixture(
        r#"
codex=false
claude=false
agy=false
environment=false
wallets=[
  {id="a", platform="mimoplan", key="tp-test", enabled=true},
  {id="b", platform="glm", key="glm", enabled=true},
  {id="c", platform="minimax", key="minimax", enabled=true},
  {id="d", platform="mimo", key="mimo", enabled=false}
]
"#,
    );
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let v = view_after(&host, "domestic");
    for label in ["剩余 130 积分", "65%", "74%", "25%"] {
        assert!(has(&v, label), "缺少 {label}");
    }
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn cache_reset_and_source_pause_never_fall_back_to_cli() {
    let (_guard, f) = fixture(
        r#"
codex=false
claude=false
environment=false
magpie=true
linked=[{id="one", provider="antigravity", slot="magpie.first", enabled=true}]
"#,
    );
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let v = view_after(&host, "unread");
    assert!(has(&v, "重置后未读取") && !has(&v, "100%"));
    change(&mut host, "magpie=false".parse().unwrap());
    present(&host, None);
    step(&host, "idle");
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn manual_cache_is_per_account_and_pausing_cancels_the_batch() {
    let (_guard, f) = fixture(
        r#"
codex=false
claude=false
agy=false
environment=false
automatic=false
magpie=true
linked=[
  {id="one", provider="workbuddy", alias="WB1", slot="magpie.first", enabled=true},
  {id="two", provider="workbuddy", alias="WB2", slot="magpie.second", enabled=true},
  {id="three", provider="workbuddy", alias="WB3", slot="magpie.off", enabled=false}
]
"#,
    );
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let initial = view_after(&host, "sync");
    step(&host, "idle");
    click(&host, &initial, "刷新额度与余额");
    let view = view_after(&host, "cache");
    assert!(has(&view, "剩余 140 积分") && has(&view, "70%") && has(&view, "30%"));
    assert!(has(&view, "¥7.23") && !has(&view, "今日消耗"));
    assert!(!has(&view, "99%") && !has(&view, "80%"));
    click(&host, &view, "查看 WB1 详情");
    let detail = view_after(&host, "sync");
    assert!(has(&detail, "额外积分") && has(&detail, "60%"));
    click(&host, &detail, "刷新额度与余额");
    change(&mut host, "sync=false".parse().unwrap());
    let paused = view_after(&host, "idle");
    assert!(has(&paused, "额度同步已暂停"));
    click(&host, &paused, "刷新额度与余额");
    step(&host, "idle");
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn background_refresh_can_skip_all_cli_launches() {
    let (_guard, f) = fixture("claude=false\nenvironment=false\nbackground_cli=false");
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let view = view_after(&host, "sync");
    assert!(has(&view, "Codex · 需手动刷新"));
    click(&host, &view, "刷新额度与余额");
    assert!(has(&view_after(&host, "solo"), "30%"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn one_weekly_subscription_resets_and_hiding_cancels_details() {
    let (_guard, f) = fixture("claude=false\nenvironment=false");
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let view = view_after(&host, "solo");
    assert!(view.primitives.iter().all(|p| p.page.is_none()));
    assert!(has(&view, "Free") && has(&view, "周限额"));
    assert!(!has(&view, "5 小时") && !has(&view, "Antigravity"));
    assert_eq!(rings(&view, None), 1);
    // 越过重置点只触发一次刷新，服务端还没更新时不能伪造 100% 或不断重试。
    step(&host, "reset");
    let reset = view_after(&host, "solo");
    assert!(has(&reset, "等待重置") && has(&reset, "30%"));
    click(&host, &reset, "查看 Codex 详情");
    assert!(has(&view_after(&host, "sync"), "统计中"));
    present(&host, None);
    assert!(!has(&view_after(&host, "idle"), "Token"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn antigravity_never_fills_missing_gemini_windows_from_other_models() {
    let (_guard, f) = fixture("codex=false\nclaude=false\nenvironment=false");
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let view = view_after(&host, "solo");
    assert!(has(&view, "周限额 · Gemini") && has(&view, "70%"));
    assert!(!has(&view, "5 小时") && !has(&view, "到期"));
    step(&host, "reset");
    let snapshot = step(&host, "solo").unwrap();
    check_anchor(&snapshot);
    let empty = expanded(&snapshot);
    assert!(has(&empty, "尚未检测到订阅"));
    assert!(!has(&empty, "Antigravity"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn codex_desktop_login_survives_a_failed_first_lookup_and_recovers() {
    let (_guard, f) = fixture("agy=false\nenvironment=false");
    let mut host = f.start();
    step(&host, "signin");
    // 未显示胶囊时，直接打开设置也会触发识别。
    let session = host.router().open_preferences("quota").unwrap().unwrap();
    let main = page(&session);
    assert!(main.tabs.iter().any(|tab| tab.title == "额度显示"));
    let PrefsNode::Section { description, .. } = main.tabs[0].children[0].content() else {
        panic!()
    };
    assert!(description.as_ref().unwrap().contains("Codex 正在识别"));
    let failed = view_after(&host, "offline");
    assert!(has(&failed, "Codex") && has(&failed, "查询超时") && has(&failed, "Claude"));
    assert!(has(&failed, "重置时间未知"));
    assert_eq!(rings(&failed, None), 1);
    drop(session);
    present(&host, Some(Presentation::Expanded));
    click(&host, &view_after(&host, "sync"), "刷新额度与余额");
    let v = view_after(&host, "direct");
    for label in ["Plus", "周限额", "88%", "1:00:01 后重置", "到期 2027-02-"] {
        assert!(has(&v, label), "缺少 {label}");
    }
    assert!(!has(&v, "查询超时"));
    // 限流时保留读数，不能再启动 CLI 重试。
    click(&host, &v, "刷新额度与余额");
    let limited = view_after(&host, "limited");
    assert!(has(&limited, "请求过于频繁") && has(&limited, "88%"));
    assert!(limited.primitives.iter().any(|p| matches!(p.paint,
        Paint::Ring(r) if r.value == 0.88 && r.color == Some(Color::TEXT_TERTIARY))));
    // 其他账号的读数不能覆盖当前账号；CLI 接管后，隐藏仍须回收子进程。
    click(&host, &limited, "刷新额度与余额");
    step(&host, "other");
    let rpc = view_after(&host, "solo");
    assert!(has(&rpc, "91%") && !has(&rpc, "99%"));
    click(&host, &rpc, "刷新额度与余额");
    step(&host, "expired");
    present(&host, None);
    step(&host, "idle");
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn doubao_drills_down_into_valid_quota_groups() {
    let (_guard, f) = fixture(
        "codex=false\nclaude=false\nagy=false\nenvironment=false\nwallets=[{id='a',platform='doubao',key='member'}]",
    );
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let cards = view_after(&host, "doubao_detail");
    click(&host, &cards, "查看 豆包 详情");
    let groups = view_after(&host, "sync");
    assert!(has(&groups, "可用 1,545 / 2,150 积分") && has(&groups, "创作"));
    click(&host, &groups, "查看赠送明细");
    let gifts = view_after(&host, "sync");
    assert!(has(&gifts, "活动") && has(&gifts, "到期") && !has(&gifts, "已过期"));
    assert!(has(&gifts, "已用 75 · 总量 100 · 剩余 25"));
    click(&host, &gifts, "返回分类");
    click(&host, &view_after(&host, "sync"), "查看套餐明细");
    let plan = view_after(&host, "sync");
    assert!(has(&plan, "会员") && has(&plan, "刷新") && has(&plan, "剩余 1,500"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn doubao_separates_membership_and_grants_and_respects_magpie() {
    let (_guard, f) = fixture(
        r#"
codex=false
claude=false
agy=false
environment=false
wallets=[
    {id="a", platform="doubao", key="member", alias="工作"},
    {id="b", platform="doubao", key="free", alias="个人"}
]
"#,
    );
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let first = step(&host, "doubao").unwrap();
    check_anchor(&first);
    let cards = expanded(&first);
    for label in [
        "豆包 · 工作",
        "标准版",
        "8551 / 9000 积分",
        "96%",
        "1:00:01 后重置",
        "豆包 · 个人",
        "800 / 1600 积分",
        "50%",
        "到期",
    ] {
        assert!(has(&cards, label), "缺少 {label}");
    }
    assert_eq!(rings(&cards, None), 2);
    assert!(!has(&cards, "sessionid") && !has(&cards, "5%"));
    click(&host, &cards, "查看 豆包 · 工作 详情");
    let detail = view_after(&host, "sync");
    assert!(has(&detail, "企业") && has(&detail, "500 积分 · 50%"));
    assert!(has(&detail, "赠额") && has(&detail, "5 积分 · 5%") && has(&detail, "到期"));
    click(&host, &detail, "返回订阅");
    click(&host, &view_after(&host, "sync"), "刷新额度与余额");
    let expired = view_after(&host, "doubao_expired");
    assert!(has(&expired, "请更新豆包登录") && !has(&expired, "private-response"));
    assert!(has(&expired, "5 小时") && has(&expired, "周限额") && has(&expired, "25%"));
    click(&host, &expired, "刷新额度与余额");
    step(&host, "doubao_cancel");
    present(&host, None);
    step(&host, "idle");
    change(
        &mut host,
        toml::toml! {
            magpie = true
            linked = [{ id="m", provider="doubao-work", slot="magpie.cached", enabled=true }]
        },
    );
    present(&host, Some(Presentation::Expanded));
    let cached = view_after(&host, "doubao_cache");
    assert!(has(&cached, "豆包") && has(&cached, "剩余 80 积分") && !has(&cached, "个人"));
    assert_eq!(rings(&cached, None), 1);
    click(&host, &cached, "查看 豆包 详情");
    let detail = view_after(&host, "sync");
    assert!(has(&detail, "活动赠送额度") && has(&detail, "6 积分 · 6%") && has(&detail, "到期"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn kiro_detects_local_login_and_keeps_bonus_expiry_separate() {
    let (_guard, f) =
        fixture("codex=false\nclaude=false\nagy=false\nenvironment=false\nbackground_cli=false");
    let mut host = f.start();
    step(&host, "kiro_login");
    present(&host, Some(Presentation::Expanded));
    let first = step(&host, "kiro").unwrap();
    check_anchor(&first);
    let card = expanded(&first);
    for label in [
        "Kiro",
        "PRO",
        "月积分",
        "37.5 / 50 积分",
        "75%",
        "1:00:01 后重置",
    ] {
        assert!(has(&card, label), "缺少 {label}");
    }
    assert_eq!(rings(&card, None), 1);
    click(&host, &card, "查看 Kiro 详情");
    let detail = view_after(&host, "sync");
    for label in [
        "Kiro IDE",
        "试用积分",
        "17 积分",
        "赠送积分",
        "38 积分",
        "到期",
    ] {
        assert!(has(&detail, label), "缺少 {label}");
    }
    assert!(!has(&detail, "Token") && !has(&detail, "查看更多周期"));
    click(&host, &detail, "刷新额度与余额");
    let expired = view_after(&host, "kiro_expired");
    assert!(has(&expired, "请重新登录") && !has(&expired, "private-response"));
    click(&host, &expired, "刷新额度与余额");
    let renewed = view_after(&host, "kiro_recovered");
    assert!(has(&renewed, "Kiro CLI") && has(&renewed, "0 / 50 积分"));
    change(&mut host, toml::toml! { kiro = false });
    assert!(!has(&view_after(&host, "sync"), "Kiro"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn repeated_wallets_and_plans_keep_independent_readings_and_groups() {
    let settings = r#"
codex=false
claude=false
agy=false
environment=false
wallets=[
    {id="one", platform="deepseek", key="deepseek1", alias="工作", enabled=true},
    {id="two", platform="deepseek", key="deepseek2", alias="个人"},
    {id="three", platform="deepseek", key="deepseek3"},
    {id="four", platform="deepseek", key="deepseek4"},
    {id="five", platform="deepseek", key="deepseek5"},
    {id="a", platform="glm", key="glm"},
    {id="b", platform="glm", key="glm2"}
]
"#;
    let (_guard, f) = fixture(settings);
    if !appdata::isolated(&f.dir).unwrap() {
        return;
    }
    let mut host = f.start();
    present(&host, Some(Presentation::Expanded));
    let first = step(&host, "multi").unwrap();
    check_anchor(&first);
    let view = expanded(&first);
    for label in ["GLM 套餐 #1", "GLM 套餐 #2", "74%", "40%"] {
        assert!(on_page(&view, 0, label), "缺少 {label}");
    }
    for label in [
        "DeepSeek · 工作",
        "DeepSeek · 个人",
        "DeepSeek #4",
        "¥1.00",
        "¥2.00",
        "¥3.00",
        "¥4.00",
    ] {
        assert!(on_page(&view, 1, label), "缺少 {label}");
    }
    assert!(!has(&view, "¥5.00"));
    click(&host, &view, "刷新额度与余额");
    let view = view_after(&host, "one_failed");
    assert!(on_page(&view, 1, "DeepSeek · 个人 · 密钥无效"));
    assert!(on_page(&view, 1, "DeepSeek · 工作") && on_page(&view, 1, "¥2.00"));
    click(&host, &view, "下一组账号");
    let last = step(&host, "sync").unwrap();
    check_anchor(&last);
    let view = expanded(&last);
    assert!(has(&view, "2/2") && has(&view, "DeepSeek #5") && has(&view, "¥5.00"));
    change(
        &mut host,
        settings
            .replace("enabled=true", "enabled=false")
            .parse()
            .unwrap(),
    );
    let view = view_after(&host, "paused");
    assert!(!has(&view, "工作") && !has(&view, "¥1.00"));
    assert!(on_page(&view, 1, "DeepSeek #5") && on_page(&view, 1, "¥5.00"));
    click(&host, &view, "查看 GLM 套餐 #2 详情");
    let detail = view_after(&host, "sync");
    assert!(has(&detail, "40%") && !has(&detail, "74%"));
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}

#[test]
fn add_and_replace_deepseek_with_only_a_secret() {
    let (_guard, f) = fixture("codex=false\nclaude=false\nagy=false\nenvironment=false");
    let (mut host, rx) = f.start_with_drafts();
    let session = host.router().open_preferences("quota").unwrap().unwrap();
    let main = page(&session);
    let PrefsNode::Section { actions, .. } = main.tabs[0].children[1].content() else {
        panic!()
    };
    assert!(session.action(actions[0].on_click.clone(), None));
    let save = |key: &str, replacing| {
        let edit = page(&session);
        let fields = &edit.subview.as_ref().unwrap().children;
        assert_eq!(fields[0].disabled(), replacing);
        let PrefsNode::SecretInput { on_change, .. } = fields[1].content() else {
            panic!()
        };
        assert!(session.action(on_change.clone(), Some(SettingValue::String(key.into()))));
        let entered = page(&session);
        assert!(!format!("{entered:?}").contains(key));
        let save = entered
            .subview
            .as_ref()
            .unwrap()
            .footer_actions
            .last()
            .unwrap();
        assert!(session.action(save.on_click.clone(), None));
    };
    save("mock-secret", false);
    assert!(page(&session).subview.is_none());
    let draft = rx.try_recv().unwrap();
    let v = &draft.settings["wallets"][0];
    assert_eq!(v["platform"].as_str(), Some("deepseek"));
    assert!(!draft.settings.to_string().contains("mock-secret"));
    assert_eq!(
        draft.secrets[v["key"].as_str().unwrap()].as_deref(),
        Some(b"mock-secret".as_slice())
    );
    // 新增实体会收到设置回推；替换密钥只更新凭据库，两次都应主动查询。
    change(&mut host, draft.settings.clone());
    let single = step(&host, "single").unwrap();
    check_anchor(&single);
    let body = single.views.expanded.bottom.as_ref().unwrap();
    assert!(!matches!(body.kind, ViewKind::Pager { .. }));
    assert!(has(&expanded(&single), "现金 ¥7.00   赠金 ¥1.00"));
    let list = page(&session);
    let PrefsNode::Section { children, .. } = list.tabs[0].children[1].content() else {
        panic!()
    };
    let PrefsNode::Collection { items, .. } = children.last().unwrap().content() else {
        panic!()
    };
    assert!(session.action(items[0].on_edit.clone().unwrap(), None));
    save("replacement-secret", true);
    step(&host, "single").unwrap();
    assert_eq!(draft.settings, rx.try_recv().unwrap().settings);
    let list = page(&session);
    let PrefsNode::Section { actions, .. } = list.tabs[0].children[1].content() else {
        panic!()
    };
    assert!(session.action(actions[0].on_click.clone(), None));
    save("second-secret", false);
    assert!(page(&session).subview.is_none());
    let second = rx.try_recv().unwrap();
    let wallets = &second.settings["wallets"];
    assert_eq!(wallets[0], *v);
    assert_eq!(wallets[1]["platform"], v["platform"]);
    assert_ne!(wallets[1]["id"], v["id"]);
    assert_ne!(wallets[1]["key"], v["key"]);
    assert!(!second.settings.to_string().contains("second-secret"));
    drop(session);
    assert_eq!(host.unload("quota"), UnloadResult::Exited);
}
