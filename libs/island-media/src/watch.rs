mod window;

use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::{
        CurrentSessionChangedEventArgs, MediaPropertiesChangedEventArgs,
        PlaybackInfoChangedEventArgs, SessionsChangedEventArgs, TimelinePropertiesChangedEventArgs,
    },
    Win32::{
        Foundation::ERROR_TIMEOUT,
        System::{Com::COINIT_MULTITHREADED, Threading::INFINITE},
    },
    core::{Interface, Result, RuntimeType},
};

use crate::{
    callbacks::Callbacks,
    lua::Host,
    media::{self, Cache, Manager, Session, Source, State, sessions},
    players::{Like, Removal, SodaReceipt},
    runtime::{Apartment, Event, Wait, wait_for},
};

pub(crate) type Snapshot = Arc<std::result::Result<Option<State>, String>>;

const SETTLE: Duration = Duration::from_millis(300);
const RETRY: Duration = Duration::from_secs(3);
const LIKE_RETRY: Duration = Duration::from_millis(700);
const SODA_POLL: Duration = Duration::from_millis(400);
// 汽水被遮挡时可能完全不发新提示。留出动画时间后直接复核控件，不能一直锁住红心。
const SODA_TIMEOUT: Duration = Duration::from_millis(1200);

#[derive(Default)]
enum Focus {
    #[default]
    Other,
    // 新标题的首次稳定复查前，纯进度事件不能抹掉切歌证据。
    Music {
        stable_at: Instant,
    },
    Leaving {
        deadline: Instant,
        limit: Instant,
    },
}

impl Focus {
    // 只确认音乐优先级的丢失。恢复播放或另一款音乐接管时立即放行，普通进度通知不续期。
    fn update(&mut self, music: bool, changing: bool, now: Instant) -> Option<Instant> {
        if music {
            if !matches!(self, Self::Music { .. }) {
                *self = Self::Music { stable_at: now };
            }
            return None;
        }
        let (deadline, limit) = match *self {
            Self::Other => return None,
            Self::Music { stable_at } => {
                let delay = if now < stable_at { RETRY } else { SETTLE };
                (now + delay, now + RETRY)
            }
            Self::Leaving { deadline, limit } => (deadline, limit),
        };
        // 确认切歌后，迟到的暂停、停止不能缩短等待；始终受首次降级时的恢复期限约束。
        let deadline = if changing { limit } else { deadline };
        if now >= deadline {
            *self = Self::Other;
            return None;
        }
        *self = Self::Leaving { deadline, limit };
        Some(deadline)
    }
}

#[derive(Default)]
struct Recheck {
    settle: Option<Instant>,
    like: Option<LikeReadback>,
}

struct LikeReadback {
    source: Source,
    target: media::Target,
    next: Instant,
    follow: Follow,
    last: Instant,
}

#[derive(Default)]
pub(crate) enum Follow {
    #[default]
    Regular,
    Qq(Removal),
    Soda(SodaReceipt),
}

impl LikeReadback {
    fn new(source: Source, target: media::Target, follow: Follow, sent: Instant) -> Self {
        let (first, last) = if matches!(follow, Follow::Soda(_)) {
            (SODA_POLL, SODA_TIMEOUT)
        } else {
            (SETTLE, LIKE_RETRY * 2)
        };
        Self {
            source,
            target,
            next: sent + first,
            follow,
            last: sent + last,
        }
    }
}

