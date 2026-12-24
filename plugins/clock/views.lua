-- 直观可点击双历与节假日倒计时视图：
-- 首页默认采用「三周全景双行大格日历」（公历 + 农历/节气/节日 + 法定休/班角标一目了然，全格支持点击查日），
-- 亦可在设置中切换为「整月全景双历」；次页为节假日与自定义纪念日精确倒计时看板。
local cal = require "calendar"
local fmt = require "format"
local skins = require "skins"
local p = require "island.presentation"

local ui = island.ui
local color = p.color
local GOLD, ICE, GREEN, AMBER, CORAL = "#FFD479", "#D9F2FF", "#30D158", "#FF9F0A", "#FF6B6B"

local M = {}

local function with_alpha(hex, ratio)
  if type(hex) ~= "string" or #hex < 7 then return "#5AC8FA33" end
  local base_a = (#hex >= 9 and tonumber(hex:sub(8, 9), 16)) or 255
  return hex:sub(1, 7) .. string.format("%02X", math.floor(base_a * ratio + 0.5))
end

-- 将主题色与深色底混合为不透明深色卡片内芯，用于绘制无锯齿圆角描边
local function dark_tint(hex, mix)
  if type(hex) ~= "string" or #hex < 7 then return "#0E2030" end
  local r = tonumber(hex:sub(2, 3), 16) or 90
  local g = tonumber(hex:sub(4, 5), 16) or 200
  local b = tonumber(hex:sub(6, 7), 16) or 250
  local nr = math.floor(12 * (1 - mix) + r * mix + 0.5)
  local ng = math.floor(15 * (1 - mix) + g * mix + 0.5)
  local nb = math.floor(22 * (1 - mix) + b * mix + 0.5)
  return string.format("#%02X%02X%02X", nr, ng, nb)
end

local function disc(g, x, y, r, tint)
  g:rect(x - r, y - r, r * 2, r * 2, { corner = r, color = tint })
end

-- 皮肤调色板：未命中节日皮肤时返回 nil，各绘制函数保持原配色。
local function skin_palette(skin)
  if not skin then return nil end
  local c = skin.colors or {}
  local dial = c.dial or skin.accent
  return {
    rim = with_alpha(dial, 0.75),
    tick = "#FFFFFFD9",
    tick_minor = with_alpha(dial, 0.5),
    hand = color.primary,
    minute = "#EBEBF5E6",
    second = dial,
    hub = dial,
    emblem_head = c.emblem_head or "#E0483E",
    emblem_body = c.emblem_body or "#171A21",
    note = dial,
  }
end

-- 极简现代腕表表盘
function M.analog_dial(hour, min, sec, show_sec, side, accent, key, palette)
  local cx, cy = side / 2, side / 2
  local r = side / 2 - 1.2
  local h_ang = (((hour % 12) + min / 60.0) / 12.0) * math.pi * 2 - math.pi / 2
  local m_ang = ((min + (show_sec and (sec / 60.0) or 0)) / 60.0) * math.pi * 2 - math.pi / 2
  local s_ang = (sec / 60.0) * math.pi * 2 - math.pi / 2
  local large = side >= 40
  local rim_color = (palette and palette.rim) or (large and "#FFFFFF2B" or with_alpha(accent, 0.70))
  local tick_color = (palette and palette.tick) or "#FFFFFFCC"
  local tick_minor = (palette and palette.tick_minor) or "#FFFFFF38"
  local hand_color = (palette and palette.hand) or color.primary
  local minute_color = (palette and palette.minute) or "#EBEBF5E6"
  local second_color = (palette and palette.second) or accent
  local hub_color = (palette and palette.hub) or (show_sec and accent or color.primary)

  return ui.canvas(side, side, function(g)
    if large then
      disc(g, cx, cy, r, "#FFFFFF07")
    end
    g:arc(cx, cy, r, 0, 360, {
      width = large and 1.35 or 1.15,
      color = rim_color,
    })

    local ticks = large and 12 or 4
    for i = 0, ticks - 1 do
      local step = i * (12 / ticks)
      local a = (step / 12.0) * math.pi * 2 - math.pi / 2
      local cardinal = (step % 3 == 0)
      local outer = r - (large and 2.5 or 1.6)
      local inner = outer - (cardinal and (large and 3.8 or 2.0) or 2.0)
      g:line(
        cx + inner * math.cos(a), cy + inner * math.sin(a),
        cx + outer * math.cos(a), cy + outer * math.sin(a),
        {
          width = cardinal and (large and 1.5 or 1.1) or 0.95,
          color = cardinal and tick_color or tick_minor,
        }
      )
    end

    local h_len = r * 0.46
    local m_len = r * 0.70
    g:line(cx, cy, cx + h_len * math.cos(h_ang), cy + h_len * math.sin(h_ang),
      { width = large and 2.2 or 1.55, color = hand_color })
    g:line(cx, cy, cx + m_len * math.cos(m_ang), cy + m_len * math.sin(m_ang),
      { width = large and 1.6 or 1.25, color = minute_color })

    if show_sec then
      local s_len = r * 0.78
      local tail = r * 0.18
      g:line(
        cx - tail * math.cos(s_ang), cy - tail * math.sin(s_ang),
        cx + s_len * math.cos(s_ang), cy + s_len * math.sin(s_ang),
        { width = large and 1.15 or 0.9, color = second_color }
      )
    end
    disc(g, cx, cy, large and 2.0 or 1.35, hub_color)
  end, { key = key or "dial", transition = "none" })
end

-- 精致日历页卡片图标（利用 clip 精确分割顶栏与页身，消除透明叠色接缝）
function M.calendar_emblem(month, day, side, key, palette)
  local large = side >= 40
  local corner = large and 13 or 5.5
  local head_h = large and 17 or 6
  local head_color = (palette and palette.emblem_head) or "#E0483E"
  local body_color = (palette and palette.emblem_body) or "#171A21"

  local bg = ui.canvas(side, side, function(g)
    g:rect(0, 0, side, side, { corner = corner, color = "#FFFFFF22" })
    g:clip(0.8, 0.8, side - 1.6, head_h - 0.8, function(gc)
      gc:rect(0.8, 0.8, side - 1.6, side - 1.6, { corner = corner - 0.8, color = head_color })
    end)
    g:clip(0.8, head_h, side - 1.6, side - head_h - 0.8, function(gc)
      gc:rect(0.8, 0.8, side - 1.6, side - 1.6, { corner = corner - 0.8, color = body_color })
    end)
  end, { transition = "none" })

  if not large then
    return ui.zstack {
      key = key or "dial",
      frame = { w = side, h = side },
      bg,
      ui.text(tostring(day), {
        style = "caption",
        color = color.primary,
        padding = { top = 4 },
        transition = "numeric",
      }),
    }
  end

  return ui.zstack {
    key = key or "dial",
    frame = { w = side, h = side },
    bg,
    ui.vstack {
      frame = { w = side, h = side },
      spacing = 0,
      ui.zstack {
        frame = { w = side, h = head_h },
        ui.text(month .. "月", { style = "caption", color = "#FFFFFF", transition = "numeric" }),
      },
      ui.zstack {
        frame = { w = side, h = side - head_h },
        ui.text(tostring(day), { style = "kpi", color = "#FFFFFF", transition = "numeric" }),
      },
    },
  }
end

-- 日夜时段图标
function M.period_icon(is_daytime, side, accent, key, palette)
  return ui.canvas(32, 32, function(g)
    if is_daytime then
      for i = 1, 8 do
        local a = math.pi * i / 4
        g:line(
          16 + 10.5 * math.cos(a), 16 + 10.5 * math.sin(a),
          16 + 13.5 * math.cos(a), 16 + 13.5 * math.sin(a),
          { width = 1.8, color = GOLD }
        )
      end
      disc(g, 16, 16, 7.2, g:linear_gradient(16, 8, 16, 24, { { 0, "#FFF6BD" }, { 1, "#FF9F0A" } }))
    else
      local pts = {}
      local function arc(cx, cy, r, from, to)
        for i = 0, 16 do
          local a = from + (to - from) * i / 16
          pts[#pts + 1] = { cx + r * math.cos(a), cy + r * math.sin(a) }
        end
      end
      local ang, half = -math.pi / 4, math.acos(0.58 / math.sqrt(2))
      arc(15, 17, 9.8, ang + half, ang + math.pi * 2 - half)
      arc(20.6, 11.4, 9.8, ang + math.pi + half, ang + math.pi - half)
      g:fill(pts, { color = ICE })
      disc(g, 24, 8, 1.6, (palette and palette.note) or accent)
    end
  end, { key = key or "dial", frame = { w = side, h = side } })
end

-- 克制的左上角微光氛围背景；启用节日卡片背景时叠加静态装饰。
local cached_bg_sig, cached_bg_view
local function build_backdrop(snap, accent, skin)
  local festive = snap.primary_festival and snap.primary_festival.category == "statutory" or false
  local glow_tint = (skin and (skin.colors and skin.colors.glow or skin.accent))
    or (festive and CORAL or accent)
  local sig = glow_tint .. "|" .. (skin and skin.id or "")
  if cached_bg_sig == sig and cached_bg_view then return cached_bg_view end

  cached_bg_view = ui.canvas(480, 260, function(g)
    g:rect(0, 0, 480, 260, {
      color = g:radial_gradient(64, 42, 195, {
        { 0, with_alpha(glow_tint, 0.14) },
        { 0.55, with_alpha(glow_tint, 0.04) },
        { 1, "#00000000" },
      }),
    })
    if skin then skins.paint(g, 480, 260, skin) end
  end, { key = skin and ("clock_bg:" .. skin.id) or "clock_bg" })
  cached_bg_sig = sig
  return cached_bg_view
end

-- 收起胶囊（主岛）节日背景：横排与竖排窄胶囊各用适配画幅。
local cached_capsule = {}
local function build_capsule(skin, vertical)
  if not skin then return nil end
  local sig = (vertical and "v:" or "h:") .. skin.id
  if cached_capsule[sig] then return cached_capsule[sig] end
  local w, h = vertical and 34 or 640, vertical and 120 or 34
  local view = ui.canvas(w, h, function(g)
    skins.paint_capsule(g, w, h, skin, vertical)
  end, { key = "clock_capsule:" .. sig })
  cached_capsule[sig] = view
  return view
end

local function build_leading_glyph(snap, cfg, accent, side, force_sec, skin)
  local style = cfg.leading_style or "calendar"
  if style == "none" then return nil end
  local palette = skin_palette(skin)
  if style == "calendar" then
    return M.calendar_emblem(snap.month, snap.day, side, "dial", palette)
  elseif style == "icon" then
    return ui.symbol("Clock", { key = "dial", size = math.min(20, side), color = (palette and palette.note) or accent })
  elseif style == "period" then
    return M.period_icon(snap.is_daytime, side, accent, "dial", palette)
  end
  local show_sec = force_sec or (cfg.analog_seconds == true)
  return M.analog_dial(snap.hour, snap.min, snap.sec, show_sec, side, accent, "dial", palette)
end

-- 生成选中日期的直观状态说明（当日显示节气与最近节日倒计时，点选其他日显示该日公农历、节日休假与距今天数）
local function format_selected_summary(sel, snap, focused)
  if not sel or sel.jdn == snap.jdn then
    local term_part = snap.today_term and ("今日" .. snap.today_term.name)
      or (snap.season_note or (snap.term_window.current.name .. "第" .. (snap.term_window.days_since + 1) .. "天"))
    if focused then
      local cd = focused.days_left == 0 and ("今天" .. focused.name)
        or (focused.days_left == 1 and ("明天" .. focused.name) or ("距" .. focused.name .. " " .. focused.days_left .. "天"))
      return term_part .. "  ·  " .. cd, false
    end
    return term_part, false
  end

  local d = sel.delta_days
  local dist = d == 1 and "明天"
    or (d == -1 and "昨天" or (d > 0 and (d .. "天后") or ("已过" .. (-d) .. "天")))
  local fest = (sel.festivals[1] and sel.festivals[1].name)
    or (sel.term and sel.term.name)
    or nil
  local work = sel.holiday_span or (sel.work_tag == "休" and "休假" or (sel.work_tag == "班" and "补班" or nil))

  local parts = {
    string.format("%d/%d %s", sel.month, sel.day, sel.wday_short),
    sel.lunar.month_day_name,
  }
  if fest and fest ~= sel.lunar.month_day_name then parts[#parts + 1] = fest end
  if work then parts[#parts + 1] = work end
  parts[#parts + 1] = dist
  return table.concat(parts, " · "), true
end

local function sub_label_color(cell, accent, dim)
  if dim then return "#EBEBF526" end
  if cell.sub_kind == "statutory" then return CORAL end
  if cell.sub_kind == "term" or cell.sub_kind == "traditional" then return accent end
  if cell.is_today then return "#DDF4FF" end
  if cell.sub_kind == "lunar_month" then return "#EBEBF5B8" end
  if cell.sub_kind == "public" then return "#EBEBF5A8" end
  return "#EBEBF575"
end

-- 首页方案 A（默认）：三周全景双行大格可点击日历（每格上下显示「公历 + 休/班」与「农历/节气/节日」）
local function render_three_weeks_calendar(state, cfg, accent, handlers)
  local snap = state.snap
  local page_off = state.cal_week_offset or 0
  local sel_jdn = state.cal_selected_jdn or snap.jdn
  local grid = cal.three_weeks_grid(snap.jdn, page_off, cfg.week_start == "sunday", sel_jdn)
  local sel = grid.selected

  local at_home = (page_off == 0 and sel_jdn == snap.jdn)
  local summary_txt, is_inspecting = format_selected_summary(sel, snap, state.focused)

  local prev_fn = handlers and handlers.on_cal_prev or nil
  local next_fn = handlers and handlers.on_cal_next or nil
  local today_fn = (not at_home and handlers and handlers.on_cal_today) or nil

  local cw, ch, gx, gy = 59, 33, 3, 2.5
  local total_w = 7 * cw + 6 * gx -- 431
  local total_h = 3 * ch + 2 * gy -- 104
  local today_fill = dark_tint(accent, 0.24)

  local toolbar = ui.hstack {
    frame = { w = total_w, h = 20 },
    spacing = 3,
    align = "center",
    ui.button(ui.symbol("ChevronLeft", { size = 11, color = color.secondary }), prev_fn, {
      key = "cal_prev", disabled = not prev_fn, shrink = false,
      frame = { w = 22, h = 20 }, accessible_name = "上一页日历",
    }),
    ui.button(ui.symbol("ChevronRight", { size = 11, color = color.secondary }), next_fn, {
      key = "cal_next", disabled = not next_fn, shrink = false,
      frame = { w = 22, h = 20 }, accessible_name = "下一页日历",
    }),
    ui.button(
      ui.text("今", { style = "caption", color = at_home and color.disabled or accent, transition = "none" }),
      today_fn,
      {
        key = "cal_today", disabled = not today_fn, shrink = false,
        frame = { w = 24, h = 20 }, accessible_name = "回到今天",
      }
    ),
    ui.text(grid.range_label, {
      key = "cal_range",
      style = "metric",
      color = color.primary,
      padding = { left = 4 },
      shrink = false,
      transition = "none",
    }),
    ui.spacer(4),
    ui.text(summary_txt, {
      key = "cal_summary",
      style = "caption",
      color = is_inspecting and accent or color.secondary,
      layout_priority = -1,
      transition = "none",
    }),
  }

  local head_cols = { spacing = gx }
  for i, hname in ipairs(grid.headers) do
    local wknd = (hname == "六" or hname == "日")
    head_cols[i] = ui.zstack {
      frame = { w = cw, h = 14 },
      ui.text(hname, { style = "caption", color = wknd and "#EBEBF590" or "#EBEBF555" }),
    }
  end

  -- 用双层圆角矩形绘制平滑无锯齿圆角边框与休假底色，配合透明 ui.button 实现全格可点击且无胶囊圆框杂乱感
  local tiles_bg = ui.canvas(total_w, total_h, function(g)
    for r = 1, 3 do
      for c = 1, 7 do
        local cell = grid.weeks[r][c]
        local x = (c - 1) * (cw + gx)
        local y = (r - 1) * (ch + gy)
        if cell.is_today then
          g:rect(x, y, cw, ch, { corner = 8.5, color = accent })
          g:rect(x + 1.4, y + 1.4, cw - 2.8, ch - 2.8, { corner = 7.1, color = today_fill })
        elseif cell.is_selected then
          g:rect(x, y, cw, ch, { corner = 8.5, color = "#FFFFFFA8" })
          g:rect(x + 1.3, y + 1.3, cw - 2.6, ch - 2.6, { corner = 7.2, color = "#1C2029" })
        elseif cell.work_tag == "休" then
          g:rect(x, y, cw, ch, { corner = 8.5, color = "#30D15817" })
        elseif cell.work_tag == "班" then
          g:rect(x, y, cw, ch, { corner = 8.5, color = "#FF9F0A17" })
        else
          g:rect(x, y, cw, ch, { corner = 8.5, color = "#FFFFFF09" })
        end
      end
    end
  end, { key = "cal_tiles_bg", transition = "none" })

  local rows = { spacing = gy }
  local can_click = handlers and handlers.on_cal_select ~= nil
  for r = 1, 3 do
    local cols = { spacing = gx }
    for c = 1, 7 do
      local cell = grid.weeks[r][c]
      local show_m = (cell.day == 1 and grid.span_months) or (r == 1 and c == 1 and grid.span_months)
      local d_str = show_m and (cell.month .. "/" .. cell.day) or tostring(cell.day)
      local d_col = cell.is_today and "#FFFFFF"
        or (cell.is_weekend and "#EBEBF5BD" or "#FFFFFF")

      local top_spans = { { text = d_str, color = d_col } }
      if cell.work_tag then
        top_spans[#top_spans + 1] = {
          text = " " .. cell.work_tag,
          color = cell.work_tag == "休" and GREEN or AMBER,
        }
      end

      local inner = ui.vstack {
        spacing = 0,
        align = "center",
        ui.text(top_spans, { style = "metric", transition = "none" }),
        ui.text(cell.full_sub, {
          style = "caption",
          color = sub_label_color(cell, accent, false),
          transition = "none",
        }),
      }

      local slot_key = string.format("c3:%d:%d", r, c)
      if can_click then
        cols[c] = ui.button(inner, function()
          handlers.on_cal_select(cell.year, cell.month, cell.jdn)
        end, {
          key = slot_key,
          accent = "#00000000",
          frame = { w = cw, h = ch },
          accessible_name = string.format("%d月%d日 %s", cell.month, cell.day, cell.full_sub),
        })
      else
        cols[c] = ui.zstack { key = slot_key, frame = { w = cw, h = ch }, inner }
      end
    end
    rows[r] = ui.hstack(cols)
  end

  return ui.vstack {
    key = "calendar",
    spacing = 1,
    toolbar,
    ui.hstack(head_cols),
    ui.zstack {
      frame = { w = total_w, h = total_h },
      tiles_bg,
      ui.vstack(rows),
    },
  }
end

-- 首页方案 B（可选整月模式）：自动 5/6 行全宽可点击双历
local function render_full_month_calendar(state, cfg, accent, handlers)
  local snap = state.snap
  local cal_y = state.cal_year or snap.year
  local cal_m = state.cal_month or snap.month
  local sel_jdn = state.cal_selected_jdn or snap.jdn
  local grid = cal.month_grid(cal_y, cal_m, snap.jdn, cfg.week_start == "sunday", sel_jdn)
  local sel = grid.selected
  local row_count = #grid.weeks

  local at_home = (cal_y == snap.year and cal_m == snap.month and sel_jdn == snap.jdn)
  local summary_txt, is_inspecting = format_selected_summary(sel, snap, state.focused)

  local prev_fn = handlers and handlers.on_cal_prev or nil
  local next_fn = handlers and handlers.on_cal_next or nil
  local today_fn = (not at_home and handlers and handlers.on_cal_today) or nil

  local cw, gx = 59, 3
  local ch, gy = 16.5, 1.0
  local total_w = 7 * cw + 6 * gx -- 431
  local total_h = row_count * ch + (row_count - 1) * gy
  local today_fill = dark_tint(accent, 0.26)

  local toolbar = ui.hstack {
    frame = { w = total_w, h = 20 },
    spacing = 3,
    align = "center",
    ui.button(ui.symbol("ChevronLeft", { size = 11, color = color.secondary }), prev_fn, {
      key = "cal_prev", disabled = not prev_fn, shrink = false,
      frame = { w = 22, h = 20 }, accessible_name = "上一个月",
    }),
    ui.button(ui.symbol("ChevronRight", { size = 11, color = color.secondary }), next_fn, {
      key = "cal_next", disabled = not next_fn, shrink = false,
      frame = { w = 22, h = 20 }, accessible_name = "下一个月",
    }),
    ui.button(
      ui.text("今", { style = "caption", color = at_home and color.disabled or accent, transition = "none" }),
      today_fn,
      {
        key = "cal_today", disabled = not today_fn, shrink = false,
        frame = { w = 24, h = 20 }, accessible_name = "回到今天",
      }
    ),
    ui.text(string.format("%04d.%02d", cal_y, cal_m), {
      key = "cal_range",
      style = "metric",
      color = color.primary,
      padding = { left = 4 },
      shrink = false,
      transition = "none",
    }),
    ui.spacer(4),
    ui.text(summary_txt, {
      key = "cal_summary",
      style = "caption",
      color = is_inspecting and accent or color.secondary,
      layout_priority = -1,
      transition = "none",
    }),
  }

  local head_cols = { spacing = gx }
  for i, hname in ipairs(grid.headers) do
    local wknd = (hname == "六" or hname == "日")
    head_cols[i] = ui.zstack {
      frame = { w = cw, h = 14 },
      ui.text(hname, { style = "caption", color = wknd and "#EBEBF590" or "#EBEBF555" }),
    }
  end

  local tiles_bg = ui.canvas(total_w, total_h, function(g)
    for r = 1, row_count do
      for c = 1, 7 do
        local cell = grid.weeks[r][c]
        local x = (c - 1) * (cw + gx)
        local y = (r - 1) * (ch + gy)
        if cell.is_today then
          g:rect(x, y, cw, ch, { corner = 6, color = accent })
          g:rect(x + 1.2, y + 1.2, cw - 2.4, ch - 2.4, { corner = 4.8, color = today_fill })
        elseif cell.is_selected then
          g:rect(x, y, cw, ch, { corner = 6, color = "#FFFFFF99" })
          g:rect(x + 1.2, y + 1.2, cw - 2.4, ch - 2.4, { corner = 4.8, color = "#1C2029" })
        elseif cell.in_month and cell.work_tag == "休" then
          g:rect(x, y, cw, ch, { corner = 6, color = "#30D15817" })
        elseif cell.in_month and cell.work_tag == "班" then
          g:rect(x, y, cw, ch, { corner = 6, color = "#FF9F0A17" })
        end
      end
    end
  end, { key = "cal_month_bg", transition = "none" })

  local rows = { spacing = gy }
  local can_click = handlers and handlers.on_cal_select ~= nil
  for r = 1, row_count do
    local cols = { spacing = gx }
    for c = 1, 7 do
      local cell = grid.weeks[r][c]
      local dim = not cell.in_month
      local d_col = dim and "#EBEBF52A" or (cell.is_today and "#FFFFFF" or "#EBEBF5EE")
      local tag = cell.work_tag or cell.sub_text
      local t_col = (not dim and cell.work_tag == "休") and GREEN
        or (not dim and cell.work_tag == "班") and AMBER
        or sub_label_color(cell, accent, dim)

      local inner = ui.hstack {
        spacing = 3,
        align = "center",
        ui.text(tostring(cell.day), { style = "caption", color = d_col, transition = "none" }),
        ui.text(tag, { style = "caption", color = t_col, transition = "none" }),
      }

      local slot_key = string.format("cm:%d:%d", r, c)
      if can_click then
        cols[c] = ui.button(inner, function()
          handlers.on_cal_select(cell.year, cell.month, cell.jdn)
        end, {
          key = slot_key,
          accent = "#00000000",
          frame = { w = cw, h = ch },
          accessible_name = string.format("%d月%d日 %s", cell.month, cell.day, cell.sub_text),
        })
      else
        cols[c] = ui.zstack { key = slot_key, frame = { w = cw, h = ch }, inner }
      end
    end
    rows[r] = ui.hstack(cols)
  end

  return ui.vstack {
    key = "calendar",
    spacing = 1,
    toolbar,
    ui.hstack(head_cols),
    ui.zstack {
      frame = { w = total_w, h = total_h },
      tiles_bg,
      ui.vstack(rows),
    },
  }
end

local function page_calendar(state, cfg, accent, handlers)
  if cfg.calendar_view == "full_month" then
    return render_full_month_calendar(state, cfg, accent, handlers)
  end
  return render_three_weeks_calendar(state, cfg, accent, handlers)
end

-- 次页（Page 2）：节假日与自定义纪念日倒计时看板 + 底部翻组选择条
local function page_countdown(state, cfg, accent, handlers)
  local events = state.events or {}
  local focused = state.focused
  if not focused then
    return ui.vstack {
      key = "countdown",
      spacing = 6,
      align = "start",
      ui.text("暂无启用的节假日或倒计时目标", { style = "title", color = color.primary }),
      ui.text("可在偏好设置「节假日与倒计时」中开启节日类别或添加自定义纪念日。", {
        style = "subtitle", color = color.secondary,
      }),
    }
  end

  local precision = cfg.countdown_precision or "dhms"
  local big_days, detail_line = fmt.format_countdown_spotlight(focused, precision)
  local tag_text = focused.holiday_span or focused.category_label
  local tag_color = focused.holiday_span and GREEN or color.tertiary

  local hero_bg = ui.canvas(432, 90, function(g)
    g:rect(0, 0, 432, 90, { corner = 14, color = "#FFFFFF0B" })
  end, { key = "cd_hero_bg", transition = "none" })

  local spotlight = ui.zstack {
    frame = { w = 432, h = 90 },
    hero_bg,
    ui.hstack {
      frame = { w = 432, h = 90 },
      padding = { x = 16, y = 14 },
      align = "center",
      spacing = 12,
      ui.vstack {
        frame = { w = "fill" },
        spacing = 6,
        align = "start",
        ui.hstack {
          spacing = 8,
          align = "center",
          ui.text(focused.name, { key = "cd_name", style = "title", color = color.primary }),
          ui.text(tag_text, { key = "cd_tag", style = "caption", color = tag_color }),
        },
        ui.text(string.format("%s %s  ·  农历%s", focused.date_text, focused.wday, focused.lunar_text), {
          key = "cd_date", style = "subtitle", color = color.secondary,
        }),
      },
      ui.vstack {
        spacing = 4,
        align = "end",
        ui.text(big_days, {
          key = "cd_val",
          style = "kpi",
          color = focused.days_left == 0 and GREEN or accent,
          transition = "numeric",
        }),
        ui.text(detail_line, {
          key = "cd_sub",
          style = "caption",
          color = color.tertiary,
          transition = precision == "dhms" and "none" or "fade",
        }),
      },
    },
  }

  local count = #events
  local max_offset = math.max(0, count - 3)
  local group_offset = math.max(0, math.min(max_offset, state.cd_offset or 0))
  local start_idx = group_offset + 1

  local strip = { spacing = 6, frame = { w = "fill" } }
  local can_act = handlers ~= nil
  if count > 3 then
    local prev_off = group_offset == 0 and max_offset or math.max(0, group_offset - 3)
    strip[#strip + 1] = ui.button(
      ui.symbol("ChevronLeft", { size = 13, color = color.secondary }),
      can_act and function() handlers.on_cd_page(prev_off) end or nil,
      {
        key = "cd_prev",
        disabled = not can_act,
        shrink = false,
        frame = { w = 32, h = 38 },
        accessible_name = "上一组节日",
      }
    )
  end

  local visible_n = math.min(3, count)
  for slot = 1, visible_n do
    local ev = events[start_idx + slot - 1]
    local is_sel = (ev.id == focused.id)
    local d_txt = ev.days_left == 0 and "今天"
      or (ev.days_left == 1 and "明天" or (ev.days_left .. "天"))
    local pill_child = ui.hstack {
      spacing = 5,
      padding = { x = 6 },
      align = "center",
      ui.text(ev.name, { style = "label", color = color.primary, transition = "none" }),
      ui.text(d_txt, {
        key = "cd_days:" .. slot,
        style = "caption",
        color = ev.days_left <= 3 and AMBER or accent,
        transition = "none",
        shrink = false,
      }),
    }
    strip[#strip + 1] = ui.button(
      pill_child,
      can_act and function() handlers.on_focus_event(ev.id) end or nil,
      {
        key = "cd_slot:" .. slot,
        disabled = not can_act,
        selected = is_sel,
        accent = is_sel and accent or nil,
        frame = { w = "fill", h = 38 },
        accessible_name = "关注节日 " .. ev.name,
      }
    )
  end

  if count > 3 then
    local next_off = group_offset >= max_offset and 0 or math.min(max_offset, group_offset + 3)
    strip[#strip + 1] = ui.button(
      ui.symbol("ChevronRight", { size = 13, color = color.secondary }),
      can_act and function() handlers.on_cd_page(next_off) end or nil,
      {
        key = "cd_next",
        disabled = not can_act,
        shrink = false,
        frame = { w = 32, h = 38 },
        accessible_name = "下一组节日",
      }
    )
  end

  return ui.vstack {
    key = "countdown",
    spacing = 12,
    spotlight,
    ui.hstack(strip),
  }
end

local function noop() end
local PREVIEW_HANDLERS = {
  on_copy_primary = noop,
  on_open_prefs = noop,
  on_cal_prev = noop,
  on_cal_next = noop,
  on_cal_today = noop,
  on_cal_select = noop,
  on_focus_event = noop,
  on_cd_page = noop,
}

-- 构建常驻 Activity 的完整呈现视图
function M.activity_view(state, cfg, handlers, force_expanded_bottom)
  if not handlers and force_expanded_bottom then
    handlers = PREVIEW_HANDLERS
  end
  local snap = state.snap
  local focused = state.focused
  local skin = skins.resolve(snap, cfg)
  local features = skins.features(cfg)
  local accent_on = skin ~= nil and features.accent
  local accent = accent_on and skin.accent or cfg.accent or "#5AC8FA"
  local accent_skin = accent_on and skin or nil
  local palette = accent_on and skin_palette(skin) or nil
  local card_skin = (skin and features.card) and skin or nil
  local capsule_skin = (skin and features.capsule) and skin or nil

  local raw_time = fmt.format_primary_time(snap, focused, cfg)
  local blink_dim = cfg.blink_colon and (snap.sec % 2 == 1)
  local time_content = fmt.time_spans(raw_time, blink_dim, "#FFFFFF38")
  local use_none = fmt.needs_second_tick(cfg, false) or cfg.blink_colon
  local time_trans = (type(time_content) == "table" or use_none) and "none" or "numeric"

  local extra_text, extra_page = fmt.format_compact_extra(snap, focused, cfg)
  local lead_glyph = build_leading_glyph(snap, cfg, accent, 18, false, accent_skin)
  local layout_mode = cfg.compact_layout or "split"

  local compact = {}
  if layout_mode == "stacked" and extra_text then
    local col = ui.vstack {
      spacing = 0,
      align = "start",
      ui.text(extra_text, { key = "extra", style = "caption", color = accent }),
      ui.text(time_content, { key = "time", style = "metric", color = color.primary, transition = time_trans }),
    }
    if lead_glyph then
      compact.leading = ui.hstack { frame = { w = "fit" }, spacing = 6, align = "center", lead_glyph, col }
    else
      compact.leading = ui.hstack { frame = { w = "fit" }, col }
    end
  elseif layout_mode == "tight" or not extra_text then
    local row = { frame = { w = "fit" }, spacing = 6, align = "center" }
    if lead_glyph then row[#row + 1] = lead_glyph end
    row[#row + 1] = ui.text(time_content, {
      key = "time", style = "metric", color = color.primary, transition = time_trans,
    })
    if extra_text then
      row[#row + 1] = ui.text(extra_text, {
        key = "extra", style = "caption", color = color.secondary,
      })
    end
    compact.leading = ui.hstack(row)
  else
    if lead_glyph then
      compact.leading = ui.hstack {
        spacing = 6,
        align = "center",
        lead_glyph,
        ui.text(time_content, { key = "time", style = "metric", color = color.primary, transition = time_trans }),
      }
    else
      compact.leading = ui.text(time_content, {
        key = "time", style = "metric", color = color.primary, transition = time_trans,
      })
    end
    compact.trailing = ui.text(extra_text, {
      key = "extra",
      style = "caption",
      color = (snap.primary_festival or cfg.compact_extra == "countdown") and accent or color.secondary,
    })
  end

  local v_col = { spacing = 2, align = "center" }
  local v_glyph = build_leading_glyph(snap, cfg, accent, 18, false, accent_skin)
  if v_glyph then v_col[#v_col + 1] = v_glyph end
  v_col[#v_col + 1] = ui.text(string.format("%02d", snap.hour), {
    style = "caption", color = color.primary, transition = "numeric",
  })
  v_col[#v_col + 1] = ui.text(string.format("%02d", snap.min), {
    style = "caption", color = color.secondary, transition = "numeric",
  })
  if cfg.time_format == "hms_24" or cfg.time_format == "hms_12" or cfg.time_format == "hms_12_en" then
    v_col[#v_col + 1] = ui.text(string.format("%02d", snap.sec), {
      style = "caption", color = accent, transition = "none",
    })
  elseif snap.work_tag then
    v_col[#v_col + 1] = ui.text(snap.work_tag, {
      style = "caption", color = snap.work_tag == "休" and GREEN or AMBER,
    })
  end
  compact.vertical = ui.vstack(v_col)

  local minimal = (cfg.leading_style == "icon")
    and ui.symbol("Clock", { key = "dial", size = 18, color = (palette and palette.note) or accent })
    or (cfg.leading_style == "calendar" and M.calendar_emblem(snap.month, snap.day, 20, "dial", palette))
    or M.analog_dial(snap.hour, snap.min, snap.sec, false, 22, accent, "dial", palette)

  -- 展开首行：左侧动态日历页（或腕表表盘），中栏大号时间 + 星期农历干支
  local exp_time = cfg.expanded_seconds ~= false
    and string.format("%02d:%02d:%02d", snap.hour, snap.min, snap.sec)
    or raw_time

  local head_tag = (snap.primary_festival and snap.primary_festival.name)
    or (snap.today_term and snap.today_term.name)
    or (snap.wday_short .. " · " .. snap.pillars.shichen)
  local head_tag_color = (snap.primary_festival or snap.today_term) and accent or color.secondary

  local sub_parts = {
    string.format("%02d月%02d日", snap.month, snap.day),
    string.format("农历%s%s年%s", snap.lunar.gz_year, snap.lunar.zodiac, snap.lunar.month_day_name),
  }
  if snap.work_tag then
    sub_parts[#sub_parts + 1] = snap.work_tag == "休" and "休" or "班"
  end
  local full_sub = table.concat(sub_parts, "  ·  ")

  local sel_cell = state.cal_selected_jdn and state.cal_selected_jdn ~= snap.jdn
    and cal.inspect_day(state.cal_selected_jdn, snap.jdn) or nil
  local exp_leading = (cfg.leading_style or "calendar") == "calendar"
    and M.calendar_emblem(sel_cell and sel_cell.month or snap.month, sel_cell and sel_cell.day or snap.day, 52, "dial", palette)
    or M.analog_dial(snap.hour, snap.min, snap.sec, true, 54, accent, "dial", palette)

  local open_map = extra_page and { extra = extra_page } or nil
  local show_bottom = force_expanded_bottom or state.expanded
  local bottom = show_bottom and ui.pager {
    key = "clock_pages",
    initial_page = math.max(1, math.min(2, state.page or 1)),
    open_from = open_map,
    on_change = handlers and handlers.on_page_change or nil,
    page_calendar(state, cfg, accent, handlers),
    page_countdown(state, cfg, accent, handlers),
  } or nil

  local can_act = handlers ~= nil
  return {
    active = snap.primary_festival ~= nil,
    background = capsule_skin and build_capsule(capsule_skin, false) or nil,
    background_vertical = capsule_skin and build_capsule(capsule_skin, true) or nil,
    compact = compact,
    minimal = minimal,
    expanded = {
      size = "xl",
      background = cfg.show_backdrop ~= false and build_backdrop(snap, accent, card_skin) or nil,
      leading = exp_leading,
      center = ui.vstack {
        spacing = 3,
        align = "start",
        ui.hstack {
          spacing = 10,
          align = "end",
          ui.text(exp_time, { key = "time", style = "kpi", color = color.primary, transition = "none" }),
          ui.text(head_tag, {
            key = "head_status",
            style = "subtitle",
            color = head_tag_color,
            padding = { bottom = 3 },
          }),
        },
        ui.text(full_sub, {
          key = "extra",
          style = "subtitle",
          color = color.secondary,
        }),
      },
      trailing = ui.hstack {
        spacing = 6,
        align = "center",
        ui.button(ui.symbol("Copy", { size = 15, color = color.secondary }),
          can_act and handlers.on_copy_primary or nil, {
            key = "copy_time",
            disabled = not can_act,
            frame = { w = 34, h = 34 },
            accessible_name = "复制当前时间",
          }),
        ui.button(ui.symbol("Settings", { size = 15, color = color.secondary }),
          can_act and handlers.on_open_prefs or nil, {
            key = "open_prefs",
            disabled = not can_act,
            frame = { w = 34, h = 34 },
            accessible_name = "打开系统时间插件设置",
          }),
      },
      bottom = bottom,
    },
  }
end

-- 整点报时轻提示视图
function M.chime_alert_view(snap, accent)
  local hm = string.format("%02d:00", snap.hour)
  local title = string.format("整点报时 · %s %s", snap.period_cn, hm)
  local sub = string.format("%s（%s） · 农历%s",
    snap.pillars.shichen, snap.pillars.shichen_alias, snap.lunar.month_day_name)
  return p.alert {
    size = "s",
    icon = "Clock",
    color = accent,
    compact_title = true,
    title = title,
    subtitle = sub,
    status = ui.text(snap.pillars.shichen, { key = "chime_sc", style = "caption", color = accent }),
    trailing = ui.text(hm, { key = "chime_hm", style = "kpi", color = accent }),
  }
end

return M
