//! Mission Control and App Exposé.
//!
//! One host window covers the primary monitor below the menu bar and under
//! the Dock. It paints the desktop picture and DWM draws each window on it as
//! a live thumbnail, which the main loop moves once per composition. The
//! windows themselves are only read: nothing here moves, resizes or hides
//! one. Dropping `Open` (host and thumbnails) restores the screen.
//!
//! Esc and held-back typing come from the keyboard hook (switcher.rs), as
//! neither of these windows takes focus.

use std::sync::atomic::{AtomicIsize, Ordering};

use macrust_ui::mission::{self, Motion};
use macrust_ui::scale::Rect;
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::wallpaper;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, EndPaint, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    MonitorFromPoint, MonitorFromWindow, PAINTSTRUCT, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow, SRCCOPY, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_DOWN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, LoadCursorW,
    MA_NOACTIVATE, PostMessageW, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_APP, WM_ERASEBKGND, WM_HOTKEY, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::super::surface::Surface;
use super::super::system;
use super::super::tracker;
use super::super::util::{log, trace};
use super::super::winops;
use super::App;
use super::switcher::{self, OVERVIEW};

/// The host window's pointer input; WPARAM is the message, LPARAM its own.
const WM_APP_MISSION: u32 = WM_APP + 41;
const HOTKEY_MISSION: i32 = 40;
const HOTKEY_APP_WINDOWS: i32 = 41;
// Points.
const MARGIN: f32 = 32.0;
const GAP: f32 = 24.0;
/// The window that opened it may still be handing focus on.
const SETTLE_MS: u128 = 300;

/// The memory DC the host paints from.
static BACKDROP: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// Every window: Mission Control.
    All,
    /// The front app's windows: App Exposé.
    App,
}

/// The desktop picture as the host shows it.
struct Backdrop {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    size: (i32, i32),
}

