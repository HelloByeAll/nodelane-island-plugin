//! 纯推送设备：Flight 2 每秒约 70 个心跳，EH925 每约 30 秒才报一次电量，
//! JBL 可能只在插拔充电线时上报。短时轮询会错过通知，因此在实例存活期间持续只读。

use super::*;
use crate::apartment::Event;
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

pub(in crate::usb) fn handles(vid: u16, pid: u16) -> bool {
    matches!(
        (vid, pid),
        (HP_VID, 0x0AC1)
            | (0x260D, 0x2033)
            | (0x0ECB, 0x2088 | 0x208A)
            | (0x1532, 0x0550)
            | (0x3329, 0x4B1E)
    )
}

#[derive(Default)]
struct State {
    level: Option<u8>,
    charging: Option<bool>,
    expires: Option<Instant>,
}

impl State {
    fn receive(&mut self, pid: u16, raw: &[u8]) {
        match (pid, raw) {
            // YS-Tech 主动请求需要切换远程模式。这里只收其它软件触发的完整单帧 PI 属性回复。
            (
                0x0550,
                [
                    2,
                    14,
                    0x50,
                    0x49,
                    8,
                    _,
                    _,
                    _,
                    _,
                    _,
                    4,
                    0,
                    cmd,
                    1,
                    1,
                    value,
                    ..,
                ],
            ) if raw.len() == 64 => match (*cmd, *value) {
                (0x21, pct @ 1..=100) => {
                    self.level = Some(pct);
                    self.charging = None;
                    self.expires = Some(Instant::now() + Duration::from_secs(120));
                }
                (0x2A, state @ 0..=1) if self.level.is_some() => self.charging = Some(state == 1),
                _ => {}
            },
            // Xbox 版 USB-C 的 PID 只有推算依据，不能主动发包或猜测接电状态。
            (0x4B1E, _) => {
                if let Some(pct) = headsets::maxwell_level(raw) {
                    self.level = Some(pct);
                    self.expires = Some(Instant::now() + Duration::from_secs(120));
                }
            }
            (0x0AC1, [0xFB, 0x13, 0, pct @ 0..=100, ..] | [0x51, 2, pct @ 0..=100, ..])
                if raw.len() == 64 =>
            {
                self.level = Some(*pct);
                self.expires = Some(Instant::now() + Duration::from_secs(120));
            }
            (0x0AC1, [0xFB, 9, flag @ 0..=1, ..]) if raw.len() == 64 => {
                self.charging = Some(*flag == 1);
                // 充电事件没有百分比，不能延长上一次电量的有效期。
            }
            (0x0AC1, [0xFB, 10, 0, ..]) if raw.len() == 64 => *self = Self::default(),
            (0x2033, [2, 0x12, 1, 0, pct @ 1..=100, ..]) if raw.len() == 64 => {
                self.level = Some(*pct);
                self.expires = Some(Instant::now() + Duration::from_secs(90));
            }
            (0x2088 | 0x208A, [8, pct @ 1..=100, ..]) => self.level = Some(*pct),
            (0x2088 | 0x208A, [9, 0, ..]) => *self = Self::default(),
            _ => {}
        }
    }

    fn sample(&self) -> Option<(u8, Option<bool>)> {
        if self.expires.is_some_and(|end| Instant::now() >= end) {
            return None;
        }
        Some((self.level?, self.charging))
    }
}

struct Listener {
    path: String,
    stop: Event,
    worker: Option<JoinHandle<()>>,
    state: Arc<Mutex<State>>,
}