impl Recheck {
    fn receive(&mut self, shared: &Shared) {
        // 自动重置事件会合并多次通知，普通播控和喜欢各自保留截止点。
        let pending = std::mem::take(&mut *shared.pending.lock().expect("media recheck lock"));
        self.settle = pending.settle.or(self.settle);
        // 首次消费时可能已过期，仍交给 take_due 合并为最后一次补读。
        if let Some(check) = pending.like {
            self.like = Some(check);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let like = self.like.as_ref().map(|check| match &check.follow {
            Follow::Qq(removal) => check.next.min(removal.next),
            _ => check.next,
        });
        self.settle.into_iter().chain(like).min()
    }

    fn take_due(&mut self, now: Instant) -> bool {
        let mut settle = self.settle.take_if(|at| *at <= now).is_some();
        if let Some(check) = &mut self.like
            && let Follow::Qq(removal) = &mut check.follow
            && now >= removal.next
        {
            // 短间隔只查窗口和输入。发现模态框才重选会话，关闭后重新开始红心补读。
            match removal.tick(now) {
                Some(refresh) => settle |= refresh,
                None => {
                    check.follow = Follow::Regular;
                    check.next = now + SETTLE;
                    check.last = now + LIKE_RETRY * 2;
                    return true;
                }
            }
        }
        if let Some(check) = &mut self.like
            && now >= check.next
        {
            // 慢读跨过多个截止点时只补读一次。
            if now >= check.last
                && let Follow::Qq(removal) = &check.follow
            {
                check.next = removal.deadline;
            } else if now >= check.last && matches!(check.follow, Follow::Soda(_)) {
                // 切换前后台时两套图标可能晚于提示更新。解除等待后若仍是旧值，沿用普通补读，不再锁按钮。
                check.follow = Follow::Regular;
                check.next = now + LIKE_RETRY;
                check.last = now + LIKE_RETRY * 2;
            } else if now >= check.last {
                self.like = None;
            } else {
                check.next = match check.follow {
                    Follow::Soda(_) => (now + SODA_POLL).min(check.last),
                    _ if now < check.last - LIKE_RETRY => check.last - LIKE_RETRY,
                    _ => check.last,
                };
            }
            return true;
        }
        settle
    }

    fn observe(&mut self, state: &mut State, receipt: Option<SodaReceipt>, stop: &Event) {
        // SMTC 切换跳转方式或临时丢失窗口会更新播控凭据，但不代表换了红心。
        self.like.take_if(|check| {
            let changed = match (&check.source, &state.source) {
                (
                    Source::System {
                        session, song_id, ..
                    },
                    Source::System {
                        session: next,
                        song_id: id,
                        ..
                    },
                ) => session != next || song_id != id,
                (old, new) => old != new,
            };
            // 切歌通知可能在命令线程交接补读请求前就被消费，仍须核对派发时的曲目。
            if changed || state.is_video || !check.target.matches(&state.track) {
                return true;
            }
            let flipped = state
                .like
                .liked()
                .is_some_and(|v| Some(v) != check.target.liked);
            if !flipped && let Follow::Qq(removal) = &mut check.follow {
                removal.observe(state, stop);
            }
            if let Follow::Soda(phase) = &mut check.follow {
                // 提示和稳定图标可能分两轮到达；纯进度通知不改变等待阶段。
                if let Some(next) = receipt {
                    *phase = next;
                }
                if !flipped || *phase != SodaReceipt::Confirmed {
                    state.like = crate::Like::Pending(check.target.liked);
                    return false;
                }
            }
            flipped
        });
    }
}

#[derive(Default)]
struct Route {
    subscribers: usize,
    pending: bool,
}

#[derive(Default)]
struct Shared {
    published: Mutex<Option<Snapshot>>,
    soda: Mutex<Option<(Source, media::Target, Instant)>>,
    routes: Mutex<BTreeMap<CString, Route>>,
    pending: Mutex<Recheck>,
}

impl Shared {
    fn take_soda(&self) -> Option<(Source, media::Target, Instant)> {
        let mut queued = self.soda.lock().expect("media command lock");
        let (source, target, at) = queued.take()?;
        let mut published = self.published.lock().expect("media cache lock");
        let state = Arc::make_mut(published.as_mut()?).as_mut().ok()?.as_mut()?;
        // 入队前正在读取的快照可能已经换歌。交接前禁用旧值，释放锁后才跨进程调用。
        if state.source != source
            || !target.matches(&state.track)
            || state.like != Like::Toggle(target.liked)
        {
            return None;
        }
        state.like = Like::Pending(target.liked);
        state.like_error = None;
        Some((source, target, at))
    }

    fn read(&self) -> Option<Snapshot> {
        // Errors deduplicate notifications, but cannot answer a later current() call.
        self.published
            .lock()
            .expect("media cache lock")
            .as_ref()
            .filter(|snapshot| snapshot.is_ok())
            .cloned()
    }

    fn add(&self, name: CString) {
        let mut routes = self.routes.lock().expect("media routes lock");
        let route = routes.entry(name).or_default();
        route.subscribers += 1;
        route.pending = true;
    }

    fn remove(&self, name: &CStr) -> bool {
        let mut routes = self.routes.lock().expect("media routes lock");
        if let Some(route) = routes.get_mut(name) {
            route.subscribers -= 1;
            if route.subscribers == 0 {
                routes.remove(name);
            }
        }
        routes.is_empty()
    }

    fn publish(&self, value: Result<Option<State>>, post: impl Fn(&CStr) -> bool) {
        let snapshot = Arc::new(value.map_err(|e| e.to_string()));
        let old = self
            .published
            .lock()
            .expect("media cache lock")
            .replace(snapshot.clone());
        // Compare artwork outside the lock used by current().
        self.notify(old.as_ref() != Some(&snapshot), post);
    }

