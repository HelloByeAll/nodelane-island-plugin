-- 快捷打开核心：设置归一化、图标获取与磁盘缓存、分页计算和打开动作。
local http = require "island.http"
local shortcuts = require "island.shortcuts"
local winfs = require "winfs"

local M = {}

M.KIND_LABELS = {
  url = "网址",
  file = "文件",
  folder = "文件夹",
  shortcut = "快捷方式",
  app = "程序",
}

local KINDS = { url = true, file = true, folder = true, shortcut = true, app = true }
local ICON_MODES = { auto = true, file = true, url = true, emoji = true }

local MAX_NET_ICON_BYTES = 2 * 1024 * 1024
local MAX_CUSTOM_ICON_BYTES = 8 * 1024 * 1024
local MAX_HTML_BYTES = 2 * 1024 * 1024
local MAX_PAGES = 8
local ROWS_PER_PAGE = 2
local UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) "
  .. "Chrome/126.0.0.0 Safari/537.36 NodeLaneIsland"

local state = {
  settings = nil,
  groups = {},
  items = {},
  cache = {},
  columns = 6,
  show_names = true,
  online_favicon = true,
  dir = nil,
  generation = 0,
  requests = {},
  on_change = nil,
  closed = false,
  syncing = false,
}

local function bump()
  if state.syncing or state.closed then return end
  if state.on_change then state.on_change() end
end

