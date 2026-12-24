//! 共用 UIA 遍历、预算和订阅；应用控件规则见 adapters。
use super::{
    Mailbox, Source,
    adapters::{Adapter, Button, Enabled, Visit, browser},
    intersection,
    watch::{Controls, observe_native_tabs},
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc, Mutex, Weak,
        mpsc::{Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::*,
            Threading::{CreateEventW, INFINITE, SetEvent},
        },
        UI::Accessibility::*,
    },
    core::{AgileReference, Interface, Ref, Result, implement, interface},
};

use std::mem::ManuallyDrop;
use windows::Win32::System::Variant::VARIANT;
// SAFETY: 与 IUIAutomationPropertyChangedEventHandler 的 IID 和 ABI 一致。windows 0.62.2
// 生成的回调会析构按值传入的 [in] VARIANT，导致 UIA 再次释放边界 SAFEARRAY。
// ManuallyDrop 只去除析构，内存布局不变，参数仍由 UIA 持有。
#[interface("40cd37d4-c756-4b0c-8c6f-bddfeeb13b50")]
unsafe trait BorrowedPropertyHandler: windows::core::IUnknown {
    fn changed(
        &self,
        sender: Ref<IUIAutomationElement>,
        id: UIA_PROPERTY_ID,
        value: ManuallyDrop<VARIANT>,
    ) -> Result<()>;
}

#[implement(
    IUIAutomationStructureChangedEventHandler,
    BorrowedPropertyHandler,
    Agile = false
)]
struct Changed(Weak<SyncSender<()>>);

impl Changed {
    fn wake(&self) -> Result<()> {
        if let Some(tx) = self.0.upgrade() {
            let _ = tx.try_send(());
        }
        Ok(())
    }
}

impl IUIAutomationStructureChangedEventHandler_Impl for Changed_Impl {
    fn HandleStructureChangedEvent(
        &self,
        _: Ref<IUIAutomationElement>,
        _: StructureChangeType,
        _: *const SAFEARRAY,
    ) -> Result<()> {
        self.wake()
    }
}

impl BorrowedPropertyHandler_Impl for Changed_Impl {
    // SAFETY: UIA 在调用期间借出参数，通知只投递信号，不访问或保存参数。
    unsafe fn changed(
        &self,
        _: Ref<IUIAutomationElement>,
        _: UIA_PROPERTY_ID,
        _: ManuallyDrop<VARIANT>,
    ) -> Result<()> {
        self.wake()
    }
}

struct Scan<'a> {
    walker: &'a IUIAutomationTreeWalker,
    cache: &'a IUIAutomationCacheRequest,
    window: RECT,
    band: RECT,
    remaining: usize,
    deadline: Instant,
    roots: Vec<IUIAutomationElement>,
    controls: Controls,
}

