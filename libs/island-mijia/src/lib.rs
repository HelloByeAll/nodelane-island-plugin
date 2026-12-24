//! 米家云端会话。Lua 只在插件线程取回结果，工作线程仅投递无载荷唤醒。
mod devices;
#[allow(dead_code, reason = "复用 Lua 5.1 及宿主 ABI 2 绑定")]
#[path = "../../lua.rs"]
mod lua;
mod session;

use lua::{BusyGuard, Function, Lua, Post};
use session::{Body, Request, Session, valid_id};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::{mpsc as queue, oneshot};

type Result<T> = std::result::Result<T, &'static str>;

fn reason(e: mijia_desktop::error::AppError) -> &'static str {
    // 上游错误可能来自网络或第三方设备；不向 Lua 透传原文。
    match e.kind.as_str() {
        "authExpired" => "auth",
        "rateLimited" => "limited",
        "clientWithdrawn" => "withdrawn",
        "network" => "network",
        "credentialStore" => "storage",
        "permissionDenied" => "denied",
        "offline" => "offline",
        "unsupported" => "unsupported",
        "protocol" => "protocol",
        _ => "failed",
    }
}

struct Worker {
    send: queue::Sender<Request>,
    replies: mpsc::Receiver<Result<Body>>,
    stop: oneshot::Sender<()>,
    thread: JoinHandle<()>,
    busy: bool,
}

impl Worker {
    fn start(post: Post, handle: u64) -> std::io::Result<Self> {
        let (send, mut requests) = queue::channel(1);
        let (tx, replies) = mpsc::channel();
        let (stop, cancel) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("island-mijia".into())
            .stack_size(4 * 1024 * 1024)
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let work = async {
                    let mut session = Session::default();
                    while let Some(request) = requests.recv().await {
                        let seconds = if matches!(request, Request::Poll) {
                            610
                        } else {
                            45
                        };
                        let reply = tokio::time::timeout(
                            Duration::from_secs(seconds),
                            Box::pin(session.run(request)),
                        )
                        .await
                        .unwrap_or(Err("timeout"));
                        if tx.send(reply).is_err() {
                            break;
                        }
                        post(handle, c"island.mijia.ready".as_ptr(), std::ptr::null(), 0);
                    }
                };
                // 取消时丢弃正在轮询的 future；运行时在工作线程内析构并等待阻塞任务退出。
                rt.block_on(async {
                    tokio::select! { biased; _ = cancel => (), _ = work => () }
                });
            })?;
        Ok(Self {
            send,
            replies,
            stop,
            thread,
            busy: false,
        })
    }
}

const TYPE: &CStr = c"island.mijia.worker";
type Slot = Option<Worker>;
const _: () = assert!(align_of::<Slot>() <= 8);

#[link(name = "lua51", kind = "raw-dylib")]
unsafe extern "C-unwind" {
    fn lua_newuserdata(l: Lua, size: usize) -> *mut c_void;
    fn luaL_newmetatable(l: Lua, name: *const c_char) -> c_int;
    fn luaL_checkudata(l: Lua, i: c_int, name: *const c_char) -> *mut c_void;
    fn lua_setmetatable(l: Lua, index: c_int) -> c_int;
    fn lua_pushcclosure(l: Lua, f: Function, upvalues: c_int);
}

fn with_slot<T>(l: Lua, f: impl FnOnce(&mut Slot) -> T) -> T {
    // SAFETY: 只借用当前 VM 的已校验 userdata；闭包内不调用 Lua。
    unsafe { f(&mut *luaL_checkudata(l, 1, TYPE.as_ptr()).cast::<Slot>()) }
}

extern "C-unwind" fn start(l: Lua) -> c_int {
    let Some((post, handle)) = l.host().and_then(|(api, h)| Some((api.post?, h))) else {
        return l.failure("unavailable");
    };
    // SAFETY: 先安装终结器，脚本异常退出时也要在卸载 DLL 前回收线程。
    unsafe {
        let slot = lua_newuserdata(l, size_of::<Slot>()).cast::<Slot>();
        slot.write(None);
        if luaL_newmetatable(l, TYPE.as_ptr()) != 0 {
            lua_pushcclosure(l, close, 0);
            l.set(c"__gc");
        }
        lua_setmetatable(l, -2);
        let Ok(worker) = Worker::start(post, handle) else {
            return l.failure("unavailable");
        };
        slot.write(Some(worker));
    }
    1
}

extern "C-unwind" fn close(l: Lua) -> c_int {
    if let Some(worker) = with_slot(l, Option::take) {
        let _busy = BusyGuard::enter(l);
        let _ = worker.stop.send(());
        let _ = worker.thread.join();
    }
    0
}

fn parse(l: Lua) -> Option<Request> {
    match l.text(2).ok()?.as_str() {
        "login" => Some(Request::Login),
        "poll" => Some(Request::Poll),
        "homes" if l.kind(3) <= 0 => Some(Request::Homes(None)),
        "homes" => {
            let data = Body::new(l.bytes(3).ok()?);
            (1..=2560)
                .contains(&data.len())
                .then_some(Request::Homes(Some(data)))
        }
        "devices" => Some(Request::Devices(l.text(3).ok().filter(|id| valid_id(id))?)),
        "read" => {
            let ids: Vec<String> = serde_json::from_slice(&l.bytes(3).ok()?).ok()?;
            (ids.len() <= 8 && ids.iter().all(|id| valid_id(id))).then_some(Request::Read(ids))
        }
        "write" => {
            let id = l.text(3).ok()?;
            let key = l.text(4).ok()?;
            let value: serde_json::Value = serde_json::from_slice(&l.bytes(5).ok()?).ok()?;
            (valid_id(&id)
                && matches!(key.as_str(), "power" | "brightness")
                && (value.is_boolean() || value.is_number()))
            .then_some(Request::Write(id, key, value))
        }
        _ => None,
    }
}

extern "C-unwind" fn request(l: Lua) -> c_int {
    let Some(request) = parse(l) else {
        return l.failure("invalid");
    };
    let result = with_slot(l, |slot| {
        let worker = slot.as_mut().ok_or("closed")?;
        if worker.busy {
            return Err("busy");
        }
        worker.send.try_send(request).map_err(|_| "closed")?;
        worker.busy = true;
        Ok(())
    });
    if let Err(err) = result {
        return l.failure(err);
    }
    l.push_integer(1);
    1
}

extern "C-unwind" fn take(l: Lua) -> c_int {
    let reply = with_slot(l, |slot| {
        let worker = slot.as_mut()?;
        if !worker.busy {
            return None;
        }
        let result = match worker.replies.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("closed"),
        };
        worker.busy = false;
        Some(result)
    });
    match reply {
        Some(Ok(body)) => {
            l.push_bytes(&body);
            1
        }
        Some(Err(err)) => l.failure(err),
        None => 0,
    }
}

#[unsafe(no_mangle)]
extern "C-unwind" fn luaopen_island_mijia(l: Lua) -> c_int {
    l.module(&[
        (c"start", start),
        (c"request", request),
        (c"take", take),
        (c"close", close),
    ])
}
