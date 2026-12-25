pub(crate) mod sessions;

use std::{ffi::c_void, ptr, sync::Arc, time::Instant};

use windows::{
    Foundation::IReference,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession,
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionMediaProperties,
        GlobalSystemMediaTransportControlsSessionPlaybackInfo as PlaybackInfo,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
        GlobalSystemMediaTransportControlsSessionTimelineProperties as TimelineProperties,
        IGlobalSystemMediaTransportControlsSessionManagerStatics as ManagerStatics,
    },
    Media::MediaPlaybackType,
    Storage::Streams::{
        DataReader, IDataReaderFactory, IInputStream, IRandomAccessStreamReference,
        InputStreamOptions,
    },
    Win32::Foundation::{
        E_ABORT, E_CHANGED_STATE, E_OUTOFMEMORY, E_UNEXPECTED, ERROR_CANCELLED, ERROR_TIMEOUT,
    },
    core::{Error, HRESULT, Interface, Result, Type, factory},
};

use crate::{
    players::{self, Adapter, Check, Like, LocalAccess, LocalTarget},
    runtime::{Wait, nullable, required, wait_op},
    timeline::{Sample, TICKS_PER_SECOND, Timeline, now},
};

pub(crate) type Manager = GlobalSystemMediaTransportControlsSessionManager;
pub(crate) type Session = GlobalSystemMediaTransportControlsSession;
pub(crate) type MediaProperties = GlobalSystemMediaTransportControlsSessionMediaProperties;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Command {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Like,
    Seek(f64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Track {
    pub app_id: String,
    pub song_id: Option<u64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    // 逐句变化只触发快照通知，不属于切歌判定或播控凭据。
    pub lyric_line: Option<String>,
    pub kind: Option<MediaPlaybackType>,
    pub cover: Option<Vec<u8>>,
}

impl Track {
    fn video(&self, info: &PlaybackInfo) -> bool {
        // 同一会话切换 MV 和歌曲时，旧管理器的 PlaybackInfo 可能仍是上一次的类型。
        self.kind.or_else(|| playback_type(info.PlaybackType())) == Some(MediaPlaybackType::Video)
    }
}

pub(crate) struct Target {
    pub session_id: u64,
    pub app_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub status: String,
    pub liked: Option<bool>,
}

impl Target {
    pub fn check(&self, same_session: bool, track: &Track, status: &str) -> Result<()> {
        // 进度和封面异步更新，不改变播控对象；播放状态变化会改变切换命令的含义。
        if !same_session || !self.matches(track) || self.status != status || status == "closed" {
            return Err(changed());
        }
        Ok(())
    }

    pub(crate) fn matches(&self, track: &Track) -> bool {
        self.app_id == track.app_id
            && self.title == track.title
            && self.artist == track.artist
            && self.album == track.album
    }
}

pub(crate) fn changed() -> Error {
    Error::new(E_CHANGED_STATE, "media target changed")
}

// 同一应用可同时播放多份相同曲目。用原管理器和会话的 COM 身份区分，不向 Lua 暴露指针。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    System {
        manager: Manager,
        session: Session,
        song_id: Option<u64>,
        local: Option<LocalTarget>,
        local_seek: bool,
        reader: Option<Arc<players::Reader>>,
    },
    Local(Manager, LocalTarget),
    #[cfg(test)]
    Fixture(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct State {
    pub source: Source,
    pub track: Arc<Track>,
    pub netease_id: Option<u64>,
    pub cover_url: Option<Arc<str>>,
    pub is_video: bool,
    pub status: &'static str,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_toggle: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub like: Like,
    pub like_error: Option<String>,
    pub can_seek: bool,
    pub timeline: Timeline,
}

impl State {
    pub fn position(&self) -> f64 {
        self.timeline.position_at(now())
    }

    pub fn duration(&self) -> f64 {
        self.timeline.duration
    }
}

pub(crate) fn manager(wait: &Wait) -> Result<Manager> {
    wait.check()?;
    let factory = required(factory::<Manager, ManagerStatics>())?;
    // SAFETY: RequestAsync returns the owned operation of precisely this projected method.
    let operation = unsafe {
        factory_call(Manager::RequestAsync, |out| {
            (factory.vtable().RequestAsync)(factory.as_raw(), out)
        })
    };
    required(wait_op!(wait, operation))
}

// The generated static methods retain an agile factory for the lifetime of the process.
// Call the same ABI on a scoped factory so a DLL reload releases that reference too.
pub(crate) unsafe fn factory_call<T: Interface>(
    _projected_method: impl FnOnce() -> Result<T>,
    invoke: impl FnOnce(*mut *mut c_void) -> HRESULT,
) -> Result<T> {
    let mut out = ptr::null_mut();
    invoke(&mut out).ok()?;
    // SAFETY: The caller matched the vtable slot's owned result to its projection.
    required(unsafe { T::from_abi(out) })
}

pub(crate) fn current(wait: &Wait, previous: Option<&Source>) -> Result<Option<State>> {
    // 未订阅时也复用管理器；每次都从它获取当前会话，不能把上次会话当作当前值。
    let manager = match previous {
        Some(Source::System { manager, .. } | Source::Local(manager, _)) => manager,
        _ => &manager(wait)?,
    };
    let candidates = sessions::list(manager)?;
    let selected = sessions::select(&candidates, wait)?;
    let mut cache = Cache::default();
    if let Some(local) = selected.local(manager, &mut cache.adapter, true) {
        return Ok(Some(local));
    }
    match selected.system {
        Some(current) => snapshot(manager, current, wait, &mut cache, None),
        None => Ok(None),
    }
}

fn playback_type(kind: Result<IReference<MediaPlaybackType>>) -> Option<MediaPlaybackType> {
    kind.and_then(|v| v.Value())
        .ok()
        .filter(|v| *v != MediaPlaybackType::Unknown)
}

fn metadata(session: &Session, wait: &Wait) -> Result<(Track, Option<MediaProperties>)> {
    let properties = nullable(wait_op!(wait, session.TryGetMediaPropertiesAsync()))?;
    let mut track = Track {
        app_id: session.SourceAppUserModelId()?.to_string_lossy(),
        ..Track::default()
    };
    if let Some(p) = &properties {
        track.title = p.Title()?.to_string_lossy();
        track.artist = p.Artist()?.to_string_lossy();
        track.album = p.AlbumTitle()?.to_string_lossy();
        track.kind = playback_type(p.PlaybackType());
        // 快照和命令校验共用同一份归一化规则，避免歌词等动态字段误撤销播控。
        players::normalize(&mut track, p);
    }
    Ok((track, properties))
}

#[derive(Default)]
pub(crate) struct Cache<'a> {
    track: Option<Arc<Track>>,
    has_timeline: bool,
    pub adapter: Adapter<'a>,
    pub recheck: bool,
    pub switched: bool,
}

impl Cache<'_> {
    fn same_soda_track(&self, track: &Track) -> bool {
        // 汽水系统歌词逐句触发属性通知。会话由监听器切换时清空，时长由适配器单独核对。
        players::is_soda(&track.app_id)
            && self.track.as_ref().is_some_and(|old| {
                old.app_id == track.app_id
                    && old.title == track.title
                    && old.artist == track.artist
                    && old.album == track.album
            })
    }

    pub fn reset(&mut self) {
        self.track = None;
        self.has_timeline = false;
        self.adapter.reset();
    }

    fn switched_to(&self, track: &Track) -> bool {
        self.track.as_ref().is_some_and(|old| {
            // 编号可能在标题之后才到，补齐编号不应丢掉已经收到的暂停位置。
            let new_id = old.song_id.zip(track.song_id).is_some_and(|(a, b)| a != b);
            !track.title.is_empty()
                && !old.title.is_empty()
                && (new_id
                    || old.title != track.title
                    || !old.artist.is_empty()
                        && !track.artist.is_empty()
                        && old.artist != track.artist)
        })
    }
}

