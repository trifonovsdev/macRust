//! More than one monitor: a menu bar on every display, one Dock that a push
//! against a bottom edge calls over, and the full-screen state of each display.
//!
//! Display 0 is the primary: `App::screen`, `App::bar` and `App::bar_s`, as
//! before other displays were handled. The bars of the others mirror it. The
//! UI components work in px of their own display; `Screen::place` puts their
//! windows on the desktop. Only the Dock knows its origin itself.

use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};

use super::*;
use crate::fullscreen_logic::{Confirm, Cover};
use crate::monitors_logic::{self as logic, Monitor};

/// The desktop pictures of all displays are ready.
const WM_APP_WALLS: u32 = WM_APP + 35;
/// The pointer at a bottom edge: WPARAM 0, pushed LPARAM px past it; 1, it left.
const WM_APP_EDGE: u32 = WM_APP + 36;

/// The edge being pushed: left, right and the last row of its display.
static EDGE: [AtomicI32; 3] = [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)];

pub(super) struct Display {
    pub(super) m: Monitor,
    /// A full-screen window covers it: no bar, no Dock.
    full: bool,
    confirm: Confirm<winops::WindowIdentity>,
    cover: Option<Cover<winops::WindowIdentity>>,
    /// Its wallpaper; the one of the Dock's display is in `App::ctx` instead.
    vib: Option<Vibrancy>,
}

struct SideBar {
    bar: MenuBar,
    s: Surface,
}

type Walls = (u64, Vec<Vibrancy>);

pub(super) struct State {
    pub(super) displays: Vec<Display>,
    /// The bars of displays 1, 2...
    bars: Vec<SideBar>,
    /// The display with the Dock.
    pub(super) dock: usize,
    /// The display whose menu or panel is open, or was last.
    pub(super) at: usize,
    /// The display of the foreground window.
    pub(super) front: usize,
    /// Where the banner, the volume indicator and search were opened, and the
    /// bar that tray apps anchor to.
    pub(super) banner: usize,
    pub(super) hud: usize,
    pub(super) search: usize,
    tray: usize,
    /// The Dock is sliding away to come up on this display.
    moving: Option<usize>,
    /// Strips one pixel high that notice the pointer at a bottom edge.
    edges: Vec<(usize, Surface)>,
    push: logic::Push,
    /// The edge being pushed and the hook that measures it.
    pushing: Option<(usize, HHOOK)>,
    /// Counts wallpaper requests: only the newest answer is used.
    walls: u64,
    walls_tx: Sender<Walls>,
    walls_rx: Receiver<Walls>,
}

impl Default for State {
    fn default() -> Self {
        let (walls_tx, walls_rx) = channel();
        Self {
            displays: Vec::new(),
            bars: Vec::new(),
            dock: 0,
            at: 0,
            front: 0,
            banner: 0,
            hud: 0,
            search: 0,
            tray: 0,
            moving: None,
            edges: Vec::new(),
            push: logic::Push::default(),
            pushing: None,
            walls: 0,
            walls_tx,
            walls_rx,
        }
    }
}

impl State {
    pub(super) fn count(&self) -> usize {
        self.displays.len().max(1)
    }

    pub(super) fn several(&self) -> bool {
        self.displays.len() > 1
    }

    pub(super) fn full(&self, i: usize) -> bool {
        self.displays.get(i).is_some_and(|d| d.full)
    }

    fn rects(&self) -> Vec<WinRect> {
        self.displays.iter().map(|d| d.m.rect).collect()
    }

    fn bar_of(&self, hwnd: HWND) -> Option<usize> {
        self.bars.iter().position(|b| b.s.hwnd == hwnd).map(|i| i + 1)
    }

    pub(super) fn animating(&self) -> bool {
        self.moving.is_some()
    }

    pub(super) fn dirty(&self) -> bool {
        self.bars.iter().enumerate().any(|(i, b)| b.s.dirty && !self.full(i + 1))
    }
}

