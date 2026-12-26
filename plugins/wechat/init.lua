--[[
==IslandPlugin==
@id          wechat
@name        微信消息
@description 通过 UI Automation 读取微信 4.x 会话未读消息，分类提醒并支持点按直达或唤醒微信
@version     0.1.24
@author      NodeLane
@api         1
@min_host    0.4.2
@icon        wechat.store/icon.png
@tags        消息 微信
==/IslandPlugin==

==Settings==
message = { type = "toggle", label = "好友与普通会话", default = true, description = "接收好友、企业微信联系人与文件传输助手等会话提醒。" }
group = { type = "toggle", label = "群消息", default = true, description = "接收微信群与企业微信互通群的常规消息提醒。" }
mention = { type = "toggle", label = "群聊 @我", default = true, description = "群聊中有人 @我 时提醒；即使关闭「群消息」或开启「忽略免打扰会话」仍会生效。" }
service = { type = "toggle", label = "服务号通知", default = false, description = "接收服务号、服务通知、微信支付与小程序客服等通知。" }
official = { type = "toggle", label = "公众号与订阅号", default = false, description = "接收公众号、订阅号消息与腾讯新闻等资讯推送。" }
alert_duration = { type = "slider", label = "消息提示时长", default = 15, min = 1, max = 30, step = 1, unit = "秒", description = "控制新消息横幅与强提醒的停留时间（轻提示固定为 1.5 秒）；调整后立即对后续提醒生效。" }
hide_content = { type = "toggle", label = "隐私模式", default = false, description = "新提醒保留头像和标题，正文显示为「有新消息」。展开积压通知仍可查看原文。" }
ignore_muted = { type = "toggle", label = "忽略免打扰会话", default = true, description = "跳过微信中设为「消息免打扰」的会话；开启「群聊 @我」时，被提及仍会提醒。" }
suppress_foreground = { type = "toggle", label = "微信在前台时静默", default = false, description = "正在使用微信窗口时不弹出新提醒；当前选中的聊天始终不重复提醒。" }
==/Settings==

==Channels==
inbox = { label = "积压通知", kind = "activity", resident = "on_demand", description = "按需模式下仅在有待处理消息时显示带红点的微信图标；设为始终后无消息时也常驻岛上并可一键打开微信。" }
message = { label = "好友与普通会话", kind = "alert", level = "banner" }
group = { label = "群消息", kind = "alert", level = "banner" }
service = { label = "服务号通知", kind = "alert", level = "banner" }
official = { label = "公众号与订阅号", kind = "alert", level = "banner" }
==/Channels==
]]
local wechat = require "island.wechat"
local ui = island.ui
local p = require "island.presentation"
local icon = "wechat.store/icon.png"
local blue, green = "#73CBFF", "#07C160"

local function images(source)
  local function image(size)
    return ui.image(source, { size = size, corner = size / 5, fit = "cover", fallback = icon })
  end
  return { small = image(22), list = image(30), large = image(48) }
end

local wx = images(icon)
local avatar_views = setmetatable({}, { __mode = "v" })
local function avatar_for(bytes)
  if not bytes or bytes == "" then return wx end
  local cached = avatar_views[bytes]
  if not cached then
    cached = images { bytes = bytes }
    avatar_views[bytes] = cached
  end
  return cached
end

local channels = { message = true, group = true, service = true, official = true }
local aggregate_titles = {
  ["服务号"] = true, ["服务通知"] = true, ["服务号通知"] = true,
  ["公众号"] = true, ["订阅号"] = true, ["订阅号消息"] = true,
}
local type_enabled = {
  message = true,
  group = true,
  mention = true,
  service = false,
  official = false,
}
local alert_duration = 15
local hide_content = false
local ignore_muted = true
local suppress_foreground = false

local function sync_settings(s)
  if type(s) ~= "table" then return end
  type_enabled.message = s.message ~= false
  type_enabled.group = s.group ~= false
  type_enabled.mention = s.mention ~= false
  type_enabled.service = s.service == true
  type_enabled.official = s.official == true
  alert_duration = tonumber(s.alert_duration) or 15
  hide_content = s.hide_content == true
  ignore_muted = s.ignore_muted ~= false
  suppress_foreground = s.suppress_foreground == true
end

sync_settings(island.settings)

local function is_allowed(row)
  if row.channel == "group" and row.mention and type_enabled.mention then
    return true
  end
  if not type_enabled[row.channel] then return false end
  if ignore_muted and row.muted then return false end
  return true
end

local function format_row(item)
  local channel = channels[item.kind] and item.kind or "message"
  local raw_title = item.title or ""
  local sender = item.sender
  local title = raw_title
  if channel == "group" and sender then
    title = title ~= "" and (sender .. " · " .. title) or sender
  elseif (channel == "service" or channel == "official") and sender and aggregate_titles[raw_title] then
    title = sender
  end
  if title == "" then title = "微信" end

  local body = item.body and item.body ~= "" and item.body or "收到一条新消息"
  local unread = item.unread or 0
  if unread > 1 then body = "[" .. unread .. "条] " .. body end

  local activate = item.activate
  if activate == nil and item.id then
    local target = item.id
    -- 闪烁兜底也要回传完整标识，双开时才能唤醒发出提醒的实例。
    activate = function() return wechat.activate(target) end
  end

  return {
    id = item.id,
    channel = channel,
    title = title,
    body = body,
    mention = channel == "group" and item.mention == true,
    muted = item.muted == true,
    activate = activate,
    photo = avatar_for(item.avatar),
  }