pub(crate) fn sample(session: &Session) -> Result<Sample> {
    let Some(t) = nullable(session.GetTimelineProperties())? else {
        // 没有时间轴仍可暂停、切歌和显示封面。
        return Ok(Sample::default());
    };
    timeline_sample(&t)
}

fn timeline_sample(t: &TimelineProperties) -> Result<Sample> {
    let start = t.StartTime()?.Duration;
    let mut end = t.EndTime()?.Duration;
    if end <= start {
        end = t.MaxSeekTime().map_or(end, |v| v.Duration);
    }
    Ok(Sample::from_ticks(
        start,
        end,
        t.Position()?.Duration,
        t.LastUpdatedTime()?.UniversalTime,
    ))
}

pub(crate) fn snapshot(
    manager: &Manager,
    candidate: &sessions::Candidate,
    wait: &Wait,
    cache: &mut Cache,
    playback_update: Option<Sample>,
) -> Result<Option<State>> {
    let session = &candidate.session;
    // 纯播放事件复用封面。完整刷新时在异步读取之后取时间轴，减少跨曲目采样。
    let (track, sample) = match (&cache.track, playback_update) {
        (Some(track), Some(update)) if !track.title.is_empty() => (track.clone(), update),
        _ => {
            let (track, properties) = candidate.data(wait)?;
            let mut track = track.clone();
            if let Some(properties) = properties {
                track.cover = optional_cover(properties.Thumbnail(), wait)?;
            }
            (Arc::new(track), sample(session)?)
        }
    };
    let Some(playback) = nullable(session.GetPlaybackInfo())? else {
        return Ok(None);
    };
    let status = status_name(playback.PlaybackStatus()?)?;
    let Some(controls) = nullable(playback.Controls())? else {
        return Ok(None);
    };
    let is_video = track.video(&playback);
    cache.switched = cache.switched_to(&track);
    let rate = if status == "playing" {
        playback_rate(&playback)
    } else {
        0.
    };
    let native_seek = sample.duration > 0. && controls.IsPlaybackPositionEnabled()?;
    let players::Playback {
        timeline,
        local,
        local_seek,
        like,
        cover_url,
        song_id,
    } = cache.adapter.resolve(
        &track,
        LocalAccess::for_session(is_video, status, native_seek),
        sample,
        rate,
        cache.switched,
        playback_update.is_none() && !cache.same_soda_track(&track),
    );
    // 补充源先切歌会暂时匹配不上旧标题；即使缺少下一次属性通知也再读一次。
    cache.recheck = cache.switched
        || cache.track.is_none() && track.title.is_empty()
        || timeline.duration == 0. && (cache.track.is_none() || cache.has_timeline);
    cache.has_timeline = timeline.duration > 0.;
    // 切歌途中可能有一条空标题，保留上次有效曲目供新标题到达时识别切换。
    if cache.track.is_none() || !track.title.is_empty() {
        cache.track = Some(track.clone());
    }

    // 红心和跳转分别授权，存在本地控制对象不代表有可操作的进度条。
    let can_seek = native_seek && timeline.duration > 0. || local_seek;
    Ok(Some(State {
        // 同名歌曲也可能是不同版本。编号变化时同时更新 Lua 的动作身份。
        source: Source::System {
            manager: manager.clone(),
            session: session.clone(),
            song_id: track.song_id,
            local,
            local_seek,
            reader: cache.adapter.reader(),
        },
        // 日志补齐的歌曲编号只供查词，不能写回系统曲目缓存或代替 SMTC 的播控凭据。
        netease_id: song_id,
        // 有些播放器只在播放状态里标记视频；它独立变化，不能写回曲目缓存。
        is_video,
        track,
        cover_url,
        status,
        can_play: controls.IsPlayEnabled()?,
        can_pause: controls.IsPauseEnabled()?,
        can_toggle: controls.IsPlayPauseToggleEnabled()?,
        can_next: controls.IsNextEnabled()?,
        can_previous: controls.IsPreviousEnabled()?,
        like,
        like_error: None,
        can_seek,
        timeline,
    }))
}

