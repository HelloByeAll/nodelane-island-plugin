//! QQ 桌面端的绝对收藏命令。只复用已运行并由机器级安装信息确认的客户端。
use crate::players::window;
use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        Security::WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
            WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_UI_NONE, WinVerifyTrust,
        },
        Storage::FileSystem::FILE_SHARE_READ,
        System::{
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RegGetValueW},
            Threading::CREATE_NO_WINDOW,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

fn registration(key: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: 只读 HKLM 的固定安装项，容量以字节计；不将 SMTC 标识或窗口标题当作命令行。
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\QQMusic"),
            key,
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
    }
    String::from_utf16(buf.split(|&c| c == 0).next()?).ok()
}

fn registered_client() -> Option<PathBuf> {
    // 旧版不保证识别绝对收藏命令，退回可见按钮。
    let version = registration(w!("DisplayVersion"))?;
    if version.split('.').next()?.parse::<u32>().ok()? < 20 {
        return None;
    }
    Some(PathBuf::from(registration(w!("InstallLocation"))?).join("QQMusic.exe"))
}

pub(super) fn installed(pid: u32) -> Option<PathBuf> {
    let (_, _, image) = window::process(pid, "QQMusic.exe", None)?;
    let path = registered_client()?;
    (path.is_absolute() && window::same_path(&image, &HSTRING::from(path.as_path())))
        .then_some(path)
}

pub(super) struct Client {
    path: PathBuf,
    _file: File,
}

impl Client {
    pub(super) fn verify(path: PathBuf) -> Option<Self> {
        // 签名检查到启动之间禁止写入或替换文件；仅使用本地证书缓存，不弹窗。
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)
            .ok()?;
        let wide = HSTRING::from(path.as_path());
        let mut info = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            hFile: HANDLE(file.as_raw_handle()),
            ..Default::default()
        };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
            ..Default::default()
        };
        let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: 文件、宽字符串和两个结构体在同步校验期间均有效，默认不保留校验状态。
        let status = unsafe {
            WinVerifyTrust(
                HWND::default(),
                &mut policy,
                std::ptr::from_mut(&mut data).cast(),
            )
        };
        (status == 0).then_some(Self { path, _file: file })
    }

    pub(super) fn send(self, like: bool) -> bool {
        // 启动成功仅代表已派发，客户端可能还要登录或确认移除，交给订阅回读。
        Command::new(&self.path)
            .arg(if like { "/favor" } else { "/unfavor" })
            .current_dir(self.path.parent().expect("absolute client path"))
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
}