    fn notify(&self, changed: bool, post: impl Fn(&CStr) -> bool) {
        let mut routes = self.routes.lock().expect("media routes lock");
        // Keep cancellation ordered with posts. A rejected post stays pending for the next event.
        for (name, route) in routes.iter_mut() {
            if changed || route.pending {
                route.pending = !post(name);
            }
        }
    }
}

pub(crate) struct Worker {
    shared: Arc<Shared>,
    stop: Arc<Event>,
    added: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(host: Host, event: CString) -> Result<Self> {
        let stop = Event::new(true)?;
        let added = Event::new(false)?;
        let shared = Arc::new(Shared::default());
        shared.add(event);
        let worker_stop = stop.clone();
        let subscribed = added.clone();
        let output = shared.clone();
        let thread = thread::Builder::new()
            .name("island.media".into())
            .spawn(move || {
                loop {
                    let Err(error) = listen(&worker_stop, &subscribed, &output, host) else {
                        break;
                    };
                    if worker_stop.signaled() {
                        break;
                    }
                    output.publish(Err(error), |name| host.post(name));
                    // 管理器断连时没有后续会话事件。即使同步回读也失败，仍须能自行恢复。
                    match wait_for([&worker_stop, &subscribed], 3000) {
                        Ok(1) => {}
                        Err(e) if e.code() == ERROR_TIMEOUT.to_hresult() => {}
                        _ => break,
                    }
                }
            })?;
        Ok(Self {
            shared,
            stop,
            added,
            thread: Some(thread),
        })
    }

    pub fn add(&self, name: CString) {
        self.shared.add(name);
        self.retry_listen();
    }

    pub fn remove(&self, name: &CStr) -> bool {
        self.shared.remove(name)
    }

    pub fn cached(&self) -> Option<Snapshot> {
        self.shared.read()
    }

    pub fn queue_soda(&self, source: &Source, target: media::Target) -> Result<bool> {
        let mut queued = self.shared.soda.lock().expect("media command lock");
        let snapshot = self.shared.read().ok_or_else(media::changed)?;
        let Ok(Some(state)) = snapshot.as_ref() else {
            return Err(media::changed());
        };
        target.check(source == &state.source, &state.track, state.status)?;
        if queued.is_some() || state.like != Like::Toggle(target.liked) {
            return Ok(false);
        }
        *queued = Some((source.clone(), target, Instant::now()));
        self.added.signal();
        Ok(true)
    }

    pub fn follow_like(&self, source: Source, target: media::Target, follow: Follow) {
        let check = LikeReadback::new(source, target, follow, Instant::now());
        self.shared.pending.lock().expect("media recheck lock").like = Some(check);
        self.added.signal();
    }

