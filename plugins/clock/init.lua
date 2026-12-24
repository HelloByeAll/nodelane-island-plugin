--[=[
==IslandPlugin==
@id          clock
@name        系统时间
@description 常驻显示系统时间，支持多种预设与自定义占位符模板；展开首页即见精雅阴阳月历与节气调休，翻页查看任意节日精确倒计时，节日当天自动切换主题皮肤
@version     0.2.0
@author      NodeLane
@api         1
@min_host    0.4.13
@icon        clock.store/icon.png
@tags        系统 生活 时间 日历 节日
==/IslandPlugin==

==Settings==
[time_format]
type = "select"
label = "时间显示格式"
default = "hm_24"
style = "dropdown"
options = [
  { value = "hm_24", label = "24 小时制 (15:39)" },
  { value = "hms_24", label = "24 小时带秒 (15:39:36)" },
  { value = "hm_12", label = "12 小时制 (下午 3:39)" },
  { value = "hms_12", label = "12 小时带秒 (3:39:36)" },
  { value = "period_24", label = "时段 24 时 (下午 15:39)" },
  { value = "hm_12_en", label = "英文 12 时 (03:39 PM)" },
  { value = "hms_12_en", label = "英文 12 时带秒 (PM)" },
  { value = "shichen_24", label = "传统时辰 (申时 15:39)" },
  { value = "custom", label = "自定义格式模板" },
]

[custom_format]
type = "text"
label = "自定义时间模板"
description = "支持 YYYY、MM、DD、HH、hh、mm、ss、A/AA/P、W/WW/E、LMD/LY/SC/JQ/HOL/NEXT 等占位符，方括号 [文本] 原样输出。"
placeholder = "例如：MM/DD W HH:mm 或 AA hh:mm:ss"
max_length = 96
default = "MM/DD W HH:mm"

[compact_extra]
type = "select"
label = "收起胶囊附加信息"
description = "选择在灵动岛收起胶囊中与时间同屏显示的历法或倒计时信息；智能农历在节假日与节气当天优先显示节日名。"
default = "holiday_or_lunar"
style = "dropdown"
options = [
  { value = "none", label = "不显示（仅时间）" },
  { value = "holiday_or_lunar", label = "智能农历（节日优先）" },
  { value = "lunar", label = "农历月日 (冬月十一)" },
  { value = "date_week", label = "公历星期 (12/19 周六)" },
  { value = "weekday", label = "仅显示星期 (周六)" },
  { value = "countdown", label = "节日倒计时 (元旦 13天)" },
  { value = "date_lunar", label = "公历 + 农历月日" },
  { value = "shichen", label = "传统时辰 (申时·哺时)" },
  { value = "custom", label = "自定义附加模板" },
]

[compact_custom]
type = "text"
label = "自定义胶囊附加模板"
placeholder = "例如：LMD · NEXT 或 MM-DD W"
max_length = 64
default = "LMD NEXT"

[compact_layout]
type = "select"
label = "收起胶囊排版方式"
description = "左右分栏点击右侧可直达对应分页；单行紧凑随内容自动收窄胶囊；上下双行上方显示附加信息、下方显示时间。"
default = "split"
style = "dropdown"
options = [
  { value = "split", label = "左右分栏（推荐）" },
  { value = "tight", label = "单行紧凑收拢" },
  { value = "stacked", label = "上下双行紧凑" },
]

[leading_style]
type = "select"
label = "左侧表盘与图标样式"
default = "analog"
style = "dropdown"
options = [
  { value = "analog", label = "动态矢量表盘" },
  { value = "calendar", label = "精致日历卡片" },
  { value = "period", label = "昼夜日月图标" },
  { value = "icon", label = "简洁时钟符号" },
  { value = "none", label = "隐藏图标（纯文字）" },
]

[analog_seconds]
type = "toggle"
label = "收起时仿真表盘显示秒针"
description = "关闭后收起态仅按分钟推进表盘指针，展开后始终显示实时秒针。"
default = false

[blink_colon]
type = "toggle"
label = "时间冒号每秒呼吸闪烁"
description = "按秒交替调暗冒号透明度，保持等宽字距不跳变。"
default = false

[show_work_badge]
type = "toggle"
label = "收起胶囊标注法定休/班"
default = true

[copy_format]
type = "select"
label = "点击复制按钮的输出格式"
description = "控制点击展开卡片右上角复制按钮时写入剪贴板的时间与历法文本格式。"
default = "full_cn"
style = "dropdown"
options = [
  { value = "full_cn", label = "完整中文公农历" },
  { value = "iso", label = "标准日期时间" },
  { value = "unix", label = "Unix 秒级时间戳" },
  { value = "custom", label = "自定义复制模板" },
]

[copy_custom]
type = "text"
label = "自定义复制模板"
placeholder = "例如：YYYY-MM-DD HH:mm:ss (LMD)"
max_length = 96
default = "YYYY-MM-DD HH:mm:ss"

[focus_festival]
type = "text"
label = "默认关注的倒计时目标"
max_length = 96
default = "auto"

[countdown_precision]
type = "select"
label = "展开页倒计时显示精度"
description = "控制展开卡片次页焦点节日倒计时的显示粒度。"
default = "dhms"
style = "dropdown"
options = [
  { value = "dhms", label = "精确到天与时:分:秒" },
  { value = "dh", label = "精确到天与小时" },
  { value = "days", label = "仅显示日历天数" },
]

[include_traditional]
type = "toggle"
label = "传统民俗节日参与倒计时"
description = "包含元宵、龙抬头、七夕、中元、重阳、腊八、小年等传统节日。"
default = true

[include_solar_terms]
type = "select"
label = "二十四节气参与倒计时"
description = "八大核心节气包含四立（立春/立夏/立秋/立冬）、二分（春分/秋分）与二至（夏至/冬至）。"
default = "key"
style = "dropdown"
options = [
  { value = "key", label = "八大核心节气" },
  { value = "all", label = "全部二十四节气" },
  { value = "none", label = "不参与倒计时" },
]

[include_public]
type = "toggle"
label = "现代与国际公众节日参与倒计时"
description = "包含妇女节、青年节、母亲节、儿童节、父亲节、教师节、程序员节、圣诞节等。"
default = false

[sync_holidays]
type = "toggle"
label = "联网自动同步国务院法定节假日与调休"
description = "自动同步当年与次年官方放假、调休补班日期并缓存至本机；离线或未发布年份使用内置万年历兜底。"
default = true

[custom_events]
type = "custom"
label = "自定义节日与纪念日"
default = []

[accent]
type = "color"
label = "主题强调色"
default = "#5AC8FA"
presets = ["#5AC8FA", "#0A84FF", "#65EFC9", "#30D158", "#FF9F0A", "#FF6B6B", "#BF5AF2"]

[skin_mode]
type = "select"
label = "节日皮肤"
description = "节日当天自动切换强调色、表盘、展开卡片装饰与收起胶囊主岛背景；关闭后保持原样。"
default = "auto"
style = "dropdown"
options = [
  { value = "auto", label = "自动（节日当天生效）" },
  { value = "off", label = "关闭" },
  { value = "fixed", label = "固定皮肤（平时预览）" },
]

[skin_holiday]
type = "select"
label = "固定使用的节日皮肤"
default = "spring"
style = "dropdown"
options = [
  { value = "new_year", label = "元旦" },
  { value = "spring", label = "春节" },
  { value = "lantern", label = "元宵" },
  { value = "dragon_boat", label = "端午" },
  { value = "qixi", label = "七夕" },
  { value = "mid_autumn", label = "中秋" },
  { value = "national", label = "国庆" },
  { value = "christmas", label = "圣诞" },
]

[skin_accent]
type = "toggle"
label = "节日配色"
description = "节日当天把强调色、表盘、日历徽标与强调文字切换为节日配色。"
default = true

[skin_card]
type = "toggle"
label = "展开卡片节日背景与装饰"
description = "节日当天在展开卡片上显示节日氛围光晕与静态装饰图案。"
default = true

[skin_capsule]
type = "toggle"
label = "收起胶囊（主岛）节日背景"
description = "节日当天为收起状态的主岛胶囊铺上节日主题深色背景；关闭后保持宿主默认黑色。"
default = true

[show_backdrop]
type = "toggle"
label = "展开卡片显示昼夜与佳节氛围背景"
default = true

[expanded_seconds]
type = "toggle"
label = "展开卡片顶部大号时间始终带秒"
default = true

[calendar_view]
type = "select"
label = "展开首页日历视图样式"
description = "三周大格同时直观展示上下双行公农历、节气、节日与休/班角标；整月模式在单屏展示当月全部日期。"
default = "three_weeks"
style = "dropdown"
options = [
  { value = "three_weeks", label = "三周双行大格（推荐）" },
  { value = "full_month", label = "整月全景紧凑双历" },
]

[week_start]
type = "select"
label = "互动月历每周起始日"
default = "monday"
style = "segmented"
options = [
  { value = "monday", label = "周一" },
  { value = "sunday", label = "周日" },
]

[hourly_chime]
type = "toggle"
label = "开启整点报时轻提示"
default = false

[chime_quiet_night]
type = "toggle"
label = "夜间免打扰（23:00–07:00 暂停整点报时）"
default = true
==/Settings==

==Channels==
[clock]
label = "系统时间与日历"
description = "常驻显示系统时间与历法信息，展开首页查看精雅月历与当日农历节气，次页浏览节假日倒计时。"
kind = "activity"
resident = "always"

[chime]
label = "整点报时"
description = "开启整点报时后，每逢整点显示当前时刻与传统时辰轻提示。"
kind = "alert"
level = "peek"

[feedback]
label = "复制结果"
description = "复制时间、时间戳或完整历法信息后的简短提示。"
kind = "alert"
level = "peek"
==/Channels==
]=]

