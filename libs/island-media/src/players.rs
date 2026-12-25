//! 适配入口：普通播放器只登记 SMTC 标识和校时参数；独有数据源放到同名子模块。
mod accessible;
mod netease;
mod qqmusic;
mod soda;
mod window;

pub(crate) use netease::Reader;
pub(crate) use qqmusic::Removal;
pub(crate) use soda::SodaReceipt;
use std::{fmt::Debug, sync::Arc};
use windows::{Media::MediaPlaybackType, Win32::Foundation::HANDLE, core::Result};

use crate::{
    lyrics,
    media::{Command, Manager, MediaProperties, State, SystemControl, Target, Track},
    runtime::{Event, Wait},
    timeline::{Calibration, Clock, Sample, Timeline, now, utc_ticks},
};

pub(crate) type CachedLyrics = fn(&Target, f64, &Wait) -> Option<String>;

// 每个来源只选一种补充方式；窗口只为已选的 SMTC 会话提供单项能力。
#[derive(Clone, Copy)]
enum Provider {
    System,
    NetEase,
    Window(window::Player),
}

struct Bridge {
    song_id: fn(&MediaProperties) -> Option<u64>,
    same_song: fn(&Track, &Track) -> bool,
}

struct Profile {
    ids: &'static [&'static str],
    normalize: Option<fn(&mut Track)>,
    calibration: Calibration,
    provider: Provider,
    lyrics: Option<lyrics::Source>,
    cached_lyrics: Option<CachedLyrics>,
    bridge: Option<Bridge>,
}

const STANDARD: Profile = Profile {
    ids: &[],
    normalize: None,
    calibration: Calibration {
        tolerance: 0.15,
        max_age: f64::INFINITY,
    },
    provider: Provider::System,
    lyrics: None,
    cached_lyrics: None,
    bridge: None,
};

static PLAYERS: &[Profile] = &[
    netease::PROFILE,
    qqmusic::PROFILE,
    soda::PROFILE,
    Profile {
        ids: &[
            "spotify",
            "SpotifyAB.SpotifyMusic",
            "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
        ],
        ..STANDARD
    },
    Profile {
        ids: &[
            "applemusic",
            "Apple.Music",
            "AppleInc.AppleMusic",
            "AppleInc.AppleMusicWin",
            "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App",
        ],
        // Apple Music 的整秒采样不应反复把歌词拉回上一句。
        calibration: Calibration {
            tolerance: 1.,
            ..STANDARD.calibration
        },
        ..STANDARD
    },
];

fn profile(id: &str) -> &'static Profile {
    // 只匹配完整文件名或 AUMID，避免对名称相似的其他会话应用兼容规则。
    let leaf = id.rsplit(['\\', '/']).next().unwrap_or(id);
    let name = leaf
        .rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("exe"))
        .map_or(leaf, |(name, _)| name);
    PLAYERS
        .iter()
        .find(|p| p.ids.iter().any(|id| id.eq_ignore_ascii_case(name)))
        .unwrap_or(&STANDARD)
}

pub fn has_bridge(app: &str) -> bool {
    profile(app).bridge.is_some()
}

pub fn adapted(app: &str) -> bool {
    !profile(app).ids.is_empty()
}

pub fn has_local_log(app: &str) -> bool {
    matches!(profile(app).provider, Provider::NetEase)
}

pub fn is_soda(app: &str) -> bool {
    matches!(
        profile(app).provider,
        Provider::Window(window::Player::Soda)
    )
}

pub fn preferred_lyrics(app: &str) -> Option<lyrics::Source> {
    profile(app).lyrics
}

pub fn cached_lyrics(app: &str) -> Option<CachedLyrics> {
    profile(app).cached_lyrics
}

pub fn same_song(current: &Track, other: &Track) -> bool {
    current.app_id == other.app_id
        && current.kind != Some(MediaPlaybackType::Video)
        && other.kind != Some(MediaPlaybackType::Video)
        && current.song_id.is_none()
        && other.song_id.is_some()
        && profile(&current.app_id)
            .bridge
            .as_ref()
            .is_some_and(|b| (b.same_song)(current, other))
}

pub fn normalize(track: &mut Track, properties: &MediaProperties) {
    let profile = profile(&track.app_id);
    track.song_id = profile
        .bridge
        .as_ref()
        .and_then(|b| (b.song_id)(properties));
    if !profile.ids.is_empty() && track.artist.trim().is_empty() {
        track.artist = properties
            .AlbumArtist()
            .unwrap_or_default()
            .to_string_lossy();
        if track.artist.is_empty() {
            track.artist = properties.Subtitle().unwrap_or_default().to_string_lossy();
        }
    }
    if let Some(normalize) = profile.normalize {
        normalize(track);
    }
}

