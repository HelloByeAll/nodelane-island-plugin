//! 借用窗口控件时，复用媒体线程监听目标进程的可见性和标题变化。
use crate::runtime::wait_handles;
use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{ERROR_TIMEOUT, HANDLE, HWND, WAIT_TIMEOUT},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook},
            WindowsAndMessaging::{
                DispatchMessageW, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE,
                EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
                GA_ROOT, GetAncestor, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
                OBJID_WINDOW, PM_REMOVE, PeekMessageW, QS_ALLINPUT, WINEVENT_OUTOFCONTEXT,
            },
        },
    },
    core::{Error, Owned, Result},
};

thread_local! {
    // OUTOFCONTEXT 在安装钩子的线程分发；每个媒体订阅线程各自合并一次通知。
    static CHANGED: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // SAFETY: 只关心顶层窗口，不因播放进度等子控件高频变化而重读封面。
    if object == OBJID_WINDOW.0
        && child == 0
        && (event == EVENT_OBJECT_DESTROY || unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd)
    {
        CHANGED.set(true);
    }
}

#[derive(Default)]
pub(super) struct Events {
    pid: Option<u32>,
    hooks: Vec<Owned<HWINEVENTHOOK>>,
}

impl Events {
    pub(super) fn bind(&mut self, pid: Option<u32>, soda: bool) -> bool {
        if self.pid == pid {
            return false;
        }
        self.pid = pid;
        self.hooks.clear();
        let Some(pid) = pid.filter(|&pid| pid != 0) else {
            return false;
        };
        for (first, last) in [
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        ] {
            // 汽水回到前台时，旧的展开页动画和提示才可能重新渲染。
            if first == EVENT_SYSTEM_FOREGROUND && !soda {
                continue;
            }
            // SAFETY: 定向订阅，钩子在本线程换会话或退出前由 Owned 释放。
            unsafe {
                let hook = SetWinEventHook(
                    first,
                    last,
                    None,
                    Some(changed),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if !hook.is_invalid() {
                    self.hooks.push(Owned::new(hook));
                }
            }
        }
        !self.hooks.is_empty()
    }

    pub(super) fn wait(&self, handles: &[HANDLE], ms: u32) -> Result<usize> {
        if self.hooks.is_empty() {
            return wait_handles(handles, ms);
        }
        // SAFETY: 句柄归监听线程所有；同时泵送本线程的 WinEvent。
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(Some(handles), ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        match result {
            index if index.0 < handles.len() as u32 => Ok(index.0 as usize),
            // 有未读输入时系统可优先返回消息，即使停止句柄已就绪。零等待复查，防止卸载饥饿。
            index if index.0 == handles.len() as u32 => match wait_handles(handles, 0) {
                Err(e) if e.code() == ERROR_TIMEOUT.to_hresult() => Ok(handles.len()),
                event => event,
            },
            WAIT_TIMEOUT => Err(ERROR_TIMEOUT.into()),
            _ => Err(Error::from_thread()),
        }
    }

    pub(super) fn changed(&self) -> bool {
        let mut msg = MSG::default();
        // SAFETY: 仅分发本线程刚取出的消息；限制每批数量，避免饿死停止事件。
        unsafe {
            for _ in 0..32 {
                if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
        CHANGED.replace(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Event;
    use windows::{
        Win32::UI::{
            Accessibility::NotifyWinEvent,
            WindowsAndMessaging::{CreateWindowExW, DestroyWindow, EVENT_OBJECT_SHOW},
        },
        core::w,
    };

    #[test]
    fn window_changes_wake_a_paused_session_and_stop_still_wins() -> Result<()> {
        let stop = Event::new(true)?;
        let handles = [stop.handle()];
        let mut events = Events::default();
        // SAFETY: 只在本线程的隐藏测试窗上模拟还原事件，不操作桌面播放器。
        unsafe {
            let host = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                Default::default(),
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            assert!(events.bind(Some(std::process::id()), true));
            assert!(!events.bind(Some(std::process::id()), true));
            NotifyWinEvent(EVENT_OBJECT_SHOW, host, OBJID_WINDOW.0, 0);
            let wake = events.wait(&handles, 1000);
            let notified = events.changed();
            NotifyWinEvent(EVENT_OBJECT_HIDE, host, OBJID_WINDOW.0, 0);
            stop.signal();
            let stopped = events.wait(&handles, 1000);
            assert!(!events.bind(None, false));
            DestroyWindow(host)?;
            assert_eq!(wake?, handles.len());
            assert!(notified);
            assert_eq!(stopped?, 0);
            assert_eq!(events.wait(&handles, 0)?, 0);
        }
        Ok(())
    }
}
