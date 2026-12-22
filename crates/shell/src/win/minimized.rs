//! Minimized windows as Dock tiles: which get one (mini_logic.rs) and their
//! pictures. A minimized window cannot be captured, so pictures are taken
//! while windows are shown: of the front window from the screen as it is
//! minimized, and otherwise by PrintWindow on a worker thread (a hung app only
//! stalls that thread) when a window appears, comes forward, and every few
//! seconds while it stays in front.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use macrust_ui::dock::{DockEntry, Fallback, Section};
use macrust_ui::gfx::{self, Image};
use macrust_ui::tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LWIN, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::{IsHungAppWindow, IsWindow, PostMessageW, KillTimer, SetTimer, WM_APP};

use super::*;
use crate::mini_logic::{SETTLE_MS, Tiles};
use crate::win::files;
use crate::win::util::{hwnd_from_isize, hwnd_to_isize};

/// A picture is waiting in the channel.
pub(super) const WM_APP_SHOT: u32 = WM_APP + 24;
/// On the menu bar window, one-shot: minimizes seen together are judged.
pub(super) const TIMER_MINI: usize = 50;
/// The largest side of a kept picture: a magnified tile at 200% scale.
const SIDE: u32 = 192;
/// At most this many pictures are kept (about 150 KB each with their smaller copies).
const KEPT: usize = 48;
const REFRESH: Duration = Duration::from_secs(4);

type Shot = (isize, u32, u32, Vec<u8>);

pub(super) fn tile_key(h: HWND) -> String {
    format!("win:{}", hwnd_to_isize(h))
}

pub(super) struct State {
    tiles: Tiles,
    ask: Sender<isize>,
    got: Receiver<Shot>,
    pictures: HashMap<isize, Rc<Image>>,
    /// Keys of `pictures`, the oldest first.
    age: VecDeque<isize>,
    /// Windows asked about at least once.
    seen: HashSet<isize>,
    front: Option<(isize, Instant)>,
}

impl State {
    pub(super) fn new(notify: HWND) -> State {
        let (ask, asked) = channel::<isize>();
        let (send, got) = channel::<Shot>();
        let notify = hwnd_to_isize(notify);
        let spawned = std::thread::Builder::new().name("shots".into()).spawn(move || {
            while let Ok(h) = asked.recv() {
                let Some(shot) = shoot(hwnd_from_isize(h)) else { continue };
                if send.send(shot).is_err() {
                    break;
                }
                unsafe {
                    let _ = PostMessageW(Some(hwnd_from_isize(notify)), WM_APP_SHOT, WPARAM(0), LPARAM(0));
                }
            }
        });
        if spawned.is_err() {
            log("minimized windows: no picture thread, tiles show icons");
        }
        State { tiles: Tiles::default(), ask, got, pictures: HashMap::new(), age: VecDeque::new(), seen: HashSet::new(), front: None }
    }

    fn keep(&mut self, h: isize, picture: Pixmap) {
        self.age.retain(|&w| w != h);
        self.age.push_back(h);
        self.pictures.insert(h, Rc::new(Image::new(picture)));
        while self.age.len() > KEPT {
            if let Some(old) = self.age.pop_front() {
                self.pictures.remove(&old);
            }
        }
    }
}

/// Runs on the picture thread.
fn shoot(h: HWND) -> Option<Shot> {
    let shown = || !winops::is_minimized(h) && !unsafe { IsHungAppWindow(h) }.as_bool();
    if !shown() {
        return None;
    }
    let r = winops::frame_rect(h)?;
    let mut px = genie::print_window(h, r)?;
    // Minimized meanwhile: what was drawn is not the window any more.
    if !shown() {
        return None;
    }
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let full = Pixmap::from_vec(px, IntSize::from_wh(r.w as u32, r.h as u32)?)?;
    let small = gfx::shrink(&full, SIDE);
    Some((hwnd_to_isize(h), small.width(), small.height(), small.take()))
}

fn iconic(h: isize) -> bool {
    let h = hwnd_from_isize(h);
    unsafe { IsWindow(Some(h)) }.as_bool() && winops::is_minimized(h)
}

impl App {
    fn mini_minimized_windows(&self) -> Vec<isize> {
        self.running.iter().flat_map(|a| &a.windows).filter(|&&w| winops::is_minimized(w)).map(|&w| hwnd_to_isize(w)).collect()
    }