// 只跨线程传递曲目身份和播控实现；窗口、无障碍对象在执行时重新获取。
pub type LocalTarget = Arc<dyn LocalControl>;

#[derive(PartialEq)]
pub enum Identity {
    Resource {
        pid: u32,
        ui_pid: u32,
        id: u64,
    },
    Window {
        pid: u32,
        created: i64,
        duration: f64,
    },
}

// 独立播放用本地曲目校验快照；借用控件必须反过来核对最新系统曲目和原生时长。
pub enum Check<'a> {
    Local {
        manager: &'a Manager,
        target: &'a Target,
        wait: &'a Wait<'a>,
    },
    System(SystemControl<'a>),
}

pub trait LocalControl: Debug + Send + Sync {
    fn identity(&self) -> Identity;
    fn control(&self, command: Command, check: Check<'_>) -> Result<bool>;
}

impl PartialEq for dyn LocalControl {
    fn eq(&self, other: &Self) -> bool {
        // 进程、资源或跳转比例所依据的时长改变时撤销旧手势。
        self.identity() == other.identity()
    }
}

// 回执未到时保留操作前的显示，但不接受下一次切换。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Like {
    #[default]
    Unsupported,
    Unavailable,
    Pending(Option<bool>),
    Toggle(Option<bool>),
}

impl Like {
    pub fn liked(self) -> Option<bool> {
        match self {
            Self::Toggle(value) | Self::Pending(value) => value,
            _ => None,
        }
    }
}

pub struct Playback {
    pub timeline: Timeline,
    pub local: Option<LocalTarget>,
    pub local_seek: bool,
    pub like: Like,
    pub cover_url: Option<Arc<str>>,
    pub song_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalAccess {
    Disabled,
    ReadOnly,
    NativeSeek,
    Seek,
}

impl LocalAccess {
    // 快照和发送前复核共用同一规则。时长只决定从哪里取进度，不代表系统支持跳转。
    pub fn for_session(is_video: bool, status: &str, native_seek: bool) -> Self {
        if is_video {
            Self::Disabled
        } else if !matches!(status, "playing" | "paused") {
            Self::ReadOnly
        } else if native_seek {
            Self::NativeSeek
        } else {
            Self::Seek
        }
    }

    pub fn allows(self, command: Command) -> bool {
        match command {
            Command::Seek(_) => self == Self::Seek,
            Command::Like => matches!(self, Self::Seek | Self::NativeSeek),
            _ => false,
        }
    }
}

// 未找到进程时也保留复查时间；只有拿到 PID 后才能安装窗口钩子。
#[derive(Default)]
struct WindowControls {
    pid: Option<u32>,
    duration: f64,
    target: Option<LocalTarget>,
    seek: bool,
    like: Like,
    next_probe: f64,
    retry: f64,
}

impl WindowControls {
    fn schedule(&mut self, player: window::Player, previous_retry: f64, now: f64) {
        // 汽水切页、切歌时文档和图标可能分批就绪。先快速恢复，长期不可读则退回常规频率。
        let delay = match player {
            window::Player::Qq => 7.,
            window::Player::Soda if self.like.liked().is_some() => {
                // 客户端里直接点红心没有 SMTC 通知，只有汽水在前台时加快复查。
                if self.pid.is_some_and(soda::foreground) {
                    1.5
                } else {
                    5.
                }
            }
            window::Player::Soda => {
                self.retry = (previous_retry * 2.).clamp(0.5, 5.);
                self.retry
            }
        };
        self.next_probe = now + delay;
    }
}

#[derive(Default)]
pub struct Adapter<'a> {
    pub stop: Option<&'a Event>,
    clock: Clock,
    log: Option<netease::Log>,
    cursor: Option<Arc<Reader>>,
    window: WindowControls,
    receipt: Option<SodaReceipt>,
}

