-- 网卡选择存稳定标识和断开时的显示名，不保存地址、计数或接口序号。
local M = {}

function M.history(old, latest)
    local values = {}
    for i = 1, 29 do values[i] = old and old[i + 1] or 0 end
    values[30] = latest
    return values
end

function M.selection(value)
    local cards, seen = {}, {}
    for _, item in ipairs(type(value) == "table" and value or {}) do
        if type(item) == "table" and type(item.id) == "string" and item.id ~= "" and not seen[item.id] then
            seen[item.id] = true
            cards[#cards+1] = { id = item.id, name = type(item.name) == "string" and item.name or item.id }
        end
    end
    return cards
end

function M.same_selection(a, b)
    if #a ~= #b then return false end
    for i, card in ipairs(a) do
        if b[i].id ~= card.id then return false end
    end
    return true
end

-- 只在同一接口、同一网络、同一地址的相邻有效样本之间做差。
function M.delta(old, now)
    if old and now and now.id == old.id and now.network == old.network and now.ip == old.ip
        and now.at > old.at and now.sent >= old.sent and now.received >= old.received then
        return now.sent - old.sent, now.received - old.received, now.at - old.at
    end
    return 0, 0
end

-- 每轮读取共用一个单调时刻。先逐卡求增量，再合计，避免上下线时把累计字节当作本秒速率。
function M.combine(cards, readings, previous)
    local detail = { online = 0, items = {}, live = {}, windows = {} }
    local sent, received, elapsed = 0, 0
    local single
    for _, card in ipairs(cards) do
        local found = readings and readings[card.id]
        local row = found and found.online and found or nil
        local item = { id = card.id, name = found and found.name or card.name }
        detail.items[#detail.items+1] = item
        if row then
            local tx, rx, dt = M.delta(previous and previous.live[card.id], row)
            detail.live[card.id] = row
            detail.online = detail.online + 1
            single = row
            item.ip, item.link = row.ip, row.link
            item.status = dt and "在线" or "采样中"
            if dt then
                item.tx, item.rx = tx, rx
                item.up, item.down = tx / dt, rx / dt
                local old = previous.windows[card.id]
                local window = {
                    uploads = M.history(old and old.uploads, item.up),
                    downloads = M.history(old and old.downloads, item.down),
                    durations = M.history(old and old.durations, dt),
                }
                detail.windows[card.id] = window
                item.uploads, item.downloads = window.uploads, window.downloads
                local seconds, sum_up, sum_down = 0, 0, 0
                for i, time in ipairs(window.durations) do
                    seconds = seconds + time
                    sum_up = sum_up + time * window.uploads[i]
                    sum_down = sum_down + time * window.downloads[i]
                end
                item.mean_up, item.mean_down = sum_up / seconds, sum_down / seconds
                sent, received, elapsed = sent + tx, received + rx, dt
            end
        else
            item.status = not readings and "读取失败" or found and "未连接" or "未找到"
        end
    end
    local row = false
    if detail.online > 0 then
        row = #cards == 1 and single or { name = #cards .. " 张网卡合计" }
    end
    return row, detail, sent, received, elapsed
end

return M