pub(crate) fn playback_rate(playback: &PlaybackInfo) -> f64 {
    playback
        .PlaybackRate()
        .and_then(|r| r.Value())
        .ok()
        .filter(|&v| v.is_finite() && v > 0. && v <= 16.)
        .unwrap_or(1.)
}

fn status_name(status: PlaybackStatus) -> Result<&'static str> {
    match status {
        PlaybackStatus::Closed => Ok("closed"),
        PlaybackStatus::Opened => Ok("opened"),
        PlaybackStatus::Changing => Ok("changing"),
        PlaybackStatus::Stopped => Ok("stopped"),
        PlaybackStatus::Playing => Ok("playing"),
        PlaybackStatus::Paused => Ok("paused"),
        _ => Err(Error::new(
            E_UNEXPECTED,
            "Unrecognized GSMTC playback status",
        )),
    }
}

fn optional_cover(
    reference: Result<IRandomAccessStreamReference>,
    wait: &Wait,
) -> Result<Option<Vec<u8>>> {
    let result = reference.and_then(|r| read_cover(&r, wait));
    wait.check()?;
    match result {
        // A player may remove its thumbnail file before we open or finish reading it.
        Err(e)
            if ![
                E_ABORT,
                E_OUTOFMEMORY,
                ERROR_TIMEOUT.to_hresult(),
                ERROR_CANCELLED.to_hresult(),
            ]
            .contains(&e.code()) =>
        {
            Ok(None)
        }
        other => other,
    }
}

