//! A single deadline covers all WinRT operations in a query, including artwork reads.

use std::{
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            E_ABORT, E_POINTER, ERROR_TIMEOUT, HANDLE, RPC_E_CHANGED_MODE, S_OK, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        System::{
            Com::{COINIT, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
            Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
        },
    },
    core::{Error, Interface, Result},
};

use crate::callbacks::Callbacks;

// windows-core 0.62 projects a successful null interface as Error::empty() (S_OK).
pub(crate) fn nullable<T>(value: Result<T>) -> Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == S_OK => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn required<T>(value: Result<T>) -> Result<T> {
    nullable(value)?.ok_or_else(|| E_POINTER.into())
}

pub(crate) struct Apartment(PhantomData<Rc<()>>);

impl Apartment {
    pub fn init(model: COINIT) -> Result<Self> {
        // SAFETY: Null is required. Drop balances both S_OK and S_FALSE on this thread.
        unsafe { CoInitializeEx(None, model).ok()? };
        Ok(Self(PhantomData))
    }

    pub fn for_query() -> Result<Option<Self>> {
        match Self::init(COINIT_MULTITHREADED) {
            // A standalone Lua caller may already own an STA.
            Err(e) if e.code() == RPC_E_CHANGED_MODE => Ok(None),
            result => result.map(Some),
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Apartment is thread-bound and owns one successful initialization.
        unsafe { CoUninitialize() };
    }
}

pub(crate) struct Event(OwnedHandle);

impl Event {
    pub fn new(manual: bool) -> Result<Arc<Self>> {
        // SAFETY: Create a private unnamed event and take ownership of the returned handle.
        unsafe {
            let handle = CreateEventW(None, manual, false, None)?;
            Ok(Arc::new(Self(OwnedHandle::from_raw_handle(handle.0))))
        }
    }

    pub fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    pub fn signal(&self) {
        // SAFETY: This event owns a live handle with EVENT_MODIFY_STATE access.
        unsafe { SetEvent(self.handle()) }.expect("private event handle is valid");
    }

    pub fn signaled(&self) -> bool {
        // SAFETY: 句柄由本对象持有；自动重置事件检查成功时会同时消费通知。
        unsafe { WaitForSingleObject(self.handle(), 0) == WAIT_OBJECT_0 }
    }
}

fn timeout() -> Error {
    Error::new(ERROR_TIMEOUT.to_hresult(), "media operation timed out")
}

// When present, put the stop event first so it wins ties.
pub(crate) fn wait_for<const N: usize>(events: [&Event; N], milliseconds: u32) -> Result<usize> {
    wait_handles(&events.map(Event::handle), milliseconds)
}

pub(crate) fn wait_handles(handles: &[HANDLE], milliseconds: u32) -> Result<usize> {
    // SAFETY: All handles remain owned for the entire wait.
    match unsafe { WaitForMultipleObjects(handles, false, milliseconds) } {
        index if index.0 < handles.len() as u32 => Ok(index.0 as usize),
        WAIT_TIMEOUT => Err(timeout()),
        _ => Err(Error::from_thread()),
    }
}

pub(crate) struct Wait<'a> {
    pub callbacks: &'a Callbacks,
    pub stop: Option<&'a Event>,
    deadline: Instant,
}

impl<'a> Wait<'a> {
    pub fn new(callbacks: &'a Callbacks, stop: Option<&'a Event>) -> Self {
        Self {
            callbacks,
            stop,
            deadline: Instant::now() + Duration::from_secs(3),
        }
    }

    pub fn check(&self) -> Result<()> {
        if self.stop.is_some_and(Event::signaled) {
            Err(E_ABORT.into())
        } else if Instant::now() >= self.deadline {
            Err(timeout())
        } else {
            Ok(())
        }
    }

    // The getter supplies the projected completion delegate type, including for operations
    // with progress. windows 0.62 exposes these types only through method signatures.
    pub unsafe fn completion<D: Interface + 'static>(
        &self,
        _type_of_completed: impl FnOnce() -> Result<D>,
        install: impl FnOnce(&D) -> Result<()>,
    ) -> Result<()> {
        let ready = Event::new(false)?;
        // SAFETY: wait_op supplies the actual Completed interface of this WinRT operation.
        let delegate = unsafe { self.callbacks.completion::<D>(ready.clone()) }?;
        install(&delegate)?;
        let remaining = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u32;
        if let Some(stop) = self.stop {
            if wait_for([stop, &ready], remaining)? == 0 {
                return Err(E_ABORT.into());
            }
        } else {
            wait_for([&ready], remaining)?;
        }
        Ok(())
    }
}

// Keep the original projection for GetResults (and thus the operation's real HRESULT).
macro_rules! wait_op {
    ($wait:expr, $operation:expr) => {{
        let wait = $wait;
        wait.check()?;
        let operation = $crate::runtime::required($operation)?;
        if operation.Status()?.0 == 0 {
            // SAFETY: Completed supplies the exact (operation, AsyncStatus) delegate IID
            // for this WinRT async operation. SetCompleted registers that same interface.
            if let Err(error) =
                unsafe { wait.completion(|| operation.Completed(), |d| operation.SetCompleted(d)) }
            {
                let _ = operation.Cancel();
                return Err(error);
            }
        }
        wait.check()?;
        operation.GetResults()
    }};
}
pub(crate) use wait_op;

#[cfg(test)]
mod tests {
    #[test]
    fn retained_completion_is_interruptible_and_safe_after_join() -> windows::core::Result<()> {
        use super::*;
        use crate::media::Manager;
        let _apartment = Apartment::init(COINIT_MULTITHREADED)?;
        for cancel in [true, false] {
            let callbacks = Callbacks::new()?;
            let stop = Event::new(true)?;
            let mut wait = Wait::new(&callbacks, cancel.then_some(&stop));
            if !cancel {
                wait.deadline = Instant::now() + Duration::from_millis(35);
            }
            let mut retained = None;
            let start = Instant::now();
            // SAFETY: Model a provider retaining the actual manager operation's completion
            // interface indefinitely. Only the provider's scheduling is controlled here.
            let result = unsafe {
                wait.completion(
                    || Manager::RequestAsync()?.Completed(),
                    |handler| {
                        retained = Some(handler.clone());
                        if cancel {
                            stop.signal();
                        }
                        Ok(())
                    },
                )
            };
            let expected = if cancel {
                E_ABORT
            } else {
                ERROR_TIMEOUT.to_hresult()
            };
            assert_eq!(result.unwrap_err().code(), expected);
            drop(callbacks);
            assert!(start.elapsed() < Duration::from_secs(1));
            assert!(retained.unwrap().Invoke(None, Default::default()).is_err());
        }
        Ok(())
    }
}