impl Scan<'_> {
    fn button(
        &mut self,
        node: &IUIAutomationElement,
        bounds: RECT,
        tab: Option<RECT>,
        class: &str,
    ) {
        let Some(kind) = self.controls.adapter.button(self.band, bounds, tab) else {
            return;
        };
        // SAFETY: 只在当前 MTA 查询候选按钮。Chrome 的标签关闭键常有类名但没有 ID。
        let matched = kind.identify(class).or_else(|| {
            [
                IUIAutomationElement::CurrentAutomationId,
                IUIAutomationElement::CurrentName,
            ]
            .into_iter()
            .find_map(|get| kind.identify(&unsafe { get(node) }.ok()?.to_string()))
        });
        match matched {
            Some(Button::Caption) => {
                self.controls.caption = self.controls.with_caption(Some(bounds))
            }
            Some(Button::TabClose | Button::NewTab) => self.controls.regions.push(bounds),
            None => {}
        }
    }

    fn children(&mut self, parent: &IUIAutomationElement, depth: u8, tab: Option<RECT>) {
        if depth == 0 {
            return;
        }
        let mut previous: Option<IUIAutomationElement> = None;
        // SAFETY: 逐个读取当前 MTA 的元素，不跨线程保存 UIA 对象。
        unsafe {
            while self.remaining > 0 && Instant::now() < self.deadline {
                if self.controls.adapter == Adapter::Windows && self.controls.caption.is_some() {
                    break;
                }
                self.remaining -= 1;
                let next = if let Some(prev) = &previous {
                    self.walker
                        .GetNextSiblingElementBuildCache(prev, self.cache)
                } else {
                    self.walker
                        .GetFirstChildElementBuildCache(parent, self.cache)
                };
                let Ok(node) = next else {
                    break;
                };
                let node = &*previous.insert(node);
                let (Ok(kind), Ok(bounds)) =
                    (node.CachedControlType(), node.CachedBoundingRectangle())
                else {
                    continue;
                };
                if node.CachedIsOffscreen().is_ok_and(|v| v.as_bool())
                    || (bounds != RECT::default() && intersection(self.band, bounds).is_none())
                {
                    continue;
                }
                let class = node.CachedClassName().unwrap_or_default().to_string();
                match self
                    .controls
                    .adapter
                    .visit(kind, &class, bounds, self.controls.caption)
                {
                    Visit::Skip => {}
                    Visit::Children => self.children(node, depth - 1, tab),
                    Visit::TabItem if bounds != RECT::default() => {
                        self.children(node, depth - 1, Some(bounds));
                    }
                    Visit::TabItem => {}
                    Visit::Button => self.button(node, bounds, tab, &class),
                    Visit::Watch => {
                        // Edge 在外层标签栏下还有嵌套 Tab，只订阅最外层。
                        if self.roots.is_empty() {
                            self.roots.push(node.clone());
                        }
                        self.children(node, depth - 1, tab);
                    }
                    Visit::Caption => self.controls.caption = intersection(self.window, bounds),
                    action @ (Visit::Region | Visit::Toolbar) => {
                        // 顶部范围只用于剪枝。高 DPI 下功能区可能超出扫描带，保留整个可见矩形。
                        if let Some(r) = intersection(self.window, bounds) {
                            self.controls.regions.push(r);
                            if matches!(action, Visit::Toolbar) {
                                self.roots.push(node.clone());
                            }
                        }
                    }
                }
            }
        }
    }
}

// 标签栏常在增删动画开始时就发完通知。等静默后读最终坐标；连续变更时先采样，
// 返回 true 表示刚消费的通知仍需一次收尾，避免停在动画中途。
pub(super) fn settle_tabs(rx: &Receiver<()>, quiet: Duration, current: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + 2 * quiet;
    while rx.recv_timeout(quiet).is_ok() && current() {
        if Instant::now() >= deadline {
            return true;
        }
    }
    false
}

// UIA 退订后仍可能有在途回调。只把标准 COM 代理交给 MTA，关闭私有 STA 并等待
// 它退出后，迟到的回调和最终 Release 都不能再进入即将卸载的 DLL。
fn with_handler(
    wake: Weak<SyncSender<()>>,
    run: impl FnOnce(IUIAutomationStructureChangedEventHandler) -> Result<()>,
) -> Result<()> {
    struct Exit<'a>(&'a OwnedHandle);
    impl Drop for Exit<'_> {
        fn drop(&mut self) {
            // SAFETY: 事件由外层持有至作用域内线程全部退出。
            unsafe {
                let _ = SetEvent(HANDLE(self.0.as_raw_handle()));
            }
        }
    }
    // SAFETY: 新建未命名手动复位事件，仅 OwnedHandle 持有关闭权。
    let exit = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0) };
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let event = &exit;
        std::thread::Builder::new()
            .name("Island UIA callbacks".into())
            .spawn_scoped(scope, move || {
                // SAFETY: 此线程独占 STA，标准封送将调用交由 COM 等待泵派发。
                unsafe {
                    if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                        return;
                    }
                    let handler: IUIAutomationStructureChangedEventHandler = Changed(wake).into();
                    if send.send(AgileReference::new(&handler)).is_ok() {
                        let flags = COWAIT_DISPATCH_CALLS | COWAIT_DISPATCH_WINDOW_MESSAGES;
                        let _ = CoWaitForMultipleHandles(
                            flags.0 as u32,
                            INFINITE,
                            &[HANDLE(event.as_raw_handle())],
                        );
                    }
                    let _ = CoDisconnectObject(&handler, None);
                    drop(handler);
                    CoUninitialize();
                }
            })
            .map_err(|_| windows::core::Error::from(E_FAIL))?;
        let _exit = Exit(&exit);
        let proxy = recv
            .recv()
            .map_err(|_| windows::core::Error::from(E_FAIL))??;
        run(proxy.resolve()?)
    })
}

pub(super) fn watch(
    mailbox: Arc<Mutex<Mailbox>>,
    wake: Weak<SyncSender<()>>,
    rx: Receiver<()>,
    enabled: Enabled,
    notify: impl Fn() -> bool,
) -> Result<()> {
    with_handler(wake, |structure| {
        scan_windows(mailbox, rx, enabled, notify, structure)
    })
}

