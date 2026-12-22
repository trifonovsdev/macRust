//! A file manager window: a normal resizable top-level window (snap, Alt+Tab,
//! min/max animations) whose caption is replaced by our Tahoe toolbar. The
//! left, right and bottom frames stay (invisible resize borders on Windows
//! 10/11); only the top one is taken into the client area. Everything is
//! drawn on the CPU into a DIB and repainted only when something changed.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use macrust_ui::files::format::Civil;
use macrust_ui::files::layout::View;
use macrust_ui::files::menu;
use macrust_ui::files::model::{self, Column};
use macrust_ui::files::refresh::Gate;
use macrust_ui::files::strings::FileStrings;
use macrust_ui::files::view::deep::SearchCommand;
use macrust_ui::files::view::{Load, vk};
use macrust_ui::files::{Action, Browser, Hit};
use macrust_ui::genie::Dir;
use macrust_ui::gfx::Image;
use macrust_ui::launch::{Anchor, Frame as EntryFrame, Path as EntryPath, Point as DockOrigin};
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::Mods;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, ClientToScreen, DIB_RGB_COLORS, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
    SetDIBitsToDevice,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand, PKEY_AppUserModel_RelaunchDisplayNameResource,
    PKEY_AppUserModel_RelaunchIconResource,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{IDropTarget, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::SystemTimeToFileTime;
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{FOLDERID_Profile, SHStrDupW};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, HTCAPTION, HTCLIENT, HTMAXBUTTON, HTTOP,
    GetForegroundWindow, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_IBEAM, IsIconic, IsWindowVisible, IsZoomed, KillTimer, LoadCursorW, LoadIconW, MINMAXINFO, NCCALCSIZE_PARAMS, SC_MINIMIZE,
    PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXPADDEDBORDER, SM_CYFRAME, SPI_GETWHEELSCROLLLINES, SW_MAXIMIZE,
    SW_HIDE, SW_RESTORE, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, WM_ACTIVATE, WM_APP,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN,
    WM_TIMER, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE,
};
use windows::core::{HSTRING, PCWSTR, w};

use windows::Win32::Graphics::Gdi::{RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow, UpdateWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, LWA_ALPHA, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowLongPtrW,
    WM_ENTERSIZEMOVE, WS_EX_LAYERED,
};
use super::super::settings_win;
use super::super::system;
use super::super::util::{hwnd_from_isize, hwnd_to_isize, known_folder};
use super::dragdrop::DropTarget;
use super::fsenum::{self, Batch, Watcher};
use super::motion::{self, Geometry, TransitionFence};
use super::pacer::{self, Pacer};
use super::popup;
use super::shellmenu::{self, ShellMenu};
use super::shellops::{self, Pick};
use super::{APP_NAME, AUMID, Origin, Shared, trace, with_shared};
use crate::files_logic;

const CLASS: PCWSTR = w!("macRust.Files");
const WM_APP_ENUM: u32 = WM_APP + 10;
const WM_APP_CHANGED: u32 = WM_APP + 11;
// WM_APP + 13 is pacer::MESSAGE.
const WM_APP_COLUMN: u32 = WM_APP + 15;
const WM_APP_SEARCH: u32 = WM_APP + 14;
/// In Win32_UI_Controls, a feature we do not otherwise need.
const WM_MOUSELEAVE: u32 = 0x02A3;
const T_ANIM: usize = 1;
const T_REFRESH: usize = 2;
const T_ENTRANCE: usize = 3;
const T_GENIE_PENDING: usize = 4;
const T_GENIE_WATCHDOG: usize = 5;
const GENIE_WATCHDOG_MS: u32 = 520;
const FIRST_LISTING_BUDGET: Duration = Duration::from_millis(55);
/// A folder that keeps changing (a download in progress) is re-listed at
/// most this often.
const REFRESH_MIN_MS: u128 = 1000;

struct Win {
    hwnd: HWND,
    b: Browser,
    entrance: Option<Entrance>,
    awaiting_genie: Option<PendingOpen>,
    genie: Option<motion::Run>,
    pacer: Option<Pacer>,
    deferred_listing: bool,
    minimized_at: Option<Geometry>,
    minimized_maximized: bool,
    rounds: bool,
    pm: Pixmap,
    bgra: Vec<u32>,
    // A resize allocates an empty buffer; never cover a real window with it.
    bgra_ready: bool,
    generation: u64,
    current: Arc<AtomicU64>,
    tx: Sender<Batch>,
    rx: Receiver<Batch>,
    watcher: Option<Watcher>,
    watched: u64,
    listing: Gate,
    /// Listings for the other columns of the column view, by request number.
    columns: HashMap<u64, String>,
    column_tx: Sender<Batch>,
    column_rx: Receiver<Batch>,
    column_next: u64,
    /// The running search's number; 0 cancels it.
    search: Arc<AtomicU64>,
    search_tx: Sender<fsenum::Found>,
    search_rx: Receiver<fsenum::Found>,
    /// Closed while operations still run for it: hidden until they end.
    closing: bool,
    last_refresh: Option<Instant>,
    last_tick: Instant,
    timer_ms: u32,
    client_pacer: Option<Pacer>,
    client_fast_wanted: bool,
    client_stats: Option<ClientMotionStats>,
    icon_frame: Option<(std::ops::Range<usize>, bool, bool)>,
    tracking: bool,
    zoom_down: bool,
    /// (started, folder listed before in this process)
    opening: Option<(Instant, bool)>,
    surrogate: Option<u16>,
    drop_target: Option<IDropTarget>,
    title: String,
    frames: (u32, f64, f64),
    /// Increases only after GDI successfully writes the real window.
    painted: u64,
}

/// Only submitted Finder client paints, never a claim about DWM FPS.
struct ClientMotionStats {
    kind: &'static str,
    every: Duration,
    shown: u32,
    delayed: u32,
    max_gap: Duration,
    max_work: Duration,
}

impl ClientMotionStats {
    fn new(every: Duration, kind: &'static str) -> Self {
        Self { kind, every, shown: 0, delayed: 0, max_gap: Duration::ZERO, max_work: Duration::ZERO }
    }

    fn sample(&mut self, gap: Duration, work: Duration, shown: bool) {
        self.shown += u32::from(shown);
        self.delayed += u32::from(gap > self.every.mul_f32(1.75));
        self.max_gap = self.max_gap.max(gap);
        self.max_work = self.max_work.max(work);
    }

    fn report(self) {
        if self.shown > 0 {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            trace(format!(
                "finder client pacing [{}]: {} submitted paints, {} late ticks, target {:.1} ms, max gap/work {:.1}/{:.1} ms",
                self.kind, self.shown, self.delayed, ms(self.every), ms(self.max_gap), ms(self.max_work),
            ));
        }
    }
}

thread_local! {
    static WINDOWS: RefCell<HashMap<isize, Rc<RefCell<Win>>>> = RefCell::new(HashMap::new());
}

fn get(hwnd: HWND) -> Option<Rc<RefCell<Win>>> {
    WINDOWS.with(|m| m.borrow().get(&hwnd_to_isize(hwnd)).cloned())
}

pub(super) fn owns(hwnd: HWND) -> bool {
    get(hwnd).is_some()
}

fn all() -> Vec<Rc<RefCell<Win>>> {
    WINDOWS.with(|m| m.borrow().values().cloned().collect())
}

/// Runs `f` with the window and the shared state borrowed; None when either
/// is busy (a re-entrant message while a handler runs).
fn with_win<R>(hwnd: HWND, f: impl FnOnce(&mut Win, &mut Shared) -> R) -> Option<R> {
    let win = get(hwnd)?;
    let mut w = win.try_borrow_mut().ok()?;
    with_shared(|sh| f(&mut w, sh))
}

fn mods() -> Mods {
    let down = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
    Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU) }
}

fn point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as u16 as i16 as i32, ((lp.0 >> 16) & 0xffff) as u16 as i16 as i32)
}

pub(super) fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

/// Local wall-clock time and the local offset from UTC, for the date column.
fn clock() -> (Civil, i64) {
    unsafe {
        let l = GetLocalTime();
        let u = windows::Win32::System::SystemInformation::GetSystemTime();
        let ft = |t: &SYSTEMTIME| {
            let mut f = FILETIME::default();
            let _ = SystemTimeToFileTime(t, &mut f);
            ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as i64
        };
        let offset = ((ft(&l) - ft(&u)) / 10_000_000 + 30) / 60 * 60;
        let now = Civil { year: l.wYear as i32, month: l.wMonth as u32, day: l.wDay as u32, hour: l.wHour as u32, minute: l.wMinute as u32 };
        (now, offset)
    }
}

fn path_hash(p: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.to_lowercase().hash(&mut h);
    h.finish()
}

