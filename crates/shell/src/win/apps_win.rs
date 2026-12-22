//! Hosts the Apps window (ui/apps.rs): its surface, the Dock item, icons for
//! the rows on screen and the right-click menu. Nothing runs while it is closed.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use macrust_ui::apps::{AppItem, Apps, AppsEvent, View};
use macrust_ui::dock::{DockEntry, Fallback, Section};
use macrust_ui::files::cache::Bounded;
use macrust_ui::gfx::Image;
use macrust_ui::menu::MenuEntry;
use macrust_ui::search::{Entry, Kind};
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::{Key, Mods, glyphs};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::super::config::{self, Pin, Source};
use super::super::icons::{self, Request};
use super::super::surface::Surface;
use super::super::util::{hwnd_from_isize, hwnd_to_isize, log};
use super::super::{macicons, system, winops};
use super::{Anchor, App, DockTarget, MenuOwner, Special, WM_MOUSELEAVE, app_image, key_down, lparam_point};

pub(super) const KEY_APPS: &str = "special:apps";
/// Icon request keys of this window.
pub(super) const ICON_PREFIX: &str = "apps:";
/// A shortcut's program path was looked up on a worker.
const WM_APPS_RESOLVED: u32 = WM_APP + 50;
const TIMER_APPS: usize = 60;
const BLINK_MS: u32 = 530;
/// Loaded icons kept for the next time.
const ICON_BUDGET: usize = 24 << 20;
/// Few at a time: what scrolled away is never queued behind what is on screen.
const IN_FLIGHT: usize = 6;

const T_OPEN: u32 = 70;
const T_PIN: u32 = 71;
const T_REVEAL: u32 = 72;
const T_GRID: u32 = 73;
const T_LIST: u32 = 74;

enum Want {
    Pin(String),
    Reveal,
}

pub(super) struct AppsHost {
    pub ui: Apps,
    pub s: Surface,
    /// The display it opened on: the Dock's at that moment.
    on: usize,
    clock: Instant,
    icons: Bounded<Option<Rc<Image>>>,
    in_flight: usize,
    dock_icon: Option<Rc<Image>>,
    /// A click outside its menu has just put the menu away. The posted notice
    /// arrives before the click itself, which must then do nothing else.
    dismissed: Option<Instant>,
    /// Program paths of Start entries: (what for, AppsFolder name, path).
    tx: Sender<(Want, String, Option<String>)>,
    rx: Receiver<(Want, String, Option<String>)>,
}

impl AppsHost {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            ui: Apps::new(),
            s: Surface::new(WINDOW_EX_STYLE(0), "macRust apps"),
            on: 0,
            clock: Instant::now(),
            icons: Bounded::new(ICON_BUDGET),
            in_flight: 0,
            dock_icon: None,
            dismissed: None,
            tx,
            rx,
        }
    }

    fn tile(&mut self) -> Option<Rc<Image>> {
        if self.dock_icon.is_none()
            && let Some(mut pm) = Pixmap::new(256, 256)
        {
            glyphs::apps_tile(&mut pm, 0.0, 0.0, 256.0);
            self.dock_icon = Some(Rc::new(Image::with_shadow(pm)));
        }
        self.dock_icon.clone()
    }
}

/// The AppsFolder id of a target.
fn id_of(target: &str) -> &str {
    target.strip_prefix("shell:AppsFolder\\").unwrap_or(target)
}

impl App {
    pub(super) fn apps_catalogue(&mut self, list: &[Entry]) {
        let ru = self.ctx.strings.is_ru();
        let apps = list.iter().filter(|e| e.kind == Kind::App).map(|e| AppItem { name: e.name.clone(), target: e.target.clone() });
        self.apps.ui.set_catalogue(apps, ru);
        if self.apps.ui.is_visible() {
            self.apps.s.dirty = true;
            self.apps_pump_icons();
        }
    }

