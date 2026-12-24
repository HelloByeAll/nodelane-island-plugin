-- 2026-12-20 19:44:30 UTC。日历换算仍走系统时区。
local real, now, tick, pending = os.time, 1797795870, nil, {}
os.time = function(t) return t and real(t) or now end
island.after = function(ms, cb)
    assert(not tick and ms > 0)
    tick = cb
    return { cancel = function() tick = nil end }
end
package.loaded["island.http"] = { request_async = function(opts, done)
    local code, date = opts.url:match("^https://site%.api%.espn%.com/apis/site/v2/sports/soccer/(%a+%.1)/scoreboard%?dates=(%d+)&limit=100$")
    local key = code == "esp.1" and date or code .. ":" .. date
    assert(not pending[key] and not opts.headers and opts.timeout_ms <= 10000)
    pending[key] = done
    return function() pending[key] = nil end
end }

local function game(id, home, away, clock, phase, timed)
    local state = phase == "SECOND_HALF" and "in" or phase == "FULL_TIME" and "post" or "pre"
    local kickoff = type(clock) == "number" and os.date("!%Y-%m-%dT%H:%MZ", clock) or "2026-12-20T" .. clock .. "Z"
    -- 故意把客队放在前面；未开赛也带比分字段，不能提前展示。
    return ([=[{"id":"%d","date":"%s",
        "competitions":[{"timeValid":%s,"venue":{"fullName":"Test Stadium"},
            "details":[{"scoringPlay":true,"team":{"id":"359"},"clock":{"displayValue":"45'+2'"},
              "athletesInvolved":[{"shortName":"B. Saka"}]}],"competitors":[
            {"team":{"id":"%s"},"homeAway":"away","form":"DDLLW","score":"1","records":[{"type":"total","summary":"2-4-5"}],
             "statistics":[{"name":"totalShots","displayValue":"8"},{"name":"possessionPct","displayValue":"39.8"}]},
            {"team":{"id":"%s"},"homeAway":"home","form":"WWLDD","score":"3","records":[{"type":"total","summary":"9-1-1"}],
             "statistics":[{"name":"possessionPct","displayValue":"60.2"},{"name":"totalShots","displayValue":"17"}]}]}],
        "status":{"period":2,"displayClock":"90'+3'","type":{"name":"STATUS_%s","state":"%s","completed":%s}}}]=])
        :format(id, kickoff, tostring(timed), away, home, phase, state, tostring(state == "post"))
end

local function reply(key, events)
    local done = assert(pending[key], key)
    pending[key] = nil
    if events == "fail" then return done(nil, "timeout") end
    local code = key:match("^([^:]+):") or "esp.1"
    done({ status = 200, body = '{"leagues":[{"slug":"' .. code .. '"}],"events":[' .. events .. ']}' })
end

island.on("step", function(input)
    local cmd, arg = input:match("^(%S+)%s*(.*)$")
    if cmd == "tick" then
        now = now + tonumber(arg)
        local run = assert(tick)
        tick = nil
        run()
    elseif cmd == "feed" then
        local phase = ({ live = "SECOND_HALF", final = "FULL_TIME", off = "POSTPONED",
            cancel = "CANCELED" })[arg] or "SCHEDULED"
        local clock = arg == "move" and "21:00" or "20:00"
        local events = {
            game(1, 86, 83, clock, phase, arg ~= "tbd"),
            game(2, 85, 1068, "20:00", phase, true),
            game(3, 96, 88, "20:00", "SCHEDULED", false),
        }
        if arg == "many" then
            -- 三组赛程，第二组同时显示前后两个箭头。
            for i = 4, 81 do events[i] = game(i, 90, 87, "22:00", "SCHEDULED", true) end
        end
        if pending["202701"] then reply("202701", "") end
        reply(pending["202612"] and "202612" or "20261220", table.concat(events, ","))
    elseif cmd == "eng" then
        -- 刻意复用西甲比赛编号，校验联赛隔离及跨联赛预约恢复。
        local phase = arg == "live" and "SECOND_HALF" or "SCHEDULED"
        if pending["eng.1:202701"] then reply("eng.1:202701", "") end
        reply(pending["eng.1:202612"] and "eng.1:202612" or "eng.1:20261220",
            game(1, 359, 367, "20:00", phase, true) .. "," .. game(2, 360, 382, "21:00", "SCHEDULED", true))
    elseif cmd == "fail" or cmd == "malformed" then
        for key in pairs(pending) do reply(key, cmd == "fail" and "fail" or '{"date":"bad"}') end
    elseif cmd == "evening" then
        local model = require "model"
        local at = real { year = 2027, month = 1, day = 1, hour = 4 }
        if arg == "" then
            -- 本地元旦凌晨的比赛按 UTC 可能在上月。修改设置时卡片应直接重算，无需重新取数。
            local month = os.date("!%Y%m", at)
            for _, key in ipairs({ "202612", "202701" }) do
                reply(key, key == month and game(1, 86, 83, at, "SCHEDULED", true) or "")
            end
        end
        local s = { settings = island.settings, records = {}, games = {} }
        for i = 1, 2 do
            s.games[i] = { id = tostring(i), code = "esp.1", at = at + (i - 1) * 3600, phase = "pre", synced = now }
        end
        local due = real { year = 2026, month = 12, day = 31, hour = 21 }
        if arg == "custom" then due = due + 97 * 60 end -- 22:37，已过默认提醒时间。
        for _, m in ipairs(s.games) do m.synced = due - 1 end
        assert(#model.update(s, due - 1, true) == 0)
        local alerts = model.update(s, due, true)
        assert(#alerts == 1 and #alerts[1].games == 2)
        assert(#model.update(s, due + 1, true) == 0)
        s.records = {}
        for _, m in ipairs(s.games) do m.synced = at - 600 end
        assert(#model.update(s, at - 600, true) == 0)
    else assert(cmd == "read") end
    island.activity { id = "receipt" }
end)