impl Listener {
    fn start(col: &Collection) -> Option<Self> {
        let stop = Event::new().ok()?;
        let state = Arc::new(Mutex::new(State::default()));
        let target = state.clone();
        let cancel = stop.clone();
        let channel = col.clone();
        let worker = thread::Builder::new()
            .name("island-headset".into())
            .spawn(move || {
                let Some(mut handle) = channel.open_read_only() else {
                    return;
                };
                loop {
                    // 每次读取独立限时，实例回收时通过同一个停止事件取消 OVERLAPPED。
                    let now = Instant::now();
                    let batch = Batch {
                        stop: cancel.clone(),
                        deadline: now + Duration::from_secs(1),
                    };
                    if let Some(raw) = handle.read_raw(&batch, Duration::from_millis(250)) {
                        if raw.first() != Some(&0x45)
                            && let Ok(mut state) = target.lock()
                        {
                            state.receive(channel.pid, &raw);
                        }
                    } else if batch.stopped() || now.elapsed() < Duration::from_millis(100) {
                        // 拔出或驱动立即失败时退出，下一轮按新路径重新打开。
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self {
            path: col.path.clone(),
            stop,
            worker: Some(worker),
            state,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.stop.signal();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn query(receiver: &UsbReceiver, activity: &mut ActivityTracker) -> Option<UsbReading> {
    let entry =
        activity.state_mut::<Option<Listener>>(&format!("{}#audio_push", receiver.instance));
    let channel = match receiver.pid {
        0x0550 => unique_collection(receiver, 0xFF00, 1).filter(|c| {
            (c.input_len, c.output_len) == (64, 64)
                && byte_report_len(c, HidP_Input, 2) == Some(64)
                && byte_report_len(c, HidP_Output, 2) == Some(64)
        }),
        0x4B1E => unique_collection(receiver, 0xFF13, 1).filter(|c| {
            c.product
                .trim()
                .eq_ignore_ascii_case("Audeze Maxwell Headset")
                && c.input_len == 62
                && byte_report_len(c, HidP_Input, 7) == Some(62)
        }),
        0x0AC1 => unique_collection(receiver, 0xFF90, 0xFF00)
            .filter(|c| c.input_len == 64 && (c.supports_input(0xFB) || c.supports_input(0x51))),
        0x2033 => unique_collection(receiver, 0x008C, 1).filter(|c| {
            c.interface == Some(3)
                && c.input_len == 64
                && byte_report_len(c, HidP_Input, 2) == Some(64)
        }),
        0x2088 | 0x208A => unique_collection(receiver, 0xFF13, 1)
            .filter(|c| (2..=4096).contains(&c.input_len) && c.supports_input(8)),
        _ => return None,
    };
    let Some(col) = channel else {
        *entry = None;
        return None;
    };
    if entry
        .as_ref()
        .is_none_or(|l| l.path != col.path || l.worker.as_ref().is_none_or(JoinHandle::is_finished))
    {
        *entry = None;
        *entry = Some(Listener::start(col)?);
    }
    let (level, charging) = entry.as_ref()?.state.lock().ok()?.sample()?;
    let name = match receiver.pid {
        0x0AC1 => "HyperX Cloud Flight 2 Wireless",
        0x2033 => "达尔优 EH925 Ultra",
        0x2088 => "JBL Quantum 910 Wireless",
        0x0550 => "Razer Barracuda X (2022)",
        0x4B1E => "Audeze Maxwell (Xbox)",
        _ => "JBL Quantum TWS",
    };
    Some(build_reading(
        receiver,
        name,
        Kind::Headphones,
        Some(level),
        charging,
        false,
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flight2_heartbeats_and_power_events_never_restore_old_level() {
        let mut s = State::default();
        let push = |s: &mut State, data: &[u8]| s.receive(0x0AC1, &report_with_prefix::<64>(data));
        push(&mut s, &[0xFB, 9, 1]);
        push(&mut s, &[0x51, 2, 81]);
        assert_eq!(s.sample(), Some((81, Some(true))));
        push(&mut s, &[0x45, 2, 100]);
        assert_eq!(s.sample(), Some((81, Some(true))));
        push(&mut s, &[0xFB, 0x13, 0, 73]);
        push(&mut s, &[0xFB, 0x0A, 0]);
        push(&mut s, &[0xFB, 0x0A, 1]);
        assert_eq!(s.sample(), None);
        push(&mut s, &[0xFB, 0x13, 0, 69]);
        assert_eq!(s.sample(), Some((69, None)));
        s.expires = Some(Instant::now());
        push(&mut s, &[0xFB, 9, 1]);
        assert_eq!(s.sample(), None);
    }

    #[test]
    fn ys_tech_requires_a_complete_battery_reply() {
        let mut s = State::default();
        let mut raw =
            report_with_prefix::<64>(&[2, 14, 0x50, 0x49, 8, 0, 0, 0, 0, 0, 4, 0, 0x21, 1, 1, 72]);
        for (offset, value) in [(1, 15), (3, 0x41), (10, 3), (12, 0x2A), (15, 0), (15, 101)] {
            let mut bad = raw;
            bad[offset] = value;
            s.receive(0x0550, &bad);
            assert_eq!(s.sample(), None);
        }
        s.receive(0x0550, &raw);
        assert_eq!(s.sample(), Some((72, None)));
        raw[12] = 0x2A;
        raw[15] = 1;
        s.receive(0x0550, &raw);
        assert_eq!(s.sample(), Some((72, Some(true))));
    }

    #[test]
    fn invalidating_receiver_stops_and_joins_listener() {
        let mut activity = ActivityTracker::default();
        let stop = Event::new().unwrap();
        let batch = Batch {
            stop: stop.clone(),
            deadline: Instant::now() + Duration::from_secs(2),
        };
        let state = Arc::new(Mutex::new(State::default()));
        let copy = state.clone();
        let worker = thread::spawn(move || {
            let _ = batch.sleep(Duration::from_secs(1));
            copy.lock().unwrap().charging = Some(batch.stopped());
        });
        *activity.state_mut::<Option<Listener>>("unit#audio_push") = Some(Listener {
            path: "unit".into(),
            stop,
            worker: Some(worker),
            state: state.clone(),
        });
        activity.invalidate_instance("unit");
        assert_eq!(state.lock().unwrap().charging, Some(true));
    }

    #[test]
    fn dareu_and_jbl_ignore_heartbeat_mute_truncation_and_placeholders() {
        let mut s = State::default();
        for prefix in [[2, 0x10, 1, 0, 1], [2, 0x12, 1, 0, 0], [2, 0x12, 2, 0, 60]] {
            s.receive(0x2033, &report_with_prefix::<64>(&prefix));
            assert_eq!(s.sample(), None);
        }
        let r = report_with_prefix::<64>(&[2, 0x12, 1, 0, 28]);
        s.receive(0x2033, &r[..63]);
        assert_eq!(s.sample(), None);
        s.receive(0x2033, &r);
        assert_eq!(s.sample(), Some((28, None)));
        s.receive(0x2033, &r);
        s.expires = Some(Instant::now());
        assert_eq!(s.sample(), None);
        let mut s = State::default();
        for r in [[0x2F, 1], [8, 0], [8, 101], [9, 1]] {
            s.receive(0x208A, &r);
            assert_eq!(s.sample(), None);
        }
        s.receive(0x208A, &[8, 57]);
        assert_eq!(s.sample(), Some((57, None)));
        s.receive(0x2088, &[8, 61]);
        s.receive(0x2088, &[9, 0]);
        assert_eq!(s.sample(), None);
    }
}