    pub fn retry_listen(&self) {
        self.shared
            .pending
            .lock()
            .expect("media recheck lock")
            .settle = Some(Instant::now() + SETTLE);
        self.added.signal();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.signal();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type Revoke<S> = fn(&S, i64) -> Result<()>;

pub(crate) struct Events<S> {
    source: S,
    tokens: Vec<(i64, Revoke<S>)>,
}

impl<S: Interface + RuntimeType + 'static> Events<S> {
    fn new(source: S) -> Self {
        Self {
            source,
            tokens: Vec::new(),
        }
    }

    fn subscribe<A: Interface + RuntimeType + 'static>(
        &mut self,
        handler: TypedEventHandler<S, A>,
        add: impl FnOnce(&S, &TypedEventHandler<S, A>) -> Result<i64>,
        revoke: Revoke<S>,
    ) -> Result<()> {
        let token = add(&self.source, &handler)?;
        self.tokens.push((token, revoke));
        Ok(())
    }
}

impl<S> Drop for Events<S> {
    fn drop(&mut self) {
        for (token, revoke) in self.tokens.drain(..) {
            let _ = revoke(&self.source, token);
        }
    }
}

pub(crate) fn bind_session(
    session: Session,
    callbacks: &Callbacks,
    changed: &Arc<Event>,
    playback: &Arc<Event>,
    timeline: bool,
) -> Result<Events<Session>> {
    let mut events = Events::new(session);
    events.subscribe(
        callbacks.changed::<_, MediaPropertiesChangedEventArgs>(changed.clone())?,
        |s, h| s.MediaPropertiesChanged(h),
        Session::RemoveMediaPropertiesChanged,
    )?;
    events.subscribe(
        callbacks.changed::<_, PlaybackInfoChangedEventArgs>(playback.clone())?,
        |s, h| s.PlaybackInfoChanged(h),
        Session::RemovePlaybackInfoChanged,
    )?;
    if timeline {
        events.subscribe(
            callbacks.changed::<_, TimelinePropertiesChangedEventArgs>(playback.clone())?,
            |s, h| s.TimelinePropertiesChanged(h),
            Session::RemoveTimelinePropertiesChanged,
        )?;
    }
    Ok(events)
}

fn listen(stop: &Event, added: &Event, shared: &Shared, host: Host) -> Result<()> {
    let _apartment = Apartment::init(COINIT_MULTITHREADED)?;
    let callbacks = Callbacks::new()?;
    let changed = Event::new(false)?;
    let candidates = Event::new(false)?;
    let playback = Event::new(false)?;
    let mut manager = Events::new(media::manager(&Wait::new(&callbacks, Some(stop)))?);
    manager.subscribe(
        callbacks.changed::<_, SessionsChangedEventArgs>(changed.clone())?,
        |m, h| m.SessionsChanged(h),
        Manager::RemoveSessionsChanged,
    )?;
    manager.subscribe(
        callbacks.changed::<_, CurrentSessionChangedEventArgs>(changed.clone())?,
        |m, h| m.CurrentSessionChanged(h),
        Manager::RemoveCurrentSessionChanged,
    )?;
    let mut sessions = Vec::new();
    let mut subscriptions: Vec<Events<Session>> = Vec::new();
    let mut rescan = false;
    let mut selected = None;
    let mut focus = Focus::default();
    let mut cache = Cache::default();
    cache.adapter.stop = Some(stop);
    let mut reload = true;
    let mut recheck = Recheck::default();
    let mut like_error = None;
    let mut windows = window::Events::default();
    let mut handles = vec![
        stop.handle(),
        changed.handle(),
        playback.handle(),
        added.handle(),
        candidates.handle(),
    ];
    let fixed = handles.len();
    loop {
        if stop.signaled() {
            return Ok(());
        }
        // 进度句柄排在 added 前面，连续唤醒时也要接收已经排队的回读请求。
        if added.signaled() {
            recheck.receive(shared);
        }
        if let Some((source, target, at)) = shared.take_soda() {
            shared.notify(true, |name| host.post(name));
            let mut follow = Follow::default();
            // 过期手势不补发。命令与下一轮快照分别计时，失败也要刷新缓存。
            let result = if at.elapsed() > Duration::from_secs(1) {
                Err(media::changed())
            } else {
                media::control(
                    &source,
                    media::Command::Like,
                    &target,
                    &Wait::new(&callbacks, Some(stop)),
                    &mut follow,
                )
            };
            if matches!(result, Ok(Some(true))) {
                recheck.like = Some(LikeReadback::new(source, target, follow, Instant::now()));
            } else {
                let error = result.err().map_or_else(
                    || "media session declined the command".into(),
                    |e| e.to_string(),
                );
                like_error = Some((target, error));
                cache.adapter.refresh_window(None);
                reload = true;
            }
        }
        let wait = Wait::new(&callbacks, Some(stop));
        wait.check()?;
        // 句柄持续有信号时，即便等待 0 毫秒也不会超时，须在读取前检查截止点。
        let now = Instant::now();
        let settle_due = recheck.settle.is_some_and(|at| at <= now);
        if recheck.take_due(now) {
            // 汽水提示轮询只需核对播放区，最后一次或另有状态变更才重新读取封面。
            let receipt = recheck.like.as_ref().and_then(|check| match check.follow {
                Follow::Soda(phase) => Some(phase),
                _ => None,
            });
            reload |= settle_due || receipt.is_none();
            // 窗口变化和命令回读必须绕过同曲缓存，不能被高频歌词通知推迟。
            cache.adapter.refresh_window(receipt);
        }
        reload |= matches!(focus, Focus::Leaving { deadline, .. } if now >= deadline);
        if std::mem::take(&mut rescan) || reload || candidates.signaled() {
            sessions = sessions::list(&manager.source)?;
            // 先订阅再异步读曲目。后台属性只触发重选，避免歌词变化导致前台重读封面和播放栏。
            if !subscriptions
                .iter()
                .map(|s| &s.source)
                .eq(sessions.iter().map(|c| &c.session))
            {
                subscriptions = sessions
                    .iter()
                    .filter_map(|c| {
                        let active = selected.as_ref() == Some(&c.session);
                        bind_session(
                            c.session.clone(),
                            &callbacks,
                            if active { &changed } else { &candidates },
                            &playback,
                            active || c.bridge(),
                        )
                        .ok()
                    })
                    .collect();
            }
        }
        let choice = sessions::select(&sessions, &wait)?;
        let local = choice.local(&manager.source, &mut cache.adapter, reload);
        let active = choice.system.filter(|_| local.is_none());
        let music = choice.playing_music || local.as_ref().is_some_and(|s| s.status == "playing");
        // 等待期间复用候选属性，恢复或到期时完整重选一次，不能让进度通知带回缓存的旧标题。
        if music && matches!(focus, Focus::Leaving { .. }) && !reload {
            reload = true;
            continue;
        }
        let changing = !music
            && !matches!(focus, Focus::Other)
            && sessions::changing(&sessions, selected.as_ref(), &cache, &wait);
        let release = focus.update(music, changing, Instant::now());
        let switching = selected.as_ref() != active.map(|c| &c.session);
        let retry = if release.is_some() && (switching || active.is_none() && local.is_none()) {
            // 保留原会话和订阅，连短暂的空候选也不发布。原会话自己的暂停仍正常显示。
            reload = false;
            false
        } else {
            if switching {
                selected = active.map(|c| c.session.clone());
                cache.reset();
                recheck = Recheck::default();
                like_error = None;
                subscriptions.clear();
                reload = true;
                continue;
            }
            let update = active
                .filter(|_| !reload)
                .map(|c| media::sample(&c.session));
            if let Some(Ok(sample)) = &update
                && cache.adapter.possible_switch(*sample)
            {
                // 时间轴先换时合并紧随其后的标题事件。先保留旧锚点，待重读时一起切换。
                match wait_for([stop, &changed], 120) {
                    Ok(0) => return Ok(()),
                    Err(e) if e.code() != ERROR_TIMEOUT.to_hresult() => return Err(e),
                    _ => {}
                }
                reload = true;
                continue;
            }
            let mut value = match active {
                Some(active) => update.transpose().and_then(|sample| {
                    media::snapshot(&manager.source, active, &wait, &mut cache, sample)
                }),
                None => Ok(local),
            };
            if stop.signaled() {
                return Ok(());
            }
            // QQ 等会话没有曲目编号，沿用校时的切歌判定，不给新曲补读旧红心。
            if std::mem::take(&mut cache.switched) {
                recheck.like = None;
                if music {
                    focus = Focus::Music {
                        stable_at: Instant::now() + SETTLE,
                    };
                }
            }
            // 首次探测与装好钩子之间可能错过还原事件，暂停时也补读一次。
            let soda = matches!(&value, Ok(Some(s)) if crate::players::is_soda(&s.track.app_id));
            cache.recheck |= windows.bind(cache.adapter.window_pid(), soda);
            if std::mem::take(&mut cache.recheck) {
                recheck.settle = Some(Instant::now() + SETTLE);
            }
            // 订阅或属性暂时不可用时保留候选，避免与同步读取和播控选择分叉。
            if subscriptions.len() != sessions.len()
                || sessions.iter().any(sessions::Candidate::failed)
            {
                recheck.settle.get_or_insert_with(|| Instant::now() + RETRY);
            }
            // 异步读封面时又切了歌，直接重取，避免发布旧封面和新时间轴的混合快照。
            if changed.signaled() {
                reload = true;
                continue;
            }
            // 丢弃的快照不会通知 Lua，不能用它提前结束喜欢回读。
            let failure = like_error.take();
            if let Ok(Some(state)) = &mut value {
                recheck.observe(state, cache.adapter.take_receipt(), stop);
                if let Some((target, error)) = failure
                    && target.matches(&state.track)
                {
                    state.like_error = Some(error);
                }
            }
            reload = !matches!(&value, Ok(Some(state)) if !state.track.title.is_empty());
            let retry = value.is_err();
            shared.publish(value, |name| host.post(name));
            retry
        };
        handles.truncate(fixed);
        handles.extend(cache.adapter.signal());
        let mut readback = false;
        let deadline = |check: &Recheck| check.deadline().into_iter().chain(release).min();
        loop {
            // 完整补读保留原定时间，频繁的位置和目录通知不能撤销或顺延它。
            let timeout = deadline(&recheck).map_or(INFINITE, |at| {
                at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1
            });
            // 本地源决定补读间隔；没有补读需求的正常会话只等系统事件。
            let interval =
                cache
                    .adapter
                    .poll_ms(readback)
                    .unwrap_or(if retry { 3000 } else { INFINITE });
            let event = windows.wait(&handles, timeout.min(interval));
            if let Err(e) = &event
                && e.code() == ERROR_TIMEOUT.to_hresult()
            {
                break;
            }
            match event? {
                0 => return Ok(()),
                1 => {
                    reload = true;
                    break;
                }
                2 => break,
                3 => {
                    recheck.receive(shared);
                    if retry || shared.soda.lock().expect("media command lock").is_some() {
                        break;
                    }
                    shared.notify(false, |name| host.post(name));
                    readback = true;
                }
                4 => {
                    rescan = true;
                    break;
                }
                index if index == handles.len() => {
                    // 最小化通知可能早于布局变更，合并一轮后再读。暂停时也不依赖播放事件。
                    if windows.changed() {
                        recheck
                            .settle
                            .get_or_insert_with(|| Instant::now() + SETTLE);
                    }
                    if deadline(&recheck).is_some_and(|at| at <= Instant::now()) {
                        break;
                    }
                }
                _ => {
                    cache.adapter.rearm();
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    fn target(state: &crate::media::State, liked: bool) -> crate::media::Target {
        crate::media::Target {
            app_id: state.track.app_id.clone(),
            title: state.track.title.clone(),
            artist: state.track.artist.clone(),
            album: state.track.album.clone(),
            status: state.status.into(),
            liked: Some(liked),
            session_id: 1,
        }
    }

    #[test]
    fn music_handoff_waits_for_stable_loss_and_cannot_starve() {
        use super::*;
        let mut focus = Focus::default();
        let start = Instant::now();
        assert_eq!(focus.update(false, false, start), None, "首次显示无需等待");
        focus.update(true, false, start);
        // 先报暂停，随后新标题到达。原截止点不能把卡片交给视频。
        assert_eq!(focus.update(false, false, start), Some(start + SETTLE));
        assert!(focus.update(false, true, start + SETTLE / 2).is_some());
        assert!(focus.update(false, false, start + SETTLE * 2).is_some());
        let resumed = start + SETTLE * 2;
        assert_eq!(focus.update(true, false, resumed), None);
        // 真正暂停后即使不断收到进度事件，也只确认一次。
        for i in 0..10 {
            let now = resumed + SETTLE * i / 10;
            assert_eq!(focus.update(false, false, now), Some(resumed + SETTLE));
        }
        let paused = resumed + SETTLE;
        assert_eq!(focus.update(false, false, paused), None);
        assert_eq!(focus.update(false, true, paused), None);
        // 先换标题，再报进度、暂停。播放器失联也不能无限等待。
        focus = Focus::Music {
            stable_at: paused + SETTLE,
        };
        focus.update(true, false, paused);
        let lost = paused + SETTLE / 2;
        assert_eq!(focus.update(false, false, lost), Some(lost + RETRY));
        assert_eq!(focus.update(false, true, lost + RETRY), None);
    }

    #[test]
    fn like_readbacks_survive_frequent_notifications_and_stop_after_two_retries() {
        use super::*;
        let sent = Instant::now();
        let mut state = media::tests::state("playing", 0, 0);
        let mut check = Recheck {
            settle: None,
            like: Some(LikeReadback::new(
                state.source.clone(),
                target(&state, false),
                Follow::Regular,
                sent,
            )),
        };
        // 每 10 ms 都有通知，等待永不超时。首次回读仍是旧值，第二次控件暂不可读。
        let mut reads = Vec::new();
        let stop = Event::new(true).unwrap();
        for ms in (0..=2000).step_by(10) {
            let now = sent + Duration::from_millis(ms);
            if ms == 200 {
                check.settle = Some(now + SETTLE); // 同时点暂停，两个动作各按原定时间回读。
            }
            let deadline = check.deadline();
            if check.take_due(now) {
                assert_eq!(deadline, Some(now));
                reads.push(ms);
            }
            state.like = crate::Like::Toggle((ms < 700).then_some(false));
            check.observe(&mut state, None, &stop);
        }
        assert_eq!(reads, [300, 500, 700, 1400]);
        assert_eq!(check.deadline(), None);
    }

    #[test]
    fn like_confirmation_or_target_change_cancels_only_like_readbacks() {
        use super::*;
        let worker = Worker {
            shared: Arc::default(),
            stop: Event::new(true).unwrap(),
            added: Event::new(false).unwrap(),
            thread: None,
        };
        for (id, liked) in [(1, Some(false)), (2, None)] {
            let mut state = media::tests::state("paused", 0, 0);
            worker.follow_like(state.source.clone(), target(&state, true), Follow::Regular);
            worker.retry_listen();
            assert!(worker.added.signaled() && !worker.added.signaled());
            let mut check = Recheck::default();
            check.receive(&worker.shared);
            assert!(check.like.is_some());
            let settle = check.settle.unwrap();
            state.source = Source::Fixture(id);
            state.like = crate::Like::Toggle(liked);
            check.observe(&mut state, None, &worker.stop);
            assert_eq!(check.deadline(), Some(settle));
            assert!(check.take_due(settle));
            assert_eq!(check.deadline(), None);
        }
        // 持续收到进度通知，首次接收请求已错过所有截止点时仍补读一次。
        let now = Instant::now();
        worker.shared.pending.lock().unwrap().like = Some(LikeReadback::new(
            Source::Fixture(1),
            target(&media::tests::state("playing", 0, 0), true),
            Follow::Regular,
            now - Duration::from_secs(2),
        ));
        let mut delayed = Recheck::default();
        delayed.receive(&worker.shared);
        assert!(delayed.take_due(now));
        assert!(!delayed.take_due(now));
    }

    #[test]
    fn soda_queues_one_toggle_and_drops_it_if_the_track_changes() {
        use super::*;
        let worker = Worker {
            shared: Arc::default(),
            stop: Event::new(true).unwrap(),
            added: Event::new(false).unwrap(),
            thread: None,
        };
        let mut state = media::tests::state("paused", 0, 0);
        Arc::make_mut(&mut state.track).app_id = "汽水音乐".into();
        state.like = Like::Toggle(Some(true));
        let queue = || {
            worker
                .queue_soda(&state.source, target(&state, true))
                .unwrap()
        };
        worker.shared.publish(Ok(Some(state.clone())), |_| true);
        assert!(queue() && worker.added.signaled());
        assert!(!queue());
        let mut next = state.clone();
        Arc::make_mut(&mut next.track).title.push_str(" (Live)");
        worker.shared.publish(Ok(Some(next)), |_| true);
        assert!(worker.shared.take_soda().is_none());
        assert!(
            worker
                .queue_soda(&state.source, target(&state, true))
                .is_err()
        );

        worker.shared.publish(Ok(Some(state.clone())), |_| true);
        assert!(queue());
        assert!(worker.shared.take_soda().is_some());
        assert!(!queue());
        assert!(
            matches!(&*worker.cached().unwrap(), Ok(Some(s)) if s.like == Like::Pending(Some(true)))
        );
        assert!(worker.shared.take_soda().is_none());
    }

    #[test]
    fn soda_accepts_the_receipt_and_stable_icon_in_either_order() {
        use super::*;
        use crate::Like;
        let stop = Event::new(true).unwrap();
        let mut state = media::tests::state("playing", 0, 0);
        Arc::make_mut(&mut state.track).app_id = "汽水音乐".into();
        let sent = Instant::now();
        for (old, receipt_first) in [(false, true), (true, false)] {
            let mut check = Recheck {
                like: Some(LikeReadback::new(
                    state.source.clone(),
                    target(&state, old),
                    Follow::Soda(SodaReceipt::Waiting(!old)),
                    sent,
                )),
                ..Default::default()
            };
            assert!(check.take_due(sent + SODA_POLL));
            state.like = Like::Toggle(Some(!old));
            check.observe(&mut state, Some(SodaReceipt::Waiting(!old)), &stop);
            assert_eq!(state.like, Like::Pending(Some(old)));
            if receipt_first {
                state.like = Like::Unavailable;
                check.observe(&mut state, Some(SodaReceipt::Confirmed), &stop);
                assert_eq!(state.like, Like::Pending(Some(old)));
            }
            assert!(check.take_due(sent + SODA_POLL * 2));
            state.like = Like::Toggle(Some(!old));
            check.observe(
                &mut state,
                (!receipt_first).then_some(SodaReceipt::Confirmed),
                &stop,
            );
            assert_eq!(state.like, Like::Toggle(Some(!old)));
            assert!(check.like.is_none());
        }
        let mut check = Recheck {
            like: Some(LikeReadback::new(
                state.source.clone(),
                target(&state, true),
                Follow::Soda(SodaReceipt::Stale(false)),
                sent,
            )),
            ..Default::default()
        };
        for i in 1..=3 {
            assert!(check.take_due(sent + SODA_POLL * i));
            // 上首留下了“已取消喜欢”，新曲动画即使提前变白，也不能借旧提示提早解禁。
            state.like = Like::Toggle(Some(false));
            check.observe(
                &mut state,
                (i != 2).then_some(SodaReceipt::Stale(false)),
                &stop,
            );
            if i < 3 {
                assert_eq!(state.like, Like::Pending(Some(true)));
            }
        }
        assert_eq!(state.like, Like::Toggle(Some(false)));
        assert!(check.deadline().is_none());
        // 缺少提示且首次复核读到冻结帧，下一次复核才读到新值。
        check.like = Some(LikeReadback::new(
            state.source.clone(),
            target(&state, false),
            Follow::Soda(SodaReceipt::Waiting(true)),
            sent,
        ));
        let timeout = sent + SODA_TIMEOUT;
        assert!(check.take_due(timeout));
        check.observe(&mut state, None, &stop);
        assert_eq!(state.like, Like::Toggle(Some(false)));
        assert!(check.take_due(timeout + LIKE_RETRY));
        state.like = Like::Toggle(Some(true));
        check.observe(&mut state, None, &stop);
        assert!(check.deadline().is_none());

        check.like = Some(LikeReadback::new(
            state.source.clone(),
            target(&state, false),
            Follow::Soda(SodaReceipt::Waiting(true)),
            sent,
        ));
        Arc::make_mut(&mut state.track).title.push_str(" (Live)");
        state.like = Like::Toggle(Some(true));
        check.observe(&mut state, None, &stop);
        assert!(check.like.is_none());
        assert_eq!(state.like, Like::Toggle(Some(true)));
    }

    #[test]
    fn notify_on_new_subscriptions_and_retry_rejected_posts() {
        use super::*;
        use crate::media::tests::state;
        use std::cell::Cell;
        let shared = Shared::default();
        shared.add(c"media".to_owned());
        shared.publish(Ok(None), |_| false);
        let count = Cell::new(0);
        let post = |_: &CStr| {
            count.set(count.get() + 1);
            true
        };
        shared.publish(Ok(None), post);
        assert_eq!(count.get(), 1);
        assert!(matches!(&*shared.read().unwrap(), Ok(None)));
        shared.publish(Ok(None), post);
        assert_eq!(count.get(), 1, "reads must not rearm identical snapshots");
        shared.add(c"media".to_owned());
        shared.notify(false, post);
        assert_eq!(count.get(), 2);
        assert!(!shared.remove(c"media"));
        shared.publish(Ok(Some(state("paused", 0, 0))), |_| false);
        shared.notify(false, post);
        assert_eq!(count.get(), 3, "retry even if an earlier post succeeded");
        assert!(shared.remove(c"media"));
        shared.publish(Ok(None), post);
        assert_eq!(count.get(), 3);
    }

    #[test]
    fn track_controls_and_timeline_changes_notify_even_without_reads() {
        use super::*;
        use crate::media::tests::state;
        use std::cell::Cell;
        let shared = Shared::default();
        shared.add(c"media".to_owned());
        let sent = Cell::new(0);
        let publish = |state, expected| {
            shared.publish(Ok(Some(state)), |_| {
                sent.set(sent.get() + 1);
                true
            });
            assert_eq!(sent.get(), expected);
        };
        publish(state("playing", 10, 100), 1);
        publish(state("playing", 20, 110), 1); // advancing on the same timeline
        publish(state("playing", 50, 110), 2); // seek
        publish(state("paused", 50, 110), 3);
        publish(state("paused", 50, 120), 3); // a paused position ignores the timestamp
        let mut changed = state("paused", 50, 120);
        changed.can_seek = false;
        publish(changed, 4);
        let next_track = || {
            let mut s = state("paused", 50, 120);
            s.can_seek = false;
            Arc::get_mut(&mut s.track).unwrap().title = "next".into();
            s
        };
        publish(next_track(), 5);
        let mut artwork = next_track();
        Arc::get_mut(&mut artwork.track).unwrap().cover = None;
        publish(artwork, 6);
        let mut same_track = next_track();
        Arc::get_mut(&mut same_track.track).unwrap().cover = None;
        same_track.source = media::Source::Fixture(2);
        publish(same_track, 7);
        // 同一首暂停歌曲只有喜欢状态变化时也要通知，重复回读不重发。
        for (liked, expected) in [
            (Some(false), 8),
            (Some(true), 9),
            (Some(true), 9),
            (None, 10),
        ] {
            let mut s = state("paused", 50, 120);
            s.like = crate::Like::Toggle(liked);
            publish(s, expected);
        }
    }

    #[test]
    fn current_reads_live_after_activation_failure_then_resumes_cached_reads()
    -> windows::core::Result<()> {
        use super::*;
        use crate::{Module, media::tests::state};
        use std::cell::Cell;
        use windows::Win32::Foundation::E_FAIL;
        let shared = Arc::new(Shared::default());
        let added = Event::new(false)?;
        let mut module = Module {
            worker: Some(Worker {
                shared: shared.clone(),
                stop: Event::new(true)?,
                added: added.clone(),
                thread: None,
            }),
            ..Module::new(None)?
        };
        shared.add(c"media".to_owned());
        let notified = Cell::new(false);
        shared.publish(Err(E_FAIL.into()), |_| {
            notified.set(true);
            true
        });
        assert!(
            notified.get(),
            "startup failure still delivers the first notification"
        );
        assert!(shared.read().is_none());
        let recovered = module.current(|_, _| Ok(Some(state("paused", 0, 0))));
        assert!(matches!(&*recovered, Ok(Some(s)) if s.status == "paused"));
        assert_eq!(
            wait_for([&added], 0)?,
            0,
            "live query should wake the listener"
        );
        let playing = state("playing", 0, 0);
        module.bind(Some(&playing.source));
        shared.publish(Ok(Some(playing)), |_| true);
        let cached = module.current(|_, _| panic!("ready cache queried the system"));
        assert!(matches!(&*cached, Ok(Some(s)) if s.status == "playing"));
        shared.publish(Err(E_FAIL.into()), |_| true);
        let current = module.current(|_, previous| match previous {
            Some(_) => Err(E_FAIL.into()),
            None => Ok(None),
        });
        assert!(matches!(&*current, Ok(None)));
        assert_eq!(wait_for([&added], 0)?, 0, "断连后首次回读应恢复监听");
        Ok(())
    }
}
