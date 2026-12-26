//! 仅在用户发起登录并同步后，从专属官网窗口识别登录结果。
use super::{Bridge, session, wake};
use std::{cell::Cell, path::Path, rc::Rc, sync::mpsc};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, E_ACCESSDENIED, E_FAIL, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT,
            WPARAM,
        },
        System::{
            Com::CoTaskMemFree,
            LibraryLoader::GetModuleHandleW,
            Threading::{
                GetCurrentThreadId, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result as WinResult, w},
};

const ORIGIN: &str = "https://www.nodeseek.com/";
type Approval = std::result::Result<session::Grant, &'static str>;
#[cfg(test)]
pub(super) static ENVIRONMENTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

thread_local! {
    static CLOSED_WINDOW: Cell<bool> = const { Cell::new(false) };
    static RESIZED: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: 此线程只创建一扇顶层窗口，回调中不等待或重入浏览器控制器。
    unsafe {
        match message {
            WM_CLOSE => {
                CLOSED_WINDOW.set(true);
                let _ = ShowWindow(window, SW_HIDE);
            }
            WM_SIZE => RESIZED.set(true),
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
        wake(GetCurrentThreadId());
        LRESULT(0)
    }
}

struct Frame {
    window: HWND,
    class: HSTRING,
    instance: HINSTANCE,
}

impl Frame {
    fn new() -> WinResult<Self> {
        // SAFETY: 每线程单独注册类，窗口初始隐藏，在插件卸载前成对注销。
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = HSTRING::from(format!("Island.NodeSeek.{}", GetCurrentThreadId()));
            let definition = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: PCWSTR(class.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            if RegisterClassW(&definition) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            let mut frame = Self {
                window: HWND::default(),
                class,
                instance,
            };
            frame.window = CreateWindowExW(
                Default::default(),
                &frame.class,
                w!("NodeSeek · 登录后自动同步 · www.nodeseek.com"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(instance),
                None,
            )?;
            Ok(frame)
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: 当前线程独占窗口与类，控制器已先关闭。
        unsafe {
            if !self.window.is_invalid() {
                let _ = DestroyWindow(self.window);
            }
            let _ = UnregisterClassW(&self.class, Some(self.instance));
        }
    }
}

fn environment(path: &Path) -> WinResult<ICoreWebView2Environment> {
    #[cfg(test)]
    ENVIRONMENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    let handler =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
            let _ = tx.send(result.and_then(|_| env.ok_or(E_FAIL.into())));
            Ok(())
        }));
    let options: ICoreWebView2EnvironmentOptions = CoreWebView2EnvironmentOptions::default().into();
    // SAFETY: 只在当前 STA 使用专属目录，创建完成回调不执行其他 COM 调用。
    unsafe {
        options
            .cast::<ICoreWebView2EnvironmentOptions2>()?
            .SetExclusiveUserDataFolderAccess(true)?;
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(path),
            &options,
            &handler,
        )?;
    }
    let env = wait_with_pump(rx).map_err(|_| E_FAIL)??;
    let mut actual = PWSTR::null();
    // SAFETY: WebView2 返回 CoTaskMem 字符串；校验策略/环境变量没有重定向用户目录。
    unsafe {
        env.cast::<ICoreWebView2Environment7>()?
            .UserDataFolder(&mut actual)?
    };
    if Path::new(&take_pwstr(actual)) != path {
        return Err(E_ACCESSDENIED.into());
    }
    Ok(env)
}

struct View(ICoreWebView2Controller);

impl View {
    fn create(env: &ICoreWebView2Environment, window: HWND) -> WinResult<Self> {
        let (tx, rx) = mpsc::channel();
        let handler =
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, view| {
                let _ = tx.send(result.and_then(|_| view.ok_or(E_FAIL.into())));
                Ok(())
            }));
        // SAFETY: 当前 STA 父窗口持续存在直到所有控制器关闭。
        unsafe { env.CreateCoreWebView2Controller(window, &handler)? };
        let view = Self(wait_with_pump(rx).map_err(|_| E_FAIL)??);
        // SAFETY: 完成安全设置之前不显示或导航。
        unsafe { view.0.SetIsVisible(false)? };
        Ok(view)
    }

    fn resize(&self, frame: &Frame) -> WinResult<()> {
        let mut bounds = RECT::default();
        // SAFETY: 使用当前父窗口客户区大小，坐标为物理像素。
        unsafe {
            GetClientRect(frame.window, &mut bounds)?;
            self.0.SetBounds(bounds)
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: 控制器为当前 STA 线程私有，关闭会注销全部关联的事件处理程序。
        unsafe {
            let _ = self.0.Close();
        }
    }
}