local ffi = require "ffi"
local cal = require "calendar"
local holidays = require "holidays"
local fmt = require "format"
local skins = require "skins"
local views = require "views"
local prefs_ui = require "prefs"
local p = require "island.presentation"

ffi.cdef [[
  typedef struct {
    uint16_t wYear;
    uint16_t wMonth;
    uint16_t wDayOfWeek;
    uint16_t wDay;
    uint16_t wHour;
    uint16_t wMinute;
    uint16_t wSecond;
    uint16_t wMilliseconds;
  } island_clock_systemtime_t;

  void __stdcall GetLocalTime(island_clock_systemtime_t *lpSystemTime);
  int __stdcall MultiByteToWideChar(uint32_t CodePage, uint32_t dwFlags, const char *lpMultiByteStr,
                                    int cbMultiByte, uint16_t *lpWideCharStr, int cchWideChar);
  void *__stdcall GlobalAlloc(uint32_t uFlags, size_t dwBytes);
  void *__stdcall GlobalLock(void *hMem);
  int __stdcall GlobalUnlock(void *hMem);
  void *__stdcall GlobalFree(void *hMem);
  int __stdcall OpenClipboard(void *hWndNewOwner);
  int __stdcall EmptyClipboard(void);
  void *__stdcall SetClipboardData(uint32_t uFormat, void *hMem);
  int __stdcall CloseClipboard(void);
  void *__stdcall CreateWindowExW(uint32_t dwExStyle, const uint16_t *lpClassName,
                                  const uint16_t *lpWindowName, uint32_t dwStyle,
                                  int X, int Y, int nWidth, int nHeight,
                                  void *hWndParent, void *hMenu, void *hInstance, void *lpParam);
  int __stdcall DestroyWindow(void *hWnd);
]]