    /// Puts the Apps item right after Finder.
    pub(super) fn apps_entry(&mut self, entries: &mut Vec<DockEntry>, targets: &mut std::collections::HashMap<String, DockTarget>) {
        if !self.settings.apps_in_dock {
            return;
        }
        let finder = entries.iter().position(|e| {
            e.key.ends_with("\\explorer.exe")
                || targets.get(&e.key).is_some_and(|t| matches!(&t.source, Some(Source::Exe(p)) if p.to_lowercase().ends_with("\\explorer.exe")))
        });
        entries.insert(
            finder.map_or(0, |i| i + 1),
            DockEntry {
                key: KEY_APPS.into(),
                label: self.ctx.strings.apps.into(),
                icon: self.apps.tile(),
                picture: None,
                running: false,
                section: Section::Apps,
                fallback: Fallback::App,
                pinned: true,
            },
        );
        targets.insert(
            KEY_APPS.into(),
            DockTarget { source: None, pinned: true, app: None, alive: false, special: Special::Apps, name: String::new() },
        );
    }

    /// A drag took the item out of the Dock.
    pub(super) fn apps_dragged_out(&mut self, kept: &[String]) {
        if self.settings.apps_in_dock && !kept.iter().any(|k| k == KEY_APPS) {
            self.settings.apps_in_dock = false;
            config::set_setting("apps_in_dock", false);
        }
    }

    pub(super) fn apps_remove_from_dock(&mut self) {
        self.apps_dragged_out(&[]);
        self.rebuild_dock();
    }

    pub(super) fn toggle_apps(&mut self) {
        if self.apps.ui.is_visible() {
            self.hide_apps();
        } else {
            self.show_apps();
        }
    }

    pub(super) fn show_apps(&mut self) {
        self.mission_abort();
        self.close_menu(false);
        self.hide_search();
        self.apps.ui.set_reduce_motion(!system::animation_effects_enabled());
        let resuming = self.apps.ui.shown();
        if !resuming {
            self.apps.on = self.mon.dock;
            let on = self.dock_screen();
            self.apps.ui.set_screen(on.w as f32, on.h as f32, on.scale);
        }
        self.apps.ui.show();
        if !resuming && let Some(behind) = system::capture(self.dock_screen().place(self.apps.ui.window_rect())) {
            self.apps.ui.set_backdrop(&behind);
        }
        self.apps.s.dirty = true;
        self.render();
        self.apps.s.raise();
        unsafe {
            if !SetForegroundWindow(self.apps.s.hwnd).as_bool() {
                winops::activate(self.apps.s.hwnd);
            }
            let _ = SetFocus(Some(self.apps.s.hwnd));
            SetTimer(Some(self.apps.s.hwnd), TIMER_APPS, BLINK_MS, None);
        }
        self.apps.clock = Instant::now();
        self.apps_pump_icons();
    }

    pub(super) fn hide_apps(&mut self) {
        if !self.apps.ui.is_visible() {
            return;
        }
        if self.apps_menu_is_open() {
            self.close_menu(true);
        }
        self.apps.ui.hide();
        self.apps.clock = Instant::now();
        self.apps.s.dirty = true;
        unsafe {
            let _ = KillTimer(Some(self.apps.s.hwnd), TIMER_APPS);
        }
    }

    fn apps_menu_is_open(&self) -> bool {
        matches!(self.menu_owner, Some(MenuOwner::Apps(_)))
    }

    pub(super) fn apps_menu_dismissed(&mut self) {
        if self.apps_menu_is_open() {
            self.apps.dismissed = Some(Instant::now());
        }
    }

