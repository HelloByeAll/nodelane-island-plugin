--[[
==IslandPlugin==
@id          feishu
@name        飞书消息
@description 接收本机飞书弹窗和 Windows 通知，分类提醒，点击飞书图标查看积压通知
@version     0.1.0
@author      NodeLane
@api         1
@min_host    0.4.2
@icon        feishu.store/icon.png
@tags        消息 飞书
==/IslandPlugin==

==Settings==
popup = { type = "toggle", label = "接收飞书桌面弹窗", default = true, description = "通过 Windows 辅助功能读取飞书自带的通知小窗。请在飞书「设置 → 通知」中开启需要的提醒。" }
message = { type = "toggle", label = "单聊与其他消息", default = true, description = "包括未显示详细内容或无法识别类型的通知。" }
group = { type = "toggle", label = "群消息", default = true, description = "按群聊标记或「发送者：正文」格式识别。" }
mention = { type = "toggle", label = "@我", default = true, description = "带有提及标记的消息独立提醒，不受群消息开关影响。" }
urgent = { type = "toggle", label = "加急消息", default = true, description = "有加急标记时优先按此项提醒。" }
calendar = { type = "toggle", label = "日历与会议", default = true }
app = { type = "toggle", label = "应用通知", default = true, description = "包括飞书审批、任务、邮箱助手和带机器人标记的通知。" }
hide_content = { type = "toggle", label = "隐私模式", default = false, description = "立即隐藏岛上提醒和积压列表中的头像、会话名与正文。飞书和 Windows 自己的弹窗由各自的设置控制。" }
alert_duration = { type = "slider", label = "提醒时长", default = 3, min = 1, max = 30, step = 1, unit = "秒", description = "调整后续横幅和强提醒的停留时间。轻提示固定显示 1.5 秒。" }
==/Settings==

==Channels==
inbox = { label = "积压通知", kind = "activity", resident = "on_demand" }
message = { label = "单聊与其他消息", kind = "alert", level = "banner" }
group = { label = "群消息", kind = "alert", level = "banner" }
mention = { label = "@我", kind = "alert", level = "banner" }
urgent = { label = "加急消息", kind = "alert", level = "banner" }
calendar = { label = "日历与会议", kind = "alert", level = "banner" }
app = { label = "应用通知", kind = "alert", level = "banner" }
==/Channels==
]]
local ui = island.ui
local p = require "island.presentation"
local apps = require "island.apps"
local feishu = require "island.feishu"
local source, icon, blue = "com.electron.Feishu", "feishu.store/icon.png", "#73CBFF"

local function images(avatar)
  local function image(size)
    return ui.image(avatar and { bytes = avatar } or icon, {
      size = size, corner = avatar and size / 2 or 0, fit = "cover", fallback = icon,
    })
  end
  return { small = image(22), list = image(30), large = image(48) }
end
local logo = images()

local assistants = {
  ["飞书日历"] = "calendar", ["日历"] = "calendar", ["日程提醒"] = "calendar",
  ["飞书会议"] = "calendar", ["会议提醒"] = "calendar", ["视频会议"] = "calendar",
  ["飞书审批"] = "app", ["审批"] = "app", ["飞书任务"] = "app", ["任务"] = "app",
  ["飞书邮箱助手"] = "app", ["飞书机器人"] = "app", ["飞书助手"] = "app",
}
local markers = {
  urgent = { "[加急]", "[加急消息]", "【加急】" },
  mention = { "[有人@我]", "[@我]", "[有人@你]", "【有人@我】", "[有人提到了你]" },
  calendar = { "[日程提醒]", "[会议邀请]", "[会议提醒]" },
  app = { "[机器人]", "[应用通知]" },
  group = { "[群聊]", "[群消息]" },
}