    fn mini_arm(&self) {
        unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_MINI, SETTLE_MS, None) };
    }

    /// Asks the picture thread for `h` as it looks now.
    fn mini_ask(&mut self, h: HWND) {
        if self.settings.minimize_to_app || winops::is_minimized(h) {
            return;
        }
        // Where it is now, for a restore effect after a minimize made elsewhere.
        self.scale.remember(h);
        self.mini.seen.insert(hwnd_to_isize(h));
        let _ = self.mini.ask.send(hwnd_to_isize(h));
    }

    /// The window list changed.
    pub(super) fn mini_sync(&mut self) {
        let listed = self.mini_minimized_windows();
        if self.mini.tiles.sync(&listed, iconic, Instant::now()) {
            self.mini_arm();
        }
        let alive = |h: &isize| unsafe { IsWindow(Some(hwnd_from_isize(*h))) }.as_bool();
        self.mini.pictures.retain(|h, _| alive(h));
        self.mini.age.retain(alive);
        self.mini.seen.retain(alive);
        let new: Vec<HWND> = self
            .running
            .iter()
            .flat_map(|a| a.windows.iter().copied())
            .filter(|&w| !self.mini.seen.contains(&hwnd_to_isize(w)))
            .collect();
        new.into_iter().for_each(|w| self.mini_ask(w));
    }

    /// Keeps the front window's picture recent; the one it replaces in front
    /// is taken once more.
    pub(super) fn mini_tick(&mut self) {
        if self.fullscreen {
            return;
        }
        let Some(front) = self.fg.filter(|&f| self.running.iter().any(|a| a.windows.contains(&f))) else { return };
        let h = hwnd_to_isize(front);
        match self.mini.front {
            Some((last, at)) if last == h && at.elapsed() < REFRESH => return,
            Some((last, _)) if last != h => self.mini_ask(hwnd_from_isize(last)),
            _ => {}
        }
        self.mini.front = Some((h, Instant::now()));
        self.mini_ask(front);
    }

    /// We are about to minimize `windows` into the Dock: their tiles come
    /// first. Only the window in front can be read from the screen.
    pub(super) fn mini_take(&mut self, windows: &[HWND]) {
        let front = unsafe { GetForegroundWindow() };
        for &h in windows {
            if h == front && !winops::is_minimized(h) && !self.settings.minimize_to_app {
                let picture = winops::frame_rect(h).and_then(|r| {
                    let c = self.x.capture.as_mut()?;
                    c.poll();
                    c.region(r)
                });
                if let Some(p) = picture {
                    self.mini.keep(hwnd_to_isize(h), gfx::shrink(&p, SIDE));
                }
            }
            self.scale.remember(h);
            self.mini.tiles.minimizing(hwnd_to_isize(h), Instant::now());
        }
        self.rebuild_dock();
    }

    /// Hide, not Minimize: no tile.
    pub(super) fn mini_hide(&mut self, h: HWND) {
        self.mini.tiles.hiding(hwnd_to_isize(h), Instant::now());
        winops::minimize(h);
    }

    pub(super) fn mini_desktop_shown(&mut self) {
        self.mini.tiles.desktop_shown(Instant::now());
    }

    /// Windows reports a minimize or a restore, whoever made it.
    pub(super) fn mini_event(&mut self, h: HWND, start: bool) {
        if !start {
            if self.mini.tiles.restored(hwnd_to_isize(h)) {
                self.rebuild_dock();
            }
            return;
        }
        if !self.running.iter().any(|a| a.windows.contains(&h)) {
            return;
        }
        // Win+D or Win+M still held: the keys that show the desktop.
        let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } < 0;
        if (down(VK_LWIN.0) || down(VK_RWIN.0)) && (down(u16::from(b'D')) || down(u16::from(b'M'))) {
            self.mini_desktop_shown();
        }
        if self.mini.tiles.minimized(hwnd_to_isize(h)) {
            self.mini_arm();
        }
    }

    pub(super) fn mini_settle(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.bar_s.hwnd), TIMER_MINI);
        }
        if self.mini.tiles.settle(Instant::now()) {
            self.rebuild_dock();
        }
    }

    pub(super) fn mini_shots(&mut self) {
        let mut shows = false;
        while let Ok((h, w, hh, px)) = self.mini.got.try_recv() {
            if let Some(p) = IntSize::from_wh(w, hh).and_then(|s| Pixmap::from_vec(px, s)) {
                self.mini.keep(h, p);
                shows |= self.dock.has(&tile_key(hwnd_from_isize(h)));
            }
        }
        if shows {
            self.rebuild_dock();
        }
    }

    /// The tiles, after the stacks and before the Trash. `targets` already
    /// holds the apps, whose icons become the badges.
    pub(super) fn mini_entries(&mut self, entries: &mut Vec<DockEntry>, targets: &mut HashMap<String, DockTarget>) {
        if self.settings.minimize_to_app {
            return;
        }
        let listed: Vec<isize> = self.running.iter().flat_map(|a| &a.windows).map(|&w| hwnd_to_isize(w)).collect();
        let tiles: Vec<isize> = self.mini.tiles.tiles(&listed).collect();
        for v in tiles {
            let h = hwnd_from_isize(v);
            let Some(app) = self.app_by_key_of_window(h) else { continue };
            let (app_key, app_name) = (app.key.clone(), app.name.clone());
            let source = targets.values().find(|t| t.app.as_deref() == Some(app_key.as_str())).and_then(|t| t.source.clone());
            let icon = source.and_then(|s| self.dock_icon(&s.parse_name()));
            let title = tracker::title(h);
            let label = if title.is_empty() { app_name } else { title };
            let key = tile_key(h);
            entries.push(DockEntry {
                key: key.clone(),
                label: label.clone(),
                icon,
                picture: self.mini.pictures.get(&v).cloned(),
                running: false,
                section: Section::Stacks,
                fallback: Fallback::Window,
                pinned: false,
            });
            targets.insert(
                key,
                DockTarget { source: None, pinned: false, app: None, alive: false, special: Special::Window(v), name: label },
            );
        }
    }

    fn app_by_key_of_window(&self, h: HWND) -> Option<&RunningApp> {
        self.running.iter().find(|a| a.windows.contains(&h))
    }

    /// A click on a tile: exactly that window comes back, out of the tile.
    pub(super) fn mini_open(&mut self, key: &str, h: isize) {
        let h = hwnd_from_isize(h);
        if !winops::is_minimized(h) {
            winops::activate(h);
        } else if files::owns_window(h) {
            use macrust_ui::genie::Dir;
            if !files::dock_move(h, Dir::Restore, self.dock_anchor(key), Some(self.dock_s.hwnd)) {
                winops::activate(h);
            }
        } else {
            self.scale_restore(key, &[h]);
        }
    }
}
