-- 系统时间三页签偏好页：
-- 1. 胶囊与格式（实时灵动岛预览、多种时间预设、自定义格式模板与占位符语法表）
-- 2. 节假日与倒计时（默认关注目标、节日类别开关、自定义节日/农历生日/纪念日实体管理）
-- 3. 外观与报时（强调色、昼夜与佳节全幅氛围背景、月历周起始日、整点报时轻提示）
local cal = require "calendar"
local fmt = require "format"
local skins = require "skins"
local views = require "views"
local f = require "island.forms"

local prefs = island.prefs

local M = {}

local LUNAR_MONTH_LABELS = {
  "正月 (1)", "二月 (2)", "三月 (3)", "四月 (4)", "五月 (5)", "六月 (6)",
  "七月 (7)", "八月 (8)", "九月 (9)", "十月 (10)", "冬月 (11)", "腊月 (12)",
}

local function custom_event_summary(ev, snap)
  local kind = ev.calendar or "solar"
  local m = tonumber(ev.month) or 1
  local d = tonumber(ev.day) or 1
  local sub
  if kind == "lunar" then
    sub = string.format("农历每年 · %s 月 %d 日", LUNAR_MONTH_LABELS[m] or tostring(m), d)
  elseif kind == "monthly" then
    sub = string.format("每月固定 · 每月 %d 日", d)
  elseif kind == "once" then
    sub = "单次目标 · " .. tostring(ev.once_date or "")
  else
    sub = string.format("公历每年 · %02d 月 %02d 日", m, d)
  end

  local badges = {}
  local list = cal.upcoming_events(snap, {
    custom_events = { {
      id = ev.id or "preview",
      name = ev.name or "纪念日",
      calendar = kind,
      month = m,
      day = d,
      once_date = ev.once_date,
      enabled = true,
    } },
    include_traditional = false,
    include_public = false,
    include_solar_terms = "none",
  }, "custom:" .. tostring(ev.id or "preview"))

  local hit
  for _, item in ipairs(list) do
    if item.category == "custom" then hit = item; break end
  end
  if hit then
    local txt = hit.days_left == 0 and "今天"
      or (hit.days_left == 1 and "明天" or ("还有 " .. hit.days_left .. " 天"))
    badges[#badges + 1] = prefs.badge {
      text = txt,
      tone = hit.days_left <= 3 and "warning" or "accent",
    }
  elseif kind == "once" then
    badges[#badges + 1] = prefs.badge { text = "已过期", tone = "neutral" }
  end

  return {
    title = fmt.clean_line(ev.name, "未命名纪念日"),
    subtitle = sub,
    icon = "Calendar",
    badges = badges,
  }
end

local function build_focus_options(cfg)
  local opts = cal.builtin_festival_options()
  local customs = type(cfg.custom_events) == "table" and cfg.custom_events or {}
  for i, ev in ipairs(customs) do
    if type(ev) == "table" and ev.enabled ~= false and type(ev.name) == "string" and ev.name:find("%S") then
      opts[#opts + 1] = {
        value = "custom:" .. tostring(ev.id or i),
        label = "自定义 · " .. fmt.clean_line(ev.name, "纪念日"),
      }
    end
  end
  return opts
end

function M.create_mount(hooks)
  local custom_entities = f.entities {
    key = "custom_events",
    title = "自定义节日、生日与倒数日",
    add_label = "添加纪念日",
    toggleable = true,
    reorderable = true,
    searchable = true,
    item = function(v)
      local now_state = hooks.current_state()
      return custom_event_summary(v, now_state.snap)
    end,
    editor = f.form {
      title = "编辑节日或纪念日",
      fields = {
        f.text("name", "名称", {
          required = true,
          placeholder = "例如：妈妈生日、发薪日、结婚纪念日、考研",
          validate = function(v)
            if type(v) ~= "string" or not v:find("%S") then return "请输入节日或纪念日名称" end
            if #v > 48 then return "名称请控制在 48 字节以内" end
          end,
        }),
        f.search_select("calendar", "历法与重复方式", {
          default = "solar",
          searchable = false,
          options = {
            { value = "solar", label = "公历每年（固定月日）" },
            { value = "lunar", label = "农历每年（传统/生日）" },
            { value = "monthly", label = "每月固定日（如发薪）" },
            { value = "once", label = "单次指定公历日期" },
          },
        }),
        f.number("month", "月份 (1–12)", {
          default = 1, min = 1, max = 12, step = 1,
          visible_when = function(v) return v.calendar == "solar" or v.calendar == "lunar" end,
        }),
        f.number("day", "日期 (1–31)", {
          default = 1, min = 1, max = 31, step = 1,
          visible_when = function(v) return v.calendar ~= "once" end,
        }),
        f.text("once_date", "目标公历日期 (YYYY-MM-DD)", {
          default = "2027-01-01",
          placeholder = "例如：2027-06-07",
          visible_when = { calendar = "once" },
          validate = function(v)
            if not cal.parse_ymd(v) then
              return "请填写 1900–2100 范围内的有效日期，格式 YYYY-MM-DD"
            end
          end,
        }),
      },
      validate = function(v)
        local kind = v.calendar or "solar"
        local m = tonumber(v.month) or 1
        local d = tonumber(v.day) or 1
        if math.floor(m) ~= m or math.floor(d) ~= d then
          return "月份与日期必须为整数"
        end
        if kind == "lunar" and (d < 1 or d > 30) then
          return { day = "农历日期范围为 1–30（大月三十遇小月会自动取月末）" }
        elseif kind == "solar" then
          local max_d = (m == 2) and 29 or cal.days_in_solar_month(2026, m)
          if d < 1 or d > max_d then
            return { day = string.format("%d 月最多 %d 天", m, max_d) }
          end
        end
      end,
    },
  }

  local function render_display_tab()
    local cfg = hooks.get_cfg()
    local st = hooks.current_state()
    local snap, focused = st.snap, st.focused
    local time_txt = fmt.format_primary_time(snap, focused, cfg)
    local extra_txt = fmt.format_compact_extra(snap, focused, cfg) or "（仅显示时间）"
    local copy_txt = fmt.format_copy_text(snap, focused, st.epoch, cfg)

    return prefs.stack {
      id = "display_root",
      children = {
        prefs.section {
          id = "sec_preview",
          title = "实时灵动岛效果预览",
          description = "下方预览随当前时间格式、胶囊布局、表盘样式与主题色实时联动。",
          children = {
            prefs.island_preview {
              id = "live_island_preview",
              accent = skins.accent(snap, cfg),
              view = views.activity_view(st, cfg, nil, true),
            },
            prefs.summary_strip {
              id = "fmt_summary",
              items = {
                { label = "胶囊主时间", value = time_txt, icon = "Clock", tone = "accent" },
                { label = "胶囊附加项", value = extra_txt, icon = "Calendar" },
                { label = "复制按钮输出", value = copy_txt, icon = "Copy" },
              },
            },
          },
        },
        prefs.section {
          id = "sec_format",
          title = "时间格式与胶囊自由定制",
          children = {
            prefs.setting { key = "time_format" },
            prefs.setting { key = "custom_format", visible = (cfg.time_format == "custom") },
            prefs.setting { key = "compact_extra" },
            prefs.setting { key = "compact_custom", visible = (cfg.compact_extra == "custom") },
            prefs.setting { key = "compact_layout" },
            prefs.setting { key = "leading_style" },
            prefs.setting { key = "analog_seconds", visible = ((cfg.leading_style or "analog") == "analog") },
            prefs.setting { key = "blink_colon" },
            prefs.setting { key = "show_work_badge" },
            prefs.setting { key = "copy_format" },
            prefs.setting { key = "copy_custom", visible = (cfg.copy_format == "custom") },
          },
        },
        prefs.detail {
          id = "sec_tpl_doc",
          title = "自定义格式模板占位符速查表",
          description = "在「自定义时间模板」或「自定义胶囊附加模板」中自由组合以下标记；用英文方括号 [文字] 可原样输出任意字母。",
          children = {
            prefs.table {
              id = "placeholder_table",
              columns = { "占位符", "含义说明", "示例输出" },
              rows = fmt.PLACEHOLDER_ROWS,
            },
          },
        },
      },
    }
  end

  local function render_festival_overview(ctx)
    local cfg = hooks.get_cfg()
    local st = hooks.current_state()
    local focused = st.focused
    local opts = build_focus_options(cfg)
    local cur_val = cfg.focus_festival or "auto"
    local valid = false
    for _, o in ipairs(opts) do
      if o.value == cur_val then valid = true; break end
    end
    if not valid then cur_val = "auto" end

    local days_str = not focused and "—"
      or (focused.days_left == 0 and "今天" or (focused.days_left .. " 天"))

    local hol = hooks.holiday_status and hooks.holiday_status() or {
      syncing = false, detail = "内置与本机缓存就绪", years_text = "2025 / 2026 / 2027",
    }

    return prefs.stack {
      id = "fest_top",
      children = {
        prefs.summary_strip {
          id = "cd_strip",
          items = {
            {
              label = "当前关注目标",
              value = focused and focused.name or "暂无",
              sub = st.is_pinned and "已手动指定关注" or "自动追踪最近节日",
              icon = "Calendar",
              tone = "accent",
            },
            {
              label = "目标日期",
              value = focused and focused.date_text or "—",
              sub = focused and ("农历" .. focused.lunar_text .. " · " .. focused.wday) or nil,
            },
            {
              label = "剩余时间",
              value = days_str,
              sub = focused and focused.holiday_span or nil,
              tone = (focused and focused.days_left <= 3) and "warning" or "positive",
            },
          },
        },
        prefs.section {
          id = "sec_cd_opts",
          title = "倒计时目标与节假日数据源",
          description = "农历、二十四节气与传统节日由本地天文万年历（1900–2100）实时推算；国务院法定放假与调休安排支持联网自动同步并缓存至本机。",
          children = {
            prefs.setting { key = "sync_holidays" },
            prefs.row {
              id = "holiday_sync_row",
              icon = "Sync",
              title = "国务院放假调休已覆盖：" .. (hol.years_text ~= "" and hol.years_text or "2025–2027"),
              description = hol.detail,
              trailing = prefs.action {
                id = "btn_sync_holidays",
                label = hol.syncing and "同步中" or "立即同步",
                icon = "Refresh",
                loading = hol.syncing,
                on_click = function()
                  if hooks.sync_holidays_now then hooks.sync_holidays_now() end
                  ctx.session:set {}
                end,
              },
            },
            prefs.search_select {
              id = "focus_select",
              label = "默认关注的倒计时目标",
              value = cur_val,
              searchable = true,
              options = opts,
              on_change = function(val)
                ctx.config.set("focus_festival", val)
                hooks.clear_runtime_focus()
                ctx.session:set {}
              end,
            },
            prefs.setting { key = "countdown_precision" },
            prefs.setting { key = "include_traditional" },
            prefs.setting { key = "include_solar_terms" },
            prefs.setting { key = "include_public" },
          },
        },
      },
    }
  end

  local function render_appearance_tab()
    local cfg = hooks.get_cfg()
    local skin_mode = cfg.skin_mode or "auto"
    local skin_id = type(cfg.skin_holiday) == "string" and skins.get(cfg.skin_holiday) and cfg.skin_holiday or "spring"
    local skin_children = {
      prefs.setting { key = "skin_mode" },
      prefs.setting { key = "skin_holiday", visible = skin_mode == "fixed" },
      prefs.setting { key = "skin_accent", visible = skin_mode ~= "off" },
      prefs.setting { key = "skin_card", visible = skin_mode ~= "off" },
      prefs.setting { key = "skin_capsule", visible = skin_mode ~= "off" },
    }
    if skin_mode ~= "off" then
      local preview_cfg = {}
      for k, v in pairs(cfg) do preview_cfg[k] = v end
      preview_cfg.skin_mode = "fixed"
      preview_cfg.skin_holiday = skin_id
      local preview_state = hooks.current_state()
      skin_children[#skin_children + 1] = prefs.island_preview {
        id = "skin_island_preview",
        accent = skins.accent(preview_state.snap, preview_cfg),
        view = views.activity_view(preview_state, preview_cfg, nil, true),
      }
    end
    return prefs.stack {
      id = "appear_root",
      children = {
        prefs.section {
          id = "sec_card_look",
          title = "展开卡片外观与日历样式",
          children = {
            prefs.setting { key = "calendar_view" },
            prefs.setting { key = "week_start" },
            prefs.setting { key = "accent" },
            prefs.setting { key = "show_backdrop" },
            prefs.setting { key = "expanded_seconds" },
          },
        },
        prefs.section {
          id = "sec_skin",
          title = "节日皮肤",
          description = "节日当天自动切换强调色、表盘、展开卡片装饰与收起胶囊主岛背景，可逐项开关；下方预览当前选中皮肤。",
          children = skin_children,
        },
        prefs.section {
          id = "sec_hourly",
          title = "整点报时轻提示",
          description = "开启后每逢整点弹出简短的传统时辰与当前时刻轻提示，亦可在「渠道与诊断」单独调整报时打扰等级。",
          children = {
            prefs.setting { key = "hourly_chime" },
            prefs.setting { key = "chime_quiet_night", visible = (cfg.hourly_chime == true) },
          },
        },
      },
    }
  end

  local base_mount = f.page {
    tabs = {
      { id = "display", title = "胶囊与格式", children = { render_display_tab } },
      { id = "festivals", title = "节假日与倒计时", children = { render_festival_overview, custom_entities } },
      { id = "appearance", title = "外观与报时", children = { render_appearance_tab } },
    },
    close = function()
      hooks.set_session(nil)
    end,
  }

  return function(ctx)
    hooks.set_session(ctx.session)
    return base_mount(ctx)
  end
end

return M
