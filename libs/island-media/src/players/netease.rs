//! 网易云 3.x 可关闭 SMTC，或只上报播控。日志事件与本地快照移植自
//! netease-cloudmusic-detector、Wisland v1.3.0 的 services/netease.py（MIT，随包附许可）。
mod cleardesk;

use super::{
    Bridge, Check, Identity, Like, LocalControl, LocalTarget, Playback, Profile, Provider,
    STANDARD, window,
};
use crate::{
    media::{Command, Manager, Source, State, Track, changed, sessions},
    timeline::{Timeline, now},
};
use serde_json::Value;
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, FILETIME, HANDLE, HWND},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
            FindFirstChangeNotificationW, FindNextChangeNotification, GetFileInformationByHandle,
        },
    },
    core::{Error, HSTRING, Result},
};

const APP: &str = "cloudmusic.exe";
pub(super) const PROFILE: Profile = Profile {
    ids: &[
        "cloudmusic",
        "netease.cloudmusic",
        "neteasecloudmusic",
        "网易云音乐",
    ],
    provider: Provider::NetEase,
    bridge: Some(Bridge {
        // InfLink-rs 将曲目编号写入流派。标记只用于匹配同曲，不授予播控权限。
        song_id: |p| {
            p.Genres()
                .ok()?
                .into_iter()
                .find_map(|g| song_id(&g.to_string_lossy()))
        },
        same_song,
    }),
    ..STANDARD
};

fn song_id(genre: &str) -> Option<u64> {
    positive(genre.strip_prefix("NCM-")?)
}

fn positive(id: &str) -> Option<u64> {
    if !id.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    id.parse().ok().filter(|&v| v > 0)
}

fn same_artist(native: &str, full: &str) -> bool {
    let native = native.trim();
    !native.is_empty()
        && (native == full
            || full.split('/').next() == Some(native)
            || native.replace(" / ", "/").replace('、', "/") == full)
}

fn same_song(native: &Track, enhanced: &Track) -> bool {
    // 客户端可能省略专辑或只写首位歌手，增强会话用「 / 」连接歌手。
    !native.title.trim().is_empty()
        && native.title.trim() == enhanced.title.trim()
        && same_artist(&native.artist, &enhanced.artist.trim().replace(" / ", "/"))
        && (native.album.is_empty() || enhanced.album.is_empty() || native.album == enhanced.album)
}

pub(super) struct Log {
    pub(super) reader: Arc<Reader>,
    image: Option<HSTRING>,
    client: Option<Arc<cleardesk::Client>>,
    change: Option<HANDLE>,
    buffering: bool,
    probe: Option<Probe>,
}

#[derive(Debug)]
pub(crate) struct Reader {
    path: PathBuf,
    events: Mutex<Events>,
}

impl PartialEq for Reader {
    fn eq(&self, other: &Self) -> bool {
        // 日志游标是复核用的缓存，追加事件不会改变系统会话身份。
        self.path == other.path
    }
}