struct BrowserExit(HANDLE);

impl Drop for BrowserExit {
    fn drop(&mut self) {
        // SAFETY: 等待本窗口的浏览器释放专属资料，超时由退出清理的错误路径接管。
        unsafe {
            WaitForSingleObject(self.0, 2000);
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Default)]
struct Login {
    navigation: Cell<u64>,
    signed_in: Cell<bool>,
    completed: Cell<Option<Approval>>,
}

pub(super) struct Page {
    view: View,
    frame: Frame,
    _env: ICoreWebView2Environment,
    _exit: BrowserExit,
    login: Rc<Login>,
}

impl Page {
    pub(super) fn open(id: &str, url: &str, bridge: &Bridge) -> WinResult<Self> {
        if !bridge.opening() || !navigation(url) {
            return Err(E_ACCESSDENIED.into());
        }
        CLOSED_WINDOW.set(false);
        let path = session::browser_folder(id).map_err(|_| E_ACCESSDENIED)?;
        let env = environment(&path)?;
        if !bridge.opening() {
            return Err(E_ACCESSDENIED.into());
        }
        let frame = Frame::new()?;
        let view = View::create(&env, frame.window)?;
        // SAFETY: 专属 STA 的控制器在窗口策略及用户目录验证通过前不显示、不导航。
        unsafe {
            let core = view.0.CoreWebView2()?;
            let login = configure(&env, &core)?;
            let mut pid = 0;
            core.BrowserProcessId(&mut pid)?;
            let exit = BrowserExit(OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?);
            if !bridge.opening() || CLOSED_WINDOW.get() {
                return Err(E_ACCESSDENIED.into());
            }
            view.resize(&frame)?;
            core.Navigate(&HSTRING::from(url))?;
            view.0.SetIsVisible(true)?;
            let _ = ShowWindow(frame.window, SW_SHOW);
            let _ = SetForegroundWindow(frame.window);
            let _ = view
                .0
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            Ok(Self {
                view,
                frame,
                _env: env,
                _exit: exit,
                login,
            })
        }
    }

    pub(super) fn poll(&mut self) -> Option<Approval> {
        if CLOSED_WINDOW.take() {
            return Some(Err("cancelled"));
        }
        if RESIZED.take() && self.view.resize(&self.frame).is_err() {
            return Some(Err("unavailable"));
        }
        // 每个顶层文档只在 DOM 就绪后确认一次。
        if self.login.signed_in.take() && self.confirm().is_err() {
            return Some(Err("unavailable"));
        }
        self.login.completed.take()
    }

