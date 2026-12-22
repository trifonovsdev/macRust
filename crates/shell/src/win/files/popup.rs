//! Our own context menu, tracked like `TrackPopupMenuEx`: `track` runs a
//! message loop until a row is picked or the menu is dismissed. The picked
//! command runs at once; the menu fades out on a timer behind it.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::Instant;

use macrust_ui::menu::{MenuEntry, MenuEvent, PopupMenu, SUB_OVERLAP};
use macrust_ui::{Key, WinRect};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_APPS, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DefWindowProcW, DispatchMessageW, GetWindowThreadProcessId, HHOOK, IDC_ARROW, IsWindow, KillTimer, LoadCursorW,
    MA_NOACTIVATE, MSG, MSLLHOOKSTRUCT, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, PostThreadMessageW, QS_ALLINPUT, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_MOUSE_LL, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN, WM_NULL, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW, WS_EX_NOACTIVATE, WindowFromPoint,
};
use windows::core::PCWSTR;

use super::super::surface::{self, Surface};
use super::super::system;
use super::super::util::wide;
use super::{trace, with_shared};

const WM_MOUSELEAVE: u32 = 0x02A3;
const MAX_LEVELS: usize = 6;
/// Frame interval while something in the menu moves.
const FRAME_MS: u32 = 8;

/// Bodies of the open levels on screen, for the mouse hook.
static RECTS: [[AtomicI32; 4]; MAX_LEVELS] = [const { [const { AtomicI32::new(0) }; 4] }; MAX_LEVELS];
static DISMISS: AtomicBool = AtomicBool::new(false);
static TRACKING: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU32 = AtomicU32::new(0);

/// Gives the menu rows that take time to find.
pub trait Supply {
    /// The submenu under `tag` opened and has no rows yet.
    fn want(&mut self, tag: u32);
    /// Rows that arrived since the last call.
    fn arrived(&mut self) -> Vec<(u32, Vec<MenuEntry>)>;
}

/// A menu that is complete from the start.
pub struct Ready;

impl Supply for Ready {
    fn want(&mut self, _: u32) {}
    fn arrived(&mut self) -> Vec<(u32, Vec<MenuEntry>)> {
        Vec::new()
    }
}

struct Level {
    menu: PopupMenu,
    s: Surface,
    /// Opened with the arrow keys: its first row is selected.
    keyboard: bool,
}

struct Popup {
    levels: Vec<Level>,
    /// Work area of the monitor the menu opened on.
    area: RECT,
    scale: f32,
}

thread_local! {
    /// The last menu while it fades out.
    static FADING: RefCell<Option<(Popup, Instant, usize)>> = const { RefCell::new(None) };
}

fn publish(level: usize, r: WinRect) {
    for (a, v) in RECTS[level].iter().zip([r.x, r.y, r.x + r.w, r.y + r.h]) {
        a.store(v, Ordering::Relaxed);
    }
}

fn inside(p: POINT) -> bool {
    RECTS.iter().any(|r| {
        let v = |i: usize| r[i].load(Ordering::Relaxed);
        p.x >= v(0) && p.x < v(2) && p.y >= v(1) && p.y < v(3)
    })
}