fn lpwstr(s: &str) -> Option<PROPVARIANT> {
    let p = unsafe { SHStrDupW(&HSTRING::from(s)).ok()? };
    let mut pv = PROPVARIANT::default();
    // PropVariantClear (PROPVARIANT's Drop) frees the CoTaskMem string.
    unsafe {
        let inner = &mut *pv.Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = p;
    }
    Some(pv)
}

/// Window properties that group our windows as one app under its own
/// AppUserModelID, named "Finder", relaunched with `--files`.
fn set_identity(hwnd: HWND) {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let r = (|| -> windows::core::Result<()> {
        let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd)? };
        let props = [
            (&PKEY_AppUserModel_ID, AUMID.to_string()),
            (&PKEY_AppUserModel_RelaunchCommand, format!("\"{exe}\" --files")),
            (&PKEY_AppUserModel_RelaunchDisplayNameResource, APP_NAME.to_string()),
            (&PKEY_AppUserModel_RelaunchIconResource, format!("{exe},0")),
        ];
        for (key, value) in props {
            if let Some(pv) = lpwstr(&value) {
                unsafe { store.SetValue(key, &pv)? };
            }
        }
        unsafe { store.Commit() }
    })();
    if let Err(e) = r {
        trace(format!("identity: property store failed 0x{:08x}", e.code().0));
    }
}

fn set_dark(hwnd: HWND, dark: bool) {
    let v: i32 = dark as i32;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &v as *const _ as *const _, 4);
    }
}

/// Transient alpha redirection on this process's actual Finder window.
struct Entrance {
    transition: TransitionFence,
    ex_style: isize,
    path: EntryPath,
    first_paint: Option<Instant>,
    last: EntryFrame,
}

struct PendingOpen {
    geo: Geometry,
    anchor: Anchor,
    foreground: HWND,
    started: Instant,
}

fn opacity(hwnd: HWND, alpha: u8) -> bool {
    unsafe { SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), alpha, LWA_ALPHA).is_ok() }
}

fn move_entrance(hwnd: HWND, at: DockOrigin) -> bool {
    unsafe {
        SetWindowPos(hwnd, None, at.x, at.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE).is_ok()
    }
}

impl Entrance {
    fn prepare(hwnd: HWND, scale: f32, origin: Option<DockOrigin>) -> Option<Self> {
        let transition = TransitionFence::begin(hwnd)?;
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r).ok()? };
        let rect = macrust_ui::WinRect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top };
        let path = EntryPath::new(rect, origin, scale);
        let last = path.frame(None, false);
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let layered = WS_EX_LAYERED.0 as isize;
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style | layered) };
        if !opacity(hwnd, 0) || !move_entrance(hwnd, last.origin) {
            let _ = opacity(hwnd, 255);
            unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style) };
            let _ = move_entrance(hwnd, path.frame(None, true).origin);
            return None;
        }
        Some(Self { transition, ex_style, path, first_paint: None, last })
    }

    fn teardown(self, hwnd: HWND, reset_pos: bool) {
        if reset_pos {
            let _ = move_entrance(hwnd, self.path.frame(None, true).origin);
        }
        let _ = opacity(hwnd, 255);
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, self.ex_style);
            // Return to normal DWM borders and Snap Layouts. Paint while
            // changing the layering style, not on a later posted WM_PAINT.
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_FRAME | RDW_UPDATENOW);
        }
        self.transition.wait_for_composition();
    }
}

fn stop_entrance(hwnd: HWND, reset_pos: bool) {
    if let Some(Some(e)) = with_win(hwnd, |w, _| w.entrance.take()) {
        unsafe { let _ = KillTimer(Some(hwnd), T_ENTRANCE); }
        e.teardown(hwnd, reset_pos);
    }
}

fn advance_entrance(hwnd: HWND) {
    let Some(Some((prev, next))) = with_win(hwnd, |w, _| {
        let e = w.entrance.as_mut()?;
        let next = e.path.frame(Some(e.first_paint?.elapsed().as_secs_f32()), false);
        Some((std::mem::replace(&mut e.last, next), next))
    }) else {
        stop_entrance(hwnd, true);
        return;
    };
    if next.done
        || (prev.origin != next.origin && !move_entrance(hwnd, next.origin))
        || (prev.alpha != next.alpha && !opacity(hwnd, next.alpha))
    {
        stop_entrance(hwnd, true);
    }
}

fn finish_pending_open(hwnd: HWND, foreground: HWND) {
    // A cancelled pending animation should not reintroduce the native
    // opening transition. This only touches our own newly created HWND.
    let fence = TransitionFence::begin(hwnd);
    let _ = motion::show_real(hwnd, foreground, false);
    if let Some(fence) = fence {
        fence.wait_for_composition();
    }
}

fn stop_genie(hwnd: HWND, handoff: bool) {
    let Some((run, awaiting, pacer, deferred)) = get(hwnd).and_then(|w| {
        let mut w = w.try_borrow_mut().ok()?;
        Some((w.genie.take(), w.awaiting_genie.take(), w.pacer.take(), std::mem::take(&mut w.deferred_listing)))
    }) else { return };
    let had_pacer = pacer.is_some();
    drop(pacer);
    if run.is_some() || awaiting.is_some() || had_pacer {
        unsafe {
            let _ = KillTimer(Some(hwnd), T_GENIE_PENDING);
            let _ = KillTimer(Some(hwnd), T_GENIE_WATCHDOG);
        }
        if handoff {
            if let Some(run) = run.filter(|r| r.dir() == Dir::Restore) {
                run.show(hwnd, || get(hwnd).and_then(|w| w.try_borrow().ok().map(|w| w.painted)).unwrap_or_default());
            } else if let Some(a) = awaiting {
                finish_pending_open(hwnd, a.foreground);
            }
        }
    }
    if deferred {
        // Sorting and adding the remainder of a large directory should not
        // block the animation queue, nor change the layout during handoff.
        unsafe { let _ = PostMessageW(Some(hwnd), WM_APP_ENUM, WPARAM(0), LPARAM(0)); }
    }
}

/// A local folder usually supplies its first batch before the warp starts.
/// Never hold the first frame hostage to a slow disk, cloud or network path.
fn release_pending_genie(hwnd: HWND) {
    let Some(Some(a)) = with_win(hwnd, |w, _| {
        let a = w.awaiting_genie.as_ref()?;
        let ready = w.b.load != Load::Loading || !w.b.list.is_empty() || a.started.elapsed() >= FIRST_LISTING_BUDGET;
        if ready { w.awaiting_genie.take() } else { None }
    }) else { return };
    unsafe { let _ = KillTimer(Some(hwnd), T_GENIE_PENDING); }
    let ok = system::animation_effects_enabled() && a.geo.still_here(hwnd)
        && unsafe { GetForegroundWindow() } == a.foreground
        && start_genie(hwnd, a.geo, a.anchor, None, Dir::Restore, a.foreground);
    if !ok {
        finish_pending_open(hwnd, a.foreground);
    }
}

fn advance_genie(hwnd: HWND, id: usize, failed: bool) {
    let alive = with_win(hwnd, |w, _| {
        let p = w.pacer.as_ref().filter(|p| p.id == id)?;
        let _ack = p.ack_after_paint();
        Some(!failed && w.genie.as_mut().is_some_and(motion::Run::advance))
    }).flatten();
    if alive == Some(false) {
        stop_genie(hwnd, true);
    }
}

fn advance_client(hwnd: HWND, id: Option<usize>, failed: bool) -> bool {
    if !failed && let Some(id) = id
        && with_win(hwnd, |w, _| {
            w.client_pacer.as_ref().is_some_and(|p| p.id == id)
                && w.b.dirty && w.b.needs_quick_look_prepaint()
        }) == Some(true)
    {
        // Raster the first sheet at phase zero. Even if a large photo
        // takes a frame to prepare, the visible entrance starts at zero
        // instead of jumping to catch up with an invisible timeline.
        let began = Instant::now();
        unsafe { let _ = UpdateWindow(hwnd); }
        with_win(hwnd, |w, _| w.last_tick = Instant::now());
        trace(format!("finder quick-look preparation: {:.1} ms", began.elapsed().as_secs_f64() * 1000.0));
    }
    let now = Instant::now();
    let Some(Some((ack, before, gap, ended))) = with_win(hwnd, |w, _| {
        let ack = if let Some(id) = id {
            Some(w.client_pacer.as_ref().filter(|p| p.id == id)?.ack_after_paint())
        } else {
            if w.timer_ms == 0 || w.client_pacer.is_some() {
                return None;
            }
            None
        };
        if failed {
            // Keep the 15 ms fallback for the rest of this gesture. Never
            // restart the failed waitable timer from inside its message.
            w.client_pacer = None;
        }
        let gap = now.saturating_duration_since(w.last_tick);
        w.last_tick = now;
        w.b.tick(gap.as_secs_f32());
        Some((ack, w.painted, gap, !w.b.frame_motion()))
    }) else {
        return false;
    };

    finish_with(hwnd, false);
    if id.is_some() {
        // WM_PAINT is otherwise generated only after queued messages are
        // handled. Keep the queue permit until the DIB blit actually ran.
        unsafe { let _ = UpdateWindow(hwnd); }
    }
    drop(ack);
    with_win(hwnd, |w, _| {
        if let Some(stats) = &mut w.client_stats {
            stats.sample(gap, now.elapsed(), w.painted != before);
        }
        if ended && let Some(stats) = w.client_stats.take() {
            stats.report();
        }
    });
    true
}