/// While the pointer is at a bottom edge. The hook sees where a movement
/// would have taken the pointer, before Windows stops it at the edge.
unsafe extern "system" fn edge_mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 as u32 == WM_MOUSEMOVE {
        let pt = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) }.pt;
        let [x0, x1, y] = [0, 1, 2].map(|i| EDGE[i].load(Ordering::Relaxed));
        let over = pt.y - y;
        let left = pt.x < x0 || pt.x >= x1 || over < 0;
        if left || over > 0 {
            let h = HWND(NOTIFY.load(Ordering::Relaxed) as *mut _);
            let _ = unsafe { PostMessageW(Some(h), WM_APP_EDGE, WPARAM(left as usize), LPARAM(over as isize)) };
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

impl App {
    pub(super) fn screen_at(&self, i: usize) -> Screen {
        match self.mon.displays.get(i) {
            Some(Display { m, .. }) if i > 0 => Screen { x: m.rect.x, y: m.rect.y, w: m.rect.w, h: m.rect.h, scale: m.scale },
            _ => self.screen,
        }
    }

    /// The display of the open menu or panel.
    pub(super) fn ui_screen(&self) -> Screen {
        self.screen_at(self.mon.at)
    }

    pub(super) fn dock_screen(&self) -> Screen {
        self.screen_at(self.mon.dock)
    }

    pub(super) fn bar_at(&self, i: usize) -> &MenuBar {
        i.checked_sub(1).and_then(|i| self.mon.bars.get(i)).map_or(&self.bar, |b| &b.bar)
    }

    /// The bar of display `i`, to change it: it is drawn again.
    pub(super) fn bar_mut(&mut self, i: usize) -> &mut MenuBar {
        match i.checked_sub(1).and_then(|i| self.mon.bars.get_mut(i)) {
            Some(b) => {
                b.s.dirty = true;
                &mut b.bar
            }
            None => {
                self.bar_s.dirty = true;
                &mut self.bar
            }
        }
    }

    pub(super) fn ui_bar(&self) -> &MenuBar {
        self.bar_at(self.mon.at)
    }

    pub(super) fn ui_bar_mut(&mut self) -> &mut MenuBar {
        self.bar_mut(self.mon.at)
    }

    /// The lowest row of display `i`'s bar, desktop px.
    pub(super) fn bar_bottom(&self, i: usize) -> i32 {
        self.screen_at(i).y + self.bar_at(i).height_px()
    }

    /// Menus and panels open on display `i` from now on.
    pub(super) fn open_at(&mut self, i: usize) {
        self.mon.at = i;
        // Clicks on this bar are its own business, see `ll_mouse`.
        let r = if self.mon.several() {
            let s = self.screen_at(i);
            [s.x, s.y, s.x + s.w, self.bar_bottom(i)]
        } else {
            [i32::MIN, i32::MIN, i32::MAX, self.bar.height_px()]
        };
        for (a, v) in BAR_RECT.iter().zip(r) {
            a.store(v, Ordering::Relaxed);
        }
    }

    /// The sharpest display decides the size of small icons.
    pub(super) fn max_scale(&self) -> f32 {
        self.mon.displays.iter().map(|d| d.m.scale).fold(self.screen.scale, f32::max)
    }

    // -------------------------------------------------------------------
    // Layout

    pub(super) fn displays_changed(&self) -> bool {
        let now = system::monitors();
        !now.is_empty() && !now.iter().eq(self.mon.displays.iter().map(|d| &d.m))
    }

    /// Reads the monitor layout; `App::screen` is already the primary.
    pub(super) fn displays_sync(&mut self) {
        let mut mons = system::monitors();
        if !mons.first().is_some_and(|m| m.primary) {
            let s = self.screen;
            mons = vec![Monitor { name: String::new(), rect: s.rect(), scale: s.scale, primary: true }];
        }
        if mons.iter().eq(self.mon.displays.iter().map(|d| &d.m)) {
            return;
        }
        let several = self.mon.several() || mons.len() > 1;
        if several {
            // They would hang in the wrong place, or on a display that is gone.
            self.close_menu(false);
            self.drop_banner();
            self.drop_hud();
            self.edge_left();
        }
        let old: Vec<Monitor> = self.mon.displays.iter().map(|d| d.m.clone()).collect();
        let dock = logic::dock_after(&old, self.mon.dock, &mons);
        let mut before = std::mem::take(&mut self.mon.displays);
        if let Some(d) = before.get_mut(self.mon.dock) {
            d.vib = self.ctx.vibrancy.take();
        }
        for m in mons {
            let same = before.iter().position(|d| d.m.name == m.name).or((!several && !before.is_empty()).then_some(0));
            self.mon.displays.push(match same {
                Some(j) => Display { m, ..before.remove(j) },
                None => Display { m, full: false, confirm: Confirm::default(), cover: None, vib: None },
            });
        }
        let n = self.mon.displays.len();
        self.mon.dock = dock;
        self.ctx.vibrancy = self.mon.displays[dock].vib.take();
        for i in [&mut self.mon.at, &mut self.mon.front, &mut self.mon.banner, &mut self.mon.hud, &mut self.mon.search, &mut self.mon.tray] {
            *i = if *i < n { *i } else { 0 };
        }
        if self.mon.moving.take().is_some() {
            self.dock.set_shown(!self.settings.dock_autohide, true);
        }

        for b in self.mon.bars.drain((n - 1).min(self.mon.bars.len())..) {
            system::appbar_remove(b.s.hwnd);
        }
        while self.mon.bars.len() < n - 1 {
            let s = Surface::new(WS_EX_NOACTIVATE, "macRust menu bar (other display)");
            system::appbar_register(s.hwnd);
            self.mon.bars.push(SideBar { bar: MenuBar::new(), s });
        }
        if self.mon.full(0) {
            self.bar_s.hide();
        }
        for (i, b) in self.mon.bars.iter_mut().enumerate() {
            if self.mon.displays[i + 1].full {
                b.s.hide();
            }
        }
        let full = self.mon.full(dock);
        if full != self.fullscreen {
            self.fullscreen = full;
            self.dock_fullscreen(full);
            if full {
                self.dock_s.hide();
            }
        }
        if several {
            for (i, l) in self.monitor_lines().iter().enumerate() {
                log(format!("monitor {i}: {l}"));
            }
        }
    }

    /// Fits the bars, the Dock and search to their displays.
    pub(super) fn displays_place(&mut self) {
        for i in 1..self.mon.count() {
            let s = self.screen_at(i);
            self.mon.bars[i - 1].bar.set_screen(s.w as f32, s.scale, &self.ctx);
        }
        self.mirror_bars();
        self.open_at(self.mon.at);
        self.search_place();
        self.dock_place();
        self.edges_sync();
    }

    fn dock_place(&mut self) {
        let d = self.dock_screen();
        self.dock.set_screen(d.w as f32, d.h as f32, d.scale);
        self.dock.set_origin(d.x, d.y);
        self.scale.set_place((d.x, d.y), self.bar_at(self.mon.dock).height_px());
        self.scale.prepare((d.w, d.h), self.settings.minimize_effect == "genie");
        self.dock_s.dirty = true;
        let several = self.mon.several();
        if let Some(cap) = &mut self.x.capture
            && cap.follow(d.rect(), several)
        {
            self.dock.clear_backdrop();
            self.backdrop_wake();
        }
    }

    fn search_place(&mut self) {
        let s = self.screen_at(self.mon.search);
        self.spot.set_screen(s.w as f32, s.h as f32, s.scale);
        self.spot_s.dirty = true;
    }

    pub(super) fn search_on(&mut self, i: usize) {
        if i != self.mon.search {
            self.mon.search = i;
            self.search_place();
        }
    }

    pub(super) fn side_appbars(&self, f: impl Fn(HWND)) {
        self.mon.bars.iter().for_each(|b| f(b.s.hwnd));
    }

    pub(super) fn place_side_appbars(&self) {
        for (i, b) in self.mon.bars.iter().enumerate() {
            system::appbar_place(b.s.hwnd, true, &self.screen_at(i + 1), b.bar.height_px());
        }
    }

    /// One line per monitor for the log and the diagnostic report.
    pub(super) fn monitor_lines(&self) -> Vec<String> {
        let line = |(i, d): (usize, &Display)| {
            let r = d.m.rect;
            let wa = workarea::current(r.x, r.y);
            let mut l = format!(
                "{} at {},{} {}x{} scale {:.2}, work area {},{} - {},{}",
                d.m.name, r.x, r.y, r.w, r.h, d.m.scale, wa.left, wa.top, wa.right, wa.bottom
            );
            for (on, what) in [(d.m.primary, "primary"), (i == self.mon.dock, "Dock"), (i == self.mon.front, "active"), (d.full, "full screen")] {
                if on {
                    l.push_str(", ");
                    l.push_str(what);
                }
            }
            l
        };
        self.mon.displays.iter().enumerate().map(line).collect()
    }

    // -------------------------------------------------------------------
    // Wallpapers

    /// The wallpaper of the primary was just read; the others can differ and
    /// are read off this thread.
    pub(super) fn walls_request(&mut self, primary: Vibrancy) {
        if self.mon.dock == 0 {
            self.ctx.vibrancy = Some(primary);
        } else {
            self.mon.displays[0].vib = Some(primary);
        }
        self.mon.walls += 1;
        if !self.mon.several() {
            return;
        }
        let mons: Vec<Monitor> = self.mon.displays.iter().map(|d| d.m.clone()).collect();
        let (turn, tx, target, dark) = (self.mon.walls, self.mon.walls_tx.clone(), NOTIFY.load(Ordering::Relaxed), self.ctx.theme.dark);
        std::thread::spawn(move || {
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            let v = system::wallpapers(&mons)
                .into_iter()
                .zip(&mons)
                .map(|(pm, m)| Vibrancy::new(&pm.unwrap_or_else(|| wallpaper::procedural(m.rect.w as u32, m.rect.h as u32, dark))))
                .collect();
            if tx.send((turn, v)).is_ok() {
                let _ = unsafe { PostMessageW(Some(HWND(target as *mut _)), WM_APP_WALLS, WPARAM(0), LPARAM(0)) };
            }
            if com {
                unsafe { CoUninitialize() };
            }
        });
    }

    fn walls_arrived(&mut self) {
        while let Ok((turn, walls)) = self.mon.walls_rx.try_recv() {
            if turn != self.mon.walls || walls.len() != self.mon.displays.len() {
                continue;
            }
            for (i, v) in walls.into_iter().enumerate() {
                if i == self.mon.dock {
                    self.ctx.vibrancy = Some(v);
                } else {
                    self.mon.displays[i].vib = Some(v);
                }
            }
            self.bars_contrast();
            self.dock_s.dirty = true;
        }
    }

    /// Dark or light text on every bar, by the wallpaper under it.
    pub(super) fn bars_contrast(&mut self) {
        self.bar_s.dirty = true;
        if !self.mon.several() {
            self.bar.update_contrast(&self.ctx);
            return;
        }
        for i in 0..self.mon.count() {
            let vib = if i == self.mon.dock { &self.ctx.vibrancy } else { &self.mon.displays[i].vib };
            let Some(vib) = vib else { continue };
            if i == 0 {
                self.bar.contrast_with(vib);
            } else {
                self.mon.bars[i - 1].bar.contrast_with(vib);
                self.mon.bars[i - 1].s.dirty = true;
            }
        }
    }

    // -------------------------------------------------------------------
    // Bars

    /// After the primary's bar got a new status, tray or setting.
    pub(super) fn mirror_bars(&mut self) {
        for b in &mut self.mon.bars {
            b.bar.mirror(&self.bar, &self.ctx);
            b.s.dirty = true;
        }
    }

    /// The events of all bars with their displays.
    pub(super) fn bar_events(&mut self) -> Vec<(usize, BarEvent)> {
        let mut v: Vec<_> = std::mem::take(&mut self.bar.events).into_iter().map(|e| (0, e)).collect();
        for (i, b) in self.mon.bars.iter_mut().enumerate() {
            v.extend(std::mem::take(&mut b.bar.events).into_iter().map(|e| (i + 1, e)));
        }
        v
    }

    /// No bar shows an open item.
    pub(super) fn bars_close(&mut self) {
        for i in 0..self.mon.count() {
            self.bar_mut(i).set_open(None);
        }
    }

    pub(super) fn bars_unlit(&mut self) {
        for i in 0..self.mon.count() {
            self.bar_mut(i).set_lit(None);
        }
    }

    /// Only the bar of the active display is at full strength.
    fn bars_dim(&mut self) {
        let n = self.mon.count();
        let menu = (0..n).find(|&i| self.bar_at(i).open_item().is_some());
        let lit = logic::active_bar(menu, self.mon.front, n);
        if self.bar.set_dimmed(lit != 0) {
            self.bar_s.dirty = true;
        }
        for (i, b) in self.mon.bars.iter_mut().enumerate() {
            if b.bar.set_dimmed(lit != i + 1) {
                b.s.dirty = true;
            }
        }
    }

    pub(super) fn bars_render(&mut self) {
        self.bars_dim();
        for i in 1..self.mon.count() {
            let s = self.screen_at(i);
            let full = self.mon.full(i);
            let b = &mut self.mon.bars[i - 1];
            if full || !b.s.dirty {
                continue;
            }
            b.s.prepare(s.place(b.bar.window_rect()));
            b.bar.draw(&mut b.s.pm, &self.ctx);
            b.s.present();
        }
    }

    fn side_bar_msg(&mut self, i: usize, msg: u32, lp: LPARAM) -> Option<LRESULT> {
        let (x, y) = lparam_point(lp);
        let b = &mut self.mon.bars[i - 1];
        match msg {
            WM_MOUSEMOVE => {
                b.s.track_leave();
                let before = b.bar.hovered_tray();
                b.bar.mouse_move(x, y);
                b.s.dirty = true;
                let now = b.bar.hovered_tray();
                if let Some(id) = now
                    && before != now
                {
                    self.tray_hover(i, id);
                }
            }
            WM_MOUSELEAVE => {
                b.s.left();
                b.bar.mouse_leave();
                b.s.dirty = true;
            }
            WM_LBUTTONDOWN => {
                b.bar.mouse_down(x, y);
                b.s.dirty = true;
            }
            WM_LBUTTONUP => {
                b.bar.mouse_up(x, y);
                b.s.dirty = true;
            }
            WM_RBUTTONUP => {
                b.bar.right_click(x);
                b.s.dirty = true;
            }
            // A changed scale comes without WM_DISPLAYCHANGE. The window also
            // gets this when it first moves to its display.
            WM_DPICHANGED if self.displays_changed() => {
                self.configure(true);
                self.observe_fullscreen(true);
            }
            WM_DPICHANGED => {}
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// The bar that tray apps hang their flyouts from: the last one used.
    pub(super) fn tray_bar(&self) -> usize {
        self.mon.tray
    }

    pub(super) fn tray_on(&mut self, i: usize) {
        if i != self.mon.tray {
            self.mon.tray = i;
            self.tray_rects();
        }
    }

    // -------------------------------------------------------------------
    // The active display and full screen

    /// Which display the foreground window is on. `event`: it has just come
    /// forward, so for the desktop, which spans all displays, the pointer tells.
    pub(super) fn front_sync(&mut self, event: bool) {
        if !self.mon.several() {
            return;
        }
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() || tracker::window_pid(fg) == self.own_pid {
            return;
        }
        let rects = self.mon.rects();
        let at = if tracker::is_desktop_class(&tracker::class_name(fg)) {
            let mut pt = POINT::default();
            (event && unsafe { GetCursorPos(&mut pt) }.is_ok()).then(|| logic::at_point(&rects, pt.x, pt.y))
        } else {
            winops::frame_rect(fg).filter(|_| !winops::is_minimized(fg)).map(|r| logic::owner(&rects, r))
        };
        if let Some(i) = at {
            self.front_on(i);
        }
    }

    pub(super) fn front_on(&mut self, i: usize) {
        if i != self.mon.front {
            self.mon.front = i;
            self.bars_dim();
            self.keys_follow();
        }
    }

    /// Shortcuts that belong to a full-screen app are left to it while its
    /// display is the active one.
    pub(super) fn keys_follow(&mut self) {
        if self.down {
            return;
        }
        let full = self.mon.full(self.mon.front);
        self.switcher_fullscreen(full);
        self.mission_hotkeys(!full);
    }

    /// Looks at every display once; true while a change waits for confirmation.
    pub(super) fn observe_displays(&mut self, now: Instant) -> bool {
        self.front_sync(false);
        let several = self.mon.several();
        let mut pending = false;
        for i in 0..self.mon.displays.len() {
            let (rect, full) = (self.mon.displays[i].m.rect, self.mon.full(i));
            let seen = winops::foreground_fullscreen(self.own_pid, rect, full);
            if i == self.mon.dock && self.media_viewer != seen.media_viewer {
                self.reset_media_dock();
                self.media_viewer = seen.media_viewer;
            }
            let mut cover = seen.cover;
            if several && full && cover.is_none() {
                cover = self.mon.displays[i].cover.filter(|c| {
                    logic::keeps_cover(i, self.mon.front, || winops::still_covers(c.window, rect, self.own_pid))
                });
            }
            let d = &mut self.mon.displays[i];
            if cover.is_some() {
                d.cover = cover;
            }
            if let Some(hide) = d.confirm.observe(full, cover, now) {
                self.set_fullscreen(i, hide);
            }
            pending |= self.mon.displays[i].confirm.pending();
        }
        pending
    }

    fn set_fullscreen(&mut self, i: usize, on: bool) {
        self.mon.displays[i].full = on;
        let dock = i == self.mon.dock;
        if dock {
            self.fullscreen = on;
        }
        self.keys_follow();
        if i == 0 {
            if on {
                self.mission_abort();
            }
            self.corners_fullscreen(on);
        }
        if dock {
            self.dock_fullscreen(on);
        }
        if on {
            self.close_menu(false);
            match i.checked_sub(1).and_then(|i| self.mon.bars.get_mut(i)) {
                Some(b) => b.s.hide(),
                None => self.bar_s.hide(),
            }
            if dock {
                self.dock_s.hide();
            }
        } else {
            if dock {
                self.reset_media_dock();
                self.dock_s.dirty = true;
            }
            self.bar_mut(i); // Marks it dirty: it comes back.
        }
        self.edges_sync();
    }

    // -------------------------------------------------------------------
    // The Dock moves to the display whose bottom edge is pushed

    /// A strip on every display that could get the Dock.
    fn edges_sync(&mut self) {
        self.edge_left();
        self.mon.edges.clear();
        if !self.mon.several() || self.down {
            return;
        }
        let rects = self.mon.rects();
        for i in 0..rects.len() {
            if i == self.mon.dock || self.mon.full(i) {
                continue;
            }
            let Some(r) = logic::edge_zone(&rects, i) else { continue };
            let mut s = Surface::new(WS_EX_NOACTIVATE, "macRust Dock summon");
            s.prepare(r);
            // Alpha 1: invisible, but the pointer hits it.
            macrust_ui::gfx::put_rect(&mut s.pm, 0.0, 0.0, r.w as f32, r.h as f32, [0, 0, 0, 1]);
            s.present();
            self.mon.edges.push((i, s));
        }
    }

    /// The pointer reached the edge of display `i`: its strip goes away, so
    /// clicks reach the window there, and the hook measures the push.
    fn edge_reached(&mut self, i: usize) {
        self.edge_left();
        let Some((_, s)) = self.mon.edges.iter_mut().find(|e| e.0 == i) else { return };
        for (a, v) in EDGE.iter().zip([s.rect.x, s.rect.x + s.rect.w, s.rect.y]) {
            a.store(v, Ordering::Relaxed);
        }
        if let Ok(h) = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(edge_mouse), None, 0) } {
            s.hide();
            self.mon.pushing = Some((i, h));
        }
    }

    fn edge_left(&mut self) {
        self.mon.push = logic::Push::default();
        let Some((i, h)) = self.mon.pushing.take() else { return };
        let _ = unsafe { UnhookWindowsHookEx(h) };
        if let Some((_, s)) = self.mon.edges.iter_mut().find(|e| e.0 == i) {
            s.present();
            s.raise();
        }
    }

    fn edge_pushed(&mut self, over: i32) {
        let Some((i, _)) = self.mon.pushing else { return };
        let held = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } < 0);
        if held || self.dock.captures() || self.mon.moving.is_some() || !self.mon.push.push(over, Instant::now()) {
            return;
        }
        trace(format!("Dock: called to monitor {i}"));
        self.close_menu(false);
        if self.fullscreen || self.dock.hidden() {
            self.dock_to(i);
            return;
        }
        self.dock.set_shown(false, true);
        self.mon.moving = Some(i);
    }

    /// From `frame`: the Dock has slid away, or something called it back.
    pub(super) fn dock_moving(&mut self) {
        let Some(i) = self.mon.moving else { return };
        if self.dock.hidden() {
            self.dock_to(i);
        } else if !self.dock.animating() {
            self.mon.moving = None;
        }
    }

    fn dock_to(&mut self, i: usize) {
        self.mon.moving = None;
        let from = self.mon.dock;
        if i == from || i >= self.mon.displays.len() || self.mon.full(i) {
            self.dock.set_shown(!self.settings.dock_autohide, true);
            return;
        }
        let reserves = self.dock_reserves();
        if reserves {
            system::appbar_remove(self.dock_s.hwnd);
            workarea::release_one(&self.mon.displays[from].m);
        }
        self.reset_media_dock();
        self.media_viewer = None;
        let vib = self.mon.displays[i].vib.take();
        self.mon.displays[from].vib = std::mem::replace(&mut self.ctx.vibrancy, vib);
        self.mon.dock = i;
        self.fullscreen = false;
        self.dock_s.hide();
        self.dock.mouse_leave();
        self.dock_place();
        // The pointer waits at the edge: a Dock that hides comes up first.
        self.dock.set_shown(false, false);
        self.dock.set_shown(true, true);
        self.dock_hide_soon();
        if reserves {
            system::appbar_register(self.dock_s.hwnd);
        }
        self.place_appbars();
        self.edges_sync();
        log(format!("Dock moved from monitor {from} to {i}"));
    }

    pub(super) fn monitors_msg(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_WALLS => self.walls_arrived(),
            WM_APP_EDGE if wp.0 == 0 => self.edge_pushed(lp.0 as i32),
            WM_APP_EDGE => self.edge_left(),
            _ => {
                if let Some(i) = self.mon.bar_of(hwnd) {
                    return self.side_bar_msg(i, msg, lp);
                }
                let i = self.mon.edges.iter().find(|e| e.1.hwnd == hwnd)?.0;
                if msg != WM_MOUSEMOVE {
                    return None;
                }
                self.edge_reached(i);
            }
        }
        Some(LRESULT(0))
    }

    /// Before the app bars go: nothing may be put back up.
    pub(super) fn monitors_stop(&mut self) {
        self.edge_left();
        self.mon.edges.clear();
        self.side_appbars(system::appbar_remove);
    }
}