/// A press anywhere else ends the menu, also over windows of other programs
/// and over the shell's bar and Dock, which never take the focus from us.
unsafe extern "system" fn ll_mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN) {
        let info = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        if !inside(info.pt) && !DISMISS.swap(true, Ordering::Relaxed) {
            let thread = THREAD.load(Ordering::Relaxed);
            unsafe {
                let _ = PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0));
                // As on a Mac, the click that closes the menu does nothing
                // else in the same program. A right click opens the next menu.
                if wp.0 as u32 == WM_LBUTTONDOWN && GetWindowThreadProcessId(WindowFromPoint(info.pt), None) == thread {
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// The owner lost the activation (Alt+Tab, a click into another window).
pub fn dismiss() {
    DISMISS.store(true, Ordering::Relaxed);
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub fn register_class() {
    let class = wide(surface::CLASS);
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(menu_proc),
            hInstance: GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

fn low(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xffff) as u16 as i16 as i32, y: ((lp.0 >> 16) & 0xffff) as u16 as i16 as i32 }
}

impl Popup {
    fn new(at: POINT, scale: f32) -> Self {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut mi);
        }
        Self { levels: Vec::new(), area: mi.rcWork, scale }
    }

    /// Opens a level whose body has its top left corner near `x, y`; when it
    /// does not fit on the right, its right edge goes to `flip`.
    fn push(&mut self, entries: Vec<MenuEntry>, x: i32, y: i32, flip: i32, keyboard: bool) -> bool {
        if self.levels.len() >= MAX_LEVELS {
            return false;
        }
        let (s, a) = (self.scale, self.area);
        let Some(mut m) = with_shared(|sh| PopupMenu::new(entries, 0, s, &sh.ctx)) else { return false };
        let gap = (4.0 * s) as i32;
        m.limit_height((a.bottom - a.top - 2 * gap) as f32);
        let (bw, bh) = (m.body_size().0.ceil() as i32, m.body_size().1.ceil() as i32);
        let bx = if x + bw > a.right - gap { (flip - bw).max(a.left + gap) } else { x };
        let by = y.min(a.bottom - gap - bh).max(a.top + gap);
        let ((ox, oy), (w, h)) = (m.body_offset(), m.window_size());
        let r = WinRect { x: bx - ox, y: by - oy, w, h };
        if let Some(behind) = system::capture(r) {
            m.set_backdrop(&behind);
        }
        if keyboard {
            m.select_first();
        }
        publish(self.levels.len(), WinRect { x: bx, y: by, w: bw, h: bh });
        let mut surface = Surface::new(WS_EX_NOACTIVATE, "macRust menu");
        surface.prepare(r);
        surface.dirty = true;
        self.levels.push(Level { menu: m, s: surface, keyboard });
        self.render();
        if let Some(l) = self.levels.last() {
            l.s.raise();
        }
        true
    }

    fn truncate(&mut self, n: usize) {
        while self.levels.len() > n {
            self.levels.pop();
            publish(self.levels.len(), WinRect::default());
        }
    }

    fn open_sub(&mut self, parent: usize, row: usize, y: f32, keyboard: bool, supply: &mut dyn Supply) {
        self.truncate(parent + 1);
        let Some(l) = self.levels.get(parent) else { return };
        let Some(e) = l.menu.entry(row) else { return };
        let mut children = e.children.clone();
        if children.is_empty() {
            // Finder shows the same word while it looks for programs.
            let Some(s) = with_shared(|s| s.strings) else { return };
            children.push(MenuEntry::item(s.loading, 0).enabled(false));
            supply.want(e.tag);
        }
        let lap = (SUB_OVERLAP * self.scale).round() as i32;
        let left = l.s.rect.x + l.menu.body_offset().0;
        let right = left + l.menu.body_size().0 as i32;
        let top = l.s.rect.y + y.round() as i32 - lap;
        self.push(children, right - lap, top, left + lap, keyboard);
    }

    fn render(&mut self) {
        for l in self.levels.iter_mut().filter(|l| l.s.dirty) {
            let r = l.s.rect;
            l.s.prepare(r);
            if with_shared(|sh| l.menu.draw(&mut l.s.pm, &sh.ctx)).is_some() {
                l.s.present();
            }
        }
    }

    fn animating(&self) -> bool {
        self.levels.iter().any(|l| l.menu.animating())
    }

    fn update(&mut self, dt: f32) {
        for l in self.levels.iter_mut().filter(|l| l.menu.animating()) {
            l.menu.update(dt);
            l.s.dirty = true;
        }
    }

    /// Carries out what the levels asked for; the tag of a picked row.
    fn events(&mut self, supply: &mut dyn Supply) -> Option<u32> {
        let mut n = 0;
        while let Some(l) = self.levels.get_mut(n) {
            for e in std::mem::take(&mut l.menu.events) {
                match e {
                    MenuEvent::Pick(tag) => return Some(tag),
                    MenuEvent::Submenu { row, y, keyboard } => self.open_sub(n, row, y, keyboard, supply),
                    MenuEvent::CloseSubmenu => self.truncate(n + 1),
                }
            }
            n += 1;
        }
        None
    }

    /// Fills in rows that arrived, also when their submenu is already open.
    fn fill(&mut self, supply: &mut dyn Supply) {
        for (tag, rows) in supply.arrived() {
            for n in 0..self.levels.len() {
                let Some(row) = self.levels[n].menu.row_of(tag) else { continue };
                self.levels[n].menu.set_children(row, rows.clone());
                if self.levels[n].menu.submenu_row() == Some(row) {
                    let keyboard = self.levels.get(n + 1).is_some_and(|l| l.keyboard);
                    self.levels[n].menu.reopen_submenu(keyboard);
                }
                break;
            }
        }
    }

    fn key(&mut self, vk: VIRTUAL_KEY) {
        let at = self.levels.iter().rposition(|l| l.menu.selected()).unwrap_or(0);
        let key = match vk {
            VK_UP => Key::Up,
            VK_DOWN => Key::Down,
            VK_RIGHT => Key::Right,
            VK_RETURN => Key::Enter,
            VK_HOME => Key::Home,
            VK_END => Key::End,
            VK_LEFT if at > 0 => {
                self.truncate(at);
                self.levels[at - 1].menu.submenu_closed();
                self.levels[at - 1].s.dirty = true;
                return;
            }
            _ => return,
        };
        if let Some(l) = self.levels.get_mut(at) {
            l.menu.key(key);
            l.s.dirty = true;
        }
    }

    fn typed(&mut self, c: char) {
        let at = self.levels.iter().rposition(|l| l.menu.selected()).unwrap_or(0);
        if let Some(l) = self.levels.get_mut(at) {
            l.menu.type_select(c);
            l.s.dirty = true;
        }
    }

    /// Mouse messages for one of the menu's windows; false for other windows.
    fn mouse(&mut self, m: &MSG) -> bool {
        if m.message == WM_MOUSEWHEEL {
            // Goes to the window with the focus, whatever is under the pointer.
            let mut p = low(m.lParam);
            let under = unsafe { WindowFromPoint(p) };
            if let Some(l) = self.levels.iter_mut().find(|l| l.s.hwnd == under) {
                unsafe {
                    let _ = ScreenToClient(l.s.hwnd, &mut p);
                }
                l.menu.wheel(((m.wParam.0 >> 16) & 0xffff) as u16 as i16 as f32);
                l.s.dirty = true;
            }
            return true;
        }
        let Some(l) = self.levels.iter_mut().find(|l| l.s.hwnd == m.hwnd) else { return false };
        let p = low(m.lParam);
        match m.message {
            WM_MOUSEMOVE => {
                l.s.track_leave();
                l.menu.mouse_move(p.x as f32, p.y as f32);
            }
            WM_MOUSELEAVE => {
                l.s.left();
                l.menu.mouse_leave();
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                l.menu.mouse_up(p.x as f32, p.y as f32);
            }
            _ => return false,
        }
        l.s.dirty = true;
        true
    }

    /// Lets the menu fade out while the caller goes on.
    fn fade(mut self) {
        for (n, l) in self.levels.iter_mut().enumerate() {
            l.menu.close();
            publish(n, WinRect::default());
        }
        drop_fading();
        let timer = unsafe { SetTimer(None, 0, FRAME_MS, Some(fade_tick)) };
        if timer != 0 {
            FADING.with(|f| *f.borrow_mut() = Some((self, Instant::now(), timer)));
        }
    }
}