fn start_genie(hwnd: HWND, geo: Geometry, a: Anchor, below: Option<HWND>, dir: Dir, foreground: HWND) -> bool {
    let scale = scale_of(hwnd);
    let Some(cover) = geo.cover(a, below, scale) else {
        trace(format!(
            "finder genie unavailable: {}x{} at {:.2}x, maximized={}, outside cover/buffer budget or no usable Dock",
            geo.client.w, geo.client.h, scale, geo.maximized
        ));
        return false;
    };
    let Some(transition) = TransitionFence::begin(hwnd) else { return false };
    let timing = pacer::Timing::cover(geo.maximized);
    let interval = timing.every;
    let began = Instant::now();
    let run = with_win(hwnd, |w, sh| {
        if !w.bgra_ready {
            w.render(sh);
        }
        let shape_matches = w.pm.width() as i32 == geo.client.w && w.pm.height() as i32 == geo.client.h;
        if !shape_matches {
            return None;
        }
        // Already visible or minimized: preserve the last real paint. Don't
        // sort/re-render a whole maximized Finder on a minimize click.
        let radius = if w.rounds { 8.0 * scale } else { 0.0 };
        let snap = cover.snapshot(&w.bgra, radius)?;
        motion::Run::prepare(cover, snap, dir, foreground, transition, interval)
    }).flatten();
    trace(format!(
        "finder genie preparation: {:.1} ms, maximized={}, started={}",
        began.elapsed().as_secs_f64() * 1000.0, geo.maximized, run.is_some()
    ));
    let Some(run) = run else { return false };
    let Some(pacer) = Pacer::start(hwnd, timing) else { return false };
    if unsafe { SetTimer(Some(hwnd), T_GENIE_WATCHDOG, GENIE_WATCHDOG_MS, None) } == 0 {
        return false;
    }
    if let Some(w) = get(hwnd) {
        let mut w = w.borrow_mut();
        w.genie = Some(run);
        w.pacer = Some(pacer);
        w.stop_client_pacing();
    } else {
        unsafe { let _ = KillTimer(Some(hwnd), T_GENIE_WATCHDOG); }
        return false;
    }
    if dir == Dir::Minimize {
        motion::minimize_real(hwnd);
        if !unsafe { IsIconic(hwnd) }.as_bool() {
            stop_genie(hwnd, false);
            return false;
        }
        with_win(hwnd, |w, _| {
            if let Some(r) = &mut w.genie {
                r.minimized();
            }
        });
    }
    true
}

fn remember_minimize(hwnd: HWND) -> Option<Geometry> {
    let geo = Geometry::measure(hwnd);
    let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    with_win(hwnd, |w, _| {
        w.minimized_at = geo;
        w.minimized_maximized = maximized;
    });
    geo
}

/// The controlled Finder route invoked by its Dock. Other Windows title-bar
/// and taskbar gestures are not replayed through another effect after the fact.
pub(super) fn dock_move(hwnd: HWND, dir: Dir, anchor: Option<Anchor>, below: Option<HWND>) {
    if !owns(hwnd) || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return;
    }
    let allowed = system::animation_effects_enabled() && super::config::load_settings().window_opening;
    if allowed && let Some(changed) = with_win(hwnd, |w, _| w.genie.as_mut().map(|r| r.retarget(dir))).flatten() {
        if changed {
            unsafe { let _ = SetTimer(Some(hwnd), T_GENIE_WATCHDOG, GENIE_WATCHDOG_MS, None); }
        }
        return;
    }
    stop_genie(hwnd, false);
    stop_entrance(hwnd, true);
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    if iconic != (dir == Dir::Restore) {
        return;
    }
    let geo = if iconic {
        with_win(hwnd, |w, _| w.minimized_at).flatten().filter(|g| g.still_here(hwnd))
    } else {
        remember_minimize(hwnd)
    };
    let foreground = unsafe { GetForegroundWindow() };
    if allowed && let Some((geo, anchor)) = geo.zip(anchor)
        && start_genie(hwnd, geo, anchor, below, dir, foreground)
    {
        return;
    }

    // Large 4K, invalidated geometry, no Dock or DWM trouble: complete the
    // requested movement on the owned Finder, without a second drop/fly-in
    // after a failed cover. Never change Windows' setting for other apps.
    let fence = allowed.then(|| TransitionFence::begin(hwnd)).flatten();
    if iconic {
        let maximized = with_win(hwnd, |w, _| w.minimized_maximized).unwrap_or(false);
        let _ = motion::show_real(hwnd, foreground, maximized);
    } else {
        motion::minimize_real(hwnd);
    }
    if let Some(fence) = fence {
        fence.wait_for_composition();
        trace("finder dock fallback: local transition suppression applied");
    }
}

pub fn register_class() {
    let hinst = unsafe { GetModuleHandleW(PCWSTR::null()).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        // Resource 1 is the app icon (app.rc): Alt+Tab shows it.
        hIcon: unsafe { LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default() },
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };
}

/// Opens a window on `path` (the home folder when None), selecting `select`.
pub fn open(path: Option<String>, select: Option<String>) {
    open_at(path, select, None);
}