    pub(super) fn apps_frame(&mut self) {
        if !self.apps.ui.shown() {
            return;
        }
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.apps.clock).as_secs_f32().min(1.0 / 30.0);
        self.apps.clock = now;
        if self.apps.ui.animating() {
            self.apps.ui.update(dt);
            self.apps.s.dirty = true;
            self.apps_pump_icons();
        }
        if !self.apps.ui.shown() && self.apps.s.shown {
            self.apps.s.hide();
        }
    }

    pub(super) fn apps_has_work(&self) -> bool {
        self.apps.s.shown != self.apps.ui.shown() || (self.apps.s.dirty && self.apps.ui.shown())
    }

    pub(super) fn apps_render(&mut self) {
        if !self.apps.ui.shown() {
            self.apps.s.hide();
            return;
        }
        if !self.apps.s.dirty {
            return;
        }
        let t = Instant::now();
        let on = self.screen_at(self.apps.on);
        let a = &mut self.apps;
        a.s.prepare(on.place(a.ui.window_rect()));
        let (items, cache, dock) = (a.ui.items(), &a.icons, &self.dock_icons);
        a.ui.draw(&mut a.s.pm, &self.ctx, &|i| {
            let key = items.get(i)?.target.to_lowercase();
            cache.get(&key).cloned().flatten().or_else(|| dock.get(&key).cloned())
        });
        a.s.present();
        self.stat("apps", t);
    }

    /// Asks the icon worker for the next icons of the rows on screen.
    fn apps_pump_icons(&mut self) {
        if !self.apps.ui.is_visible() || self.apps.in_flight >= IN_FLIGHT {
            return;
        }
        let items = self.apps.ui.items();
        let missing: Vec<(String, String)> = self
            .apps
            .ui
            .wanted()
            .filter_map(|i| items.get(i))
            .map(|a| (a.target.to_lowercase(), a.target.clone()))
            .filter(|(k, _)| {
                !self.apps.icons.contains_key(k) && !self.dock_icons.contains_key(k) && !self.icon_pending.contains(&format!("{ICON_PREFIX}{k}"))
            })
            .take(IN_FLIGHT - self.apps.in_flight)
            .collect();
        let size = [96, 128, 256].into_iter().find(|&s| s as f32 >= 76.0 * self.screen_at(self.apps.on).scale).unwrap_or(256);
        for (key, parse_name) in missing {
            let key = format!("{ICON_PREFIX}{key}");
            let id = self.next_req;
            self.next_req += 1;
            self.icon_pending.insert(key.clone());
            self.icon_reqs.insert(id, (key, false));
            self.apps.in_flight += 1;
            self.icon_worker.request(Request { id, parse_name, size, thumbnail: false });
        }
    }

    pub(super) fn apps_icon(&mut self, key: &str, rgba: Option<icons::Rgba>) {
        self.apps.in_flight = self.apps.in_flight.saturating_sub(1);
        let img = rgba.as_ref().and_then(|r| app_image(r, true));
        // Base level, mips and the pressed copies: about three times the base.
        let cost = img.as_ref().map_or(64, |i| (i.width() * i.width()) as usize * 12);
        let items = self.apps.ui.items();
        let shown: std::collections::HashSet<String> =
            self.apps.ui.wanted().filter_map(|i| items.get(i)).map(|a| a.target.to_lowercase()).collect();
        self.apps.icons.insert(key.to_string(), img, cost, |k| shown.contains(k));
        if self.apps.ui.is_visible() {
            self.apps.s.dirty = true;
            self.apps_pump_icons();
        }
    }

    /// The front app leads the "recent" row the next time.
    pub(super) fn apps_note_foreground(&mut self, exe: &str, aumid: Option<&str>, name: &str) {
        let used = self
            .apps
            .ui
            .items()
            .iter()
            .find(|a| crate::apps_logic::same_app(id_of(&a.target), &a.name, aumid, exe, name))
            .map(|a| a.target.clone());
        if let Some(t) = used {
            self.apps.ui.note_used(&t);
        }
    }

    fn apps_open(&mut self, i: usize) {
        let Some(target) = self.apps.ui.items().get(i).map(|a| a.target.clone()) else { return };
        self.apps.ui.note_used(&target);
        self.hide_apps();
        self.launch_target(&format!("{ICON_PREFIX}{target}"), &target);
    }

    fn apps_menu(&mut self, i: usize, x: f32, y: f32) {
        let Some(a) = self.apps.ui.items().get(i).cloned() else { return };
        let s = self.ctx.strings;
        let id = id_of(&a.target);
        let pinned = self.pins.iter().any(|p| matches!(&p.source, Source::Aumid(x) if x.eq_ignore_ascii_case(id)) || p.name == a.name);
        let reveal = if self.settings.file_manager { s.show_in_finder } else { s.show_in_folder };
        let entries = vec![
            MenuEntry::item(s.open, T_OPEN),
            MenuEntry::sep(),
            MenuEntry::item(s.keep_in_dock, T_PIN).enabled(!pinned).checked(pinned),
            // Store apps live in a folder nobody may open.
            MenuEntry::item(reveal, T_REVEAL).enabled(!id.contains('!')),
        ];
        self.apps_open_menu(entries, Some(a.target), x, y);
    }

    fn apps_open_menu(&mut self, entries: Vec<MenuEntry>, target: Option<String>, x: f32, y: f32) {
        let r = self.apps.ui.window_rect();
        self.open_at(self.apps.on);
        self.open_menu(entries, MenuOwner::Apps(target), Anchor::Below(r.x as f32 + x, r.y as f32 + y));
    }

    pub(super) fn apps_pick(&mut self, tag: u32, target: Option<String>) {
        match tag {
            T_GRID | T_LIST => {
                self.apps.ui.set_view(if tag == T_GRID { View::Grid } else { View::List });
                self.apps.s.dirty = true;
                self.apps_pump_icons();
                return;
            }
            _ => {}
        }
        let Some(target) = target else { return };
        let Some(i) = self.apps.ui.items().iter().position(|a| a.target == target) else { return };
        let name = self.apps.ui.items()[i].name.clone();
        match tag {
            T_OPEN => self.apps_open(i),
            T_PIN => self.apps_resolve(Want::Pin(name), target),
            T_REVEAL => {
                self.hide_apps();
                self.apps_resolve(Want::Reveal, target);
            }
            _ => {}
        }
    }

    /// Looks a Start entry's program up off the UI thread; `apps_resolved` follows.
    fn apps_resolve(&mut self, want: Want, target: String) {
        let tx = self.apps.tx.clone();
        let hwnd = hwnd_to_isize(self.apps.s.hwnd);
        std::thread::spawn(move || {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            }
            let path = macicons::link_target(&target);
            if tx.send((want, target, path)).is_ok() {
                unsafe {
                    let _ = PostMessageW(Some(hwnd_from_isize(hwnd)), WM_APPS_RESOLVED, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    fn apps_resolved(&mut self) {
        while let Ok((want, target, path)) = self.apps.rx.try_recv() {
            match want {
                Want::Reveal => match path {
                    Some(p) => system::reveal(&p),
                    None => log(format!("apps: no file to show for {target}")),
                },
                Want::Pin(name) => {
                    // A program's own path matches its windows; the id often does not.
                    let source = match path.filter(|p| p.to_lowercase().ends_with(".exe")) {
                        Some(p) => Source::Exe(p),
                        None => Source::Aumid(id_of(&target).to_string()),
                    };
                    if !self.pins.iter().any(|p| p.source.key() == source.key()) {
                        self.pins.push(Pin { name, source });
                        config::save_pins(&self.pins);
                        self.rebuild_dock();
                    }
                }
            }
        }
    }

    fn pump_apps_events(&mut self) {
        for e in std::mem::take(&mut self.apps.ui.events) {
            match e {
                _ if !self.apps.ui.is_visible() => {}
                AppsEvent::Open(i) => self.apps_open(i),
                AppsEvent::Menu { item, x, y } => self.apps_menu(item, x, y),
                AppsEvent::ViewMenu { x, y } => {
                    let s = self.ctx.strings;
                    let view = self.apps.ui.view();
                    let entries = vec![
                        MenuEntry::item(s.apps_grid, T_GRID).checked(view == View::Grid),
                        MenuEntry::item(s.apps_list, T_LIST).checked(view == View::List),
                    ];
                    self.apps_open_menu(entries, None, x, y);
                }
                AppsEvent::Close => self.hide_apps(),
            }
        }
    }

    /// Every message of the Apps window; None leaves it to DefWindowProc.
    pub(super) fn apps_message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APPS_RESOLVED => self.apps_resolved(),
            WM_CLOSE => self.hide_apps(),
            WM_ACTIVATE => {
                const WA_INACTIVE: usize = 0;
                if wp.0 & 0xffff == WA_INACTIVE {
                    self.hide_apps();
                }
            }
            // Still on screen while it fades; it takes no more input.
            WM_MOUSEACTIVATE if !self.apps.ui.is_visible() => return Some(LRESULT(MA_NOACTIVATEANDEAT as isize)),
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lp);
                self.apps.s.track_leave();
                self.apps.s.dirty |= self.apps.ui.mouse_move(x, y);
            }
            WM_MOUSELEAVE => {
                self.apps.s.left();
                self.apps.ui.mouse_leave();
                self.apps.s.dirty = true;
            }
            WM_LBUTTONDOWN => {
                if self.apps_menu_is_open() {
                    self.close_menu(true);
                    return Some(LRESULT(0));
                }
                if self.apps.dismissed.take().is_some_and(|t| t.elapsed().as_millis() < 300) {
                    return Some(LRESULT(0));
                }
                let (x, y) = lparam_point(lp);
                if !self.apps.ui.mouse_down(x, y) {
                    self.hide_apps();
                }
                self.apps.s.dirty = true;
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lp);
                self.apps.ui.mouse_up(x, y);
                self.apps.s.dirty = true;
            }
            WM_RBUTTONUP => {
                let (x, y) = lparam_point(lp);
                self.apps.ui.right_click(x, y);
                self.apps.s.dirty = true;
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as f32;
                self.apps.ui.wheel(delta);
                self.apps.s.dirty = true;
                self.apps.clock = Instant::now();
                self.apps_pump_icons();
            }
            WM_TIMER if wp.0 == TIMER_APPS => {
                self.apps.ui.blink();
                self.apps.s.dirty = true;
            }
            WM_KEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let mods = Mods { ctrl: key_down(VK_CONTROL), shift: key_down(VK_SHIFT), alt: false };
                let key = match vk {
                    VK_UP => Some(Key::Up),
                    VK_DOWN => Some(Key::Down),
                    VK_LEFT => Some(Key::Left),
                    VK_RIGHT => Some(Key::Right),
                    VK_HOME => Some(Key::Home),
                    VK_END => Some(Key::End),
                    VK_PRIOR => Some(Key::PageUp),
                    VK_NEXT => Some(Key::PageDown),
                    VK_RETURN => Some(Key::Enter),
                    VK_ESCAPE => Some(Key::Escape),
                    VK_BACK => Some(Key::Backspace),
                    VK_DELETE => Some(Key::Delete),
                    VK_TAB => Some(Key::Tab),
                    VIRTUAL_KEY(0x41) if mods.ctrl => Some(Key::SelectAll),
                    _ => None,
                };
                if vk == VIRTUAL_KEY(0x56) && mods.ctrl {
                    if let Some(t) = system::clipboard_text(self.apps.s.hwnd) {
                        t.chars().for_each(|c| self.apps.ui.char_input(c));
                    }
                } else if let Some(k) = key {
                    self.apps.ui.key(k, mods);
                }
                self.apps.s.dirty = true;
                self.apps.clock = Instant::now();
                self.apps_pump_icons();
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32) {
                    self.apps.ui.char_input(c);
                    self.apps.s.dirty = true;
                    self.apps_pump_icons();
                }
            }
            _ => return None,
        }
        self.pump_apps_events();
        Some(LRESULT(0))
    }

    pub(super) fn is_apps_window(&self, hwnd: HWND) -> bool {
        hwnd == self.apps.s.hwnd
    }
}
