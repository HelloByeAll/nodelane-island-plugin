--[[
==IslandPlugin==
@id          clipboard-demo
@name        剪贴板交互原型
@description 只用示例文本演示查找、回拷和管理，不读写系统剪贴板
@version     0.1.0
@api         1
@min_host    0.4.12
@icon        Copy
==/IslandPlugin==
==Channels==
history = { kind = "activity", label = "剪贴板演示", resident = "on_demand" }
==/Channels==
]]
local ui = island.ui
local mint, blue, amber, gray, red = "#61E6BE", "#8AC8FF", "#FFD078", "#B7BFCA", "#FF918B"

-- 预览另建一份，避免把正在查找的内容和用户操作带进偏好页。
local function samples()
  return {
    { id = 1, time = "14:32", text = "周四下午三点，设计评审改到松林会议室。\n\n请带上新版交互稿，重点确认：\n① 首次展开是否显示正文\n② 搜索后如何返回原列表\n③ 复制失败时如何重试" },
    { id = 2, time = "14:28", text = "https://example.org/design/review", link = true },
    { id = 3, time = "14:16", text = "design@example.org", pin = true },
    { id = 4, time = "13:50", text = "cargo test --locked --test packages" },
    { id = 5, time = "11:40", text = "设计稿请在周三下班前发到项目群。" },
    { id = 6, time = "09:15", text = "https://example.org/guide", link = true, pin = true },
  }
end

local act, items = nil, samples()
local tab, page, query, draft, paused = "recent", 1, "", "", false
local selected

local function show(target)
  act:set { screen = target, copied = false }
end

local function home()
  tab, page, query, draft, selected = "recent", 1, "", "", nil
  show("list")
end

local function text(value, color, style)
  return ui.text(value, { color = color, style = style or "label" })
end

local function icon(name, color, key)
  return ui.symbol(name, { size = 16, color = color, key = key })
end

local function button(key, label, child, width, click, accent)
  return ui.button(child, click, { key = key, accessible_name = label, disabled = not click,
    frame = { w = width, h = 35 }, accent = accent, selected = accent ~= nil })
end

local function back(target)
  return button("back:" .. target, "返回", icon("ChevronLeft"), 36, function() show(target) end)
end

local function copy(item, index, copied)
  local done = copied == item.id
  local label = index and "模拟复制第 " .. index .. " 条" or "模拟复制全文"
  return button("copy:" .. item.id, done and "已模拟复制" or label,
    done and text("已模拟", mint) or ui.hstack { spacing = 5, icon("Copy", mint), text("复制", mint) },
    76, function()
      -- 只标记目标，不实际写入，也不重排正在浏览的列表。
      act:set { copied = item.id }
    end, done and mint or nil)
end

local function row(item, index, needle, copied)
  local mark = item.pin and icon("Pin", amber) or item.link and icon("Globe", blue) or icon("Document", gray)
  -- 命中后面的段落时，显示命中行；回拷目标仍是整条记录。
  local line = item.text:match("[^\n]+")
  if needle ~= "" then
    for part in item.text:gmatch("[^\n]+") do
      local first, last = part:lower():find(needle, 1, true)
      if first then
        line = { part:sub(1, first - 1), { text = part:sub(first, last), color = mint, highlight = true },
          part:sub(last + 1) }
        break
      end
    end
  end
  local summary = ui.hstack { spacing = 10, padding = { x = 10 }, mark,
    ui.text(line, { frame = { w = "fill" } }),
    ui.text(item.time, { style = "caption", color = gray, shrink = false }) }
  return ui.hstack { spacing = 8,
    button("detail:" .. item.id, "查看第 " .. index .. " 条", summary, "fill", function()
      selected = item
      show("detail")
    end), copy(item, index, copied) }
end