local kernel32 = ffi.load("kernel32")
local user32 = ffi.load("user32")
local raw_os_time = os.time
local st_buf = ffi.new("island_clock_systemtime_t")

local cfg = island.settings
local last_focus_setting = cfg.focus_festival
local last_sync_enabled = (cfg.sync_holidays ~= false)
local act, last_accent, last_skin, timer_sub, prefs_session
local alerts = {}
local is_expanded = false
local current_page = 1
local runtime_focus_id = nil
local cal_year, cal_month, cal_week_offset, cal_selected_jdn = nil, nil, 0, nil
local cd_offset = 0
local last_chime_key = nil

local function wide_utf8(str)
  local len = kernel32.MultiByteToWideChar(65001, 0, str, #str, nil, 0)
  if len <= 0 then return nil, 0 end
  local buf = ffi.new("uint16_t[?]", len + 1)
  kernel32.MultiByteToWideChar(65001, 0, str, #str, buf, len)
  buf[len] = 0
  return buf, len
end

local function write_clipboard(text)
  if type(text) ~= "string" or text == "" then return false end
  local mod = package.loaded["island.clipboard"]
  if not mod then
    local ok, loaded = pcall(require, "island.clipboard")
    if ok and type(loaded) == "table" then mod = loaded end
  end
  if mod and type(mod.write) == "function" then
    return mod.write(text) == true
  end

  -- 纯 FFI 剪贴板写入兜底（使用临时消息窗口持有所有权，防止 EmptyClipboard 清空 NULL 所有者导致写入失败）
  local normalized = text:gsub("\r?\n", "\r\n")
  local wide, wlen = wide_utf8(normalized)
  if not wide then return false end
  local bytes = (wlen + 1) * 2
  local hmem = kernel32.GlobalAlloc(0x0042, bytes) -- GMEM_MOVEABLE | GMEM_ZEROINIT
  if hmem == nil then return false end
  local ptr = kernel32.GlobalLock(hmem)
  if ptr == nil then
    kernel32.GlobalFree(hmem)
    return false
  end
  ffi.copy(ptr, wide, bytes)
  kernel32.GlobalUnlock(hmem)

  local static_cls = wide_utf8("STATIC")
  local hwnd_msg = ffi.cast("void *", ffi.cast("intptr_t", -3)) -- HWND_MESSAGE
  local owner = static_cls and user32.CreateWindowExW(0, static_cls, nil, 0, 0, 0, 0, 0, hwnd_msg, nil, nil, nil) or nil
  if owner == nil then
    kernel32.GlobalFree(hmem)
    return false
  end
  if user32.OpenClipboard(owner) == 0 then
    user32.DestroyWindow(owner)
    kernel32.GlobalFree(hmem)
    return false
  end
  local ok = false
  if user32.EmptyClipboard() ~= 0 then
    ok = user32.SetClipboardData(13, hmem) ~= nil -- CF_UNICODETEXT = 13
  end
  user32.CloseClipboard()
  user32.DestroyWindow(owner)
  if not ok then kernel32.GlobalFree(hmem) end
  return ok
end

local function read_clock()
  local now_ts = math.max(0, math.min(32503679999, math.floor(os.time())))
  local dt = os.date("*t", now_ts)
  local ms = 0
  if os.time == raw_os_time then
    kernel32.GetLocalTime(st_buf)
    ms = tonumber(st_buf.wMilliseconds) or 0
  end
  return now_ts, dt, ms
end

local function show_alert(id, channel, view_val, accent_color)
  if alerts[id] then
    alerts[id]:update { view = view_val, accent = accent_color }
  else
    alerts[id] = island.alert {
      id = id,
      channel = channel,
      accent = accent_color,
      view = view_val,
      on_end = function() alerts[id] = nil end,
    }
  end
end

local function copy_and_notify(text, label)
  local ok = write_clipboard(text)
  local view_val = p.feedback {
    kind = ok and "success" or "error",
    title = ok and ("已复制" .. label) or "复制失败，剪贴板正忙",
    subtitle = ok and fmt.clean_line(text, label) or nil,
  }
  show_alert("feedback", "feedback", view_val, ok and p.color.positive or p.color.destructive)
end

local function build_state(now_ts, dt)
  local snap = cal.snapshot(dt)
  local events, focused, is_pinned = cal.upcoming_events(snap, cfg, runtime_focus_id)
  return {
    epoch = now_ts,
    snap = snap,
    events = events,
    focused = focused,
    is_pinned = is_pinned,
    expanded = is_expanded,
    page = current_page,
    cal_year = cal_year or snap.year,
    cal_month = cal_month or snap.month,
    cal_week_offset = cal_week_offset,
    cal_selected_jdn = cal_selected_jdn or snap.jdn,
    cd_offset = cd_offset,
  }
end

local refresh_all

local function sync_holidays_for(years, force)
  if cfg.sync_holidays == false and not force then return end
  holidays.ensure_years(years, force, function(changed, all_done)
    if changed then refresh_all(false) end
    if (changed or (force and all_done)) and prefs_session and prefs_session:is_open() then
      prefs_session:set {}
    end
  end)
  if force and prefs_session and prefs_session:is_open() then
    prefs_session:set {}
  end
end

local function maybe_sync_browsed_year(st)
  if cfg.sync_holidays == false or not st then return end
  local target_y
  if cfg.calendar_view == "full_month" then
    target_y = st.cal_year
  else
    local j = st.snap.jdn + (cal_week_offset or 0) * 21 + 10
    target_y = (cal.from_jdn(j))
  end
  if target_y and target_y >= 2024 and target_y <= 2100 then
    sync_holidays_for({ target_y }, false)
  end
end

local handlers = {
  on_page_change = function(page)
    current_page = page
    if act then act:set { page = page } end
  end,
  on_copy_primary = function()
    local st = act and act.state
    if not st then return end
    local text = fmt.format_copy_text(st.snap, st.focused, st.epoch, cfg)
    copy_and_notify(text, "当前时间")
  end,
  on_open_prefs = function()
    island.open_settings()
  end,
  on_focus_event = function(event_id)
    if runtime_focus_id == event_id then
      runtime_focus_id = "auto"
    else
      runtime_focus_id = event_id
    end
    refresh_all(false)
  end,
  on_cd_page = function(next_offset)
    cd_offset = next_offset or 0
    refresh_all(false)
  end,
  on_cal_prev = function()
    local st = act and act.state
    if not st then return end
    if cfg.calendar_view == "full_month" then
      local y, m = st.cal_year, st.cal_month - 1
      if m < 1 then m = 12; y = math.max(1901, y - 1) end
      cal_year, cal_month = y, m
      cal_selected_jdn = (y == st.snap.year and m == st.snap.month) and nil or cal.to_jdn(y, m, 1)
    else
      cal_week_offset = math.max(-200, cal_week_offset - 1)
    end
    refresh_all(false)
    maybe_sync_browsed_year(act and act.state)
  end,
  on_cal_next = function()
    local st = act and act.state
    if not st then return end
    if cfg.calendar_view == "full_month" then
      local y, m = st.cal_year, st.cal_month + 1
      if m > 12 then m = 1; y = math.min(2100, y + 1) end
      cal_year, cal_month = y, m
      cal_selected_jdn = (y == st.snap.year and m == st.snap.month) and nil or cal.to_jdn(y, m, 1)
    else
      cal_week_offset = math.min(200, cal_week_offset + 1)
    end
    refresh_all(false)
    maybe_sync_browsed_year(act and act.state)
  end,
  on_cal_today = function()
    cal_year, cal_month, cal_week_offset, cal_selected_jdn = nil, nil, 0, nil
    refresh_all(false)
  end,
  on_cal_select = function(y, m, jdn)
    local st = act and act.state
    if st and cal_selected_jdn == jdn and jdn ~= st.snap.jdn then
      -- 再次点击同一已选非今日日期，便捷取消选中回到今日读数
      cal_selected_jdn = nil
    else
      cal_selected_jdn = (st and jdn == st.snap.jdn) and nil or jdn
      if cfg.calendar_view == "full_month" then
        cal_year, cal_month = y, m
      end
    end
    refresh_all(false)
  end,
}

local function cancel_timer()
  if timer_sub then
    timer_sub:cancel()
    timer_sub = nil
  end
end

local function maybe_fire_chime(snap, is_tick)
  local h_key = string.format("%04d%02d%02d:%02d", snap.year, snap.month, snap.day, snap.hour)
  if not is_tick then
    -- 启动建基线：避免在 XX:00 加载插件时突兀报时
    if snap.min == 0 then last_chime_key = h_key end
    return
  end
  if not cfg.hourly_chime or snap.min ~= 0 then return end
  if last_chime_key == h_key then return end
  last_chime_key = h_key
  if cfg.chime_quiet_night ~= false and (snap.hour >= 23 or snap.hour < 7) then
    return
  end
  local accent = skins.accent(snap, cfg)
  show_alert("chime", "chime", views.chime_alert_view(snap, accent), accent)
end

local schedule_next
refresh_all = function(is_tick)
  local now_ts, dt, ms = read_clock()
  local next_state = build_state(now_ts, dt)
  local skin = skins.resolve(next_state.snap, cfg)
  local accent = skins.accent(next_state.snap, cfg)
  local skin_sig = table.concat({
    cfg.skin_mode or "auto", cfg.skin_holiday or "",
    cfg.skin_accent ~= false and "1" or "0",
    cfg.skin_card ~= false and "1" or "0",
    cfg.skin_capsule ~= false and "1" or "0",
    skin and skin.id or "",
  }, "|")

  if not act or last_accent ~= accent or last_skin ~= skin_sig then
    act = island.activity {
      id = "clock",
      channel = "clock",
      priority = 55,
      accent = accent,
      state = next_state,
      view = function(s) return views.activity_view(s, cfg, handlers, false) end,
    }
    last_accent = accent
    last_skin = skin_sig
  else
    act:set(next_state)
  end

  maybe_fire_chime(next_state.snap, is_tick)
  schedule_next(dt, ms)
end

schedule_next = function(dt, ms)
  cancel_timer()
  local by_sec = fmt.needs_second_tick(cfg, is_expanded)
  local delay_ms
  if by_sec then
    delay_ms = 1000 - (ms % 1000)
  else
    delay_ms = (60 - (dt.sec % 60)) * 1000 - (ms % 1000)
  end
  delay_ms = math.max(50, math.min(60000, delay_ms))
  timer_sub = island.after(delay_ms, function()
    timer_sub = nil
    refresh_all(true)
  end)
end

island.preferences {
  mount = prefs_ui.create_mount {
    get_cfg = function() return cfg end,
    current_state = function()
      if act and act.state then return act.state end
      local now_ts, dt = read_clock()
      return build_state(now_ts, dt)
    end,
    clear_runtime_focus = function()
      runtime_focus_id = nil
    end,
    holiday_status = function()
      return holidays.status()
    end,
    sync_holidays_now = function()
      local _, dt = read_clock()
      sync_holidays_for({ dt.year, dt.year + 1 }, true)
    end,
    set_session = function(s)
      prefs_session = s
    end,
  },
}

island.preview(function(request)
  local sample_ts = os.time { year = 2026, month = 12, day = 19, hour = 15, min = 39, sec = 36 }
  local sample_dt = { year = 2026, month = 12, day = 19, hour = 15, min = 39, sec = 36 }
  local sample_snap = cal.snapshot(sample_dt)
  local events, focused, is_pinned = cal.upcoming_events(sample_snap, cfg, nil)
  local accent = skins.accent(sample_snap, cfg)

  if request.kind == "activity" and request.channel == "clock" then
    local sample_state = {
      epoch = sample_ts,
      snap = sample_snap,
      events = events,
      focused = focused,
      is_pinned = is_pinned,
      expanded = true,
      page = 1,
      cal_year = 2026,
      cal_month = 12,
      cal_week_offset = 0,
      cal_selected_jdn = sample_snap.jdn,
      cd_offset = 0,
    }
    return {
      view = views.activity_view(sample_state, cfg, nil, true),
      accent = accent,
    }
  elseif request.kind == "alert" and request.channel == "chime" then
    local chime_snap = cal.snapshot { year = 2026, month = 12, day = 19, hour = 16, min = 0, sec = 0 }
    return {
      view = views.chime_alert_view(chime_snap, accent),
      accent = accent,
    }
  elseif request.kind == "alert" and request.channel == "feedback" then
    local copied = fmt.format_copy_text(sample_snap, focused, sample_ts, cfg)
    return {
      view = p.feedback {
        kind = "success",
        title = "已复制当前时间",
        subtitle = fmt.clean_line(copied, "2026-12-19 15:39:36"),
      },
      accent = p.color.positive,
    }
  end
end)

island.on("presentation", function(id, mode)
  if id ~= "clock" then return end
  local next_exp = (mode == "expanded")
  if is_expanded == next_exp then return end
  is_expanded = next_exp
  if not is_expanded then
    cal_year, cal_month, cal_week_offset, cal_selected_jdn = nil, nil, 0, nil
    cd_offset = 0
  end
  refresh_all(false)
end)

island.on("settings", function(next_cfg)
  cfg = next_cfg or {}
  local next_sync_enabled = (cfg.sync_holidays ~= false)
  if cfg.focus_festival ~= last_focus_setting then
    runtime_focus_id = nil
  end
  last_focus_setting = cfg.focus_festival
  -- 重新发布以立即应用最新强调色、格式模板与定时器粒度
  last_accent = nil
  last_skin = nil
  refresh_all(false)
  if not next_sync_enabled then
    holidays.cancel_all()
  elseif not last_sync_enabled and next_sync_enabled then
    local _, dt = read_clock()
    sync_holidays_for({ dt.year, dt.year + 1 }, false)
    maybe_sync_browsed_year(act and act.state)
  end
  last_sync_enabled = next_sync_enabled
  if prefs_session and prefs_session:is_open() then
    prefs_session:set {}
  end
end)

island.on("unload", function()
  cancel_timer()
  holidays.cancel_all()
  prefs_session = nil
  for k, a in pairs(alerts) do
    a:dismiss()
    alerts[k] = nil
  end
end)

holidays.load_cache()
refresh_all(false)
if cfg.sync_holidays ~= false then
  local _, boot_dt = read_clock()
  sync_holidays_for({ boot_dt.year, boot_dt.year + 1 }, false)
end