    fn confirm(&self) -> WinResult<()> {
        let login = self.login.clone();
        let id = login.navigation.get();
        // SAFETY: 只在专属窗口仍处于官网时读取本次登录的 UA，关窗后的请求无须创建 WebView。
        let (manager, agent) = unsafe {
            let core = self.view.0.CoreWebView2()?;
            let mut text = PWSTR::null();
            core.Source(&mut text)?;
            if !navigation(&take_pwstr(text)) {
                return Err(E_ACCESSDENIED.into());
            }
            core.Settings()?
                .cast::<ICoreWebView2Settings2>()?
                .UserAgent(&mut text)?;
            let agent = take_pwstr(text);
            (core.cast::<ICoreWebView2_2>()?.CookieManager()?, agent)
        };
        let handler = GetCookiesCompletedHandler::create(Box::new(move |status, list| {
            if login.navigation.get() != id {
                return Ok(());
            }
            let result = match (status, list) {
                (Ok(()), Some(list)) => authorized(&list, &agent).map_err(|_| "unavailable"),
                _ => Err("unavailable"),
            };
            login.completed.set(Some(result));
            // SAFETY: 只唤醒同一登录窗口的 STA，由外层消息泵复核当前代次及用户意图。
            wake(unsafe { GetCurrentThreadId() });
            Ok(())
        }));
        // SAFETY: 只请求官网根路径可用的 Cookie，回调在所属 STA 中完成。
        unsafe { manager.GetCookies(w!("https://www.nodeseek.com/"), &handler) }
    }
}

fn authorized(list: &ICoreWebView2CookieList, agent: &str) -> WinResult<session::Grant> {
    let mut count = 0;
    let mut selected = None;
    let mut cookies = session::Cookies::default();
    // SAFETY: WebView2 回调只在创建该专属登录窗口的 STA 上执行，临时字符串按约定释放。
    unsafe {
        list.Count(&mut count)?;
        for i in 0..count {
            let item = list.GetValueAtIndex(i)?;
            let mut text = PWSTR::null();
            item.Name(&mut text)?;
            let name = take_pwstr(text);
            item.Domain(&mut text)?;
            let domain = take_pwstr(text);
            item.Path(&mut text)?;
            let path = take_pwstr(text);
            if !matches!(
                domain.as_str(),
                "www.nodeseek.com" | ".www.nodeseek.com" | ".nodeseek.com"
            ) || path != "/"
            {
                continue;
            }
            let mut temporary = BOOL::default();
            item.IsSession(&mut temporary)?;
            let mut end = 0.0;
            if !temporary.as_bool() {
                item.Expires(&mut end)?;
                if !end.is_finite() || end < 1.0 {
                    continue;
                }
            }
            item.Value(&mut text)?;
            if text.is_null() {
                continue;
            }
            let value = std::slice::from_raw_parts_mut(text.0, text.len());
            let grant = if matches!(name.as_str(), "session" | "token") {
                session::Grant::new(&name, value, end as u64, agent).ok()
            } else {
                cookies.browser(&domain, &name, value, end as u64);
                None
            };
            for ch in value {
                std::ptr::write_volatile(ch, 0);
            }
            CoTaskMemFree(Some(text.0.cast()));
            // 多份有效授权可能属于不同账号，不能依赖浏览器返回顺序选择。
            if let Some(grant) = grant
                && selected.replace(grant).is_some()
            {
                return Err(E_ACCESSDENIED.into());
            }
        }
    }
    let mut grant = selected.ok_or(E_ACCESSDENIED)?;
    grant.cookies = cookies;
    Ok(grant)
}

fn navigation(uri: &str) -> bool {
    uri.starts_with(ORIGIN)
}

fn resource(uri: &str) -> bool {
    // Turnstile 用空白子框架、内联文档和验证子域；顶层导航和授权仍只认 NodeSeek。
    navigation(uri)
        || matches!(uri, "about:blank" | "about:srcdoc")
        || uri.starts_with("https://challenges.cloudflare.com/")
        || uri.starts_with("https://brunhild.challenges.cloudflare.com/")
}

// Service Worker 接管导航时没有顶层响应回调。官网初始化会移除 temp-script，
// 因此在文档创建时观察它；只留下本页是否有本人资料，不保留配置或表单内容。
const OBSERVE: PCWSTR = w!(r#"(() => {
    if (self !== top || location.origin !== 'https://www.nodeseek.com') return;
    const observer = new MutationObserver(() => {
        const raw = document.querySelector('script#temp-script')?.textContent;
        if (!raw) return;
        if (raw.length > 1048576) return observer.disconnect();
        try {
            const bytes = Uint8Array.from(atob(raw), c => c.charCodeAt(0));
            const u = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(bytes)).user;
            // 脚本可能分段到达，读到完整配置后才停止观察。
            observer.disconnect();
            window.__islandSignedIn = ['number', 'string'].includes(typeof u?.member_id)
                && /^[1-9]\d{0,19}$/.test(u.member_id)
                && typeof u.member_name === 'string' && !!u.member_name.trim();
        } catch {}
    });
    observer.observe(document, {childList: true, characterData: true, subtree: true});
    document.addEventListener('DOMContentLoaded', () => observer.disconnect(), {once: true});
})()"#);

fn detect_login(web: &ICoreWebView2, state: Rc<Login>) -> WinResult<()> {
    let (tx, rx) = mpsc::channel();
    // SAFETY: 首次导航前在当前 STA 完成注册；回调只读顶层页面的布尔结果。
    unsafe {
        web.AddScriptToExecuteOnDocumentCreated(
            OBSERVE,
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                move |result, _| {
                    let _ = tx.send(result);
                    Ok(())
                },
            )),
        )?;
        wait_with_pump(rx).map_err(|_| E_FAIL)??;
        web.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(
            &DOMContentLoadedEventHandler::create(Box::new(move |web, args| {
                let (Some(web), Some(args)) = (web, args) else {
                    return Ok(());
                };
                let mut id = 0;
                args.NavigationId(&mut id)?;
                if state.navigation.get() != id {
                    return Ok(());
                }
                let mut text = PWSTR::null();
                web.Source(&mut text)?;
                if !navigation(&take_pwstr(text)) {
                    return Ok(());
                }
                let ready = state.clone();
                let handler =
                    ExecuteScriptCompletedHandler::create(Box::new(move |result, value| {
                        if ready.navigation.get() == id {
                            match result {
                                Ok(()) if value == "true" => ready.signed_in.set(true),
                                Ok(()) => return Ok(()),
                                Err(_) => ready.completed.set(Some(Err("unavailable"))),
                            }
                            wake(GetCurrentThreadId());
                        }
                        Ok(())
                    }));
                if web
                    .ExecuteScript(w!("window.__islandSignedIn === true"), &handler)
                    .is_err()
                    && state.navigation.get() == id
                {
                    state.completed.set(Some(Err("unavailable")));
                    wake(GetCurrentThreadId());
                }
                Ok(())
            })),
            &mut 0,
        )?;
    }
    Ok(())
}

