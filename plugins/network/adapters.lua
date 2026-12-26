-- 仅设置页和手动模式枚举 IP 接口。自动模式沿用 island.network.sample 的主路由选择。
local ffi = require "ffi"
local iphlp, kernel, socket = ffi.load("iphlpapi"), ffi.load("kernel32"), ffi.load("ws2_32")
ffi.cdef[[
typedef struct NetUnicast {
    uint32_t length, flags;
    struct NetUnicast *next;
    const uint8_t *address;
    int32_t size;
    int32_t prefixOrigin, suffixOrigin, dadState;
} NetUnicast;
typedef struct NetAdapter {
    uint32_t length, index;
    struct NetAdapter *next;
    const char *name;
    NetUnicast *unicast;
    void *anycast, *multicast, *dns, *suffix, *description;
    const uint16_t *alias;
    uint8_t physical[8];
    uint32_t physicalLength, flags, mtu, type, status, ipv6Index, zones[16];
    void *prefix;
    uint64_t transmit, receive;
    void *wins, *gateway;
    uint32_t metric4, metric6;
    uint64_t luid;
} NetAdapter;
typedef struct {
    uint64_t luid;
    uint32_t index;
    uint8_t guid[16];
    uint16_t alias[257], description[257];
    uint32_t physicalLength;
    uint8_t physical[32], permanent[32];
    uint32_t mtu, type, tunnelType, media, medium, access, direction;
    uint8_t flags;
    uint32_t status, adminStatus, mediaState;
    uint8_t networkGuid[16];
    uint32_t connectionType;
    uint64_t transmit, receive, inOctets;
    uint64_t inUcast, inNUcast, inDiscards, inErrors, inUnknown, inUnicast, inMulticast, inBroadcast;
    uint64_t outOctets, outUcast, outNUcast, outDiscards, outErrors, outUnicast, outMulticast, outBroadcast, outQueue;
} NetIfRow;
uint32_t __stdcall GetAdaptersAddresses(uint32_t, uint32_t, void *, NetAdapter *, uint32_t *);
uint32_t __stdcall GetIfEntry2(NetIfRow *);
uint64_t __stdcall GetTickCount64(void);
int __stdcall WideCharToMultiByte(uint32_t, uint32_t, const uint16_t *, int, char *, int, const char *, int *);
const char *__stdcall inet_ntop(int, const void *, char *, size_t);
]]

local M = {}
local function alias(wide, fallback)
    if wide ~= nil then
        local out = ffi.new("char[1024]")
        local n = kernel.WideCharToMultiByte(65001, 0, wide, -1, out, 1024, nil, nil)
        if n > 1 then return ffi.string(out, n-1) end
    end
    return fallback
end

-- 优先 IPv4，然后是全局 IPv6 和链路本地 IPv6。地址顺序变化不重置基线。
local function address(item)
    local best, rank = "", 0
    local out = ffi.new("char[64]")
    while item ~= nil do
        local raw = item.address
        if item.length >= 44 and item.dadState >= 3 and raw ~= nil and item.size >= 16 then
            local family = ffi.cast("const uint16_t *", raw)[0]
            local start, score
            if family == 2 and raw[4] ~= 127 and raw[4] ~= 0 then
                start, score = 4, (raw[4] == 169 and raw[5] == 254) and 2 or 4
            elseif family == 23 and item.size >= 28 then
                start, score = 8, (raw[8] == 254 and raw[9] >= 128 and raw[9] < 192) and 1 or 3
            end
            if score and score >= rank and socket.inet_ntop(family, raw + start, out, 64) ~= nil then
                local ip = ffi.string(out)
                if ip ~= "::" and ip ~= "::1" and (score > rank or ip < best) then best, rank = ip, score end
            end
        end
        item = item.next
    end
    return best
end

local function enumerate(wanted)
    local size = ffi.new("uint32_t[1]", 16384)
    -- ERROR_BUFFER_OVERFLOW 期间网卡可能继续增减，按系统返回的长度有界重试。
    for _ = 1, 4 do
        if size[0] > 16 * 1024 * 1024 then break end
        local buf = ffi.new("uint8_t[?]", size[0])
        local first = ffi.cast("NetAdapter *", buf)
        local rc = iphlp.GetAdaptersAddresses(0, 0x0e, nil, first, size)
        if rc == 232 then return {} end -- ERROR_NO_DATA
        if rc == 0 then
            local result, at = {}, tonumber(kernel.GetTickCount64()) / 1000
            local entry = ffi.new("NetIfRow[1]")
            local a = first
            while a ~= nil do
                if a.length >= ffi.sizeof("NetAdapter") and a.type ~= 24 and a.name ~= nil then
                    local id = ffi.string(a.name):lower()
                    if id ~= "" and (not wanted or wanted[id]) then
                        local row = { id = id, name = alias(a.alias, id), online = a.status == 1 }
                        result[id] = row
                        if wanted and row.online then
                            -- 同一轮的 LUID 只用于取计数，设置里只保存跨重启稳定的 AdapterName。
                            local e = entry[0]
                            e.luid, e.index = a.luid, 0
                            if iphlp.GetIfEntry2(entry) == 0 and e.status == 1 and e.luid == a.luid then
                                row.at, row.ip = at, address(a.unicast)
                                row.network = ffi.string(e.networkGuid, 16)
                                row.sent, row.received = tonumber(e.outOctets), tonumber(e.inOctets)
                                if e.receive > 0 and e.receive ~= 0xffffffffffffffffULL then
                                    row.link = tonumber(e.receive)
                                end
                            else
                                row.online = false
                            end
                        end
                    end
                end
                a = a.next
            end
            -- first 和 a 指向 buf 内部，最后一次读取之前须保留缓冲区引用。
            assert(ffi.sizeof(buf) >= size[0])
            return result
        end
        if rc ~= 111 then break end
    end
end

function M.list()
    local rows = enumerate()
    if not rows then return {}, false end
    local list = {}
    for _, row in pairs(rows) do list[#list+1] = row end
    table.sort(list, function(a, b)
        if a.online ~= b.online then return a.online end
        if a.name ~= b.name then return a.name < b.name end
        return a.id < b.id
    end)
    return list, true
end

function M.read(selected)
    local wanted = {}
    for _, card in ipairs(selected) do wanted[card.id] = true end
    return enumerate(wanted)
end

return M
