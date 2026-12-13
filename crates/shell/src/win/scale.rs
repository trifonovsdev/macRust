//! Minimize into a Dock icon and restore out of it with the macOS Scale
//! effect (`macrust_ui::scale`). DWM draws it: a thumbnail of the window
//! (DwmRegisterThumbnail) in a click-through overlay just below the Dock is
//! placed exactly over the window, and its destination rect is moved toward
//! the icon once per display refresh. No pixels pass through the CPU and the
//! content is the window's own, so there is nothing to capture, cache or
//! match, and every minimize and restore we start plays the same way.
//!
//! Thread: the overlay and every thumbnail live on the "scale" thread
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
//! Minimize/restore are initiated only by an explicit Dock gesture. The
//! thumbnail covers the shown window before the ordinary minimize request.
//! Restore covers its measured pre-minimize frame, never a guess at the
//! workspace geometry. While a target is already being restored elsewhere,
//! drop the thumbnail instead of animating over a visible window.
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
//! Automatic title-bar interception is not enabled. Explicit Dock actions
//! can use this thumbnail only when native minimize/restore animation is
//! already off and client animation is allowed. It never changes either
//! global setting or the other program's DWM attributes.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use macrust_ui::WinRect;
use macrust_ui::dock_motion::{Effect, Preference, Route, Trigger};
use macrust_ui::dock_warp::{self, Edges, Warp};
use macrust_ui::scale::{self, Crop, Dir, Pacing, Path, Rect};
use windows::Win32::Foundation::{CloseHandle, COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_TRANSITIONS_FORCEDISABLED, DWM_THUMBNAIL_PROPERTIES, DWM_TIMING_INFO, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
    DwmFlush, DwmGetCompositionTimingInfo, DwmGetWindowAttribute, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmSetWindowAttribute, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetDC, GetMonitorInfoW, GetPixel, ReleaseDC, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
    RDW_ERASE, RDW_ERASENOW, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation, TokenIsAppContainer, TokenUIAccess};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, CreateEventW, CreateWaitableTimerExW, GetCurrentThread, INFINITE, SetEvent,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowDisplayAffinity, GetWindowPlacement, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, LWA_ALPHA,
    LWA_COLORKEY, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, ShowWindowAsync, TranslateMessage, WINDOWPLACEMENT, WM_APP, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WindowFromPoint,
};
use windows::core::{PCWSTR, w};

use super::genie;
use super::util::{hwnd_from_isize, hwnd_to_isize, log, trace};
use super::winops;

/// Only a wake-up; the UI thread drains its own validated restore queue.
pub const WM_APP_SCALE: u32 = WM_APP + 19;

/// More windows than this at once (Win+M) minimize without it.
const MAX_RUNS: usize = 8;
const REMEMBERED_FRAMES: usize = 64;
const WARP_SETUP_LIMIT: Duration = Duration::from_millis(32);
const WARP_PASSIVE_WAIT: Duration = Duration::from_millis(55);
const WARP_SOURCE_TTL: Duration = Duration::from_secs(60);
const WARP_READY_LIMIT: usize = 8;
/// A thumbnail shown over a window waits this long for the window to minimize.
const WAIT_S: f32 = 0.4;
/// Restore: frames the window must be seen shown before its thumbnail goes.
const UNCOVER_FRAMES: u32 = 2;
/// Restore: the last frame stays at most this long over a window not shown.
const UNCOVER_MAX_S: f32 = 0.5;
/// The overlay's background, keyed out. Not black: DWM may key thumbnail
/// pixels too (unverified), and pure black is common in dark windows.
const KEY: COLORREF = COLORREF(0x0001_0001);
/// The UI thread waits at most this long for `arm`. The scale thread
/// answers within a frame or two (it may be inside DwmFlush).
const ARM_WAIT: Duration = Duration::from_millis(100);
/// `fire` runs while the mouse hook holds the release (minbutton.rs gives
/// it 60 ms in all).
const FIRE_WAIT: Duration = Duration::from_millis(50);
/// winnt.h TIMER_ALL_ACCESS.
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;

pub(super) fn direct_trigger(via: &str) -> Trigger {
    match via {
        "dock" => Trigger::Dock,
        "menu" => Trigger::MacRustMenu,
        _ => Trigger::Other,
    }
}

fn route(trigger: Trigger, preference: Preference, renderer_ready: bool) -> Route {
    Route::choose(trigger, preference, super::system::animation_effects_enabled(),
        genie::spi_min_animate(), renderer_ready)
}

pub(super) fn dock_animation_allowed() -> bool {
    route(Trigger::Dock, Preference::default(), true).uses_effect()
}

fn preference(setting: &AtomicU8) -> Preference {
    Preference::decode(setting.load(Ordering::Acquire))
}

