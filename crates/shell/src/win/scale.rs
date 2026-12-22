//! Minimize into a Dock icon or tile and restore out of it, with one of two
//! macOS effects.
//!
//! Genie (`macrust_ui::genie`, drawn by `warp.rs`): a picture of the window,
//! taken before it goes, is poured into the Dock by a pixel shader. The
//! picture stays on the graphics card while the window is minimized and is
//! poured back out on restore, then dissolves into the live window.
//!
//! Scale (`macrust_ui::scale`), by choice or where the Genie cannot be drawn:
//! a DWM thumbnail of the window (DwmRegisterThumbnail) in a click-through
//! overlay just below the Dock is placed exactly over the window, and its
//! destination rect is moved toward the icon.
//!
//! Thread: both surfaces and every thumbnail live on the "scale" thread
//! (`Host`), which does nothing else, so the menu bar, the Dock's glass and
//! the window tracker on the UI thread never delay a frame. A window's
//! messages go to the thread that created it and DwmRegisterThumbnail only
//! asks that the destination window belong to the calling process, so the
//! thread owns both ends. The UI thread sends commands (`Cmd`) through a
//! channel and an event; `arm` and `fire` wait for the answer because the
//! mouse hook holds the release until the thumbnail is on screen. The UI
//! thread never sends a message to the scale thread's window, nor the other
//! way round, so the waits cannot deadlock; the scale thread only posts
//! `WM_APP_SCALE` back to have a restored window activated, as foreground
//! rights belong to the thread that took the click.
//!
//! Pacing: after each update the thread waits in DwmFlush, which returns
//! once DWM has presented the composition that took it, so every update
//! lands in the next composition. Each frame's progress is computed for the
//! vblank it will be shown at (DwmGetCompositionTimingInfo: qpcVBlank,
//! qpcRefreshPeriod), not for the moment it is computed: a late wake-up
//! skips a vblank, which is counted, and the motion stays on time. When
//! DwmFlush returns at once (nothing to compose) the thread sleeps on a
//! high-resolution timer to just past the next vblank. The compositor clock
//! (DCompositionWaitForCompositorClock, build 22000+) is not used: it wakes
//! at the start of DWM's cycle, racing the composition for the update, and
//! its documented return values disagree with Microsoft's own sample.
//!
//! The Genie is paced by its swap chain instead (`warp.rs`): one frame for
//! each signal of its frame latency object, so the thread is not woken by a
//! composition it then has to race.
//!
//! Covering: a window that is restored comes back at once, but under a cloak
//! (`cloak.rs`): the program draws it afresh while its picture flies, and it
//! is on screen, finished, under the last frame. So nothing blinks, and a
//! window of which there is no picture (minimized before macRust started, or
//! moved since) is drawn by PrintWindow under the cloak and flies as well.
//! A window that minimizes is cloaked behind the first frame, which lies
//! exactly over it. Where Explorer offers no cloak, the window is restored
//! under the last frame, which stays until it is seen there. A minimize
//! Windows makes itself (Win+Down, the program's own button) is only seen
//! after the window has gone; it plays from the last desktop frame before
//! that. While a target is already being restored elsewhere the run is
//! dropped instead of playing over a visible window.
//!
//! DWM keeps the last picture of a minimized window for its thumbnail, as it
//! does for taskbar previews (Microsoft Q&A 106803, moderator answer); that
//! picture was reported to include the window's shadow on Windows 10 21H1
//! (Q&A 725780), so its size can differ from the window's. The crop to the
//! visible frame is measured on the shown window (its invisible borders);
//! when the source changes size it is mapped (`scale::remap`) so the frame
//! keeps its size and stays centred across and top-anchored down, and it is
//! measured again whenever the source is the shown window. Where DWM puts
//! the extra pixels is not documented; the trace logs both sizes and crops.
//!
//! Windows' own minimize animation is off meanwhile (`native_anim.rs`); where
//! it, or client animation, is not, windows minimize without an effect here.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use macrust_ui::WinRect;
use macrust_ui::genie;
use macrust_ui::scale::{self, Crop, Dir, Pacing, Path, Rect};
use windows::Win32::Foundation::{
    CloseHandle, COLORREF, HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWM_THUMBNAIL_PROPERTIES, DWM_TIMING_INFO, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
    DwmFlush, DwmGetCompositionTimingInfo, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmSetWindowAttribute, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
    RDW_ERASE, RDW_ERASENOW, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, GetCurrentThread, INFINITE, SetEvent,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow, GetWindowPlacement, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, LWA_ALPHA,
    LWA_COLORKEY, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, ShowWindowAsync, TranslateMessage, WINDOWPLACEMENT, WM_APP, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::capture;
use super::cloak::Cloaks;
use super::native_anim;
use super::util::{hwnd_from_isize, hwnd_to_isize, log, trace};
use super::warp::{Picture, Shot, Warp};
use super::winops;

/// Only a wake-up; the UI thread drains its own validated restore queue.
pub const WM_APP_SCALE: u32 = WM_APP + 19;

/// More windows than this at once (Win+M) minimize without it.
const MAX_RUNS: usize = 8;
const REMEMBERED_FRAMES: usize = 64;
/// A thumbnail shown over a window waits this long for the window to minimize.
const WAIT_S: f32 = 0.4;
/// Restore: frames the window must be seen shown before its thumbnail goes,
/// and at least how long. Chromium stops drawing a cloaked window and takes
/// some frames of its own to start again, however fast the display is.
const UNCOVER_FRAMES: u32 = 3;
const UNCOVER_S: f32 = 0.14;
/// Restore: the last frame stays at most this long over a window not shown.
const UNCOVER_MAX_S: f32 = 0.5;
/// Cloaked restore: a window still minimized this long after it was asked to
/// come back will not (the foreground went elsewhere meanwhile).
const RETURN_MAX_S: f32 = 0.6;
/// Cloaked restore: a window that has not come back the way it was for this
/// long is put right, and taken as it is after the longer time.
const POSE_AFTER: Duration = Duration::from_millis(60);
const POSE_MAX: Duration = Duration::from_millis(300);
/// Minimize: a window that ignores its title bar's command this long
/// is minimized directly.
const REFUSED: Duration = Duration::from_millis(150);
/// The window under a Genie is not touched before the compositor has shown
/// the frame that covers it, however far behind a slow graphics card is. A
/// held mouse button (`FIRE_WAIT`) waits less.
const LAND_MAX: Duration = Duration::from_millis(400);
const LAND_HELD: Duration = Duration::from_millis(70);
/// Frames this near in size are the same window settling, px.
const NEAR: i32 = 16;
/// A window without a picture must have drawn itself by then.
const PICTURE_MAX_S: f32 = 0.35;
/// From the first drawn picture to the one that is used.
const CONTENT_AFTER: Duration = Duration::from_millis(16);
/// Asked again this soon while what it has drawn is still blank.
const PICTURE_AGAIN: Duration = Duration::from_millis(12);
/// Genie restore: the picture, taken before the minimize, dissolves into the
/// window, whose content may have changed since.
const DISSOLVE_S: f32 = 0.09;
/// Genie: how long its shadow takes to grow to its full strength.
const SHADOW_S: f32 = 0.12;
/// Pictures kept on the GPU for restoring minimized windows.
const PICTURE_BYTES: usize = 192 << 20;
/// The overlay's background, keyed out. Not black: DWM may key thumbnail
/// pixels too (unverified), and pure black is common in dark windows.
const KEY: COLORREF = COLORREF(0x0001_0001);
/// The UI thread waits at most this long for `arm`. The scale thread
/// answers within a frame or two (it may be inside DwmFlush).
const ARM_WAIT: Duration = Duration::from_millis(150);
/// `fire` runs while the mouse hook holds the release (minbutton.rs gives
/// it 120 ms in all).
const FIRE_WAIT: Duration = Duration::from_millis(100);
/// winnt.h TIMER_ALL_ACCESS.
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;

pub(super) fn dock_animation_allowed() -> bool {
    macrust_ui::launch::dock_thumbnail_allowed(super::system::animation_effects_enabled(), native_anim::spi_min_animate())
}

pub(super) fn dock_native_reason() -> &'static str {
    if !super::system::animation_effects_enabled() {
        "general motion off"
    } else {
        match native_anim::spi_min_animate() {
            Some(true) => "the application's native minimize animation is enabled",
            None => "Windows did not report its minimize animation policy",
            Some(false) => "no usable owned thumbnail path",
        }
    }
}

/// The smoke test supplies a known window of its own separate Finder child.
/// Register it while hidden; no source attribute, visibility or pixels are
/// touched. A runner that cannot supply a thumbnail is a native fallback.
#[cfg(test)]
pub(super) fn probe_thumbnail(source: HWND) -> Result<(i32, i32), String> {
    let stage = Overlay::new(64, 64, Place::default())?;
    let thumb = unsafe { DwmRegisterThumbnail(stage.hwnd, source) }
        .map(Thumb)
        .map_err(|e| hr(&e))?;
    unsafe { DwmQueryThumbnailSourceSize(thumb.0) }
        .map(|s| (s.cx, s.cy))
        .map_err(|e| hr(&e))
}

fn hr(e: &windows::core::Error) -> String {
    format!("{:#010x}", e.code().0)
}

fn ms(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1000.0
}

/// A kernel handle shared between the threads; closed when the last owner drops it.
struct Handle(HANDLE);

// SAFETY: event and timer handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// ---------------------------------------------------------------------------
// The overlay: a click-through, color-keyed layered window below the Dock.
// OnTopReplica's click-through mode shows DWM thumbnails in the same kind of
// window (WinForms TransparencyKey = a layered window with LWA_COLORKEY);
// whether a per-pixel (UpdateLayeredWindow) window shows them is not known.

unsafe extern "system" fn overlay_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn overlay_class() -> PCWSTR {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let name = w!("macRustScale");
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_proc),
            hInstance: GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into(),
            // DefWindowProc erases with it: the whole surface is the key.
            hbrBackground: CreateSolidBrush(KEY),
            lpszClassName: name,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
    name
}

/// Where the overlay goes: the corner of the Dock's display and the height of
/// the menu bar on it, px.
#[derive(Clone, Copy, PartialEq, Default)]
struct Place {
    x: i32,
    y: i32,
    top: i32,
}

/// Created, used and destroyed on the scale thread only.
struct Overlay {
    hwnd: HWND,
    w: i32,
    h: i32,
    /// Rows above this stay out of the window: a window covering the whole
    /// monitor makes Explorer announce a full-screen app and hide our bars.
    at: Place,
    shown: bool,
}