impl Adapter<'_> {
    // 默认会话可在浏览器之间切换，本地日志游标仍须连续；窗口和校时则只属于原会话。
    pub fn reset(&mut self) {
        self.clock = Clock::default();
        self.window = WindowControls::default();
        self.receipt = None;
    }

    fn log(&mut self) -> Option<&mut netease::Log> {
        if self.log.is_none() {
            self.log = netease::open(self.cursor.as_ref());
        }
        self.log.as_mut()
    }

    pub fn suspend_log(&mut self) {
        // 其他音乐接管时释放目录句柄和窗口，仅保留增量读取位置。
        if let Some(log) = self.log.take() {
            self.cursor = Some(log.reader.clone());
        }
    }

    pub fn reader(&self) -> Option<Arc<Reader>> {
        self.log
            .as_ref()
            .map(|log| &log.reader)
            .or(self.cursor.as_ref())
            .cloned()
    }

    pub fn standalone(
        &mut self,
        manager: &Manager,
        refresh: bool,
        competing: bool,
    ) -> Option<State> {
        self.log()?.standalone(manager, refresh, competing)
    }

    pub fn loading(&self) -> bool {
        self.log.as_ref().is_some_and(netease::Log::loading)
    }

    pub fn possible_switch(&self, sample: Sample) -> bool {
        self.clock.possible_switch(sample, now())
    }

    pub fn window_pid(&self) -> Option<u32> {
        self.window.pid
    }

    pub fn refresh_window(&mut self, receipt: Option<SodaReceipt>) {
        self.window.next_probe = 0.;
        self.receipt = receipt;
    }

    pub fn take_receipt(&mut self) -> Option<SodaReceipt> {
        self.receipt.take()
    }

    pub fn resolve(
        &mut self,
        track: &Track,
        access: LocalAccess,
        sample: Sample,
        rate: f64,
        switched: bool,
        refresh: bool,
    ) -> Playback {
        let profile = profile(&track.app_id);
        let now = now();
        let mut cover_url = None;
        let mut song_id = track.song_id;
        let need_timeline = sample.duration == 0.;
        // 用同一次日志匹配补齐时间轴、跳转目标、封面和歌词编号。
        let use_log = matches!(profile.provider, Provider::NetEase);
        if use_log && (access == LocalAccess::Disabled || !need_timeline && track.cover.is_some()) {
            self.suspend_log();
        } else if use_log
            && let Some(log) = self.log()
            && let Some(mut matched) = log.matched(track, rate, now, need_timeline, refresh)
        {
            if track.cover.is_some() {
                matched.cover_url = None;
            }
            // 单独补图不能覆盖原生时间轴，也不能授予本地跳转。
            if need_timeline {
                self.reset();
                if access != LocalAccess::Seek {
                    matched.local = None;
                    matched.local_seek = false;
                }
                return matched;
            }
            cover_url = matched.cover_url;
            song_id = song_id.or(matched.song_id);
        }
        let timeline = self.clock.update(
            profile.calibration,
            sample,
            rate,
            switched,
            utc_ticks(),
            now,
        );
        // 红心独立于跳转权限，能原生跳转的会话也可使用。纯进度通知复用探测结果。
        if refresh || switched {
            self.receipt = None;
        }
        match (profile.provider, access) {
            (Provider::Window(player), LocalAccess::Seek | LocalAccess::NativeSeek) => {
                if refresh
                    || switched
                    || self.window.duration != sample.duration
                    || now >= self.window.next_probe
                {
                    let retry = if switched { 0. } else { self.window.retry };
                    self.window =
                        player.bind(track, sample.duration, self.stop, self.receipt.as_mut());
                    self.window.schedule(player, retry, crate::timeline::now());
                }
            }
            (Provider::Window(_), LocalAccess::ReadOnly) => {
                self.window = WindowControls {
                    like: Like::Unavailable,
                    ..Default::default()
                }
            }
            _ => self.window = WindowControls::default(),
        }
        Playback {
            timeline,
            local: self.window.target.clone(),
            local_seek: self.window.seek
                && access == LocalAccess::Seek
                && timeline.duration == sample.duration
                && sample.duration > 0.,
            like: self.window.like,
            cover_url,
            song_id,
        }
    }

    pub fn poll_ms(&self, readback: bool) -> Option<u32> {
        // 播放栏可能晚于 SMTC 就绪，客户端改喜欢或解除禁用也不一定有通知。
        let window = (self.window.next_probe > 0.).then(|| {
            // 快照读取失败时也保留最小间隔，避免过期的截止点触发空转。
            ((self.window.next_probe - now()).max(0.3) * 1000.).ceil() as u32
        });
        window
            .into_iter()
            .chain(self.log.as_ref().map(|log| log.poll_ms(readback)))
            .min()
    }

    pub fn signal(&self) -> Option<HANDLE> {
        self.log.as_ref()?.signal()
    }

    pub fn rearm(&mut self) {
        if self.log.as_mut().is_some_and(|log| !log.rearm()) {
            self.suspend_log();
        }
    }
}

