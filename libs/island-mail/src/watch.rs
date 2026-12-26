//! 收信监视线程：保持 IMAP INBOX 的 IDLE 连接，有新信或超时兜底时唤醒插件重新同步。
use crate::{
    inbox::{self, Account},
    lua::Post,
    tls,
};
use imap::{extensions::idle::WaitOutcome, types::UnsolicitedResponse};
use std::{
    io, ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const RETRY: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(300),
];

pub struct Watcher {
    stop: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn start(account: Account, timeout: Duration, post: Post, plugin: u64) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let changed = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_changed = changed.clone();
        let thread = thread::Builder::new()
            .name("island-mail-watch".into())
            .spawn(move || run(account, timeout, thread_stop, thread_changed, post, plugin))?;
        Ok(Self {
            stop,
            changed,
            thread: Some(thread),
        })
    }

    pub fn poll(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }

    pub fn close(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // 退避和等待网络操作共用同一线程。先置位再唤醒，先于 park 到达的令牌也有效。
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

enum Flow {
    Stopped,
    NoIdle,
}

fn signal(changed: &AtomicBool, post: Post, plugin: u64) {
    if !changed.swap(true, Ordering::AcqRel) {
        // 事件只唤醒插件；邮箱是否变化由下一次同步确认。
        post(plugin, c"island.mail.ready".as_ptr(), ptr::null(), 0);
    }
}

fn run(
    account: Account,
    timeout: Duration,
    stop: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    post: Post,
    plugin: u64,
) {
    let budget = tls::Budget::new(&stop);
    let mut failures = 0usize;
    let mut first = true;
    while !stop.load(Ordering::Relaxed) {
        match watch_once(
            &account, timeout, &budget, &stop, &changed, post, plugin, first,
        ) {
            Ok(Flow::Stopped) | Ok(Flow::NoIdle) => return,
            Err(reason) => {
                first = false;
                if matches!(reason, "auth" | "invalid" | "secret") {
                    return;
                }
                let wait = RETRY[failures.min(RETRY.len() - 1)];
                failures = failures.saturating_add(1);
                wait_retry(wait, &stop, thread::park_timeout);
            }
        }
    }
}

fn wait_retry(wait: Duration, stop: &AtomicBool, mut park: impl FnMut(Duration)) {
    let until = Instant::now() + wait;
    // 仅虚假唤醒才重新等待剩余时间，不能提前重连或从头开始退避。
    while !stop.load(Ordering::Acquire) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        park(left);
    }
}

fn is_new_mail(response: UnsolicitedResponse) -> bool {
    matches!(
        response,
        UnsolicitedResponse::Exists(_) | UnsolicitedResponse::Recent(_)
    )
}

#[allow(clippy::too_many_arguments)]
fn watch_once(
    account: &Account,
    timeout: Duration,
    budget: &tls::Budget<'_>,
    stop: &AtomicBool,
    changed: &AtomicBool,
    post: Post,
    plugin: u64,
    first: bool,
) -> Result<Flow, &'static str> {
    let _runtime = tls::Runtime::start().map_err(|_| "unavailable")?;
    budget.reset(timeout);
    let stream = tls::IdleStream(
        tls::Socket::connect(&account.host, account.port, budget)?,
        timeout,
    );
    let mut session = inbox::login(stream, account.clone())?;
    let idle = session
        .capabilities()
        .map_err(|error| inbox::error(error, "protocol"))?
        .has_str("IDLE");
    if !idle {
        return Ok(Flow::NoIdle);
    }
    session
        .examine("INBOX")
        .map_err(|error| inbox::error(error, "mailbox"))?;
    // 断线期间到达的邮件由这次唤醒触发主连接从 UID 水位补齐。
    if !first {
        signal(changed, post, plugin);
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(Flow::Stopped);
        }
        budget.reset(timeout);
        let outcome = session
            .idle()
            .timeout(IDLE_TIMEOUT)
            .keepalive(false)
            .wait_while(|response| !is_new_mail(response))
            .map_err(|error| inbox::error(error, "network"))?;
        if stop.load(Ordering::Relaxed) {
            return Ok(Flow::Stopped);
        }
        match outcome {
            WaitOutcome::MailboxChanged => signal(changed, post, plugin),
            WaitOutcome::TimedOut => {
                budget.reset(timeout);
                session
                    .noop()
                    .map_err(|error| inbox::error(error, "network"))?;
                // 有些服务器（QQ、163 的只读会话）在 IDLE 中不推送；每轮 NOOP 后主动刷新收件箱。
                signal(changed, post, plugin);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_parks_until_deadline_and_close_wakes_it() {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ready, delays) = std::sync::mpsc::channel();
        let (done, finished) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut first = true;
            wait_retry(RETRY[0], &flag, |delay| {
                if first {
                    // 模拟一次虚假唤醒。
                    first = false;
                    return;
                }
                ready.send(delay).unwrap();
                thread::park_timeout(delay);
            });
            done.send(()).unwrap();
        });
        let watcher = Watcher {
            stop,
            changed: Arc::default(),
            thread: Some(worker),
        };
        let delay = delays.recv().unwrap();
        let closer = thread::spawn(move || watcher.close());
        finished.recv_timeout(Duration::from_secs(2)).unwrap();
        closer.join().unwrap();
        assert!(delay > Duration::from_secs(4));
    }

    #[test]
    fn exits_idle_only_for_mailbox_size_changes() {
        assert!(is_new_mail(UnsolicitedResponse::Exists(1)));
        assert!(is_new_mail(UnsolicitedResponse::Recent(1)));
        assert!(!is_new_mail(UnsolicitedResponse::Ok {
            code: None,
            information: None,
        }));
    }
}
