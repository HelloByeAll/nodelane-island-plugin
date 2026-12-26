-- 岛内复选只保存网卡标识和名称，不修改宿主配置。
local storage, meter = require "storage", require "meter"
local header, max_bytes = "network-adapters-v1\n", 256*1024
local M = {}

function M.load()
    local data = storage.read("adapters", max_bytes)
    if not data then return {} end
    if data:sub(1, #header) ~= header or data:sub(-1) ~= "\n" then return {} end
    local list = {}
    for line in data:sub(#header+1):gmatch("([^\n]*)\n") do
        local id, name = line:match("^([^%c]+)\t([^%c]+)$")
        if not id or #id > 512 or #name > 2048 then return {} end
        list[#list+1] = { id = id, name = name }
    end
    return meter.selection(list)
end

function M.save(cards)
    local lines = { header }
    for _, card in ipairs(cards) do
        if card.id:find("%c") or #card.id > 512 or #card.name > 2048 then return false end
        lines[#lines+1] = card.id .. "\t" .. card.name:gsub("%c", " ") .. "\n"
    end
    local data = table.concat(lines)
    if #data > max_bytes then return false end
    return storage.write("adapters", data)
end

return M