pub fn competing(reader: Option<&Arc<Reader>>) -> bool {
    netease::competing(reader).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soda_retries_unreadable_hearts_then_returns_to_normal_polling() {
        let mut retry = 0.;
        for (liked, delay) in [
            (None, 0.5),
            (None, 1.),
            (None, 2.),
            (None, 4.),
            (None, 5.),
            (Some(false), 5.),
            (None, 0.5),
        ] {
            let mut controls = WindowControls {
                like: Like::Toggle(liked),
                ..Default::default()
            };
            controls.schedule(window::Player::Soda, retry, 10.);
            assert_eq!(controls.next_probe, 10. + delay);
            retry = controls.retry;
        }
    }

    #[test]
    fn only_matching_players_use_metadata_rules_and_local_sources() {
        let mut song = Track {
            app_id: "汽水音乐".into(),
            title: "歌词第一句".into(),
            artist: "临海 - 岛屿乐队".into(),
            ..Track::default()
        };
        profile(&song.app_id).normalize.unwrap()(&mut song);
        assert_eq!((&*song.title, &*song.artist), ("临海", "岛屿乐队"));
        assert_eq!(song.lyric_line.as_deref(), Some("歌词第一句"));
        assert!(cached_lyrics(r"C:\Music\SodaMusic.EXE").is_some());
        assert!(cached_lyrics("other.sodamusic.exe").is_none());
        assert!(!has_local_log("other.cloudmusic.exe"));
        assert!(has_local_log(r"C:\NetEase\CloudMusic.EXE"));
        song.app_id = "cloudmusic.exe".into();
        let mut adapter = Adapter::default();
        let native = Sample {
            position: 13.,
            duration: 100.,
            updated: 0,
        };
        song.cover = Some(vec![1]);
        let playback = adapter.resolve(&song, LocalAccess::Seek, native, 0., false, true);
        assert!(playback.local.is_none());
        assert_eq!(playback.timeline.position_at(now()), 13.);
        assert!(
            playback.cover_url.is_none() && adapter.log.is_none(),
            "系统已提供时间轴和封面时不打开本地补充源"
        );
    }

    #[test]
    fn enhanced_session_requires_a_known_player_and_the_same_song() {
        let mut native = Track {
            app_id: "cloudmusic.exe".into(),
            title: "海岸线".into(),
            artist: "甲/乙".into(),
            ..Track::default()
        };
        let mut other = Track {
            app_id: native.app_id.clone(),
            title: native.title.clone(),
            artist: "甲 / 乙".into(),
            album: "沿途".into(),
            ..Track::default()
        };
        assert!(!same_song(&native, &other));
        other.song_id = Some(75);
        assert!(same_song(&native, &other));
        native.artist = "甲".into();
        assert!(same_song(&native, &other));
        native.album = "现场版".into();
        assert!(!same_song(&native, &other));
        native.album.clear();
        other.kind = Some(MediaPlaybackType::Video);
        assert!(!same_song(&native, &other));
        other.kind = None;
        other.title = "新歌".into();
        assert!(!same_song(&native, &other));
        other.title = native.title.clone();
        other.app_id = "Spotify.exe".into();
        assert!(!same_song(&native, &other));
        native.app_id = other.app_id.clone();
        assert!(!same_song(&native, &other));
    }

    #[test]
    fn sparse_spotify_samples_qq_stale_anchors_and_apple_whole_seconds() {
        let sample = Sample {
            position: 2.,
            duration: 180.,
            updated: 10_000_000,
        };
        let mut clock = Clock::default();
        let spotify = profile("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify");
        assert!(!spotify.ids.is_empty() && std::ptr::eq(spotify, profile("Spotify.exe")));
        let rules = spotify.calibration;
        let t = Clock::default().update(rules, sample, 1., false, 310_000_000, 50.);
        assert_eq!(t.position_at(51.), 33.);
        let t = clock.update(
            profile("Tencent.QQMusic").calibration,
            sample,
            1.,
            false,
            310_000_000,
            50.,
        );
        assert_eq!(t.position_at(51.), 3.);
        let rules = profile("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App").calibration;
        let coarse = Sample {
            position: 2.,
            updated: 318_000_000,
            ..sample
        };
        assert_eq!(clock.update(rules, coarse, 1., false, 318_000_000, 50.8), t);
        let seek = Sample {
            position: 15.,
            updated: 320_000_000,
            ..sample
        };
        assert_eq!(
            clock
                .update(rules, seek, 1., false, 320_000_000, 51.)
                .position_at(51.),
            15.
        );
    }
}
