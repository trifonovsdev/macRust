//! The Dock's Win32 side of dragging icons.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SYSKEYDOWN, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

use super::*;

/// A key taken from the focused app while the Dock needs it (wParam = vk).
const WM_APP_DOCK_KEY: u32 = WM_APP + 20;

/// The keyboard hook takes only Esc unless a stack is open.
static DOCK_ARROWS: AtomicBool = AtomicBool::new(false);

pub(super) struct DockExt {
    /// Carries a dragged icon anywhere on screen; the Dock window stays put.
    ghost_s: Surface,
    key_hook: Option<HHOOK>,
}

impl DockExt {
    pub(super) fn new() -> Self {
        Self { ghost_s: Surface::new(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, "macRust dock drag"), key_hook: None }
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
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => self.dock.cancel_drag(),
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
        }
    }

    /// Runs before the Dock is rendered: the carried icon and the Esc hook
    /// follow the Dock's state.
    pub(super) fn dock_ext_render(&mut self) {
        if !self.dock_s.dirty {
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
