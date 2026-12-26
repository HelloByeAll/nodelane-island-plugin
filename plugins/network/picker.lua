-- 岛内复选。打开时优先列出已选网卡，操作过程中不重排，避免连续点击时点错行。
local adapters = require "adapters"
local ui, color = island.ui, require("island.presentation").color
local blue, mint = "#50AEFF", "#44E3AB"
local M = {}

function M.open(selected)
    local all, ok = adapters.list()
    local rows, by_id, seen = {}, {}, {}
    for _, card in ipairs(all) do by_id[card.id] = card end
    for _, card in ipairs(selected) do
        seen[card.id] = true
        rows[#rows+1] = by_id[card.id] or { id = card.id, name = card.name, missing = true }
    end
    for _, card in ipairs(all) do
        if not seen[card.id] then rows[#rows+1] = card end
    end
    return { rows = rows, ok = ok }
end

function M.toggle(selected, card)
    local result, found = {}, false
    for _, v in ipairs(selected) do
        if v.id == card.id then found = true else result[#result+1] = v end
    end
    if not found then result[#result+1] = { id = card.id, name = card.name } end
    return result
end

local function label(value, style, tint, key)
    return ui.text(value, { key = key, style = style, color = tint, transition = "none" })
end

local function check(checked)
    return ui.canvas(18, 18, function(g)
        g:rect(0, 0, 18, 18, { corner = 5, color = checked and mint or "#A8A8AD" })
        if checked then
            local stroke = { color = "#04221B", width = 2 }
            g:line(4, 9, 8, 13, stroke)
            g:line(8, 13, 14, 5, stroke)
        else
            g:rect(1.5, 1.5, 15, 15, { corner = 3.5, color = "#19191B" })
        end
    end, { shrink = false, transition = "none" })
end

local function row(card, checked, ok, actions)
    local status = card.missing and (ok and "未找到" or "读取失败") or (card.online and "已连接" or "未连接")
    local body = ui.hstack { spacing = 10, frame = { w = "fill" }, padding = { x = 12 },
        check(checked),
        ui.text(card.name, { style = "label", color = checked and mint or color.primary,
            transition = "none", frame = { w = "fill" }, scroll = { mode = "bounce", delay_ms = 800, speed = 30 } }),
        label(status, "caption", card.online and mint or color.secondary),
    }
    return ui.button(body, function() actions.toggle(card) end, {
        key = "pick:" .. card.id, selected = checked, accent = mint, frame = { w = "fill", h = 36 },
        accessible_name = (checked and "取消选择 " or "选择 ") .. card.name .. "，" .. status,
    })
end

function M.view(panel, selected, saved, actions)
    local count = #selected
    local checked = {}
    for _, card in ipairs(selected) do checked[card.id] = true end
    local status = count == 0 and "自动跟随主出口" or "已选 " .. count .. " 张"
    local header = ui.hstack { spacing = 8, frame = { w = "fill", h = 32 },
        label("选择网卡", "title", color.primary),
        label(status, "subtitle", mint, "pick-count"), ui.spacer(0),
        ui.button(label("自动", "label", blue), actions.automatic, {
            key = "pick-auto", selected = count == 0, accent = blue,
            accessible_name = "恢复自动跟随主出口", frame = { w = 60, h = 30 },
        }),
        ui.button(label("完成", "label", mint), actions.done, {
            key = "pick-done", accent = mint, accessible_name = "完成并查看网速", frame = { w = 60, h = 30 },
        }),
    }
    -- 自适应列数和展开高度，所有网卡同屏，勾选时保持行列位置不动。
    local n = #panel.rows
    local cols = n <= 4 and 1 or n <= 20 and 2 or n <= 36 and 3 or 4
    local height = math.max(1, math.ceil(n / cols)) * 42 - 6
    local rows = { spacing = 6, frame = { w = "fill", h = height } }
    for i = 1, n, cols do
        local line = { spacing = 8, frame = { w = "fill", h = 36 } }
        for j = i, i + cols - 1 do
            local card = panel.rows[j]
            line[#line+1] = card and row(card, checked[card.id] == true, panel.ok, actions)
                or ui.spacer(0, { frame = { w = "fill" } })
        end
        rows[#rows+1] = ui.hstack(line)
    end
    if n == 0 then
        rows[1] = label(panel.ok and "暂无可选网卡，请刷新列表" or "读取网卡失败，请刷新重试", "label", color.secondary)
    end
    local hint = not saved and "未能保存，本次选择仅在运行期间有效"
        or count > 1 and "隧道与物理网卡可能重复计量" or "可多选，勾选即生效"
    local footer = { spacing = 8, frame = { w = "fill", h = 30 },
        ui.button(ui.symbol("Refresh", { size = 15 }), actions.refresh, {
            key = "pick-refresh", accessible_name = "刷新网卡列表", frame = { w = 30, h = 28 } }),
        label(hint, "caption", saved and color.secondary or color.warning, "pick-hint"), ui.spacer(0),
    }
    footer[#footer+1] = label("共 " .. n .. " 张", "caption", color.secondary, "pick-total")
    local size = { tier = "xl", w = cols == 1 and 480 or cols * 266 + 56, h = height + 116 }
    return { size = size, header_height = 0,
        bottom = ui.vstack { key = "picker", spacing = 6, frame = { w = "fill" },
            header, ui.vstack(rows), ui.hstack(footer) } }
end

return M
