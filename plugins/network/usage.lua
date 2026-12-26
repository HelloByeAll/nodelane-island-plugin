-- 逐卡数据与原生 network.traffic 的全局历史并存。旧的合计无法归到某张网卡。
local storage = require "storage"
local M = {}
local header, limit = "network-usage-v1\n", 4*1024*1024
local records, minute, dirty, saved = {}, nil, false, true

-- IP Helper 的 AdapterName 和主路由的 InterfaceGuid 分别带和不带花括号。
local function normalize(id)
    local guid = id:match("^%{?([%x%-]+)%}?:") or id:match("^%{([%x%-]+)%}$")
    return (guid or id):lower()
end

local function roll(record, at)
    record.day_sent, record.day_received, record.hours = 0, 0, {}
    for i = 1, 24 do record.hours[i] = { sent = 0, received = 0 } end
    for time, v in pairs(record.minutes) do
        local age = at - time
        if age < 0 or age >= 1440 then
            record.minutes[time] = nil
        else
            local h = record.hours[24 - math.floor(age / 60)]
            h.sent, h.received = h.sent + v[1], h.received + v[2]
            record.day_sent, record.day_received = record.day_sent + v[1], record.day_received + v[2]
        end
    end
end

local function decode(data)
    if not data or data:sub(1, #header) ~= header or data:sub(-1) ~= "\n" then return end
    for line in data:sub(#header+1):gmatch("([^\n]+)\n") do
        local id, since, tx, rx, minutes = line:match("^([^%c]+)\t(%d+)\t(%d+)\t(%d+)\t(.*)$")
        if id and #id <= 512 and #since <= 10 and #tx <= 20 and #rx <= 20 then
            local r = { since = tonumber(since), sent = tonumber(tx), received = tonumber(rx), minutes = {} }
            for t, up, down in minutes:gmatch("(%d+),(%d+),(%d+);") do
                if #t <= 10 and #up <= 20 and #down <= 20 then
                    r.minutes[tonumber(t)] = { tonumber(up), tonumber(down) }
                end
            end
            records[id] = r
        end
    end
end

function M.flush()
    if not dirty then return end
    local lines = { header }
    for id, r in pairs(records) do
        lines[#lines+1] = string.format("%s\t%.0f\t%.0f\t%.0f\t", id, r.since, r.sent, r.received)
        for time, v in pairs(r.minutes) do
            lines[#lines+1] = string.format("%.0f,%.0f,%.0f;", time, v[1], v[2])
        end
        lines[#lines+1] = "\n"
    end
    local data = table.concat(lines)
    saved = #data <= limit and storage.write("usage", data)
    dirty = not saved
end

local function add(id, now, tx, rx)
    id = normalize(id)
    local r = records[id]
    if not r then
        r = { since = now, sent = 0, received = 0, minutes = {} }
        roll(r, minute)
        records[id] = r
    end
    if tx > 0 or rx > 0 then
        local v = r.minutes[minute] or { 0, 0 }
        v[1], v[2] = v[1] + tx, v[2] + rx
        r.minutes[minute] = v
        local h = r.hours[24]
        h.sent, h.received = h.sent + tx, h.received + rx
        r.day_sent, r.day_received = r.day_sent + tx, r.day_received + rx
        r.sent, r.received = r.sent + tx, r.received + rx
        dirty = true
    end
    return r
end

function M.record(now, detail, route, tx, rx)
    local at = math.floor(now / 60)
    if minute ~= at then
        if not minute then decode(storage.read("usage", limit)) end
        for _, record in pairs(records) do roll(record, at) end
        minute = at
        M.flush()
    end
    if detail then
        for _, item in ipairs(detail.items) do
            local r = add(item.id, now, item.tx or 0, item.rx or 0)
            item.traffic = { since = r.since, sent = r.sent, received = r.received,
                day_sent = r.day_sent, day_received = r.day_received, hours = r.hours, persistent = saved }
        end
    elseif route and (tx > 0 or rx > 0) then
        add(route.id, now, tx, rx)
    end
end

return M