impl Backdrop {
    /// The part of `screen` below row `top`.
    fn new(screen: &Pixmap, top: i32) -> Option<Backdrop> {
        let (w, h) = (screen.width() as i32, screen.height() as i32 - top);
        if h <= 0 {
            return None;
        }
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
            let dc = CreateCompatibleDC(None);
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bmp.into());
            let dst = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            let src = &screen.data()[(top * w * 4) as usize..];
            for (d, s) in dst.iter_mut().zip(src.chunks_exact(4)) {
                *d = u32::from_le_bytes([s[2], s[1], s[0], 255]);
            }
            Some(Backdrop { dc, bmp, old, size: (w, h) })
        }
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        BACKDROP.store(0, Ordering::Relaxed);
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Its own procedure: it paints while the app is busy showing it, and only
/// posts the pointer on.
unsafe extern "system" fn host_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(h, &mut ps);
                let src = BACKDROP.load(Ordering::Relaxed);
                if src != 0 {
                    let r = ps.rcPaint;
                    let _ = BitBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(HDC(src as *mut _)), r.left, r.top, SRCCOPY);
                }
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let to = HWND(super::NOTIFY.load(Ordering::Relaxed) as *mut _);
            unsafe {
                let _ = PostMessageW(Some(to), WM_APP_MISSION, WPARAM(msg as usize), lp);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

struct Host(HWND);

impl Host {
    /// Hidden and fully transparent until `show`.
    fn new(w: i32, top: i32, h: i32) -> windows::core::Result<Host> {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let class = w!("macRustMission");
        unsafe {
            let instance = GetModuleHandleW(PCWSTR::null())?.into();
            ONCE.call_once(|| {
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(host_proc),
                    hInstance: instance,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: class,
                    ..Default::default()
                };
                RegisterClassExW(&wc);
            });
            // Not the whole monitor: Explorer would take it for a full-screen app.
            let host = Host(CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class,
                w!("macRust Mission Control"),
                WS_POPUP,
                0,
                top,
                w,
                h,
                None,
                None,
                Some(instance),
                None,
            )?);
            let disable = 1i32;
            let _ = DwmSetWindowAttribute(host.0, DWMWA_TRANSITIONS_FORCEDISABLED, (&disable as *const i32).cast(), 4);
            SetLayeredWindowAttributes(host.0, COLORREF(0), 0, LWA_ALPHA)?;
            Ok(host)
        }
    }

    fn show(&self) -> bool {
        unsafe {
            SetWindowPos(self.0, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                .is_ok()
                && RedrawWindow(Some(self.0), None, None, RDW_INVALIDATE | RDW_UPDATENOW).as_bool()
        }
    }

    fn alpha(&self, a: f32) {
        unsafe {
            let _ = SetLayeredWindowAttributes(self.0, COLORREF(0), (a.clamp(0.0, 1.0) * 255.0).round() as u8, LWA_ALPHA);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_HIDE);
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Thumb(isize);

impl Thumb {
    fn new(host: HWND, source: HWND) -> Option<Thumb> {
        unsafe { DwmRegisterThumbnail(host, source) }.ok().map(Thumb)
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

struct Item {
    hwnd: HWND,
    thumb: Thumb,
    /// The visible part of the thumbnail's source.
    source: RECT,
    /// Where the window is (screen px); for a minimized one, its slot.
    real: Rect,
    slot: Rect,
    minimized: bool,
}

impl Item {
    fn new(host: HWND, hwnd: HWND, real: Rect, slot: Rect, minimized: bool) -> Option<Item> {
        let thumb = Thumb::new(host, hwnd)?;
        let size = unsafe { DwmQueryThumbnailSourceSize(thumb.0) }.ok()?;
        // The invisible resize borders are cut off.
        let (l, t, r, b) = if minimized {
            // Its whole size is known; the extra width is a border on each side.
            let whole = winops::restore_frame(hwnd, Some((0, 0, 0, 0))).filter(|w| !w.1).map_or(size.cx, |w| w.0.w);
            let side = (whole - size.cx).clamp(0, 32) / 2;
            (side, 0, side, side)
        } else {
            winops::borders(hwnd)
        };
        // DWM may leave them out of the size and still count from the
        // window's corner (see `scale::framed`).
        let framed = minimized || (size.cx, size.cy) == (real.w.round() as i32, real.h.round() as i32);
        let source = if framed {
            RECT { left: l, top: t, right: l + size.cx, bottom: t + size.cy }
        } else {
            RECT { left: l, top: t, right: size.cx - r, bottom: size.cy - b }
        };
        (source.right > source.left && source.bottom > source.top).then_some(Item { hwnd, thumb, source, real, slot, minimized })
    }

    fn update(&self, m: &Motion, top: i32) -> bool {
        // A minimized window has no place on screen to fly from: it fades.
        let (rect, opacity) = if self.minimized {
            (self.slot, m.progress())
        } else {
            (m.place(self.real, self.slot), m.fade())
        };
        let (l, t, r, b) = rect.edges();
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: RECT { left: l, top: t - top, right: r, bottom: b - top },
            rcSource: self.source,
            opacity: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
        };
        unsafe { DwmUpdateThumbnailProperties(self.thumb.0, &props) }.is_ok()
    }
}

struct Open {
    kind: Kind,
    motion: Motion,
    /// Before `host`: unregistered while their window still exists.
    items: Vec<Item>,
    host: Host,
    top: i32,
    hover: Option<HWND>,
    front: HWND,
    since: std::time::Instant,
}

#[derive(Default)]
pub(super) struct State {
    open: Option<Open>,
    overlay: Option<Surface>,
    backdrop: Option<Backdrop>,
    hotkeys: bool,
}

fn rect(r: macrust_ui::WinRect) -> Rect {
    Rect { x: r.x as f32, y: r.y as f32, w: r.w as f32, h: r.h as f32 }
}

fn on_primary(h: HWND) -> bool {
    unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) == MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY) }
}

impl App {
    /// Ctrl+Up and Ctrl+Down, held only while no full-screen app is in front.
    pub(super) fn mission_hotkeys(&mut self, on: bool) {
        let on = on && self.settings.mission_keys;
        if on == self.mc.hotkeys {
            return;
        }
        self.mc.hotkeys = on;
        for (id, vk, name) in [(HOTKEY_MISSION, VK_UP, "Ctrl+Up"), (HOTKEY_APP_WINDOWS, VK_DOWN, "Ctrl+Down")] {
            unsafe {
                if !on {
                    let _ = UnregisterHotKey(Some(self.bar_s.hwnd), id);
                } else if RegisterHotKey(Some(self.bar_s.hwnd), id, MOD_CONTROL | MOD_NOREPEAT, vk.0 as u32).is_err() {
                    log(format!("{name} is taken by another program; Mission Control has no key for it"));
                }
            }
        }
    }

    /// Screen, wallpaper or theme changed.
    pub(super) fn mission_invalidate(&mut self) {
        self.mission_abort();
        self.mc.backdrop = None;
    }

    /// Shows every window of the primary monitor, or closes what is shown.
    pub(super) fn open_mission_control(&mut self) {
        self.mission_toggle(Kind::All);
    }

    /// Shows the front app's windows, or closes what is shown.
    pub(super) fn open_app_windows(&mut self) {
        self.mission_toggle(Kind::App);
    }

    fn mission_toggle(&mut self, kind: Kind) {
        self.hide_apps();
        match &mut self.mc.open {
            Some(o) if !o.motion.is_open() && o.kind == kind => {
                o.motion.set_open(true);
                o.since = std::time::Instant::now();
                o.front = unsafe { GetForegroundWindow() };
                OVERVIEW.store(true, Ordering::Relaxed);
            }
            Some(o) if o.motion.is_open() => self.mission_close(None),
            _ => {
                self.mission_abort();
                self.mission_open(kind);
            }
        }
    }

