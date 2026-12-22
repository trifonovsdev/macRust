//! The Dock's Win32 side of dragging icons, auto-hiding, the Downloads stack
//! and dropped files.

use std::os::windows::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::UNIX_EPOCH;

use macrust_ui::stack::{Listed, Stack, StackEvent, StackItem, recent};

use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, PostMessageW, WH_MOUSE_LL, WM_MBUTTONDOWN,
    WM_NCLBUTTONDOWN, WM_NCRBUTTONDOWN, WM_RBUTTONDOWN, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SYSKEYDOWN, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
    GetCursorPos, KillTimer, SetTimer, WM_MOUSEMOVE, WM_TIMER,
};

use dock_drop::{DropTarget, Job};
use windows::Win32::System::Ole::{OleInitialize, RegisterDragDrop};

use super::*;
use crate::drop_logic::{self, Target};

#[path = "dock_drop.rs"]
mod dock_drop;

const WM_MOUSELEAVE: u32 = 0x02A3;
const KEY_SEPARATOR: &str = "special:separator";
/// A key taken from the focused app while the Dock needs it (wParam = vk).
const WM_APP_DOCK_KEY: u32 = WM_APP + 20;

// One-shot timers on the menu bar window: none runs while the pointer is away
// from the Dock and the screen edge.
const TIMER_DOCK_SHOW: usize = 30;
const TIMER_DOCK_HIDE: usize = 31;
/// Neither delay is measured (TAHOE-DOCK-2.md has none).
const SHOW_DWELL_MS: u32 = 200;
const HIDE_GRACE_MS: u32 = 300;

/// Downloads was read (the listing waits in the channel).
const WM_APP_STACK_LISTED: u32 = WM_APP + 21;
const WM_APP_STACK_ICON: u32 = WM_APP + 22;
const WM_APP_STACK_DISMISS: u32 = WM_APP + 23;

/// The keyboard hook takes only Esc unless a stack is open.
static DOCK_ARROWS: AtomicBool = AtomicBool::new(false);
/// Screen rects (left, top, right, bottom) where a click keeps the stack: the
/// popover and the Downloads icon, whose own click toggles it.
static STACK_KEEP: [[AtomicI32; 4]; 2] = [const { [const { AtomicI32::new(0) }; 4] }; 2];

pub(super) struct DockExt {
    /// Carries a dragged icon anywhere on screen; the Dock window stays put.
    ghost_s: Surface,
    key_hook: Option<HHOOK>,
    /// Summons a hidden Dock: a strip on the bottom edge, so nothing polls.
    strip_s: Surface,
    stack: Option<Stack>,
    stack_s: Surface,
    mouse_hook: Option<HHOOK>,
    /// Outlives the stack: its answers carry the request id.
    icons: IconWorker,
    /// Request id to the file's path and whether a thumbnail was asked.
    icon_reqs: HashMap<u64, (String, bool)>,
    next_icon: u64,
    /// Which listing is wanted; an older answer is dropped.
    listing: u64,
    listed_tx: Sender<(u64, Vec<Listed>)>,
    listed_rx: Receiver<(u64, Vec<Listed>)>,
    /// Files are being dragged over the Dock or its edge strip.
    files_over: bool,
}

impl DockExt {
    pub(super) fn new(notify: HWND) -> Self {
        let (listed_tx, listed_rx) = channel();
        Self {
            ghost_s: Surface::new(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, "macRust dock drag"),
            key_hook: None,
            strip_s: Surface::new(WS_EX_NOACTIVATE, "macRust dock edge"),
            stack: None,
            stack_s: Surface::new(WS_EX_NOACTIVATE, "macRust stack"),
            mouse_hook: None,
            icons: IconWorker::spawn(notify, WM_APP_STACK_ICON),
            icon_reqs: HashMap::new(),
            next_icon: 1,
            listing: 0,
            listed_tx,
            listed_rx,
            files_over: false,
        }
    }
}

