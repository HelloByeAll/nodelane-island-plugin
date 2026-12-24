-- 只替换请求和回执，仍由真实 DLL 启动、回收工作线程，二维码由宿主解码。
local native, on = require "island.mijia", island.on
local request, ready, reply, err
local close = native.close
native.close = function(worker)
    request, reply, err = nil, nil, nil
    close(worker)
end
native.request = function(_, op, arg, key, value)
    assert(not request)
    if op == "homes" and arg then assert(arg == "session-test"); op, arg = "restore", nil end
    request = op .. (arg and ":" .. arg or "") .. (key and ":" .. key .. ":" .. value or "")
    return 1
end
native.take = function()
    local result, failure = reply, err
    reply, err = nil, nil
    return result, failure
end
island.secrets.get = function() return "session-test" end
island.on = function(event, fn)
    if event == "island.mijia.ready" then ready = fn end
    return on(event, fn)
end
on("step", function(input)
    local expected, data = input:match("^(%S+)%s*(.*)$")
    assert((request or "idle") == expected, "意外的请求")
    request = nil
    if data == "qr" then reply = png
    elseif data == "timeout" then err = data
    elseif data ~= "" then reply = data end
    ready()
    island.activity { id = "receipt" }
end)
