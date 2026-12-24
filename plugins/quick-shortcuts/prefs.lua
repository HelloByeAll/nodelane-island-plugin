-- 偏好页面：管理快捷方式、分组、面板外观与图标缓存。
local f = require "island.forms"
local model = require "model"

local prefs = island.prefs
local M = {}

local KIND_OPTIONS = {
  { value = "url", label = "网址" },
  { value = "file", label = "文件" },
  { value = "folder", label = "文件夹" },
  { value = "shortcut", label = "快捷方式 (.lnk)" },
  { value = "app", label = "程序 (.exe)" },
}

local ICON_MODE_OPTIONS = {
  { value = "auto", label = "自动获取" },
  { value = "file", label = "本地图片" },
  { value = "url", label = "图片网址" },
  { value = "emoji", label = "Emoji" },
}

local ITEM_SYMBOLS = {
  url = "Globe",
  file = "Document",
  folder = "Folder",
  shortcut = "List",
  app = "List",
}

local function non_empty(max_bytes, label)
  return function(value)
    if type(value) ~= "string" or not value:find("%S") then
      return "请输入" .. label
    end
    if #value > max_bytes then
      return label .. "请控制在 " .. max_bytes .. " 字节以内"
    end
  end
end

local function check_url(value)
  if type(value) ~= "string" or not value:find("%S") then return "请输入网址" end
  if not model.normalize_url(value) then
    return "请输入有效的 http:// 或 https:// 网址"
  end
end

