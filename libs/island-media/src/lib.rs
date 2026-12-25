//! The island.media Lua C module for Windows Global System Media Transport Controls.

mod audio;
mod callbacks;
mod lua;
mod lyrics;
mod media;
mod players;
mod runtime;
mod timeline;
mod watch;

use callbacks::Callbacks;
use lua::{Host, Lua};
use media::{Command, Source, State, Target};
use players::Like;
use runtime::{Apartment, Wait};
use std::{
    ffi::{CStr, CString, c_int},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use watch::{Snapshot, Worker};
use windows::core::Result;

const CLOSED: &str = "media module is closed";

struct Module {
    host: Option<Host>,
    worker: Option<Worker>,
    lyrics: Option<lyrics::Lookup>,
    output: Option<audio::Output>,
    callbacks: Option<Callbacks>,
    source: Option<Source>,
    like: Like,
    session_id: u64,
    // 会话跨调用保留，须先释放所有 WinRT 引用，再平衡本线程的 COM 初始化。
    _apartment: Option<Apartment>,
}

impl Module {
    fn new(host: Option<Host>) -> Result<Self> {
        Ok(Self {
            host,
            worker: None,
            lyrics: None,
            output: None,
            callbacks: None,
            source: None,
            like: Like::Unsupported,
            session_id: 0,
            _apartment: Apartment::for_query()?,
        })
    }

    fn bind(&mut self, source: Option<&Source>) -> u64 {
        // 只保留上次交给 Lua 的会话。监听线程即便先发布下一份快照也不能接管旧命令。
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if self.source.as_ref() != source {
            self.source = source.cloned();
            self.session_id = NEXT.fetch_add(1, Ordering::Relaxed);
        }
        self.session_id
    }

    fn query<T>(&mut self, run: impl FnOnce(&Wait, Option<&Source>) -> Result<T>) -> Result<T> {
        let _busy = self.host.map(Host::busy);
        let callbacks = match &mut self.callbacks {
            Some(callbacks) => callbacks,
            None => self.callbacks.insert(Callbacks::new()?),
        };
        let wait = Wait::new(callbacks, None);
        let result = run(&wait, self.source.as_ref())?;
        wait.check()?;
        Ok(result)
    }

    fn current(
        &mut self,
        fetch: impl FnOnce(&Wait, Option<&Source>) -> Result<Option<State>>,
    ) -> Snapshot {
        if let Some(snapshot) = self.worker.as_ref().and_then(Worker::cached) {
            return snapshot;
        }
        // 监听缓存失效时，旧管理器可能已经断连；首次回读就要重新获取，成功后唤醒监听。
        let watching = self.worker.is_some();
        let value = self.query(|wait, source| fetch(wait, if watching { None } else { source }));
        if value.is_ok()
            && let Some(worker) = &self.worker
        {
            worker.retry_listen();
        }
        Arc::new(value.map_err(|e| e.to_string()))
    }

    fn watch(&mut self, event: CString) -> std::result::Result<(), String> {
        let host = self.host.ok_or("missing Island native API")?;
        match &self.worker {
            Some(worker) => worker.add(event),
            None => self.worker = Some(Worker::start(host, event).map_err(|e| e.to_string())?),
        }
        Ok(())
    }

    fn cancel(&mut self, event: &CStr) {
        if self.worker.as_ref().is_some_and(|w| w.remove(event)) {
            let _busy = self.host.map(Host::busy);
            self.worker.take();
        }
    }
}

const FUNCTIONS: &[(&CStr, lua::Function)] = &[
    (c"current", current),
    (c"watch", watch),
    (c"play", play),
    (c"pause", pause),
    (c"toggle", toggle),
    (c"next", next),
    (c"previous", previous),
    (c"like", like),
    (c"seek", seek),
    (c"output", lua::output),
    (c"set_volume", lua::set_volume),
    (c"lyrics", lua::lyrics),
];

#[unsafe(no_mangle)]
extern "C-unwind" fn luaopen_island_media(lua: Lua) -> c_int {
    let host = match lua.host() {
        Ok(host) => host,
        Err(message) => return lua.error(message),
    };
    match Module::new(host) {
        Ok(module) => lua.open(module, FUNCTIONS),
        Err(_) => lua.error(c"media COM initialization failed"),
    }
}

extern "C-unwind" fn current(lua: Lua) -> c_int {
    let Some((snapshot, id)) = lua.with_module(|m| {
        let snapshot = m.current(media::current);
        // 喜欢的基准和播控目标取自同一份已交给 Lua 的快照。
        let state = snapshot.as_ref().as_ref().ok().and_then(Option::as_ref);
        m.like = state.map_or(Like::Unsupported, |s| s.like);
        let id = m.bind(state.map(|s| &s.source));
        (snapshot, id)
    }) else {
        return lua.failure(CLOSED);
    };
    match snapshot.as_ref() {
        Err(message) => return lua.failure(message),
        Ok(None) => lua.nil(),
        Ok(Some(state)) => push_state(lua, state, id),
    }
    1
}

fn push_state(lua: Lua, state: &State, id: u64) {
    lua.table(25);
    lua.bytes(id.to_string().as_bytes());
    lua.set(c"session_id");
    for (key, value) in [
        (c"app_id", state.track.app_id.as_str()),
        (c"title", state.track.title.as_str()),
        (c"artist", state.track.artist.as_str()),
        (c"album", state.track.album.as_str()),
        (c"status", state.status),
    ] {
        lua.bytes(value.as_bytes());
        lua.set(key);
    }
    // 网易云日志和增强会话的编号可能超过 Lua 数值的精确整数范围。
    if let Some(song) = state.netease_id.filter(|&id| id > 0) {
        lua.bytes(song.to_string().as_bytes());
        lua.set(c"netease_id");
    }
    if !state.is_video
        && let Some(line) = &state.track.lyric_line
    {
        lua.bytes(line.as_bytes());
        lua.set(c"lyric_line");
    }
    if let Some(liked) = state.like.liked() {
        lua.boolean(liked);
        lua.set(c"liked");
    }
    if let Some(error) = &state.like_error {
        lua.bytes(error.as_bytes());
        lua.set(c"like_error");
    }
    if let Some(cover) = &state.track.cover {
        lua.bytes(cover);
        lua.set(c"cover");
    } else if let Some(url) = &state.cover_url {
        lua.bytes(url.as_bytes());
        lua.set(c"cover_url");
    }
    lua.number(state.position());
    lua.set(c"position");
    lua.number(state.duration());
    lua.set(c"duration");
    lua.number(state.timeline.rate);
    lua.set(c"playback_rate");
    for (name, value) in [
        (c"playing", state.status == "playing"),
        (c"is_video", state.is_video),
        (
            c"supports_local_lyrics",
            !state.is_video && players::cached_lyrics(&state.track.app_id).is_some(),
        ),
        // SMTC 借用本地控件时仍是系统会话。
        (
            c"is_local_session",
            matches!(state.source, Source::Local(..)),
        ),
        (c"can_play", state.can_play),
        (c"can_pause", state.can_pause),
        (c"can_toggle", state.can_toggle),
        (c"can_next", state.can_next),
        (c"can_previous", state.can_previous),
        (c"supports_like", state.like != Like::Unsupported),
        (c"can_like", matches!(state.like, Like::Toggle(_))),
        (c"can_seek", state.can_seek),
    ] {
        lua.boolean(value);
        lua.set(name);
    }
}

extern "C-unwind" fn watch(lua: Lua) -> c_int {
    let name = match lua.event(1) {
        Ok(name) => name,
        Err(e) => return lua.error(e),
    };
    let sub = lua.subscription(&name);
    let result = lua
        .with_module(|m| m.watch(name))
        .unwrap_or_else(|| Err(CLOSED.into()));
    if let Err(message) = result {
        lua.unanchor(sub);
        return lua.failure(&message);
    }
    1
}

fn control(lua: Lua, command: Command) -> c_int {
    let Some(target) = lua.target() else {
        return lua.error(c"expected media state from current()");
    };
    let result = lua.with_module(|m| {
        let mut follow = watch::Follow::default();
        let result = if target.session_id != m.session_id {
            Err(media::changed())
        } else if command == Command::Like && !matches!(m.like, Like::Toggle(_)) {
            Ok(Some(false))
        } else if command == Command::Like && target.liked != m.like.liked() {
            Err(media::changed())
        } else if command == Command::Like
            && players::is_soda(&target.app_id)
            && let (Some(worker), Some(source)) = (&m.worker, &m.source)
        {
            // 订阅时把汽水跨进程校验和唯一一次点击交给媒体线程，Lua 只等待入队。
            return worker.queue_soda(source, target).map(Some);
        } else {
            m.query(|wait, source| match source {
                Some(source) => media::control(source, command, &target, wait, &mut follow),
                None => Ok(None),
            })
        };
        // 拒绝或断连也要重新读取能力和会话，不能让下一次点击一直复用失败的快照。
        if let Some(worker) = &m.worker {
            if command == Command::Like
                && matches!(result, Ok(Some(true)))
                && let Some(source) = &m.source
            {
                worker.follow_like(source.clone(), target, follow);
            } else {
                worker.retry_listen();
            }
        }
        result
    });
    let message = match result {
        Some(Ok(Some(true))) => {
            lua.boolean(true);
            return 1;
        }
        Some(Ok(Some(false))) => "media session declined the command",
        Some(Ok(None)) => "no current media session",
        Some(Err(ref error)) => &error.to_string(),
        None => CLOSED,
    };
    lua.boolean(false);
    lua.bytes(message.as_bytes());
    2
}

extern "C-unwind" fn play(lua: Lua) -> c_int {
    control(lua, Command::Play)
}
extern "C-unwind" fn pause(lua: Lua) -> c_int {
    control(lua, Command::Pause)
}
extern "C-unwind" fn toggle(lua: Lua) -> c_int {
    control(lua, Command::Toggle)
}
extern "C-unwind" fn next(lua: Lua) -> c_int {
    control(lua, Command::Next)
}
extern "C-unwind" fn previous(lua: Lua) -> c_int {
    control(lua, Command::Previous)
}
extern "C-unwind" fn like(lua: Lua) -> c_int {
    control(lua, Command::Like)
}
extern "C-unwind" fn seek(lua: Lua) -> c_int {
    match lua.seconds() {
        Ok(seconds) => control(lua, Command::Seek(seconds)),
        Err(message) => lua.error(message),
    }
}