impl Reader {
    fn read(&self, now: f64) -> io::Result<MutexGuard<'_, Events>> {
        let mut events = self.events.lock().expect("NetEase log lock");
        events.read(&File::open(&self.path)?, now)?;
        Ok(events)
    }

    fn for_control(&self) -> io::Result<Events> {
        // 长暂停后加载事件可能已滑出预读窗口。复制监听游标再补读，不能在校时与探测之间改写监听状态。
        let mut events = self.events.lock().expect("NetEase log lock").clone();
        self.refresh_control(&mut events)?;
        Ok(events)
    }

    fn refresh_control(&self, events: &mut Events) -> io::Result<()> {
        let file = File::open(&self.path)?;
        events.read(&file, now())?;
        // 末尾半行或补读期间又发生写入，可能还没读到切歌事件，不能按上一首发送命令。
        if events.offset != file.metadata()?.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

// 只缓存能力和状态，不保留跨进程控件。切歌、窗口还原或命令回读时重新探测。
struct Probe {
    target: Arc<Target>,
    host: HWND,
    layout: bool,
    at: f64,
    toggle: bool,
    previous: bool,
    next: bool,
    like: Like,
    seek: bool,
}

impl Log {
    fn watch_directory(&mut self) {
        if self.change.is_some() {
            return;
        }
        // 便携版首次启动时可能尚未创建日志目录；在下轮补读前重新尝试订阅。
        let dir = self.reader.path.parent().unwrap();
        // SAFETY: 当前监听线程独占句柄，释放时由 Drop 关闭。
        self.change = unsafe {
            FindFirstChangeNotificationW(
                &HSTRING::from(dir),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
            )
        }
        .ok();
    }

    fn client(&mut self, song: &Song) -> Option<Arc<cleardesk::Client>> {
        let pid = song.resource.pid;
        let clock = song.clock?;
        if self.image.is_some() && now() - clock.anchor > 86_400. {
            return None;
        }
        if let Some(client) = &self.client
            && client.matches(pid, clock.loaded)
        {
            return Some(client.clone());
        }
        let client = Arc::new(cleardesk::Client::open(pid, self.image.as_deref())?);
        if !client.matches(pid, clock.loaded) {
            return None;
        }
        self.client = Some(client.clone());
        Some(client)
    }

    fn probe(&mut self, song: &Song, refresh: bool) -> Option<&Probe> {
        let resource = song.resource;
        let client = self.client(song)?;
        let (host, pid) = client.host()?;
        let layout = !song.trial && window::can_locate_bar(host);
        let at = now();
        if refresh
            || self.probe.as_ref().is_none_or(|p| {
                // CEF 刚启动或换页时可能暂时不提供控件，不能永久记住一次失败。
                let incomplete = !p.toggle
                    || !p.previous
                    || !p.next
                    || p.like == Like::Unavailable
                    || layout && !p.seek;
                p.target.resource != resource
                    || !Arc::ptr_eq(&p.target.client, &client)
                    || p.host != host
                    || p.target.ui_pid != pid
                    || p.layout != layout
                    || incomplete && at - p.at >= 3.
            })
        {
            let controls = cleardesk::Controls::find(host, pid);
            let can = |command| controls.as_ref().is_some_and(|c| c.can(command));
            self.probe = Some(Probe {
                target: Arc::new(Target {
                    resource,
                    client,
                    ui_pid: pid,
                    reader: self.reader.clone(),
                }),
                host,
                layout,
                at,
                toggle: can(Command::Toggle),
                previous: can(Command::Previous),
                next: can(Command::Next),
                like: controls
                    .as_ref()
                    .map_or(Like::Unavailable, cleardesk::Controls::like_state),
                seek: layout && controls.is_some_and(|c| c.prepare_seek(pid, 0.5).is_some()),
            });
        }
        self.probe.as_ref()
    }
}

fn portable_dir(root: &str) -> Option<PathBuf> {
    // 只接受显式盘符下的目录，拒绝 UNC、设备路径、相对段及 Win32 会隐式改写的名称。
    let root = root.trim_end_matches('\\');
    if !matches!(root.as_bytes(), [drive, b':', b'\\', _, ..] if drive.is_ascii_alphabetic())
        || root.contains("..")
        || root[3..].contains(['/', ':', '*', '?', '"', '<', '>', '|'])
        || root.chars().any(char::is_control)
        || root[3..]
            .split('\\')
            .any(|s| s.is_empty() || s.ends_with([' ', '.']))
    {
        return None;
    }
    Some(PathBuf::from(root))
}

pub(super) fn open(reader: Option<&Arc<Reader>>) -> Option<Log> {
    // 显式配置无效时不回退到另一份安装的日志。
    let (root, image) = match env::var_os("ISLAND_CLOUDMUSIC_DIR") {
        Some(root) => {
            let root = portable_dir(root.to_str()?)?;
            let image = root.join(APP);
            if !image.is_file() {
                return None;
            }
            (root, Some(HSTRING::from(image.as_path())))
        }
        None => (PathBuf::from(env::var_os("LOCALAPPDATA")?), None),
    };
    let dir = root.join(r"NetEase\CloudMusic");
    if !dir.is_absolute() || image.is_none() && !dir.is_dir() {
        return None;
    }
    let mut log = listen(dir, image);
    if let Some(reader) = reader.filter(|r| r.path == log.reader.path) {
        log.reader = reader.clone();
    }
    Some(log)
}

fn listen(dir: PathBuf, image: Option<HSTRING>) -> Log {
    Log {
        reader: Arc::new(Reader {
            path: dir.join("cloudmusic.elog"),
            events: Mutex::default(),
        }),
        image,
        client: None,
        change: None,
        buffering: false,
        probe: None,
    }
}

// 发送系统命令前复用监听游标；即使加载行已滑出预读窗口也能发现恢复播放的本地歌曲。
pub(super) fn competing(reader: Option<&Arc<Reader>>) -> Option<()> {
    cleardesk::window()?;
    let mut log = open(reader)?;
    let song = log.song(now(), true)?;
    let host = log.client(&song)?.host()?.0;
    song.track(Some(host))?;
    Some(())
}

impl Drop for Log {
    fn drop(&mut self) {
        if let Some(handle) = self.change {
            // SAFETY: 每个目录通知句柄只在停止等待后释放一次。
            let _ = unsafe { FindCloseChangeNotification(handle) };
        }
    }
}

impl Log {
    pub(super) fn poll_ms(&self, readback: bool) -> u32 {
        // 常驻写入句柄会合并目录通知。SMTC 借用日志进度期间即使主窗暂时消失，缓冲也要能超时恢复。
        if self.buffering
            || self.client.as_ref().is_some_and(|c| c.running())
            || cleardesk::window().is_some()
        {
            if readback { 60 } else { 300 }
        } else {
            // 目录通知可能被常驻写入句柄合并或延迟，恢复时不能只等句柄唤醒。
            3000
        }
    }

    pub(super) fn signal(&self) -> Option<HANDLE> {
        self.change
    }

    pub(super) fn rearm(&mut self) -> bool {
        // SAFETY: 本线程独占目录通知句柄，等待完成后再重新布防。
        self.change
            .is_some_and(|handle| unsafe { FindNextChangeNotification(handle) }.is_ok())
    }

    pub(super) fn matched(
        &mut self,
        track: &Track,
        rate: f64,
        now: f64,
        need_timeline: bool,
        refresh: bool,
    ) -> Option<Playback> {
        self.watch_directory();
        self.buffering = false;
        let reader = self.reader.clone();
        let mut events = reader.read(now).ok()?;
        let song = events.song.as_mut()?;
        // 仅核对配置路径不能证明属于当前 SMTC。若系统给出完整路径，必须与日志进程相同。
        let full_path = Path::new(&track.app_id).is_absolute();
        let mut host = None;
        if full_path || self.image.is_some() || song.metadata.is_none() {
            let client = self.client(song)?;
            if full_path && !client.matches_path(&track.app_id) {
                return None;
            }
            if song.metadata.is_none() {
                host = Some(client.host()?.0);
            }
        }
        let clock = song.matched(track, host)?;
        // 缓冲只冻结显示，推算时钟仍按 SMTC 通知时刻变速，超时恢复不能计入暂停时间。
        clock.timeline.set_rate(rate, now);
        let timeline = clock.snapshot(now);
        self.buffering = need_timeline && rate > 0. && timeline.rate == 0.;
        // 不持锁查询跨进程控件；仅补图或试听时跳过探测。
        let song = song.clone();
        drop(events);
        // 只有应用名时允许同曲补充，不把系统跳转转交给无法区分的便携版。
        let seek = if (self.image.is_none() || full_path) && need_timeline && !song.trial {
            self.probe(&song, refresh)
                .filter(|p| p.seek)
                .map(|p| p.target.clone() as LocalTarget)
        } else {
            None
        };
        Some(Playback {
            timeline,
            local_seek: seek.is_some() && timeline.duration > 0.,
            local: seek,
            like: Like::Unsupported,
            cover_url: song.cover_url,
            song_id: Some(song.resource.id),
        })
    }

    fn song(&self, at: f64, competing: bool) -> Option<Song> {
        let mut events = self.reader.read(at).ok()?;
        let song = events.song.as_mut()?;
        // 独立播放后再接入 SMTC 时从此刻的日志进度校时，不能接着旧的暂停点走。
        song.smtc = None;
        song.clock?
            .eligible(at, competing, self.image.is_some())
            .then(|| song.clone())
    }

    pub(super) fn loading(&self) -> bool {
        // 只看本轮已读到的实际点播，预查下一首权限的 pending 不代表切歌。
        let events = self.reader.events.lock().expect("NetEase log lock");
        events
            .song
            .as_ref()
            .is_some_and(|song| song.clock.is_none())
    }

    pub(super) fn standalone(
        &mut self,
        manager: &Manager,
        refresh: bool,
        competing: bool,
    ) -> Option<State> {
        self.watch_directory();
        // 仅有旧日志不能激活卡片；须核实日志进程、唯一主窗和实际加载的播放资源。
        cleardesk::window()?;
        let at = now();
        let song = self.song(at, competing)?;
        let clock = song.clock?;
        let timeline = clock.snapshot(at);
        // 直接在客户端点喜欢不一定写播放日志。网易云仅本地会话需要低频刷新。
        let refresh = refresh || self.probe.as_ref().is_some_and(|p| at - p.at >= 7.);
        let probe = self.probe(&song, refresh)?;
        let track = song.track(Some(probe.host))?;
        Some(State {
            source: Source::Local(manager.clone(), probe.target.clone()),
            netease_id: track.song_id,
            track,
            is_video: false,
            status: clock.status(),
            can_play: false,
            can_pause: false,
            can_toggle: probe.toggle,
            can_previous: probe.previous,
            can_next: probe.next,
            like: match probe.like {
                Like::Toggle(value) => Like::Toggle(song.liked(probe.at, value)),
                other => other,
            },
            like_error: None,
            cover_url: song.cover_url,
            can_seek: probe.seek,
            timeline,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Resource {
    pid: u32,
    id: u64,
}

impl Resource {
    fn matches(self, native: &Track, local: &Track) -> bool {
        // 日志与 SMTC 先后顺序不固定，读进度和发送命令都要防止同名换歌。
        native.song_id.is_none_or(|id| id == self.id)
            && local.song_id == Some(self.id)
            && same_song(native, local)
    }
}

#[derive(Debug)]
struct Target {
    resource: Resource,
    client: Arc<cleardesk::Client>,
    ui_pid: u32,
    reader: Arc<Reader>,
}

impl LocalControl for Target {
    fn identity(&self) -> Identity {
        Identity::Resource {
            pid: self.resource.pid,
            ui_pid: self.ui_pid,
            id: self.resource.id,
        }
    }

    fn control(&self, command: Command, check: Check<'_>) -> Result<bool> {
        let resource = self.resource;
        let (host, pid) = self
            .client
            .host()
            .filter(|&(_, pid)| pid == self.ui_pid)
            .ok_or_else(changed)?;
        let controls = cleardesk::Controls::find(host, pid)
            .ok_or_else(|| Error::new(E_FAIL, "NetEase playback controls unavailable"))?;
        let mut events = self.reader.for_control()?;
        let (song, clock) = events.loaded(resource).ok_or_else(changed)?;
        let timeline = clock.timeline;
        let track = song.track(Some(host)).ok_or_else(changed)?;
        let expected = match &check {
            Check::Local { target, .. } => target.liked,
            Check::System(_) => None,
        };
        let validate = |events: &mut Events| {
            let competing = if let Check::Local {
                manager,
                target,
                wait,
            } = &check
            {
                let items = sessions::list(manager)?;
                let choice = sessions::for_control(manager, &items, wait)?;
                target.check(choice.allow_local, &track, clock.status())?;
                Some(choice.system.is_some())
            } else {
                None
            };
            // SMTC 校验和无障碍查询均可能跨过切歌。二者完成后再补读，核实资源和两个进程。
            self.reader.refresh_control(events)?;
            let (song, latest) = events.loaded(resource).ok_or_else(changed)?;
            if latest.loaded != clock.loaded
                || competing.is_some_and(|other| !latest.eligible(now(), other, self.client.portable()))
                || !self.client.matches(resource.pid, latest.loaded)
                || latest.timeline.duration != timeline.duration
                || latest.status() != clock.status()
                || matches!(command, Command::Seek(seconds) if !song.can_seek(seconds))
                // 托盘可能先于按钮确认用户在客户端的操作。
                || command == Command::Like && song.liked(now(), expected) != expected
                || song.track(Some(host)).as_ref() != Some(&track)
                || self.client.host() != Some((host, pid))
            {
                return Err(changed());
            }
            Ok(())
        };
        let Command::Seek(seconds) = command else {
            // 查询按钮身份与可用性排在系统校验后，防止投递给刚变成其他动作的控件。
            let Check::Local { .. } = check else {
                return Ok(false);
            };
            let Some(invoke) = controls.prepare_button(pid, command, timeline.rate > 0., expected)
            else {
                return Ok(false);
            };
            validate(&mut events)?;
            return Ok(invoke());
        };
        if !song.can_seek(seconds) {
            return Ok(false);
        }
        // ClearDesk 按进度条显示的整秒总长换算比例，日志多出的毫秒只用于时间轴和范围校验。
        let ratio = (seconds / timeline.duration.trunc().max(1.)).min(1.);
        let post = controls
            .prepare_seek(pid, ratio)
            .ok_or_else(|| Error::new(E_FAIL, "NetEase seek bar unavailable or covered"))?;
        if let Check::System(system) = &check {
            // 日志时钟仅用于补缺，原生时间轴恢复后必须重新选择跳转方式。
            let (native, sample) = system.read_local()?;
            if sample.duration > 0. || !resource.matches(&native, &track) {
                return Err(changed());
            }
        }
        validate(&mut events)?;
        Ok(post())
    }
}

#[derive(Clone, Debug, Default)]
struct Events {
    file_id: (u32, u32, u32),
    modified: FILETIME,
    offset: u64,
    tail: Vec<u8>,
    load_record: Option<(u64, Arc<str>)>,
    song: Option<Song>,
    pending: Option<Song>,
}

impl Events {
    fn loaded(&self, resource: Resource) -> Option<(&Song, Clock)> {
        let song = self.song.as_ref().filter(|s| s.resource == resource)?;
        Some((song, song.clock?))
    }

    fn read(&mut self, mut file: &File, now: f64) -> io::Result<()> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: File 在查询期间有效。NTFS 同名替换可沿用创建时间，须用卷和文件编号识别轮换。
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
        let id = (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        );
        let len = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        // 沿用 Wisland v1.3.0 的预读上限，覆盖长暂停期间积累的后台日志，后续只读追加。
        const LIMIT: u64 = 4 * 1024 * 1024;
        // 原地重写可能超过旧游标且保留相同的普通日志尾段，另核对决定播控目标的加载行。
        let mut reset = id != self.file_id
            || len < self.offset
            || len - self.offset > LIMIT
            || len == self.offset && self.modified != info.ftLastWriteTime;
        let mut bytes = Vec::new();
        let tail_start = self.offset - self.tail.len() as u64;
        if !reset
            && let Some((start, line)) = &self.load_record
            && *start < tail_start
        {
            file.seek(SeekFrom::Start(*start))?;
            bytes.resize(line.len(), 0);
            file.read_exact(&mut bytes)?;
            decode(&mut bytes);
            reset = bytes != line.as_bytes();
        }
        if !reset {
            file.seek(SeekFrom::Start(tail_start))?;
            bytes.resize(self.tail.len(), 0);
            file.read_exact(&mut bytes)?;
        }
        if reset || bytes != self.tail {
            *self = Self {
                file_id: id,
                offset: len.saturating_sub(LIMIT),
                ..Self::default()
            };
            bytes.clear();
            file.seek(SeekFrom::Start(self.offset))?;
        }
        self.modified = info.ftLastWriteTime;
        if self.offset == len {
            return Ok(());
        }
        let skip = bytes.len();
        bytes.resize(skip + (len - self.offset) as usize, 0);
        file.read_exact(&mut bytes[skip..])?;
        // 0x91 是编码后的换行。尾段和游标都停在完整行末，半行（含半个汉字）下次重读。
        let Some(last) = bytes[skip..].iter().rposition(|&b| b == 0x91) else {
            return Ok(());
        };
        let end = skip + last + 1;
        self.tail = bytes[end.saturating_sub(512)..end].to_vec();
        let bytes = &mut bytes[skip..end];
        decode(bytes);
        for line in bytes.split_inclusive(|&b| b == b'\n') {
            if line.len() <= 64 * 1024
                && let Ok(text) = str::from_utf8(line)
            {
                self.apply(text, now);
            }
            self.offset += line.len() as u64;
        }
        Ok(())
    }

    fn apply(&mut self, line: &str, now: f64) -> Option<()> {
        // 便携版日志头直接接「【playing】」，普通版还可能插入一段方括号日期。
        let (header, rest) = line.trim_end().strip_prefix('[')?.split_once(']')?;
        let rest = rest.trim_start();
        let event = if let Some(date) = rest.strip_prefix('[') {
            date.split_once(']')?.1.trim_start()
        } else {
            rest
        };
        if !event.starts_with('【') && !event.starts_with("UpdateMenu:[") {
            return None;
        }
        let mut fields = header.split(':');
        let pid = u32::try_from(positive(fields.next()?)?).ok()?;
        let tick = fields.nth(2)?.parse::<u64>().ok()?;
        // 日志用开机毫秒，部分版本仅写低 32 位。限制回溯到一天内，排除超出本次开机时长的记录。
        let ms = (now * 1000.).round() as u64;
        // 采样后、打开文件前可能刚好又追加一条事件，不能把它当成 49 天前的记录。
        let age = if let Ok(low) = u32::try_from(tick) {
            (ms as u32).wrapping_sub(low) as i32
        } else {
            i32::try_from(i128::from(ms) - i128::from(tick)).ok()?
        };
        if !(-500..=86_400_000).contains(&age) {
            return None;
        }
        let at = ms.checked_sub(age.max(0) as u64)? as f64 / 1000.;
        // 托盘菜单没有曲目编号，必须配对同进程、同次加载且明确指向当前歌曲的播放栏操作。
        // 只用首个点击来源，后面的导航历史可能含其他歌曲；冷启动不重放旧回执。
        if let Some(refer) = event.strip_prefix(r#"【getFavRqRefer】,"rqRefer",""#) {
            let song = self.song.as_mut().filter(|s| s.resource.pid == pid)?;
            let first = refer.split(',').next()?;
            let id = first
                .split_once("[btn_pc_like|page_pc_mini_bar][:::|")
                .and_then(|(_, tail)| tail.split_once(":song::]"))
                .map(|(id, _)| id)
                .and_then(positive);
            song.like_request = (id == Some(song.resource.id)
                && at >= song.clock?.loaded
                && now - at <= LIKE_SETTLE)
                .then_some(at);
            // 新操作有时只写 undefined。保留已确认的显示到首次重读，不能继续压住新按钮状态。
            if song.like_request.is_none()
                && let Some((until, _)) = &mut song.confirmed_like
            {
                *until = until.min(at);
            }
            return Some(());
        }
        if let Some(menu) = event.strip_prefix("UpdateMenu:") {
            let song = self.song.as_mut().filter(|s| s.resource.pid == pid)?;
            let request = song.like_request?;
            let until = at + LIKE_SETTLE;
            // 播放/暂停可能先写一次旧菜单。短窗口内取最新值，不让旧菜单抢先耗掉点击。
            if !header.contains(":INFO:winhelper.cpp(")
                || !(0.0..=LIKE_SETTLE).contains(&(at - request))
                || song.confirmed_like.is_some_and(|(last, _)| last > until)
            {
                return None;
            }
            song.confirmed_like = Some((until, tray_like(menu)?));
            return Some(());
        }
        let event = event.strip_prefix('【')?;
        if event.starts_with(r#"app】,{"actionId":"exitApp""#) {
            self.song.take_if(|s| s.resource.pid == pid);
            self.pending.take_if(|s| s.resource.pid == pid);
            return Some(());
        }
        let (name, data) = event.strip_prefix("playing】,\"")?.split_once("\",")?;
        // 列表切歌、直接点播和重启续播分别写入不同事件，后两者不一定再写列表事件。
        if matches!(
            name,
            "setPlaying" | "playOneTrackInPlayingList" | "nativePlay" | "checkPlayPrivilege"
        ) {
            let song = Song::parse(data, pid)?;
            let tentative = matches!(name, "checkPlayPrivilege" | "setPlaying");
            if tentative
                && let Some(current) = self
                    .song
                    .iter_mut()
                    .chain(&mut self.pending)
                    .find(|s| s.resource == song.resource)
            {
                // 权限事件可能只有编号；补齐同曲信息，保留已有元数据和时钟。
                if song.metadata.is_some() {
                    current.metadata = song.metadata;
                }
                if song.cover_url.is_some() {
                    current.cover_url = song.cover_url;
                }
            } else if tentative {
                // setPlaying 也可能早于权限结果，等实际加载后再接管。
                self.pending = Some(song);
            } else {
                self.pending = None;
                self.song = Some(song);
            }
            return Some(());
        }
        if name == "native播放资源load完成，开始播放" {
            let details: Value = serde_json::from_str(data).ok()?;
            let resource = Resource {
                pid,
                id: number(&details["songId"])?,
            };
            let duration = u32::try_from(number(&details["songDuration"])?).ok()?;
            self.load_record = Some((self.offset, Arc::from(line)));
            // Wisland：资源编号变化但缺少曲目事件时，先丢弃上一首的标题和锚点。
            let (metadata, cover_url) = self
                .pending
                .take()
                .filter(|s| s.resource == resource)
                .or_else(|| self.song.take().filter(|s| s.resource == resource))
                .map(|s| (s.metadata, s.cover_url))
                .unwrap_or_default();
            // 试听时客户端仍提供进度条，但不接受整曲跳转。仅显示实际加载的片段。
            self.song = Some(Song {
                resource,
                instance: None,
                like_request: None,
                confirmed_like: None,
                metadata,
                cover_url,
                trial: details["freeTrialInfo"].is_object(),
                smtc: None,
                clock: Some(Clock {
                    timeline: Timeline::new(0., f64::from(duration) / 1000., 1., at),
                    loaded: at,
                    anchor: at,
                    buffering: None,
                    startup: Startup::Loaded,
                }),
            });
            return Some(());
        }
        let song = self.song.as_mut().filter(|s| s.resource.pid == pid)?;
        // 日志时钟只跟随客户端事件。系统校时使用副本，SMTC 消失后不能把 changing 当成本地暂停。
        for clock in std::iter::once(song.clock.as_mut()?).chain(&mut song.smtc) {
            if at < clock.anchor {
                return None;
            }
            let mut position = clock.snapshot(at).position_at(at);
            let mut rate = clock.timeline.rate;
            let mut startup = Startup::Done;
            // 首秒内的首次播放确认或启动缓冲都从零对齐，不能把加载时间算成已播放时间。
            let fresh = at - clock.loaded <= 1. && clock.startup != Startup::Done;
            match name {
                "PlayerBuffering" | "PlayerBufferingEnd" => {
                    let start = name == "PlayerBuffering";
                    let play_id = |id: &str| positive(id.split_once('_')?.0);
                    if data.split('"').skip(1).step_by(2).find_map(play_id)
                        != Some(song.resource.id)
                        || start == clock.frozen(at).is_some()
                    {
                        return None;
                    }
                    if fresh && start {
                        position = 0.;
                    }
                    clock.buffering = start.then_some((at, position));
                }
                "native播放state" => {
                    let (state, id) = data.split_once(",\"")?;
                    let (id, instance) = id.split_once('"')?.0.split_once('_')?;
                    if positive(id)? != song.resource.id {
                        return None;
                    }
                    let instance = (!instance.is_empty()).then_some(instance);
                    rate = match state {
                        "1" => {
                            song.instance = instance.map(Arc::from);
                            1.
                        }
                        "2" => 0.,
                        "4" => {
                            // 同曲重开可能迟到旧实例的停止通知。只比较本次开播确认过的完整标记。
                            if let (Some(active), Some(stopped)) =
                                (song.instance.as_deref(), instance)
                                && active != stopped
                            {
                                return None;
                            }
                            self.song = None;
                            return Some(());
                        }
                        _ => return None,
                    };
                    if fresh && clock.startup == Startup::Loaded {
                        position = 0.;
                    }
                    if fresh && state == "1" {
                        startup = Startup::Playing;
                    }
                }
                "setPlayingPosition" => {
                    position = data.split(',').next()?.parse::<f64>().ok()?;
                    if !(0.0..=clock.timeline.duration).contains(&position) {
                        return None;
                    }
                    if let Some((_, frozen)) = &mut clock.buffering {
                        *frozen = position;
                    }
                }
                _ => return None,
            }
            clock.startup = startup;
            clock.anchor = at;
            clock.timeline = Timeline::new(position, clock.timeline.duration, rate, at);
        }
        Some(())
    }
}

fn decode(bytes: &mut [u8]) {
    // elog 高低半字节异或编码。
    for byte in bytes {
        let high = *byte >> 4;
        *byte = ((*byte ^ high ^ 8) << 4) | (high ^ 3);
    }
}

fn number(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|&v| v > 0)
        .or_else(|| positive(value.as_str()?))
}

// 与插件等待喜欢状态的上限一致，单位为秒。
const LIKE_SETTLE: f64 = 2.;

fn tray_like(data: &str) -> Option<bool> {
    let menu: Value = serde_json::from_str(data).ok()?;
    let [play] = menu.as_array()?.as_slice() else {
        return None;
    };
    if play["menu_id"] != "play" || play["enable"] != true {
        return None;
    }
    let mut buttons = play["btns"]
        .as_array()?
        .iter()
        .filter(|b| b["id"] == "trayLike");
    let heart = buttons.next()?;
    if buttons.next().is_some() || heart["enable"] != true {
        return None;
    }
    // 只认客户端普通态的内置图标，不读悬停图、计数或请求成功码。
    let icon = heart["url"]
        .as_str()?
        .strip_prefix("normalimage=\"file='orpheus://orpheus/pub/public/assets/svg/menu/")?;
    match icon.split_once('\'')?.0 {
        "liked.svg" => Some(true),
        "like.svg" => Some(false),
        _ => None,
    }
}

fn thumbnail(url: &str) -> Option<Arc<str>> {
    // 日志不是可信地址源。只接受网易云图片节点和普通图片路径，丢弃原参数，固定走 HTTPS 缩略图。
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (node, path) = rest.strip_prefix('p')?.split_once(".music.126.net/")?;
    let path = path.split(['?', '#']).next()?;
    if !(1..=2).contains(&node.len())
        || !node.bytes().all(|b| b.is_ascii_digit())
        || path.len() > 512
        || !matches!(path.rsplit_once('.')?.1, "jpg" | "jpeg" | "png" | "webp")
        || path
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-=/.".contains(&b))
    {
        return None;
    }
    Some(format!("https://p{node}.music.126.net/{path}?param=192y192").into())
}

#[derive(Clone, Debug)]
struct Song {
    resource: Resource,
    instance: Option<Arc<str>>,
    like_request: Option<f64>,
    confirmed_like: Option<(f64, bool)>,
    metadata: Option<Arc<Track>>,
    cover_url: Option<Arc<str>>,
    trial: bool,
    clock: Option<Clock>,
    smtc: Option<Clock>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Startup {
    Loaded,
    Playing,
    Done,
}

#[derive(Clone, Copy, Debug)]
struct Clock {
    timeline: Timeline,
    loaded: f64,
    anchor: f64,
    buffering: Option<(f64, f64)>,
    startup: Startup,
}

impl Clock {
    fn eligible(self, at: f64, competing: bool, portable: bool) -> bool {
        // 系统会话存在时，仅在播且未到曲尾的本地歌曲可以接管，旧按钮也按此复核。
        let t = self.snapshot(at);
        (!competing || self.timeline.rate > 0.)
            && (!(competing || portable)
                || self.timeline.rate == 0.
                || t.position_at(at) < t.duration)
    }

    fn status(self) -> &'static str {
        if self.timeline.rate == 0. {
            "paused"
        } else {
            "playing"
        }
    }

    fn frozen(self, at: f64) -> Option<f64> {
        let (start, position) = self.buffering?;
        (at - start < 12.).then_some(position)
    }

    fn snapshot(self, at: f64) -> Timeline {
        if let Some(position) = self.frozen(at) {
            Timeline::new(position, self.timeline.duration, 0., at)
        } else {
            self.timeline
        }
    }
}

impl Song {
    fn liked(&self, sampled: f64, button: Option<bool>) -> Option<bool> {
        // 只修正已验证计数按钮的过渡态；窗口过后以首次新探测为准，不能回退到旧缓存。
        let button = button?;
        match self.confirmed_like {
            Some((until, liked)) if sampled <= until => Some(liked),
            _ => Some(button),
        }
    }

    fn can_seek(&self, seconds: f64) -> bool {
        !self.trial
            && self
                .clock
                .is_some_and(|c| (0.0..=c.timeline.duration).contains(&seconds))
    }

    fn track(&self, host: Option<HWND>) -> Option<Arc<Track>> {
        if let Some(track) = &self.metadata {
            return Some(track.clone());
        }
        // 有些点播只有加载事件。按 ClearDesk 读已核实的主窗标题，不缓存可能尚未切换的旧标题。
        let (title, artist) = cleardesk::caption(host?)?;
        Some(Arc::new(Track {
            app_id: APP.into(),
            song_id: Some(self.resource.id),
            title,
            artist,
            ..Track::default()
        }))
    }

    fn parse(data: &str, pid: u32) -> Option<Self> {
        // checkPlayPrivilege 的首个 JSON 后还可能带参数；便携版 setPlaying 另嵌一层 trackIn。
        let value = serde_json::Deserializer::from_str(data)
            .into_iter::<Value>()
            .next()?
            .ok()?;
        let track = value["trackIn"]
            .get("track")
            .filter(|t| t.is_object())
            .or_else(|| value.get("track"))
            .filter(|t| t.is_object())
            .unwrap_or(&value);
        let artist = track["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["name"].as_str())
            .collect::<Vec<_>>()
            .join("/");
        let title = track["name"].as_str().unwrap_or_default().trim();
        let id = number(&track["id"])?;
        let album = &track["album"];
        Some(Self {
            resource: Resource { pid, id },
            instance: None,
            like_request: None,
            confirmed_like: None,
            cover_url: ["picUrl", "cover"]
                .into_iter()
                .find_map(|key| thumbnail(album[key].as_str()?)),
            metadata: (!title.is_empty() && !artist.is_empty()).then(|| {
                Arc::new(Track {
                    app_id: APP.into(),
                    song_id: Some(id),
                    title: title.into(),
                    artist,
                    album: album["name"].as_str().unwrap_or_default().into(),
                    ..Track::default()
                })
            }),
            trial: false,
            clock: None,
            smtc: None,
        })
    }

    fn matched(&mut self, track: &Track, host: Option<HWND>) -> Option<&mut Clock> {
        if !self.resource.matches(track, self.track(host)?.as_ref()) {
            return None;
        }
        Some(self.smtc.get_or_insert(self.clock?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::players::LocalAccess;
    use std::{fs, io::Write};

    fn event(at: u32, message: &str) -> String {
        format!(
            "[123:4:1216/123456:{at}:INFO:app.cpp(1)] [2026-12-16 12:34:56] 【playing】,{message}"
        )
    }

    const TRACK: &str = r#""playOneTrackInPlayingList",{"track":{"id":"75","name":"海岸线","artists":[{"name":"甲"},{"name":"乙"}],"album":{"name":"沿途","cover":"https://p3.music.126.net/test/1.jpg"},"duration":243000}}"#;
    const LOAD: &str =
        r#""native播放资源load完成，开始播放",{"songId":"75","songDuration":"30040"}"#;

    #[test]
    fn tray_like_requires_a_recent_click_on_the_loaded_song() {
        let mut events = Events::default();
        let request = r#"[123:0:0:1200:INFO:app.cpp(1)] [date] 【getFavRqRefer】,"rqRefer","[F:63][e][btn_pc_like|page_pc_mini_bar][:::|75:song::],[F:63][s]""#;
        let button = r#"{"id":"trayLike","enable":true,"url":"normalimage=\"file='orpheus://orpheus/pub/public/assets/svg/menu/liked.svg'\""}"#;
        let reply = format!(
            r#"[123:0:0:1716:INFO:winhelper.cpp(267)] UpdateMenu:[{{"enable":true,"btns":[{button}],"menu_id":"play"}}]"#
        );
        let liked = |e: &Events| e.song.as_ref().unwrap().confirmed_like.map(|(_, v)| v);
        events.apply(&event(1000, LOAD), 1.).unwrap();
        // 无点击、其他歌曲、导航历史、其他进程、过期和禁用菜单均不能点亮。
        for other in [
            request.replace("75:song", "76:song"),
            request.replace("[F:63][e]", "[F:63][s],[F:63][e]"),
        ] {
            events.apply(&other, 1.2);
            events.apply(&reply, 1.8);
            assert_eq!(liked(&events), None);
        }
        events.apply(request, 1.2).unwrap();
        for invalid in [
            reply.replace("[123:", "[321:"),
            reply.replace("1716:", "4500:"),
            reply.replace("true", "false"),
            reply.replace(button, &format!("{button},{button}")),
            reply.replace("liked.svg", "disliked.svg"),
        ] {
            events.apply(&invalid, 4.5);
            assert_eq!(liked(&events), None);
        }
        let clear = reply.replace("liked.svg", "like.svg");
        let early = clear.replace("1716:", "1300:");
        events.apply(&early, 1.3).unwrap();
        assert_eq!(liked(&events), Some(false));
        events.apply(&reply, 1.8).unwrap();
        events.apply(&early, 1.8);
        assert_eq!(liked(&events), Some(true), "旧菜单不能覆盖更新的确认");
        let unknown = request
            .replace("1200:", "1900:")
            .replace("btn_pc_like", "undefined");
        events.apply(&unknown, 1.9).unwrap();
        events.apply(&clear.replace("1716:", "2100:"), 2.1);
        let song = events.song.as_ref().unwrap();
        assert_eq!(song.liked(1.8, None), None);
        assert_eq!(
            song.liked(1.8, Some(false)),
            Some(true),
            "保留之前已确认的显示"
        );
        assert_eq!(
            song.liked(2.1, Some(false)),
            Some(false),
            "新探测不受上次确认影响"
        );
        events
            .apply(&request.replace("1200:", "2200:"), 2.2)
            .unwrap();
        events.apply(&clear.replace("1716:", "2400:"), 2.4).unwrap();
        assert_eq!(liked(&events), Some(false));
        events.apply(&event(2500, LOAD), 2.5).unwrap();
        events.apply(&reply.replace("1716:", "2600:"), 2.6);
        assert_eq!(liked(&events), None, "同曲重新加载也要丢弃旧回执");
    }

    #[test]
    fn portable_root_requires_an_explicit_local_drive_directory() {
        assert_eq!(
            portable_dir(r"D:\音乐 软件\网易云\"),
            Some(PathBuf::from(r"D:\音乐 软件\网易云"))
        );
        for bad in [
            "",
            r"C:\",
            r"C:relative",
            r"\relative",
            r"..\music",
            r"\\host\music",
            r"\\?\C:\music",
            r"C:\a\..\music",
            r"C:\a\.\music",
            r"C:\music:stream",
            r#"C:\music""#,
            "D:\\music\n",
            r"C:\music. ",
        ] {
            assert!(portable_dir(bad).is_none(), "{bad:?}");
        }
    }

    const START: &str = r#""PlayerBuffering","75_0""#;
    const END: &str = r#""PlayerBufferingEnd","75_0""#;
    const PLAY: &str = r#""native播放state",1,"75_0""#;
    const PAUSE: &str = r#""native播放state",2,"75_0""#;
    const STOP: &str = r#""native播放state",4,"75_0""#;

    fn portable(events: &mut Events, ms: u32, data: &str) {
        events.apply(
            &format!("[77:0:0:{ms}]【playing】,{data}"),
            f64::from(ms) / 1000.,
        );
    }

    fn check_clock(events: &Events, ms: u32, pos: f64, rate: f64, expected: &str) {
        let at = f64::from(ms) / 1000.;
        let clock = events.song.as_ref().unwrap().clock.unwrap();
        let snapshot = clock.snapshot(at);
        assert_eq!((clock.status(), snapshot.rate), (expected, rate), "{ms}");
        assert!(
            (snapshot.position_at(at) - pos).abs() < 0.002,
            "{ms}: {snapshot:?}"
        );
    }

    #[test]
    fn portable_startup_rebuffer_pause_seek_and_switch_follow_the_loaded_resource() {
        let mut events = Events::default();
        let set = r#""setPlaying",{"trackIn":{"track":{"id":75,"name":"海岸线","artists":[{"name":"甲"}],"album":{"picUrl":"http://p3.music.126.net/a.jpg?other=1"}}}}"#;
        portable(&mut events, 900, set);
        let current = Resource { pid: 77, id: 75 };
        assert!(events.loaded(current).is_none());
        portable(&mut events, 1000, LOAD);
        let song = events.loaded(current).unwrap().0;
        assert_eq!(song.track(None).unwrap().song_id, Some(75));
        assert_eq!(
            song.cover_url.as_deref(),
            Some("https://p3.music.126.net/a.jpg?param=192y192")
        );
        portable(&mut events, 1031, START);
        portable(&mut events, 1031, PLAY);
        check_clock(&events, 1600, 0., 0., "playing");
        portable(&mut events, 1734, END);
        check_clock(&events, 2734, 1., 1., "playing");
        portable(&mut events, 2800, END);
        portable(&mut events, 3734, PAUSE);
        check_clock(&events, 4734, 2., 0., "paused");
        let paused = events.loaded(current).unwrap().1;
        assert!(!paused.eligible(4.734, true, false) && paused.eligible(4.734, false, false));
        portable(&mut events, 4734, PLAY);
        portable(&mut events, 5734, START);
        portable(&mut events, 5800, START);
        check_clock(&events, 6100, 3., 0., "playing");
        portable(&mut events, 6234, END);
        check_clock(&events, 7234, 4., 1., "playing");
        portable(&mut events, 7234, r#""setPlayingPosition",17.5"#);
        portable(&mut events, 8234, START);
        check_clock(&events, 8250, 18.5, 0., "playing");
        portable(&mut events, 8300, &LOAD.replace("\"75\"", "\"76\""));
        for msg in [END, PAUSE, STOP] {
            portable(&mut events, 8500, msg);
        }
        assert!(events.loaded(current).is_none());
        check_clock(&events, 9300, 1., 1., "playing");
    }

    #[test]
    fn buffering_never_changes_pause_state_and_missing_end_expires() {
        let mut events = Events::default();
        portable(&mut events, 9500, LOAD);
        portable(&mut events, 9510, START);
        portable(&mut events, 9520, PAUSE);
        portable(&mut events, 9690, END);
        check_clock(&events, 9990, 0., 0., "paused");
        portable(&mut events, 10000, LOAD);
        portable(&mut events, 10010, START);
        portable(&mut events, 10001, END);
        events.apply(&event(10200, PAUSE), 11.);
        check_clock(&events, 22009, 0., 0., "playing");
        check_clock(&events, 22010, 12., 1., "playing");
        portable(&mut events, 30000, END);
        for bad in ["nan", "1e309", "-1", "0", "4294967296"] {
            portable(
                &mut events,
                31000,
                &LOAD.replace("30040", bad).replace("\"75\"", "\"76\""),
            );
        }
        check_clock(&events, 31000, 20.99, 1., "playing");
        portable(&mut events, 32000, PAUSE);
        portable(&mut events, 31000, PLAY);
        portable(&mut events, 32100, START);
        portable(&mut events, 32200, END);
        check_clock(&events, 33000, 21.99, 0., "paused");
        portable(&mut events, 33000, STOP);
        assert!(events.song.is_none());
    }

    #[test]
    fn buffer_timeout_counts_playing_time_but_not_smtc_pause() {
        let mut events = Events::default();
        portable(&mut events, 1100, LOAD);
        portable(&mut events, 3100, START);
        let set_rate = |events: &mut Events, rate, at| {
            let song = events.song.as_mut().unwrap();
            song.clock.as_mut().unwrap().timeline.set_rate(rate, at);
        };
        set_rate(&mut events, 0., 5.);
        check_clock(&events, 13000, 2., 0., "paused");
        set_rate(&mut events, 1., 14.);
        check_clock(&events, 15000, 2., 0., "playing");
        let mut completed = events.clone();
        portable(&mut completed, 15000, END);
        check_clock(&completed, 15200, 2.2, 1., "playing");
        check_clock(&events, 15200, 5.1, 1., "playing");
    }

    #[test]
    fn set_playing_waits_for_load_and_the_current_song_can_resume() {
        let mut events = Events::default();
        let next = r#""setPlaying",{"trackIn":{"track":{"id":76,"name":"新歌","artists":[{"name":"乙"}]}}}"#;
        for (at, msg) in [
            (900, TRACK),
            (1000, LOAD),
            (3000, PAUSE),
            (3500, next),
            (4000, PLAY),
        ] {
            portable(&mut events, at, msg);
        }
        let old = Resource { pid: 77, id: 75 };
        assert!(events.loaded(old).is_some());
        check_clock(&events, 4500, 2.5, 1., "playing");
        portable(&mut events, 4900, r#""checkPlayPrivilege",{"id":76}"#);
        portable(&mut events, 5000, &LOAD.replace("\"75\"", "\"76\""));
        assert!(events.loaded(old).is_none());
        assert_eq!(events.song.unwrap().track(None).unwrap().title, "新歌");
    }

    #[test]
    fn late_stop_does_not_clear_a_reopened_instance_of_the_same_song() {
        let mut events = Events::default();
        for (at, msg) in [
            (1000, LOAD),
            (1100, r#""native播放state",1,"75_old""#),
            (2000, LOAD),
            (2100, PLAY),
            (2200, r#""native播放state",4,"75_old""#),
        ] {
            portable(&mut events, at, msg);
        }
        check_clock(&events, 3100, 1., 1., "playing");
        portable(&mut events, 3200, r#""native播放state",2,"75_other""#);
        check_clock(&events, 3400, 1.1, 0., "paused");
        portable(&mut events, 3500, r#""native播放state",1,"75_a_b""#);
        portable(&mut events, 3600, r#""native播放state",4,"75_a_c""#);
        check_clock(&events, 3700, 1.3, 1., "playing");
        portable(&mut events, 3800, r#""native播放state",4,"75_a_b""#);
        assert!(events.song.is_none());
        portable(&mut events, 4000, LOAD);
        portable(&mut events, 4100, STOP);
        assert!(events.song.is_none(), "未确认实例时仍接受同曲停止");
    }

    #[test]
    fn startup_confirmation_resets_once_and_never_undoes_seek() {
        let mut events = Events::default();
        for (ms, msg) in [(1000, LOAD), (1100, PLAY), (1200, PLAY)] {
            portable(&mut events, ms, msg);
        }
        check_clock(&events, 1300, 0.2, 1., "playing");
        portable(&mut events, 1300, START);
        check_clock(&events, 1350, 0., 0., "playing");
        portable(&mut events, 1400, r#""setPlayingPosition",12.5"#);
        portable(&mut events, 1500, PLAY);
        check_clock(&events, 1550, 12.5, 0., "playing");
        portable(&mut events, 1600, END);
        check_clock(&events, 2600, 13.5, 1., "playing");
    }

    #[test]
    fn low_tick_wrap_is_valid_but_full_timestamps_must_be_recent() {
        let mut events = Events::default();
        let wrap = 1_u64 << 32;
        let at = (wrap + 1000) as f64 / 1000.;
        events.apply(&event(u32::MAX - 999, LOAD), at).unwrap();
        for tick in [wrap * 2 + 1000, u64::MAX] {
            let line = format!("[123:0:0:{tick}]【playing】,{STOP}");
            assert!(events.apply(&line, at).is_none());
        }
        let clock = events.song.unwrap().clock.unwrap();
        assert!((clock.snapshot(at).position_at(at) - 2.).abs() < 0.002);
    }

    #[test]
    fn only_album_images_on_netease_nodes_are_requested() {
        for url in [
            "https://p3.music.126.net.evil.invalid/art.jpg",
            "https://p3.music.126.net@evil.invalid/art.jpg",
            "https://p3.music.126.net:8080/art.png",
            "https://p3.music.126.net/../art.jpg",
            "https://p3.music.126.net/a%2fb.jpg",
            "https://p3.music.126.net/track.mp3",
            "file:///art.jpg",
        ] {
            assert!(thumbnail(url).is_none(), "{url}");
        }
        let mut events = Events::default();
        let direct = r#""checkPlayPrivilege",{"id":75,"name":"海岸线","artists":[{"name":"甲"}],"album":{"picUrl":"http://p4.music.126.net/a_b-c==/123.jpg?old=1"}}"#;
        for line in [
            direct,
            LOAD,
            r#""checkPlayPrivilege",{"id":75,"name":"海岸线","artists":[{"name":"甲"}]}"#,
        ] {
            events.apply(&event(1000, line), 4.).unwrap();
        }
        assert_eq!(
            events.song.as_ref().unwrap().cover_url.as_deref(),
            Some("https://p4.music.126.net/a_b-c==/123.jpg?param=192y192")
        );
        events
            .apply(&event(2000, &LOAD.replace("\"75\"", "\"76\"")), 4.)
            .unwrap();
        assert!(
            events.song.unwrap().cover_url.is_none(),
            "新资源不能继承旧图"
        );
    }

    #[test]
    fn enhanced_session_marker_requires_a_positive_decimal_id() {
        assert_eq!(song_id("NCM-75"), Some(75));
        for genre in [
            "Pop",
            "NCM-",
            "NCM-0",
            "NCM-+75",
            "NCM-75x",
            "NCM-18446744073709551616",
        ] {
            assert_eq!(song_id(genre), None);
        }
    }

    #[test]
    fn direct_play_trial_and_restart_without_playlist_event() {
        let mut events = Events::default();
        let current = Resource { pid: 123, id: 75 };
        let direct =
            r#""checkPlayPrivilege",{"id":75,"name":"海岸线","artists":[{"name":"甲"}]},"extra""#;
        let trial = r#""native播放资源load完成，开始播放",{"songId":75,"songDuration":30024,"freeTrialInfo":{"start":0,"end":30}}"#;
        for line in [direct, trial, direct] {
            events.apply(&event(1000, line), 10.).unwrap();
        }
        let (song, t) = events.loaded(current).unwrap();
        assert_eq!(song.track(None).unwrap().artist, "甲");
        assert_eq!(t.timeline.duration, 30.024);
        assert!(!song.can_seek(12.), "试听条可显示进度，但不能投递跳转");
        let resumed = TRACK.replace("playOneTrackInPlayingList", "nativePlay");
        for (at, line) in [
            (2000, resumed.as_str()),
            (2500, LOAD),
            (3000, r#""setPlayingPosition",12"#),
            (4000, r#""native播放state",2,"75_abc""#),
        ] {
            events
                .apply(&event(at, line).replace("[123:", "[124:"), 10.)
                .unwrap();
        }
        assert!(events.loaded(current).is_none());
        let (song, t) = events
            .loaded(Resource {
                pid: 124,
                ..current
            })
            .unwrap();
        assert!(
            song.can_seek(12.) && !song.can_seek(31.),
            "短曲不能仅按时长视作试听"
        );
        assert_eq!(song.track(None).unwrap().artist, "甲/乙");
        assert_eq!(
            (t.status(), t.snapshot(10.).position_at(10.)),
            ("paused", 13.)
        );
        events
            .apply(&event(5500, LOAD).replace("\"75\"", "\"76\""), 10.)
            .unwrap();
        assert!(
            events.song.as_ref().unwrap().metadata.is_none(),
            "仅有新资源编号时不能继承旧歌名"
        );
        let exit = event(6000, r#"{"actionId":"exitApp"}"#).replace("【playing】", "【app】");
        events.apply(&exit, 10.).unwrap();
        assert!(events.song.is_none());
    }

    #[test]
    fn checking_another_song_does_not_interrupt_the_loaded_one() {
        let mut events = Events::default();
        let current = Resource { pid: 123, id: 75 };
        events.apply(&event(1000, TRACK), 4.).unwrap();
        assert!(events.loaded(current).is_none(), "未加载前不能跳转");
        for line in [
            LOAD,
            r#""checkPlayPrivilege",{"id":76,"name":"新歌","artists":[{"name":"乙"}]}"#,
            r#""native播放state",2,"75_test""#,
            r#""setPlayingPosition",12"#,
        ] {
            events.apply(&event(1000, line), 4.).unwrap();
        }
        let (_, t) = events.loaded(current).unwrap();
        assert_eq!(
            (t.status(), t.snapshot(4.).position_at(4.)),
            ("paused", 12.)
        );
        events
            .apply(&event(3000, &LOAD.replace("\"75\"", "\"76\"")), 4.)
            .unwrap();
        assert!(events.loaded(current).is_none());
        assert_eq!(events.song.unwrap().track(None).unwrap().title, "新歌");
    }

    #[test]
    fn preview_duration_seek_pause_resume_and_metadata_match() {
        let mut events = Events::default();
        let mut track = Track {
            title: "海岸线".into(),
            artist: "甲 / 乙".into(),
            ..Track::default()
        };
        for (ms, message) in [
            (1000, TRACK),
            (2000, LOAD),
            (3000, r#""native播放state",2,"75_test""#),
            (5000, r#""setPlayingPosition",12.75"#),
            (6000, r#""native播放state",1,"75_test""#),
        ] {
            events.apply(&event(ms, message), 10.).unwrap();
        }
        for bad in [
            r#""native播放state",2,"74_old""#,
            r#""setPlayingPosition",NaN"#,
            r#""setPlayingPosition",31"#,
            r#""native播放资源load完成，开始播放",{}"#,
        ] {
            events.apply(&event(8000, bad), 10.);
        }
        let song = events.song.as_mut().unwrap();
        let t = song.matched(&track, None).unwrap().snapshot(10.);
        assert_eq!(t.position_at(10.), 16.75);
        assert_eq!(t.position_at(100.), 30.04);
        track.song_id = Some(74);
        assert!(
            song.matched(&track, None).is_none(),
            "同名的另一版本不能沿用进度"
        );
        track.song_id = Some(75);
        assert!(song.matched(&track, None).is_some());
        track.artist = "翻唱".into();
        assert!(song.matched(&track, None).is_none());
        track.artist = "甲".into();
        track.title = "下一首".into();
        assert!(song.matched(&track, None).is_none());
        events.apply(&event(9000, TRACK), 10.);
        assert!(events.song.as_ref().unwrap().clock.is_none());
    }

    fn encode(text: &str) -> Vec<u8> {
        text.bytes()
            .map(|v| {
                let high = (v & 15) ^ 3;
                (high << 4) | (high ^ (v >> 4) ^ 8)
            })
            .collect()
    }

    #[test]
    fn smtc_rejects_a_different_installation_or_window_owner() -> io::Result<()> {
        // 以测试进程代替便携版；只用试听资源，避免探测本机播放器控件。
        let pid = std::process::id();
        let dir = env::temp_dir().join(format!("island-media-pid-{pid}"));
        fs::create_dir(&dir)?;
        let exe = env::current_exe()?;
        let mut log = listen(dir.clone(), Some(HSTRING::from(exe.as_path())));
        let at = now();
        let tick = (at * 1000.).round() as u64 as u32;
        let records = format!("{}\n{}\n", event(tick, TRACK), event(tick, LOAD))
            .replace("[123:", &format!("[{pid}:"));
        fs::write(&log.reader.path, encode(&records))?;
        let mut track = Track {
            app_id: r"D:\Other\cloudmusic.exe".into(),
            title: "海岸线".into(),
            artist: "甲".into(),
            ..Track::default()
        };
        assert!(log.matched(&track, 1., at, true, false).is_none());
        track.app_id = exe.to_string_lossy().into_owned();
        let matched = log.matched(&track, 1., at, true, false).unwrap();
        assert_eq!(matched.song_id, Some(75));
        let target = |ui_pid| {
            Arc::new(Target {
                resource: Resource { pid, id: 75 },
                client: log.client.clone().unwrap(),
                reader: log.reader.clone(),
                ui_pid,
            }) as LocalTarget
        };
        assert_ne!(&target(pid), &target(pid + 1));
        drop(log);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn a_longer_in_place_rewrite_invalidates_both_log_cursors() -> io::Result<()> {
        let path =
            env::temp_dir().join(format!("island-media-rewrite-{}.elog", std::process::id()));
        let mut file = File::create_new(&path)?;
        let mut events = Events::default();
        let initial = event(1100, LOAD);
        file.write_all(&encode(&format!("{}\n{initial}\n", "x".repeat(600))))?;
        events.read(&file, 2.1)?;
        let id = events.file_id;
        // 只有内存中有这次暂停，半行和正常追加若误触发重读就会丢失它。
        let song = events.song.as_mut().unwrap();
        song.clock.as_mut().unwrap().timeline.set_rate(0., 2.1);
        let append = encode(&format!("{}\n", event(4000, PLAY)));
        let split = append.len() / 2;
        file.write_all(&append[..split])?;
        events.read(&file, 4.)?;
        check_clock(&events, 4000, 1., 0., "paused");
        let mut command = events.clone();
        file.write_all(&append[split..])?;
        events.read(&file, 4.5)?;
        check_clock(&events, 4500, 1.5, 1., "playing");

        // 新曲加载在两个旧游标之前；只按长度追读会跳过它，继续把操作发给 75。
        file.set_len(0)?;
        file.rewind()?;
        let next = event(5000, &LOAD.replace("\"75\"", "\"76\""));
        file.write_all(&encode(&format!("{next}\n{}\n", "x".repeat(1200))))?;
        assert!(file.metadata()?.len() > events.offset);
        for cursor in [&mut command, &mut events] {
            cursor.read(&file, 6.)?;
            assert_eq!(cursor.file_id, id);
            assert!(cursor.loaded(Resource { pid: 123, id: 75 }).is_none());
            assert!(cursor.loaded(Resource { pid: 123, id: 76 }).is_some());
        }
        // 加载行等长替换，旧游标处的 1200 个字节保持一致；不能将它误判为普通追加。
        file.set_len(0)?;
        file.rewind()?;
        let next = next.replace("\"76\"", "\"77\"");
        file.write_all(&encode(&format!("{next}\n{}\nmore\n", "x".repeat(1200))))?;
        for cursor in [&mut command, &mut events] {
            cursor.read(&file, 6.)?;
            assert!(cursor.loaded(Resource { pid: 123, id: 76 }).is_none());
            assert!(cursor.loaded(Resource { pid: 123, id: 77 }).is_some());
        }
        drop(file);
        fs::remove_file(path)
    }

    #[test]
    fn reads_complete_encoded_records_only_and_forgets_truncated_files() -> io::Result<()> {
        let dir = env::temp_dir().join(format!("island-media-{}", std::process::id()));
        // 宿主可能先于便携版首次启动；没有日志目录也必须保留后续订阅机会。
        let mut log = listen(dir.clone(), None);
        assert!(log.signal().is_none() && log.poll_ms(false) > 0);
        fs::create_dir(&dir)?;
        let path = dir.join("cloudmusic.elog");
        let mut file = File::create_new(&path)?;
        let track = Track {
            app_id: APP.into(),
            title: "海岸线".into(),
            artist: "甲".into(),
            ..Track::default()
        };
        // 编码样本在中文字符中间拆开，下一次追加才形成完整事件。
        let text = format!("{}\r\n{}\r\n", event(1000, TRACK), event(2000, LOAD));
        let bytes = encode(&text);
        let split = text.find("完成").unwrap() + 1;
        assert!(log.matched(&track, 1., 4., true, false).is_none());
        file.write_all(&bytes[..split])?;
        // Windows 可以将写入通知延迟到缓存刷盘；用写入端触发真实通知。
        file.sync_all()?;
        let handle = log.signal().unwrap();
        assert_eq!(crate::runtime::wait_handles(&[handle], 1000).unwrap(), 0);
        assert!(log.rearm());
        let read = |log: &mut Log, rate, at| {
            log.matched(&track, rate, at, false, false)
                .map(|s| s.timeline)
        };
        assert!(read(&mut log, 1., 4.).is_none());
        assert!(log.loading());
        file.write_all(&bytes[split..])?;
        file.sync_all()?;
        assert_eq!(crate::runtime::wait_handles(&[handle], 1000).unwrap(), 0);
        assert!(log.rearm());
        assert_eq!(read(&mut log, 1., 4.).unwrap().position_at(4.), 2.);
        assert!(!log.loading());
        assert_eq!(read(&mut log, 0., 5.).unwrap().position_at(6.), 3.);
        assert_eq!(read(&mut log, 0., 9.).unwrap().position_at(9.), 3.);
        file.write_all(&encode(&format!("{}\n", event(9000, START))))?;
        let frozen = read(&mut log, 2., 10.).unwrap();
        assert_eq!((frozen.rate, frozen.position_at(11.)), (0., 3.));
        let snapshot = log.matched(&track, 2., 10., true, false).unwrap();
        assert_eq!(snapshot.song_id, Some(75));
        assert!(snapshot.local.is_none() && log.poll_ms(false) > 0);
        file.write_all(&encode(&format!("{}\n", event(11000, END))))?;
        let resumed = read(&mut log, 2., 12.).unwrap();
        assert_eq!((resumed.rate, resumed.position_at(12.)), (2., 5.));
        // SMTC 暂停的只是补充进度。断开后本地接管，重连不能回退，曲尾交还给浏览器。
        let local = log.song(13., true).unwrap().clock.unwrap();
        assert_eq!(local.timeline.position_at(13.), 9.);
        assert!(local.eligible(34., true, false) && !local.eligible(34.1, true, false));
        assert_eq!(read(&mut log, 1., 14.).unwrap().position_at(14.), 10.);
        // 挂在托盘暂停数小时后，冷启动仍需找到最初的加载事件。
        file.write_all(&vec![0; 2 * 1024 * 1024])?;
        let mut cold = listen(dir.clone(), None);
        assert_eq!(read(&mut cold, 0., 12.).unwrap().duration, 30.04);
        // 有原生时间轴、没有系统封面时只借用已加载曲目的专辑图和歌词编号。
        let mut adapter = crate::players::Adapter {
            log: Some(cold),
            ..Default::default()
        };
        let native = crate::timeline::Sample {
            position: 12.,
            duration: 243.,
            updated: 0,
        };
        let Playback {
            timeline: t,
            local,
            local_seek,
            like,
            cover_url: image,
            song_id,
        } = adapter.resolve(&track, LocalAccess::Seek, native, 0., false, false);
        assert!(!local_seek);
        assert_eq!(song_id, Some(75));
        assert_eq!(like, Like::Unsupported);
        assert_eq!(
            image.as_deref(),
            Some("https://p3.music.126.net/test/1.jpg?param=192y192")
        );
        assert!(local.is_none() && t.duration == 243. && t.position_at(now()) == 12.);
        let mut other = Track {
            album: "现场版".into(),
            app_id: APP.into(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            ..Track::default()
        };
        let mismatch = adapter.resolve(
            &other,
            LocalAccess::Seek,
            Default::default(),
            0.,
            true,
            false,
        );
        assert!(mismatch.cover_url.is_none() && mismatch.song_id.is_none());
        assert!(mismatch.local.is_none() && mismatch.timeline.duration == 0.);
        other.cover = Some(vec![1]);
        adapter.resolve(&other, LocalAccess::Seek, native, 0., false, false);
        assert!(adapter.signal().is_none(), "系统信息完整后释放补充源");
        assert!(
            adapter
                .reader()
                .unwrap()
                .events
                .lock()
                .unwrap()
                .song
                .is_some()
        );
        drop(adapter);
        // 加载事件已滑出冷启动范围，但长驻监听与播控须继续使用同一个锚点。
        file.write_all(&[0x91])?; // 编码后的换行
        assert!(read(&mut log, 0., 12.).is_some());
        file.write_all(&vec![0x91; 2 * 1024 * 1024])?;
        let current = Resource { pid: 123, id: 75 };
        let mut command = log.reader.for_control()?;
        assert!(command.loaded(current).is_some());
        // 旧按钮查找期间日志切歌：半行不能发送，完整行不能再命中旧编号。
        let tick = (now() * 1000.).round() as u64;
        let switch = event(tick as u32, &LOAD.replace("\"75\"", "\"76\""));
        file.write_all(&encode(&switch))?;
        assert!(log.reader.refresh_control(&mut command).is_err());
        file.write_all(&[0x91])?;
        log.reader.refresh_control(&mut command)?;
        assert!(command.loaded(current).is_none());
        drop(file);
        fs::rename(&path, dir.join("previous.elog"))?;
        assert!(log.reader.for_control().is_err());
        fs::write(&path, vec![0x91; bytes.len()])?;
        // 不依赖文件系统时间戳精度，确保接下来的等长重写跨过一次修改时间。
        File::options()
            .write(true)
            .open(&path)?
            .set_modified(std::time::UNIX_EPOCH)?;
        assert!(log.reader.for_control()?.loaded(current).is_none());
        assert!(read(&mut log, 1., 10.).is_none());
        fs::write(&path, &bytes)?;
        assert!(read(&mut log, 1., 10.).is_some());
        fs::write(&path, [])?;
        assert!(read(&mut log, 1., 10.).is_none());
        drop(log);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
