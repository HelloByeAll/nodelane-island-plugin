-- 所有时间比较都用 Unix 秒；仅显示和前晚提醒依赖系统时区。
local M = {}

local function due(at, settings, now)
    if settings.evening then
        local d = os.date("*t", at)
        if d.hour < 6 then
            -- 交给本地日历处理跨月、跨年和夏令时，不能简单减去 24 小时。
            local hour, minute = settings.evening_time:match("^(%d%d):(%d%d)$")
            d.day, d.hour, d.min, d.sec, d.isdst = d.day - 1, tonumber(hour), tonumber(minute), 0, nil
            local evening = os.time(d)
            -- 睡前预告替代凌晨提醒。午夜后开机不再补响。
            if now < evening or os.date("%Y%m%d", now) == os.date("%Y%m%d", evening) then return evening end
            return
        end
    end
    return at - settings.lead * 60
end

function M.edit(s, m, key, value)
    local r = s.records[m.id] or { date = m.at }
    r[key] = value
    s.records[m.id], s.dirty = r, true
end

local function annotate(s, m, teams)
    local r, cfg = s.records[m.id] or {}, s.settings
    local followed = teams[m.home] or teams[m.away] or false
    -- 临时浏览其他联赛不能扩大「整个联赛」的预约范围。
    m.booked = (cfg.auto == "all" and m.code == cfg.league) or (cfg.auto == "teams" and followed)
    if r.book ~= nil then m.booked = r.book end
    m.hidden = cfg.hide or s.unreadable
    if r.hide ~= nil then m.hidden = r.hide end
    m.mine = followed or m.booked
    m.live = m.phase == "live" or m.phase == "half"
    m.stale = m.live and s.now - m.synced >= 120
    m.waiting = m.phase == "pre" and m.at <= s.now
    m.bookable = m.phase == "pre" or m.phase == "tbd" or m.phase == "postponed" or m.phase == "delayed"
    m.due = m.booked and m.phase == "pre" and r.sent ~= m.at and due(m.at, cfg, s.now) or nil
end

local function reminders(s, m, alerts, groups)
    local r = s.records[m.id] or {}
    if not m.booked then
        if r.plan then M.edit(s, m, "plan", nil) end
        return
    end
    if not m.bookable and m.phase ~= "cancelled" then return end
    -- 已预约比赛的时间或状态变更才通知；首次获取、比分修正不会触发。
    local plan = m.phase == "pre" and tostring(m.at) or m.phase
    local changed = r.plan and r.plan ~= plan
    if r.plan ~= plan then
        if changed then alerts[#alerts + 1] = { channel = "change", game = m, old = r.plan } end
        M.edit(s, m, "plan", plan)
        M.edit(s, m, "date", m.at)
    end
    -- 恢复时只补仍未开球的场次。「开球时」给网络回执留一分钟。
    local deadline = m.at + (m.due == m.at and 60 or 0)
    if not m.due or s.now < m.due or s.now >= deadline or s.now - m.synced > 90 then return end
    M.edit(s, m, "sent", m.at)
    -- 新时间已进入提醒窗口时，改期消息本身就包含新开球时间。
    if changed then m.due = nil; return end
    local batch = groups[m.due]
    if not batch then
        batch = { channel = "kickoff", game = m, games = {} }
        groups[m.due], alerts[#alerts + 1] = batch, batch
    end
    batch.games[#batch.games + 1] = m
    m.due = nil
end

local function rank(m, now)
    if m.live then return 1 end
    if m.mine and m.ended and now < m.ended + 600 then return 2 end
    if m.phase == "pre" and m.at > now - 3 * 3600 then return 3 end
    if m.phase == "tbd" and m.at > now then return 4 end
    return 5
end

function M.update(s, now, notify)
    local teams, alerts, groups = {}, {}, {}
    for _, id in ipairs(s.settings.teams) do teams[id] = true end
    s.now, s.rows, s.active = now, {}, false
    local filtered = next(teams) ~= nil
    for _, m in ipairs(s.games) do
        annotate(s, m, teams)
        if notify then reminders(s, m, alerts, groups) end
        if m.mine and (m.live or m.bookable or m.ended) then filtered = true end
    end
    local current, best = nil, math.huge
    for _, m in ipairs(s.games) do
        local order = rank(m, now)
        local recent, soon = order == 2, order == 3 and m.at <= now + 900
        local primary = m.code == s.settings.league
        if (primary and m.live and not filtered) or (m.mine and (m.live or recent or soon)) then s.active = true end
        -- 收起后优先跟队；展开手选联赛时，即便其他联赛有直播也不抢走焦点。
        local visible = s.filter == m.code or (s.filter == "mine" and m.mine)
            or (not s.filter and (primary or m.mine or m.id == s.pick))
        -- 同时开球按稳定顺序展示，其他场次的进球不会抢走手选场次。
        local priority = order
        if not m.mine and filtered then priority = order + 5 end
        if m.id == s.pick then priority = 0 end
        if visible and (priority < best or (priority == best and order == 5)) then
            current, best = m, priority
        end
    end
    s.current, s.index = current, nil
    s.code = current and current.code or (s.filter ~= "mine" and s.filter) or s.settings.league
    for _, m in ipairs(s.games) do
        if (s.filter == "mine" and m.mine) or (s.filter ~= "mine" and m.code == s.code) then
            s.rows[#s.rows + 1] = m
            if m == current then s.index = #s.rows end
        end
    end
    return alerts
end

-- 用比赛 ID 合并跨月改期。刷新成功后，原日期已消失的比赛不能继续用旧时间提醒。
function M.merge(s, code, batches)
    local games, old = {}, {}
    for _, m in ipairs(s.games) do
        old[m.id] = m
        if (m.code ~= code or (not batches[os.date("!%Y%m", m.at)] and not batches[os.date("!%Y%m%d", m.at)]))
            and m.at >= s.now - 40 * 86400 then games[m.id] = m end
    end
    for _, batch in pairs(batches) do
        for id, m in pairs(batch) do
            local previous = old[id]
            if m.phase == "over" and previous then
                m.ended = previous.live and m.synced or previous.ended
            end
            games[id] = m
        end
    end
    s.games = {}
    for _, m in pairs(games) do s.games[#s.games + 1] = m end
    table.sort(s.games, function(a, b)
        return a.at < b.at or (a.at == b.at and a.id < b.id)
    end)
end

return M
