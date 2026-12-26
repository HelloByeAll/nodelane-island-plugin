-- UTC 秒和文件存取均为模拟。验证运行中、切换主出口、重载后的逐卡历史。
package.path = "plugins/network/?.lua;" .. package.path
local disk, writes, can_write = nil, 0, true
package.loaded.storage = {
    read = function(name) assert(name == "usage"); return disk end,
    write = function(name, data)
        assert(name == "usage")
        if not can_write then return false end
        writes, disk = writes + 1, data
        return true
    end,
}
local function restart()
    package.loaded.usage = nil
    return require "usage"
end
local usage = restart()
local time = 1700000040
local a, b = { id = "{af01-bcad}" }, { id = "{bc02-cdef}" }
local detail = { items = { a, b } }
local function push(minute, up, down)
    a.tx, a.rx, b.tx, b.rx = up, down, 2*up, 3*down
    usage.record(time + minute*60, detail)
end
usage.record(time, nil, { id = "AF01-BCAD:network" }, 100, 200)
push(0, 300, 400)
assert(writes == 0 and a.traffic.sent == 400 and b.traffic.received == 1200)
push(1, 200, 500)
assert(writes == 1 and a.traffic.hours[24].received == 1100)
push(60, 400, 1000)
assert(a.traffic.hours[23].sent == 400 and a.traffic.hours[24].sent == 600)
usage.flush()
usage = restart()
push(61, 0, 0)
assert(a.traffic.sent == 1000 and a.traffic.day_received == 2100 and b.traffic.sent == 1800)
push(1440, 0, 0)
assert(a.traffic.day_sent == 600 and a.traffic.sent == 1000)
push(1500, 30, 90)
assert(a.traffic.day_sent == 30 and b.traffic.day_received == 270)
can_write = false
push(1501, 10, 20)
assert(not a.traffic.persistent)
can_write = true
push(1502, 10, 20)
assert(a.traffic.persistent)
usage.flush()
usage = restart()
push(1502, 0, 0)
assert(a.traffic.day_sent == 50 and a.traffic.sent == 1050 and b.traffic.day_sent == 100)
push(100, 1, 1)
assert(a.traffic.day_sent == 1 and a.traffic.sent == 1051)
print("PASS per-card rolling 1440 minutes, 24 buckets, automatic GUID, reload, retry, clock rollback")