    /// The windows to show: front to back, shown ones then minimized ones.
    fn mission_windows(&self, kind: Kind) -> Option<(Vec<HWND>, Vec<HWND>)> {
        let only = match kind {
            Kind::All => None,
            // On the desktop: nothing is in front.
            Kind::App => Some(&self.fg_app()?.windows),
        };
        let (mut shown, mut minimized) = (Vec::new(), Vec::new());
        for h in switcher::stacking() {
            let listed = match only {
                Some(w) => w.contains(&h),
                None => self.running.iter().any(|a| a.windows.contains(&h)),
            };
            if !listed || !tracker::is_app_window(h) || !on_primary(h) {
                continue;
            }
            if winops::is_minimized(h) {
                if kind == Kind::App {
                    minimized.push(h);
                }
            } else {
                shown.push(h);
            }
        }
        Some((shown, minimized))
    }

    fn mission_open(&mut self, kind: Kind) {
        // It shows the windows of the primary display, there.
        if self.mon.full(0) {
            return;
        }
        self.close_menu(true);
        if self.spot.is_visible() {
            self.hide_search();
        }
        let Some((shown, minimized)) = self.mission_windows(kind) else { return };
        if kind == Kind::App && shown.is_empty() && minimized.is_empty() {
            return;
        }
        let s = self.screen.scale;
        let (sw, sh, top) = (self.screen.w, self.screen.h, self.bar.height_px());
        let dock = if self.settings.reserve_dock && self.mon.dock == 0 { self.dock.reserved_height() } else { 0 };
        let area = Rect {
            x: MARGIN * s,
            y: top as f32 + MARGIN * s,
            w: sw as f32 - 2.0 * MARGIN * s,
            h: (sh - top - dock) as f32 - 2.0 * MARGIN * s,
        };

        if self.mc.backdrop.as_ref().is_none_or(|b| b.size != (sw, sh - top)) {
            let screen = system::wallpaper(sw as u32, sh as u32)
                .unwrap_or_else(|| wallpaper::procedural(sw as u32, sh as u32, self.ctx.theme.dark));
            self.mc.backdrop = Backdrop::new(&screen, top);
        }
        let Some(backdrop) = &self.mc.backdrop else { return };
        BACKDROP.store(backdrop.dc.0 as isize, Ordering::Relaxed);
        let host = match Host::new(sw, top, sh - top) {
            Ok(h) => h,
            Err(e) => {
                log(format!("Mission Control: no window: {e}"));
                return;
            }
        };

        let shown: Vec<(HWND, Rect)> = shown.into_iter().filter_map(|h| Some((h, rect(winops::frame_rect(h)?)))).collect();
        let minimized: Vec<(HWND, Rect)> =
            minimized.into_iter().filter_map(|h| Some((h, rect(winops::restore_frame(h, None)?.0)))).collect();
        let frames = |v: &[(HWND, Rect)]| v.iter().map(|w| w.1).collect::<Vec<_>>();
        let (slots, small) = mission::arrange_expose(&frames(&shown), &frames(&minimized), area, GAP * s);
        let wanted = shown.len() + minimized.len();
        // Back to front: DWM draws later thumbnails over earlier ones.
        let mut items: Vec<Item> = minimized
            .iter()
            .zip(small)
            .filter_map(|(&(h, _), slot)| Item::new(host.0, h, slot, slot, true))
            .collect();
        items.extend(shown.iter().zip(slots).rev().filter_map(|(&(h, real), slot)| Item::new(host.0, h, real, slot, false)));
        if items.is_empty() && wanted > 0 {
            log("Mission Control: DWM gave no thumbnails");
            return;
        }

        let motion = Motion::new(!system::animation_effects_enabled());
        for i in &items {
            i.update(&motion, top);
        }
        if !host.show() {
            return;
        }
        host.alpha(motion.fade());
        // The Dock and the menu bar stay above.
        self.dock_s.raise();
        self.bar_s.raise();
        self.corners_raise();
        OVERVIEW.store(true, Ordering::Relaxed);
        trace(format!("mission: open {kind:?}, {} of {wanted} windows", items.len()));
        let front = unsafe { GetForegroundWindow() };
        self.mc.open = Some(Open { kind, motion, items, host, top, hover: None, front, since: std::time::Instant::now() });
    }

