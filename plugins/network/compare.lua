-- 展开体按指标翻页，每页逐行对齐全部所选网卡，不在卡之间翻页。
local ui, color = island.ui, require("island.presentation").color
local blue, mint = "#50AEFF", "#44E3AB"
local M = {}

local function row_height(n)
    return n <= 5 and 46 or n <= 10 and 40 or 36
end

function M.size(n)
    return { tier = "xl", w = 570, h = 182 + n * (row_height(n) + 4) }
end

local function label(content, style, tint, key, fill)
    return ui.text(content, { key = key, style = style, color = tint, transition = "none",
        frame = fill and { w = "fill" } or nil,
        scroll = fill and { mode = "bounce", speed = 35, delay_ms = 850 } or nil })
end

local function right(child, w)
    return ui.zstack { align = "end", frame = { w = w or 108 }, child }
end

local function daily(hours)
    return ui.canvas(96, 23, function(g)
        local peak = 1
        for _, hour in ipairs(hours) do peak = math.max(peak, hour.sent + hour.received) end
        for i, hour in ipairs(hours) do
            local x = (i - 1) * 4
            local u, d = hour.sent / peak * 23, hour.received / peak * 23
            g:rect(x, 21, 3, 2, { color = "#FFFFFF42", corner = 1 })
            if d > 0 then g:rect(x, 23-d, 3, d, { color = mint }) end
            if u > 0 then g:rect(x, 23-d-u, 3, u, { color = blue }) end
        end
    end, { transition = "none" })
end

local function chart(values, tint, key, rate)
    if not values then return right(label("—", "metric", color.secondary, key), 138) end
    local peak, normalized = math.max(unpack(values)), {}
    for i, v in ipairs(values) do normalized[i] = v / math.max(1, peak) end
    return ui.vstack { spacing = 2, align = "end", frame = { w = 138 },
        label(rate(peak), "metric", tint, key),
        ui.sparkline(normalized, { key = key .. ":line", transition = "none",
            color = tint, frame = { w = 138, h = 13 } }),
    }
end

function M.pages(s, amount, rate, utilization)
    local items, traffic = s.detail.items, s.traffic
    local function page(key, title, middle, up, down, footer, cells)
        local width = key == "rates" and 138 or 108
        local head = { spacing = 10, frame = { w = "fill", h = 21 },
            label(title, "label", color.primary, nil, true) }
        if middle then head[#head+1] = right(label(middle, "caption", color.secondary), 100) end
        head[#head+1] = right(label(up, "subtitle", blue), width)
        head[#head+1] = right(label(down, "subtitle", mint), width)
        local stack = { key = key, spacing = 4, frame = { w = "fill" }, ui.hstack(head) }
        for i, item in ipairs(items) do
            local id = (key == "adapters" and "" or key .. ":") .. "card:" .. i
            local note, extra, tx, rx = cells(item, id)
            local row = { spacing = 10, frame = { w = "fill", h = row_height(#items) },
                ui.vstack { align = "start", spacing = 2, frame = { w = "fill" },
                    label(item.name, "label", item.ip and color.primary or color.secondary, id, true),
                    label(note, "caption", color.secondary, id .. ":ip", true),
                },
            }
            if middle then row[#row+1] = right(extra, 100) end
            row[#row+1], row[#row+2] = tx, rx
            stack[#stack+1] = ui.hstack(row)
        end
        stack[#stack+1] = ui.hstack { spacing = 8, frame = { w = "fill", h = 30 }, unpack(footer) }
        return ui.vstack(stack)
    end

    local function value(v, tint, key, fmt)
        return right(label(v and fmt(v) or "—", "metric", v and tint or color.secondary, key))
    end
    local function pair(a, b, key, fmt)
        return value(a, blue, key .. "Upload", fmt), value(b, mint, key .. "Download", fmt)
    end
    local function totals(text, sum, key)
        return { label(text, "caption", color.secondary), ui.spacer(0),
            label(amount(sum), "metric", color.primary, key) }
    end
    local day_sum, sum, saved = 0, 0, true
    for _, item in ipairs(items) do
        local t = item.traffic
        day_sum = day_sum + t.day_sent + t.day_received
        sum = sum + t.sent + t.received
        saved = saved and t.persistent
    end
    local daily_footer = totals("所选网卡近 24 小时合计", day_sum, "day")
    local total_footer = {
        label(saved and "所选合计" or "所选合计 · 未保存", "caption", saved and color.secondary or color.warning),
        label(amount(sum), "metric", color.primary, "selected-total"), ui.spacer(0),
        label("全部历史（含旧版）", "caption", color.secondary),
        label(amount(traffic.sent + traffic.received), "metric", color.primary, "total"),
    }
    if not saved then
        daily_footer[1] = label("逐卡记录未保存 · 近 24 小时", "caption", color.warning)
    end
    return ui.pager { key = "pages",
        page("adapters", "实时网速", "状态", "上传", "下载", {
            label("当前合计", "caption", color.secondary), ui.spacer(0),
            label("↑  " .. rate(s.up), "metric", blue), label("↓  " .. rate(s.down), "metric", mint),
        }, function(item, id)
            local addr = item.ip and (item.ip ~= "" and item.ip or "无本机地址") or item.status
            return addr, label(item.status, "caption", item.ip and mint or color.secondary),
                pair(item.up, item.down, id, rate)
        end),
        page("overview", "近 24 小时", "每小时流量", "上传", "下载", daily_footer, function(item, id)
            local t = item.traffic
            return "合计 " .. amount(t.day_sent + t.day_received), daily(t.hours),
                pair(t.day_sent, t.day_received, id, amount)
        end),
        page("cumulative", "累计流量", "收发合计", "累计上传", "累计下载", total_footer, function(item, id)
            local t = item.traffic
            return os.date("自 %Y-%m-%d 起", t.since), label(amount(t.sent + t.received), "metric", color.primary, id .. ":sum"),
                pair(t.sent, t.received, id, amount)
        end),
        page("rates", "近 30 次采样", nil, "上传峰值", "下载峰值", {
            label("每张网卡的上传和下载曲线独立缩放", "caption", color.secondary), ui.spacer(0),
        }, function(item, id)
            return item.status, nil, chart(item.uploads, blue, id .. "Upload", rate),
                chart(item.downloads, mint, id .. "Download", rate)
        end),
        page("connection", "网卡连接", "下行占用", "上传均速", "下载均速", {
            label("均速按每张网卡最近 30 次有效采样计算", "caption", color.secondary), ui.spacer(0),
        }, function(item, id)
            local load = item.link and item.down and math.min(1, item.down * 8 / item.link)
            local link = item.link and ("链路 " .. amount(item.link, "bps")) or item.ip and "链路速率未知" or item.status
            return link, label(utilization(load), "metric", color.primary, id .. ":load"),
                pair(item.mean_up, item.mean_down, id, rate)
        end),
    }
end

return M