/// The smoke test supplies a known window of its own separate Finder child.
/// Register it while hidden; no source attribute, visibility or pixels are
/// touched. A runner that cannot supply a thumbnail is a native fallback.
#[cfg(test)]
pub(super) fn probe_thumbnail(source: HWND) -> Result<(i32, i32), String> {
    let stage = Overlay::new(64, 64, 0)?;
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

/// Created, used and destroyed on the scale thread only.
struct Overlay {
    hwnd: HWND,
    w: i32,
    h: i32,
    /// Rows above this stay out of the window: a window covering the whole
    /// monitor makes Explorer announce a full-screen app and hide our bars.
    top: i32,
    shown: bool,
}

impl Overlay {
    fn new(w: i32, h: i32, top: i32) -> Result<Overlay, String> {
        let top = top.clamp(0, h - 1);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                overlay_class(),
                w!("macRust scale"),
                WS_POPUP,
                0,
                top,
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
            Ok(Overlay { hwnd, w, h, top, shown: false })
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
        RECT { left: l, top: t - self.top, right: rr, bottom: b - self.top }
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
#[derive(Clone, Copy, PartialEq, Eq)]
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
            winops::minimize(h);
        }
    }

    fn restore(self, activate_from: Option<isize>) {
        if let Some(h) = self.current().filter(|&h| winops::is_minimized(h)) {
            let activate = match activate_from {
                Some(f) if hwnd_to_isize(unsafe { GetForegroundWindow() }) == f => true,
                Some(_) => return, // A newer foreground gesture wins.
                None => false,
            };
            // SW_SHOWNOACTIVATE can show a normal window; it is not a
            // documented non-activating maximized restore. The UI routes
            // such secondary group members down its ordinary native path.
            if self.maximized && !activate { return; }
            let cmd = if self.maximized { SW_MAXIMIZE } else if activate { SW_RESTORE } else { SW_SHOWNOACTIVATE };
            unsafe { let _ = ShowWindowAsync(h, cmd); }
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

#[derive(Clone, Copy)]
pub(super) struct DockFrame {
    target: Target,
    pub frame: WinRect,
    pub borders: (i32, i32, i32, i32),
    stamp: Placement,
}

impl DockFrame {
    pub fn shown(hwnd: HWND) -> Option<Self> {
        if winops::is_minimized(hwnd) { return None; }
        let mut target = Target::new(hwnd)?;
        target.current()?;
        target.maximized = winops::is_maximized(hwnd);
        Some(Self { target, frame: winops::frame_rect(hwnd)?, borders: winops::borders(hwnd), stamp: Placement::read(hwnd)? })
    }

    fn valid(self, hwnd: HWND) -> bool {
        self.target.current() == Some(hwnd) && Placement::read(hwnd) == Some(self.stamp)
    }
}

/// One external window and its validated placement. No Source HWND
/// appearance or system setting is changed while drawing its thumbnail.
pub struct Item {
    hwnd: HWND,
    record: DockFrame,
    path: Path,
    clip: i32,
}

impl Item {
    pub(super) fn new(record: DockFrame, path: Path, clip: i32) -> Option<Self> {
        let hwnd = record.target.current()?;
        Some(Self { hwnd, record, path, clip })
    }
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

fn foreground_is(hwnd: HWND) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    !fg.is_invalid() && unsafe { GetAncestor(fg, GA_ROOT) } == hwnd
}

pub(super) fn early_win_event(hwnd: HWND, event: u32) -> bool {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        GetLastInputInfo(&mut last).as_bool()
            && !winops::is_minimized(hwnd)
            && dock_warp::early_foreground(event, GetTickCount(), last.dwTime, foreground_is(hwnd))
    }
}

fn protection_clear(hwnd: HWND) -> bool {
    unsafe {
        let mut affinity = u32::MAX;
        let mut cloaked = u32::MAX;
        GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok() && affinity == 0
            && DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4).is_ok()
            && cloaked == 0
    }
}

/// Read-only checks. An unreadable protection state or restricted process
/// is ineligible; we never request broader rights or change its attributes.
fn source_allowed(hwnd: HWND, target: Target) -> bool {
    if target.current() != Some(hwnd) || !super::tracker::is_app_window(hwnd) || !protection_clear(hwnd) {
        return false;
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, target.pid) else { return false };
        let process = Handle(process);
        let mut token = HANDLE::default();
        if OpenProcessToken(process.0, TOKEN_QUERY, &mut token).is_err() { return false; }
        let token = Handle(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        let flag_off = |kind| {
            let mut value = u32::MAX;
            let mut received = 0u32;
            GetTokenInformation(token.0, kind, Some((&mut value as *mut u32).cast()), 4, &mut received).is_ok()
                && received == 4 && value == 0
        };
        GetTokenInformation(token.0, TokenElevation, Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32, &mut size).is_ok()
            && size == size_of::<TOKEN_ELEVATION>() as u32 && elevation.TokenIsElevated == 0
            && flag_off(TokenIsAppContainer) && flag_off(TokenUIAccess)
    }
}

fn edges(r: RECT) -> Edges { Edges { l:r.left, t:r.top, r:r.right, b:r.bottom } }
fn win_rect(r: Edges) -> RECT { RECT {left:r.l, top:r.t, right:r.r, bottom:r.b} }

/// Nine ephemeral visual sentinels. On a user-driven minimize, compare the
/// pixels of the currently foreground, unobscured source with the same
/// positions of our first full cover after the window becomes iconic. No
/// image buffer, disk file or log holds the colours. A flat/invalid source
/// or a substituted/empty compositor frame aborts the effect.
struct Signature {
    points: [POINT; 9],
    colours: [u32; 9],
}

impl Signature {
    fn read(points: &[POINT; 9], target: Option<HWND>) -> Option<[u32; 9]> {
        Self::read_where(points, |p| target.is_none_or(|h|
            unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) } == h))
    }

    fn read_where(points: &[POINT; 9], allowed: impl Fn(POINT) -> bool) -> Option<[u32; 9]> {
        let dc = unsafe { GetDC(None) };
        if dc.is_invalid() { return None; }
        let measured = (|| {
            let mut out = [0u32; 9];
            for (p, colour) in points.iter().zip(&mut out) {
                if !allowed(*p) { return None; }
                let c = unsafe { GetPixel(dc, p.x, p.y) }.0;
                if c > 0x00ff_ffff { return None; }
                *colour = c;
            }
            Some(out)
        })();
        unsafe { let _ = ReleaseDC(None, dc); }
        measured
    }

    fn from_visible(hwnd: HWND, window: Rect) -> Option<Self> {
        if !foreground_is(hwnd) || winops::is_minimized(hwnd) { return None; }
        let (l,t,r,b) = window.edges();
        let points = std::array::from_fn(|i| POINT {
            x: l + (r-l) * (2*(i%3) as i32+1) / 6,
            y: t + (b-t) * (2*(i/3) as i32+1) / 6,
        });
        let colours = Self::read(&points, Some(hwnd))?;
        dock_warp::informative_samples(&colours).then_some(Self { points, colours })
    }

    fn matches_cover(self) -> bool {
        Self::read(&self.points, None).is_some_and(|seen| dock_warp::matching_samples(self.colours, seen))
    }
}

