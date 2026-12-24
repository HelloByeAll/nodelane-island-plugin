//! 采集目标屏幕上的可见障碍物。坐标转换和移动策略由 Lua 决定。
mod adapters;
#[allow(dead_code, reason = "共用 Lua 5.1 绑定和原生 ABI 校验")]
#[path = "../../lua.rs"]
mod lua;
mod source;
mod uia;
mod watch;

use adapters::Enabled;
use lua::{Function, Lua};
use source::Source;
use std::ffi::{c_char, c_int, c_void};
use watch::{Mailbox, Watcher, intersection};
use windows::Win32::Foundation::RECT;

const TYPE: &std::ffi::CStr = c"island.obstacles.watcher";
type Slot = Option<Watcher>;
const _: () = assert!(align_of::<Slot>() <= 8);

#[link(name = "lua51", kind = "raw-dylib")]
unsafe extern "C-unwind" {
    fn lua_newuserdata(l: Lua, size: usize) -> *mut c_void;
    fn luaL_newmetatable(l: Lua, name: *const c_char) -> c_int;
    fn luaL_checkudata(l: Lua, i: c_int, name: *const c_char) -> *mut c_void;
    fn lua_setmetatable(l: Lua, index: c_int) -> c_int;
    fn lua_pushcclosure(l: Lua, f: Function, upvalues: c_int);
    fn lua_tonumber(l: Lua, index: c_int) -> f64;
    fn lua_toboolean(l: Lua, index: c_int) -> c_int;
    fn lua_gettop(l: Lua) -> c_int;
    fn lua_rawseti(l: Lua, index: c_int, key: c_int);
}

extern "C-unwind" fn start(lua: Lua) -> c_int {
    let toggle = |lua: Lua, index| {
        if lua.kind(index) != 1 {
            return Err(c"expected a boolean");
        }
        // SAFETY: 已确认参数为当前栈帧中的布尔值。
        Ok(unsafe { lua_toboolean(lua, index) } != 0)
    };
    let (Ok(browser), Ok(wps)) = (
        lua.field(1, c"browser", toggle),
        lua.field(1, c"wps", toggle),
    ) else {
        return lua.failure("expected boolean browser and wps options");
    };
    let enabled = Enabled {
        browser: browser.unwrap_or(true),
        wps: wps.unwrap_or(true),
    };
    let Some((post, handle)) = lua.host().and_then(|(api, h)| Some((api.post?, h))) else {
        return lua.failure("missing Island native API");
    };
    // SAFETY: LuaJIT x64 提供八字节对齐；在安装终结器后才创建钩子和后台线程。
    let slot = unsafe {
        let slot = lua_newuserdata(lua, size_of::<Slot>()).cast::<Slot>();
        slot.write(None);
        if luaL_newmetatable(lua, TYPE.as_ptr()) != 0 {
            lua_pushcclosure(lua, stop, 0);
            lua.set(c"__gc");
        }
        lua_setmetatable(lua, -2);
        slot
    };
    let Some(watcher) = Watcher::start(post, handle, enabled) else {
        return lua.failure("cannot start window observer");
    };
    // SAFETY: 栈顶 userdata 仍存活且无人借用。
    unsafe { slot.write(Some(watcher)) };
    1
}

extern "C-unwind" fn stop(lua: Lua) -> c_int {
    // SAFETY: 只有插件线程能取走工作线程，重复停止和回收无副作用。
    let worker = unsafe { (*luaL_checkudata(lua, 1, TYPE.as_ptr()).cast::<Slot>()).take() };
    drop(worker);
    0
}

extern "C-unwind" fn snapshot(lua: Lua) -> c_int {
    // SAFETY: 首参为观察器，之后每四个参数为一组物理像素边界。
    let count = unsafe { lua_gettop(lua) };
    if count % 4 != 1 {
        return lua.failure("expected screen rectangles");
    }
    let mut screens = Vec::new();
    for first in (2..=count).step_by(4) {
        let mut edges = [0; 4];
        for (i, v) in edges.iter_mut().enumerate() {
            let arg = first + i as i32;
            // SAFETY: 参数在当前调用帧内。
            let n = unsafe { lua_tonumber(lua, arg) };
            if lua.kind(arg) != 3 || n != (n as i32) as f64 {
                return lua.failure("expected integer screen bounds");
            }
            *v = n as i32;
        }
        let [left, top, right, bottom] = edges;
        if right <= left || bottom <= top {
            return lua.failure("empty screen");
        }
        screens.push(RECT {
            left,
            top,
            right,
            bottom,
        });
    }
    // SAFETY: 只在构建本地副本期间独占已校验的 userdata；不持有借用进入 Lua。
    let slot = unsafe { &mut *luaL_checkudata(lua, 1, TYPE.as_ptr()).cast::<Slot>() };
    let Some(w) = slot else {
        return lua.failure("observer stopped");
    };
    let rects = w.snapshot(screens);
    lua.table(0);
    for (i, (r, adapter)) in rects.into_iter().enumerate() {
        lua.table(5);
        lua.push_bytes(adapter.id());
        lua.set(c"adapter");
        for (key, value) in [
            (c"left", r.left),
            (c"top", r.top),
            (c"right", r.right),
            (c"bottom", r.bottom),
        ] {
            lua.push_integer(value as isize);
            lua.set(key);
        }
        // SAFETY: 数组和当前矩形分别位于 -2 和 -1。
        unsafe { lua_rawseti(lua, -2, i as i32 + 1) };
    }
    1
}

#[unsafe(no_mangle)]
extern "C-unwind" fn luaopen_island_obstacles(lua: Lua) -> c_int {
    lua.module(&[(c"start", start), (c"stop", stop), (c"snapshot", snapshot)])
}