const MAX_COVER_BYTES: usize = 16 * 1024 * 1024;

fn read_cover(reference: &IRandomAccessStreamReference, wait: &Wait) -> Result<Option<Vec<u8>>> {
    let stream = required(wait_op!(wait, reference.OpenReadAsync()))?;
    if stream.Size()? > MAX_COVER_BYTES as u64 {
        return Ok(None);
    }
    let input = required(stream.GetInputStreamAt(0))?;
    read_stream(&input, MAX_COVER_BYTES, wait)
}

// 封面和歌词响应都可能没有可信的长度，读取时按实际字节数限流。
pub(crate) fn read_stream(
    input: &IInputStream,
    limit: usize,
    wait: &Wait,
) -> Result<Option<Vec<u8>>> {
    let factory = required(factory::<DataReader, IDataReaderFactory>())?;
    // SAFETY: input is a live IInputStream. The successful factory call returns an owned DataReader.
    let reader = unsafe {
        factory_call(
            || DataReader::CreateDataReader(input),
            |out| (factory.vtable().CreateDataReader)(factory.as_raw(), input.as_raw(), out),
        )
    }?;
    reader.SetInputStreamOptions(InputStreamOptions::Partial)?;
    let mut bytes = Vec::new();
    loop {
        // Size can change after opening. At the limit read one byte to distinguish EOF.
        let remaining = limit - bytes.len();
        let request = remaining.saturating_add(1).min(64 * 1024) as u32;
        let loaded = wait_op!(wait, reader.LoadAsync(request))? as usize;
        if loaded > remaining {
            return Ok(None);
        }
        if loaded == 0 {
            break;
        }
        let start = bytes.len();
        bytes.try_reserve(loaded).map_err(|_| E_OUTOFMEMORY)?;
        bytes.resize(start + loaded, 0);
        reader.ReadBytes(&mut bytes[start..])?;
    }
    Ok((!bytes.is_empty()).then_some(bytes))
}

