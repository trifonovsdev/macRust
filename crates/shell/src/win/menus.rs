//! Menus of the active app in the menu bar, and submenus.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};

use macrust_ui::appmenu::{self, Command, Item, Kind, Place, Title};
use macrust_ui::menu::{MenuEntry, MenuEvent, PopupMenu, SUB_OVERLAP};
use macrust_ui::menubar::BarItem;
use macrust_ui::symbols::Symbol;
use macrust_ui::{Key, WinRect};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Profile};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, PostMessageW, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WS_EX_NOACTIVATE,
};

use super::super::appmenu::{AppMenus, Reply, Request};
use super::super::surface::Surface;
use super::super::util::{hwnd_to_isize, known_folder, log, trace};
use super::super::{system, tracker, winops};
use super::{Anchor, App, MenuOwner, T_TILE_BASE, WM_APP_APPMENU, WM_MOUSELEAVE};

/// Tags from here on index `Menus::commands`.
pub(super) const T_COMMAND_BASE: u32 = 100_000;
const MAX_LEVELS: usize = 5;
/// Windows whose menu titles are remembered, so switching back shows them at once.
const REMEMBER: usize = 64;

/// Bodies of the open submenus on screen: clicks there are not "outside".
static SUB_RECTS: [[AtomicI32; 4]; MAX_LEVELS] = [const { [const { AtomicI32::new(0) }; 4] }; MAX_LEVELS];

pub(super) fn in_submenu(p: POINT) -> bool {
    SUB_RECTS.iter().any(|r| {
        let v = |i: usize| r[i].load(Ordering::Relaxed);
        p.x >= v(0) && p.x < v(2) && p.y >= v(1) && p.y < v(3)
    })
}

fn publish(level: usize, body: WinRect) {
    for (a, v) in SUB_RECTS[level].iter().zip([body.x, body.y, body.x + body.w, body.y + body.h]) {
        a.store(v, Ordering::Relaxed);
    }
}

struct Level {
    menu: PopupMenu,
    s: Surface,
}

pub(super) struct Menus {
    worker: AppMenus,
    /// Win32 menu titles by window; an empty list means it has no menu.
    known: HashMap<isize, Vec<(u32, String)>>,
    builtin: Vec<Title>,
    commands: Vec<Command>,
    subs: Vec<Level>,
    spare: Vec<Surface>,
    /// The title that opens once its rows arrive: request number, item, left edge, bar bottom.
    waiting: Option<(u32, BarItem, f32, f32)>,
    seq: u32,
}

impl Menus {
    pub(super) fn new(notify: HWND) -> Self {
        Self {
            worker: AppMenus::start(notify, WM_APP_APPMENU),
            known: HashMap::new(),
            builtin: Vec::new(),
            commands: Vec::new(),
            subs: Vec::new(),
            spare: Vec::new(),
            waiting: None,
            seq: 0,
        }
    }

    /// A title is lit while the app prepares its menu.
    pub(super) fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub(super) fn animating(&self) -> bool {
        self.subs.iter().any(|l| l.menu.animating())
    }

    pub(super) fn dirty(&self) -> bool {
        self.subs.iter().any(|l| l.s.dirty)
    }

    pub(super) fn redraw(&mut self) {
        self.subs.iter_mut().for_each(|l| l.s.dirty = true);
    }

    pub(super) fn owns(&self, h: HWND) -> bool {
        self.subs.iter().any(|l| l.s.hwnd == h)
    }
}

impl App {
    // -------------------------------------------------------------------
    // Titles

    /// The active window changed: find out which menus it has.
    pub(super) fn foreground_menus(&mut self) {
        let ru = self.ctx.strings.is_ru();
        let kind = match self.fg {
            None => Kind::Desktop,
            Some(h) if super::super::files::owns_window(h) => Kind::Finder,
            Some(h) => appmenu::kind_of(&super::report::file_name(&tracker::identify(h).0.unwrap_or_default())),
        };
        self.m.builtin = appmenu::builtin(kind, ru);
        if let Some(h) = self.fg
            && kind == Kind::Other
        {
            self.m.worker.ask(Request::Titles(h));
        }
    }

    fn native_titles(&self) -> Option<&Vec<(u32, String)>> {
        self.m.known.get(&hwnd_to_isize(self.fg?)).filter(|t| !t.is_empty())
    }

