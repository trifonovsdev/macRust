//! The Dock's Win32 side of dragging icons and auto-hiding.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SYSKEYDOWN, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
    GetCursorPos, KillTimer, SetTimer, WM_MOUSEMOVE, WM_TIMER,
};

use super::*;

const WM_MOUSELEAVE: u32 = 0x02A3;
const KEY_SEPARATOR: &str = "special:separator";
/// A key taken from the focused app while the Dock needs it (wParam = vk).
const WM_APP_DOCK_KEY: u32 = WM_APP + 20;

// One-shot timers on the menu bar window: none runs while the pointer is away
// from the Dock and the screen edge.
const TIMER_DOCK_SHOW: usize = 20;
const TIMER_DOCK_HIDE: usize = 21;
/// Neither delay is measured (TAHOE-DOCK-2.md has none).
const SHOW_DWELL_MS: u32 = 200;
const HIDE_GRACE_MS: u32 = 300;

/// The keyboard hook takes only Esc unless a stack is open.
static DOCK_ARROWS: AtomicBool = AtomicBool::new(false);

pub(super) struct DockExt {
    /// Carries a dragged icon anywhere on screen; the Dock window stays put.
    ghost_s: Surface,
    key_hook: Option<HHOOK>,
    /// Summons a hidden Dock: a strip on the bottom edge, so nothing polls.
    strip_s: Surface,
}

impl DockExt {
    pub(super) fn new() -> Self {
        Self {
            ghost_s: Surface::new(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, "macRust dock drag"),
            key_hook: None,
            strip_s: Surface::new(WS_EX_NOACTIVATE, "macRust dock edge"),
        }
    }
}