pub(crate) struct SystemControl<'a> {
    manager: &'a Manager,
    reader: Option<&'a Arc<players::Reader>>,
    pub session: &'a Session,
    song_id: Option<u64>,
    command: Command,
    pub target: &'a Target,
    pub wait: &'a Wait<'a>,
    pub follow: &'a mut crate::watch::Follow,
}

impl SystemControl<'_> {
    fn playback(&self, expected: &str) -> Result<(Track, PlaybackInfo)> {
        let candidates = sessions::list(self.manager)?;
        let selected = sessions::for_control(self.manager, &candidates, self.wait)?;
        let current = selected
            .system
            .filter(|c| &c.session == self.session)
            .ok_or_else(changed)?;
        let (track, _) = current.data(self.wait)?;
        let playback = required(self.session.GetPlaybackInfo())?;
        if expected == "closed"
            || status_name(playback.PlaybackStatus()?)? != expected
            || track.song_id != self.song_id
            || !self.target.matches(track)
            || selected.allow_local && players::competing(self.reader)
        {
            return Err(changed());
        }
        Ok((track.clone(), playback))
    }

    pub fn read_local(&self) -> Result<(Track, Sample)> {
        let (track, info) = self.playback(&self.target.status)?;
        let sample = sample(self.session)?;
        let access = LocalAccess::for_session(
            track.video(&info),
            &self.target.status,
            sample.duration > 0. && info.Controls()?.IsPlaybackPositionEnabled()?,
        );
        if !access.allows(self.command) {
            return Err(changed());
        }
        Ok((track, sample))
    }

    pub fn restore_pause(&self, confirmed: Sample, deadline: Instant) -> Result<bool> {
        let (track, info) = self.playback("playing")?;
        // 只允许纠正刚刚确认的自动续播，二次拖动或新曲目的采样不再属于本次操作。
        if self.target.status != "paused"
            || track.video(&info)
            || !info.Controls()?.IsPauseEnabled()?
            || sample(self.session)? != confirmed
            || Instant::now() >= deadline
        {
            return Ok(false);
        }
        wait_op!(self.wait, self.session.TryPauseAsync())
    }
}

pub(crate) fn control(
    source: &Source,
    command: Command,
    target: &Target,
    wait: &Wait,
    follow: &mut crate::watch::Follow,
) -> Result<Option<bool>> {
    let (system, local) = match source {
        Source::System {
            manager,
            session,
            song_id,
            local,
            local_seek,
            reader,
        } => {
            let borrow =
                command == Command::Like || *local_seek && matches!(command, Command::Seek(_));
            (
                SystemControl {
                    manager,
                    session,
                    song_id: *song_id,
                    reader: reader.as_ref(),
                    command,
                    target,
                    wait,
                    follow,
                },
                local.as_ref().filter(|_| borrow),
            )
        }
        Source::Local(manager, local) => {
            return local
                .control(
                    command,
                    Check::Local {
                        manager,
                        target,
                        wait,
                    },
                )
                .map(Some);
        }
        #[cfg(test)]
        Source::Fixture(_) => return crate::lua::fixture::send(source, command, target),
    };
    if let Some(local) = local {
        return local.control(command, Check::System(system)).map(Some);
    }
    let (_, playback) = system.playback(&target.status)?;
    let bound = system.session;
    wait_op!(
        wait,
        match command {
            Command::Play => bound.TryPlayAsync(),
            Command::Pause => bound.TryPauseAsync(),
            Command::Toggle => bound.TryTogglePlayPauseAsync(),
            Command::Next => bound.TrySkipNextAsync(),
            Command::Previous => bound.TrySkipPreviousAsync(),
            // SMTC 没有喜欢命令，不能把手势转交给后台的本地播放器。
            Command::Like => return Ok(Some(false)),
            Command::Seek(seconds) => {
                // 拖动期间增强能力可能消失。日志时长不能代替播放器当前授权的时间轴。
                if !playback.Controls()?.IsPlaybackPositionEnabled()? {
                    return Ok(Some(false));
                }
                let timeline = required(bound.GetTimelineProperties())?;
                let duration = timeline_sample(&timeline)?.duration;
                if duration == 0. || seconds > duration {
                    return Ok(Some(false));
                }
                let start = timeline.StartTime()?.Duration;
                bound.TryChangePlaybackPositionAsync(seek_ticks(start, seconds))
            }
        }
    )
    .map(Some)
}