    pub(super) fn menu_titles(&self) -> Vec<String> {
        match self.native_titles() {
            Some(t) => t.iter().map(|t| t.1.clone()).collect(),
            None => self.m.builtin.iter().map(|t| t.label.clone()).collect(),
        }
    }

    pub(super) fn on_app_menus(&mut self) {
        while let Ok(r) = self.m.worker.rx.try_recv() {
            match r {
                Reply::Titles { window, titles } => {
                    if self.m.known.len() >= REMEMBER {
                        self.m.known.retain(|&h, _| tracker::window_pid(super::super::util::hwnd_from_isize(h)) != 0);
                    }
                    if self.m.known.len() >= REMEMBER {
                        self.m.known.clear();
                    }
                    let changed = self.m.known.insert(window, titles.clone()) != Some(titles);
                    if changed && self.fg.is_some_and(|h| hwnd_to_isize(h) == window) {
                        self.refresh_status();
                    }
                }
                Reply::Items { seq, items } => {
                    let Some((_, item, x, bottom)) = self.m.waiting.take_if(|w| w.0 == seq) else { continue };
                    if self.ui_bar().open_item() == Some(item) {
                        if items.is_empty() {
                            self.close_menu(false);
                        } else {
                            let rows = self.rows(&items);
                            self.open_menu(rows, MenuOwner::Bar(item), Anchor::Below(x, bottom));
                        }
                    }
                }
            }
        }
    }

    /// Opens menu number `i` of the active app under its title.
    pub(super) fn open_title(&mut self, i: usize, item: BarItem, x: f32, bottom: f32) {
        self.m.commands.clear();
        self.m.waiting = None;
        if let (Some(at), Some(window)) = (self.native_titles().and_then(|t| t.get(i)).map(|t| t.0), self.fg) {
            self.m.seq += 1;
            let seq = self.m.seq;
            self.m.waiting = Some((seq, item, x, bottom));
            if !self.m.worker.ask(Request::Items { window, at, seq }) {
                self.close_menu(false);
                return;
            }
            // Keys typed before the answer belong to the menu, not to the app.
            super::ESC_ONLY.store(false, std::sync::atomic::Ordering::Relaxed);
            self.hook_menu();
            return;
        }
        let Some(items) = self.m.builtin.get(i).map(|t| t.items.clone()) else {
            self.close_menu(false);
            return;
        };
        let rows = self.rows(&items);
        self.open_menu(rows, MenuOwner::Bar(item), Anchor::Below(x, bottom));
    }

    fn rows(&mut self, items: &[Item]) -> Vec<MenuEntry> {
        items
            .iter()
            .map(|i| {
                if i.separator {
                    return MenuEntry::sep();
                }
                let mut tag = 0;
                if let Some(c) = &i.command {
                    tag = T_COMMAND_BASE + self.m.commands.len() as u32;
                    self.m.commands.push(c.clone());
                }
                let e = MenuEntry::item(i.label.clone(), tag).enabled(i.enabled).checked(i.checked).shortcut(i.shortcut.clone());
                if i.command.is_none() { e.submenu(self.rows(&i.children)) } else { e }
            })
            .collect()
    }