#[test]
fn only_official_pages_can_request_authorization() {
    assert!(navigation(ORIGIN));
    for uri in [
        "about:blank",
        "about:srcdoc",
        "https://challenges.cloudflare.com/turnstile/v0/api.js",
        "https://brunhild.challenges.cloudflare.com/",
    ] {
        assert!(resource(uri));
        assert!(!navigation(uri));
    }
    for uri in [
        "https://www.nodeseek.com.other.invalid/",
        "https://www.nodeseek.com@other.invalid/",
        "https://brunhild.challenges.cloudflare.com.other.invalid/",
        "https://challenges.cloudflare.com@other.invalid/",
        "about:blank#unexpected",
        "https://other.invalid/",
        "file:///local",
        "http://www.nodeseek.com/",
        "https://www.nodeseek.com:443/",
    ] {
        assert!(!navigation(uri));
        assert!(!resource(uri));
    }
}

#[test]
#[ignore = "需要 WebView2 运行时；用内存响应模拟官网，不访问网络或实际账号"]
fn login_survives_the_site_removing_its_boot_script() -> WinResult<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use windows::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::SHCreateMemStream,
    };
    let dir = std::env::temp_dir().join(format!("ns-{:?}", windows::core::GUID::new()?));
    // SAFETY: 本线程独占测试 STA。响应在导航前全部拦截，退出时等专属进程释放临时目录。
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let env = environment(&dir)?;
        let frame = Frame::new()?;
        let view = View::create(&env, frame.window)?;
        let core = view.0.CoreWebView2()?;
        let mut pid = 0;
        core.BrowserProcessId(&mut pid)?;
        let exit = BrowserExit(OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?);
        let login = configure(&env, &core)?;
        let cookies = core.cast::<ICoreWebView2_2>()?.CookieManager()?;
        let add = |name| -> WinResult<()> {
            let cookie = cookies.CreateCookie(
                name,
                w!("synthetic-only"),
                w!("www.nodeseek.com"),
                w!("/"),
            )?;
            cookie.SetExpires(4102444800.)?;
            cookies.AddOrUpdateCookie(&cookie)
        };
        add(w!("session"))?;
        add(w!("colorscheme"))?;
        add(w!("sortBy"))?;
        let responses = env.clone();
        let mut page = Page {
            view,
            frame,
            _env: env,
            _exit: exit,
            login,
        };
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_FAIL)?;
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let config = if take_pwstr(uri) == ORIGIN {
                    r#"{"user":{"member_id":7,"member_name":"demo"}}"#
                } else {
                    r#"{"user":null}"#
                };
                let data = STANDARD.encode(config);
                // 首段能解码但尚未构成完整 JSON，第二段追加到原文本节点，随后立即移除。
                let html = format!(
                    r#"<script id="temp-script" type="data">{}</script>
                    <script>queueMicrotask(() => {{
                        const t = document.querySelector('#temp-script');
                        t.firstChild.appendData('{}');
                        queueMicrotask(() => t.remove());
                    }})</script>"#,
                    &data[..8],
                    &data[8..]
                );
                let stream = SHCreateMemStream(Some(html.as_bytes())).ok_or(E_FAIL)?;
                args.SetResponse(&responses.CreateWebResourceResponse(
                    &stream,
                    200,
                    w!("OK"),
                    w!("Content-Type: text/html"),
                )?)
            })),
            &mut 0,
        )?;
        // 首次识别成功后立刻切回游客页，之前在途或已完成的授权都不能让新页关窗。
        let guest = "https://www.nodeseek.com/signIn.html";
        for (url, expected) in [
            (guest, false),
            (ORIGIN, true),
            (guest, false),
            (ORIGIN, true),
        ] {
            let (tx, rx) = mpsc::channel();
            let mut token = 0;
            core.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |web, _| {
                    let tx = tx.clone();
                    web.ok_or(E_FAIL)?.ExecuteScript(
                        w!("!document.querySelector('#temp-script')"),
                        &ExecuteScriptCompletedHandler::create(Box::new(move |status, value| {
                            let _ = tx.send(status.is_ok() && value == "true");
                            Ok(())
                        })),
                    )
                })),
                &mut token,
            )?;
            core.Navigate(&HSTRING::from(url))?;
            assert!(wait_with_pump(rx).unwrap());
            core.remove_NavigationCompleted(token)?;
            assert_eq!(page.login.signed_in.get(), expected);
            assert!(page.poll().is_none());
        }
        let finish = |page: &mut Page| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Some(result) = page.poll() {
                    return result;
                }
                assert!(std::time::Instant::now() < end, "授权回调未完成");
                let mut msg = MSG::default();
                if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                } else {
                    MsgWaitForMultipleObjects(None, false, 5000, QS_ALLINPUT);
                }
            }
        };
        let grant = finish(&mut page).unwrap();
        assert_eq!(grant.headers().unwrap().0, "session=synthetic-only");
        assert_eq!(grant.cookies.lines().count(), 1);
        assert!(
            grant
                .cookies
                .lines()
                .next()
                .unwrap()
                .contains("\tcolorscheme\t")
        );
        add(w!("token"))?;
        page.confirm()?;
        assert_eq!(finish(&mut page).err(), Some("unavailable"));
        let window = page.frame.window;
        drop((cookies, core, page));
        assert!(!IsWindow(Some(window)).as_bool());
        let id = format!("v2:{:?}", windows::core::GUID::new()?);
        grant.save(&id).unwrap();
        let restored = session::load(&id);
        session::clear(&id).unwrap();
        let restored = restored.unwrap();
        assert_eq!(restored.headers(), grant.headers());
        assert!(restored.cookies == grant.cookies);
        CoUninitialize();
    }
    // WebView2 的辅助进程可能晚于浏览器主进程释放缓存。只重试本次测试目录的临时占用。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    while let Err(error) = std::fs::remove_dir_all(&dir) {
        use windows::Win32::Foundation::{
            ERROR_DIR_NOT_EMPTY, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, WIN32_ERROR,
        };
        let busy = error.raw_os_error().is_some_and(|code| {
            matches!(
                WIN32_ERROR(code as u32),
                ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_DIR_NOT_EMPTY
            )
        });
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            busy && !left.is_zero(),
            "清理 {} 失败：{error}",
            dir.display()
        );
        std::thread::sleep(left.min(std::time::Duration::from_millis(100)));
    }
    Ok(())
}