impl Overlay {
    fn new(w: i32, h: i32, at: Place) -> Result<Overlay, String> {
        let top = at.top.clamp(0, h - 1);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                overlay_class(),
                w!("macRust scale"),
                WS_POPUP,
                at.x,
                at.y + top,
                w,
                h - top,
                None,
                None,
                GetModuleHandleW(PCWSTR::null()).ok().map(Into::into),
                None,
            )
            .map_err(|e| format!("CreateWindowEx failed ({})", hr(&e)))?;
            let disable = 1i32;
            if let Err(e) = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, (&disable as *const i32).cast(), 4) {
                let _ = DestroyWindow(hwnd);
                return Err(format!("overlay DWM transition policy unavailable ({})", hr(&e)));
            }
            if let Err(e) = SetLayeredWindowAttributes(hwnd, KEY, 0, LWA_COLORKEY | LWA_ALPHA) {
                let _ = DestroyWindow(hwnd);
                return Err(format!("SetLayeredWindowAttributes failed ({})", hr(&e)));
            }
            Ok(Overlay { hwnd, w, h, at: Place { top, ..at }, shown: false })
        }
    }

    /// Shows the window right below the Dock with its surface erased to the
    /// key: it is shown fully transparent (alpha 0) until then, so an
    /// unpainted surface never reaches the screen.
    fn show(&mut self, below: HWND) -> bool {
        if self.shown {
            return true;
        }
        let shown = unsafe {
            SetLayeredWindowAttributes(self.hwnd, KEY, 0, LWA_COLORKEY | LWA_ALPHA).is_ok()
                && SetWindowPos(self.hwnd, Some(below), 0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW).is_ok()
                && RedrawWindow(Some(self.hwnd), None, None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ERASENOW | RDW_UPDATENOW).as_bool()
                && SetLayeredWindowAttributes(self.hwnd, KEY, 255, LWA_COLORKEY | LWA_ALPHA).is_ok()
        };
        if !shown {
            unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
        }
        self.shown = shown;
        shown
    }

    fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
    }

    /// Screen rect to client coordinates.
    fn dest(&self, r: Rect) -> RECT {
        let (l, t, rr, b) = r.edges();
        let (dx, dy) = self.origin();
        RECT { left: l - dx, top: t - dy, right: rr - dx, bottom: b - dy }
    }

    fn origin(&self) -> (i32, i32) {
        (self.at.x, self.at.y + self.at.top)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

// ---------------------------------------------------------------------------
// The display clock (scale thread)

struct Clock {
    freq: i64,
    timer: Option<Handle>,
    /// The last good vblank grid (a vblank, the period), for when DWM gives none.
    grid: (i64, i64),
    timing_failed: bool,
    /// DwmFlush calls that returned without waiting for a composition.
    early: u32,
}

impl Clock {
    fn new() -> Clock {
        let mut freq = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
        }
        let freq = freq.max(1);
        // Windows 10 1803+; a plain timer has the system tick's resolution.
        let timer = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS) }
            .or_else(|_| unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS) })
            .ok()
            .map(Handle);
        Clock { freq, timer, grid: (0, freq / 60), timing_failed: false, early: 0 }
    }

    fn now(&self) -> i64 {
        let mut t = 0i64;
        unsafe {
            let _ = QueryPerformanceCounter(&mut t);
        }
        t
    }

    fn ms(&self, ticks: i64) -> f32 {
        ticks as f32 * 1000.0 / self.freq as f32
    }

    fn secs(&self, ticks: i64) -> f32 {
        ticks as f32 / self.freq as f32
    }

    /// A vblank and the refresh period, from DWM.
    fn vblanks(&mut self) -> (i64, i64) {
        let mut ti = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        // Since Windows 8.1 the window must be null.
        match unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut ti) } {
            Ok(()) if ti.qpcRefreshPeriod > 0 && ti.qpcVBlank > 0 => {
                self.grid = (ti.qpcVBlank as i64, ti.qpcRefreshPeriod as i64);
            }
            r => {
                if !self.timing_failed {
                    self.timing_failed = true;
                    let why = r.err().map(|e| hr(&e)).unwrap_or_else(|| "no vblank".into());
                    trace(format!("scale: DwmGetCompositionTimingInfo failed ({why}), pacing on the last known grid"));
                }
                if self.grid.0 == 0 {
                    self.grid.0 = self.now();
                }
            }
        }
        self.grid
    }

    /// The vblank an update made now is shown at (in our convention: the
    /// next one; the composition's own latency is the same every frame),
    /// and the period. An update in the last moments before a vblank misses
    /// that composition, so it counts for the vblank after.
    fn target(&mut self) -> (i64, i64) {
        let (vb, period) = self.vblanks();
        let guard = (self.freq / 500).min(period / 4);
        (scale::vblank_after(self.now() + guard, vb, period), period)
    }

    /// Waits for the composition that takes the last update; past the next
    /// vblank when there is none, or until `wake` is set.
    fn wait_frame(&mut self, wake: &Handle) {
        let t0 = self.now();
        if unsafe { DwmFlush() }.is_ok() && self.now() - t0 >= self.freq / 1000 {
            return;
        }
        self.early += 1;
        let (vb, period) = self.vblanks();
        let now = self.now();
        let due = scale::vblank_after(now, vb, period) + self.freq / 1000;
        let wait = due - now;
        let wait_ms = (self.ms(wait).ceil() as u32).clamp(1, 50);
        unsafe {
            match &self.timer {
                Some(t) => {
                    // Relative due time in 100 ns units.
                    let rel = -(wait as i128 * 10_000_000 / self.freq as i128) as i64;
                    if SetWaitableTimer(t.0, &rel, 0, None, None, false).is_ok() {
                        let _ = MsgWaitForMultipleObjectsEx(Some(&[wake.0, t.0]), wait_ms + 5, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    } else {
                        let _ = MsgWaitForMultipleObjectsEx(Some(&[wake.0]), wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    }
                }
                None => {
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[wake.0]), wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Runs (scale thread)

/// Revalidate a tracked window before using a queued item or handoff, even
/// if the original app quit while the compositor thread was working.
#[derive(Clone, Copy)]
struct Target {
    raw: isize,
    pid: u32,
    tid: u32,
    maximized: bool,
}

impl Target {
    fn new(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        (pid != 0 && tid != 0).then_some(Self { raw: hwnd_to_isize(hwnd), pid, tid, maximized: false })
    }

    fn current(self) -> Option<HWND> {
        let hwnd = hwnd_from_isize(self.raw);
        let t = Self::new(hwnd)?;
        (t.pid == self.pid && t.tid == self.tid && unsafe { IsWindowVisible(hwnd) }.as_bool()).then_some(hwnd)
    }

    fn minimize(self) {
        if let Some(h) = self.current().filter(|&h| !winops::is_minimized(h)) {
            winops::minimize_by_title(h);
        }
    }

    /// Shown and not minimized.
    fn back(self) -> bool {
        self.current().is_some_and(|h| !winops::is_minimized(h))
    }

    fn restore(self, activate_from: Option<isize>) {
        if let Some(h) = self.current().filter(|&h| winops::is_minimized(h)) {
            let activate = match activate_from {
                Some(f) if hwnd_to_isize(unsafe { GetForegroundWindow() }) == f => true,
                Some(_) => return, // A newer foreground gesture wins.
                None => false,
            };
            // SW_SHOWNOACTIVATE brings a maximized window back maximized too
            // (tried with Notepad and Edge).
            let cmd = if !activate { SW_SHOWNOACTIVATE } else if self.maximized { SW_MAXIMIZE } else { SW_RESTORE };
            unsafe { let _ = ShowWindowAsync(h, cmd); }
            if activate {
                // ShowWindowAsync on another process' window does not give it
                // the foreground. Not `activate`: it would ask once more, and
                // a second SW_RESTORE takes a maximized window down to its
                // normal size.
                winops::front(h);
            }
        }
    }
}

/// Placement information that's meaningful even while the target is iconic.
/// GetWindowPlacement doesn't provide a reliable "was maximized" flag; use
/// the actual presented rectangle (before our Dock command) or don't animate.
#[derive(Clone, Copy, PartialEq)]
struct Placement {
    normal: RECT,
    monitor: RECT,
    work: RECT,
    dpi: u32,
}

impl Placement {
    fn read(h: HWND) -> Option<Self> {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            GetWindowPlacement(h, &mut p).ok()?;
            if !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONULL), &mut m).as_bool() {
                return None;
            }
            let dpi = GetDpiForWindow(h);
            (dpi != 0).then_some(Self { normal: p.rcNormalPosition, monitor: m.rcMonitor, work: m.rcWork, dpi })
        }
    }
}

/// How a window stood before it went into the Dock, to be checked while it is
/// back but still cloaked: some programs return in their normal size.
#[derive(Clone, Copy)]
struct Pose {
    maximized: bool,
    /// Its whole rect; None where it was not seen at the moment it went.
    outer: Option<RECT>,
    /// Since when it stands otherwise.
    wrong: Option<Instant>,
    mended: bool,
}

impl Pose {
    fn stands(&self, maximized: bool, outer: Option<RECT>) -> bool {
        maximized || (!self.maximized && self.outer.is_none_or(|o| outer == Some(o)))
    }

    /// Whether the window that is back stands as it did. Windows puts some in
    /// place in two steps, so only one that stays wrong is mended, and once.
    fn right(&mut self, h: HWND) -> bool {
        if self.stands(winops::is_maximized(h), winops::window_rect(h)) {
            self.wrong = None;
            return true;
        }
        let wrong = self.wrong.get_or_insert_with(Instant::now).elapsed();
        if wrong >= POSE_AFTER && !std::mem::replace(&mut self.mended, true) {
            let now = winops::window_rect(h).map_or("?".into(), rect_text);
            let was = self.outer.map_or("?".into(), rect_text);
            trace(format!("restore: the window came back at {now}, put back {}", if self.maximized { "maximized".into() } else { format!("to {was}") }));
            match self.outer {
                _ if self.maximized => unsafe { let _ = ShowWindowAsync(h, SW_MAXIMIZE); },
                Some(o) => winops::put(h, o),
                None => {}
            }
        }
        wrong >= POSE_MAX
    }
}

#[derive(Clone, Copy)]
pub(super) struct DockFrame {
    target: Target,
    pub frame: WinRect,
    pub borders: (i32, i32, i32, i32),
    stamp: Placement,
    /// The window's whole rect, when this was read as it left for the Dock;
    /// None for a guess: where it was seen some time before.
    outer: Option<RECT>,
}

impl DockFrame {
    pub fn shown(hwnd: HWND) -> Option<Self> {
        if winops::is_minimized(hwnd) { return None; }
        let mut target = Target::new(hwnd)?;
        target.current()?;
        target.maximized = winops::is_maximized(hwnd);
        let outer = winops::window_rect(hwnd);
        Some(Self { target, frame: winops::frame_rect(hwnd)?, borders: winops::borders(hwnd), stamp: Placement::read(hwnd)?, outer })
    }

    /// A window Windows has just minimized: where it was, from its placement.
    pub fn left(hwnd: HWND) -> Option<Self> {
        let mut target = Target::new(hwnd)?;
        target.current()?;
        let (frame, maximized) = winops::restore_frame(hwnd, None)?;
        target.maximized = maximized;
        Some(Self { target, frame, borders: (0, 0, 0, 0), stamp: Placement::read(hwnd)?, outer: None })
    }

    pub fn maximized(&self) -> bool {
        self.target.maximized
    }

    fn pose(&self) -> Pose {
        Pose { maximized: self.maximized(), outer: self.outer, wrong: None, mended: false }
    }

    fn valid(self, hwnd: HWND) -> bool {
        self.target.current() == Some(hwnd) && Placement::read(hwnd) == Some(self.stamp)
    }

    /// For the minimized `hwnd`: a guess made before the window was maximized,
    /// or while it was, has the same placement and the wrong frame.
    fn holds(self, hwnd: HWND) -> bool {
        self.valid(hwnd)
            && (self.outer.is_some()
                || !winops::is_minimized(hwnd)
                || winops::restore_frame(hwnd, None).is_some_and(|(_, m)| m == self.maximized()))
    }
}

/// What the Genie needs: the way into the Dock, and the window's premultiplied
/// BGRA pixels; none for a restore, which has the picture of its minimize or
/// takes one under the cloak.
pub struct Pour {
    pub path: genie::Path,
    pub pixels: Option<Vec<u8>>,
    /// The radius to cut the corners of a picture taken here with, px.
    pub corners: Option<f32>,
}

/// Where a staged window goes, once its tile is in the Dock.
pub struct Aim {
    pub genie: genie::Path,
    pub scale: Option<Path>,
}

/// One external window and its validated placement. No appearance of the
/// window itself is changed. The Genie plays where `pour` is given and can be
/// drawn, else Scale along `path`.
pub struct Item {
    hwnd: HWND,
    record: DockFrame,
    path: Option<Path>,
    pour: Option<Pour>,
}

impl Item {
    pub(super) fn new(record: DockFrame, path: Option<Path>, pour: Option<Pour>) -> Option<Self> {
        let hwnd = record.target.current()?;
        (path.is_some() || pour.is_some()).then_some(Self { hwnd, record, path, pour })
    }
}

/// A Genie being played, as it was last placed.
struct Flow {
    path: genie::Path,
    picture: Rc<Picture>,
    frame: genie::Frame,
    /// Where in the animation it began, s: not at the start for a window
    /// turned back on its way into the Dock.
    from: f32,
    shadow: f32,
    opacity: f32,
}

/// A registered thumbnail; unregistered when dropped.
struct Thumb(isize);

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

/// The shown window's size and its visible frame inside it, measured.
fn live_layout(h: HWND) -> Option<((i32, i32), Crop)> {
    if winops::is_minimized(h) || !unsafe { IsWindowVisible(h) }.as_bool() {
        return None;
    }
    let mut wr = RECT::default();
    unsafe { GetWindowRect(h, &mut wr) }.ok()?;
    let (l, t, r, b) = winops::borders(h);
    Some(((wr.right - wr.left, wr.bottom - wr.top), Crop { l, t, r, b, measured: true }))
}

/// DWM may report the source as the visible frame's size and still take
/// rcSource from the window's corner, invisible borders included (Windows
/// Server 2025, filmed: the copy sat one border too far right). The window's
/// size and crop then, for a source `reported` as `frame` px.
fn framed(reported: (i32, i32), frame: (i32, i32), c: Crop) -> Option<((i32, i32), Crop)> {
    (reported == frame && c.l + c.t + c.r + c.b > 0)
        .then_some(((frame.0 + c.l + c.r, frame.1 + c.t + c.b), Crop { measured: true, ..c }))
}

struct Run {
    hwnd: HWND,
    target: Target,
    stamp: Placement,
    /// Scale; or `flow`, the Genie.
    thumb: Option<Thumb>,
    flow: Option<Flow>,
    dir: Dir,
    path: Path,
    /// The source size DWM reports.
    reported: (i32, i32),
    /// The size rcSource is relative to, and the part of it that is the frame.
    src: (i32, i32),
    crop: Crop,
    visible: bool,
    /// Set once the motion's clock runs (the first, still frame is placed).
    pace: Option<Pacing>,
    /// Minimize: shown over the window, which has not minimized yet; the
    /// clock starts when it has.
    waiting: Option<Instant>,
    /// What started it, for the trace.
    via: &'static str,
    /// Restore: honor activation only if the click's foreground is unchanged.
    activate_from: Option<isize>,
    /// Restore: when the window was restored under the last frame.
    shown_at: Option<Instant>,
    /// Restore: the last frame's rect, before it moved onto the window.
    last_frame: Option<RECT>,
    /// Restore: frames the window has been seen shown since.
    seen: u32,
    /// Genie restore: since when the picture dissolves.
    uncovering: Option<Instant>,
    /// The window itself is off the screen, behind a cloak.
    cloaked: bool,
    /// Cloaked restore: the window is back in its place.
    back: bool,
    /// The place it has to come back to.
    pose: Pose,
    /// Minimize: the window has been seen minimized.
    away: bool,
    /// Restore, at rest: the frame of the window under the picture.
    over: Option<WinRect>,
    /// Cloaked restore: the last frame is on its way to the screen.
    rest: bool,
    /// When we asked the window to come back under its cloak, or to go.
    asked: Option<Instant>,
    /// The UI thread's command reached this thread after this long.
    latency_ms: f32,
    /// Performance-counter time of the last step, for the worst gap.
    last_step: i64,
    worst_gap: i64,
    early_at_start: u32,
    /// A DWM call failed during the run (traced once).
    failed: bool,
}

impl Run {
    fn frame_size(&self) -> (i32, i32) {
        let (w, h) = self.flow.as_ref().map_or((self.path.win.w, self.path.win.h), |f| (f.path.win.w, f.path.win.h));
        (w.round() as i32, h.round() as i32)
    }

    fn src_rect(&self) -> RECT {
        let c = self.crop;
        RECT { left: c.l, top: c.t, right: self.src.0 - c.r, bottom: self.src.1 - c.b }
    }

    /// Puts the thumbnail at progress `e`.
    fn place(&mut self, ov: Option<&Overlay>, e: f32) {
        let (Some(ov), Some(thumb)) = (ov, self.thumb.as_ref().map(|t| t.0)) else { return };
        let dest = ov.dest(scale::frame(&self.path, e));
        let visible = self.visible && dest.right > dest.left && dest.bottom > dest.top;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: dest,
            rcSource: self.src_rect(),
            opacity: 255,
            fVisible: visible.into(),
            fSourceClientAreaOnly: false.into(),
        };
        if let Err(e) = unsafe { DwmUpdateThumbnailProperties(thumb, &props) }
            && !self.failed
        {
            self.failed = true;
            trace(format!("scale: DwmUpdateThumbnailProperties failed ({}) via {}", hr(&e), self.via));
        }
    }

    /// Shows it `t` s into the motion.
    fn show_at(&mut self, ov: Option<&Overlay>, t: f32) {
        let dir = self.dir;
        match &mut self.flow {
            Some(f) => {
                f.frame = genie::frame(&f.path, dir, t + f.from);
                // Up from, and back to, the lighter shadow of a Windows window.
                let rest = if dir == Dir::Minimize { t + f.from } else { genie::duration(dir) - t - f.from };
                f.shadow = 0.4 + 0.6 * (rest / SHADOW_S).clamp(0.0, 1.0);
            }
            None => self.place(ov, scale::progress(dir, t)),
        }
    }

    /// Shows it at rest, exactly over the window. The window has its own shadow.
    fn show_still(&mut self, ov: Option<&Overlay>) {
        match &mut self.flow {
            Some(f) => {
                f.frame = genie::frame(&f.path, Dir::Minimize, 0.0);
                f.shadow = 0.0;
            }
            None => self.place(ov, 0.0),
        }
    }

    /// The frame `f` is the window it carries, give or take a few px.
    fn near(&self, f: WinRect) -> bool {
        let (w, h) = self.frame_size();
        (f.w - w).abs() <= NEAR && (f.h - h).abs() <= NEAR
    }

    fn move_to(&mut self, f: WinRect) {
        self.path.win = Rect { x: f.x as f32, y: f.y as f32, w: f.w as f32, h: f.h as f32 };
        if let Some(flow) = &mut self.flow {
            flow.path.win = genie::Rect { x: f.x as f32, y: f.y as f32, w: f.w as f32, h: f.h as f32 };
        }
    }

    /// The Dock tile it flies to or from has moved.
    fn follow(&mut self, icon: genie::Rect) {
        self.path.icon = Rect { x: icon.x, y: icon.y, w: icon.w, h: icon.h };
        if let Some(flow) = &mut self.flow {
            flow.path.icon = icon;
        }
    }

    fn duration(&self) -> f32 {
        self.flow.as_ref().map_or(scale::DURATION_S, |f| genie::duration(self.dir) - f.from)
    }

    /// Follows a change of the source's size (a window that has just
    /// minimized may be kept with its shadow; a restored one is live again)
    /// so the frame shown stays the same.
    fn refresh_source(&mut self) {
        let Some(thumb) = &self.thumb else { return };
        let Ok(s) = (unsafe { DwmQueryThumbnailSourceSize(thumb.0) }) else { return };
        let new = (s.cx, s.cy);
        if new == self.reported || s.cx <= 0 || s.cy <= 0 {
            return;
        }
        self.reported = new;
        let (old, was) = (self.src, self.crop);
        let live = live_layout(self.hwnd);
        let (new, crop, how) = match live {
            Some((size, c)) if size == new => (new, c, "measured on the shown window"),
            _ => match framed(new, self.frame_size(), live.map_or(self.crop, |l| l.1)) {
                Some((size, c)) => (size, c, "the frame alone"),
                None => (new, scale::remap(self.crop, self.src, new), "mapped, frame size kept"),
            },
        };
        self.src = new;
        self.crop = crop;
        trace(format!(
            "scale: source size changed {}x{} -> {}x{} ({}), crop {} -> {} ({how}), frame in source {}x{} -> {}x{}",
            old.0,
            old.1,
            s.cx,
            s.cy,
            if winops::is_minimized(self.hwnd) { "window minimized" } else { "window shown" },
            crop_text(was),
            crop_text(crop),
            old.0 - was.l - was.r,
            old.1 - was.t - was.b,
            new.0 - crop.l - crop.r,
            new.1 - crop.t - crop.b,
        ));
    }

    fn count(&mut self) {
        if let Some(p) = &mut self.pace {
            p.shown += 1;
        }
    }

    /// Starts the motion's clock: the still frame was shown at `start`.
    fn begin(&mut self, start: i64, now: i64, early: u32) {
        self.pace = Some(Pacing::new(start));
        self.last_step = now;
        self.worst_gap = 0;
        self.early_at_start = early;
    }

    fn stats(&self, clock: &Clock, period: i64) -> String {
        let (shown, missed) = self.pace.map(|p| (p.shown, p.missed)).unwrap_or((0, 0));
        let period_s = clock.secs(period);
        // A restore also shows its end frame, at rest over the window; a
        // minimize ends by taking the thumbnail away.
        let expected = scale::expected_frames(self.duration(), period_s) + u32::from(self.dir == Dir::Restore);
        format!(
            "{shown}/{} frames at {:.1} Hz, {missed} missed vblanks, worst gap {:.1} ms, {} early DwmFlush returns, command latency {:.1} ms",
            expected,
            if period_s > 0.0 { 1.0 / period_s } else { 0.0 },
            clock.ms(self.worst_gap),
            clock.early - self.early_at_start,
            self.latency_ms
        )
    }
}

fn crop_text(c: Crop) -> String {
    format!("{},{},{},{} {}", c.l, c.t, c.r, c.b, if c.measured { "measured" } else { "derived" })
}

fn rect_text(r: RECT) -> String {
    format!("{},{} {}x{}", r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// A window that comes back under its cloak and has no picture yet.
struct Waking {
    it: Item,
    since: Instant,
    latency: f32,
    screen: (i32, i32),
    at: Place,
    asked: Instant,
    pose: Pose,
    /// Its frame when last looked at.
    last: Option<WinRect>,
    /// A picture was asked for, and none has come yet.
    waiting: bool,
    next: Instant,
}

/// A window's frame and what is in it.
type Print = (isize, WinRect, Option<Vec<u8>>);

/// Has windows draw themselves, on a thread of its own: one that hangs must
/// not stop the frames of the others.
struct Printer {
    ask: Sender<(isize, WinRect)>,
    got: Receiver<Print>,
}

impl Printer {
    fn new(wake: Arc<Handle>) -> Option<Printer> {
        let (ask, asked) = mpsc::channel::<(isize, WinRect)>();
        let (send, got) = mpsc::channel();
        std::thread::Builder::new()
            .name("prints".into())
            .spawn(move || {
                while let Ok((h, r)) = asked.recv() {
                    let print = || capture::print_window(hwnd_from_isize(h), r).filter(|px| !undrawn(px));
                    // Many programs clear the window first and fill it in the
                    // next moment: the second picture has the content.
                    let px = print().and_then(|_| {
                        std::thread::sleep(CONTENT_AFTER);
                        print()
                    });
                    // Just back, a window's frame is a few px off for a moment:
                    // the picture would have an empty strip along an edge.
                    let px = px.filter(|_| winops::frame_rect(hwnd_from_isize(h)) == Some(r)).map(|mut px| {
                        hem(&mut px, r.w as usize, r.h as usize);
                        px
                    });
                    if send.send((h, r, px)).is_err() {
                        return;
                    }
                    unsafe {
                        let _ = SetEvent(wake.0);
                    }
                }
            })
            .ok()?;
        Some(Printer { ask, got })
    }
}

/// The program has not drawn its window yet: it is all of one colour, or
/// Windows has put a frame around a black inside.
fn undrawn(px: &[u8]) -> bool {
    let sample = || px.chunks_exact(4).step_by(251);
    let first = sample().next();
    let black = sample().filter(|c| c[..3] == [0; 3]).count();
    sample().all(|c| Some(c) == first) || black * 2 > sample().count()
}

/// The compositor draws the 1 px border around a window, so a window that
/// draws itself leaves it black: filled with what is next to it.
fn hem(px: &mut [u8], w: usize, h: usize) {
    if w < 3 || h < 3 {
        return;
    }
    let mut fill = |at: usize, from: usize| {
        if px[at * 4..at * 4 + 3] == [0; 3] {
            px.copy_within(from * 4..from * 4 + 4, at * 4);
        }
    };
    for y in 0..h {
        fill(y * w, y * w + 1);
        fill(y * w + w - 1, y * w + w - 2);
    }
    for x in 0..w {
        fill(x, x + w);
        fill((h - 1) * w + x, (h - 2) * w + x);
    }
}

// ---------------------------------------------------------------------------
// Commands from the UI thread

enum Cmd {
    Prepare { genie: bool },
    Arm { it: Item, reply: SyncSender<bool> },
    Fire { h: HWND, aim: Option<Aim>, via: &'static str, since: Instant, ours: bool, reply: SyncSender<bool> },
    Disarm,
    Minimize { items: Vec<Item>, already: bool, via: &'static str, since: Instant },
    Restore { it: Item, activate_from: Option<isize>, since: Instant },
    RestoredElsewhere(HWND),
    /// Where the window's Dock tile is now.
    Follow { h: HWND, icon: genie::Rect },
    Shutdown,
}

struct Msg {
    cmd: Cmd,
    screen: (i32, i32),
    at: Place,
    sent: Instant,
}

// SAFETY: the HWNDs inside are process-independent window handles, valid to
// pass to any thread; nothing in a command is tied to the sending thread.
unsafe impl Send for Msg {}

/// What the UI thread may ask without waiting: published by the scale thread.
#[derive(Default)]
struct Shared {
    runs: Vec<isize>,
    /// Windows the UI thread has sent a minimize or restore for that the
    /// scale thread has not taken yet.
    pending: Vec<isize>,
    bring_forward: Vec<(Target, isize)>,
    armed: Option<isize>,
    overlay: bool,
    warp: bool,
    /// Windows whose Genie picture is kept.
    pictures: Vec<isize>,
}

impl Shared {
    /// Windows in an effect or waiting for one.
    fn playing(&self) -> Vec<isize> {
        let mut v = [self.runs.as_slice(), self.pending.as_slice()].concat();
        v.sort_unstable();
        v.dedup();
        v
    }
}

fn lock(s: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

// ---------------------------------------------------------------------------
// The scale thread

struct Host {
    dock: HWND,
    notify: HWND,
    shared: Arc<Mutex<Shared>>,
    clock: Clock,
    overlay: Option<Overlay>,
    /// The Genie's surface; `no_warp` once it turned out not to work here.
    warp: Option<Warp>,
    no_warp: bool,
    /// Pictures of minimized windows, the oldest first. They belong to the
    /// device of `warp` and go with it.
    pictures: Vec<(isize, Rc<Picture>)>,
    runs: Vec<Run>,
    cloaks: Cloaks,
    waking: Vec<Waking>,
    printer: Option<Printer>,
    /// A thumbnail registered on a title-bar button press, hidden until `fire`.
    armed: Option<Run>,
    /// Windows whose queued minimize or restore was taken, for `publish`.
    taken: Vec<isize>,
    /// The vblank the last step was for.
    last_target: i64,
    period: i64,
}

impl Host {
    /// Under one lock, so a window is never seen neither pending nor running.
    fn publish(&mut self) {
        let mut s = lock(&self.shared);
        let before = s.playing();
        for h in self.taken.drain(..) {
            if let Some(i) = s.pending.iter().position(|&p| p == h) {
                s.pending.swap_remove(i);
            }
        }
        s.runs = self.runs.iter().map(|r| hwnd_to_isize(r.hwnd)).chain(self.waking.iter().map(|w| w.it.record.target.raw)).collect();
        s.armed = self.armed.as_ref().map(|r| hwnd_to_isize(r.hwnd));
        s.overlay = self.overlay.is_some();
        s.warp = self.warp.is_some();
        s.pictures = self.pictures.iter().map(|p| p.0).collect();
        if s.playing() != before {
            unsafe {
                let _ = PostMessageW(Some(self.notify), WM_APP_SCALE, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Restore on the UI thread for a foreground gesture. A later click or
    /// focus switch cannot be overridden by the animation's completion.
    fn request_restore(&self, target: Target, activate_from: Option<isize>) {
        let Some(from) = activate_from else { target.restore(None); return };
        let mut s = lock(&self.shared);
        if s.bring_forward.len() < MAX_RUNS
            && unsafe { PostMessageW(Some(self.notify), WM_APP_SCALE, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            s.bring_forward.push((target, from));
        } else {
            drop(s);
            target.restore(activate_from);
        }
    }

    /// Puts the first frames of `new` on screen and waits until they are.
    fn show_stage(&mut self, new: &[&Run], longest: Duration) -> bool {
        if new.iter().any(|r| r.thumb.is_some()) && !self.overlay.as_mut().is_some_and(|o| o.show(self.dock)) {
            return false;
        }
        let pours = new.iter().any(|r| r.flow.is_some());
        if pours && !self.pour(new) {
            return false;
        }
        match self.warp.as_ref().filter(|_| pours) {
            Some(w) => w.land(longest),
            None => unsafe { DwmFlush() }.is_ok(),
        }
    }

    /// Draws every Genie that is playing, and `new` ones; false if there is
    /// no device any more.
    fn pour(&mut self, new: &[&Run]) -> bool {
        let Some(warp) = &mut self.warp else { return false };
        let shots: Vec<Shot> = self
            .runs
            .iter()
            .chain(new.iter().copied())
            .filter_map(|r| r.flow.as_ref())
            .map(|f| Shot { picture: &f.picture, path: f.path, frame: f.frame, shadow: f.shadow, opacity: f.opacity })
            .collect();
        if shots.is_empty() {
            warp.hide();
            return true;
        }
        if warp.draw(&shots) && warp.show(self.dock) {
            return true;
        }
        log("minimize effect: the graphics device was lost");
        self.warp = None;
        self.pictures.clear();
        for r in self.runs.iter_mut().filter(|r| r.flow.is_some()) {
            r.failed = true;
        }
        false
    }

    fn ensure_warp(&mut self, screen: (i32, i32), at: Place) -> bool {
        let top = at.top.clamp(0, screen.1 - 1);
        let (origin, size) = ((at.x, at.y + top), (screen.0, screen.1 - top));
        if let Some(w) = &self.warp {
            if (w.origin, w.size) == (origin, size) {
                return true;
            }
            if w.shown() {
                // Never under a running animation; see `ensure_overlay`.
                return w.origin.0 == origin.0;
            }
        }
        if self.no_warp {
            return false;
        }
        self.armed = None;
        self.pictures.clear();
        self.warp = None;
        match Warp::new(origin, size) {
            Ok(w) => self.warp = Some(w),
            Err(e) => {
                self.no_warp = true;
                log(format!("minimize effect: no Genie on this display adapter, Scale instead ({e})"));
            }
        }
        self.warp.is_some()
    }

    /// The Genie of `it`, at rest over its window or still in the Dock.
    fn flow(&mut self, it: &Item, pour: &Pour, dir: Dir, screen: (i32, i32), at: Place) -> Result<Flow, String> {
        if !self.ensure_warp(screen, at) {
            return Err("no surface".into());
        }
        let raw = hwnd_to_isize(it.hwnd);
        let (w, h) = (pour.path.win.w as i32, pour.path.win.h as i32);
        let picture = match &pour.pixels {
            Some(px) => {
                let p = Rc::new(self.warp.as_ref().ok_or("no surface")?.picture(px, w, h)?);
                self.keep(raw, p.clone());
                p
            }
            None => self.kept(raw).ok_or("no picture kept")?,
        };
        if (picture.w, picture.h) != (w, h) {
            return Err(format!("picture {}x{} for a {w}x{h} frame", picture.w, picture.h));
        }
        // Clicked again on its way into the Dock: it turns round where it is.
        let from = self
            .runs
            .iter()
            .find(|r| r.hwnd == it.hwnd && r.dir != dir)
            .and_then(|r| r.flow.as_ref())
            .map_or(0.0, |f| genie::resume(&pour.path, dir, f.frame.top));
        let frame = genie::frame(&pour.path, dir, from);
        Ok(Flow { path: pour.path, picture, frame, from, shadow: if dir == Dir::Restore { 1.0 } else { 0.0 }, opacity: 1.0 })
    }

    /// The picture of a window in the Dock or on its way.
    fn kept(&self, raw: isize) -> Option<Rc<Picture>> {
        let flying = self.runs.iter().filter(|r| hwnd_to_isize(r.hwnd) == raw).find_map(|r| r.flow.as_ref());
        flying.map(|f| f.picture.clone()).or_else(|| self.pictures.iter().find(|p| p.0 == raw).map(|p| p.1.clone()))
    }

    fn keep(&mut self, raw: isize, picture: Rc<Picture>) {
        self.pictures.retain(|p| p.0 != raw);
        self.pictures.push((raw, picture));
        while self.pictures.len() > 1 && self.pictures.iter().map(|p| p.1.bytes()).sum::<usize>() > PICTURE_BYTES {
            self.pictures.remove(0);
        }
    }

    fn room(&self) -> usize {
        MAX_RUNS.saturating_sub(self.runs.len())
    }

    fn ensure_overlay(&mut self, screen: (i32, i32), at: Place) -> bool {
        let want = Place { top: at.top.clamp(0, screen.1 - 1), ..at };
        if self.overlay.as_ref().is_none_or(|o| (o.w, o.h, o.at) != (screen.0, screen.1, want)) {
            if let Some(o) = self.overlay.as_ref().filter(|o| o.shown) {
                // Never under a running animation: the next one gets it. On
                // another display there is nothing to draw on until then.
                return (o.at.x, o.at.y) == (at.x, at.y);
            }
            self.armed = None;
            self.overlay = None;
            match Overlay::new(screen.0, screen.1, at) {
                Ok(o) => self.overlay = Some(o),
                Err(e) => trace(format!("scale: no overlay: {e}")),
            }
        }
        self.overlay.is_some()
    }

    /// Returns false on Shutdown.
    fn handle(&mut self, m: Msg) -> bool {
        let latency = ms(m.sent);
        match m.cmd {
            Cmd::Prepare { genie } => {
                if dock_animation_allowed() && self.runs.is_empty() && !(genie && self.ensure_warp(m.screen, m.at)) {
                    self.ensure_overlay(m.screen, m.at);
                }
            }
            Cmd::Arm { it, reply } => {
                let ok = self.arm(it, m.screen, m.at, latency);
                self.publish();
                let _ = reply.send(ok);
            }
            Cmd::Fire { h, aim, via, since, ours, reply } => {
                let ok = self.fire(h, aim, via, since, ours, latency);
                self.publish();
                let _ = reply.send(ok);
            }
            Cmd::Disarm => self.armed = None,
            Cmd::Minimize { items, already, via, since } => {
                self.taken.extend(items.iter().map(|it| hwnd_to_isize(it.hwnd)));
                if dock_animation_allowed() {
                    self.minimize(items, already, m.screen, m.at, via, since, latency);
                } else if !already {
                    for it in items { it.record.target.minimize() }
                }
            }
            Cmd::Restore { it, activate_from, since } => {
                let target = it.record.target;
                self.taken.push(target.raw);
                if target.current().is_some_and(winops::is_minimized)
                    && (!dock_animation_allowed()
                        || !self.restore(it, activate_from, m.screen, m.at, since, latency))
                {
                    self.request_restore(target, activate_from);
                }
            }
            Cmd::RestoredElsewhere(h) => {
                let before = self.runs.len();
                self.runs.retain(|r| !(r.hwnd == h && r.dir == Dir::Minimize && r.waiting.is_none() && (!r.cloaked || (r.away && !winops::is_minimized(h)))));
                if self.runs.len() != before {
                    trace("scale: window restored elsewhere during its minimize, effect dropped");
                }
            }
            Cmd::Follow { h, icon } => {
                for r in self.runs.iter_mut().filter(|r| r.hwnd == h) {
                    r.follow(icon);
                }
            }
            Cmd::Shutdown => return false,
        }
        self.publish();
        true
    }

    /// Registers the thumbnail of `it` and places it at the start of `dir`.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        mut it: Item,
        dir: Dir,
        via: &'static str,
        visible: bool,
        latency_ms: f32,
        screen: (i32, i32),
        at: Place,
    ) -> Result<Run, String> {
        let hwnd = it.record.target.current().filter(|&h| it.record.valid(h))
            .ok_or("window, screen, or DPI changed before the thumbnail")?;
        let mut run = Run {
            hwnd,
            target: it.record.target,
            stamp: it.record.stamp,
            thumb: None,
            flow: None,
            dir,
            path: it.path.unwrap_or_default(),
            reported: (0, 0),
            src: (0, 0),
            crop: Crop::default(),
            visible,
            pace: None,
            waiting: None,
            via,
            activate_from: None,
            shown_at: None,
            last_frame: None,
            seen: 0,
            uncovering: None,
            cloaked: false,
            back: false,
            pose: it.record.pose(),
            away: false,
            over: None,
            rest: false,
            asked: None,
            latency_ms,
            last_step: 0,
            worst_gap: 0,
            early_at_start: 0,
            failed: false,
        };
        if let Some(pour) = it.pour.take() {
            match self.flow(&it, &pour, dir, screen, at) {
                Ok(f) => {
                    run.flow = Some(f);
                    return Ok(run);
                }
                Err(e) => trace(format!("genie {dir:?}: {e}, Scale instead")),
            }
        }
        let path = it.path.ok_or("not wholly on the Dock's display")?;
        if !self.ensure_overlay(screen, at) {
            return Err("no overlay".into());
        }
        let ov = self.overlay.as_ref().ok_or("no overlay")?;
        let thumb = unsafe { DwmRegisterThumbnail(ov.hwnd, hwnd) }
            .map(Thumb)
            .map_err(|e| format!("DwmRegisterThumbnail failed ({})", hr(&e)))?;
        let s = unsafe { DwmQueryThumbnailSourceSize(thumb.0) }
            .map_err(|e| format!("DwmQueryThumbnailSourceSize failed ({})", hr(&e)))?;
        let frame = (path.win.w.round() as i32, path.win.h.round() as i32);
        // A minimized window DWM kept no picture of (160x28 or less): nothing
        // to grow out of the icon.
        if s.cx < frame.0 / 2 || s.cy < frame.1 / 2 {
            return Err(format!("source {}x{} for a {}x{} frame, no picture", s.cx, s.cy, frame.0, frame.1));
        }
        let src = (s.cx, s.cy);
        let (l, t, r, b) = it.record.borders;
        let whole = framed(src, frame, Crop { l: l.max(0), t: t.max(0), r: r.max(0), b: b.max(0), measured: true });
        run.reported = src;
        let src = whole.map_or(src, |w| w.0);
        let crop = match (live_layout(it.hwnd), Some(it.record.borders)) {
            _ if whole.is_some() => whole.unwrap_or_default().1,
            (Some((size, c)), _) if size == src => c,
            // A kept picture of another size than the window had: the same
            // mapping as when a shown window's source changes on minimize.
            (_, Some((l, t, r, b))) if l >= 0 && t >= 0 && r >= 0 && b >= 0 && (frame.0 + l + r, frame.1 + t + b) != src => {
                scale::remap(Crop { l, t, r, b, measured: true }, (frame.0 + l + r, frame.1 + t + b), src)
            }
            _ => scale::crop(src, frame, Some(it.record.borders)),
        };
        run.thumb = Some(thumb);
        run.src = src;
        run.crop = crop;
        run.place(Some(ov), scale::progress(dir, 0.0));
        if run.failed {
            return Err("first DwmUpdateThumbnailProperties failed".into());
        }
        Ok(run)
    }

    /// After the DwmFlush that showed the first frames: their clock starts
    /// at the vblank that frame took.
    fn begin_now(&mut self, r: &mut Run) {
        let (target, period) = self.clock.target();
        let now = self.clock.now();
        self.period = period;
        r.begin(target - period, now, self.clock.early);
    }

    fn first_frame_trace(r: &Run, what: &str, since: Instant) {
        let shown = !winops::is_minimized(r.hwnd) && unsafe { IsWindowVisible(r.hwnd) }.as_bool();
        trace(format!(
            "{} {what} via {}: first frame {:.1} ms after the trigger (command latency {:.1} ms), window {}, source {}x{} (DWM says {}x{}), frame {}x{}, crop {}",
            if r.flow.is_some() { "genie" } else { "scale" },
            r.via,
            ms(since),
            r.latency_ms,
            match (what, shown) {
                ("minimize", true) => "still shown (no blink)",
                ("minimize", false) => "already hidden (blink)",
                (_, true) => "shown",
                (_, false) => "minimized",
            },
            r.src.0,
            r.src.1,
            r.reported.0,
            r.reported.1,
            r.frame_size().0,
            r.frame_size().1,
            crop_text(r.crop)
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn minimize(
        &mut self,
        items: Vec<Item>,
        already: bool,
        screen: (i32, i32),
        at: Place,
        via: &'static str,
        since: Instant,
        latency: f32,
    ) {
        self.armed = None;
        let mut plain = Vec::new();
        let mut started = Vec::new();
        for it in items {
            let h = it.hwnd;
            let target = it.record.target;
            if started.len() >= self.room() {
                plain.push(target);
                continue;
            }
            // Before the run it replaces goes: that one has the picture, and
            // the place in the air from which this one turns back.
            let run = self.start(it, Dir::Minimize, via, true, latency, screen, at);
            self.runs.retain(|r| r.hwnd != h);
            self.waking.retain(|w| w.it.hwnd != h);
            match run {
                Ok(r) => started.push(r),
                Err(e) => {
                    trace(format!("scale minimize via {via}: {e}, minimized without the effect"));
                    plain.push(target);
                }
            }
        }
        // Only move the real window after the compositor accepted the cover.
        if !started.is_empty() && !self.show_stage(&started.iter().collect::<Vec<_>>(), if already { Duration::ZERO } else { LAND_MAX }) {
            trace("scale: compositor could not present the first cover, using normal minimize");
            plain.extend(started.drain(..).map(|r| r.target));
        }
        for mut r in started {
                if r.target.current().is_none() { continue; }
                Self::first_frame_trace(&r, "minimize", since);
                if !already {
                    r.cloaked = self.cloaks.hide(r.hwnd);
                    r.asked = Some(Instant::now());
                    r.target.minimize();
                }
                if already || r.cloaked {
                    self.begin_now(&mut r);
                } else {
                    r.waiting = Some(Instant::now());
                }
                self.runs.push(r);
        }
        if !already {
            for target in plain { target.minimize(); }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn restore(&mut self, it: Item, activate_from: Option<isize>, screen: (i32, i32), at: Place, since: Instant, latency: f32) -> bool {
        self.armed = None;
        if self.room() == 0 {
            return false;
        }
        let (h, target) = (it.hwnd, it.record.target);
        let cloaked = self.cloaks.hide(h);
        if let (true, Some(pour)) = (cloaked, &it.pour) {
            let size = (pour.path.win.w as i32, pour.path.win.h as i32);
            // A guessed frame may be another than the one it returns to: that
            // one is waited for. One in the air has its place already.
            let sure = it.record.outer.is_some() || self.runs.iter().any(|r| r.hwnd == h && r.flow.is_some());
            let ready = sure && it.record.valid(h) && self.kept(target.raw).is_some_and(|p| (p.w, p.h) == size);
            if !ready && self.printer.is_some() && self.ensure_warp(screen, at) {
                self.runs.retain(|r| r.hwnd != h);
                self.request_restore(target, activate_from);
                let now = Instant::now();
                let pose = it.record.pose();
                self.waking.push(Waking { it, since, latency, screen, at, asked: now, pose, last: None, waiting: false, next: now });
                return true;
            }
        }
        let started = self.start(it, Dir::Restore, "dock", true, latency, screen, at);
        self.runs.retain(|r| r.hwnd != h);
        let mut run = match started {
            Ok(r) => r,
            Err(e) => {
                trace(format!("scale restore: {e}, restored without the effect"));
                self.cloaks.show(h);
                return false;
            }
        };
        run.activate_from = activate_from;
        if cloaked {
            // Now, so that it is drawn by the time the picture is over it.
            run.cloaked = true;
            run.asked = Some(Instant::now());
            self.request_restore(target, activate_from);
        }
        if !self.show_stage(&[&run], Duration::ZERO) {
            trace("scale: compositor could not start the cover, using normal restore");
            self.cloaks.show(h);
            return cloaked;
        }
        Self::first_frame_trace(&run, "restore", since);
        self.begin_now(&mut run);
        self.runs.push(run);
        true
    }

    /// Windows that come back under a cloak without a picture: takes one as
    /// soon as they have drawn themselves and sends them on their way.
    fn wake_up(&mut self) {
        let Some(printer) = &self.printer else { return };
        let prints: Vec<Print> = printer.got.try_iter().collect();
        for (raw, frame, px) in prints {
            let Some(i) = self.waking.iter().position(|w| w.it.record.target.raw == raw) else { continue };
            self.waking[i].waiting = false;
            let Some(px) = px else { continue };
            let mut w = self.waking.remove(i);
            let took = ms(w.asked);
            if let Err(e) = self.take_off(&mut w, frame, Some(px)) {
                trace(format!("genie restore: {e}, the window is shown as it is"));
            } else {
                trace(format!("genie restore: no picture was kept, one of {}x{} taken under the cloak in {took:.0} ms", frame.w, frame.h));
            }
        }
        let now = Instant::now();
        let mut late = Vec::new();
        let mut ready = Vec::new();
        for (i, w) in self.waking.iter_mut().enumerate() {
            let max = PICTURE_MAX_S + if w.pose.mended { POSE_MAX.as_secs_f32() } else { 0.0 };
            if w.it.record.target.current().is_none() || now.duration_since(w.asked).as_secs_f32() > max {
                late.push(i);
                continue;
            }
            if w.waiting || now < w.next || !w.it.record.target.back() || !w.pose.right(w.it.hwnd) {
                continue;
            }
            let Some(frame) = winops::frame_rect(w.it.hwnd).filter(|f| f.w > 0 && f.h > 0) else { continue };
            w.next = now + PICTURE_AGAIN;
            let raw = w.it.record.target.raw;
            if self.pictures.iter().any(|p| p.0 == raw && (p.1.w, p.1.h) == (frame.w, frame.h)) {
                // The picture of its minimize will do, once it stands still.
                if w.last.replace(frame) == Some(frame) {
                    ready.push((raw, frame));
                }
                continue;
            }
            w.waiting = self.printer.as_ref().is_some_and(|p| p.ask.send((raw, frame)).is_ok());
        }
        for i in late.into_iter().rev() {
            self.waking.remove(i);
            trace("genie restore: the window did not draw itself in time, shown as it is");
        }
        for (raw, frame) in ready {
            let Some(i) = self.waking.iter().position(|w| w.it.record.target.raw == raw) else { continue };
            let mut w = self.waking.remove(i);
            if let Err(e) = self.take_off(&mut w, frame, None) {
                trace(format!("genie restore: {e}, the window is shown as it is"));
            }
        }
    }

    /// `px`: the window as it has just drawn itself; None: its picture is kept.
    fn take_off(&mut self, w: &mut Waking, frame: WinRect, mut px: Option<Vec<u8>>) -> Result<(), String> {
        // Where it is now, not where it was expected.
        let record = DockFrame::shown(w.it.hwnd).ok_or("window gone")?;
        let mut pour = w.it.pour.take().ok_or("no path")?;
        if let (Some(r), Some(px)) = (pour.corners.filter(|_| !record.maximized()), &mut px) {
            genie::round_corners(px, frame.w as usize, frame.h as usize, r);
        }
        pour.path.win = genie::Rect { x: frame.x as f32, y: frame.y as f32, w: frame.w as f32, h: frame.h as f32 };
        pour.pixels = px;
        let it = Item { hwnd: w.it.hwnd, record, path: None, pour: Some(pour) };
        let mut run = self.start(it, Dir::Restore, "dock", true, w.latency, w.screen, w.at)?;
        run.cloaked = true;
        run.back = true;
        run.pose = w.pose;
        run.asked = Some(w.asked);
        if !self.show_stage(&[&run], Duration::ZERO) {
            return Err("no first frame".into());
        }
        Self::first_frame_trace(&run, "restore", w.since);
        self.begin_now(&mut run);
        self.runs.push(run);
        Ok(())
    }

    fn arm(&mut self, it: Item, screen: (i32, i32), at: Place, latency: f32) -> bool {
        self.armed = None;
        if self.room() == 0 {
            return false;
        }
        match self.start(it, Dir::Minimize, "title-bar button", false, latency, screen, at) {
            Ok(r) => {
                self.armed = Some(r);
                true
            }
            Err(e) => {
                trace(format!("scale: minimize button pressed, {e}"));
                false
            }
        }
    }

    fn fire(&mut self, h: HWND, aim: Option<Aim>, via: &'static str, since: Instant, ours: bool, latency: f32) -> bool {
        let Some(mut run) = self.armed.take_if(|r| r.hwnd == h) else { return false };
        run.via = via;
        run.visible = true;
        run.latency_ms = latency;
        if let Some(aim) = aim {
            if let Some(f) = &mut run.flow {
                f.path = aim.genie;
            }
            run.path = aim.scale.unwrap_or(run.path);
        }
        // Placed again: the window may have moved since the press.
        if let Some(f) = winops::frame_rect(h).filter(|_| !winops::is_minimized(h)) {
            run.move_to(f);
            if let Some((size, c)) = live_layout(h).filter(|(size, _)| *size == run.src) {
                run.src = size;
                run.crop = c;
            }
        }
        run.show_still(self.overlay.as_ref());
        if run.failed || !self.show_stage(&[&run], if ours { LAND_MAX } else { LAND_HELD }) {
            return false;
        }
        Self::first_frame_trace(&run, "minimize", since);
        if ours {
            run.cloaked = self.cloaks.hide(h);
            run.asked = Some(Instant::now());
            run.target.minimize();
        }
        if run.cloaked || winops::is_minimized(h) {
            self.begin_now(&mut run);
        } else {
            run.waiting = Some(Instant::now());
        }
        self.runs.retain(|r| r.hwnd != h);
        self.runs.push(run);
        true
    }

    /// One frame of every running animation, for the vblank it is shown at.
    fn step(&mut self) {
        let (mut target, period) = self.clock.target();
        if self.paced() {
            if !self.warp.as_ref().is_some_and(|w| w.credit) {
                // Woken by a command: the last frame is still on its way.
                return;
            }
            // The swap chain takes one frame each vblank, however early in it.
            // Further ahead, nothing is shown and the signals mean nothing.
            let next = self.last_target + period;
            if next > target && next <= target + period {
                target = next;
            }
        }
        if target <= self.last_target {
            // Woken again (a command) within the frame already placed.
            return;
        }
        self.last_target = target;
        self.period = period;
        let now = self.clock.now();
        let ov = self.overlay.as_ref();
        let mut gone = Vec::new();
        let mut activate = Vec::new();
        for (i, r) in self.runs.iter_mut().enumerate() {
            if r.target.current().is_none() {
                trace(format!("scale: window closed during its {:?}", r.dir));
                gone.push(i);
                continue;
            }
            if r.dir == Dir::Restore && !r.cloaked && r.shown_at.is_none() && r.activate_from
                .is_some_and(|from| hwnd_to_isize(unsafe { GetForegroundWindow() }) != from)
            {
                trace("scale restore cancelled: foreground changed");
                gone.push(i);
                continue;
            }
            if r.dir == Dir::Restore && !r.cloaked && r.shown_at.is_none() && !winops::is_minimized(r.hwnd) {
                // Alt+Tab or the application restored it in the meantime:
                // remove the overlay instead of animating an already visible window.
                gone.push(i);
                continue;
            }
            if r.failed {
                if r.dir == Dir::Restore && !r.cloaked && r.shown_at.is_none() {
                    activate.push((r.target, r.activate_from));
                }
                gone.push(i);
                continue;
            }
            // The cloak stays on until the picture is in the Dock: taking it
            // off means work for the compositor, in the middle of the flight.
            if r.dir == Dir::Minimize {
                if winops::is_minimized(r.hwnd) {
                    r.away = true;
                } else if r.away && r.cloaked {
                    trace("scale: window brought back by something else during its minimize, effect dropped");
                    gone.push(i);
                    continue;
                } else if !r.away && r.asked.is_some_and(|a| a.elapsed() > REFUSED) {
                    r.asked = None;
                    trace("scale: the window ignored the minimize command, minimized directly");
                    winops::minimize(r.hwnd);
                }
            }
            if r.cloaked && r.dir == Dir::Restore {
                r.back = r.target.back() && r.pose.right(r.hwnd);
                if r.back {
                    // It may not come back quite where it was.
                    if let Some(f) = winops::frame_rect(r.hwnd).filter(|&f| r.over != Some(f) && r.near(f)) {
                        r.over = Some(f);
                        r.move_to(f);
                    }
                } else if !r.target.back() && r.asked.is_some_and(|a| a.elapsed().as_secs_f32() > RETURN_MAX_S) {
                    trace("scale restore: the window did not come back, dropped");
                    gone.push(i);
                    continue;
                }
            }
            r.worst_gap = r.worst_gap.max(now - r.last_step);
            r.last_step = now;
            r.refresh_source();
            if let Some(w) = r.waiting {
                let waited = w.elapsed().as_secs_f32();
                if winops::is_minimized(r.hwnd) {
                    r.waiting = None;
                    r.begin(target, now, self.clock.early);
                    trace(format!("scale: window minimized {:.0} ms after its thumbnail covered it ({})", waited * 1000.0, r.via));
                } else if waited > WAIT_S {
                    trace(format!("scale: window not minimized {:.0} ms after the thumbnail ({}), dropped", waited * 1000.0, r.via));
                    gone.push(i);
                    continue;
                }
                if r.waiting.is_none() {
                    // The window's own shadow has gone with it.
                    r.show_at(ov, 0.0);
                } else {
                    // Kept in place over the window; the crop may have changed.
                    r.show_still(ov);
                }
                continue;
            }
            if let Some(s) = r.shown_at {
                // Restore, at rest: the window is coming back under the last frame.
                let e = s.elapsed().as_secs_f32();
                let shown = !winops::is_minimized(r.hwnd) && unsafe { IsWindowVisible(r.hwnd) }.as_bool();
                if shown {
                    r.seen += 1;
                }
                let frame = winops::frame_rect(r.hwnd).filter(|_| shown);
                if shown && r.seen > 1 && frame.is_some_and(|f| !r.near(f)) {
                    trace("scale restore: the window changed its size under the last frame, uncovered at once");
                    gone.push(i);
                } else if shown && (r.seen == 1 || frame != r.over) {
                    // Onto the window's real frame, so taking the thumbnail
                    // away changes nothing on screen; any offset shows here
                    // either way and is traced.
                    if let Some(f) = frame.filter(|&f| r.near(f)) {
                        r.move_to(f);
                    }
                    r.over = frame;
                    r.show_still(ov);
                } else if r.seen >= UNCOVER_FRAMES && e >= UNCOVER_S {
                    if let Some(f) = &mut r.flow {
                        let since = r.uncovering.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
                        f.opacity = 1.0 - since / DISSOLVE_S;
                        if f.opacity > 0.0 {
                            continue;
                        }
                    }
                    let last = r.last_frame.map(rect_text).unwrap_or_else(|| "?".into());
                    let off = match (r.last_frame, winops::frame_rect(r.hwnd)) {
                        (Some(l), Some(f)) => {
                            let (dx, dy) = ov.map_or((0, 0), Overlay::origin);
                            let l = RECT { left: l.left + dx, top: l.top + dy, right: l.right + dx, bottom: l.bottom + dy };
                            format!(
                                "{},{} size {},{}",
                                f.x - l.left,
                                f.y - l.top,
                                f.w - (l.right - l.left),
                                f.h - (l.bottom - l.top)
                            )
                        }
                        _ => "?".into(),
                    };
                    let borders = live_layout(r.hwnd).map(|(_, c)| crop_text(c)).unwrap_or_else(|| "?".into());
                    trace(format!(
                        "scale restore end: uncovered after {:.0} ms; last frame {last} (overlay px), window frame off by {off}, crop {} vs window borders {borders}; {}",
                        e * 1000.0,
                        crop_text(r.crop),
                        r.stats(&self.clock, period)
                    ));
                    gone.push(i);
                } else if e > UNCOVER_MAX_S {
                    trace(format!(
                        "scale restore end: window not seen shown after {:.0} ms, gave up; {}",
                        e * 1000.0,
                        r.stats(&self.clock, period)
                    ));
                    gone.push(i);
                }
                continue;
            }
            let Some(ticks) = r.pace.as_mut().and_then(|p| p.frame(target, period)) else { continue };
            let t = self.clock.secs(ticks);
            match r.dir {
                Dir::Minimize if t >= r.duration() => {
                    trace(format!("scale minimize end via {}: {:.0} ms; {}", r.via, t * 1000.0, r.stats(&self.clock, period)));
                    gone.push(i);
                    continue;
                }
                Dir::Restore if t >= r.duration() && r.cloaked => {
                    r.count();
                    r.show_at(ov, r.duration());
                    if r.back && std::mem::replace(&mut r.rest, r.back) {
                        if let Some(w) = self.warp.as_ref().filter(|_| r.flow.is_some()) {
                            let (since, before) = (Instant::now(), w.progress());
                            w.land(LAND_MAX);
                            trace(format!("genie restore: last frame on screen after {:.0} ms more (sent, shown: {before:?} {:?})", since.elapsed().as_secs_f32() * 1000.0, w.progress()));
                        }
                        self.cloaks.show(r.hwnd);
                        r.cloaked = false;
                        r.last_frame = ov.filter(|_| r.thumb.is_some()).map(|o| o.dest(r.path.win));
                        r.shown_at = Some(Instant::now());
                        trace(format!("scale restore: last frame at {:.0} ms, window uncovered under it", t * 1000.0));
                    }
                    continue;
                }
                Dir::Restore if t >= r.duration() => {
                    if Placement::read(r.hwnd) != Some(r.stamp) || !dock_animation_allowed() {
                        // Do the ordinary requested restore, not a thumbnail
                        // handoff to an obsolete monitor or display scale.
                        activate.push((r.target, r.activate_from));
                        gone.push(i);
                        continue;
                    }
                    r.count();
                    r.show_at(ov, t);
                    r.last_frame = ov.filter(|_| r.thumb.is_some()).map(|o| o.dest(r.path.win));
                    activate.push((r.target, r.activate_from));
                    r.shown_at = Some(Instant::now());
                    trace(format!("scale restore: last frame at {:.0} ms, window restore sent", t * 1000.0));
                    continue;
                }
                _ => r.count(),
            }
            r.show_at(ov, t);
        }
        for i in gone.into_iter().rev() {
            // Dropping the run unregisters its thumbnail.
            self.runs.remove(i);
        }
        if self.warp.as_ref().is_some_and(Warp::shown) {
            self.pour(&[]);
        }
        for (target, from) in activate {
            self.request_restore(target, from);
        }
    }

    /// The frames of the Genie set the pace.
    fn paced(&self) -> bool {
        self.warp.as_ref().is_some_and(Warp::shown) && self.runs.iter().any(|r| r.flow.is_some())
    }

    /// Waits for the next frame's turn, or until `wake` is set.
    fn wait(&mut self, wake: &Handle) {
        /// The surface may stop taking frames (the display went to sleep).
        const LOST_MS: u32 = 100;
        let paced = self.paced();
        let Some(w) = self.warp.as_mut().filter(|w| paced && !w.credit) else {
            return self.clock.wait_frame(wake);
        };
        let r = unsafe { MsgWaitForMultipleObjectsEx(Some(&[wake.0, w.ready]), LOST_MS, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        w.credit = r.0 == WAIT_OBJECT_0.0 + 1 || r == WAIT_TIMEOUT;
        if w.credit {
            w.settle();
        }
    }

    /// Nothing is playing: the surfaces go, and the pictures of windows that
    /// are not in the Dock (restored, closed, or never minimized after all).
    fn finish(&mut self) {
        let armed = self.armed.as_ref().map(|r| hwnd_to_isize(r.hwnd));
        self.pictures.retain(|p| Some(p.0) == armed || winops::is_minimized(hwnd_from_isize(p.0)));
        if let Some(o) = &mut self.overlay {
            o.hide();
        }
        if let Some(w) = &mut self.warp {
            w.hide();
        }
    }

    fn run(mut self, rx: Receiver<Msg>, wake: Arc<Handle>) {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            // The scheduler keeps a share of the processor for such threads.
            let mut task = 0;
            let _ = AvSetMmThreadCharacteristicsW(w!("Games"), &mut task);
        }
        self.printer = Printer::new(wake.clone());
        let mut msg = MSG::default();
        loop {
            // The overlay's messages (and any sent by other apps) arrive here.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            loop {
                match rx.try_recv() {
                    Ok(m) => {
                        if !self.handle(m) {
                            return self.stop();
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return self.stop(),
                }
            }
            if !self.runs.is_empty() {
                self.step();
            }
            if !self.waking.is_empty() {
                self.wake_up();
            }
            if self.cloaks.any() {
                let (runs, waking) = (&self.runs, &self.waking);
                self.cloaks.sweep(|h| {
                    runs.iter().any(|r| r.cloaked && hwnd_to_isize(r.hwnd) == h) || waking.iter().any(|w| w.it.record.target.raw == h)
                });
            }
            if self.runs.is_empty() && self.waking.is_empty() {
                self.finish();
            }
            self.publish();
            if self.runs.is_empty() && !self.waking.is_empty() {
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[wake.0]), 4, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            } else if self.runs.is_empty() {
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[wake.0]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            } else {
                self.wait(&wake);
            }
        }
    }

    /// Thumbnails go before the overlay they are drawn in, all on this thread.
    fn stop(&mut self) {
        self.armed = None;
        self.waking.clear();
        self.cloaks.sweep(|_| false);
        self.runs.clear();
        self.overlay = None;
        self.pictures.clear();
        self.warp = None;
        self.publish();
    }
}

// ---------------------------------------------------------------------------
// The UI thread's side

struct Link {
    tx: Sender<Msg>,
    wake: Arc<Handle>,
    thread: JoinHandle<()>,
}

pub struct Scale {
    /// The renderer thread is available; Windows' motion policy is checked
    /// again for each Dock action.
    pub enabled: bool,
    at: Place,
    link: Option<Link>,
    shared: Arc<Mutex<Shared>>,
    parked: VecDeque<DockFrame>,
    /// Where the tiles of the windows on their way were last said to be.
    followed: Vec<(isize, genie::Rect)>,
}

impl Scale {
    /// `notify`: the UI thread's window, for `WM_APP_SCALE`.
    pub fn new(dock: HWND, notify: HWND) -> Scale {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let link = Self::spawn(dock, notify, shared.clone())
            .inspect_err(|e| log(format!("minimize effect: its thread failed to start ({e})")))
            .ok();
        Scale { enabled: link.is_some(), at: Place::default(), link, shared, parked: VecDeque::new(), followed: Vec::new() }
    }

    fn spawn(dock: HWND, notify: HWND, shared: Arc<Mutex<Shared>>) -> Result<Link, String> {
        let wake = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_err(|e| format!("CreateEvent failed ({})", hr(&e)))?;
        let wake = Arc::new(Handle(wake));
        let (tx, rx) = mpsc::channel::<Msg>();
        let (dock, notify) = (hwnd_to_isize(dock), hwnd_to_isize(notify));
        let w = wake.clone();
        let thread = std::thread::Builder::new()
            .name("scale".into())
            .spawn(move || {
                let host = Host {
                    dock: hwnd_from_isize(dock),
                    notify: hwnd_from_isize(notify),
                    shared,
                    clock: Clock::new(),
                    overlay: None,
                    warp: None,
                    no_warp: false,
                    pictures: Vec::new(),
                    runs: Vec::new(),
                    cloaks: Cloaks::new(),
                    waking: Vec::new(),
                    printer: None,
                    armed: None,
                    taken: Vec::new(),
                    last_target: 0,
                    period: 0,
                };
                host.run(rx, w);
            })
            .map_err(|e| e.to_string())?;
        Ok(Link { tx, wake, thread })
    }

    fn alive(&self) -> Option<&Link> {
        self.link.as_ref().filter(|l| !l.thread.is_finished())
    }

    fn send(&self, cmd: Cmd, screen: (i32, i32)) -> bool {
        let Some(l) = self.alive() else { return false };
        if l.tx.send(Msg { cmd, screen, at: self.at, sent: Instant::now() }).is_err() {
            return false;
        }
        unsafe { SetEvent(l.wake.0) }.is_ok()
    }

    /// One line for the report.
    pub fn describe(&self) -> String {
        let s = lock(&self.shared);
        format!(
            "allowed {}, thread {}, Genie surface {}, pictures kept {}, Scale overlay {}",
            dock_animation_allowed(),
            if self.alive().is_some() { "running" } else { "not running" },
            if s.warp { "ready" } else { "not created" },
            s.pictures.len(),
            if s.overlay { "ready" } else { "not created" }
        )
    }

    /// The Dock's display: its corner on the desktop and its menu bar's height.
    pub fn set_place(&mut self, origin: (i32, i32), top: i32) {
        self.at = Place { x: origin.0, y: origin.1, top };
    }

    /// Minimizes started outside the Dock play the effect too.
    pub fn session(&self) -> bool {
        self.enabled && dock_animation_allowed()
    }

    /// Stops the thread (which unregisters the thumbnails and destroys the
    /// overlay) before Windows' animation is given back.
    pub fn shutdown(&mut self) {
        if let Some(l) = self.link.take() {
            let _ = l.tx.send(Msg { cmd: Cmd::Shutdown, screen: (0, 0), at: Place::default(), sent: Instant::now() });
            unsafe {
                let _ = SetEvent(l.wake.0);
            }
            if l.thread.join().is_err() {
                log("minimize effect: scale thread ended with a panic");
            }
        }
        native_anim::release_min_animate();
    }

    /// A minimize or restore of `h` is playing or queued.
    pub fn busy(&self, h: HWND) -> bool {
        if self.alive().is_none() {
            return false;
        }
        let v = hwnd_to_isize(h);
        let s = lock(&self.shared);
        s.runs.contains(&v) || s.pending.contains(&v)
    }

    /// Creates the surface of the chosen effect ahead of the first animation.
    pub fn prepare(&mut self, screen: (i32, i32), genie: bool) {
        if self.enabled {
            self.send(Cmd::Prepare { genie }, screen);
        }
    }

    /// Minimizes windows into their Dock icon. `already`: Windows has
    /// minimized them (the minimize event); otherwise they are minimized
    /// once the thumbnails cover them. Windows the effect cannot take are
    /// minimized plainly. `since`: when the trigger was handled.
    pub fn minimize(&mut self, items: Vec<Item>, already: bool, screen: (i32, i32), via: &'static str, since: Instant) {
        if items.is_empty() {
            return;
        }
        let targets: Vec<Target> = items.iter().map(|i| i.record.target).collect();
        for item in &items {
            self.park(item.record);
        }
        let hs: Vec<isize> = targets.iter().map(|t| t.raw).collect();
        lock(&self.shared).pending.extend(&hs);
        if !self.send(Cmd::Minimize { items, already, via, since }, screen) {
            lock(&self.shared).pending.retain(|p| !hs.contains(p));
            if !already {
                for target in targets { target.minimize(); }
            }
        }
    }

    fn park(&mut self, record: DockFrame) {
        self.parked.retain(|p| p.target.raw != record.target.raw);
        if self.parked.len() == REMEMBERED_FRAMES {
            self.parked.pop_front();
        }
        self.parked.push_back(record);
    }

    /// Records where a shown window is, so that its effects can play even if
    /// something else minimizes it. `leaving`: it goes into the Dock now, and
    /// this is exactly where it has to come back to.
    pub(super) fn remember(&mut self, hwnd: HWND, leaving: bool) {
        if let Some(mut record) = DockFrame::shown(hwnd) {
            record.outer = record.outer.filter(|_| leaving);
            self.park(record);
        }
    }

    pub(super) fn parked_frame(&self, hwnd: HWND) -> Option<DockFrame> {
        self.parked.iter().copied().find(|f| f.target.raw == hwnd_to_isize(hwnd) && f.holds(hwnd))
    }

    /// Restores `it` out of its Dock icon; false if the effect cannot be
    /// asked for (the caller restores it plainly). Once asked, the scale
    /// thread restores it plainly itself if the effect cannot play.
    /// `activate` brings it to the front.
    pub fn restore(&mut self, it: Item, activate: bool, screen: (i32, i32), since: Instant) -> bool {
        let h = hwnd_to_isize(it.hwnd);
        lock(&self.shared).pending.push(h);
        let activate_from = activate.then(|| hwnd_to_isize(unsafe { GetForegroundWindow() }));
        if self.send(Cmd::Restore { it, activate_from, since }, screen) {
            return true;
        }
        lock(&self.shared).pending.retain(|&p| p != h);
        false
    }

    /// Registers the thumbnail of `it` hidden, for `fire`: the user pressed
    /// a title-bar minimize button and the app minimizes on the release.
    pub fn arm(&mut self, it: Item, screen: (i32, i32)) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(Cmd::Arm { it, reply }, screen) {
            return false;
        }
        match answer.recv_timeout(ARM_WAIT) {
            Ok(ok) => ok,
            Err(RecvTimeoutError::Timeout) => {
                trace(format!("scale: arm not answered in {} ms", ARM_WAIT.as_millis()));
                false
            }
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// Like `arm`, for a press that may still become something else: nobody
    /// waits for it.
    pub fn stage(&mut self, it: Item, screen: (i32, i32)) {
        let (reply, _) = mpsc::sync_channel(1);
        self.send(Cmd::Arm { it, reply }, screen);
    }

    pub fn armed(&self) -> Option<HWND> {
        self.alive()?;
        lock(&self.shared).armed.map(hwnd_from_isize)
    }

    pub fn disarm(&mut self) {
        if lock(&self.shared).armed.is_some() {
            self.send(Cmd::Disarm, (0, 0));
        }
    }

    /// Shows the armed thumbnail over `h` and returns once DWM has composed
    /// it; the window minimizes under it: by itself, or by us (`ours`).
    /// `since`: when the release or the event was handled.
    pub fn fire(&mut self, h: HWND, aim: Option<Aim>, via: &'static str, since: Instant, ours: bool) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(Cmd::Fire { h, aim, via, since, ours, reply }, (0, 0)) {
            return false;
        }
        match answer.recv_timeout(FIRE_WAIT) {
            Ok(ok) => ok,
            Err(RecvTimeoutError::Timeout) => {
                // Still fired, only later than the release.
                trace(format!("scale: fire not answered in {} ms, the release goes on", FIRE_WAIT.as_millis()));
                true
            }
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// The window came back by other means (Alt+Tab, the app itself).
    pub fn restored_elsewhere(&mut self, h: HWND) {
        self.parked.retain(|p| p.target.raw != hwnd_to_isize(h));
        if self.busy(h) || lock(&self.shared).pictures.contains(&hwnd_to_isize(h)) {
            self.send(Cmd::RestoredElsewhere(h), (0, 0));
        }
    }

    /// The Dock moves its tiles (magnification, a tile sliding in) while
    /// windows fly to and from them: `tiles` are those windows' tiles now.
    pub fn follow(&mut self, tiles: Vec<(isize, genie::Rect)>) {
        for &(h, icon) in &tiles {
            if !self.followed.contains(&(h, icon)) {
                self.send(Cmd::Follow { h: hwnd_from_isize(h), icon }, (0, 0));
            }
        }
        self.followed = tiles;
    }

    pub fn playing(&self) -> Vec<isize> {
        if self.alive().is_some() { lock(&self.shared).playing() } else { Vec::new() }
    }

    /// `WM_APP_SCALE` on the UI thread: a restore has played, or the windows
    /// on their way have changed.
    pub fn on_message(&self) {
        let requests = std::mem::take(&mut lock(&self.shared).bring_forward);
        for (target, from) in requests { target.restore(Some(from)); }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;

    use super::{Pose, hem, undrawn};

    #[test]
    fn a_window_stands_as_it_did() {
        let at = |left: i32| Some(RECT { left, top: 40, right: left + 720, bottom: 557 });
        let pose = |maximized, outer| Pose { maximized, outer, wrong: None, mended: false };
        // Maximized before: back in its normal size is wrong, wherever that is.
        assert!(pose(true, at(0)).stands(true, at(9)) && !pose(true, at(0)).stands(false, at(0)));
        assert!(pose(false, at(0)).stands(false, at(0)) && !pose(false, at(0)).stands(false, at(9)));
        // Not seen as it left: only what Windows knows is asked for.
        assert!(pose(false, None).stands(false, at(9)) && !pose(true, None).stands(false, at(9)));
    }

    #[test]
    fn a_frame_around_a_black_inside_is_not_a_picture_yet() {
        let px = |light: usize| [[250u8, 250, 250, 255].repeat(light), [0u8, 0, 0, 255].repeat(100_000 - light)].concat();
        assert!(undrawn(&px(0)) && undrawn(&px(5_000)) && undrawn(&px(100_000)));
        // A dark program is not black.
        let dark = [[250u8, 250, 250, 255].repeat(5_000), [12u8, 12, 12, 255].repeat(95_000)].concat();
        assert!(!undrawn(&dark) && !undrawn(&px(70_000)));
    }

    #[test]
    fn the_empty_border_takes_the_colour_inside_it() {
        let (w, h) = (6, 5);
        let mut px = [0u8, 0, 0, 255].repeat(w * h);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                px[(y * w + x) * 4..][..3].copy_from_slice(&[x as u8 * 10, 200, 9]);
            }
        }
        // A border the window has drawn itself stays.
        px[2 * w * 4..][..3].copy_from_slice(&[1, 2, 3]);
        hem(&mut px, w, h);
        let at = |x: usize, y: usize| [px[(y * w + x) * 4], px[(y * w + x) * 4 + 1], px[(y * w + x) * 4 + 2]];
        assert_eq!([at(0, 1), at(0, 2), at(5, 3), at(3, 0), at(2, 4), at(0, 0), at(5, 4)], [[10, 200, 9], [1, 2, 3], [40, 200, 9], [30, 200, 9], [20, 200, 9], [10, 200, 9], [40, 200, 9]]);
    }
}
