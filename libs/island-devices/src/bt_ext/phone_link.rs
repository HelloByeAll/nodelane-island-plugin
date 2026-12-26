//! 手机连接：仅从本地开始菜单卡片提取连接状态、电量及充电位。

use std::{
    env, fs,
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, PathBuf, Prefix},
    time::{Duration, SystemTime},
};

use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT, GetDriveTypeW, GetFileInformationByHandle,
        },
    },
    core::PCWSTR,
};

use crate::{
    battery::Batch,
    model::{Device, Kind, PartBattery},
};

const CARD: &str =
    r"Packages\Microsoft.YourPhone_8wekyb3d8bbwe\LocalState\StartMenu\StartMenuCompanion.json";
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct Reading {
    modified: SystemTime,
    level: PartBattery,
}

fn fresh(modified: SystemTime, now: SystemTime) -> bool {
    match now.duration_since(modified) {
        Ok(age) => age < Duration::from_secs(1800),
        Err(skew) => skew.duration() <= Duration::from_secs(60),
    }
}

impl Reading {
    pub(crate) fn device(self, now: SystemTime) -> Option<Device> {
        // 即使停止自动刷新，旧卡也不能一直参与电量提醒；不使用手机名作为名称或标识。
        if !fresh(self.modified, now) {
            return None;
        }
        let mut device = Device::new(
            "phone_link".into(),
            "Phone Link".into(),
            Kind::Phone,
            true,
            false,
        );
        device.battery = Some(self.level.battery);
        device.charging = self.level.charging;
        Some(device)
    }
}

pub(crate) fn read(batch: &Batch) -> Option<Reading> {
    batch.remaining()?;
    let local = PathBuf::from(env::var_os("LOCALAPPDATA")?);
    let Some(Component::Prefix(prefix)) = local.components().next() else {
        return None;
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return None;
    };
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    // SAFETY: root 是以 NUL 结尾的盘符根路径。只允许本机固定磁盘，排除映射网络盘。
    const DRIVE_FIXED: u32 = 3;
    if !local.is_absolute() || unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return None;
    }
    // 固定包路径，拒绝 UNC、目录联接、文件链接与需要联网回迁的占位符。
    let mut path = PathBuf::new();
    let blocked = FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0;
    for part in local.join(CARD).components() {
        path.push(part);
        match part {
            Component::Prefix(_) | Component::RootDir => continue,
            Component::Normal(_)
                if fs::symlink_metadata(&path).ok()?.file_attributes() & blocked == 0 => {}
            _ => return None,
        }
    }
    let file = fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    let modified = meta.modified().ok()?;
    // SAFETY: 从本次只读打开的有效句柄检查硬链接数，避免读取其他文件的别名。
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    if !meta.is_file()
        || info.nNumberOfLinks != 1
        || meta.file_attributes() & blocked != 0
        || !(1..=MAX_BYTES).contains(&meta.len())
        || !fresh(modified, SystemTime::now())
    {
        return None;
    }
    // 两次检查之间文件可能被改写。限制实际读取量，拒绝不完整快照。
    let mut json = String::new();
    (&file).take(meta.len()).read_to_string(&mut json).ok()?;
    let after = file.metadata().ok()?;
    if json.len() as u64 != meta.len()
        || after.len() != meta.len()
        || after.modified().ok()? != modified
    {
        return None;
    }
    batch.remaining()?;
    Some(Reading {
        modified,
        level: parse(&json)?,
    })
}

fn tooltip(raw: &str) -> Option<PartBattery> {
    let text = label(raw)?;
    let (before, after) = text.trim().trim_end_matches(['。', '.']).split_once('%')?;
    let (prefix, digits) = before.rsplit_once(' ')?;
    if !(1..=3).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let battery: u8 = digits.parse().ok()?;
    let charging = match (prefix, after) {
        ("电池电量剩余", "，正在充电") | ("Battery", " remaining, charging") => {
            Some(true)
        }
        ("电池电量剩余", "" | "，未在充电" | "，未充电") | ("Battery", " remaining") => {
            Some(false)
        }
        ("バッテリー 残量", "") => None,
        _ => return None,
    };
    (battery <= 100).then_some(PartBattery { battery, charging })
}