local function list(data, chip, preview, copied)
  local filter, needle = preview and "recent" or tab, preview and "" or query:lower()
  local matches = {}
  for _, item in ipairs(data) do
    if (filter == "recent" or filter == "pins" and item.pin or filter == "links" and item.link)
        and item.text:lower():find(needle, 1, true) then
      matches[#matches + 1] = item
    end
  end
  local center
  if needle ~= "" then
    center = ui.hstack { spacing = 8, text(#matches .. " 条", mint),
      ui.text(query, { frame = { w = "fill" } }),
      button("clear-query", "清除搜索", icon("Dismiss"), 35, home) }
  else
    center = ui.segmented(filter, function(key)
      tab, page = key, 1
      show("list")
    end, { key = "filter", frame = { w = "fill" },
      { key = "recent", label = "最近" }, { key = "pins", label = "已固定" }, { key = "links", label = "链接" } })
  end
  local bottom
  if #matches == 0 then
    local empty = needle ~= "" and "没有匹配项，换个关键词试试" or filter == "pins" and "点开一条记录即可固定"
      or filter == "links" and "暂无链接" or "暂无记录，可在管理中恢复示例"
    bottom = ui.zstack { frame = { w = "fill", h = 164 }, text(empty, gray) }
  else
    -- XL 下方有 164 DIP，4 × 35 + 3 × 8。最多 32 条，正好不超过宿主的 8 页。
    local pages = { key = "rows:" .. filter, on_change = function(n) page = n end }
    for start = 1, #matches, 4 do
      local rows = { key = "page:" .. start, spacing = 8, frame = { h = 164 } }
      for i = start, math.min(start + 3, #matches) do rows[#rows + 1] = row(matches[i], i, needle, copied) end
      pages[#pages + 1] = ui.vstack(rows)
    end
    pages.initial_page = preview and 1 or math.min(page, #pages)
    bottom = ui.pager(pages)
  end
  return { size = "xl", header_height = 40, leading = chip, center = center,
    trailing = ui.hstack { spacing = 8,
      button("search", "搜索全部记录", icon("Search"), 36, function()
        draft = query
        show("search")
      end),
      button("manage", "管理记录", icon("More"), 36, function() show("manage") end) },
    bottom = bottom }
end

local function search()
  local function submit(value)
    query, tab, page = value, "recent", 1
    show("list")
  end
  -- 正式版编辑框和分页器互斥。按钮引起的提交先于点击，失焦本身不执行搜索。
  return { size = "m", header_height = 36, leading = back("list"), center = text("搜索全部记录", nil, "title"),
    trailing = button("submit", "搜索", text("搜索", mint), 68, function() submit(draft) end, mint),
    bottom = ui.text_editor(query, { key = "keyword", multiline = false, max_length = 80,
      placeholder = "点击输入关键词，按 Enter 搜索",
      on_commit = function(value) draft = value end, on_submit = submit, on_cancel = function() show("list") end }) }
end

local function detail(item, copied)
  local pin = item.pin and "取消固定" or "固定"
  return { size = "xl", header_height = 40, leading = back("list"),
    center = ui.hstack { spacing = 10, text(item.time, gray, "caption"), ui.spacer(),
      button(pin .. item.id, pin, ui.hstack { spacing = 5,
        icon(item.pin and "Unpin" or "Pin", amber), text(pin, amber) }, 106, function()
          item.pin = not item.pin
          show("detail")
        end),
      button("delete:" .. item.id, "删除记录", icon("Delete", red), 36, function() show("delete") end) },
    trailing = copy(item, nil, copied), bottom = ui.scroll_text(item.text, { key = "body:" .. item.id }) }
end

local function manage()
  local label = paused and "恢复记录" or "暂停记录"
  local count = 0
  for _, item in ipairs(items) do if not item.pin then count = count + 1 end end
  return { size = "l", header_height = 36, leading = back("list"), center = text("管理记录", nil, "title"),
    trailing = button(label, label, text(label, paused and mint or amber), 84, function()
      paused = not paused
      show("manage")
    end),
    bottom = ui.vstack { spacing = 10,
      text(paused and "已暂停 · 仍可查找和复制" or "仅演示 · 固定项也只保留到本次运行结束", gray, "subtitle"),
      button("clear", "清空未固定", text("清空未固定 · " .. count .. " 条", red), "fill",
        count > 0 and function() show("clear") end or nil),
      button("reset", "恢复示例", text("恢复示例"), "fill", function() items = samples(); home() end) } }
end

local function confirm(item)
  local title = item and (item.pin and "删除这条固定记录？" or "删除这条记录？") or "清空全部未固定记录？"
  local target = item and "detail" or "manage"
  return { size = "m", header_height = 40, center = text(title, nil, "title"),
    bottom = ui.hstack { spacing = 10,
      button("cancel:" .. target, "取消", text("取消"), "fill", function() show(target) end),
      button(item and "remove:" .. item.id or "clear-unpinned", "确认删除", text("确认删除", red), "fill", function()
        for i = #items, 1, -1 do
          if items[i] == item or not item and not items[i].pin then table.remove(items, i) end
        end
        selected = nil
        if item then show("list") else home() end
      end, red) } }
end

local function view(state, preview)
  local data = preview and samples() or items
  local stopped = not preview and paused
  local mark = icon(stopped and "Pause" or "Copy", stopped and amber or mint, "mark")
  local count = ui.text(tostring(#data), { key = "count", transition = "numeric" })
  local chip = ui.hstack { spacing = 6, frame = { w = "fit" }, mark, count }
  local body
  if state.screen == "cover" then
    body = { size = "m", header_height = 38, leading = chip, center = text("剪贴板演示", nil, "title"),
      trailing = button("reveal", "查看记录", text("查看记录", mint), 84, home, mint),
      bottom = text("仅使用示例数据，不读写系统剪贴板。", gray, "subtitle") }
  elseif state.screen == "list" then body = list(data, chip, preview, state.copied)
  elseif state.screen == "search" then body = search()
  elseif state.screen == "detail" then body = detail(selected, state.copied)
  elseif state.screen == "manage" then body = manage()
  elseif state.screen == "delete" then body = confirm(selected)
  else body = confirm() end
  body.background = ui.canvas(480, 260, function(g)
    g:rect(0, 0, 480, 260, { color = "#090C10" })
    g:rect(0, 0, 480, 260, { color = g:radial_gradient(35, 0, 225, { {0, "#39DFB120"}, {1, "#39DFB100"} }) })
  end)
  return { compact = { leading = chip, vertical = ui.vstack { spacing = 4, mark, count } },
    minimal = mark, expanded = body }
end

act = island.activity { id = "history", channel = "history", accent = mint,
  state = { screen = "cover" }, view = view }
island.on("presentation", function(id, mode)
  if id == "history" and mode ~= "expanded" and act.state.screen ~= "cover" then
    selected, query, draft = nil, "", ""
    show("cover")
  end
end)
island.preview(function(request)
  if request.kind == "activity" and request.channel == "history" then
    return { view = view({ screen = "list" }, true), accent = mint }
  end
end)