#[derive(Clone, Copy)]
struct VerifiedSource {
    target: Target,
    stamp: Placement,
    size: (i32,i32),
    at: Instant,
}

struct BandCover {
    warp: Warp,
    thumbs: Vec<Thumb>,
    first_signature: Option<Signature>,
    // Direction can change only from the last submitted geometry.
    start_phase: f32,
    phase: f32,
    verified: bool,
    budget_misses: u8,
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

struct Run {
    hwnd: HWND,
    target: Target,
    stamp: Placement,
    thumb: Thumb,
    bands: Option<BandCover>,
    trigger: Trigger,
    observed_foreground: Option<HWND>,
    dir: Dir,
    path: Path,
    /// The thumbnail source's size and the part of it that is the frame.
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
        (self.path.win.w.round() as i32, self.path.win.h.round() as i32)
    }

    fn src_rect(&self) -> RECT {
        let c = self.crop;
        RECT { left: c.l, top: c.t, right: self.src.0 - c.r, bottom: self.src.1 - c.b }
    }

    fn abort_cover(&mut self) {
        self.failed = true;
        if let Some(band) = &mut self.bands {
            band.thumbs.clear();
            band.first_signature = None;
        }
    }

    fn progress(&self, elapsed: f32) -> (f32, bool) {
        match &self.bands {
            Some(b) => dock_warp::phase(self.dir, b.start_phase, elapsed),
            None => (scale::progress(self.dir, elapsed), scale::finished(elapsed)),
        }
    }

    /// The overlay owns each of the registrations. All strips are adjacent
    /// integer rectangles at rest; no cross-process window styles are set.
    fn place(&mut self, ov: &Overlay, e: f32) {
        if self.failed { return; }
        let src = self.src_rect();
        if let Some(bands) = &mut self.bands {
            let work_at = Instant::now();
            let slot = edges(src);
            if !bands.warp.accepts(slot) {
                self.abort_cover();
                return;
            }
            for (i, thumb) in bands.thumbs.iter().enumerate() {
                let part = bands.warp.strip(e, slot, i);
                let mut dest = part.map(|s| win_rect(s.destination)).unwrap_or(RECT {right:1,bottom:1,..Default::default()});
                if part.is_some() {
                    dest.top -= ov.top;
                    dest.bottom -= ov.top;
                }
                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                    rcDestination: dest,
                    rcSource: part.map(|s| win_rect(s.source)).unwrap_or(src),
                    opacity: 255,
                    fVisible: (self.visible && part.is_some()).into(),
                    fSourceClientAreaOnly: false.into(),
                };
                if unsafe { DwmUpdateThumbnailProperties(thumb.0, &props) }.is_err() {
                    trace("external Genie: compositor declined a strip; discarded the cover");
                    self.abort_cover();
                    return;
                }
            }
            bands.phase = e;
            if work_at.elapsed() > Duration::from_millis(7) {
                bands.budget_misses = bands.budget_misses.saturating_add(1);
            } else {
                bands.budget_misses = bands.budget_misses.saturating_sub(1);
            }
            if bands.budget_misses >= 2 {
                trace("external Genie: strip update budget exhausted; discarded the cover");
                self.abort_cover();
            }
            return;
        }