end

local pending, alerts, sequence = {}, {}, 0
local inbox, publish, dismiss_session, dismiss_alert

local function close_alert(id)
  return function()
    if id and dismiss_session(id) then publish() end
  end
end

local function message_view(row)
  local heading = row.mention and ("[有人@我] " .. row.title) or row.title
  local key = row.id and ("close:" .. row.id) or "close"
  return {
    compact = { leading = row.photo.small, trailing = ui.text(heading) },
    expanded = {
      size = "s",
      leading = row.photo.large,
      center = p.titles(heading, hide_content and "有新消息" or row.body),
      trailing = ui.button(
        ui.symbol("Dismiss", { size = 14, color = p.color.secondary }),
        close_alert(row.id),
        { key = key, accessible_name = "关闭 " .. heading }
      ),
    },
  }
end

local function remove_pending(id)
  for i, row in ipairs(pending) do
    if row.id == id then return table.remove(pending, i) end
  end
end

local function insert_pending(row)
  remove_pending(row.id)
  local i = 1
  while pending[i] and pending[i].sequence > row.sequence do i = i + 1 end
  table.insert(pending, i, row)
end

local function entry(row)
  local function ignore()
    if remove_pending(row.id) then publish() end
  end
  local name = row.mention and (row.title .. "，提到我") or row.title
  local content = ui.hstack {
    frame = { w = "fill" }, padding = { x = 10 }, spacing = 8,
    row.photo.list,
    ui.vstack {
      frame = { w = "fill" }, align = "start", spacing = 1,
      ui.hstack {
        spacing = 4,
        ui.text(row.title),
        row.mention and ui.text("@我", { color = blue, shrink = false }) or nil,
      },
      ui.text(row.body, { style = "caption", color = p.color.secondary }),
    },
    ui.text(row.time, { style = "caption", color = p.color.secondary, shrink = false }),
  }
  if row.activate then
    content = ui.button(content, function()
      if row.activate() then ignore() end
    end, { key = "open:" .. row.id, accessible_name = "打开 " .. name, frame = { w = "fill", h = 44 } })
  end
  return ui.hstack {
    frame = { w = "fill", h = 44 }, spacing = 8, content,
    ui.button(ui.symbol("Dismiss", { size = 14, color = p.color.secondary }), ignore,
      { key = "ignore:" .. row.id, accessible_name = "忽略 " .. name }),
  }
end

local plain_icon = ui.zstack { key = "source", align = "end", frame = { w = "fit" }, wx.small }
local badge = ui.zstack {
  key = "source", align = "end", frame = { w = "fit" }, wx.small,
  ui.progress(1, { color = p.color.destructive, frame = { w = 8, h = 8 } }),
}

local function inbox_view(s)
  local count = #s.rows
  if count == 0 then
    return {
      active = false,
      compact = { leading = plain_icon, vertical = plain_icon },
      minimal = plain_icon,
      expanded = {
        size = "s",
        leading = ui.zstack { key = "source", wx.large },
        center = ui.vstack {
          align = "start", spacing = 2,
          ui.text("微信通知", { style = "title" }),
          ui.text("暂无待处理消息", { style = "subtitle", color = p.color.secondary }),
        },
        trailing = ui.button(ui.text("打开微信"), function() wechat.activate() end,
          { key = "open_main", frame = { w = 78, h = 36 }, accessible_name = "打开微信主窗口" }),
      },
    }
  end

  local mentions, pages = 0, { key = "pages" }
  for _, row in ipairs(s.rows) do
    if row.mention then mentions = mentions + 1 end
  end
  local summary = { count .. " 条待处理" }
  if mentions > 0 then
    summary[2], summary[3] = " · ", { text = mentions .. " 条提到我", color = blue }
  end
  for first = 1, math.min(count, 16), 2 do
    pages[#pages + 1] = ui.vstack {
      key = "page:" .. first, spacing = 8, frame = { w = "fill" },
      entry(s.rows[first]), s.rows[first + 1] and entry(s.rows[first + 1]) or nil,
    }
  end
  return {
    active = true, compact = { leading = badge, vertical = badge }, minimal = badge,
    expanded = {
      size = count == 1 and "m" or "l", leading = ui.zstack { key = "source", wx.large },
      center = ui.vstack {
        align = "start", spacing = 2,
        ui.text("微信通知", { style = "title" }),
        ui.text(summary, { style = "subtitle", color = p.color.secondary }),
      },
      trailing = count > 1 and ui.button(ui.text("全部忽略"), function() pending = {}; publish() end,
        { key = "clear", frame = { w = 78, h = 36 }, accessible_name = "忽略岛上的全部积压通知" }) or nil,
      bottom = #pages > 1 and ui.pager(pages) or pages[1],
    },
  }