fn drop_fading() {
    if let Some((popup, _, timer)) = FADING.with(|f| f.borrow_mut().take()) {
        unsafe {
            let _ = KillTimer(None, timer);
        }
        drop(popup);
    }
}

unsafe extern "system" fn fade_tick(_: HWND, _: u32, _: usize, _: u32) {
    let done = FADING.with(|f| {
        let mut f = f.borrow_mut();
        let Some((p, last, _)) = f.as_mut() else { return true };
        let dt = last.elapsed().as_secs_f32();
        *last = Instant::now();
        p.update(dt);
        p.render();
        p.levels.iter().all(|l| l.menu.finished())
    });
    if done {
        drop_fading();
    }
}

/// One menu at a time: messages pumped by the loop must not open a second.
struct Tracking;

impl Tracking {
    fn begin() -> Option<Self> {
        (!TRACKING.swap(true, Ordering::Relaxed)).then_some(Self)
    }
}

impl Drop for Tracking {
    fn drop(&mut self) {
        TRACKING.store(false, Ordering::Relaxed);
    }
}

struct Hook(Option<HHOOK>);

impl Drop for Hook {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }
}

/// Shows `entries` at screen point `at` and returns the tag of the picked
/// row. Pumps messages, so call with nothing borrowed.
pub fn track(owner: HWND, entries: Vec<MenuEntry>, at: POINT, scale: f32, supply: &mut dyn Supply) -> Option<u32> {
    let t = Instant::now();
    let _tracking = Tracking::begin()?;
    drop_fading();
    DISMISS.store(false, Ordering::Relaxed);
    THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    unsafe {
        // Keys come to the owner; after a drag from another program it may
        // not be in front yet.
        let _ = SetForegroundWindow(owner);
    }
    let mut p = Popup::new(at, scale);
    // The pointer rests just outside the first row's left edge, as on a Mac.
    if !p.push(entries, at.x + 1, at.y - (5.0 * scale) as i32, at.x - 1, false) {
        return None;
    }
    trace(format!("menu: shown in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0));
    let hook = Hook(unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse), None, 0) }.ok());
    let mut last = Instant::now();
    let mut picked = None;
    'menu: loop {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            match msg.message {
                WM_QUIT => {
                    unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                    break 'menu;
                }
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
                    match vk {
                        VK_ESCAPE | VK_APPS | VK_F10 | VK_MENU => break 'menu,
                        VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_RETURN | VK_HOME | VK_END => p.key(vk),
                        _ => unsafe {
                            let _ = TranslateMessage(&msg);
                        },
                    }
                }
                WM_CHAR => {
                    if let Some(c) = char::from_u32(msg.wParam.0 as u32) {
                        p.typed(c);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {}
                _ if p.mouse(&msg) => {}
                // The window under the menu must not light up under it.
                WM_MOUSEMOVE | WM_NCMOUSEMOVE => {}
                // A press on our own windows when the hook is missing.
                WM_LBUTTONDOWN | WM_NCLBUTTONDOWN | WM_MBUTTONDOWN if msg.hwnd != HWND::default() && !p.levels.iter().any(|l| l.s.hwnd == msg.hwnd) => {
                    break 'menu;
                }
                WM_RBUTTONDOWN if !p.levels.iter().any(|l| l.s.hwnd == msg.hwnd) => {
                    unsafe {
                        let _ = PostMessageW(Some(msg.hwnd), msg.message, msg.wParam, msg.lParam);
                    }
                    break 'menu;
                }
                _ => unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
        if DISMISS.load(Ordering::Relaxed) || !unsafe { IsWindow(Some(owner)) }.as_bool() {
            break;
        }
        p.fill(supply);
        let dt = last.elapsed().as_secs_f32();
        last = Instant::now();
        p.update(dt.min(0.05));
        if let Some(tag) = p.events(supply) {
            picked = Some(tag);
            break;
        }
        p.render();
        let wait = if p.animating() { FRAME_MS } else { u32::MAX };
        unsafe { MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }
    drop(hook);
    p.fade();
    trace(format!("menu: {} after {} ms", if picked.is_some() { "picked" } else { "dismissed" }, t.elapsed().as_millis()));
    picked
}
