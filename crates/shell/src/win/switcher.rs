//! Alt+Tab: an app switcher instead of Windows' window switcher.
//!
//! RegisterHotKey cannot take Alt+Tab, so a low-level keyboard hook does. It
//! has a thread of its own with nothing else on its message loop: the hook
//! proc compares a few values and posts to the UI thread, so typing anywhere
//! never waits for the shell and Windows has no reason to drop the hook. An
//! elevated foreground window hides the keys from it; Windows' own switcher
//! works then.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use macrust_ui::WinRect;
use macrust_ui::switcher::{Switcher, SwitcherItem};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EnumWindows, GWL_STYLE, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongW,
    GetWindowPlacement, GetWindowRect, SW_SHOWNORMAL, WINDOWPLACEMENT, WS_MINIMIZEBOX, KBDLLHOOKSTRUCT, KillTimer, LLKHF_ALTDOWN, MSG, PM_NOREMOVE,
    PeekMessageW, PostMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_APP, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER, WS_EX_NOACTIVATE,
};
use windows::core::{BOOL, PCWSTR};

use super::super::surface::Surface;
use super::super::system;
use super::super::util::{log, trace};
use super::super::winops;
use super::App;
use crate::switcher_logic::{Cmd, Env, KeyEvent, Keys, Mru, Session};

/// A decision of the keyboard hook; WPARAM is `encode(Cmd)`.
const WM_APP_SWITCH: u32 = WM_APP + 40;
/// Win+Down on the window in WPARAM, taken from Windows.
const WM_APP_WIN_DOWN: u32 = WM_APP + 41;
/// Thread message: install the hook afresh.
const WM_APP_REHOOK: u32 = WM_APP + 1;
const TIMER_SHOW: usize = 40;
const TIMER_WATCH: usize = 41;
/// A quicker Alt+Tab switches without flashing the panel.
const SHOW_DELAY_MS: u32 = 120;
/// Looks for a release of Alt the hook did not see; runs only during a session.
const WATCH_MS: u32 = 50;
/// Marks our own injected key (dwExtraInfo).
const MARK: usize = 0x6D52_7377;
/// Unassigned virtual key.
const VK_MASK: u16 = 0xE8;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Win+Down is ours: Windows would hide the window before the effect covers it.
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static FULLSCREEN: AtomicBool = AtomicBool::new(false);
/// Mission Control is up: typing is held back and Esc closes it.
pub(super) static OVERVIEW: AtomicBool = AtomicBool::new(false);
/// The UI ended the session; the hook drops it too.
static RESET: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static KEYS: RefCell<Keys> = RefCell::new(Keys::default());
}

fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}

fn encode(c: Cmd) -> usize {
    match c {
        Cmd::Open { back } => usize::from(back),
        Cmd::Step { back } => 2 + usize::from(back),
        Cmd::Commit => 4,
        Cmd::Cancel => 5,
        Cmd::Quit => 6,
        Cmd::Minimize => 7,
        Cmd::CloseOverview => 8,
    }
}

fn decode(v: usize) -> Cmd {
    match v {
        0 | 1 => Cmd::Open { back: v == 1 },
        2 | 3 => Cmd::Step { back: v == 3 },
        4 => Cmd::Commit,
        6 => Cmd::Quit,
        7 => Cmd::Minimize,
        8 => Cmd::CloseOverview,
        _ => Cmd::Cancel,
    }
}