fn scan_windows(
    mailbox: Arc<Mutex<Mailbox>>,
    rx: Receiver<()>,
    enabled: Enabled,
    notify: impl Fn() -> bool,
    structure: IUIAutomationStructureChangedEventHandler,
) -> Result<()> {
    // SAFETY: 订阅与释放均在此 MTA 内完成；回调只唤醒容量为一的通道。
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        uia.SetConnectionTimeout(300)?;
        uia.SetTransactionTimeout(200)?;
        let walker = uia.RawViewWalker()?;
        let cache = uia.CreateCacheRequest()?;
        for id in [
            UIA_ControlTypePropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_ClassNamePropertyId,
        ] {
            cache.AddProperty(id)?;
        }
        let property: IUIAutomationPropertyChangedEventHandler = structure.cast()?;
        let remove = |roots: &[IUIAutomationElement]| {
            for root in roots {
                let _ = uia.RemoveStructureChangedEventHandler(root, &structure);
                let _ = uia.RemovePropertyChangedEventHandler(root, &property);
            }
        };
        struct Subscription {
            owner: (usize, u32),
            adapter: Adapter,
            roots: Vec<IUIAutomationElement>,
        }
        let mut subscribed: Vec<Subscription> = Vec::new();
        let state = || mailbox.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = false;
        let mut retry = Vec::new();
        while pending || rx.recv().is_ok() {
            // 合并窗口和控件事件。窗口集合没变时不打断已在进行的扫描。
            let current = || !state().requested;
            let busy = current() && settle_tabs(&rx, Duration::from_millis(230), current);
            if !current() {
                // 窗口移动期间合并一小批事件，停用时通道断开可立即退出。
                let deadline = Instant::now() + Duration::from_millis(100);
                while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                    if rx.recv_timeout(remaining).is_err() {
                        break;
                    }
                }
            }
            let (generation, sources, controls_only) = {
                let mut state = state();
                if std::mem::take(&mut state.settle) {
                    state.recheck(&notify);
                }
                (
                    state.generation,
                    state.sources.clone(),
                    !std::mem::take(&mut state.requested),
                )
            };
            let previous = std::mem::take(&mut retry);
            subscribed.retain(|sub| {
                if sources.iter().any(|s| (s.hwnd, s.pid) == sub.owner) {
                    return true;
                }
                remove(&sub.roots);
                false
            });
            for source in sources {
                let owner = (source.hwnd, source.pid);
                let slot = subscribed.iter().position(|s| s.owner == owner);
                if controls_only && slot.is_none() && !previous.contains(&owner) {
                    continue;
                }
                if !state().current(generation, source) {
                    continue;
                }
                if Source::lookup(source.hwnd) != Some(source) {
                    state().recheck(&notify);
                    continue;
                }
                // 同一窗口复查时复用已核实的进程身份。
                let adapter =
                    slot.map_or_else(|| source.adapter(enabled), |i| subscribed[i].adapter);
                if adapter == Adapter::Windows && source.caption.is_some() {
                    continue;
                }
                // 新窗口的 UIA 树可能尚未建好，首次拿不到订阅根也要在静默后补查一次。
                if !controls_only && adapter != Adapter::Windows {
                    retry.push(owner);
                }
                let mut band = source.window;
                band.bottom = band.bottom.min(band.top.saturating_add(256));
                if adapter == Adapter::Windows {
                    band.left = band.left.max(band.right.saturating_sub(256));
                }
                let mut scan = Scan {
                    walker: &walker,
                    cache: &cache,
                    band,
                    window: source.window,
                    remaining: 384,
                    deadline: Instant::now() + Duration::from_millis(500),
                    roots: Vec::new(),
                    controls: Controls {
                        adapter,
                        ..Default::default()
                    },
                };
                let hwnd = HWND(source.hwnd as *mut _);
                if let Ok(root) = uia.ElementFromHandle(hwnd) {
                    scan.children(&root, 12, None);
                } else if adapter == Adapter::Wps
                    || slot.is_some_and(|i| !subscribed[i].roots.is_empty())
                {
                    // UIA 临时不可用时保留已有控件树；无树的窗口仍可查询系统标题栏。
                    continue;
                }
                // 可能只扫到标签栏外的「新建标签页」。扫描中断时不能据此撤销旧订阅和快照。
                if adapter != Adapter::Windows
                    && (scan.controls.regions.is_empty()
                        || (slot.is_some() && scan.roots.is_empty()))
                    && (scan.remaining == 0 || Instant::now() >= scan.deadline)
                {
                    continue;
                }
                if !state().current(generation, source) {
                    continue;
                }
                // 有真实标签控件时始终优先使用 UIA；无树时空 roots 表示监听原生窗口事件。
                let fallback = adapter == Adapter::Browser
                    && scan.roots.is_empty()
                    && scan.controls.regions.is_empty();
                let title = if source.caption.is_none() || fallback {
                    source.title_bar(&mut scan.controls)
                } else {
                    Ok(None)
                };
                let native = fallback && title != Ok(None);
                if native {
                    let row = title
                        .ok()
                        .flatten()
                        .and_then(|r| browser::native_row(hwnd, source.window, r));
                    if let Some(regions) = row {
                        scan.controls.regions = regions;
                    } else {
                        // 新标签加载时窗口可能短暂繁忙。静默后最多补查一次，不按定时器轮询。
                        if controls_only && previous.is_empty() {
                            retry.push(owner);
                            continue;
                        }
                        if slot.is_some() {
                            continue;
                        }
                    }
                }
                let same = slot.is_some_and(|i| {
                    let old = &subscribed[i].roots;
                    old.is_empty() == native
                        && old.len() == scan.roots.len()
                        && old
                            .iter()
                            .zip(&scan.roots)
                            .all(|(a, b)| uia.CompareElements(a, b).is_ok_and(|v| v.as_bool()))
                });
                if !same {
                    if let Some(i) = slot {
                        remove(&subscribed.swap_remove(i).roots);
                    }
                    // WPS 标签和功能区不在同一子树，分别监听，避免订阅整个文档。
                    scan.roots.retain(|strip| {
                        let changes = uia.AddStructureChangedEventHandler(
                            strip,
                            TreeScope_Subtree,
                            None,
                            &structure,
                        );
                        // 部分标签栏增删时不报结构变化，后台新增甚至只报启用变化。
                        let fields = [
                            UIA_BoundingRectanglePropertyId,
                            UIA_IsOffscreenPropertyId,
                            UIA_SelectionItemIsSelectedPropertyId,
                            UIA_IsEnabledPropertyId,
                        ];
                        let properties = uia.AddPropertyChangedEventHandlerNativeArray(
                            strip,
                            TreeScope_Subtree,
                            None,
                            &property,
                            if adapter == Adapter::Browser {
                                &fields
                            } else {
                                &fields[..2]
                            },
                        );
                        changes.is_ok() || properties.is_ok()
                    });
                    if native || !scan.roots.is_empty() {
                        subscribed.push(Subscription {
                            owner,
                            adapter,
                            roots: scan.roots,
                        });
                    }
                }
                if Source::lookup(source.hwnd) == Some(source) {
                    state().publish(generation, source, scan.controls, &notify);
                } else {
                    state().recheck(&notify);
                }
            }
            observe_native_tabs(
                subscribed
                    .iter()
                    .filter(|sub| sub.roots.is_empty())
                    .map(|sub| sub.owner.0),
            );
            // 容量一的通道可能把标签通知并入窗口请求。换代后统一复核一次，
            // 也覆盖首次扫描到订阅之间的空档；同代换了元素身份也不重复触发。
            pending = !retry.is_empty() || (!subscribed.is_empty() && busy);
        }
        for sub in subscribed {
            remove(&sub.roots);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_uia_proxy_cannot_call_the_observer_after_shutdown() -> Result<()> {
        // SAFETY: 测试独占此 MTA 初始化，代理在退出 COM 前释放。
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let tx = Arc::new(tx);
            let mut stale = None;
            with_handler(Arc::downgrade(&tx), |handler| {
                let property: IUIAutomationPropertyChangedEventHandler = handler.cast()?;
                property.HandlePropertyChangedEvent(
                    None,
                    UIA_IsEnabledPropertyId,
                    &VARIANT::default(),
                )?;
                rx.recv_timeout(Duration::from_secs(2)).unwrap();
                stale = Some(property);
                Ok(())
            })?;
            assert!(
                stale
                    .unwrap()
                    .HandlePropertyChangedEvent(None, UIA_IsEnabledPropertyId, &VARIANT::default())
                    .is_err()
            );
            CoUninitialize();
        }
        Ok(())
    }
}
