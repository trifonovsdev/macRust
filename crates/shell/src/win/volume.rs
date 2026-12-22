//! The volume keys: macRust's own indicator instead of the Windows flyout.
//! A registered hotkey is delivered to us and to nobody else, so the volume is
//! changed here and the flyout never appears.

use macrust_ui::hud::{self, VolumeHud};
use macrust_ui::menubar::BarItem;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, WS_EX_NOACTIVATE};

use super::super::media::Command;
use super::super::surface::Surface;
use super::super::system;
use super::super::util::log;
use super::{App, TIMER_HUD};

const HOTKEY_FIRST: i32 = 50;
const QUIET: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(0);

pub(super) struct Volume {
    hud: Option<VolumeHud>,
    s: Surface,
    keys: bool,
}

impl Volume {
    pub(super) fn new() -> Self {
        Self { hud: None, s: Surface::new(WS_EX_NOACTIVATE, "macRust volume"), keys: false }
    }

    pub(super) fn animating(&self) -> bool {
        self.hud.as_ref().is_some_and(|h| h.animating())
    }

    pub(super) fn dirty(&self) -> bool {
        self.s.dirty && self.hud.is_some()
    }

    pub(super) fn grab(&mut self, hwnd: HWND) {
        let fine = MOD_SHIFT | MOD_ALT;
        let keys = [(QUIET, VK_VOLUME_UP), (QUIET, VK_VOLUME_DOWN), (QUIET, VK_VOLUME_MUTE), (fine, VK_VOLUME_UP), (fine, VK_VOLUME_DOWN)];
        for (i, (mods, vk)) in keys.into_iter().enumerate() {
            if unsafe { RegisterHotKey(Some(hwnd), HOTKEY_FIRST + i as i32, mods, vk.0 as u32) }.is_err() {
                log("the volume keys belong to another program; its indicator stays");
                self.keys = true;
                self.release(hwnd);
                return;
            }
        }
        self.keys = true;
    }

    pub(super) fn release(&mut self, hwnd: HWND) {
        if std::mem::take(&mut self.keys) {
            for i in 0..5 {
                unsafe {
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_FIRST + i);
                }
            }
        }
    }
}

impl App {
    /// True when the hotkey was one of the volume keys.
    pub(super) fn volume_key(&mut self, id: i32) -> bool {
        let (up, mute, fine) = match id - HOTKEY_FIRST {
            0 => (true, false, false),
            1 => (false, false, false),
            2 => (false, true, false),
            3 => (true, false, true),
            4 => (false, false, true),
            _ => return false,
        };
        let Some((mut value, mut muted, device)) = self.volume_now() else { return true };
        if let Some(h) = self.v.hud.as_ref().filter(|h| !h.finished()) {
            (value, muted) = h.state();
        }
        if mute {
            muted = !muted;
        } else {
            value = hud::step(value, up, fine);
            // As on a Mac, turning it up ends the silence.
            muted &= !up;
        }
        self.set_volume_state(value, muted, mute || up);
        match &mut self.v.hud {
            Some(h) if !h.finished() => {
                h.device = device;
                h.set(value, muted);
            }
            _ => {
                self.bars_unlit();
                self.mon.hud = self.mon.front;
                let on = self.screen_at(self.mon.hud);
                let mut h = VolumeHud::new(device, value, muted, on.scale);
                let r = on.place(h.window_rect(self.control_center_x(), on.w, self.bar_at(self.mon.hud).height_px()));
                if let Some(behind) = system::capture(r) {
                    h.set_backdrop(&behind);
                }
                self.v.s.prepare(r);
                self.v.s.raise();
                self.v.hud = Some(h);
            }
        }
        self.bar_mut(self.mon.hud).set_lit(Some(BarItem::Control));
        self.v.s.dirty = true;
        self.arm_hud_timer();
        true
    }

    fn control_center_x(&self) -> f32 {
        let on = self.mon.hud;
        self.bar_at(on).item_rect(BarItem::Control).map_or(self.screen_at(on).w as f32, |r| (r.0 + r.1) / 2.0)
    }

    fn arm_hud_timer(&self) {
        // Counted from the last press, whatever the animation does.
        unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_HUD, 1500, None) };
    }

    pub(super) fn hud_timer(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.bar_s.hwnd), TIMER_HUD);
        }
        if let Some(h) = &mut self.v.hud {
            h.expire();
            self.v.s.dirty = true;
        }
    }

    pub(super) fn hud_update(&mut self, dt: f32) {
        let Some(h) = &mut self.v.hud else { return };
        if h.animating() {
            h.update(dt);
            self.v.s.dirty = true;
        }
        if h.finished() {
            self.drop_hud();
        }
    }

    pub(super) fn drop_hud(&mut self) {
        if self.v.hud.take().is_some() {
            self.v.s.hide();
            self.bars_unlit();
        }
    }

    pub(super) fn hud_render(&mut self) {
        if self.v.s.dirty
            && let Some(h) = &self.v.hud
        {
            let r = self.v.s.rect;
            self.v.s.prepare(r);
            h.draw(&mut self.v.s.pm, &self.ctx);
            self.v.s.present();
        }
    }

    fn set_volume_state(&mut self, value: f32, muted: bool, mute_changed: bool) {
        self.media_send(Command::SetVolume(value));
        if mute_changed {
            self.media_send(Command::SetMuted(muted));
        }
    }
}
