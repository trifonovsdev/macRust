//! Hot corners: a tiny, almost invisible window in each corner that has an
//! action. The pointer entering it is the trigger, so nothing is polled and
//! there is no window at all while every corner is off (the default).

use macrust_ui::WinRect;
use macrust_ui::tiny_skia::Color;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, WM_MOUSEMOVE, WS_EX_NOACTIVATE};

use super::super::surface::Surface;
use super::super::system::{self, Power};
use super::super::util::trace;
use super::App;
use crate::hotcorners_logic::{self as logic, Action};

const WM_MOUSELEAVE: u32 = 0x02A3;

struct Corner {
    index: usize,
    surface: Surface,
    /// Fired and the pointer has not been away since.
    spent: bool,
}

#[derive(Default)]
pub(super) struct State {
    corners: Vec<Corner>,
}

/// Win+D: hides every window, or brings them back.
pub(super) fn show_desktop() {
    let key = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    };
    let (d, down) = (VIRTUAL_KEY(0x44), KEYBD_EVENT_FLAGS(0));
    let inputs = [key(VK_LWIN, down), key(d, down), key(d, KEYEVENTF_KEYUP), key(VK_LWIN, KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

impl App {
    /// Creates the windows of the corners in use, at the screen's size.
    pub(super) fn corners_sync(&mut self) {
        self.hc.corners.clear();
        for index in 0..4 {
            if self.settings.hot_corners[index] == Action::None {
                continue;
            }
            let (x, y) = logic::origin(index, self.screen.w, self.screen.h);
            let mut surface = Surface::new(WS_EX_NOACTIVATE, "macRust hot corner");
            surface.prepare(WinRect { x, y, w: logic::SIZE, h: logic::SIZE });
            // Alpha 1: invisible, but the pointer hits it.
            surface.pm.fill(Color::from_rgba8(0, 0, 0, 1));
            self.hc.corners.push(Corner { index, surface, spent: false });
        }
        self.corners_fullscreen(self.mon.full(0));
    }

    pub(super) fn corners_fullscreen(&mut self, on: bool) {
        for c in &mut self.hc.corners {
            if on {
                c.surface.hide();
            } else {
                c.surface.present();
                c.surface.raise();
            }
        }
    }

    /// Back above the menu bar and whatever else became topmost.
    pub(super) fn corners_raise(&self) {
        for c in &self.hc.corners {
            if c.surface.shown {
                c.surface.raise();
            }
        }
    }

    /// Pointer messages of the corner windows; true if handled.
    pub(super) fn corners_msg(&mut self, hwnd: HWND, msg: u32, _: WPARAM, _: LPARAM) -> bool {
        if !matches!(msg, WM_MOUSEMOVE | WM_MOUSELEAVE) {
            return false;
        }
        let (w, h) = (self.screen.w, self.screen.h);
        let Some(c) = self.hc.corners.iter_mut().find(|c| c.surface.hwnd == hwnd) else { return false };
        if msg == WM_MOUSELEAVE {
            c.surface.left();
            // Also sent when another window comes over the corner: only a
            // pointer that really went away may fire again.
            let mut p = Default::default();
            if unsafe { GetCursorPos(&mut p) }.is_ok() && !logic::contains(c.index, w, h, p.x, p.y) {
                c.spent = false;
            }
            return true;
        }
        if !c.surface.track_leave() || c.spent {
            return true;
        }
        c.spent = true;
        let held = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } < 0);
        if !logic::may_fire(held, self.mon.full(0)) {
            // A drag passing through does not use the corner up.
            c.spent = false;
            return true;
        }
        let action = self.settings.hot_corners[c.index];
        trace(format!("hot corner {}: {}", c.index, action.name()));
        match action {
            Action::None => {}
            Action::Mission => self.open_mission_control(),
            Action::AppWindows => self.open_app_windows(),
            Action::Desktop => {
                self.mission_abort();
                self.mini_desktop_shown();
                show_desktop();
            }
            Action::Lock => system::power(Power::Lock),
            Action::Notifications => self.toggle_notes(0),
        }
        true
    }
}