-- 只认通知开头的标记，避免把聊天中讨论「加急」「会议」等词当成系统提醒。
local function marked(kind, title, body)
  for _, prefix in ipairs(markers[kind]) do
    if title:sub(1, #prefix) == prefix or body:sub(1, #prefix) == prefix then return true end
  end
end

local function classify(title, body)
  local sender, text = body:match("^([^%s:]-)：%s*(.+)")
  if not sender then sender, text = body:match("^([^%s:]+):%s+(.+)") end
  -- 群内标记可能在发送者之后。加急和提及有独立开关，不随普通群消息静默。
  for _, kind in ipairs { "urgent", "mention" } do
    if marked(kind, title, body) or (text and marked(kind, title, text)) then return kind end
  end
  if assistants[title] then return assistants[title] end
  for _, kind in ipairs { "calendar", "app", "group" } do
    if marked(kind, title, body) then return kind end
  end
  -- shortcut: 弹窗没有会话类型，按发送者前缀推断群聊，出现可靠结构化标记后优先使用。
  return sender and #sender > 0 and #sender <= 64 and "group" or "message"
end

local function open()
  return apps.activate(source, "Feishu")
end

local function notification(item)
  local title, body = item.texts[1] or "", table.concat(item.texts, " ", 2)
  if title == "" then title = "飞书" end
  if body == "" then body = "有新消息" end
  return { id = item.id, title = title, body = body, channel = classify(title, body),
    photo = item.avatar and images(item.avatar) or logo }
end

-- 横幅、列表及无障碍名称共用同一个脱敏出口。
local hidden = island.settings.hide_content
local function display(row)
  if hidden then return "飞书", "有新消息", logo end
  return row.title, row.body, row.photo
end

local function message(row)
  local title, body, photo = display(row)
  return {
    compact = { leading = photo.small, trailing = ui.text(title) },
    expanded = { size = "s", leading = photo.large, center = p.titles(title, body) },
  }
end

local pending, alerts, sequence = {}, {}, 0
local inbox, publish
local function remove(id)
  for i, row in ipairs(pending) do
    if row.id == id then return table.remove(pending, i) end
  end
end

local function entry(row)
  local function ignore()
    if remove(row.id) then publish() end
  end
  local title, body, photo = display(row)
  local mention = row.channel == "mention"
  local name = mention and title .. "，提到我" or title
  local content = ui.hstack { frame = { w = "fill" }, padding = { x = 10 }, spacing = 8,
    photo.list, ui.vstack { frame = { w = "fill" }, align = "start", spacing = 1,
      ui.hstack { spacing = 4, ui.text(title), mention and ui.text("@我", { color = blue, shrink = false }) or nil },
      ui.text(body, { style = "caption", color = p.color.secondary }) },
    ui.text(row.time, { style = "caption", color = p.color.secondary, shrink = false }) }
  return ui.hstack { frame = { w = "fill", h = 44 }, spacing = 8,
    ui.button(content, function()
      if open() then ignore() end
    end, { key = "open:" .. row.id, accessible_name = "打开 " .. name, frame = { w = "fill", h = 44 } }),
    ui.button(ui.symbol("Dismiss", { size = 14, color = p.color.secondary }), ignore,
      { key = "ignore:" .. row.id, accessible_name = "忽略 " .. name }) }
end

local badge = ui.zstack { key = "source", align = "end", frame = { w = "fit" }, logo.small,
  ui.progress(1, { color = p.color.destructive, frame = { w = 8, h = 8 } }) }
local function inbox_view(s)
  local count, mentions, pages = #s.rows, 0, { key = "pages" }
  for _, row in ipairs(s.rows) do
    if row.channel == "mention" then mentions = mentions + 1 end
  end
  local summary = { count .. " 条待处理" }
  if mentions > 0 then
    summary[2], summary[3] = " · ", { text = mentions .. " 条提到我", color = blue }
  end
  -- 与 QQ 一致，每页两条，最多八页。移除后较早的消息自动补位。
  for first = 1, math.min(count, 16), 2 do
    pages[#pages + 1] = ui.vstack { key = "page:" .. first, spacing = 8, frame = { w = "fill" },
      entry(s.rows[first]), s.rows[first + 1] and entry(s.rows[first + 1]) }
  end
  return {
    active = true, compact = { leading = badge, vertical = badge }, minimal = badge,
    expanded = {
      size = count == 1 and "m" or "l", leading = ui.zstack { key = "source", logo.large },
      center = ui.vstack { align = "start", spacing = 2, ui.text("飞书通知", { style = "title" }),
        ui.text(summary, { style = "subtitle", color = p.color.secondary }) },
      trailing = count > 1 and ui.button(ui.text("全部忽略"), function() pending = {}; publish() end,
        { key = "clear", frame = { w = 78, h = 36 }, accessible_name = "忽略岛上的全部积压通知" }) or nil,
      bottom = #pages > 1 and ui.pager(pages) or pages[1],
    },
  }
end

publish = function()
  if #pending == 0 then
    if inbox then inbox:finish(); inbox = nil end
  elseif inbox then
    inbox:set { rows = pending }
  else
    inbox = island.activity { id = "inbox", channel = "inbox", accent = blue, state = { rows = pending }, view = inbox_view }
  end
end

island.preview(function(request)
  local samples = {
    message = { "小林", "下午一起过一下设计稿？" },
    group = { "项目组", "小林：原型已更新" },
    mention = { "项目组", "[有人@我] 小林：请确认上线时间" },
    urgent = { "阿远", "[加急] 请确认发布计划" },
    calendar = { "飞书日历", "产品周会将在 5 分钟后开始" },
    app = { "飞书审批", "你有一条待审批的申请" },
  }
  if request.channel == "inbox" then
    local rows, times = {}, { "10:42", "10:41", "10:38", "10:36" }
    for i, channel in ipairs { "mention", "calendar", "message", "app" } do
      rows[i] = notification { id = channel, texts = samples[channel] }
      rows[i].time = times[i]
    end
    return { accent = blue, view = inbox_view { rows = rows } }
  end
  local texts = samples[request.channel]
  return texts and { accent = blue, view = message(notification { texts = texts }) }
end)

local function withdraw(id)
  local row = alerts[id]
  if not row then return remove(id) ~= nil end
  alerts[id] = nil
  row.handle:dismiss()
  return false
end

-- 同一通知可能同时从两个入口到达。仅把两秒内跨来源、标题正文均相同的记录一对一配对。
local paired = {}
local function match_other(row)
  if row.body == "有新消息" then return end
  for _, rows in ipairs { alerts, pending } do
    for _, other in pairs(rows) do
      if other.origin and other.origin ~= row.origin and row.received - other.received <= 2
          and other.title == row.title and other.body == row.body then
        other.origin, row.origin = nil, nil
        return other.id
      end
    end
  end
end

local function show(item, origin)
  local row = notification(item)
  local id, channel = paired[item.id] or item.id, row.channel
  if not island.settings[channel] then return withdraw(id) end
  row.origin, row.received = origin, os.time()
  local other = origin and match_other(row)
  if other then
    if origin == "popup" then return false end
    -- 小窗先到时沿用其提醒 ID，Windows 后续的头像、替换和撤回仍能命中同一条。
    paired[item.id], id = other, other
  end
  sequence = sequence + 1
  row.id, row.sequence, row.time = id, sequence, os.date("%H:%M", row.received)
  local previous = remove(id)
  if previous and previous.channel == channel then
    table.insert(pending, 1, row)
    return true
  end
  local duration = island.settings.alert_duration
  alerts[id] = row
  row.handle = island.alert {
    id = id, channel = channel, accent = blue, view = message(row), on_click = open,
    duration = duration, ttl = math.max(10, duration * 2),
    on_end = function(reason)
      if alerts[id] ~= row then return end
      alerts[id], row.handle = nil, nil
      if reason == "timeout" or reason == "expired" or reason == "preempted" then
        -- 排队过期可能早于前一条横幅结束，按接收序号倒排。
        local i = 1
        while pending[i] and pending[i].sequence > row.sequence do i = i + 1 end
        table.insert(pending, i, row)
        -- 自绘小窗消失不代表已读，又没有系统撤回事件，限制内存中的积压量。
        if #pending > 100 then table.remove(pending) end
        publish()
      end
    end,
  }
  return previous ~= nil
end

local worker
local function listen(enabled)
  if enabled and not worker then
    worker = feishu.watch()
    if not worker then island.log.warn("无法启动飞书弹窗监听") end
  elseif not enabled and worker then
    feishu.cancel(worker)
    worker = nil
  end
end

island.on("settings", function(settings)
  local changed = hidden ~= settings.hide_content
  hidden = settings.hide_content
  listen(settings.popup)
  for id, row in pairs(alerts) do
    if not settings[row.channel] then withdraw(id)
    elseif changed then row.handle:update { view = message(row) } end
  end
  for i = #pending, 1, -1 do
    if not settings[pending[i].channel] then table.remove(pending, i); changed = true end
  end
  if changed then publish() end
end)

island.on("island.feishu.popup", function(payload)
  if not worker then return end
  if not payload then
    listen(false)
    island.log.warn("飞书弹窗辅助功能不可用，请重新开启弹窗监听")
    return
  end
  local texts = {}
  for text in payload:gmatch("[^%z]+") do texts[#texts + 1] = text end
  if #texts == 1 then texts = { "飞书", texts[1] } end
  show({ id = "popup:" .. (sequence + 1), texts = texts }, "popup")
end)
listen(island.settings.popup)

local watch = island.notifications.watch({ source = source, default_enabled = true }, function(batch)
  local changed = false
  for _, id in ipairs(batch.removed) do
    changed = withdraw(paired[id] or id) or changed
    paired[id] = nil
  end
  for _, item in ipairs(batch.added) do changed = show(item, "system") or changed end
  for _, item in ipairs(batch.updated) do changed = show(item) or changed end
  if changed then publish() end
end)

island.on("unload", function()
  listen(false)
  watch:cancel()
end)
