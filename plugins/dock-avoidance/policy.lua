local policy = {}

-- 窗口控件用物理坐标，落点和工作区均为目标屏的局部 DIP。
local function blockers(t, windows, occupied, gap)
    local m, s, result = t.monitor, t.scale, {}
    for _, r in ipairs(windows) do
        local l, top = math.max(0, r.left / s - m.x), math.max(0, r.top / s - m.y)
        local right = math.min(m.width, r.right / s - m.x)
        local bottom = math.min(m.height, r.bottom / s - m.y)
        if right > l and bottom > top then
            result[#result + 1] = {l - gap, top - gap, right + gap, bottom + gap, r.adapter}
        end
    end
    -- 先为同屏未移动的胶囊保留原位；已决策的胶囊改用新位置。
    for id, entry in pairs(occupied) do
        local other, r = entry.target, entry.rect
        if id ~= t.id and other.monitor.x == m.x and other.monitor.y == m.y and other.scale == s then
            result[#result + 1] = {r.x - 16, r.y - 16, r.x + other.home.width + 16, r.y + other.home.height + 16}
        end
    end
    return result
end

function policy.resolve(t, windows, occupied, gap, last)
    local home, work = t.home, t.work_area
    local obstacles = blockers(t, windows, occupied, gap)
    local function blocker(x, y)
        for _, b in ipairs(obstacles) do
            if x < b[3] and x + home.width > b[1] and y < b[4] and y + home.height > b[2] then
                return b
            end
        end
    end
    local right = work.x + work.width - home.width - 8
    local bottom = work.y + work.height - home.height - 8
    local hit = blocker(home.x, home.y)
    if not hit then
        -- 原位恢复后，只有当前落点仍安全，才能继续等待。
        if last and last.x <= right and last.y <= bottom and not blocker(last.x, last.y) then
            return last, true
        end
        return nil
    end
    local function search(start, finish)
        -- 副屏原点和尺寸由 f32 换算，贴右边界时消除末位误差。
        local x = math.min(home.x, right)
        if x < work.x + 8 then return nil end
        while x <= right do
            local y, next_x = start, math.huge
            while y <= finish do
                local b = blocker(x, y)
                if not b then return {id = t.id, x = x, y = y} end
                -- 只跳到能释放空间的边界，避免逐像素搜索。
                next_x, y = math.min(next_x, b[3]), b[4]
            end
            x = next_x
        end
    end
    -- 按原位命中的控件决定方向。WPS 先沿同一行向右跳过连续标签，整行放不下再向下找。
    if hit[5] == "wps" then
        local across = search(home.y, home.y)
        if across then return across end
    end
    local split = home.y + 5 * home.height
    return search(home.y, math.min(split, bottom)) or search(split, bottom)
end

return policy
