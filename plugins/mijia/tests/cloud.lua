-- 只替换请求和回执，仍由真实 DLL 启动、回收工作线程，二维码由宿主解码。
local native, on = require "island.mijia", island.on
local request, ready, reply, err, cover
package.loaded["island.http"] = { request_async = function(opts, done)
    assert(not cover and not opts.headers and not opts.follow_redirects)
    cover = { url = opts.url, done = done }
    return function() cover = nil end
end }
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
    if expected == "cover" then
        local image = cover
        cover = nil
        assert(image and image.url == data)
        image.done({ status = 200, body = data:find("bad") and "invalid" or png })
        island.activity { id = "receipt" }
        return
    end
    assert((request or "idle") == expected, "意外的请求")
    request = nil
    if data == "qr" then reply = png
    elseif data == "timeout" then err = data
    elseif data ~= "" then reply = data end
    ready()
    island.activity { id = "receipt" }
end)
