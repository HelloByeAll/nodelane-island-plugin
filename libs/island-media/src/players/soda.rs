//! 汽水音乐 4.0 的 SMTC 提供时间轴，客户端已缓存同一版本的逐字歌词。
mod cache;
mod heart;

use super::{Profile, Provider, STANDARD, window};
use crate::{
    media::{Target, Track},
    runtime::Wait,
};
pub(crate) use heart::SodaReceipt;
pub(super) use heart::{foreground, host, probe, toggle};
use serde_json::Value;
use std::{env, fmt::Write, fs::File, path::PathBuf};

pub(super) const PROFILE: Profile = Profile {
    ids: &[
        "汽水音乐",
        "com.soda.music",
        "sodamusic",
        "qishui",
        "qishuimusic",
    ],
    provider: Provider::Window(window::Player::Soda),
    normalize: Some(metadata),
    cached_lyrics: Some(lyrics),
    ..STANDARD
};

fn metadata(track: &mut Track) {
    // 系统歌词模式用标题显示当前歌词，Artist 才是稳定的「歌名 - 歌手」。
    if let Some((title, artist)) = track.artist.rsplit_once(" - ")
        && !title.trim().is_empty()
        && !artist.trim().is_empty()
    {
        let line = track.title.trim();
        if !line.is_empty() && line != title.trim() && line != track.artist && line.len() <= 1024 {
            track.lyric_line = Some(line.to_owned());
        }
        track.title = title.trim().to_owned();
        track.artist = artist.trim().to_owned();
    }
}

fn lyrics(track: &Target, duration: f64, wait: &Wait) -> Option<String> {
    let root = PathBuf::from(env::var_os("APPDATA")?);
    if !root.is_absolute() || track.title.trim().is_empty() || track.artist.trim().is_empty() {
        return None;
    }
    let mut db = File::open(root.join("SodaMusic/LunaCacheV2/entries.db")).ok()?;
    cache::find(&mut db, track, duration, wait)
}

fn matched(entry: &Value, track: &Target, duration: f64) -> Option<String> {
    let detail = &entry["info"]["mediaDetail"];
    let song = &detail["playable"]["track"];
    // 缓存同时含预加载的后续曲目。按本版曲名、歌手和毫秒时长核对，拒绝同名翻唱和试听片段。
    let ms = song["duration"].as_u64()?;
    if song["name"].as_str()?.trim() != track.title.trim()
        || (ms as f64 - duration * 1000.).abs() > 1000.
    {
        return None;
    }
    let artists = song["artists"]
        .as_array()?
        .iter()
        .map(|a| a["name"].as_str().map(str::trim))
        .collect::<Option<Vec<_>>>()?;
    let artist = track.artist.trim();
    if artists.first().copied() != Some(artist)
        && !artist
            .split(['/', '、', ',', '，', '&'])
            .map(str::trim)
            .eq(artists)
    {
        return None;
    }
    let lyrics = &detail["lyrics"];
    let text = lyrics["content"].as_str()?.trim_start_matches('\u{feff}');
    match lyrics["type"].as_str()? {
        "krc" => Some(krc(text, ms)),
        "lrc" => Some(text.to_owned()),
        _ => None,
    }
}

fn krc(text: &str, duration: u64) -> String {
    let mut lrc = String::new();
    for line in text.lines() {
        // [行首毫秒,行长]<相对行首的偏移,字长,标志>正文。保留字间空格，行首按首字校准。
        let Some((stamp, words)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else {
            continue;
        };
        let Some((start, span)) = stamp.split_once(',') else {
            continue;
        };
        let (Ok(start), Ok(span)) = (start.parse::<u32>(), span.parse::<u32>()) else {
            continue;
        };
        if let Some((offset, body)) = sentence(words, span) {
            let ms = u64::from(start) + u64::from(offset);
            if ms < duration && ms < 60_000_000 && !body.trim().is_empty() && body.len() <= 1024 {
                writeln!(
                    lrc,
                    "[{:02}:{:02}.{:03}]{}",
                    ms / 60000,
                    ms / 1000 % 60,
                    ms % 1000,
                    body.trim()
                )
                .unwrap();
            }
        }
    }
    lrc
}

fn sentence(words: &str, span: u32) -> Option<(u32, String)> {
    let mut body = String::new();
    let mut first = None;
    for word in words.strip_prefix('<')?.split('<') {
        let (tag, part) = word.split_once('>')?;
        let mut fields = tag.split(',');
        let offset = fields.next()?.parse::<u32>().ok()?;
        fields.next()?.parse::<u32>().ok()?;
        fields.next()?.parse::<u32>().ok()?;
        if fields.next().is_some() || offset >= span {
            return None;
        }
        first.get_or_insert(offset);
        body.push_str(part);
    }
    Some((first?, body))
}