/// A click outside the stack closes it, as with menus.
unsafe extern "system" fn dock_mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let down = matches!(wp.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN);
    if code >= 0 && down {
        let p = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) }.pt;
        let inside = STACK_KEEP.iter().any(|r| {
            let [l, t, rt, b] = [0, 1, 2, 3].map(|i| r[i].load(Ordering::Relaxed));
            p.x >= l && p.x < rt && p.y >= t && p.y < b
        });
        if !inside {
            notify(WM_APP_STACK_DISMISS, 0);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Reads a folder's newest entries. Runs off the UI thread: the folder may be
/// large or on a slow disk.
fn list_folder(path: &str) -> Vec<Listed> {
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    let age = |t: std::io::Result<std::time::SystemTime>| t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let Ok(dir) = std::fs::read_dir(path) else { return Vec::new() };
    recent(
        dir.filter_map(|e| {
            let e = e.ok()?;
            let m = e.metadata().ok()?;
            Some(Listed {
                name: e.file_name().to_string_lossy().into_owned(),
                path: e.path().to_string_lossy().into_owned(),
                dir: m.is_dir(),
                hidden: m.file_attributes() & HIDDEN_OR_SYSTEM != 0,
                // A download keeps its server's modification time; a moved
                // file keeps its old creation time. The later one is arrival.
                date: age(m.created()).max(age(m.modified())),
            })
        })
        .collect(),
    )
}

impl DockExt {
    pub(super) fn animating(&self) -> bool {
        self.stack.as_ref().is_some_and(|s| s.animating())
    }

    pub(super) fn dirty(&self) -> bool {
        self.stack.is_some() && self.stack_s.dirty
    }

    pub(super) fn redraw(&mut self) {
        self.stack_s.dirty = true;
    }

    fn request_icon(&mut self, path: String, thumbnail: bool) {
        let id = self.next_icon;
        self.next_icon += 1;
        self.icon_reqs.insert(id, (path.clone(), thumbnail));
        self.icons.request(Request { id, parse_name: path, size: 128, thumbnail });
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
        match msg {
            WM_APP_STACK_LISTED => self.stack_listed(),
            WM_APP_STACK_ICON => self.stack_icons(),
            WM_APP_STACK_DISMISS => self.close_menu(true),
            _ => {}
        }
        if matches!(msg, WM_APP_STACK_LISTED | WM_APP_STACK_ICON | WM_APP_STACK_DISMISS) {
            return Some(LRESULT(0));
        }
        if hwnd == self.ext.stack_s.hwnd {
            let stack = self.ext.stack.as_mut()?;
            let (x, y) = lparam_point(lp);
            match msg {
                WM_MOUSEMOVE => {
                    self.ext.stack_s.track_leave();
                    stack.mouse_move(x, y);
                }
                WM_MOUSELEAVE => {
                    self.ext.stack_s.left();
                    stack.mouse_leave();
                }
                WM_LBUTTONUP => stack.mouse_up(x, y),
                WM_LBUTTONDOWN => {}
                _ => return None,
            }
            self.ext.stack_s.dirty = true;
            self.stack_events();
            return Some(LRESULT(0));
        }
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
        if let Some(stack) = &mut self.ext.stack
            && !stack.closing()
        {
            let key = match vk.0 {
                0x25 => Key::Left,
                0x26 => Key::Up,
                0x27 => Key::Right,
                0x28 => Key::Down,
                0x0D => Key::Enter,
                _ => Key::Escape,
            };
            if key == Key::Escape {
                self.close_menu(true);
            } else {
                stack.key(key);
                self.ext.stack_s.dirty = true;
                self.stack_events();
            }
            return;
        }
        if vk == VK_ESCAPE && self.dock.captures() {
            self.dock.cancel_drag();
            let _ = unsafe { ReleaseCapture() };
            self.dock_s.dirty = true;
            self.dock_hide_soon();
        }
    }

    // -------------------------------------------------------------------
    // The Downloads stack

    pub(super) fn stack_open(&self) -> bool {
        self.ext.stack.as_ref().is_some_and(|s| !s.closing())
    }

    /// Reads `folder` off this thread; the stack opens when it answers.
    pub(super) fn open_stack(&mut self, folder: String) {
        if self.fullscreen {
            return;
        }
        self.ext.listing += 1;
        let (id, tx, target) = (self.ext.listing, self.ext.listed_tx.clone(), NOTIFY.load(Ordering::Relaxed));
        std::thread::spawn(move || {
            if tx.send((id, list_folder(&folder))).is_ok() {
                let _ = unsafe { PostMessageW(Some(HWND(target as *mut _)), WM_APP_STACK_LISTED, WPARAM(0), LPARAM(0)) };
            }
        });
    }

    fn stack_listed(&mut self) {
        let mut list = None;
        while let Ok((id, l)) = self.ext.listed_rx.try_recv() {
            if id == self.ext.listing {
                list = Some(l);
            }
        }
        let Some(list) = list else { return };
        let Some((x, y, w, h)) = self.dock.icon_rect(KEY_DOWNLOADS) else { return };
        if self.fullscreen {
            return;
        }
        self.close_menu(false);
        self.ext.icon_reqs.clear();
        for e in &list {
            self.ext.request_icon(e.path.clone(), true);
        }
        let items = list.into_iter().map(|e| StackItem { name: e.name, path: e.path, dir: e.dir, icon: None }).collect();
        let on = self.dock_screen();
        let mut stack = Stack::new(items, on.scale);
        let r = on.place(stack.place(x + w / 2.0 - on.x as f32, y - on.y as f32 - 8.0 * on.scale, on.w as f32));
        if let Some(behind) = system::capture(r) {
            stack.set_backdrop(&behind);
        }
        let body = stack.body_rect();
        let keep = [
            [r.x + body.x, r.y + body.y, r.x + body.x + body.w, r.y + body.y + body.h],
            [x as i32, y as i32, (x + w) as i32, (y + h) as i32],
        ];
        for (a, v) in STACK_KEEP.iter().zip(keep) {
            a.iter().zip(v).for_each(|(a, v)| a.store(v, Ordering::Relaxed));
        }
        self.ext.stack_s.prepare(r);
        self.ext.stack_s.dirty = true;
        self.ext.stack = Some(stack);
        // The Dock stays as it is under its popover, as under a menu.
        self.dock.set_menu_open(true);
        self.dock_s.dirty = true;
        self.render();
        self.ext.stack_s.raise();
        if self.ext.mouse_hook.is_none() {
            self.ext.mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(dock_mouse), None, 0) }.ok();
        }
    }

    fn stack_icons(&mut self) {
        while let Ok((id, rgba)) = self.ext.icons.rx.try_recv() {
            let Some((path, thumbnail)) = self.ext.icon_reqs.remove(&id) else { continue };
            match rgba.and_then(|r| image_from(r, false)) {
                Some(img) => {
                    if let Some(s) = &mut self.ext.stack {
                        s.set_icon(&path, img);
                        self.ext.stack_s.dirty = true;
                    }
                }
                // No preview for this kind of file: its type's icon.
                None if thumbnail => self.ext.request_icon(path, false),
                None => {}
            }
        }
    }

    fn stack_events(&mut self) {
        let events = self.ext.stack.as_mut().map(|s| std::mem::take(&mut s.events)).unwrap_or_default();
        for e in events {
            self.close_menu(true);
            match e {
                StackEvent::Open(path) => system::open(&path),
                StackEvent::OpenFolder => {
                    if let Some(Special::Downloads(p)) = self.targets.get(KEY_DOWNLOADS).map(|t| t.special.clone()) {
                        self.launch_target(KEY_DOWNLOADS, &p);
                    }
                }
            }
        }
        // Escape and a picked cell close the stack on their own.
        if self.ext.stack.as_ref().is_some_and(|s| s.closing()) {
            self.close_menu(true);
        }
    }

    /// Part of `close_menu`: a listing still on its way is dropped too.
    pub(super) fn close_stack(&mut self, animated: bool) {
        self.ext.listing += 1;
        if let Some(h) = self.ext.mouse_hook.take() {
            let _ = unsafe { UnhookWindowsHookEx(h) };
        }
        if let Some(s) = &mut self.ext.stack {
            if animated {
                s.close();
                self.ext.stack_s.dirty = true;
            } else {
                self.ext.stack = None;
                self.ext.stack_s.hide();
            }
        }
    }

    pub(super) fn dock_ext_update(&mut self, dt: f32) {
        if let Some(s) = &mut self.ext.stack
            && s.animating()
        {
            s.update(dt);
            self.ext.stack_s.dirty = true;
        }
    }

    fn stack_render(&mut self) {
        let Some(stack) = &self.ext.stack else { return };
        if stack.finished() {
            self.ext.stack = None;
            self.ext.stack_s.hide();
            return;
        }
        let bar = self.bar_bottom(self.mon.dock);
        let s = &mut self.ext.stack_s;
        if s.dirty {
            let r = s.rect;
            s.prepare(r);
            stack.draw(&mut s.pm, &self.ctx);
            panels::clear_rows(&mut s.pm, bar - r.y);
            s.present();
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
        self.register_drops();
    }

    fn register_drops(&mut self) {
        // S_FALSE after the CoInitializeEx in main: both are apartment threaded.
        if let Err(e) = unsafe { OleInitialize(None) } {
            log(format!("dock: OleInitialize failed 0x{:08x}", e.code().0));
            return;
        }
        for h in [self.dock_s.hwnd, self.ext.strip_s.hwnd] {
            if let Err(e) = unsafe { RegisterDragDrop(h, &DropTarget::create(h, self.bar_s.hwnd)) } {
                log(format!("dock: RegisterDragDrop failed 0x{:08x}", e.code().0));
            }
        }
    }

    // -------------------------------------------------------------------
    // Dropped files

    /// The Dock item at screen point `pt` and what it would do with files.
    fn drop_item(&self, pt: (i32, i32)) -> Option<(String, Target)> {
        let r = self.dock.window_rect();
        let r = self.media_dock_rect.filter(|_| self.fullscreen).unwrap_or(r);
        let key = self.dock.item_at((pt.0 - r.x) as f32, (pt.1 - r.y) as f32)?;
        let t = self.targets.get(&key)?;
        let kind = match t.special {
            Special::Trash => Target::Trash,
            Special::Downloads(_) => Target::Downloads,
            Special::None if t.source.is_some() => Target::App,
            Special::None | Special::Window(_) | Special::Apps => return None,
        };
        Some((key, kind))
    }

    fn downloads_path(&self) -> String {
        match self.targets.get(KEY_DOWNLOADS).map(|t| &t.special) {
            Some(Special::Downloads(p)) => p.clone(),
            _ => String::new(),
        }
    }

    /// Returns the DROPEFFECT to offer and darkens the item that would take it.
    fn files_over(&mut self, hwnd: HWND, pt: (i32, i32), sources: &[String], allowed: u32) -> u32 {
        let entered = !std::mem::replace(&mut self.ext.files_over, true);
        if hwnd == self.ext.strip_s.hwnd {
            // Resting on the edge summons the Dock, as the pointer does.
            if entered {
                unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_DOCK_SHOW, SHOW_DWELL_MS, None) };
            }
            return drop_logic::NONE;
        }
        let downloads = self.downloads_path();
        let (key, effect) = match self.drop_item(pt) {
            Some((key, kind)) => {
                let e = drop_logic::effect(kind, sources, &downloads, allowed);
                ((e != drop_logic::NONE).then_some(key), e)
            }
            None => (None, drop_logic::NONE),
        };
        self.dock.set_drop_target(key.as_deref());
        self.dock_s.dirty = true;
        effect
    }

    fn files_left(&mut self) {
        self.ext.files_over = false;
        let _ = unsafe { KillTimer(Some(self.bar_s.hwnd), TIMER_DOCK_SHOW) };
        self.dock.set_drop_target(None);
        self.dock_s.dirty = true;
        self.dock_hide_soon();
    }

    fn files_job(&mut self, hwnd: HWND, pt: (i32, i32)) -> Option<Job> {
        if hwnd != self.dock_s.hwnd {
            return None;
        }
        let (key, kind) = self.drop_item(pt)?;
        Some(match kind {
            Target::Trash => Job::Recycle,
            Target::Downloads => Job::Move(self.downloads_path()),
            Target::App => {
                let t = self.targets.get(&key)?;
                match t.source.clone()? {
                    Source::Exe(p) => Job::Open { exe: Some(p), aumid: None },
                    Source::Aumid(id) => {
                        let exe = t.app.as_deref().and_then(|k| self.app_by_key(k)).map(|a| a.exe.clone());
                        Job::Open { exe, aumid: Some(id) }
                    }
                }
            }
        })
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
        if self.dock.captures() || self.ext.files_over || self.stack_open() || matches!(self.menu_owner, Some(MenuOwner::Dock(_))) {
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
        let gap = 10.0 * self.dock_screen().scale;
        let owner = MenuOwner::Dock(KEY_SEPARATOR.into());
        self.open_menu(entries, owner, Anchor::Above(r.x as f32 + x, r.y as f32 + y - gap));
    }

    pub(super) fn toggle_magnification(&mut self) {
        self.settings.magnify = !self.settings.magnify;
        self.dock.cfg.magnify = self.settings.magnify;
        config::set_setting("magnification", self.settings.magnify);
        super::super::settings_win::notify();
        self.dock_s.dirty = true;
    }

    pub(super) fn toggle_dock_autohide(&mut self) {
        let on = !self.settings.dock_autohide;
        self.settings.dock_autohide = on;
        config::set_setting("dock_autohide", on);
        super::super::settings_win::notify();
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
        self.stack_render();
        self.dock_key_hook(self.dock.dragging() || self.stack_open());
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
        self.dock_strip_sync();
    }

    fn dock_key_hook(&mut self, on: bool) {
        DOCK_ARROWS.store(self.stack_open(), Ordering::Relaxed);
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
        self.apps_dragged_out(keys);
        self.pins = pins;
        config::save_pins(&self.pins);
        self.rebuild_dock();
    }
}