/// The Dock window never takes focus, so Esc is read with a hook.
unsafe extern "system" fn dock_keys(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let info = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let vk = VIRTUAL_KEY(info.vkCode as u16);
        let wanted = vk == VK_ESCAPE || (DOCK_ARROWS.load(Ordering::Relaxed) && matches!(vk.0, 0x0D | 0x25..=0x28));
        if wanted && notify(WM_APP_DOCK_KEY, vk.0 as usize) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

impl App {
    /// Messages the Dock's extensions take before the shared handling; `None`
    /// lets it go on.
    pub(super) fn dock_ext_message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if msg == WM_APP_DOCK_KEY {
            self.dock_key(VIRTUAL_KEY(wp.0 as u16));
            return Some(LRESULT(0));
        }
        if msg == WM_TIMER && hwnd == self.bar_s.hwnd && matches!(wp.0, TIMER_DOCK_SHOW | TIMER_DOCK_HIDE) {
            let _ = unsafe { KillTimer(Some(hwnd), wp.0) };
            if wp.0 == TIMER_DOCK_SHOW {
                self.dock_reveal();
            } else {
                self.dock_hide_check();
            }
            return Some(LRESULT(0));
        }
        if hwnd == self.ext.strip_s.hwnd {
            match msg {
                WM_MOUSEMOVE => {
                    if self.ext.strip_s.track_leave() {
                        unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_DOCK_SHOW, SHOW_DWELL_MS, None) };
                    }
                }
                WM_MOUSELEAVE => {
                    self.ext.strip_s.left();
                    let _ = unsafe { KillTimer(Some(self.bar_s.hwnd), TIMER_DOCK_SHOW) };
                }
                _ => return None,
            }
            return Some(LRESULT(0));
        }
        if hwnd != self.dock_s.hwnd {
            return None;
        }
        match msg {
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_point(lp);
                self.dock.mouse_down(x, y);
                // The pointer leaves the layered window during a drag.
                if self.dock.captures() {
                    unsafe { SetCapture(hwnd) };
                }
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lp);
                self.dock.mouse_up(x, y);
                // Its WM_CAPTURECHANGED arrives nested and is dropped.
                if unsafe { GetCapture() } == hwnd {
                    let _ = unsafe { ReleaseCapture() };
                }
                self.dock_hide_soon();
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                self.dock.cancel_drag();
                self.dock_hide_soon();
            }
            // Back over a Dock that is sliding away: it returns.
            WM_MOUSEMOVE => {
                if self.settings.dock_autohide && !self.fullscreen {
                    self.dock.set_shown(true, true);
                }
                return None;
            }
            WM_MOUSELEAVE => {
                self.dock_hide_soon();
                return None;
            }
            _ => return None,
        }
        self.dock_s.dirty = true;
        Some(LRESULT(0))
    }

    fn dock_key(&mut self, vk: VIRTUAL_KEY) {
        if vk == VK_ESCAPE && self.dock.captures() {
            self.dock.cancel_drag();
            let _ = unsafe { ReleaseCapture() };
            self.dock_s.dirty = true;
            self.dock_hide_soon();
        }
    }

    // -------------------------------------------------------------------
    // Auto-hide

    /// A hidden Dock keeps no work area.
    pub(super) fn dock_reserves(&self) -> bool {
        self.settings.reserve_dock && !self.settings.dock_autohide
    }

    pub(super) fn dock_ext_start(&mut self) {
        self.dock.set_reduce_motion(!system::animation_effects_enabled());
        if self.settings.dock_autohide {
            self.dock.set_shown(false, false);
        }
    }

    /// Call whenever something that held the Dock up may be gone.
    pub(super) fn dock_hide_soon(&mut self) {
        if self.settings.dock_autohide && !self.fullscreen {
            unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_DOCK_HIDE, HIDE_GRACE_MS, None) };
        }
    }

    fn dock_reveal(&mut self) {
        if !self.settings.dock_autohide || self.fullscreen {
            return;
        }
        // Asked now: the fullscreen state may still be waiting for confirmation.
        if winops::foreground_fullscreen(self.own_pid, self.dock.window_rect(), false).cover.is_some() {
            return;
        }
        self.dock.set_shown(true, true);
        self.dock_s.dirty = true;
        self.ext.strip_s.hide();
        self.ext.strip_s.left();
        // The pointer may already have moved on without touching the Dock.
        unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_DOCK_HIDE, 2 * HIDE_GRACE_MS, None) };
    }

    fn dock_hide_check(&mut self) {
        if !self.settings.dock_autohide || self.fullscreen {
            return;
        }
        // Each of these calls `dock_hide_soon` again when it ends.
        if self.dock.captures() || matches!(self.menu_owner, Some(MenuOwner::Dock(_))) {
            return;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        if self.dock.pointer_inside() || self.dock.holds(pt.x as f32, pt.y as f32) {
            return;
        }
        self.dock.set_shown(false, true);
        self.dock_s.dirty = true;
    }

    /// Over a fullscreen window nothing of auto-hide may show; the media
    /// viewer's reveal draws the Dock in full.
    pub(super) fn dock_fullscreen(&mut self, on: bool) {
        for t in [TIMER_DOCK_SHOW, TIMER_DOCK_HIDE] {
            let _ = unsafe { KillTimer(Some(self.bar_s.hwnd), t) };
        }
        self.ext.strip_s.hide();
        self.ext.strip_s.left();
        self.ext.ghost_s.hide();
        self.dock.cancel_drag();
        self.dock.set_shown(on || !self.settings.dock_autohide, false);
    }

    /// The strip is up exactly while the Dock is hidden.
    fn dock_strip_sync(&mut self) {
        if !self.settings.dock_autohide || self.fullscreen || !self.dock.hidden() {
            self.ext.strip_s.hide();
            self.ext.strip_s.left();
            return;
        }
        if self.dock_s.shown {
            self.dock_s.hide();
            self.dock_s.left();
            self.dock.mouse_leave();
        }
        self.dock_s.dirty = false;
        let r = self.dock.edge_strip();
        let s = &mut self.ext.strip_s;
        if s.shown && s.rect == r {
            return;
        }
        s.prepare(r);
        // Alpha 1: invisible, yet it takes the pointer.
        macrust_ui::gfx::put_rect(&mut s.pm, 0.0, 0.0, r.w as f32, r.h as f32, [0, 0, 0, 1]);
        s.present();
        s.raise();
    }

    pub(super) fn dock_separator_menu(&mut self, x: f32, y: f32) {
        let s = self.ctx.strings;
        self.close_menu(false);
        let entries = vec![
            MenuEntry::item(if self.settings.dock_autohide { s.hiding_off } else { s.hiding_on }, T_DOCK_HIDING),
            MenuEntry::item(if self.settings.magnify { s.magnification_off } else { s.magnification_on }, T_DOCK_MAGNIFY),
        ];
        let r = self.dock.window_rect();
        let gap = 10.0 * self.screen.scale;
        let owner = MenuOwner::Dock(KEY_SEPARATOR.into());
        self.open_menu(entries, owner, Anchor::Above(r.x as f32 + x, r.y as f32 + y - gap));
    }

    pub(super) fn toggle_magnification(&mut self) {
        self.settings.magnify = !self.settings.magnify;
        self.dock.cfg.magnify = self.settings.magnify;
        config::set_setting("magnification", self.settings.magnify);
        self.dock_s.dirty = true;
    }

    pub(super) fn toggle_dock_autohide(&mut self) {
        let on = !self.settings.dock_autohide;
        self.settings.dock_autohide = on;
        config::set_setting("dock_autohide", on);
        if on {
            if self.settings.reserve_dock {
                system::appbar_remove(self.dock_s.hwnd);
                workarea::release();
            }
            // The pointer is on the menu just used; the Dock leaves after it.
            self.dock_hide_soon();
        } else {
            self.dock.set_shown(true, true);
            if self.settings.reserve_dock {
                system::appbar_register(self.dock_s.hwnd);
            }
        }
        // Also schedules the work area check that refits maximized windows.
        self.place_appbars();
        self.dock_s.dirty = true;
    }

    /// Runs before the Dock is rendered: the carried icon and the Esc hook
    /// follow the Dock's state.
    pub(super) fn dock_ext_render(&mut self) {
        if !self.dock_s.dirty {
            // Nothing changed: the strip and the drag window are current.
            return;
        }
        // The app being carried quit: nothing is left to hold.
        if !self.dock.captures() && unsafe { GetCapture() } == self.dock_s.hwnd {
            let _ = unsafe { ReleaseCapture() };
        }
        match self.dock.ghost_rect() {
            Some(r) if !self.fullscreen => {
                let s = &mut self.ext.ghost_s;
                let fresh = !s.shown;
                s.prepare(r);
                self.dock.draw_ghost(&mut s.pm, &self.ctx);
                s.present();
                if fresh {
                    s.raise();
                }
            }
            _ => self.ext.ghost_s.hide(),
        }
        self.dock_key_hook(self.dock.dragging());
        self.dock_strip_sync();
    }

    fn dock_key_hook(&mut self, on: bool) {
        match (on, self.ext.key_hook) {
            (true, None) => {
                self.ext.key_hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(dock_keys), None, 0) }.ok();
            }
            (false, Some(h)) => {
                let _ = unsafe { UnhookWindowsHookEx(h) };
                self.ext.key_hook = None;
            }
            _ => {}
        }
    }

    /// A drag changed the kept apps: `keys` are their Dock keys, in order.
    pub(super) fn dock_pins(&mut self, keys: &[String]) {
        let mut pins = Vec::with_capacity(keys.len());
        for k in keys {
            if let Some(p) = self.pins.iter().find(|p| p.source.key() == *k) {
                pins.push(p.clone());
            } else if let Some(t) = self.targets.get(k)
                && let Some(source) = t.source.clone()
            {
                self.dock.rekey(k, &source.key());
                pins.push(Pin { name: t.name.clone(), source });
            }
        }
        // A removed app that still runs goes on under its own key.
        for p in &self.pins {
            let key = p.source.key();
            if !keys.contains(&key)
                && let Some(a) = self.running.iter().chain(&self.lingering).find(|a| pin_matches(&p.source, a))
            {
                self.dock.rekey(&key, &a.key);
            }
        }
        self.pins = pins;
        config::save_pins(&self.pins);
        self.rebuild_dock();
    }
}