fn send_mask() {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(VK_MASK), dwFlags: flags, dwExtraInfo: MARK, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

/// The window in front, if Win+Down puts it away: a maximized or snapped one
/// only changes its size. Asks the window nothing.
fn minimizes_on_win_down() -> Option<HWND> {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let mut r = RECT::default();
    unsafe {
        let h = GetForegroundWindow();
        GetWindowPlacement(h, &mut p).ok()?;
        GetWindowRect(h, &mut r).ok()?;
        let n = p.rcNormalPosition;
        // A snapped window is not of its normal size.
        let normal = p.showCmd == SW_SHOWNORMAL.0 as u32 && (n.right - n.left, n.bottom - n.top) == (r.right - r.left, r.bottom - r.top);
        // Finder's windows have their own way into the Dock.
        let ours = super::super::files::owns_window(h);
        (normal && !ours && GetWindowLongW(h, GWL_STYLE) as u32 & WS_MINIMIZEBOX.0 != 0).then_some(h)
    }
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if info.dwExtraInfo != MARK {
            let e = KeyEvent {
                vk: info.vkCode,
                down: matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
                alt: info.flags.0 & LLKHF_ALTDOWN.0 != 0,
            };
            let env = Env {
                enabled: ENABLED.load(Ordering::Relaxed),
                fullscreen: FULLSCREEN.load(Ordering::Relaxed),
                overview: OVERVIEW.load(Ordering::Relaxed),
                ctrl: held(VK_CONTROL),
                shift: held(VK_SHIFT),
                win: held(VK_LWIN) || held(VK_RWIN),
            };
            if e.down
                && e.vk == u32::from(VK_DOWN.0)
                && env.win
                && !(env.ctrl || env.shift || e.alt || env.fullscreen)
                && WIN_DOWN.load(Ordering::Relaxed)
                && let Some(h) = minimizes_on_win_down()
            {
                let ui = HWND(super::NOTIFY.load(Ordering::Relaxed) as *mut _);
                if unsafe { PostMessageW(Some(ui), WM_APP_WIN_DOWN, WPARAM(h.0 as usize), LPARAM(0)) }.is_ok() {
                    // Win alone would open the Start menu when it comes up.
                    send_mask();
                    return LRESULT(1);
                }
            }
            let v = KEYS.with(|k| {
                let Ok(mut k) = k.try_borrow_mut() else { return Default::default() };
                if RESET.swap(false, Ordering::Relaxed) {
                    k.active = false;
                }
                k.event(e, env)
            });
            if let Some(cmd) = v.cmd {
                if cmd == Cmd::CloseOverview {
                    // Here already, so the keyboard is free even if the UI is stuck.
                    OVERVIEW.store(false, Ordering::Relaxed);
                }
                let h = HWND(super::NOTIFY.load(Ordering::Relaxed) as *mut _);
                unsafe {
                    let _ = PostMessageW(Some(h), WM_APP_SWITCH, WPARAM(encode(cmd)), LPARAM(0));
                }
            }
            if v.mask {
                send_mask();
            }
            if v.swallow {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn hook_thread() {
    unsafe {
        let mut msg = MSG::default();
        // Creates the queue before the id is published.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::Release);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let install = || {
            let module = GetModuleHandleW(PCWSTR::null()).ok().map(Into::into);
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), module, 0).ok()
        };
        let mut hook = install();
        if hook.is_none() {
            log("app switcher: no keyboard hook; Windows' Alt+Tab stays");
        }
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_APP_REHOOK {
                // The new one first: no key is delivered in between, as this
                // thread is not waiting for messages.
                let new = install();
                if new.is_some()
                    && let Some(old) = std::mem::replace(&mut hook, new)
                {
                    let _ = UnhookWindowsHookEx(old);
                }
            }
        }
        if let Some(h) = hook {
            let _ = UnhookWindowsHookEx(h);
        }
    }
}

fn post_hook_thread(msg: u32) {
    let id = HOOK_THREAD.load(Ordering::Acquire);
    if id != 0 {
        unsafe {
            let _ = PostThreadMessageW(id, msg, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
    unsafe { (*(lp.0 as *mut Vec<HWND>)).push(h) };
    TRUE
}

/// All top-level windows, front to back.
pub(super) fn stacking() -> Vec<HWND> {
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut _ as isize));
    }
    all
}

#[derive(Default)]
pub(super) struct State {
    mru: Mru,
    session: Option<Session>,
    /// The panel, once the delay has passed; kept while it fades out.
    view: Option<Switcher>,
    surface: Option<Surface>,
    /// Where the pointer was when the panel appeared: it selects only once moved.
    pointer: Option<(i32, i32)>,
    rehooked: Option<std::time::Instant>,
    /// Apps put away with H in this session: releasing Alt on one must not
    /// bring it straight back.
    put_away: Vec<String>,
}