// 本地化标签可能经 JSON 的 \uXXXX 转义。只解码短标签，不解码设备名或其他卡片内容。
fn label(raw: &str) -> Option<String> {
    if raw.len() > 160 * 6 {
        return None;
    }
    let mut parts = raw.split(r"\u");
    let mut text = parts.next()?.to_owned();
    for part in parts {
        let (hex, rest) = part.split_at_checked(4)?;
        text.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
        text.push_str(rest);
    }
    (text.len() <= 160).then_some(text)
}

// 模块没有 JSON 依赖。只沿 Adaptive Card 的结构字段查找，其他值仅校验边界，
// 不构造对象树，避免通知正文中的同名字段或伪造片段成为电量来源。
struct Card<'a> {
    rest: &'a str,
    remaining: usize,
    connected: bool,
    level: Option<PartBattery>,
}

impl<'a> Card<'a> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
        let Some(tail) = self.rest.strip_prefix(token) else {
            return false;
        };
        self.rest = tail;
        true
    }

    fn string(&mut self) -> Option<&'a str> {
        self.eat("\"").then_some(())?;
        let mut it = self.rest.char_indices();
        while let Some((i, ch)) = it.next() {
            match ch {
                '"' => {
                    let value = &self.rest[..i];
                    self.rest = &self.rest[i + 1..];
                    return Some(value);
                }
                '\\' => match it.next()?.1 {
                    'u' => {
                        for _ in 0..4 {
                            it.next()?.1.is_ascii_hexdigit().then_some(())?;
                        }
                    }
                    '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' => (),
                    _ => return None,
                },
                '\0'..='\x1f' => return None,
                _ => (),
            }
        }
        None
    }

    fn value(&mut self, active: bool, depth: u8) -> Option<()> {
        self.remaining = self.remaining.checked_sub(1)?;
        if depth > 32 {
            return None;
        }
        if self.eat("{") {
            if self.eat("}") {
                return Some(());
            }
            loop {
                let key = self.string()?;
                self.eat(":").then_some(())?;
                match key {
                    "speak" if depth == 0 => {
                        let (prefix, status) = self.string()?.rsplit_once(" - ")?;
                        if self.connected
                            || prefix.trim().is_empty()
                            || !matches!(
                                label(status)?.as_str(),
                                "已连接到你的电脑" | "Connected to your PC" | "PC に接続しました"
                            )
                        {
                            return None;
                        }
                        self.connected = true;
                    }
                    "tooltip" if active && self.rest.trim_start().starts_with('"') => {
                        if let Some(level) = tooltip(self.string()?) {
                            if self.level.is_some_and(|old| old != level) {
                                return None;
                            }
                            self.level = Some(level);
                        }
                    }
                    _ => {
                        let child = active
                            && matches!(key, "body" | "columns" | "items")
                            && self.rest.trim_start().starts_with('[');
                        self.value(child, depth + 1)?;
                    }
                }
                if self.eat("}") {
                    return Some(());
                }
                self.eat(",").then_some(())?;
            }
        }
        if self.eat("[") {
            if self.eat("]") {
                return Some(());
            }
            loop {
                self.value(active && self.rest.trim_start().starts_with('{'), depth + 1)?;
                if self.eat("]") {
                    return Some(());
                }
                self.eat(",").then_some(())?;
            }
        }
        if self.rest.starts_with('"') {
            self.string()?;
        } else if !(self.eat("true") || self.eat("false") || self.eat("null")) {
            let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
            let mut s = self.rest.strip_prefix('-').unwrap_or(self.rest);
            let n = digits(s);
            if n == 0 || (n > 1 && s.starts_with('0')) {
                return None;
            }
            s = &s[n..];
            if let Some(fraction) = s.strip_prefix('.') {
                let n = digits(fraction);
                if n == 0 {
                    return None;
                }
                s = &fraction[n..];
            }
            if let Some(exponent) = s.strip_prefix(['e', 'E']) {
                let exp = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
                let n = digits(exp);
                if n == 0 {
                    return None;
                }
                s = &exp[n..];
            }
            self.rest = s;
        }
        Some(())
    }
}

