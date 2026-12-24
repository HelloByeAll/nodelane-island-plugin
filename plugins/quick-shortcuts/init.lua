--[[
==IslandPlugin==
@id          quick-shortcuts
@name        快捷打开
@description 把常用网址、文件和快捷方式收进灵动岛，自动获取图标并支持自定义图标与分组
@version     0.1.1
@author      NodeLane
@api         1
@min_host    0.4.13
@icon        quick-shortcuts.store/icon.png
@tags        效率 快捷方式 文件夹 网址
==/IslandPlugin==

==Settings==
[groups]
type = "custom"
label = "快捷方式分组"
default = []

[items]
type = "custom"
label = "快捷方式"
default = []

[columns]
type = "select"
label = "每行图标数"
default = 6
style = "segmented"
options = [
  { value = 4, label = "4 列" },
  { value = 5, label = "5 列" },
  { value = 6, label = "6 列" },
]

[show_names]
type = "toggle"
label = "在图标下方显示名称"
default = true

[online_favicon]
type = "toggle"
label = "在线图标服务兜底"
description = "网站自身没有可用图标时，先读取上级域名的 favicon，再尝试 DuckDuckGo 与 Google 的图标服务。关闭后只读取站点自身与上级域名图标。"
default = true
==/Settings==

==Channels==
quick_shortcuts = { kind = "activity", label = "快捷打开", resident = "always", description = "展开后按分组展示网址、文件和快捷方式图标，点击即可打开。" }
==/Channels==
]]
local model = require "model"
local view = require "view"
local prefs = require "prefs"

local cfg = island.settings
local rev = 0
local notice_timer
local act

local function cancel_notice()
  if notice_timer then
    notice_timer:cancel()
    notice_timer = nil
  end
end

local function set_notice(message)
  cancel_notice()
  if not act then return end
  act:set { notice = message }
  notice_timer = island.after(2600, function()
    notice_timer = nil
    if act and act.state.notice then act:set { notice = false } end
  end)
end

local hooks = {
  model = model,
  refresh = function()
    model.refresh_all()
  end,
  set_page = function(page)
    if act then act:set { page = page } end
  end,
  open = function(item)
    local ok, message = model.open(item)
    if ok then
      if act.state.notice then
        cancel_notice()
        act:set { notice = false }
      end
    else
      set_notice(message or "无法打开目标")
    end
  end,
}

model.init {
  on_change = function()
    rev = rev + 1
    if act then act:set { revision = rev } end
  end,
}

island.on("unload", function()
  cancel_notice()
  model.shutdown()
end)

-- 先同步设置再发布活动，首份快照就包含已配置的条目，不闪空面板。
model.sync(cfg)

act = island.activity {
  id = "main",
  channel = "quick_shortcuts",
  state = { revision = 0, page = 1, notice = false },
  view = function(state)
    return view.build(state, hooks)
  end,
}

island.on("settings", function(next_cfg)
  cfg = next_cfg or island.settings
  cancel_notice()
  if act.state.page ~= 1 or act.state.notice then
    act:set { page = 1, notice = false }
  end
  model.sync(cfg)
end)

island.preferences {
  mount = prefs.mount {
    get_cfg = function() return cfg end,
    model = model,
  },
}

island.preview(function(request)
  if request.kind == "activity" and request.channel == "quick_shortcuts" then
    return { view = view.build(act.state, hooks) }
  end
end)