fn configure(env: &ICoreWebView2Environment, web: &ICoreWebView2) -> WinResult<Rc<Login>> {
    let login = Rc::<Login>::default();
    let mut token = 0;
    // SAFETY: 仅在当前 STA 注册处理器，处理器随本控制器 Close 解除，不持有控制器强引用。
    unsafe {
        let settings = web.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings
            .cast::<ICoreWebView2Settings3>()?
            .SetAreBrowserAcceleratorKeysEnabled(false)?;
        let privacy = settings.cast::<ICoreWebView2Settings4>()?;
        privacy.SetIsPasswordAutosaveEnabled(false)?;
        privacy.SetIsGeneralAutofillEnabled(false)?;

        let current = login.clone();
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut value = PWSTR::null();
                    let allow = args.Uri(&mut value).is_ok() && navigation(&take_pwstr(value));
                    args.SetCancel(!allow)?;
                    if allow {
                        // 导航可以交错完成。丢弃旧文档的检测和授权，异步回调也须核对导航编号。
                        let mut id = 0;
                        args.NavigationId(&mut id)?;
                        current.navigation.set(id);
                        current.signed_in.set(false);
                        current.completed.set(None);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut value = PWSTR::null();
                    let allow = args.Uri(&mut value).is_ok() && resource(&take_pwstr(value));
                    args.SetCancel(!allow)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.cast::<ICoreWebView2_10>()?
            .add_BasicAuthenticationRequested(
                &BasicAuthenticationRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        web.cast::<ICoreWebView2_14>()?
            .add_ServerCertificateErrorDetected(
                &ServerCertificateErrorDetectedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        web.cast::<ICoreWebView2_18>()?
            .add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        web.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        let refused = env.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!(""))?;
        web.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut value = PWSTR::null();
                    let allow = args.Request().and_then(|r| r.Uri(&mut value)).is_ok()
                        && resource(&take_pwstr(value));
                    if !allow {
                        args.SetResponse(&refused)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    detect_login(web, login.clone())?;
    Ok(login)
}
