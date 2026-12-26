-- 选择和逐卡统计各用独立的本机状态文件，支持中文路径，先写临时文件再原子替换。
local ffi = require "ffi"
ffi.cdef[[
uint32_t __stdcall GetEnvironmentVariableW(const uint16_t *, uint16_t *, uint32_t);
int __stdcall SHCreateDirectoryExW(void *, const uint16_t *, void *);
void *__stdcall CreateFileW(const uint16_t *, uint32_t, uint32_t, void *, uint32_t, uint32_t, void *);
int __stdcall ReadFile(void *, void *, uint32_t, uint32_t *, void *);
int __stdcall WriteFile(void *, const void *, uint32_t, uint32_t *, void *);
int __stdcall CloseHandle(void *);
int __stdcall MoveFileExW(const uint16_t *, const uint16_t *, uint32_t);
int __stdcall MultiByteToWideChar(uint32_t, uint32_t, const char *, int, uint16_t *, int);
]]
local kernel, shell = ffi.load("kernel32"), ffi.load("shell32")
local invalid = ffi.cast("void *", ffi.cast("intptr_t", -1))
local M = {}

local function paths(name)
    assert(name == "adapters" or name == "usage")
    local function join(base, n, suffix)
        local path = ffi.new("uint16_t[?]", n + #suffix + 1)
        if n > 0 then ffi.copy(path, base, n*2) end
        for i = 1, #suffix do path[n+i-1] = suffix:byte(i) end
        return path
    end
    local base = ffi.new("uint16_t[32768]")
    local n = kernel.GetEnvironmentVariableW(join(nil, 0, "LOCALAPPDATA"), base, 32768)
    if n == 0 or n >= 32768 then return end
    local dir = "\\Island\\state"
    local file = dir .. "\\network-" .. name .. ".tsv"
    return join(base, n, dir), join(base, n, file), join(base, n, file .. ".tmp")
end

function M.read(name, max_bytes)
    local _, file = paths(name)
    if not file then return nil end
    local h = kernel.CreateFileW(file, 0x80000000, 5, nil, 3, 0x80, nil)
    if h == invalid then return nil end
    local buf, len = ffi.new("char[?]", max_bytes+1), ffi.new("uint32_t[1]")
    local ok = kernel.ReadFile(h, buf, max_bytes+1, len, nil)
    kernel.CloseHandle(h)
    if ok == 0 or len[0] > max_bytes or len[0] == 0 then return nil end
    if kernel.MultiByteToWideChar(65001, 8, buf, len[0], nil, 0) == 0 then return nil end
    local data = ffi.string(buf, len[0])
    return data
end

function M.write(name, data)
    local dir, file, tmp = paths(name)
    if not dir then return false end
    shell.SHCreateDirectoryExW(nil, dir, nil)
    local h = kernel.CreateFileW(tmp, 0x40000000, 0, nil, 2, 0x80, nil)
    if h == invalid then return false end
    local len = ffi.new("uint32_t[1]")
    local ok = kernel.WriteFile(h, data, #data, len, nil)
    kernel.CloseHandle(h)
    return ok ~= 0 and len[0] == #data and kernel.MoveFileExW(tmp, file, 9) ~= 0
end

return M