local function group_options(cfg)
  local options = { { value = "", label = "未分组" } }
  local groups = type(cfg.groups) == "table" and cfg.groups or {}
  for i = 1, #groups do
    local group = groups[i]
    if type(group) == "table" and type(group.id) == "string" and group.id ~= "" then
      local name = type(group.name) == "string" and group.name:find("%S") and group.name or ("分组 " .. i)
      options[#options + 1] = { value = group.id, label = name }
    end
  end
  return options
end

local function group_name(cfg, id)
  if type(id) ~= "string" or id == "" then return "未分组" end
  local groups = type(cfg.groups) == "table" and cfg.groups or {}
  for i = 1, #groups do
    local group = groups[i]
    if type(group) == "table" and group.id == id then
      return type(group.name) == "string" and group.name:find("%S") and group.name or "未命名分组"
    end
  end
  return "未分组"
end

function M.mount(hooks)
  local function cfg_now()
    local cfg = hooks.get_cfg()
    return type(cfg) == "table" and cfg or {}
  end

  local group_entities = f.entities {
    key = "groups",
    title = "分组",
    add_label = "添加分组",
    reorderable = true,
    item = function(values)
      local cfg = cfg_now()
      local count = 0
      local items = type(cfg.items) == "table" and cfg.items or {}
      for i = 1, #items do
        if type(items[i]) == "table" and items[i].group == values.id then count = count + 1 end
      end
      local name = type(values.name) == "string" and values.name:find("%S") and values.name or "未命名分组"
      return {
        title = name,
        subtitle = "包含 " .. count .. " 个快捷方式",
        icon = "Folder",
      }
    end,
    editor = f.form {
      title = "编辑分组",
      fields = {
        f.text("name", "分组名称", {
          required = true,
          placeholder = "例如：常用、学习、娱乐",
          validate = non_empty(48, "分组名称"),
        }),
      },
    },
  }

  local item_entities = f.entities {
    key = "items",
    title = "快捷方式",
    add_label = "添加快捷方式",
    reorderable = true,
    searchable = true,
    item = function(values)
      local cfg = cfg_now()
      local kind = type(values.kind) == "string" and values.kind or "url"
      local target = kind == "url" and model.normalize_url(values.url) or values.path
      if type(target) ~= "string" then target = "" end
      local label = group_name(cfg, values.group)
      local name = type(values.name) == "string" and values.name:find("%S") and values.name
        or (target ~= "" and target or "未命名快捷方式")
      local kind_label = model.KIND_LABELS[kind] or kind
      return {
        title = name,
        subtitle = label .. " · " .. kind_label .. " · " .. target,
        icon = ITEM_SYMBOLS[kind] or "Globe",
        badges = {
          prefs.badge { text = label, tone = (type(values.group) == "string" and values.group ~= "") and "accent" or "neutral" },
        },
      }
    end,
    editor = f.form {
      title = "编辑快捷方式",
      fields = {
        f.text("name", "名称", {
          required = true,
          placeholder = "例如：B 站、GitHub、项目文件夹",
          validate = non_empty(64, "名称"),
        }),
        f.select("kind", "类型", {
          default = "url",
          options = KIND_OPTIONS,
        }),
        f.text("url", "网址", {
          required = true,
          placeholder = "例如：https://www.bilibili.com",
          visible_when = function(values) return (values.kind or "url") == "url" end,
          validate = check_url,
        }),
        f.file_picker("path", "文件、文件夹或快捷方式路径", {
          required = true,
          placeholder = "点击选择或输入完整路径",
          directory = function(values) return values.kind == "folder" end,
          visible_when = function(values) return (values.kind or "url") ~= "url" end,
        }),
        f.select("group", "所属分组", {
          default = "",
          source = function(_, done)
            done(group_options(cfg_now()))
          end,
        }),
        f.select("icon_mode", "图标来源", {
          default = "auto",
          options = ICON_MODE_OPTIONS,
        }),
        f.file_picker("icon_file", "自定义图标图片", {
          required = true,
          placeholder = "选择 PNG、JPG、ICO 等图片文件",
          visible_when = { icon_mode = "file" },
        }),
        f.text("icon_url", "自定义图标网址", {
          required = true,
          placeholder = "例如：https://example.com/icon.png",
          visible_when = { icon_mode = "url" },
          validate = function(value)
            if type(value) ~= "string" or not value:find("%S") then return "请输入图标图片网址" end
            if #value > 2048 or not value:match("^[hH][tT][tT][pP][sS]?://[^%s]+$") then
              return "请输入有效的 http:// 或 https:// 图片地址"
            end
          end,
        }),
        f.text("icon_emoji", "Emoji 或字符", {
          required = true,
          placeholder = "例如：🚀 或 W",
          visible_when = { icon_mode = "emoji" },
          validate = non_empty(16, "Emoji 或字符"),
        }),
      },
    },
  }

  local function items_intro()
    return prefs.callout {
      id = "items_intro",
      title = "网址、文件与快捷方式都能以图标展示",
      message = "网址会自动读取网站声明的图标；文件、文件夹和快捷方式使用系统图标。每个条目都可以单独设置分组和自定义图标。修改后岛上会立即更新。",
    }
  end

  local function groups_intro()
    return prefs.callout {
      id = "groups_intro",
      title = "按分组翻页展示",
      message = "分组顺序就是展开面板的翻页顺序，未加入任何分组的条目归入末尾的「未分组」。展开面板最多显示 8 页，每页显示 2 行图标。",
    }
  end

  local function appearance_tab(ctx)
    local cfg = cfg_now()
    local stats = hooks.model.stats()
    local columns = math.floor(tonumber(cfg.columns) or 6)
    local per_page = columns * 2
    return prefs.stack {
      id = "appearance_root",
      children = {
        prefs.section {
          id = "look_section",
          title = "展开面板外观",
          children = {
            prefs.setting { key = "columns" },
            prefs.setting { key = "show_names" },
          },
        },
        prefs.section {
          id = "icon_section",
          title = "图标获取与缓存",
          description = "网站图标按「页面声明的图标 → 站点根目录 favicon.ico → 在线图标服务兜底」的顺序获取，并缓存在本机，下次启动直接显示。",
          children = {
            prefs.setting { key = "online_favicon" },
            prefs.row {
              id = "cache_row",
              icon = "Refresh",
              title = "图标缓存",
              description = ("已就绪 %d 个 · 加载中 %d 个 · 失败 %d 个（共 %d 个条目，%d 个分组）"):format(
                stats.ok, stats.loading, stats.error, stats.total, stats.groups),
              trailing = prefs.action {
                id = "refresh_icons",
                label = "清除并重取",
                icon = "Refresh",
                on_click = function()
                  hooks.model.refresh_all()
                  ctx.session:set {}
                end,
              },
            },
          },
        },
        prefs.callout {
          id = "layout_note",
          title = "当前版面",
          message = ("每页最多显示 %d 个图标（%d 列 × 2 行）。分组较多时请合并或调整顺序，确保常用分组落在前 8 页内。"):format(
            per_page, columns),
        },
      },
    }
  end

  return f.page {
    tabs = {
      { id = "items", title = "快捷方式", children = { items_intro, item_entities } },
      { id = "groups", title = "分组", children = { groups_intro, group_entities } },
      { id = "appearance", title = "外观与图标", children = { appearance_tab } },
    },
  }
end

return M