    /// Flies the windows back; `choose` comes to the front.
    fn mission_close(&mut self, choose: Option<HWND>) {
        let Some(o) = &mut self.mc.open else { return };
        OVERVIEW.store(false, Ordering::Relaxed);
        o.hover = None;
        o.motion.set_open(false);
        if let Some(h) = choose
            && let Some(i) = o.items.iter().position(|i| i.hwnd == h)
        {
            let mut item = o.items.remove(i);
            // Registered again to be drawn over the others on the way.
            if let Some(t) = Thumb::new(o.host.0, h) {
                item.thumb = t;
            }
            if item.minimized
                && let Some((r, _)) = winops::restore_frame(h, None)
            {
                item.real = rect(r);
                item.minimized = false;
            }
            item.update(&o.motion, o.top);
            o.items.push(item);
            winops::activate(h);
        }
        if let Some(s) = &mut self.mc.overlay {
            s.hide();
        }
    }

    /// Gone at once, without motion.
    pub(super) fn mission_abort(&mut self) {
        if self.mc.open.take().is_some() {
            OVERVIEW.store(false, Ordering::Relaxed);
            trace("mission: closed");
        }
        if let Some(s) = &mut self.mc.overlay {
            s.hide();
        }
    }

    pub(super) fn mission_escape(&mut self) {
        self.mission_close(None);
    }

    /// Something else came to the front (Win key, a notification).
    pub(super) fn mission_foreground(&mut self) {
        let Some(o) = &mut self.mc.open else { return };
        let fg = unsafe { GetForegroundWindow() };
        if !o.motion.is_open() || fg.is_invalid() || fg == o.front {
            return;
        }
        if o.since.elapsed().as_millis() < SETTLE_MS {
            o.front = fg;
        } else {
            self.mission_abort();
        }
    }

    /// Windows that closed meanwhile drop out; the others stay put.
    pub(super) fn mission_windows_changed(&mut self) {
        let Some(o) = &mut self.mc.open else { return };
        let before = o.items.len();
        o.items.retain(|i| tracker::is_app_window(i.hwnd));
        if o.items.len() != before && o.hover.take().is_some() && let Some(s) = &mut self.mc.overlay {
            s.hide();
        }
    }

    fn mission_point(&mut self, x: f32, y: f32) {
        let Some(o) = &mut self.mc.open else { return };
        if !o.motion.is_open() {
            return;
        }
        let y = y + o.top as f32;
        let hit = o.items.iter().rev().find(|i| {
            let r = i.slot;
            x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
        });
        let over = hit.map(|i| (i.hwnd, i.slot));
        if over.map(|v| v.0) == o.hover {
            return;
        }
        // The outline belongs to the settled layout.
        if o.motion.animating() {
            return;
        }
        o.hover = over.map(|v| v.0);
        let Some((h, slot)) = over else {
            if let Some(s) = &mut self.mc.overlay {
                s.hide();
            }
            return;
        };
        let (r, Some(pm)) = mission::hover(&self.ctx, slot, &tracker::title(h), self.screen.scale) else { return };
        let s = self
            .mc
            .overlay
            .get_or_insert_with(|| Surface::new(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, "macRust window title"));
        s.prepare(r);
        s.pm = pm;
        s.present();
        s.raise();
    }

    fn mission_click(&mut self, x: f32, y: f32) {
        let Some(o) = &self.mc.open else { return };
        if !o.motion.is_open() {
            return;
        }
        let y = y + o.top as f32;
        // By where they are now, so a click during the opening lands right.
        let hit = o.items.iter().rev().find(|i| {
            let r = if i.minimized { i.slot } else { o.motion.place(i.real, i.slot) };
            x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
        });
        let choose = hit.map(|i| i.hwnd);
        self.mission_close(choose);
    }

    /// Messages of Mission Control; true if handled.
    pub(super) fn mission_msg(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        match msg {
            WM_HOTKEY if wp.0 as i32 == HOTKEY_MISSION => self.open_mission_control(),
            WM_HOTKEY if wp.0 as i32 == HOTKEY_APP_WINDOWS => self.open_app_windows(),
            WM_APP_MISSION => {
                let (x, y) = super::lparam_point(lp);
                if wp.0 as u32 == WM_LBUTTONUP {
                    self.mission_click(x, y);
                } else {
                    self.mission_point(x, y);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn mission_animating(&self) -> bool {
        self.mc.open.as_ref().is_some_and(|o| o.motion.animating() || o.motion.closed())
    }

    pub(super) fn mission_frame(&mut self, dt: f32) {
        let Some(o) = self.mc.open.as_mut().filter(|o| o.motion.animating() || o.motion.closed()) else { return };
        o.motion.step(dt);
        if o.motion.closed() {
            self.mission_abort();
            return;
        }
        o.host.alpha(o.motion.fade());
        let mut failed = 0;
        for i in &o.items {
            failed += usize::from(!i.update(&o.motion, o.top));
        }
        // A window that closed takes its thumbnail with it; all failing means DWM did.
        if failed > 0 && failed == o.items.len() {
            log("Mission Control: thumbnails stopped updating");
            self.mission_abort();
        }
    }
}