        let dest = ov.dest(scale::frame(&self.path, e));
        let visible = self.visible && dest.right > dest.left && dest.bottom > dest.top;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: dest,
            rcSource: src,
            opacity: 255,
            fVisible: visible.into(),
            fSourceClientAreaOnly: false.into(),
        };
        if let Err(e) = unsafe { DwmUpdateThumbnailProperties(self.thumb.0, &props) } {
            self.failed = true;
            trace(format!("scale: DwmUpdateThumbnailProperties failed ({}) via {}", hr(&e), self.via));
        }
    }

    /// Follows a change of the source's size (a window that has just
    /// minimized may be kept with its shadow; a restored one is live again)
    /// so the frame shown stays the same.
    fn refresh_source(&mut self) {
        let Ok(s) = (unsafe { DwmQueryThumbnailSourceSize(self.thumb.0) }) else {
            if self.bands.is_some() { self.abort_cover(); }
            return;
        };
        let new = (s.cx, s.cy);
        if new == self.src { return; }
        if self.bands.is_some() {
            trace("external Genie: DWM source changed after placement was measured");
            self.abort_cover();
            return;
        }
        if s.cx <= 0 || s.cy <= 0 { return; }
        let (old, was) = (self.src, self.crop);
        let (crop, how) = match live_layout(self.hwnd) {
            Some((size, c)) if size == new => (c, "measured on the shown window"),
            _ => (scale::remap(self.crop, self.src, new), "mapped, frame size kept"),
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
        // A restore also shows its end frame (progress 0) at DURATION_S; a
        // minimize ends by taking the thumbnail away.
        let expected = scale::expected_frames(period_s) + u32::from(self.dir == Dir::Restore);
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

// ---------------------------------------------------------------------------
// Commands from the UI thread

enum Cmd {
    Prepare,
    ApplyPreference,
    Arm { it: Item, reply: SyncSender<bool> },
    Fire { h: HWND, via: &'static str, since: Instant, reply: SyncSender<bool> },
    Disarm,
    Minimize { items: Vec<Item>, already: bool, via: &'static str, since: Instant },
    Restore { it: Item, activate_from: Option<isize>, since: Instant },
    ObserveMinimize { it: Item, event: u32 },
    RestoredElsewhere(HWND),
    Shutdown,
}

struct Msg {
    cmd: Cmd,
    screen: (i32, i32),
    top: i32,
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
    requested: Arc<AtomicU8>,
    clock: Clock,
    overlay: Option<Overlay>,
    runs: Vec<Run>,
    verified: VecDeque<VerifiedSource>,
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
        for h in self.taken.drain(..) {
            if let Some(i) = s.pending.iter().position(|&p| p == h) {
                s.pending.swap_remove(i);
            }
        }
        s.runs = self.runs.iter().map(|r| hwnd_to_isize(r.hwnd)).collect();
        s.armed = self.armed.as_ref().map(|r| hwnd_to_isize(r.hwnd));
        s.overlay = self.overlay.is_some();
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

    fn show_stage(&mut self) -> bool {
        self.overlay.as_mut().is_some_and(|o| o.show(self.dock))
            && unsafe { DwmFlush() }.is_ok()
    }

    fn room(&self) -> usize {
        MAX_RUNS.saturating_sub(self.runs.len())
    }

    fn ensure_overlay(&mut self, screen: (i32, i32), top: i32) -> bool {
        if self.overlay.as_ref().is_none_or(|o| (o.w, o.h, o.top) != (screen.0, screen.1, top.clamp(0, screen.1 - 1))) {
            if self.overlay.as_ref().is_some_and(|o| o.shown) {
                // Never under a running animation: the next one gets it.
                return true;
            }
            self.armed = None;
            self.overlay = None;
            match Overlay::new(screen.0, screen.1, top) {
                Ok(o) => self.overlay = Some(o),
                Err(e) => trace(format!("scale: no overlay: {e}")),
            }
        }
        self.overlay.is_some()
    }

    fn policy(&self, trigger: Trigger) -> Route {
        route(trigger, preference(&self.requested), true)
    }

    fn finish_as_native(&mut self) {
        self.armed = None;
        self.verified.clear();
        let mut restore = Vec::new();
        // Release all thumbnail links and hide our window before asking
        // User32 to restore. A minimize was already sent and isn't replayed.
        for r in std::mem::take(&mut self.runs) {
            if r.dir == Dir::Restore && r.shown_at.is_none() {
                restore.push((r.target, r.activate_from));
            }
        }
        self.finish();
        for (target, from) in restore {
            self.request_restore(target, from);
        }
    }

    /// Returns false on Shutdown.
    fn handle(&mut self, m: Msg) -> bool {
        let latency = ms(m.sent);
        match m.cmd {
            Cmd::ApplyPreference => self.finish_as_native(),
            Cmd::Prepare => {
                let mismatched = self.runs.iter().any(|run| {
                    let want = if run.bands.is_some() { Route::Genie } else { Route::Scale };
                    self.policy(run.trigger) != want
                });
                if !self.policy(Trigger::Dock).uses_effect() || mismatched {
                    self.finish_as_native();
                } else if !self.overlay.as_ref().is_some_and(|o| o.shown) {
                    self.ensure_overlay(m.screen, m.top);
                }
            }
            Cmd::Arm { it, reply } => {
                let ok = self.arm(it, m.screen, m.top, latency);
                self.publish();
                let _ = reply.send(ok);
            }
            Cmd::Fire { h, via, since, reply } => {
                let ok = self.fire(h, via, since, latency);
                self.publish();
                let _ = reply.send(ok);
            }
            Cmd::Disarm => self.armed = None,
            Cmd::Minimize { items, already, via, since } => {
                self.taken.extend(items.iter().map(|it| hwnd_to_isize(it.hwnd)));
                if !already && self.policy(direct_trigger(via)).uses_effect() {
                    self.minimize(items, already, m.screen, m.top, via, since, latency);
                } else if !already {
                    for it in items { it.record.target.minimize() }
                }
            }
            Cmd::Restore { it, activate_from, since } => {
                let target = it.record.target;
                self.taken.push(target.raw);
                if target.current().is_some_and(winops::is_minimized)
                    && (!self.policy(Trigger::Dock).uses_effect()
                        || !self.restore(it, activate_from, m.screen, m.top, since, latency))
                {
                    self.request_restore(target, activate_from);
                }
            }
            Cmd::ObserveMinimize { it, event } => {
                self.taken.push(it.record.target.raw);
                self.observe_minimize(it, event, m.screen, m.top, latency);
            }
            Cmd::RestoredElsewhere(h) => {
                self.verified.retain(|v| v.target.raw != hwnd_to_isize(h));
                let before = self.runs.len();
                self.runs.retain(|r| {
                    !(r.hwnd == h && r.dir == Dir::Minimize
                        && (r.bands.is_some() || r.waiting.is_none()))
                });
                if self.runs.len() != before {
                    trace("scale: window restored elsewhere during its minimize, thumbnail dropped");
                }
            }
            Cmd::Shutdown => return false,
        }
        self.publish();
        true
    }

    /// Registers the thumbnail of `it` and places it at the start of `dir`.
    fn start(&mut self, it: Item, dir: Dir, via: &'static str, visible: bool,
        latency_ms: f32, trigger: Trigger,
    ) -> Result<Run, String> {
        let began = Instant::now();
        let ov = self.overlay.as_ref().ok_or("no overlay")?;
        let hwnd = it.record.target.current().filter(|&h| it.record.valid(h))
            .ok_or("window, screen, or DPI changed before the thumbnail")?;
        let mode = self.policy(trigger);
        if !mode.uses_effect() { return Err("the current user policy requires Windows".into()); }
        let warp = if mode == Route::Genie {
            if !source_allowed(hwnd, it.record.target) {
                return Err("protected, elevated, restricted or unreadable source".into());
            }
            Some(Warp::new(it.path, it.clip, (ov.w, ov.h), ov.top)
                .ok_or("Genie exceeds the same-display geometry or strip budget")?)
        } else {
            None
        };
        let first_signature = if warp.is_some() && dir == Dir::Minimize {
            Some(Signature::from_visible(hwnd, it.path.win).ok_or("source is not a verified visible foreground frame")?)
        } else {
            None
        };
        let thumb = unsafe { DwmRegisterThumbnail(ov.hwnd, hwnd) }
            .map(Thumb)
            .map_err(|e| format!("DwmRegisterThumbnail failed ({})", hr(&e)))?;
        let s = unsafe { DwmQueryThumbnailSourceSize(thumb.0) }
            .map_err(|e| format!("DwmQueryThumbnailSourceSize failed ({})", hr(&e)))?;
        let frame = (it.path.win.w.round() as i32, it.path.win.h.round() as i32);
        if s.cx <= 0 || s.cy <= 0 || s.cx < frame.0 / 2 || s.cy < frame.1 / 2 {
            return Err(format!("source {}x{} for a {}x{} frame, no picture", s.cx, s.cy, frame.0, frame.1));
        }
        let src = (s.cx, s.cy);
        let exact_borders = it.record.borders;
        let tight = if src == frame { (0,0,0,0) } else { exact_borders };
        let crop = if let Some(warp) = warp {
            let crop = scale::crop(src, frame, Some(tight));
            let bounds = Edges { l:crop.l,t:crop.t,r:src.0-crop.r,b:src.1-crop.b };
            if !crop.measured || !warp.accepts(bounds) {
                return Err("DWM cached rectangle is not the measured full source".into());
            }
            crop
        } else {
            match live_layout(it.hwnd) {
                Some((size, c)) if size == src => c,
                _ => {
                    let (l,t,r,b) = exact_borders;
                    let old = (frame.0 + l + r, frame.1 + t + b);
                    if l >= 0 && t >= 0 && r >= 0 && b >= 0 && old != src {
                        scale::remap(Crop { l, t, r, b, measured: true }, old, src)
                    } else { scale::crop(src, frame, Some(exact_borders)) }
                }
            }
        };
        let first = if dir == Dir::Minimize { 0.0 } else { 1.0 };
        let bands = if let Some(warp) = warp {
            if dir == Dir::Restore && !self.verified.iter().any(|v| v.target == it.record.target
                && v.stamp == it.record.stamp && v.size == src && v.at.elapsed() <= WARP_SOURCE_TTL)
            {
                return Err("no recent verified DWM frame from this minimize".into());
            }
            let mut thumbs: Vec<Thumb> = Vec::with_capacity(warp.count());
            for _ in 0..warp.count() {
                if began.elapsed() > WARP_SETUP_LIMIT {
                    return Err("Genie setup missed its time budget".into());
                }
                let id = unsafe { DwmRegisterThumbnail(ov.hwnd, hwnd) }
                    .map_err(|e| format!("separate DWM strip registration failed ({})", hr(&e)))?;
                if id == thumb.0 || thumbs.iter().any(|t| t.0 == id) {
                    return Err("compositor did not provide independent thumbnail strips".into());
                }
                let band = Thumb(id);
                let dims = unsafe { DwmQueryThumbnailSourceSize(band.0) }
                    .map_err(|e| format!("strip has no source frame ({})", hr(&e)))?;
                if (dims.cx,dims.cy) != src { return Err("strip source changed during registration".into()); }
                thumbs.push(band);
            }
            Some(BandCover { warp, thumbs, first_signature, start_phase: first, phase: first,
                verified: dir == Dir::Restore, budget_misses: 0 })
        } else { None };
        let mut run = Run {
            hwnd,
            target: it.record.target,
            stamp: it.record.stamp,
            thumb,
            bands,
            trigger,
            observed_foreground: None,
            dir,
            path: it.path,
            src,
            crop,
            visible,
            pace: None,
            waiting: None,
            via,
            activate_from: None,
            shown_at: None,
            last_frame: None,
            seen: 0,
            latency_ms,
            last_step: 0,
            worst_gap: 0,
            early_at_start: 0,
            failed: false,
        };
        run.place(ov, first);
        if run.failed || run.bands.is_some() && began.elapsed() > WARP_SETUP_LIMIT {
            return Err("first DWM cover unavailable in time".into());
        }
        Ok(run)
    }

    fn observe_minimize(&mut self, it: Item, event: u32, screen: (i32,i32), top: i32, latency: f32) {
        let hwnd = it.hwnd;
        if !self.runs.is_empty() || self.policy(Trigger::ObservedMinimize) != Route::Genie
            || !early_win_event(hwnd, event) || !self.ensure_overlay(screen, top)
        {
            return;
        }
        let Ok(mut r) = self.start(it, Dir::Minimize, "Windows minimize notice", true, latency, Trigger::ObservedMinimize) else { return };
        // This is observation only. If Windows has hidden it before the
        // full cover is ready, do not flash an old image back onto screen.
        if !early_win_event(hwnd, event)
            || self.policy(Trigger::ObservedMinimize) != Route::Genie
            || !self.show_stage()
            || self.policy(Trigger::ObservedMinimize) != Route::Genie
        {
            return;
        }
        r.waiting = Some(Instant::now());
        self.runs.push(r);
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
            "scale {what} via {}: first thumbnail frame {:.1} ms after the trigger (command latency {:.1} ms), window {}, source {}x{}, frame {}x{}, crop {}",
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
        top: i32,
        via: &'static str,
        since: Instant,
        latency: f32,
    ) {
        self.armed = None;
        let mut plain = Vec::new();
        let mut started = Vec::new();
        let ok = self.ensure_overlay(screen, top);
        for it in items {
            let h = it.hwnd;
            let target = it.record.target;
            let busy_warp = self.policy(direct_trigger(via)) == Route::Genie && (!started.is_empty() || !self.runs.is_empty());
            if !ok || started.len() >= self.room() || busy_warp {
                plain.push(target);
                continue;
            }
            self.runs.retain(|r| r.hwnd != h);
            match self.start(it, Dir::Minimize, via, true, latency, direct_trigger(via)) {
                Ok(r) => started.push(r),
                Err(e) => {
                    trace(format!("scale minimize via {via}: {e}, minimized without the effect"));
                    plain.push(target);
                }
            }
        }
        // Only move the real window after the compositor accepted the cover.
        let trigger = direct_trigger(via);
        if !started.is_empty() && (!self.policy(trigger).uses_effect()
            || !self.show_stage() || !self.policy(trigger).uses_effect())
        {
            trace("scale: compositor could not present the first cover, using normal minimize");
            plain.extend(started.drain(..).map(|r| r.target));
            if self.runs.is_empty() { self.finish(); }
        }
        for mut r in started {
                if r.target.current().is_none() { continue; }
                Self::first_frame_trace(&r, "minimize", since);
                if already {
                    self.begin_now(&mut r);
                } else {
                    r.target.minimize();
                    r.waiting = Some(Instant::now());
                }
                self.runs.push(r);
        }
        if !already {
            for target in plain { target.minimize(); }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn restore(&mut self, it: Item, activate_from: Option<isize>, screen: (i32, i32), top: i32, since: Instant, latency: f32) -> bool {
        self.armed = None;
        let h = it.hwnd;
        if self.policy(Trigger::Dock) == Route::Genie {
            if let Some(active) = self.runs.iter_mut().find(|r| r.hwnd == h && r.bands.is_some()) {
                let bands = active.bands.as_mut().expect("checked above");
                if active.dir == Dir::Restore && active.shown_at.is_none() {
                    return true; // one restore; do not stack thumbnails
                }
                if active.dir == Dir::Minimize && bands.verified
                    && active.target == it.record.target && active.stamp == it.record.stamp
                    && winops::is_minimized(h)
                {
                    let (target, period) = self.clock.target();
                    bands.start_phase = bands.phase;
                    active.dir = Dir::Restore;
                    active.waiting = None;
                    active.observed_foreground = None;
                    active.activate_from = activate_from;
                    active.trigger = Trigger::Dock;
                    active.via = "dock reversal";
                    active.begin(target-period, self.clock.now(), self.clock.early);
                    return true;
                }
            }
            if self.runs.iter().any(|r| r.hwnd != h) { return false; }
        }
        if self.room() == 0 || !self.ensure_overlay(screen, top) { return false; }
        self.runs.retain(|r| r.hwnd != h);
        let mut run = match self.start(it, Dir::Restore, "dock", true, latency, Trigger::Dock) {
            Ok(r) => r,
            Err(e) => {
                trace(format!("scale restore: {e}, restored without the effect"));
                return false;
            }
        };
        run.activate_from = activate_from;
        if !self.policy(Trigger::Dock).uses_effect() || !self.show_stage() || !self.policy(Trigger::Dock).uses_effect() {
            trace("scale: compositor or policy declined the cover, using normal restore");
            return false;
        }
        Self::first_frame_trace(&run, "restore", since);
        self.begin_now(&mut run);
        self.runs.push(run);
        true
    }

    fn arm(&mut self, it: Item, screen: (i32, i32), top: i32, latency: f32) -> bool {
        self.armed = None;
        if self.room() == 0 || !self.ensure_overlay(screen, top) {
            return false;
        }
        match self.start(it, Dir::Minimize, "title-bar button", false, latency, Trigger::Other) {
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

    fn fire(&mut self, h: HWND, via: &'static str, since: Instant, latency: f32) -> bool {
        let Some(mut run) = self.armed.take_if(|r| r.hwnd == h) else { return false };
        let Some(ov) = &mut self.overlay else { return false };
        run.via = via;
        run.visible = true;
        run.latency_ms = latency;
        // Placed again: the window may have moved since the press.
        if let Some(f) = winops::frame_rect(h).filter(|_| !winops::is_minimized(h)) {
            run.path.win = Rect { x: f.x as f32, y: f.y as f32, w: f.w as f32, h: f.h as f32 };
            if let Some((size, c)) = live_layout(h).filter(|(size, _)| *size == run.src) {
                run.src = size;
                run.crop = c;
            }
        }
        run.place(ov, 0.0);
        if run.failed || !ov.show(self.dock) || unsafe { DwmFlush() }.is_err() {
            return false;
        }
        Self::first_frame_trace(&run, "minimize", since);
        if winops::is_minimized(h) {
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
        if preference(&self.requested).effect == Effect::Windows {
            self.finish_as_native();
            return;
        }
        let (target, period) = self.clock.target();
        if target <= self.last_target {
            // Woken again (a command) within the frame already placed.
            return;
        }
        self.last_target = target;
        self.period = period;
        let now = self.clock.now();
        let Some(ov) = &self.overlay else {
            for r in std::mem::take(&mut self.runs) {
                if r.dir == Dir::Restore {
                    self.request_restore(r.target, r.activate_from);
                }
            }
            return;
        };
        let mut gone = Vec::new();
        let mut activate = Vec::new();
        let mut verified = Vec::new();
        let mut invalidated = Vec::new();
        let requested = &self.requested;
        for (i, r) in self.runs.iter_mut().enumerate() {
            if r.target.current().is_none() {
                trace(format!("Dock motion: window closed during its {:?}", r.dir));
                invalidated.push(r.target.raw);
                gone.push(i);
                continue;
            }
            if r.dir == Dir::Restore && r.shown_at.is_none() && r.activate_from
                .is_some_and(|from| hwnd_to_isize(unsafe { GetForegroundWindow() }) != from)
            {
                trace("scale restore cancelled: foreground changed");
                gone.push(i);
                continue;
            }
            if r.dir == Dir::Restore && r.shown_at.is_none() && !winops::is_minimized(r.hwnd) {
                // Alt+Tab or the application restored it in the meantime:
                // remove the overlay instead of animating an already visible window.
                gone.push(i);
                continue;
            }
            if r.bands.is_some() && !protection_clear(r.hwnd) { r.abort_cover(); }
            if r.failed {
                if r.dir == Dir::Restore && r.shown_at.is_none() {
                    activate.push((r.target, r.activate_from));
                }
                invalidated.push(r.target.raw);
                gone.push(i);
                continue;
            }
            r.worst_gap = r.worst_gap.max(now - r.last_step);
            r.last_step = now;
            r.refresh_source();
            if r.failed {
                if r.dir == Dir::Restore && r.shown_at.is_none() { activate.push((r.target,r.activate_from)); }
                invalidated.push(r.target.raw);
                gone.push(i);
                continue;
            }
            if r.dir == Dir::Minimize && r.waiting.is_none()
                && r.bands.as_ref().is_some_and(|b| b.verified)
            {
                let fg = unsafe { GetForegroundWindow() };
                if r.observed_foreground.is_some_and(|old| !fg.is_invalid() && fg != old) {
                    gone.push(i);
                    continue;
                }
                if r.observed_foreground.is_none() && !fg.is_invalid() && fg != r.hwnd {
                    r.observed_foreground = Some(fg);
                }
            }
            if let Some(w) = r.waiting {
                let waited = w.elapsed().as_secs_f32();
                if winops::is_minimized(r.hwnd) {
                    if let Some(bands) = &mut r.bands {
                        // Looking at the bounds alone doesn't tell us whether
                        // DWM silently replaced pixels with a blank or an icon.
                        bands.verified = route(r.trigger, preference(requested), true) == Route::Genie
                            && source_allowed(r.hwnd, r.target)
                            && unsafe { DwmFlush() }.is_ok()
                            && bands.first_signature.take().is_some_and(Signature::matches_cover);
                        if !bands.verified {
                            r.abort_cover();
                            trace("external Genie: minimized source did not match the first composed cover; discarded");
                            invalidated.push(r.target.raw);
                            gone.push(i);
                            continue;
                        }
                        let fg = unsafe { GetForegroundWindow() };
                        r.observed_foreground = (!fg.is_invalid() && fg != r.hwnd).then_some(fg);
                        verified.push(VerifiedSource {target:r.target,stamp:r.stamp,size:r.src,at:Instant::now()});
                    }
                    r.waiting = None;
                    let (fresh, period) = self.clock.target();
                    r.begin(fresh-period, self.clock.now(), self.clock.early);
                    trace(format!("scale: window minimized {:.0} ms after its thumbnail covered it ({})", waited * 1000.0, r.via));
                } else if waited > WAIT_S || (r.trigger == Trigger::ObservedMinimize && w.elapsed() > WARP_PASSIVE_WAIT) {
                    trace(format!("scale: window not minimized {:.0} ms after the thumbnail ({}), dropped", waited * 1000.0, r.via));
                    gone.push(i);
                    continue;
                }
                // Kept in place over the window; the crop may have changed.
                if r.bands.is_none() { r.place(ov, 0.0); }
                continue;
            }
            if let Some(s) = r.shown_at {
                // Restore, at rest: the window is coming back under the last frame.
                let e = s.elapsed().as_secs_f32();
                let shown = !winops::is_minimized(r.hwnd) && unsafe { IsWindowVisible(r.hwnd) }.as_bool();
                if shown {
                    if r.bands.is_some() && !winops::frame_rect(r.hwnd).is_some_and(|f| {
                        r.path.win.edges() == (f.x, f.y, f.x + f.w, f.y + f.h)
                    }) {
                        r.abort_cover();
                        invalidated.push(r.target.raw);
                        gone.push(i);
                        continue;
                    }
                    r.seen += 1;
                }
                if shown && r.seen == 1 {
                    // Onto the window's real frame, so taking the thumbnail
                    // away changes nothing on screen; any offset shows here
                    // either way and is traced.
                    if let Some(f) = winops::frame_rect(r.hwnd) {
                        r.path.win = Rect { x: f.x as f32, y: f.y as f32, w: f.w as f32, h: f.h as f32 };
                    }
                    r.place(ov, 0.0);
                } else if r.seen >= UNCOVER_FRAMES {
                    let last = r.last_frame.map(rect_text).unwrap_or_else(|| "?".into());
                    let off = match (r.last_frame, winops::frame_rect(r.hwnd)) {
                        (Some(l), Some(f)) => {
                            let l = RECT { left: l.left, top: l.top + ov.top, right: l.right, bottom: l.bottom + ov.top };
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
            let (phase, done) = r.progress(t);
            match r.dir {
                Dir::Minimize if done => {
                    trace(format!("scale minimize end via {}: {:.0} ms; {}", r.via, t * 1000.0, r.stats(&self.clock, period)));
                    gone.push(i);
                    continue;
                }
                Dir::Restore if done => {
                    if Placement::read(r.hwnd) != Some(r.stamp) || !route(r.trigger, preference(requested), true).uses_effect() {
                        // Do the ordinary requested restore, not a thumbnail
                        // handoff to an obsolete monitor or display scale.
                        activate.push((r.target, r.activate_from));
                        gone.push(i);
                        continue;
                    }
                    r.pace.as_mut().unwrap().shown += 1;
                    r.place(ov, 0.0);
                    if r.failed {
                        activate.push((r.target, r.activate_from));
                        invalidated.push(r.target.raw);
                        gone.push(i);
                        continue;
                    }
                    r.last_frame = Some(ov.dest(r.path.win));
                    activate.push((r.target, r.activate_from));
                    r.shown_at = Some(Instant::now());
                    trace(format!("scale restore: last frame at {:.0} ms, window restore sent", t * 1000.0));
                    continue;
                }
                _ => r.pace.as_mut().unwrap().shown += 1,
            }
            r.place(ov, phase);
            if r.failed {
                if r.dir == Dir::Restore && r.shown_at.is_none() { activate.push((r.target,r.activate_from)); }
                invalidated.push(r.target.raw);
                gone.push(i);
            }
        }
        self.verified.retain(|v| !invalidated.contains(&v.target.raw));
        for v in verified.into_iter().filter(|v| !invalidated.contains(&v.target.raw)) {
            self.verified.retain(|old| old.target.raw != v.target.raw && old.at.elapsed() <= WARP_SOURCE_TTL);
            if self.verified.len() == WARP_READY_LIMIT { self.verified.pop_front(); }
            self.verified.push_back(v);
        }
        for i in gone.into_iter().rev() {
            // Dropping the run unregisters its thumbnail.
            self.runs.remove(i);
        }
        for (target, from) in activate {
            self.request_restore(target, from);
        }
    }

    fn finish(&mut self) {
        if let Some(o) = &mut self.overlay {
            o.hide();
        }
    }

    fn run(mut self, rx: Receiver<Msg>, wake: Arc<Handle>) {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        }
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
            self.publish();
            if self.runs.is_empty() {
                self.finish();
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[wake.0]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            } else {
                self.clock.wait_frame(&wake);
            }
        }
    }

    /// Thumbnails go before the overlay they are drawn in, all on this thread.
    fn stop(&mut self) {
        self.armed = None;
        self.runs.clear();
        self.verified.clear();
        self.overlay = None;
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
    /// Older hook route: false so this version never installs it.
    session: bool,
    top: i32,
    link: Option<Link>,
    shared: Arc<Mutex<Shared>>,
    requested: Arc<AtomicU8>,
    parked: VecDeque<DockFrame>,
}

impl Scale {
    /// `active`: Scale is the chosen effect; otherwise this stays idle.
    /// `notify`: the UI thread's window, for `WM_APP_SCALE`.
    pub fn new(dock: HWND, notify: HWND, active: bool, pref: Preference) -> Scale {
        let mut enabled = active;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let requested = Arc::new(AtomicU8::new(pref.encoded()));
        let link = if enabled {
            match Self::spawn(dock, notify, shared.clone(), requested.clone()) {
                Ok(l) => Some(l),
                Err(e) => {
                    log(format!("minimize effect: scale thread failed to start ({e})"));
                    enabled = false;
                    None
                }
            }
        } else {
            None
        };
        let session = false;
        if active {
            log(format!(
                "minimize effect: scale, {}",
                match enabled {
                    false => "off (no thread)",
                    true => "Dock only if native minimize effects are already off",
                }
            ));
        }
        Scale { enabled, session, top: 0, link, shared, requested, parked: VecDeque::new() }
    }

    fn spawn(dock: HWND, notify: HWND, shared: Arc<Mutex<Shared>>, requested: Arc<AtomicU8>) -> Result<Link, String> {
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
                    requested,
                    clock: Clock::new(),
                    overlay: None,
                    runs: Vec::new(),
                    verified: VecDeque::new(),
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
        if l.tx.send(Msg { cmd, screen, top: self.top, sent: Instant::now() }).is_err() {
            return false;
        }
        unsafe { SetEvent(l.wake.0) }.is_ok()
    }

    pub fn preference(&self) -> Preference {
        preference(&self.requested)
    }

    pub fn set_preference(&mut self, pref: Preference, screen: (i32, i32)) {
        if pref != self.preference() {
            self.requested.store(pref.encoded(), Ordering::Release);
            self.parked.clear();
            self.send(Cmd::ApplyPreference, screen);
            self.prepare(screen);
        }
    }

    pub fn policy(&self, trigger: Trigger) -> Route {
        route(trigger, self.preference(), self.enabled && self.alive().is_some())
    }

    /// One line for the report.
    pub fn describe(&self) -> String {
        format!(
            "scale (DWM thumbnails): preference {}, route {:?}, thread {}, overlay {}",
            self.preference().as_text(),
            self.policy(Trigger::Dock),
            if self.alive().is_some() { "running" } else { "not running" },
            if lock(&self.shared).overlay { "ready" } else { "not created" }
        )
    }

    pub fn set_top(&mut self, px: i32) {
        self.top = px;
    }

    /// Title-bar minimizes play the effect too.
    pub fn session(&self) -> bool {
        self.session
    }

    /// Stops the thread (which unregisters the thumbnails and destroys the
    /// overlay) before Windows' animation is given back.
    pub fn shutdown(&mut self) {
        if let Some(l) = self.link.take() {
            let _ = l.tx.send(Msg { cmd: Cmd::Shutdown, screen: (0, 0), top: 0, sent: Instant::now() });
            unsafe {
                let _ = SetEvent(l.wake.0);
            }
            if l.thread.join().is_err() {
                log("minimize effect: scale thread ended with a panic");
            }
        }
        genie::release_min_animate();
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

    /// Creates the overlay ahead of the first animation.
    pub fn prepare(&mut self, screen: (i32, i32)) {
        if self.enabled {
            self.send(Cmd::Prepare, screen);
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
        if !already && direct_trigger(via) != Trigger::Other {
            for item in &items {
                self.parked.retain(|p| p.target.raw != item.record.target.raw);
                if self.parked.len() == REMEMBERED_FRAMES { self.parked.pop_front(); }
                self.parked.push_back(item.record);
            }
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

    pub fn observe_minimize(&mut self, it: Item, event: u32, screen: (i32,i32)) {
        let key = it.record.target.raw;
        if self.busy(it.hwnd) || self.policy(Trigger::ObservedMinimize) != Route::Genie { return; }
        let record = it.record;
        lock(&self.shared).pending.push(key);
        if !self.send(Cmd::ObserveMinimize {it,event}, screen) {
            lock(&self.shared).pending.retain(|&p| p != key);
            return;
        }
        self.parked.retain(|p| p.target.raw != key);
        if self.parked.len() == REMEMBERED_FRAMES { self.parked.pop_front(); }
        self.parked.push_back(record);
    }

    pub(super) fn parked_frame(&self, hwnd: HWND) -> Option<DockFrame> {
        self.parked.iter().copied().find(|f| f.target.raw == hwnd_to_isize(hwnd) && f.valid(hwnd))
    }

    /// Restores `it` out of its Dock icon; false if the effect cannot be
    /// asked for (the caller restores it plainly). Once asked, the scale
    /// thread restores it plainly itself if the effect cannot play.
    /// `activate` brings it to the front.
    pub fn restore(&mut self, it: Item, activate: bool, screen: (i32, i32), since: Instant) -> bool {
        if it.record.target.maximized && !activate { return false; }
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
    /// it; the window minimizes under it. `since`: when the release or the
    /// event was handled.
    pub fn fire(&mut self, h: HWND, via: &'static str, since: Instant) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(Cmd::Fire { h, via, since, reply }, (0, 0)) {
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
        if self.preference().effect == Effect::Genie || self.busy(h) {
            self.send(Cmd::RestoredElsewhere(h), (0, 0));
        }
    }

    /// `WM_APP_SCALE` on the UI thread: a restore has played.
    pub fn on_message(&self) {
        let requests = std::mem::take(&mut lock(&self.shared).bring_forward);
        for (target, from) in requests { target.restore(Some(from)); }
    }
}

#[cfg(test)]
mod fixture;
