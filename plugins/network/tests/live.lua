-- Windows x64。仅在本机核对接口快照，不打印 IP、接口标识或名称，不请求外网。
package.path = "plugins/network/?.lua;" .. package.path
local ffi = require "ffi"
local adapters, meter = require "adapters", require "meter"
assert(ffi.sizeof("NetIfRow") == 1352 and ffi.offsetof("NetIfRow", "outOctets") == 1280)
assert(ffi.sizeof("NetAdapter") == 232)
local all, ok = adapters.list()
assert(ok, "IP Helper enumeration failed")
local previous, seen = nil, {}
local query = rawget(_G, "primary")
for _, v in ipairs(all) do
    assert(not seen[v.id] and #v.name > 0)
    seen[v.id] = true
end
ffi.cdef[[ void __stdcall Sleep(uint32_t); ]]
local compared = 0
for i = 1, 4 do
    local master = query and query()
    if i > 1 then ffi.C.Sleep(250) end
    local sample = assert(adapters.read(all))
    local _, detail, sent, received, dt = meter.combine(all, sample, previous)
    if previous and master then
        for id, row in pairs(detail.live) do
            local old = previous.live[id]
            if row.name == master.name and old and old.network == row.network then
                local guid = master.id:match("^%{?([%x%-]+)%}?:")
                assert(guid and (id == "{" .. guid:lower() .. "}" or id == guid:lower()))
                assert(row.sent >= master.sent and master.sent >= old.sent)
                assert(row.received >= master.received and master.received >= old.received)
                assert(row.link == master.link)
                compared = compared + 1
            end
        end
    end
    if dt then
        local tx, rx = 0, 0
        for _, item in ipairs(detail.items) do
            tx, rx = tx + (item.up or 0), rx + (item.down or 0)
        end
        assert(math.abs(tx * dt - sent) < 0.01 and math.abs(rx * dt - received) < 0.01)
    end
    previous = detail
end
print("PASS IP Helper: interfaces", #all, "online", previous.online, "native comparisons", compared)