fn cursor() -> (i32, i32) {
    let mut p = Default::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

impl App {
    /// Takes or gives back Alt+Tab, as the setting says.
    pub(super) fn switcher_enable(&self) {
        ENABLED.store(self.settings.app_switcher, Ordering::Relaxed);
    }

    /// Takes Win+Down while the minimize effect plays.
    pub(super) fn win_down_enable(&self, on: bool) {
        WIN_DOWN.store(on, Ordering::Relaxed);
    }

    pub(super) fn switcher_start(&mut self) {
        self.switcher_enable();
        if let Err(e) = std::thread::Builder::new().name("keys".into()).spawn(hook_thread) {
            log(format!("app switcher: {e}"));
        }
    }

    pub(super) fn switcher_stop(&mut self) {
        ENABLED.store(false, Ordering::Relaxed);
        self.win_down_enable(false);
        post_hook_thread(WM_QUIT);
    }

    pub(super) fn switcher_fullscreen(&mut self, on: bool) {
        FULLSCREEN.store(on, Ordering::Relaxed);
    }

    /// The foreground changed to an app's window.
    pub(super) fn switcher_foreground(&mut self) {
        if let Some(key) = self.fg_app().map(|a| a.key.clone()) {
            self.sw.mru.touch(&key);
        }
        // Windows drops a low-level hook silently (a timeout while the machine
        // was suspended or starved) and there is nothing to query, so it is
        // renewed now and then when the user switches apps anyway.
        if self.sw.session.is_none() && self.sw.rehooked.is_none_or(|t| t.elapsed().as_secs() >= 10) {
            self.sw.rehooked = Some(std::time::Instant::now());
            post_hook_thread(WM_APP_REHOOK);
        }
    }

    /// Messages of the switcher; true if handled.
    pub(super) fn switcher_msg(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        if msg == WM_APP_WIN_DOWN {
            let h = HWND(wp.0 as *mut _);
            match self.dock_key_of(h) {
                Some(key) => self.minimize_windows(&key, &[h], None, "Win+Down"),
                None => winops::minimize(h),
            }
            return true;
        }
        if msg == WM_APP_SWITCH {
            self.switcher_cmd(decode(wp.0));
            return true;
        }
        if msg == WM_TIMER && matches!(wp.0, TIMER_SHOW | TIMER_WATCH) && hwnd == self.bar_s.hwnd {
            if wp.0 == TIMER_SHOW {
                self.switcher_show();
            } else if self.sw.session.is_some() && !held(VK_MENU) {
                trace("switcher: Alt is up without a release event");
                RESET.store(true, Ordering::Relaxed);
                self.switcher_commit();
            }
            return true;
        }
        if self.sw.surface.as_ref().is_none_or(|s| s.hwnd != hwnd) || !matches!(msg, WM_MOUSEMOVE | WM_LBUTTONUP) {
            return false;
        }
        let (x, y) = super::lparam_point(lp);
        let Some(i) = self.sw.view.as_ref().filter(|v| !v.closing()).and_then(|v| v.hit(x, y)) else { return true };
        if msg == WM_MOUSEMOVE {
            if self.sw.pointer == Some(cursor()) {
                return true;
            }
            self.sw.pointer = None;
        }
        if let Some(s) = &mut self.sw.session {
            s.selected = i;
        }
        if self.sw.view.as_mut().is_some_and(|v| v.select(i)) {
            self.switcher_dirty();
        }
        if msg == WM_LBUTTONUP {
            RESET.store(true, Ordering::Relaxed);
            self.switcher_commit();
        }
        true
    }

    fn switcher_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Open { back } => self.switcher_open(back),
            Cmd::Step { back } => {
                let Some(s) = &mut self.sw.session else { return };
                s.step(back);
                let i = s.selected;
                // A second Tab is a choice being made: no reason to wait.
                if self.sw.view.as_ref().is_none_or(|v| v.closing()) {
                    self.switcher_show();
                } else if self.sw.view.as_mut().is_some_and(|v| v.select(i)) {
                    self.switcher_dirty();
                }
            }
            Cmd::Commit => self.switcher_commit(),
            Cmd::Cancel => self.switcher_end(),
            Cmd::Quit | Cmd::Minimize => {
                let Some(key) = self.sw.session.as_ref().and_then(|s| s.current()).map(str::to_string) else { return };
                if cmd == Cmd::Minimize {
                    self.sw.put_away.push(key.clone());
                }
                let windows = self.app_by_key(&key).map(|a| a.windows.clone()).unwrap_or_default();
                for h in windows {
                    if cmd == Cmd::Quit {
                        winops::close(h);
                    } else {
                        self.mini_hide(h);
                    }
                }
            }
            Cmd::CloseOverview => self.mission_escape(),
        }
    }

    fn switcher_open(&mut self, back: bool) {
        self.mission_abort();
        self.close_menu(false);
        if self.spot.is_visible() {
            self.hide_search();
        }
        let front = self.fg_app().map(|a| a.key.clone());
        if let Some(k) = &front {
            self.sw.mru.touch(k);
        }
        let mut stacked = Vec::new();
        for h in stacking() {
            if let Some(a) = self.running.iter().find(|a| a.windows.contains(&h))
                && !stacked.contains(&a.key)
            {
                stacked.push(a.key.clone());
            }
        }
        let apps = self.sw.mru.order(&stacked);
        self.switcher_end();
        // The new session starts from a hidden panel, not over a fading one.
        self.switcher_hide();
        self.sw.put_away.clear();
        self.sw.session = Some(Session::new(apps, front.as_deref(), back));
        unsafe {
            SetTimer(Some(self.bar_s.hwnd), TIMER_SHOW, SHOW_DELAY_MS, None);
            SetTimer(Some(self.bar_s.hwnd), TIMER_WATCH, WATCH_MS, None);
        }
    }

    fn switcher_items(&self) -> Vec<SwitcherItem> {
        let Some(s) = &self.sw.session else { return Vec::new() };
        s.apps
            .iter()
            .map(|key| {
                let name = self.app_by_key(key).map(|a| a.name.clone()).unwrap_or_default();
                // The icon the Dock already shows for this app.
                let icon = self
                    .targets
                    .values()
                    .find(|t| t.app.as_deref() == Some(key.as_str()))
                    .and_then(|t| t.source.as_ref())
                    .and_then(|src| self.dock_icons.get(&src.parse_name().to_lowercase()).cloned());
                SwitcherItem { name, icon }
            })
            .collect()
    }

    fn switcher_show(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.bar_s.hwnd), TIMER_SHOW);
        }
        let Some(selected) = self.sw.session.as_ref().filter(|s| !s.apps.is_empty()).map(|s| s.selected) else { return };
        let view = Switcher::new(self.switcher_items(), selected, self.screen.scale, self.screen.w as f32);
        self.sw.view = Some(view);
        self.sw.pointer = Some(cursor());
        self.switcher_present(true);
    }

    /// Sizes and centres the panel, takes its backdrop and draws it.
    fn switcher_present(&mut self, raise: bool) {
        let Some(view) = &mut self.sw.view else { return };
        let (w, h) = view.window_size();
        let r = WinRect { x: (self.screen.w - w) / 2, y: (self.screen.h - h) / 2, w, h };
        // Layered windows, ours included, are not in the capture.
        if let Some(behind) = system::capture(r) {
            view.set_backdrop(&behind);
        }
        self.sw.surface.get_or_insert_with(|| Surface::new(WS_EX_NOACTIVATE, "macRust switcher")).prepare(r);
        self.switcher_dirty();
        if raise && let Some(s) = &self.sw.surface {
            s.raise();
        }
    }

    fn switcher_dirty(&mut self) {
        if let (Some(view), Some(s)) = (&self.sw.view, &mut self.sw.surface) {
            view.draw(&mut s.pm, &self.ctx);
            s.present();
        }
    }

    /// Apps may have quit while the switcher is open.
    pub(super) fn switcher_windows_changed(&mut self) {
        let Some(s) = &mut self.sw.session else { return };
        let running = &self.running;
        if !s.retain(|k| running.iter().any(|a| a.key == k)) {
            return;
        }
        let selected = s.selected;
        if s.apps.is_empty() {
            self.switcher_hide();
            return;
        }
        if self.sw.view.is_some() {
            let items = self.switcher_items();
            if let Some(v) = &mut self.sw.view {
                v.set_items(items, selected);
            }
            self.switcher_present(false);
        }
    }

    fn switcher_commit(&mut self) {
        let key = self.sw.session.as_ref().and_then(|s| s.current()).map(str::to_string);
        self.switcher_end();
        let Some(key) = key.filter(|k| !self.sw.put_away.contains(k)) else { return };
        let Some(windows) = self.app_by_key(&key).map(|a| a.windows.clone()) else { return };
        let order = stacking();
        let mut windows: Vec<HWND> = order.iter().copied().filter(|h| windows.contains(h)).collect();
        // Front one: the topmost that is not minimized.
        let Some(front) = windows.iter().copied().find(|&h| !winops::is_minimized(h)).or_else(|| windows.first().copied()) else {
            return;
        };
        windows.retain(|&h| h != front && !winops::is_minimized(h));
        // As on a Mac, the whole app comes forward.
        for &h in windows.iter().rev() {
            winops::raise(h);
        }
        // Now, not on the foreground event: a second Alt+Tab may come first.
        self.sw.mru.touch(&key);
        winops::activate(front);
    }

    fn switcher_end(&mut self) {
        self.sw.session = None;
        unsafe {
            let _ = KillTimer(Some(self.bar_s.hwnd), TIMER_SHOW);
            let _ = KillTimer(Some(self.bar_s.hwnd), TIMER_WATCH);
        }
        if let Some(v) = &mut self.sw.view {
            v.close();
            // The main loop draws the fade.
            if let Some(s) = &mut self.sw.surface {
                s.dirty = true;
            }
        }
    }

    fn switcher_hide(&mut self) {
        self.sw.view = None;
        if let Some(s) = &mut self.sw.surface {
            s.hide();
            s.dirty = false;
        }
    }

    pub(super) fn switcher_animating(&self) -> bool {
        self.sw.view.as_ref().is_some_and(|v| v.closing())
    }

    pub(super) fn switcher_frame(&mut self, dt: f32) {
        let Some(v) = self.sw.view.as_mut().filter(|v| v.closing()) else { return };
        v.update(dt);
        if v.finished() {
            self.switcher_hide();
        } else {
            self.switcher_dirty();
        }
    }
}
