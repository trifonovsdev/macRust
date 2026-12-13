//! A short-lived application frame scheduler for the Finder client and
//! its Genie overlay. At most one normal frame message waits per run;
//! the UI thread still owns the model, HWNDs, paint and GDI resources.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use macrust_ui::genie::cover_frame_interval;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
    SYNCHRONIZATION_SYNCHRONIZE, SetEvent, SetWaitableTimer, TIMER_MODIFY_STATE,
    WaitForMultipleObjects,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::PCWSTR;

use super::super::util::{hwnd_from_isize, hwnd_to_isize};

pub(super) const MESSAGE: u32 = WM_APP + 13;
static SERIAL: AtomicUsize = AtomicUsize::new(1);

struct Signal(HANDLE);

// NT kernel timer and event handles can be waited on or signaled by any
// thread of this process. Their Arc keeps them valid until the waiter exits.
unsafe impl Send for Signal {}
unsafe impl Sync for Signal {}

impl Drop for Signal {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub(super) struct Timing {
    pub every: Duration,
    first_tick: Instant,
}

impl Timing {
    pub fn read() -> Self {
        Self::cover(false)
    }

    pub fn cover(large: bool) -> Self {
        let mut info = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        let has_clock = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.is_ok();
        let hz = if has_clock && info.rateRefresh.uiDenominator != 0 {
            f64::from(info.rateRefresh.uiNumerator) / f64::from(info.rateRefresh.uiDenominator)
        } else {
            60.0
        };
        let every = cover_frame_interval(hz, large);
        let mut frequency = 0i64;
        let mut qpc = 0i64;
        let has_qpc = unsafe {
            QueryPerformanceFrequency(&mut frequency).is_ok()
                && QueryPerformanceCounter(&mut qpc).is_ok()
        };
        let start = Instant::now();
        let vblank = info.qpcVBlank as i64;
        let delay = if has_clock && has_qpc && frequency > 0 && vblank > 0 && qpc >= vblank {
            let period = (frequency as f64 * every.as_secs_f64()).round().max(1.0) as i64;
            // Start the large software frame a little earlier; the frame
            // cap still divides the actual compositor refresh rate.
            let lead = if large { frequency / 125 } else { frequency / 250 };
            let ticks = (period - (qpc - vblank).rem_euclid(period) - lead).rem_euclid(period);
            Duration::from_secs_f64(ticks as f64 / frequency as f64)
        } else {
            every
        };
        Self {
            every,
            first_tick: start + delay,
        }
    }
}

pub(super) struct Pacer {
    pub id: usize,
    stop: Arc<Signal>,
    queued: Arc<AtomicBool>,
}

pub(super) struct FrameAck(Arc<AtomicBool>);

impl Drop for FrameAck {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Pacer {
    pub fn start(hwnd: HWND, timing: Timing) -> Option<Self> {
        let stop = Arc::new(Signal(
            unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?,
        ));
        let access = (SYNCHRONIZATION_SYNCHRONIZE | TIMER_MODIFY_STATE).0;
        let timer = Arc::new(Signal(
            unsafe {
                CreateWaitableTimerExW(
                    None,
                    PCWSTR::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    access,
                )
                .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, access))
            }
            .ok()?,
        ));
        let queued = Arc::new(AtomicBool::new(false));
        let id = SERIAL.fetch_add(1, Ordering::Relaxed);
        let (waiter, pending, h) = (stop.clone(), queued.clone(), hwnd_to_isize(hwnd));
        std::thread::Builder::new()
            .name("finder-animation-pacer".into())
            .spawn(move || {
                let hwnd = hwnd_from_isize(h);
                let mut next = timing.first_tick;
                let mut queued_at = None::<Instant>;
                loop {
                    let at = Instant::now();
                    // Jump across any expired deadlines instead of replaying a
                    // burst of old frames (including after a system resume).
                    let missed =
                        at.saturating_duration_since(next).as_nanos() / timing.every.as_nanos();
                    if missed > 30 {
                        next = at;
                    } else if missed > 0 {
                        next += timing.every * missed as u32;
                    }
                    let delay = next.saturating_duration_since(at);
                    let due = -(delay.as_nanos().div_ceil(100).max(1) as i64);
                    let ok =
                        unsafe { SetWaitableTimer(timer.0, &due, 0, None, None, false) }.is_ok();
                    let result = if ok {
                        unsafe { WaitForMultipleObjects(&[waiter.0, timer.0], false, INFINITE).0 }
                    } else {
                        u32::MAX
                    };
                    if result == WAIT_OBJECT_0.0 {
                        break;
                    }
                    if result != WAIT_OBJECT_0.0 + 1 {
                        unsafe {
                            let _ = PostMessageW(Some(hwnd), MESSAGE, WPARAM(id), LPARAM(1));
                        }
                        break;
                    }
                    if pending.swap(true, Ordering::AcqRel) {
                        // A modal/re-entrant dispatch can discard a frame
                        // before the UI borrows its model. Abort the run
                        // once instead of waiting forever for its ack.
                        if queued_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(280)) {
                            unsafe { let _ = PostMessageW(Some(hwnd), MESSAGE, WPARAM(id), LPARAM(1)); }
                            break;
                        }
                    } else {
                        if unsafe { PostMessageW(Some(hwnd), MESSAGE, WPARAM(id), LPARAM(0)) }.is_err() {
                            break;
                        }
                        queued_at = Some(Instant::now());
                    }
                    next += timing.every;
                }
            })
            .ok()?;
        Some(Self { id, stop, queued })
    }

    pub fn ack_after_paint(&self) -> FrameAck {
        FrameAck(self.queued.clone())
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE, WS_POPUP,
    };
    use windows::core::w;

    struct Hidden(HWND);

    impl Drop for Hidden {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    fn hidden_window() -> Hidden {
        Hidden(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        })
    }

    #[test]
    fn blocked_message_pump_coalesces_the_frame_queue() {
        let hwnd = hidden_window();
        let clock = Timing {
            every: Duration::from_millis(10),
            first_tick: Instant::now(),
        };
        let pacer = Pacer::start(hwnd.0, clock).expect("thread and waitable timer");
        let next = |msg: &mut MSG| unsafe {
            PeekMessageW(msg, Some(hwnd.0), MESSAGE, MESSAGE, PM_REMOVE).as_bool()
        };
        let wait = |msg: &mut MSG| {
            let expire = Instant::now() + Duration::from_secs(2);
            while !next(msg) {
                assert!(Instant::now() < expire, "no Windows timer message arrived");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(msg.wParam.0, pacer.id);
            assert_eq!(msg.lParam.0, 0, "waitable timer failed");
        };
        let mut msg = MSG::default();
        wait(&mut msg);
        // Painter has taken the message, but isn't able to finish the frame.
        std::thread::sleep(Duration::from_millis(80));
        assert!(
            !next(&mut msg),
            "ticks must not back up behind the UI paint"
        );
        drop(pacer.ack_after_paint());
        wait(&mut msg);
        drop(pacer);
    }
    #[test]
    fn abandoned_ack_posts_one_fallback_instead_of_freezing() {
        let hwnd = hidden_window();
        let clock = Timing { every: Duration::from_millis(10), first_tick: Instant::now() };
        let pacer = Pacer::start(hwnd.0, clock).expect("waitable frame clock");
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut msg = MSG::default();
        let next = |msg: &mut MSG| unsafe {
            PeekMessageW(msg, Some(hwnd.0), MESSAGE, MESSAGE, PM_REMOVE).as_bool()
        };
        let mut regular = 0;
        loop {
            assert!(Instant::now() < deadline, "fallback was never posted");
            if next(&mut msg) {
                assert_eq!(msg.wParam.0, pacer.id);
                if msg.lParam.0 == 1 { break; }
                assert_eq!(msg.lParam.0, 0);
                regular += 1;
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(regular, 1, "an abandoned ack must not accumulate ordinary ticks");
        std::thread::sleep(Duration::from_millis(40));
        assert!(!next(&mut msg), "the clock must stop after notifying fallback");
    }

}
