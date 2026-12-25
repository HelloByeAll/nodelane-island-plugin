//! 只监听本机飞书向桌面展示的通知小窗。
#[allow(dead_code, reason = "复用 Lua 5.1 绑定和 ABI 2 校验")]
#[path = "../../lua.rs"]
mod lua;
mod popup;

use lua::{BusyGuard, Function, Lua};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    sync::mpsc,
    thread::{self, JoinHandle},
};

const TYPE: &CStr = c"island.feishu.worker";
const EVENT: &CStr = c"island.feishu.popup";
type Slot = Option<(mpsc::Sender<()>, JoinHandle<()>)>;
const _: () = assert!(align_of::<Slot>() <= 8);

#[link(name = "lua51", kind = "raw-dylib")]
unsafe extern "C-unwind" {
    fn lua_newuserdata(l: Lua, size: usize) -> *mut c_void;
    fn luaL_newmetatable(l: Lua, name: *const c_char) -> c_int;
    fn luaL_checkudata(l: Lua, i: c_int, name: *const c_char) -> *mut c_void;
    fn lua_setmetatable(l: Lua, index: c_int) -> c_int;
    fn lua_pushcclosure(l: Lua, f: Function, upvalues: c_int);
}

extern "C-unwind" fn watch(lua: Lua) -> c_int {
    let Some((post, plugin)) = lua.host().and_then(|(api, id)| Some((api.post?, id))) else {
        return lua.failure("missing Island native API");
    };
    // 先注册终结器；加载中断或插件未显式取消时也要在线程退出后才能卸载 DLL。
    let slot = unsafe {
        let slot = lua_newuserdata(lua, size_of::<Slot>()).cast::<Slot>();
        slot.write(None);
        if luaL_newmetatable(lua, TYPE.as_ptr()) != 0 {
            lua_pushcclosure(lua, finalize, 0);
            lua.set(c"__gc");
        }
        lua_setmetatable(lua, -2);
        slot
    };
    let (tx, rx) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("feishu-popup".into())
        .spawn(move || {
            if popup::run(rx, |text| {
                post(plugin, EVENT.as_ptr(), text.as_ptr().cast(), text.len());
            })
            .is_err()
            {
                // nil 表示 UIA 初始化失败，与读不到文字的通用提醒区分。
                post(plugin, EVENT.as_ptr(), std::ptr::null(), 0);
            }
        });
    let Ok(worker) = worker else {
        return lua.failure("unavailable");
    };
    // SAFETY: 上面的完整 userdata 仍在当前 Lua 栈顶，线程不持有它。
    unsafe { slot.write(Some((tx, worker))) };
    1
}

extern "C-unwind" fn finalize(lua: Lua) -> c_int {
    // SAFETY: 仅取出本模块分配的 userdata 一次。关闭通道打断等待。
    let slot = unsafe { luaL_checkudata(lua, 1, TYPE.as_ptr()).cast::<Slot>() };
    if let Some((tx, worker)) = unsafe { (*slot).take() } {
        drop(tx);
        let _ = worker.join();
    }
    0
}

extern "C-unwind" fn cancel(lua: Lua) -> c_int {
    let _busy = BusyGuard::enter(lua);
    finalize(lua)
}

#[unsafe(no_mangle)]
extern "C-unwind" fn luaopen_island_feishu(lua: Lua) -> c_int {
    lua.module(&[(c"watch", watch), (c"cancel", cancel)])
}