fn seek_ticks(start: i64, seconds: f64) -> i64 {
    // The positive offset may span the full unsigned range when StartTime is negative.
    start.saturating_add_unsigned((seconds * TICKS_PER_SECOND).round() as u64)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn state(status: &'static str, position: i64, updated: i64) -> State {
        State {
            source: Source::Fixture(1),
            netease_id: None,
            cover_url: None,
            is_video: false,
            track: Arc::new(Track {
                app_id: "test.player".into(),
                song_id: None,
                title: "曲名".into(),
                artist: "artist".into(),
                album: "album".into(),
                lyric_line: None,
                kind: None,
                cover: Some(vec![0xff, 0, 0x81]),
            }),
            status,
            can_play: true,
            can_pause: false,
            can_toggle: true,
            can_next: false,
            can_previous: false,
            like: Like::Unsupported,
            like_error: None,
            can_seek: true,
            timeline: Timeline::new(
                position as f64 / TICKS_PER_SECOND,
                90.,
                if status == "playing" { 1. } else { 0. },
                if updated > 0 {
                    updated as f64 / TICKS_PER_SECOND
                } else {
                    now()
                },
            ),
        }
    }

    #[test]
    fn soda_lyric_updates_do_not_rescan_the_player_or_reuse_a_different_song() {
        let mut track = Track {
            app_id: "汽水音乐".into(),
            title: "夜航".into(),
            artist: "林声".into(),
            ..Default::default()
        };
        let mut cache = Cache {
            track: Some(Arc::new(track.clone())),
            ..Default::default()
        };
        track.lyric_line = Some("下一句".into());
        assert!(cache.same_soda_track(&track));
        track.artist.push('乙');
        assert!(!cache.same_soda_track(&track));
        track.artist.pop();
        cache.reset();
        assert!(!cache.same_soda_track(&track));
    }

    #[test]
    fn cover_stream_preserves_binary_bytes_across_reads_and_empty_is_absent() -> Result<()> {
        use crate::{callbacks::Callbacks, runtime::Apartment};
        use windows::{
            Storage::Streams::{
                DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
            },
            Win32::System::Com::COINIT_MULTITHREADED,
            core::Interface,
        };

        let _apartment = Apartment::init(COINIT_MULTITHREADED)?;
        let callbacks = Callbacks::new()?;
        let wait = Wait::new(&callbacks, None);
        for len in [0, 3, 2 * 64 * 1024 + 17] {
            let data: Vec<u8> = (0..len).map(|i| (i * 127) as u8).collect();
            let stream = InMemoryRandomAccessStream::new()?;
            if !data.is_empty() {
                let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
                writer.WriteBytes(&data)?;
                assert_eq!(wait_op!(&wait, writer.StoreAsync())? as usize, data.len());
                writer.DetachStream()?;
            }
            let reference = RandomAccessStreamReference::CreateFromStream(&stream)?.cast()?;
            assert_eq!(
                optional_cover(Ok(reference), &wait)?,
                (!data.is_empty()).then_some(data)
            );
        }
        let stream = InMemoryRandomAccessStream::new()?;
        stream.SetSize(MAX_COVER_BYTES as u64 + 1)?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream)?.cast()?;
        assert_eq!(optional_cover(Ok(reference), &wait)?, None);
        Ok(())
    }

    #[test]
    fn streamed_cover_accepts_exact_eof_and_rejects_one_extra_byte() -> Result<()> {
        use crate::{callbacks::Callbacks, runtime::Apartment};
        use windows::{
            Storage::Streams::InMemoryRandomAccessStream, Win32::System::Com::COINIT_MULTITHREADED,
        };

        let _apartment = Apartment::init(COINIT_MULTITHREADED)?;
        let callbacks = Callbacks::new()?;
        let stream = InMemoryRandomAccessStream::new()?;
        for size in [4, 5] {
            stream.SetSize(size)?;
            let bytes = read_stream(
                &stream.GetInputStreamAt(0)?,
                4,
                &Wait::new(&callbacks, None),
            )?;
            assert_eq!(bytes, (size == 4).then(|| vec![0; 4]));
        }
        Ok(())
    }

    #[test]
    fn lost_artwork_is_optional_but_cancellation_and_timeout_interrupt_the_snapshot() -> Result<()>
    {
        use crate::{
            callbacks::Callbacks,
            runtime::{Apartment, Event},
        };
        use windows::Win32::{
            Foundation::{E_FAIL, ERROR_FILE_NOT_FOUND},
            System::Com::COINIT_MULTITHREADED,
        };
        let _apartment = Apartment::init(COINIT_MULTITHREADED)?;
        let callbacks = Callbacks::new()?;
        let stop = Event::new(true)?;
        let wait = Wait::new(&callbacks, Some(&stop));
        for hr in [E_FAIL, ERROR_FILE_NOT_FOUND.to_hresult()] {
            assert_eq!(optional_cover(Err(hr.into()), &wait)?, None);
        }
        for hr in [E_ABORT, E_OUTOFMEMORY, ERROR_TIMEOUT.to_hresult()] {
            assert_eq!(
                optional_cover(Err(hr.into()), &wait).unwrap_err().code(),
                hr
            );
        }
        stop.signal();
        assert_eq!(
            optional_cover(Err(E_FAIL.into()), &wait)
                .unwrap_err()
                .code(),
            E_ABORT
        );
        Ok(())
    }

    #[test]
    fn only_a_successful_null_interface_is_absent() {
        use windows::Win32::Foundation::{E_POINTER, S_OK};
        assert_eq!(nullable(Ok(7)).unwrap(), Some(7));
        assert_eq!(nullable::<u8>(Err(Error::empty())).unwrap(), None);
        assert_eq!(
            nullable::<u8>(Err(E_POINTER.into())).unwrap_err().code(),
            E_POINTER
        );
        // SAFETY: The stub emulates a successful RequestAsync with its output still null.
        let result = unsafe { factory_call(Manager::RequestAsync, |_| S_OK) };
        assert_eq!(result.unwrap_err().code(), E_POINTER);
    }

    #[test]
    fn maps_all_six_playback_states() {
        for (status, name) in [
            (PlaybackStatus::Closed, "closed"),
            (PlaybackStatus::Opened, "opened"),
            (PlaybackStatus::Changing, "changing"),
            (PlaybackStatus::Stopped, "stopped"),
            (PlaybackStatus::Playing, "playing"),
            (PlaybackStatus::Paused, "paused"),
        ] {
            assert_eq!(status_name(status).unwrap(), name);
        }
        assert_eq!(
            status_name(PlaybackStatus(99)).unwrap_err().code(),
            E_UNEXPECTED
        );
    }

    #[test]
    fn seek_adds_the_offset_before_saturating() {
        assert_eq!(seek_ticks(-10_000_000, 1.25), 2_500_000);
        assert_eq!(seek_ticks(10, 0.000_000_06), 11);
        assert_eq!(seek_ticks(i64::MAX - 2, 0.0), i64::MAX - 2);
        assert_eq!(
            seek_ticks(i64::MIN, (1_u64 << 63) as f64 / TICKS_PER_SECOND),
            0
        );
        assert_eq!(seek_ticks(i64::MAX - 1, 1.0), i64::MAX);
        assert_eq!(seek_ticks(i64::MIN, f64::MAX), i64::MAX);
    }
}