fn parse(json: &str) -> Option<PartBattery> {
    if json.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut card = Card {
        rest: json.strip_prefix('\u{feff}').unwrap_or(json),
        remaining: 4096,
        connected: false,
        level: None,
    };
    card.value(true, 0)?;
    if !card.connected || !card.rest.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        return None;
    }
    card.level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_only_connected_card_battery_in_supported_locales() {
        for (status, text, value, charging) in [
            (
                "已连接到你的电脑",
                r"电池电量剩余 17%\uff0c正在充电。",
                17,
                Some(true),
            ),
            (
                "已连接到你的电脑",
                "电池电量剩余 0%，未充电",
                0,
                Some(false),
            ),
            (
                "Connected to your PC",
                "Battery 100% remaining.",
                100,
                Some(false),
            ),
            ("PC に接続しました", "バッテリー 残量 39%", 39, None),
        ] {
            let card = format!(
                r#"{{"other":{{"tooltip":"Battery 1% remaining"}},"body":[{{"columns":[{{"items":[{{"tooltip":"{text}"}}]}}]}}],"speak":"X - {status}","style":[null, true, -1.2e+3]}}"#
            );
            assert_eq!(
                parse(&format!("\u{feff}{card}")),
                Some(PartBattery {
                    battery: value,
                    charging
                })
            );
            assert_eq!(parse(&card.replace(status, "Disconnected")), None);
            assert_eq!(parse(&card.replace("body", "metadata")), None);
            assert_eq!(parse(&card[..card.len() - 1]), None);
        }
    }

    #[test]
    fn reject_ambiguous_or_malformed_cards_and_excessive_depth_or_size() {
        let card =
            r#"{"speak":"X - Connected to your PC","tooltip":"Battery 24% remaining, charging"}"#;
        assert_eq!(parse(card).unwrap().charging, Some(true));
        for n in ["101", "-3", "1.5", "５", "0000"] {
            assert_eq!(parse(&card.replace("24", n)), None);
        }
        for extra in [
            r#""speak":"X - Connected to your PC""#,
            r#""tooltip":"Battery 72% remaining""#,
            r#""v":"\q""#,
            r#""v":01"#,
        ] {
            assert_eq!(parse(&format!(r#"{{{extra},{}"#, &card[1..])), None);
        }
        assert_eq!(
            parse(&format!(
                r#"{{"v":{}0{},{}"#,
                "[".repeat(40),
                "]".repeat(40),
                &card[1..]
            )),
            None
        );
        assert_eq!(
            parse(&format!("{card}{}", " ".repeat(MAX_BYTES as usize))),
            None
        );
    }

    #[test]
    fn expire_snapshot_and_never_publish_card_text() {
        let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(6000);
        let reading = Reading {
            modified,
            level: tooltip("电池电量剩余 59%").unwrap(),
        };
        let dev = reading
            .device(modified + Duration::from_secs(1799))
            .unwrap();
        assert_eq!(
            (dev.id.as_str(), dev.name.as_str(), dev.kind),
            ("phone_link", "Phone Link", Kind::Phone)
        );
        assert_eq!(dev.battery, Some(59));
        assert!(
            reading
                .device(modified + Duration::from_secs(1800))
                .is_none()
        );
        assert!(reading.device(modified - Duration::from_secs(61)).is_none());
    }
}