    pub(super) fn run_command(&mut self, tag: u32) {
        let Some(c) = self.m.commands.get((tag - T_COMMAND_BASE) as usize).cloned() else { return };
        trace(format!("app menu: {}", match c {
            Command::Keys(k) => appmenu::shortcut(k),
            Command::Message { msg, .. } => format!("message {msg:#x}"),
            Command::CloseWindow => "close".into(),
            Command::Go(p) => format!("{p:?}"),
        }));
        match c {
            Command::Go(p) => self.go(p),
            Command::CloseWindow => {
                if let Some(h) = self.fg {
                    winops::close(h);
                }
            }
            Command::Message { msg, wp, lp } => {
                if let Some(h) = self.fg {
                    let sent = unsafe { PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(lp)) };
                    if let Err(e) = sent {
                        log(format!("app menu: the app did not take the command: {e}")); // Runs as administrator.
                    }
                }
            }
            Command::Keys(k) => {
                // Typed keys go to whatever is active: never into a window
                // that came forward while the menu was open.
                let fg = unsafe { GetForegroundWindow() };
                if self.fg.is_some_and(|h| tracker::window_pid(fg) == tracker::window_pid(h)) {
                    winops::send_keys(k);
                }
            }
        }
    }

    fn go(&self, p: Place) {
        let folder = |id| known_folder(id).map(|p| p.to_string_lossy().into_owned());
        let target = match p {
            Place::Home => folder(&FOLDERID_Profile),
            Place::Desktop => folder(&FOLDERID_Desktop),
            Place::Documents => folder(&FOLDERID_Documents),
            Place::Downloads => folder(&FOLDERID_Downloads),
            Place::Pictures => folder(&FOLDERID_Pictures),
            Place::Computer => Some("shell:MyComputerFolder".into()),
            Place::Trash => Some("shell:RecycleBinFolder".into()),
        };
        if let Some(t) = target {
            system::open(&t);
        }
    }

    // -------------------------------------------------------------------
    // The Window menu

    pub(super) fn tile_menu(&self, on: bool) -> MenuEntry {
        let s = self.ctx.strings;
        let row = |label: &str, i: u32, symbol| MenuEntry::item(label, T_TILE_BASE + i).icon(symbol);
        MenuEntry::item(s.move_resize, 0).enabled(on).submenu(vec![
            MenuEntry::header(s.halves),
            row(s.tile_left, 0, Symbol::TileLeft).shortcut("Win+←"),
            row(s.tile_right, 1, Symbol::TileRight).shortcut("Win+→"),
            row(s.tile_top, 2, Symbol::TileTop),
            row(s.tile_bottom, 3, Symbol::TileBottom),
            MenuEntry::sep(),
            MenuEntry::header(s.quarters),
            row(s.tile_top_left, 4, Symbol::TileTopLeft),
            row(s.tile_top_right, 5, Symbol::TileTopRight),
            row(s.tile_bottom_left, 6, Symbol::TileBottomLeft),
            row(s.tile_bottom_right, 7, Symbol::TileBottomRight),
        ])
    }

    // -------------------------------------------------------------------
    // Submenus

    /// Level 0 is the menu itself.
    fn level(&mut self, n: usize) -> Option<&mut PopupMenu> {
        if n == 0 { self.menu.as_mut() } else { self.m.subs.get_mut(n - 1).map(|l| &mut l.menu) }
    }

    /// Screen position of a level's window.
    fn level_rect(&self, n: usize) -> WinRect {
        if n == 0 { self.menu_s.rect } else { self.m.subs[n - 1].s.rect }
    }

    /// Drops the submenus deeper than level `n`.
    pub(super) fn close_subs(&mut self, n: usize) {
        while self.m.subs.len() > n {
            let Some(mut l) = self.m.subs.pop() else { break };
            l.s.hide();
            publish(self.m.subs.len(), WinRect::default());
            self.m.spare.push(l.s);
        }
    }

    /// The whole menu goes away.
    pub(super) fn end_subs(&mut self, animated: bool) {
        self.m.waiting = None;
        for r in 0..MAX_LEVELS {
            publish(r, WinRect::default());
        }
        if animated {
            self.m.subs.iter_mut().for_each(|l| l.menu.close());
        } else {
            self.close_subs(0);
        }
    }

    fn open_sub(&mut self, parent: usize, row: usize, y: f32, keyboard: bool) {
        self.close_subs(parent);
        if parent >= MAX_LEVELS {
            return;
        }
        let pr = self.level_rect(parent);
        let on = self.ui_screen();
        let s = on.scale;
        let Some(pm) = self.level(parent) else { return };
        let Some(children) = pm.entry(row).map(|e| e.children.clone()) else { return };
        let (ox, oy) = pm.body_offset();
        let (left, right) = (pr.x + ox, pr.x + ox + pm.body_size().0 as i32);
        let mut m = PopupMenu::new(children, 0, s, &self.ctx);
        let (top, bottom) = (self.bar_bottom(self.mon.at), on.y + self.menu_floor());
        m.limit_height((bottom - top) as f32);
        let (w, h) = m.window_size();
        let (bw, bh) = (m.body_size().0 as i32, m.body_size().1 as i32);
        let lap = (SUB_OVERLAP * s).round() as i32;
        let mut bx = right - lap;
        if bx + bw > on.x + on.w - 4 {
            bx = (left - bw + lap).max(on.x + 4);
        }
        // Its first row lines up with the row that opened it.
        let by = (pr.y + y.round() as i32 - lap).min(bottom - bh).max(top);
        if keyboard {
            m.select_first();
        }
        let r = WinRect { x: bx - ox, y: by - oy, w, h };
        if let Some(behind) = system::capture(r) {
            m.set_backdrop(&behind);
        }
        publish(parent, WinRect { x: bx, y: by, w: bw, h: bh });
        let mut sf = self.m.spare.pop().unwrap_or_else(|| Surface::new(WS_EX_NOACTIVATE, "macRust submenu"));
        sf.prepare(r);
        sf.dirty = true;
        self.m.subs.push(Level { menu: m, s: sf });
        self.subs_render();
        if let Some(l) = self.m.subs.last() {
            l.s.raise();
        }
    }

    /// Lowest pixel a menu may reach on its display: it stays clear of the Dock.
    pub(super) fn menu_floor(&self) -> i32 {
        let on = self.ui_screen();
        let dock = if self.mon.at == self.mon.dock { self.dock.reserved_height() } else { 0 };
        on.h - dock - (4.0 * on.scale) as i32
    }

    /// Events of all open levels; the tag of a picked command.
    pub(super) fn take_menu_events(&mut self) -> Option<u32> {
        let mut n = 0;
        while let Some(m) = self.level(n) {
            for e in std::mem::take(&mut m.events) {
                match e {
                    MenuEvent::Pick(tag) => return Some(tag),
                    MenuEvent::Submenu { row, y, keyboard } => self.open_sub(n, row, y, keyboard),
                    MenuEvent::CloseSubmenu => self.close_subs(n),
                }
            }
            n += 1;
        }
        None
    }

    pub(super) fn sub_mouse(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, x: f32, y: f32) {
        let Some(l) = self.m.subs.iter_mut().find(|l| l.s.hwnd == hwnd) else { return };
        match msg {
            WM_MOUSEMOVE => {
                l.s.track_leave();
                l.menu.mouse_move(x, y);
            }
            WM_MOUSELEAVE => {
                l.s.left();
                l.menu.mouse_leave();
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                l.menu.mouse_up(x, y);
            }
            WM_MOUSEWHEEL => l.menu.wheel(((wp.0 >> 16) & 0xffff) as u16 as i16 as f32),
            _ => return,
        }
        l.s.dirty = true;
    }

    /// Arrows and Enter go to the deepest level that has a selection.
    pub(super) fn menu_key(&mut self, key: Key) {
        let deepest = self.m.subs.len();
        let at = (0..=deepest).rev().find(|&n| self.level(n).is_some_and(|m| m.selected())).unwrap_or(0);
        let from_bar = self.m.waiting() || matches!(self.menu_owner, Some(MenuOwner::Bar(_)));
        match key {
            Key::Left if at > 0 => {
                self.close_subs(at - 1);
                if let Some(m) = self.level(at - 1) {
                    m.submenu_closed();
                }
            }
            Key::Left if from_bar => self.ui_bar_mut().step_menu(-1),
            Key::Right if from_bar && !self.level(at).is_some_and(|m| m.right_opens()) => self.ui_bar_mut().step_menu(1),
            _ => {
                if let Some(m) = self.level(at) {
                    m.key(key);
                }
            }
        }
        self.menu_s.dirty = true;
        self.m.subs.iter_mut().for_each(|l| l.s.dirty = true);
    }

    pub(super) fn subs_update(&mut self, dt: f32) {
        for l in self.m.subs.iter_mut().filter(|l| l.menu.animating()) {
            l.menu.update(dt);
            l.s.dirty = true;
        }
        if self.m.subs.first().is_some_and(|l| l.menu.finished()) {
            self.close_subs(0);
        }
    }

    pub(super) fn subs_render(&mut self) {
        for l in self.m.subs.iter_mut().filter(|l| l.s.dirty) {
            let r = l.s.rect;
            l.s.prepare(r);
            l.menu.draw(&mut l.s.pm, &self.ctx);
            l.s.present();
        }
    }
}