pub(super) fn open_at(path: Option<String>, select: Option<String>, origin: Option<Origin>) {
    let path = path.or_else(|| known_folder(&FOLDERID_Profile).map(|p| p.display().to_string())).unwrap_or_else(|| "C:\\".into());
    let Some((opts, strings, art, sections, roots, kinds, dark)) =
        with_shared(|s| (s.opts, s.strings, s.art.clone(), s.sections.clone(), s.roots.clone(), s.kinds.clone(), s.ctx.theme.dark))
    else {
        return;
    };
    let hinst = unsafe { GetModuleHandleW(PCWSTR::null()).unwrap_or_default() };
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &HSTRING::from(model::leaf(&path)),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            opts.w,
            opts.h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            trace(format!("window: create failed 0x{:08x}", e.code().0));
            return;
        }
    };
    let scale = scale_of(hwnd);
    let mut b = Browser::new(strings, art, 1.0, 1.0, scale);
    b.view = opts.view;
    b.list.sort = opts.sort;
    b.list.show_hidden = opts.hidden;
    b.show_pathbar = opts.pathbar;
    b.show_preview = opts.preview;
    let animations = system::animation_effects_enabled();
    b.set_reduce_motion(!animations);
    b.sections = sections;
    b.root_names = roots;
    b.list.kinds.map = kinds;
    let (tx, rx) = channel();
    let (column_tx, column_rx) = channel();
    let (search_tx, search_rx) = channel();
    let win = Win {
        hwnd,
        b,
        entrance: None,
        awaiting_genie: None,
        genie: None,
        pacer: None,
        deferred_listing: false,
        minimized_at: None,
        minimized_maximized: false,
        rounds: false,
        pm: Pixmap::new(1, 1).expect("1x1"),
        bgra: Vec::new(),
        bgra_ready: false,
        generation: 0,
        current: Arc::new(AtomicU64::new(0)),
        tx,
        rx,
        watcher: None,
        watched: 0,
        listing: Gate::default(),
        columns: HashMap::new(),
        column_tx,
        column_rx,
        column_next: 0,
        search: Arc::new(AtomicU64::new(0)),
        search_tx,
        search_rx,
        closing: false,
        last_refresh: None,
        last_tick: Instant::now(),
        timer_ms: 0,
        client_pacer: None,
        client_fast_wanted: false,
        client_stats: None,
        icon_frame: None,
        tracking: false,
        zoom_down: false,
        opening: None,
        surrogate: None,
        drop_target: None,
        title: String::new(),
        frames: (0, 0.0, 0.0),
        painted: 0,
    };
    WINDOWS.with(|m| m.borrow_mut().insert(hwnd_to_isize(hwnd), Rc::new(RefCell::new(win))));
    let corner = DWMWCP_ROUND;
    let rounds = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4).is_ok() };
    with_win(hwnd, |w, _| w.rounds = rounds);
    unsafe {
        set_dark(hwnd, dark);
        // The frame changes now that our NCCALCSIZE answers; size in points.
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            (opts.w as f32 * scale) as i32,
            (opts.h as f32 * scale) as i32,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
    set_identity(hwnd);
    let target = DropTarget::create(hwnd);
    match unsafe { RegisterDragDrop(hwnd, &target) } {
        Ok(()) => {
            if let Some(w) = get(hwnd) {
                w.borrow_mut().drop_target = Some(target);
            }
        }
        Err(e) => trace(format!("window: drop target failed 0x{:08x}", e.code().0)),
    }
    let actions = with_win(hwnd, |w, _| {
        let a = w.b.navigate(&path);
        if let Some(s) = &select {
            w.b.select_when_listed(s);
        }
        a
    })
    .unwrap_or_default();
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
        with_win(hwnd, |w, _| w.resize(client.right - client.left, client.bottom - client.top, scale));
    }
    // The initial contents are ready to paint before we show even an opaque
    // window. The folder worker need not finish for the entrance to run.
    let animate_opening = animations && super::config::load_settings().window_opening;
    let geometry = Geometry::measure(hwnd);
    let anchor = match origin {
        Some(Origin::Dock(a)) => Some(a),
        Some(Origin::Sample) => geometry.map(|g| motion::sample_anchor(g.monitor, scale)),
        None => None,
    };
    let warped = animate_opening && geometry.zip(anchor).is_some_and(|(geo, a)| {
        if geo.cover(a, None, scale).is_none()
            || unsafe { SetTimer(Some(hwnd), T_GENIE_PENDING, 30, None) } == 0
        {
            return false;
        }
        let foreground = unsafe { GetForegroundWindow() };
        let started = Instant::now();
        let ok = with_win(hwnd, |w, _| w.awaiting_genie = Some(PendingOpen { geo, anchor: a, foreground, started })).is_some();
        if !ok {
            unsafe { let _ = KillTimer(Some(hwnd), T_GENIE_PENDING); }
        }
        ok
    });
    if !warped && animate_opening
        && let Some(e) = Entrance::prepare(hwnd, scale, anchor.map(|a| a.center))
    {
        with_win(hwnd, |w, _| w.entrance = Some(e));
        let shown = motion::show_without_activation(hwnd, true);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
            let _ = UpdateWindow(hwnd);
        }
        let ready = with_win(hwnd, |w, _| w.entrance.as_ref().is_some_and(|e| e.first_paint.is_some())).unwrap_or(false);
        if !shown || !ready || unsafe { SetTimer(Some(hwnd), T_ENTRANCE, 10, None) } == 0 {
            stop_entrance(hwnd, true);
            if !shown {
                unsafe { let _ = ShowWindow(hwnd, SW_SHOWNORMAL); }
            }
        }
    } else if !warped {
        unsafe { let _ = ShowWindow(hwnd, SW_SHOWNORMAL); }
    }
    if !warped {
        unsafe { let _ = SetForegroundWindow(hwnd); }
    }
    perform(hwnd, actions);
    trace(format!("window: opened, {} open", WINDOWS.with(|m| m.borrow().len())));
}

// ---------------------------------------------------------------------------
// Rendering

impl Win {
    fn resize(&mut self, w: i32, h: i32, scale: f32) {
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        if self.pm.width() != w || self.pm.height() != h {
            let Some(len) = (w as usize).checked_mul(h as usize) else { return };
            let Some(pm) = Pixmap::new(w, h) else { return };
            if self.bgra.try_reserve_exact(len.saturating_sub(self.bgra.len())).is_err() {
                trace("finder resize: could not reserve the client buffer; kept previous sizes");
                return;
            }
            // Keep rect, pixmap and converted pixels at the same size, even
            // if one of the allocations for a large restore failed.
            self.pm = pm;
            self.bgra.resize(len, 0);
            self.bgra_ready = false;
        }
        self.b.resize(w as f32, h as f32, scale);
        self.b.dirty = true;
    }

    fn render(&mut self, sh: &Shared) {
        let t = Instant::now();
        self.b.draw(&mut self.pm, &sh.ctx);
        // tiny-skia is RGBA, GDI wants BGRA; the window is opaque.
        for (d, s) in self.bgra.iter_mut().zip(self.pm.data().chunks_exact(4)) {
            *d = 0xFF00_0000 | (s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32;
        }
        self.b.dirty = false;
        self.bgra_ready = true;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        self.frames.0 += 1;
        self.frames.1 += ms;
        self.frames.2 = self.frames.2.max(ms);
    }

    fn paint(&mut self, sh: &Shared) {
        if self.b.dirty {
            self.render(sh);
        }
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            let painted = SetDIBitsToDevice(hdc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32,
                self.bgra.as_ptr() as *const _, &bmi, DIB_RGB_COLORS);
            let _ = EndPaint(self.hwnd, &ps);
            if painted != 0 {
                self.painted = self.painted.wrapping_add(1);
                if self.painted == 1 { trace("Finder first client paint"); }
                if let Some(e) = self.entrance.as_mut() {
                    e.first_paint.get_or_insert_with(Instant::now);
                }
            }
        }
    }