end

publish = function()
  if inbox then
    inbox:set { rows = pending }
  else
    inbox = island.activity { id = "inbox", channel = "inbox", accent = green,
      state = { rows = pending }, view = inbox_view }
  end
end

local preview_samples = {
  message = { kind = "message", title = "小林", body = "明天一起去骑车吗？", unread = 1, activate = false },
  group = { kind = "group", title = "周末骑行群", sender = "阿远", body = "明早八点在公园门口集合吧", unread = 2, mention = true, activate = false },
  service = { kind = "service", title = "服务号", sender = "顺丰速运", body = "您的快件已签收，感谢使用顺丰", activate = false },
  official = { kind = "official", title = "技术周刊", body = "第 42 期：桌面无障碍自动化实践", activate = false },
}

island.preview(function(request)
  if request.channel == "inbox" then
    local order = { "group", "message", "service", "official" }
    local times = { "10:42", "10:41", "10:38", "10:35" }
    local rows = {}
    for i, key in ipairs(order) do
      local sample = preview_samples[key]
      rows[i] = format_row(sample)
      rows[i].id, rows[i].activate, rows[i].time = key, function() return true end, times[i]
    end
    return { accent = green, view = inbox_view { rows = rows } }
  end
  local sample = preview_samples[request.channel]
  return sample and { accent = green, view = message_view(format_row(sample)) } or nil
end)

dismiss_alert = function(id)
  local active = alerts[id]
  if active then
    alerts[id] = nil
    active.handle:dismiss()
  end
end

dismiss_session = function(id)
  dismiss_alert(id)
  return remove_pending(id) ~= nil
end

local function is_group_join(item)
  -- 4.2.1 的会话 ID 可能只是显示名，群名不带“群”时会归到普通会话。
  local key = item.id:match("^session:%d+:(.*)$") or item.id
  if item.kind ~= "group" and not (item.kind == "message" and key == item.title) then return false end
  -- 只匹配无发言人的完整系统摘要，群成员转述或讨论入群仍正常提醒。
  if item.sender or not item.body or not item.body:find("加入", 1, true) then return false end
  local text = item.body:gsub("“", '"'):gsub("”", '"'):gsub("%s+", "")
  text = text:gsub("。$", ""):gsub("加入了群聊$", "加入群聊")
  return text:match('^"[^"]+"邀请".+"加入群聊$')
      or text:match('^你邀请".+"加入群聊$')
      or text:match('^"[^"]+"通过扫描"[^"]+"分享的二维码加入群聊$')
      or text:match('^"[^"]+"通过扫描你分享的二维码加入群聊$')
end

local function show(item)
  local id = item.id
  -- 已在原生层更新未读基线；跳过系统消息，不覆盖同群已有的真实提醒。
  if not id or id == "" or is_group_join(item) then return false end

  local row = format_row(item)
  if not is_allowed(row) then
    return dismiss_session(id)
  end

  sequence = sequence + 1
  row.sequence, row.time = sequence, os.date("%H:%M")

  local had_pending = remove_pending(id) ~= nil
  if suppress_foreground and item.foreground then
    if had_pending then insert_pending(row); return true end
    return false
  end

  -- 固定使用会话稳定 id：在途横幅命中同 Owner::Alert 原位刷新文本、头像零闪烁；
  -- 点击提醒直接唤醒微信或直达对应会话。
  local handle = island.alert {
    id = id, channel = row.channel, accent = green,
    duration = alert_duration, ttl = math.max(10, alert_duration * 2),
    view = message_view(row),
    on_click = row.activate,
    on_end = function(reason)
      if alerts[id] and alerts[id].sequence == row.sequence then
        alerts[id] = nil
      end
      if reason == "timeout" or reason == "expired" or reason == "preempted" then
        if not is_allowed(row) then return end
        insert_pending(row)
        publish()
      end
    end,
  }
  alerts[id] = {
    sequence = row.sequence,
    channel = row.channel,
    muted = row.muted,
    mention = row.mention,
    handle = handle,
  }
  return had_pending
end

island.on("settings", function(next_settings)
  if type(next_settings) ~= "table" then return end
  sync_settings(next_settings)
  for id, active in pairs(alerts) do
    if not is_allowed(active) then dismiss_alert(id) end
  end
  local changed = false
  for i = #pending, 1, -1 do
    if not is_allowed(pending[i]) then
      table.remove(pending, i)
      changed = true
    end
  end
  if changed then publish() end
end)

publish()

wechat.watch(function(batch)
  local changed = false
  for _, id in ipairs(batch.removed or {}) do
    if dismiss_session(id) then changed = true end
  end
  for _, item in ipairs(batch.added or {}) do changed = show(item) or changed end
  for _, item in ipairs(batch.updated or {}) do changed = show(item) or changed end
  if changed then publish() end
end)