local function trim(text)
  return (text:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function clean_line(value)
  if type(value) ~= "string" then return "" end
  return trim((value:gsub("[%c]", " ")))
end

local function clean_path(value)
  local text = clean_line(value)
  if #text >= 2 then
    local first, last = text:sub(1, 1), text:sub(-1)
    if (first == '"' and last == '"') or (first == "'" and last == "'") then
      text = trim(text:sub(2, -2))
    end
  end
  return text
end

-- 与宿主 HTTP 校验一致：含空白、控制字符、反斜杠、用户信息或非法端口的地址直接拒绝，
-- 避免异步请求在解析参数时抛出错误、中断整次同步。
local function http_url_ok(url)
  if type(url) ~= "string" or #url < 10 or #url > 2048 then return false end
  if url:find("[\\%s%c]") then return false end
  local rest = url:match("^[hH][tT][tT][pP][sS]?://(.+)$")
  if not rest then return false end
  local authority = rest:match("^([^/?#]+)")
  if not authority or authority == "" or authority:find("@", 1, true) then return false end
  local host, port
  if authority:sub(1, 1) == "[" then
    host, port = authority:match("^(%[[^%]]+%])(.*)$")
  else
    host, port = authority:match("^([^:]+)(.*)$")
    if host and host:find("[<>\"{}|^`%%%[%]]") then return false end
  end
  if not host or host == "" then return false end
  if port ~= "" then
    local digits = port:match("^:(%d+)$")
    local number = digits and tonumber(digits)
    if not number or number < 1 or number > 65535 then return false end
  end
  return true
end

local function normalize_url(raw)
  local text = clean_line(raw)
  if text == "" then return nil end
  if not text:match("^[%a][%w+.-]*://") then
    text = "https://" .. text:gsub("^/+", "")
  end
  if not http_url_ok(text) then return nil end
  return text
end
M.normalize_url = normalize_url

local function default_name(kind, target)
  if kind == "url" then
    local host = target:match("^[%a][%w+.-]*://([^/?#]+)") or target
    host = host:gsub("^[^@]*@", ""):gsub("^www%.", "")
    return host ~= "" and host or target
  end
  local base = target:match("([^\\/]+)[\\/]*$") or target
  local stem = base:gsub("(%.[lL][nN][kK])$", ""):gsub("(%.[eE][xX][eE])$", "")
    :gsub("(%.[uU][rR][lL])$", ""):gsub("(%.[aA][pP][pP][rR][eE][fF]%-[mM][sS])$", "")
  return stem ~= "" and stem or base
end

local function normalize_item(raw)
  if type(raw) ~= "table" then return nil end
  local id = type(raw.id) == "string" and raw.id or ""
  if id == "" then return nil end
  local mode = raw.icon_mode
  if not ICON_MODES[mode] then mode = "auto" end
  local kind = raw.kind
  local url = normalize_url(raw.url)
  local path = clean_path(raw.path)
  if not KINDS[kind] then
    kind = (url and path == "") and "url" or "file"
  end
  local target = kind == "url" and url or path
  if not target or target == "" then return nil end
  local name = clean_line(raw.name)
  if name == "" then name = default_name(kind, target) end
  local group = type(raw.group) == "string" and raw.group or ""
  if group == "__ungrouped__" then group = "" end
  return {
    id = id,
    name = name,
    kind = kind,
    target = target,
    group = group,
    icon_mode = mode,
    icon_file = clean_path(raw.icon_file),
    icon_url = clean_line(raw.icon_url),
    icon_emoji = clean_line(raw.icon_emoji),
  }
end

local function effective_icon(item)
  local mode = item.icon_mode
  if mode == "file" and item.icon_file ~= "" then return "file", item.icon_file end
  if mode == "url" and item.icon_url ~= "" then return "url", item.icon_url end
  if mode == "emoji" and item.icon_emoji ~= "" then return "emoji", item.icon_emoji end
  return "auto"
end

local function signature(item, mode, value)
  if mode == "emoji" then return "emoji:" .. value end
  if mode == "file" then return "file:" .. value end
  if mode == "url" then return "url:" .. value end
  if item.kind == "url" then return "favicon:" .. item.target end
  return "shell:" .. item.target
end

local function valid_image(bytes)
  if type(bytes) ~= "string" then return false end
  local n = #bytes
  if n < 12 or n > MAX_CUSTOM_ICON_BYTES then return false end
  if bytes:sub(1, 8) == "\137PNG\r\n\26\n" then return true end
  local b1, b2 = bytes:byte(1), bytes:byte(2)
  if b1 == 0xFF and b2 == 0xD8 then return true end
  if bytes:sub(1, 4) == "\0\0\1\0" or bytes:sub(1, 4) == "\0\0\2\0" then return true end
  if bytes:sub(1, 4) == "GIF8" then return true end
  if bytes:sub(1, 2) == "BM" then return true end
  if bytes:sub(1, 4) == "RIFF" and bytes:sub(9, 12) == "WEBP" then return true end
  return false
end

-- 磁盘缓存：%LOCALAPPDATA%\Island\state\quick-shortcuts\icons\<key>.img，旁附签名文件校验来源。
local function u32(value)
  if value < 0 then return value + 4294967296 end
  return value
end

local function mul32(a, b)
  local alo, ahi = a % 65536, math.floor(a / 65536)
  local blo, bhi = b % 65536, math.floor(b / 65536)
  return (alo * blo + ((alo * bhi + ahi * blo) % 65536) * 65536) % 4294967296
end

local function fnv1a(text)
  local hash = 2166136261
  for i = 1, #text do
    hash = u32(bit.bxor(hash, text:byte(i)))
    hash = mul32(hash, 16777619)
  end
  return string.format("%08x", hash)
end

local function file_key(id)
  local safe = id:gsub("[^%w%-_]", "_")
  if #safe > 40 then safe = safe:sub(1, 40) end
  return safe .. "-" .. fnv1a(id)
end

local function cache_dir()
  if state.dir then return state.dir end
  local base = winfs.env("LOCALAPPDATA")
  if not base or base == "" then return nil end
  local root = base .. "\\Island\\state"
  local dir = root .. "\\quick-shortcuts\\icons"
  winfs.mkdir(base .. "\\Island")
  winfs.mkdir(root)
  winfs.mkdir(root .. "\\quick-shortcuts")
  winfs.mkdir(dir)
  state.dir = dir
  return dir
end

local function disk_paths(id)
  local dir = cache_dir()
  if not dir then return nil end
  local base = dir .. "\\" .. file_key(id)
  return base .. ".img", base .. ".sig"
end

local function load_disk(id, sig)
  local image_path, sig_path = disk_paths(id)
  if not image_path then return nil end
  local saved = winfs.read(sig_path, 4096)
  if saved ~= sig then return nil end
  local bytes = winfs.read(image_path, MAX_CUSTOM_ICON_BYTES)
  if bytes and valid_image(bytes) then return bytes end
  return nil
end

local function save_disk(id, sig, bytes)
  local image_path, sig_path = disk_paths(id)
  if not image_path then return end
  winfs.write_atomic(image_path, bytes)
  winfs.write_atomic(sig_path, sig)
end

local function clear_disk(id)
  local image_path, sig_path = disk_paths(id)
  if not image_path then return end
  winfs.remove(image_path)
  winfs.remove(sig_path)
end

-- HTTP 请求：全部异步，卸载时取消；每次回调先核对插件代号。
local function start_http(opts, handler)
  if state.closed then return nil end
  local entry = {}
  local ok, cancel = pcall(http.request_async, opts, function(reply, err)
    state.requests[entry] = nil
    if state.closed then return end
    handler(reply, err)
  end)
  if not ok or not cancel then return nil end
  entry.cancel = cancel
  state.requests[entry] = true
  return entry
end

local function http_get(url, timeout_ms, accept, handler)
  local headers = { ["User-Agent"] = UA, ["Accept"] = accept or "*/*" }
  return start_http({
    url = url,
    follow_redirects = true,
    max_redirects = 5,
    timeout_ms = timeout_ms or 8000,
    connect_timeout_ms = 5000,
    accept_encoding = "",
    headers = headers,
  }, function(reply, err)
    if err or not reply then
      handler(nil, err or "unavailable")
      return
    end
    if reply.status < 200 or reply.status >= 300 then
      handler(nil, "http_" .. tostring(reply.status))
      return
    end
    handler(reply.body or "", nil)
  end)
end

local function url_encode(text)
  return (text:gsub("[^%w%-_%.~]", function(ch)
    return string.format("%%%02X", ch:byte())
  end))
end

local function split_origin(url)
  local scheme, rest = url:match("^([%a][%w+.-]*)://(.+)$")
  if not scheme then return nil end
  scheme = scheme:lower()
  local authority = rest:match("^([^/?#]+)")
  if not authority or authority == "" then return nil end
  authority = authority:gsub("^[^@]*@", "")
  if authority == "" then return nil end
  local hostname = authority
  if authority:sub(1, 1) == "[" then
    hostname = authority:match("^(%[[^%]]+%])") or authority
  else
    hostname = authority:gsub(":%d*$", "")
  end
  hostname = hostname:lower()
  if hostname == "" then return nil end
  return scheme .. "://" .. authority, hostname, scheme
end

local function decode_entities(text)
  return (text:gsub("&amp;", "&"):gsub("&#38;", "&"):gsub("&#x26;", "&"))
end

local function resolve_href(origin, scheme, href)
  href = trim(decode_entities(href))
  if href == "" then return nil end
  local lower = href:lower()
  if lower:sub(1, 2) == "//" then return scheme .. ":" .. href end
  if lower:match("^https?://") then return href end
  if lower:match("^data:") or lower:match("^javascript:") or lower:match("^mailto:") then return nil end
  if href:sub(1, 1) == "/" then return origin .. href end
  return origin .. "/" .. href
end

local function attr(tag, lower, name)
  local _, finish = lower:find("[%s]" .. name .. "%s*=%s*")
  if not finish then return nil end
  local start = lower:find("%S", finish + 1)
  if not start then return nil end
  local quote = tag:sub(start, start)
  if quote == '"' or quote == "'" then
    local close = tag:find(quote, start + 1, true)
    if not close then return nil end
    return tag:sub(start + 1, close - 1)
  end
  local close = tag:find("[%s>]", start)
  return tag:sub(start, (close or (#tag + 1)) - 1)
end

local function html_icon_candidates(html, origin, scheme)
  local found, seen = {}, {}
  for tag in html:gmatch("<[lL][iI][nN][kK]%s[^>]*>") do
    local lower = tag:lower()
    local rel = attr(tag, lower, "rel")
    local href = attr(tag, lower, "href")
    if rel and href then
      rel = trim(rel:lower())
      if rel:find("icon", 1, true) and not rel:find("mask", 1, true) then
        local url = resolve_href(origin, scheme, href)
        if url and not url:lower():match("%.svg$") and not seen[url] and #url <= 2048 then
          local score = 2
          if rel:find("apple%-touch%-icon") then
            score = 5
          elseif rel:find("shortcut", 1, true) then
            score = 1
          elseif rel == "icon" then
            score = 3
          end
          local sizes = attr(tag, lower, "sizes") or ""
          local largest = 0
          for width in sizes:gmatch("(%d+)[xX]%d+") do
            largest = math.max(largest, tonumber(width) or 0)
          end
          if largest >= 64 then score = score + 2 end
          seen[url] = true
          found[#found + 1] = { url = url, score = score }
        end
      end
    end
  end
  table.sort(found, function(a, b)
    if a.score == b.score then return a.url < b.url end
    return a.score > b.score
  end)
  local urls = {}
  for i = 1, math.min(#found, 5) do urls[i] = found[i].url end
  return urls
end

-- 顶层解析函数互相引用，先声明。
local resolve_auto
local fetch_image
local fetch_favicon
local start_resolve

fetch_image = function(url, gen, done)
  if not http_url_ok(url) then
    done(nil, "invalid")
    return
  end
  local started = http_get(url, 8000, "image/*,*/*;q=0.8", function(body, err)
    if state.closed or gen ~= state.generation then return end
    if not body or #body < 12 or #body > MAX_NET_ICON_BYTES or not valid_image(body) then
      done(nil, err or "invalid")
      return
    end
    done(body)
  end)
  if not started then done(nil, "unavailable") end
end

-- 依次尝试候选图片地址，命中第一个有效图片后结束。
local function try_images(list, gen, done)
  local function alive()
    return not state.closed and gen == state.generation
  end
  local index = 1
  local function step()
    if not alive() then return end
    if index > #list then
      done(nil)
      return
    end
    local url = list[index]
    index = index + 1
    fetch_image(url, gen, function(bytes)
      if not alive() then return end
      if bytes then done(bytes) else step() end
    end)
  end
  step()
end

local SECOND_LEVEL = {}
for suffix in ([[ac.cn com.cn edu.cn gov.cn net.cn org.cn ac.uk co.uk gov.uk org.uk ac.jp co.jp ne.jp or.jp
  com.au net.au org.au com.hk edu.hk com.tw edu.tw com.sg com.br co.kr co.in co.nz com.mx co.za com.tr com.vn
  co.id co.th com.my com.ph com.ua com.ar com.co]]):gmatch("%S+") do
  SECOND_LEVEL[suffix] = true
end

-- 子域名站点常不单独部署 favicon，例如 learn.example.edu.cn 的图标位于 www.example.edu.cn。
local function parent_hosts(host)
  local out = {}
  local name = host:gsub("%.$", "")
  if name:find(":", 1, true) or name:match("^%d+%.%d+%.%d+%.%d+$") then return out end
  local labels = {}
  for label in name:gmatch("[^%.]+") do labels[#labels + 1] = label end
  for drop = 1, math.min(#labels - 2, 2) do
    local parent = {}
    for i = drop + 1, #labels do parent[#parent + 1] = labels[i] end
    local candidate = table.concat(parent, ".")
    if candidate ~= name and not SECOND_LEVEL[candidate] then
      out[#out + 1] = candidate
    end
  end
  return out
end

local function parent_favicons(scheme, host)
  local list = {}
  for _, name in ipairs(parent_hosts(host)) do
    local bare = name:gsub("^www%.", "")
    list[#list + 1] = scheme .. "://" .. bare .. "/favicon.ico"
    if bare == name then
      list[#list + 1] = scheme .. "://www." .. bare .. "/favicon.ico"
    else
      list[#list + 1] = scheme .. "://" .. name .. "/favicon.ico"
    end
  end
  return list
end

fetch_favicon = function(url, gen, done)
  local origin, host, scheme = split_origin(url)
  if not origin then
    done(nil, "invalid")
    return
  end
  local function alive()
    return not state.closed and gen == state.generation
  end
  local function finish(bytes, err)
    if alive() then done(bytes, err) end
  end
  local seen = {}
  local function unique(list)
    local out = {}
    for i = 1, #list do
      local value = list[i]
      if value and not seen[value] then
        seen[value] = true
        out[#out + 1] = value
      end
    end
    return out
  end
  local function declared(ref, next_step)
    if not alive() then return end
    local started = http_get(ref, 7000, "text/html,application/xhtml+xml,*/*;q=0.8", function(body, err)
      if not alive() then return end
      local candidates = {}
      if body and not err and #body > 0 and #body <= MAX_HTML_BYTES then
        candidates = html_icon_candidates(body, origin, scheme)
      end
      try_images(unique(candidates), gen, function(bytes)
        if not alive() then return end
        if bytes then finish(bytes) else next_step() end
      end)
    end)
    if not started then next_step() end
  end
  local function rest()
    if not alive() then return end
    local list = { origin .. "/favicon.ico" }
    local parents = parent_favicons(scheme, host)
    for i = 1, #parents do list[#list + 1] = parents[i] end
    if state.online_favicon then
      list[#list + 1] = "https://icons.duckduckgo.com/ip3/" .. host .. ".ico"
      list[#list + 1] = "https://www.google.com/s2/favicons?domain=" .. url_encode(host) .. "&sz=64"
    end
    try_images(unique(list), gen, function(bytes)
      if bytes then finish(bytes) else finish(nil, "unavailable") end
    end)
  end
  declared(url, function()
    if not alive() then return end
    -- 深层页面可能没有声明图标，再读取站点首页；条目本身就是首页时不重复请求。
    if url == origin or url == origin .. "/" then
      rest()
    else
      declared(origin .. "/", rest)
    end
  end)
end

resolve_auto = function(item, sig, entry, token, gen, save)
  local function current()
    return not state.closed and state.cache[item.id] == entry and entry.token == token
  end
  local function ok(bytes)
    if not current() then return end
    entry.bytes, entry.status, entry.error = bytes, "ok", nil
    if save then save_disk(item.id, sig, bytes) end
    bump()
  end
  local function failed(err)
    if not current() then return end
    entry.bytes, entry.status, entry.error = nil, "error", err or "unavailable"
    bump()
  end
  if item.kind == "url" then
    fetch_favicon(item.target, gen, function(bytes, err)
      if not current() then return end
      if bytes then ok(bytes) else failed(err) end
    end)
    return
  end
  local ok_kind, kind = pcall(shortcuts.path_kind, item.target)
  if not ok_kind then failed("unavailable"); return end
  if kind == "missing" then
    failed("missing")
    return
  end
  local ok_call, requested = pcall(shortcuts.icon, item.target, function(result)
    if not current() then return end
    if result and result.icon then
      ok(result.icon)
    else
      failed(result and result.error or "unavailable")
    end
  end)
  if not ok_call or not requested then failed("unavailable") end
end

start_resolve = function(item, mode, value, sig, entry, gen)
  local token = {}
  entry.token = token
  if mode == "emoji" then
    entry.status = "ok"
    return
  end
  local function current()
    return not state.closed and state.cache[item.id] == entry and entry.token == token
  end
  local function finish_ok(bytes, persist)
    if not current() then return end
    entry.bytes, entry.status, entry.error = bytes, "ok", nil
    if persist then save_disk(item.id, sig, bytes) end
    bump()
  end
  local function finish_error(err)
    if not current() then return end
    entry.bytes, entry.status, entry.error = nil, "error", err or "unavailable"
    bump()
  end
  local function fallback_to_auto()
    if item.kind == "url" then
      local cached = load_disk(item.id, sig)
      if cached then
        entry.bytes, entry.status, entry.error = cached, "ok", nil
        return true
      end
    end
    resolve_auto(item, sig, entry, token, gen, false)
    return true
  end

  if mode == "file" then
    local bytes = winfs.read(value, MAX_CUSTOM_ICON_BYTES)
    if bytes and valid_image(bytes) then
      entry.bytes, entry.status, entry.error = bytes, "ok", nil
      return
    end
    fallback_to_auto()
    return
  end

  if mode == "url" then
    local cached = load_disk(item.id, sig)
    if cached then
      entry.bytes, entry.status, entry.error = cached, "ok", nil
      return
    end
    fetch_image(value, gen, function(bytes, err)
      if not current() then return end
      if bytes then
        finish_ok(bytes, true)
      else
        entry.token = {}
        resolve_auto(item, sig, entry, entry.token, gen, false)
      end
    end)
    return
  end

  -- auto：命中磁盘缓存直接使用，否则异步获取。
  local cached = load_disk(item.id, sig)
  if cached then
    entry.bytes, entry.status, entry.error = cached, "ok", nil
    return
  end
  resolve_auto(item, sig, entry, token, gen, true)
end

local function clean_columns(value)
  local n = math.floor(tonumber(value) or 6)
  if n < 4 then return 4 end
  if n > 6 then return 6 end
  return n
end

function M.init(opts)
  state.on_change = opts and opts.on_change or nil
end

function M.sync(settings)
  if state.closed then return end
  state.syncing = true
  state.settings = settings or {}
  local raw_groups = type(state.settings.groups) == "table" and state.settings.groups or {}
  local groups, seen = {}, {}
  for i = 1, #raw_groups do
    local raw = raw_groups[i]
    if type(raw) == "table" and type(raw.id) == "string" and raw.id ~= "" and not seen[raw.id] then
      seen[raw.id] = true
      local name = clean_line(raw.name)
      groups[#groups + 1] = { id = raw.id, name = name ~= "" and name or "未命名分组" }
    end
  end
  local raw_items = type(state.settings.items) == "table" and state.settings.items or {}
  local items, seen_items = {}, {}
  for i = 1, #raw_items do
    local item = normalize_item(raw_items[i])
    if item and not seen_items[item.id] then
      seen_items[item.id] = true
      items[#items + 1] = item
    end
  end
  state.groups, state.items = groups, items
  state.columns = clean_columns(state.settings.columns)
  state.show_names = state.settings.show_names ~= false
  state.online_favicon = state.settings.online_favicon ~= false

  state.generation = state.generation + 1
  local gen = state.generation
  local previous = state.cache
  local cache, pending = {}, {}
  for _, item in ipairs(items) do
    local mode, value = effective_icon(item)
    local sig = signature(item, mode, value)
    local old = previous[item.id]
    if old and old.sig == sig and old.status == "ok" then
      old.token = nil
      cache[item.id] = old
    else
      local entry = { sig = sig, status = "loading", gen = gen }
      cache[item.id] = entry
      pending[#pending + 1] = { item = item, mode = mode, value = value, sig = sig, entry = entry }
    end
  end
  -- 先发布新缓存再开始解析：同步失败的结果也能被 current() 找到对应条目。
  state.cache = cache
  for i = 1, #pending do
    local job = pending[i]
    start_resolve(job.item, job.mode, job.value, job.sig, job.entry, gen)
  end
  state.syncing = false
  bump()
end

function M.groups()
  return state.groups
end

function M.items()
  return state.items
end

function M.icon(item)
  return state.cache[item.id]
end

function M.columns()
  return state.columns
end

function M.show_names()
  return state.show_names
end

function M.pages()
  local per_page = state.columns * ROWS_PER_PAGE
  local grouped, index = {}, {}
  for _, group in ipairs(state.groups) do
    index[group.id] = #grouped + 1
    grouped[#grouped + 1] = { id = group.id, name = group.name, items = {} }
  end
  for _, item in ipairs(state.items) do
    local slot = index[item.group]
    if not slot then
      slot = index[""]
      if not slot then
        slot = #grouped + 1
        index[""] = slot
        grouped[slot] = { id = "", name = "未分组", items = {} }
      end
    end
    local list = grouped[slot].items
    list[#list + 1] = item
  end
  local pages = {}
  for _, group in ipairs(grouped) do
    local total = #group.items
    if total > 0 then
      local chunks = math.ceil(total / per_page)
      for chunk = 1, chunks do
        if #pages >= MAX_PAGES then return pages end
        local items = {}
        for i = (chunk - 1) * per_page + 1, math.min(chunk * per_page, total) do
          items[#items + 1] = group.items[i]
        end
        pages[#pages + 1] = {
          key = "page:" .. group.id .. ":" .. chunk,
          group_id = group.id,
          group_name = group.name,
          chunk = chunk,
          chunks = chunks,
          total_in_group = total,
          items = items,
        }
      end
    end
  end
  return pages
end

function M.stats()
  local ok, failed, loading = 0, 0, 0
  for _, item in ipairs(state.items) do
    local entry = state.cache[item.id]
    if entry then
      if entry.status == "ok" then
        ok = ok + 1
      elseif entry.status == "error" then
        failed = failed + 1
      else
        loading = loading + 1
      end
    else
      loading = loading + 1
    end
  end
  return { ok = ok, error = failed, loading = loading, total = #state.items, groups = #state.groups }
end

function M.refresh_all()
  if state.closed then return end
  for _, item in ipairs(state.items) do
    clear_disk(item.id)
  end
  state.cache = {}
  M.sync(state.settings)
end

function M.open(item)
  if not item or type(item.target) ~= "string" or item.target == "" then
    return nil, "没有可打开的目标"
  end
  if item.kind ~= "url" then
    local ok_kind, kind = pcall(shortcuts.path_kind, item.target)
    if not ok_kind then return nil, "无法访问系统接口" end
    if kind == "missing" then return nil, "找不到目标文件或文件夹" end
  end
  local ok, result = pcall(shortcuts.open, item.target)
  if not ok then return nil, "无法打开目标" end
  if result then return true end
  return nil, "系统无法打开该目标"
end

function M.shutdown()
  if state.closed then return end
  state.closed = true
  state.generation = state.generation + 1
  for entry in pairs(state.requests) do
    if entry.cancel then pcall(entry.cancel) end
  end
  state.requests = {}
  pcall(shortcuts.close)
end

return M