    /// Bookkeeping after every event: repaint, the animation timer, icon
    /// requests. Returns a new window title when it changed.
    fn after(&mut self, sh: &mut Shared, scan_icons: bool) -> Option<String> {
        let sig = self.b.icon_frame();
        let reqs = if self.b.dirty && (scan_icons || self.icon_frame.as_ref() != Some(&sig)) {
            self.icon_frame = Some(sig);
            self.b.icon_requests()
        } else {
            Vec::new()
        };
        if !reqs.is_empty() {
            for (key, img) in sh.request_icons(self.hwnd, reqs) {
                self.b.icon_loaded(key, img);
            }
        }
        if self.b.dirty {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        let visible = self.genie.is_none()
            && unsafe { IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() };
        let fast = visible && self.b.frame_motion();
        if fast && !self.client_fast_wanted {
            self.client_fast_wanted = true;
            self.last_tick = Instant::now();
            let timing = pacer::Timing::read();
            let every = timing.every;
            self.client_pacer = Pacer::start(self.hwnd, timing);
            if self.client_pacer.is_some() {
                self.client_stats = Some(ClientMotionStats::new(every, self.b.frame_kind()));
            }
        } else if !fast {
            self.client_fast_wanted = false;
            self.client_pacer = None;
            if scan_icons && let Some(stats) = self.client_stats.take() {
                stats.report();
            }
        }
        let interval = if visible && self.client_pacer.is_none() { self.b.timer_ms() } else { 0 };
        if self.timer_ms != interval {
            let was_off = self.timer_ms == 0;
            self.timer_ms = if interval == 0 {
                unsafe { let _ = KillTimer(Some(self.hwnd), T_ANIM); }
                0
            } else {
                if was_off && !fast {
                    self.last_tick = Instant::now();
                }
                if unsafe { SetTimer(Some(self.hwnd), T_ANIM, interval, None) } != 0 { interval } else { 0 }
            };
        }
        if !self.closing {
            self.list_columns(sh);
            self.run_search(sh);
        }
        let title = self.b.title();
        (title != self.title).then(|| {
            self.title = title.to_string();
            self.title.clone()
        })
    }

    fn stop_client_pacing(&mut self) {
        self.client_pacer = None;
        self.client_fast_wanted = false;
        if self.timer_ms != 0 {
            unsafe { let _ = KillTimer(Some(self.hwnd), T_ANIM); }
            self.timer_ms = 0;
        }
        if let Some(stats) = self.client_stats.take() {
            stats.report();
        }
    }

    // -- listing --------------------------------------------------------

    fn start_listing(&mut self, sh: &mut Shared, refresh: bool) {
        if self.closing {
            return;
        }
        if refresh && self.b.searching_deep() {
            self.b.search_again();
            return;
        }
        if !refresh {
            self.search.store(0, Ordering::Relaxed);
        }
        if refresh {
            if !self.listing.refresh() {
                return;
            }
        } else {
            self.listing.navigate();
        }
        self.generation += 1;
        self.current.store(self.generation, Ordering::Relaxed);
        if !refresh {
            self.watcher = None;
            let h = path_hash(&self.b.path);
            self.opening = Some((Instant::now(), !sh.seen.insert(h)));
            let (now, tz) = clock();
            self.b.now = now;
            self.b.tz = tz;
        }
        self.last_refresh = Some(Instant::now());
        let started = fsenum::spawn(fsenum::Job {
            path: self.b.path.clone(),
            generation: self.generation,
            refresh,
            current: self.current.clone(),
            known: fsenum::known_kinds(&sh.kinds),
            tx: self.tx.clone(),
            notify: self.hwnd,
            msg: WM_APP_ENUM,
        });
        if !started {
            self.listing.finished();
        }
    }

    /// After a complete listing: watch the folder, and run a waiting refresh.
    fn listed(&mut self, ok: bool) {
        if ok && self.watcher.is_none() {
            self.watcher = Watcher::start(&self.b.path, self.generation, self.hwnd, WM_APP_CHANGED);
            self.watched = self.generation;
        }
        if self.listing.finished() {
            self.schedule_refresh();
        }
    }

    /// Stops watching and listing, so no handle of ours is left on the folder.
    fn release_folder(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.generation += 1;
        self.current.store(self.generation, Ordering::Relaxed);
        self.search.store(0, Ordering::Relaxed);
        self.listing = Gate::default();
        self.watcher.take().and_then(Watcher::close)
    }

    fn batches(&mut self, sh: &mut Shared) {
        let mut assembled = None::<Batch>;
        while let Ok(b) = self.rx.try_recv() {
            if b.generation != self.generation {
                continue;
            }
            // Several batches can be ready after one compositor wake-up.
            // Publish them as one update, not N full list resorts.
            if let Some(p) = &mut assembled {
                p.entries.extend(b.entries);
                p.kinds.extend(b.kinds);
                p.done |= b.done;
                p.free = b.free.or(p.free);
                p.error = b.error.or(p.error);
                p.elapsed = b.elapsed;
                p.first = p.first.or(b.first);
            } else {
                assembled = Some(b);
            }
        }
        if let Some(b) = assembled {
            for (k, v) in &b.kinds {
                sh.kinds.insert(k.clone(), v.clone());
            }
            let n = b.entries.len();
            if b.refresh {
                match b.error {
                    None => self.b.replaced(b.entries, b.kinds, b.free),
                    // The folder itself is gone (deleted, drive removed).
                    Some(code @ (2 | 3 | 21)) => {
                        self.b.list.set_entries(Vec::new());
                        self.b.failed(code);
                        self.watcher = None;
                    }
                    Some(_) => {}
                }
                trace(format!("refresh: {n} items in {} ms", b.elapsed.as_millis()));
                self.listed(b.error.is_none());
                return;
            }
            self.b.loaded(b.entries, b.kinds, b.done, b.free);
            if let Some(code) = b.error {
                if self.b.list.is_empty() {
                    self.b.failed(code);
                }
                trace(format!("list: error {code} after {} ms", b.elapsed.as_millis()));
            }
            if b.done {
                if let Some((t, warm)) = self.opening.take() {
                    trace(format!(
                        "open {}: {} items, first batch {} ms, listed {} ms, shown {} ms",
                        if warm { "warm" } else { "cold" },
                        self.b.list.entries.len(),
                        b.first.map(|d| d.as_millis().to_string()).unwrap_or_else(|| "-".into()),
                        b.elapsed.as_millis(),
                        t.elapsed().as_millis()
                    ));
                }
                self.listed(b.error.is_none());
                sh.save_trace_later();
            }
        }
    }

    fn list_columns(&mut self, sh: &mut Shared) {
        for path in self.b.column_requests() {
            self.column_next += 1;
            let id = self.column_next;
            let started = fsenum::spawn(fsenum::Job {
                path: path.clone(),
                generation: id,
                // A column arrives whole, in one batch.
                refresh: true,
                current: Arc::new(AtomicU64::new(id)),
                known: fsenum::known_kinds(&sh.kinds),
                tx: self.column_tx.clone(),
                notify: self.hwnd,
                msg: WM_APP_COLUMN,
            });
            if started {
                self.columns.insert(id, path);
            } else {
                self.b.column_loaded(&path, Vec::new(), Vec::new(), true);
            }
        }
    }

    fn column_batches(&mut self, sh: &mut Shared) {
        while let Ok(b) = self.column_rx.try_recv() {
            let Some(path) = self.columns.remove(&b.generation) else { continue };
            for (k, v) in &b.kinds {
                sh.kinds.insert(k.clone(), v.clone());
            }
            self.b.column_loaded(&path, b.entries, b.kinds, b.error.is_some());
        }
    }

    fn run_search(&mut self, sh: &mut Shared) {
        match self.b.search_command() {
            Some(SearchCommand::Start { id, root, query, hidden }) => {
                // The folder's own listing must not mix into the results.
                drop(self.release_folder());
                self.search.store(id, Ordering::Relaxed);
                let started = fsenum::search(fsenum::Search {
                    id,
                    root,
                    query,
                    hidden,
                    known: fsenum::known_kinds(&sh.kinds),
                    current: self.search.clone(),
                    tx: self.search_tx.clone(),
                    notify: self.hwnd,
                    msg: WM_APP_SEARCH,
                });
                if !started {
                    self.b.search_results(id, Vec::new(), Vec::new(), Some(false));
                }
            }
            Some(SearchCommand::Stop(_)) => self.start_listing(sh, false),
            None => {}
        }
    }

    fn search_batches(&mut self, sh: &mut Shared) {
        while let Ok(f) = self.search_rx.try_recv() {
            for (k, v) in &f.kinds {
                sh.kinds.insert(k.clone(), v.clone());
            }
            self.b.search_results(f.id, f.entries, f.kinds, f.done);
        }
    }

    fn schedule_refresh(&mut self) {
        let since = self.last_refresh.map(|t| t.elapsed().as_millis()).unwrap_or(u128::MAX);
        let wait = if since >= REFRESH_MIN_MS { 200 } else { (REFRESH_MIN_MS - since).max(200) as u32 };
        unsafe { SetTimer(Some(self.hwnd), T_REFRESH, wait, None) };
    }
}

// ---------------------------------------------------------------------------
// Actions

fn client_to_screen(hwnd: HWND, x: f32, y: f32) -> POINT {
    let mut p = POINT { x: x as i32, y: y as i32 };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    p
}

/// A menu command that only changes this window.
fn own_command(b: &mut Browser, tag: u32) -> Vec<Action> {
    match tag {
        menu::ICONS => b.set_view(View::Icons),
        menu::LIST => b.set_view(View::List),
        menu::COLUMNS => b.set_view(View::Columns),
        t if (menu::SORT..menu::SORT + 4).contains(&t) => {
            let c = [Column::Name, Column::Modified, Column::Size, Column::Kind][(t - menu::SORT) as usize];
            b.sort_by(c)
        }
        menu::FOLDERS_FIRST => {
            let mut s = b.list.sort;
            s.folders_first = !s.folders_first;
            b.list.set_sort(s);
            b.dirty = true;
            vec![Action::SaveOptions]
        }
        menu::HIDDEN => b.toggle_hidden(),
        menu::PREVIEW => b.toggle_preview(),
        menu::PATHBAR => b.toggle_pathbar(),
        menu::NEW_FOLDER => b.new_folder(),
        menu::PASTE => vec![Action::Paste { into: b.path.clone() }],
        menu::UNDO => b.undo_last(),
        menu::FOLDER_WITH => b.new_folder_with_selection(),
        menu::REFRESH => vec![Action::Refresh],
        menu::RENAME => {
            b.rename_menu_target();
            Vec::new()
        }
        menu::QUICK_LOOK => {
            b.show_quick_look();
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn open_in_explorer(path: String) {
    std::thread::spawn(move || {
        let args = HSTRING::from(format!("\"{path}\""));
        unsafe {
            windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
        }
    });
}

/// Shows the menu of `paths` (none: the folder itself) and carries out the
/// chosen command.
fn context_menu(hwnd: HWND, strings: &'static FileStrings, paths: Vec<String>, x: f32, y: f32) {
    let paste = paths.is_empty() && shellops::clipboard_has_files();
    let Some((folder, on_item, rows)) = with_win(hwnd, |w, _| {
        let on_item = w.b.menu_on_item();
        let rows = if paths.is_empty() {
            menu::background(&w.b, paste)
        } else if on_item {
            menu::items(&w.b)
        } else {
            let eject = w.b.sections.iter().flat_map(|s| &s.places).any(|p| p.eject && model::same_path(&p.path, &paths[0]));
            menu::place(strings, eject)
        };
        (w.b.path.clone(), on_item, rows)
    }) else {
        return;
    };
    // Places and search results lie in other folders than the open one.
    let folder = paths.first().and_then(|p| model::parent(p)).unwrap_or(folder);
    // The pressed row shows before the menu covers it.
    finish(hwnd);
    let pt = client_to_screen(hwnd, x, y);
    let ambiguous = paths.iter().any(|p| files_logic::ambiguous(p));
    let mut shell = ShellMenu::load(hwnd, folder.clone(), paths.clone(), mods().shift, strings);
    let Some(tag) = popup::track(hwnd, rows, pt, scale_of(hwnd), &mut shell) else { return };
    let subject = || if paths.is_empty() { vec![folder.clone()] } else { paths.clone() };
    let first = || paths.first().cloned();
    let run = |pick| {
        shellops::external_begin(hwnd);
        shell.run(pick, pt);
    };
    trace(format!("menu command {tag:#x} on {} items", paths.len()));
    if ambiguous && !matches!(tag, menu::OPEN | menu::NEW_WINDOW | menu::COPY_PATH | menu::QUICK_LOOK) {
        shellops::notify(hwnd, strings.ambiguous_name.into());
        return;
    }
    let actions = match tag {
        menu::OPEN => with_win(hwnd, |w, _| match first() {
            Some(p) if !on_item => w.b.navigate(&p),
            _ => w.b.open_selection(false),
        })
        .unwrap_or_default(),
        menu::NEW_WINDOW => first().map(Action::NewWindow).into_iter().collect(),
        menu::TRASH => vec![Action::Delete { paths, permanent: false }],
        menu::DUPLICATE => vec![Action::Duplicate(paths)],
        menu::COPY => vec![Action::Clipboard { paths, cut: false }],
        menu::COPY_PATH => vec![Action::CopyAsPath(subject())],
        menu::EJECT => first().map(Action::Eject).into_iter().collect(),
        menu::RUN_AS => {
            first().into_iter().for_each(shellops::run_as_admin);
            Vec::new()
        }
        menu::INFO => {
            shellmenu::properties(hwnd, subject());
            Vec::new()
        }
        menu::COMPRESS => {
            shellops::compress(hwnd, strings, folder, paths);
            Vec::new()
        }
        menu::ALIAS => {
            shellops::make_alias(hwnd, strings, paths);
            Vec::new()
        }
        menu::TO_PNG | menu::TO_JPEG => {
            first().into_iter().for_each(|p| shellops::convert(hwnd, strings, p, tag == menu::TO_JPEG));
            Vec::new()
        }
        menu::DESKTOP_PICTURE => {
            first().into_iter().for_each(|p| shellops::desktop_picture(hwnd, strings, p));
            Vec::new()
        }
        menu::EXPLORER => {
            open_in_explorer(folder);
            Vec::new()
        }
        menu::SHARE => {
            run(shellmenu::Pick::Share { failed: strings.share_failed });
            Vec::new()
        }
        menu::OTHER_APP => {
            first().into_iter().for_each(|p| shellmenu::open_as(hwnd, p));
            Vec::new()
        }
        menu::WINDOWS_MENU => match shellops::context_menu(hwnd, strings, &folder, &paths, pt, on_item) {
            Pick::Rename => with_win(hwnd, |w, _| own_command(&mut w.b, menu::RENAME)).unwrap_or_default(),
            Pick::Eject => first().map(Action::Eject).into_iter().collect(),
            Pick::Shell => {
                with_win(hwnd, |w, _| w.schedule_refresh());
                Vec::new()
            }
            Pick::Nothing => Vec::new(),
        },
        t if t >= menu::SHELL_BASE => {
            run(shellmenu::Pick::Command(t - menu::SHELL_BASE));
            Vec::new()
        }
        t if t >= menu::APP_BASE => {
            run(shellmenu::Pick::Program((t - menu::APP_BASE) as usize));
            Vec::new()
        }
        t => with_win(hwnd, |w, _| own_command(&mut w.b, t)).unwrap_or_default(),
    };
    perform(hwnd, actions);
}

/// Carries out what the browser asked for. Calls that run a modal loop
/// (menus, drag and drop, dialogs) happen here, with nothing borrowed.
fn perform(hwnd: HWND, actions: Vec<Action>) {
    let Some(strings) = with_shared(|s| s.strings) else { return };
    for a in actions {
        match a {
            Action::Navigate(_) | Action::Refresh => {
                let refresh = matches!(a, Action::Refresh);
                with_win(hwnd, |w, sh| w.start_listing(sh, refresh));
            }
            Action::OpenFiles(paths) => {
                trace(format!("open: {} files", paths.len()));
                for p in paths.into_iter().take(16) {
                    if files_logic::ambiguous(&p) {
                        shellops::notify(hwnd, strings.ambiguous_name.into());
                        continue;
                    }
                    shellops::shell_open(p);
                }
            }
            Action::NewWindow(p) => open(Some(p), None),
            Action::ShellOpen(p) => shellops::shell_open(p),
            Action::Rename { path, to } => shellops::rename(hwnd, strings, path, to),
            Action::Delete { paths, permanent } => shellops::delete(hwnd, strings, paths, permanent),
            Action::NewFolder { path } => shellops::new_folder(hwnd, strings, path),
            Action::Duplicate(paths) => shellops::duplicate(hwnd, strings, paths),
            Action::NewFolderWith { dir, name, paths } => shellops::new_folder_with(hwnd, strings, dir, name, paths),
            Action::Undo(steps) => shellops::undo(hwnd, strings, steps),
            Action::CopyAsPath(paths) => super::super::system::set_clipboard(hwnd, &paths.join("\r\n")),
            Action::Clipboard { paths, cut } => {
                if paths.iter().any(|p| files_logic::ambiguous(p)) {
                    shellops::notify(hwnd, strings.ambiguous_name.into());
                } else {
                    shellops::set_clipboard_files(hwnd, &paths, cut);
                }
            }
            Action::Paste { into } => match shellops::clipboard_files(hwnd) {
                Some((files, cut, seq)) => {
                    trace(format!("paste: {} items, {}", files.len(), if cut { "move" } else { "copy" }));
                    shellops::transfer(hwnd, strings, files, into, cut, cut.then_some(seq));
                }
                None => trace("paste: no files on the clipboard"),
            },
            Action::ContextMenu { paths, x, y } => context_menu(hwnd, strings, paths, x, y),
            Action::DragOut(paths) => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                shellops::drag_out(hwnd, &paths);
            }
            Action::Eject(root) => {
                // Our own watchers and listings would block the eject.
                let watchers = all()
                    .into_iter()
                    .filter_map(|w| {
                        let mut w = w.try_borrow_mut().ok()?;
                        files_logic::under(&w.b.path, &root).then(|| w.release_folder()).flatten()
                    })
                    .collect();
                shellops::eject(hwnd, strings, root, watchers);
            }
            Action::Close => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Action::Minimize => {
                remember_minimize(hwnd);
                motion::minimize_real(hwnd);
            }
            Action::Zoom => unsafe {
                let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
            },
            Action::SaveOptions => {
                with_win(hwnd, |w, sh| {
                    sh.opts.view = w.b.view;
                    sh.opts.sort = w.b.list.sort;
                    sh.opts.hidden = w.b.list.show_hidden;
                    sh.opts.pathbar = w.b.show_pathbar;
                    sh.opts.preview = w.b.show_preview;
                    sh.save_options();
                });
            }
        }
    }
    finish(hwnd);
}

/// Runs `after` and applies a changed title outside the borrow
/// (SetWindowText sends a message back to this window).
fn finish(hwnd: HWND) {
    finish_with(hwnd, true);
}

fn finish_with(hwnd: HWND, scan_icons: bool) {
    if let Some(Some(title)) = with_win(hwnd, |w, sh| w.after(sh, scan_icons)) {
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
        }
    }
}

// ---------------------------------------------------------------------------
// Called from the host window and the drop target

pub fn icons_arrived(list: Vec<(isize, String, Option<Rc<Image>>)>) {
    let mut touched = Vec::new();
    for (h, key, img) in list {
        let hwnd = hwnd_from_isize(h);
        if with_win(hwnd, |w, _| w.b.icon_loaded(key, img)).is_some() && !touched.contains(&h) {
            touched.push(h);
        }
    }
    for h in touched {
        finish(hwnd_from_isize(h));
    }
}

pub fn places_changed() {
    let Some((sections, roots)) = with_shared(|s| (s.sections.clone(), s.roots.clone())) else { return };
    for w in all() {
        let hwnd = w.borrow().hwnd;
        with_win(hwnd, |w, _| {
            w.b.sections = sections.clone();
            w.b.root_names = roots.clone();
            w.b.dirty = true;
        });
        finish(hwnd);
    }
}

pub fn drag_over(hwnd: HWND, x: f32, y: f32) -> Option<String> {
    let r = with_win(hwnd, |w, sh| w.b.drag_over(x, y, &sh.ctx.text)).flatten();
    finish(hwnd);
    r
}

pub fn drag_leave(hwnd: HWND) {
    with_win(hwnd, |w, _| w.b.drag_leave());
    finish(hwnd);
}

pub fn transfer(hwnd: HWND, sources: Vec<String>, into: String, mv: bool) {
    let Some(strings) = with_shared(|s| s.strings) else { return };
    shellops::transfer(hwnd, strings, sources, into, mv, None);
}

/// Operations reported back to the host window.
pub fn operations_done() {
    let done = shellops::take_done();
    for d in &done {
        let hwnd = hwnd_from_isize(d.owner);
        with_win(hwnd, |w, _| {
            if !d.ok {
                w.b.forget_pending_select();
            }
            w.b.undo.push(d.undo.clone());
        });
    }
    // Any window may show what changed, and an ejected volume needs its
    // watcher back or its "not ready" state.
    for w in all() {
        let Some((hwnd, closing)) = w.try_borrow().ok().map(|w| (w.hwnd, w.closing)) else { continue };
        if closing && shellops::running_for(hwnd) == 0 {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        } else if !closing && done.iter().any(|d| d.owner == hwnd_to_isize(hwnd) || w.try_borrow().is_ok_and(|w| w.watcher.is_none())) {
            with_win(hwnd, |w, _| w.schedule_refresh());
        }
    }
    with_shared(|s| s.refresh_drives());
    maybe_quit();
}

fn maybe_quit() {
    if files_logic::should_quit(WINDOWS.with(|m| m.borrow().len()), shellops::running()) {
        unsafe { PostQuitMessage(0) };
    }
}

// ---------------------------------------------------------------------------
// Window procedure

fn frame_y(hwnd: HWND) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

/// Follows the Windows theme or the appearance setting.
fn retheme() {
    if with_shared(|s| s.update_theme()) != Some(true) {
        return;
    }
    let dark = with_shared(|s| s.ctx.theme.dark).unwrap_or(false);
    for w in all() {
        let h = w.borrow().hwnd;
        set_dark(h, dark);
    }
    redraw_all();
}

pub(super) fn redraw_all() {
    for w in all() {
        let h = w.borrow().hwnd;
        with_win(h, |w, _| w.b.dirty = true);
        finish(h);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = shellops::menu_message(msg, wp, lp) {
        return r;
    }
    if msg != 0 && msg == settings_win::changed_message() {
        retheme();
        return LRESULT(0);
    }
    if get(hwnd).is_none() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    match handle(hwnd, msg, wp, lp) {
        Some(r) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 => {
            // Keep Windows' left, right and bottom frame (resize borders and
            // shadow) but give the caption's space to our toolbar.
            let p = unsafe { &mut *(lp.0 as *mut NCCALCSIZE_PARAMS) };
            let top = p.rgrc[0].top;
            let r = unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            p.rgrc[0].top = top;
            if unsafe { IsZoomed(hwnd) }.as_bool() {
                // A maximized window hangs over the screen edge by its frame.
                p.rgrc[0].top += frame_y(hwnd);
            }
            Some(r)
        }
        WM_NCHITTEST => {
            let r = unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            if r.0 as u32 != HTCLIENT {
                return Some(r);
            }
            let (sx, sy) = point(lp);
            let mut p = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
            }
            let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            let border = frame_y(hwnd);
            if !zoomed && p.y < border {
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let code = if p.x < border * 2 { HTTOPLEFT } else if p.x >= rc.right - border * 2 { HTTOPRIGHT } else { HTTOP };
                return Some(LRESULT(code as isize));
            }
            let hit = with_win(hwnd, |w, sh| w.b.hit(p.x as f32, p.y as f32, &sh.ctx.text)).unwrap_or(Hit::None);
            let code = match hit {
                Hit::Caption => HTCAPTION,
                // Windows 11 shows its snap layouts over a maximize button.
                Hit::Light(2) => HTMAXBUTTON,
                _ => HTCLIENT,
            };
            Some(LRESULT(code as isize))
        }
        WM_NCLBUTTONDOWN if wp.0 as u32 == HTMAXBUTTON => {
            with_win(hwnd, |w, _| w.zoom_down = true);
            Some(LRESULT(0))
        }
        WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
            let zoom = with_win(hwnd, |w, _| std::mem::take(&mut w.zoom_down)).unwrap_or(false);
            if zoom {
                perform(hwnd, vec![Action::Zoom]);
            }
            Some(LRESULT(0))
        }
        WM_NCMOUSEMOVE => {
            let (sx, sy) = point(lp);
            let mut p = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            with_win(hwnd, |w, sh| w.b.mouse_move(p.x as f32, p.y as f32, &sh.ctx.text));
            finish(hwnd);
            None
        }
        WM_NCMOUSELEAVE => {
            with_win(hwnd, |w, _| {
                w.zoom_down = false;
                w.b.mouse_leave();
            });
            finish(hwnd);
            None
        }
        WM_GETMINMAXINFO => {
            let s = scale_of(hwnd);
            let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = (600.0 * s) as i32;
            mmi.ptMinTrackSize.y = (360.0 * s) as i32;
            Some(LRESULT(0))
        }
        WM_ENTERSIZEMOVE => {
            stop_entrance(hwnd, false);
            stop_genie(hwnd, true);
            None
        }
        WM_DISPLAYCHANGE => {
            stop_genie(hwnd, true);
            with_win(hwnd, |w, _| {
                w.minimized_at = None;
                w.stop_client_pacing();
            });
            finish(hwnd);
            None
        }
        WM_DPICHANGED => {
            stop_entrance(hwnd, false);
            stop_genie(hwnd, true);
            with_win(hwnd, |w, _| w.minimized_at = None);
            let r = unsafe { &*(lp.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            Some(LRESULT(0))
        }
        WM_SYSCOMMAND if wp.0 as u32 & 0xfff0 == SC_MINIMIZE => {
            if !unsafe { IsIconic(hwnd) }.as_bool() {
                remember_minimize(hwnd);
            }
            None
        }
        WM_SIZE => {
            if wp.0 != 0 {
                stop_entrance(hwnd, false);
            }
            if wp.0 == 1 { // SIZE_MINIMIZED: retain the normal window's pixels and layout.
                with_win(hwnd, |w, _| {
                    w.stop_client_pacing();
                    w.b.finish_motion();
                });
                return Some(LRESULT(0));
            }
            // Window resized/shown outside a Finder animation (e.g. taskbar
            // restore); remove any cover rather than fighting the OS.
            stop_genie(hwnd, !unsafe { IsWindowVisible(hwnd) }.as_bool());
            with_win(hwnd, |w, _| {
                w.minimized_at = None;
                w.minimized_maximized = false;
            });
            let (w, h) = ((lp.0 & 0xffff) as i32, ((lp.0 >> 16) & 0xffff) as i32);
            let s = scale_of(hwnd);
            let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            with_win(hwnd, |win, sh| {
                if w > 0 && h > 0 {
                    win.resize(w, h, s);
                    win.b.maximized = zoomed;
                    if !zoomed && wp.0 == 0 {
                        sh.opts.w = (w as f32 / s) as i32;
                        sh.opts.h = (h as f32 / s) as i32;
                    }
                }
            });
            finish(hwnd);
            Some(LRESULT(0))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            let done = with_win(hwnd, |w, sh| w.paint(sh));
            // Busy (a re-entrant paint): let Windows validate; `after` repaints.
            done.map(|_| LRESULT(0))
        }
        WM_ACTIVATE => {
            let active = wp.0 & 0xffff != 0;
            if !active {
                popup::dismiss();
            }
            with_win(hwnd, |w, _| {
                w.b.active = active;
                w.b.dirty = true;
            });
            finish(hwnd);
            None
        }
        WM_TIMER => {
            match wp.0 {
                T_ENTRANCE => advance_entrance(hwnd),
                T_GENIE_PENDING => release_pending_genie(hwnd),
                T_GENIE_WATCHDOG => stop_genie(hwnd, true),
                T_ANIM => { advance_client(hwnd, None, false); }
                T_REFRESH => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), T_REFRESH);
                    }
                    perform(hwnd, vec![Action::Refresh]);
                }
                _ => {}
            }
            Some(LRESULT(0))
        }
        pacer::MESSAGE => {
            if !advance_client(hwnd, Some(wp.0), lp.0 != 0) {
                advance_genie(hwnd, wp.0, lp.0 != 0);
            }
            Some(LRESULT(0))
        }
        m if m == WM_APP_ENUM => {
            if with_win(hwnd, |w, sh| {
                if w.genie.is_some() {
                    w.deferred_listing = true;
                    return false;
                }
                w.batches(sh);
                true
            }) == Some(true) {
                finish(hwnd);
                release_pending_genie(hwnd);
            }
            Some(LRESULT(0))
        }
        m if m == WM_APP_COLUMN => {
            with_win(hwnd, |w, sh| w.column_batches(sh));
            finish(hwnd);
            Some(LRESULT(0))
        }
        m if m == WM_APP_SEARCH => {
            with_win(hwnd, |w, sh| w.search_batches(sh));
            finish(hwnd);
            Some(LRESULT(0))
        }
        m if m == WM_APP_CHANGED => {
            with_win(hwnd, |w, _| {
                if wp.0 as u64 == w.watched {
                    w.schedule_refresh();
                }
            });
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            let actions = with_win(hwnd, |w, sh| {
                if !w.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    w.tracking = true;
                }
                w.b.mouse_move(x as f32, y as f32, &sh.ctx.text)
            });
            perform(hwnd, actions.unwrap_or_default());
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            with_win(hwnd, |w, _| {
                w.tracking = false;
                w.b.mouse_leave();
            });
            finish(hwnd);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(lp);
            unsafe { SetCapture(hwnd) };
            let m = mods();
            let actions = with_win(hwnd, |w, sh| w.b.mouse_down(x as f32, y as f32, m, msg == WM_LBUTTONDBLCLK, &sh.ctx.text));
            perform(hwnd, actions.unwrap_or_default());
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lp);
            unsafe {
                let _ = ReleaseCapture();
            }
            let actions = with_win(hwnd, |w, sh| w.b.mouse_up(x as f32, y as f32, &sh.ctx.text));
            perform(hwnd, actions.unwrap_or_default());
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            let (x, y) = point(lp);
            let actions = with_win(hwnd, |w, sh| w.b.right_click(x as f32, y as f32, &sh.ctx.text));
            perform(hwnd, actions.unwrap_or_default());
            Some(LRESULT(0))
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as f32;
            let mut lines = 3u32;
            unsafe {
                let _ = SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, Some(&mut lines as *mut u32 as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            }
            // A notch (120) animates; a precision touchpad sends small
            // deltas that apply at once so the content tracks the fingers.
            let smooth = delta as i32 % 120 == 0;
            let sideways = mods().shift;
            with_win(hwnd, |w, _| {
                let line = 20.0 * w.b.scale;
                let by = -delta / 120.0 * lines.clamp(1, 20) as f32 * line;
                if sideways {
                    w.b.hwheel(by, smooth);
                } else {
                    w.b.wheel(by, smooth);
                }
            });
            finish(hwnd);
            Some(LRESULT(0))
        }
        WM_MOUSEHWHEEL => {
            // Positive means right.
            let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as f32;
            with_win(hwnd, |w, _| {
                let step = 60.0 * w.b.scale;
                w.b.hwheel(delta / 120.0 * step, delta as i32 % 120 == 0);
            });
            finish(hwnd);
            Some(LRESULT(0))
        }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let text_cursor = with_win(hwnd, |w, _| matches!(w.b.hover(), Hit::Search) || (w.b.renaming().is_some() && matches!(w.b.hover(), Hit::Item(_))))
                .unwrap_or(false);
            unsafe {
                SetCursor(LoadCursorW(None, if text_cursor { IDC_IBEAM } else { IDC_ARROW }).ok());
            }
            Some(LRESULT(1))
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let key = wp.0 as u32;
            let m = mods();
            // Do not retrigger a toggle on auto-repeat; still permit typing
            // repeated spaces and leave AltGr input alone.
            if lp.0 & (1 << 30) != 0 && (!m.ctrl && (key == vk::SPACE || (m.alt && key == vk::P)) || m.ctrl && matches!(key, vk::Z | vk::D))
                && !with_win(hwnd, |w, _| w.b.editing()).unwrap_or(true)
            {
                return Some(LRESULT(0));
            }
            // Text clipboard inside the search and rename fields.
            if m.ctrl && !m.alt && matches!(key, vk::C | vk::X | vk::V) {
                let editing = with_win(hwnd, |w, _| w.b.editing().then(|| w.b.field_selection_text()).flatten()).flatten();
                if let Some(sel) = editing {
                    match key {
                        vk::V => {
                            if let Some(t) = super::super::system::clipboard_text(hwnd) {
                                with_win(hwnd, |w, _| w.b.paste_text(&t));
                            }
                        }
                        _ => {
                            if !sel.is_empty() {
                                super::super::system::set_clipboard(hwnd, &sel);
                            }
                            if key == vk::X {
                                with_win(hwnd, |w, _| w.b.key(key, m));
                            }
                        }
                    }
                    finish(hwnd);
                    return Some(LRESULT(0));
                }
            }
            if m.alt && !m.ctrl && key == vk::RETURN {
                let paths = with_win(hwnd, |w, _| if w.b.editing() { Vec::new() } else { w.b.selected_paths() }).unwrap_or_default();
                if !paths.is_empty() {
                    shellmenu::properties(hwnd, paths);
                }
                return Some(LRESULT(0));
            }
            // Ctrl+, opens Settings, as Cmd+, does on a Mac.
            const VK_OEM_COMMA: u32 = 0xBC;
            if key == VK_OEM_COMMA && m.ctrl && !m.alt {
                settings_win::open();
                return Some(LRESULT(0));
            }
            const VK_APPS: u32 = 0x5D;
            const VK_F10: u32 = 0x79;
            let r = if key == VK_APPS || (key == VK_F10 && m.shift) {
                with_win(hwnd, |w, _| Some(w.b.menu_key())).flatten()
            } else {
                with_win(hwnd, |w, _| w.b.key(key, m)).flatten()
            };
            match r {
                Some(actions) => {
                    perform(hwnd, actions);
                    Some(LRESULT(0))
                }
                None => None,
            }
        }
        // DefWindowProc beeps at Alt+P and Alt+Enter: this window has no menu
        // bar. Alt+Space stays the window menu.
        WM_SYSCHAR if wp.0 != 0x20 => Some(LRESULT(0)),
        WM_CHAR => {
            let unit = wp.0 as u16;
            let c = with_win(hwnd, |w, _| {
                if (0xD800..0xDC00).contains(&unit) {
                    w.surrogate = Some(unit);
                    return None;
                }
                let s = match w.surrogate.take() {
                    Some(hi) if (0xDC00..0xE000).contains(&unit) => String::from_utf16_lossy(&[hi, unit]),
                    _ => String::from_utf16_lossy(&[unit]),
                };
                s.chars().next()
            })
            .flatten();
            if let Some(c) = c {
                let actions = with_win(hwnd, |w, _| w.b.char(c));
                perform(hwnd, actions.unwrap_or_default());
            }
            Some(LRESULT(0))
        }
        WM_SETTINGCHANGE => {
            let reduce = !system::animation_effects_enabled();
            if reduce {
                stop_entrance(hwnd, true);
                stop_genie(hwnd, true);
            }
            with_win(hwnd, |w, _| w.b.set_reduce_motion(reduce));
            finish(hwnd);
            let what = if lp.0 != 0 { unsafe { PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default() } } else { String::new() };
            if what == "ImmersiveColorSet" {
                retheme();
            }
            None
        }
        WM_DEVICECHANGE => {
            // DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE: drives came or went.
            if matches!(wp.0, 0x8000 | 0x8004) {
                with_shared(|s| s.refresh_drives());
            }
            None
        }
        WM_DESTROY => {
            unsafe {
                let _ = RevokeDragDrop(hwnd);
                let _ = KillTimer(Some(hwnd), T_ANIM);
                let _ = KillTimer(Some(hwnd), T_REFRESH);
                let _ = KillTimer(Some(hwnd), T_GENIE_PENDING);
                let _ = KillTimer(Some(hwnd), T_GENIE_WATCHDOG);
            }
            if let Some(w) = get(hwnd)
                && let Ok(mut w) = w.try_borrow_mut()
            {
                w.stop_client_pacing();
                w.watcher = None;
                w.current.store(u64::MAX, Ordering::Relaxed);
                w.search.store(0, Ordering::Relaxed);
                let (n, total, worst) = w.frames;
                if n > 0 {
                    trace(format!("window: closed, render avg {:.1} ms worst {:.1} ms over {n} frames", total / n as f64, worst));
                }
            }
            WINDOWS.with(|m| m.borrow_mut().remove(&hwnd_to_isize(hwnd)));
            with_shared(|s| s.save_options());
            maybe_quit();
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            // DestroyWindow removes all timers as well as the alpha surface.
            stop_genie(hwnd, false);
            with_win(hwnd, |w, _| w.entrance = None);
            // Windows' progress and conflict dialogs belong to this window.
            if shellops::running_for(hwnd) > 0 {
                with_win(hwnd, |w, _| {
                    w.closing = true;
                    w.stop_client_pacing();
                    w.release_folder();
                });
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            } else {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}
