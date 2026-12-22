//! Minimized windows as Dock tiles: which get one (mini_logic.rs) and their
//! pictures. A minimized window cannot be captured, so pictures are taken on
//! events, never on a clock: from the screen as we minimize the front window,
//! from the frame before a minimize made elsewhere, when a window stops being
//! in front, and once shortly after it appears. A window something covers is
//! drawn by PrintWindow on a worker thread (a hung app only stalls that
//! thread). The worker also makes every picture small: a whole window takes
//! longer than a frame.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use macrust_ui::dock::{DockEntry, Fallback, Section};
use macrust_ui::gfx::{self, Image};
use macrust_ui::tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LWIN, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GetWindow, IsHungAppWindow, IsWindow, IsWindowVisible, KillTimer, PostMessageW, SetTimer, WM_APP,
};

use super::*;
use crate::win::capture;
use crate::mini_logic::{SETTLE_MS, Tiles};
use crate::win::util::{hwnd_from_isize, hwnd_to_isize};

/// A picture is waiting in the channel.
pub(super) const WM_APP_SHOT: u32 = WM_APP + 24;
/// On the menu bar window, one-shot: minimizes seen together are judged.
pub(super) const TIMER_MINI: usize = 50;
/// On the menu bar window, one-shot: a new window has had time to draw.
pub(super) const TIMER_SHOT: usize = 51;
const APPEARED: Duration = Duration::from_secs(1);
/// One window is not pictured again sooner than this.
const AGAIN: Duration = Duration::from_secs(2);
/// The largest side of a kept picture: a magnified tile at 200% scale.
const SIDE: u32 = 192;
/// At most this many pictures are kept (about 150 KB each with their smaller copies).
const KEPT: usize = 48;

type Shot = (isize, u32, u32, Vec<u8>);

/// What the picture thread is asked for.
enum Ask {
    /// Let the window draw itself.
    Print(isize),
    /// Only make these pixels (opaque BGRA) small.
    Shrink(isize, u32, u32, Arc<Vec<u8>>),
}

/// The window we are about to minimize, read off the screen once for both its
/// tile and the effect.
struct Fresh {
    h: isize,
    frame: WinRect,
    at: Instant,
    px: Arc<Vec<u8>>,
}

/// How old `Fresh` may be.
const FRESH: Duration = Duration::from_millis(120);

pub(super) fn tile_key(h: HWND) -> String {
    format!("win:{}", hwnd_to_isize(h))
}

pub(super) struct State {
    tiles: Tiles,
    ask: Sender<Ask>,
    fresh: Option<Fresh>,
    got: Receiver<Shot>,
    pictures: HashMap<isize, Rc<Image>>,
    /// Keys of `pictures`, the oldest first.
    age: VecDeque<isize>,
    /// Windows listed at least once.
    seen: HashSet<isize>,
    /// New windows and when to picture them.
    due: Vec<(isize, Instant)>,
    /// When each window was last pictured.
    taken: HashMap<isize, Instant>,
    /// Minimizes we asked for, whose picture is already taken.
    own: HashSet<isize>,
    /// The window in front, and the one before it: its minimize may be
    /// reported after the foreground has moved on.
    front: Option<isize>,
    before: Option<isize>,
}

impl State {
    pub(super) fn new(notify: HWND) -> State {
        let (ask, asked) = channel::<Ask>();
        let (send, got) = channel::<Shot>();
        let notify = hwnd_to_isize(notify);
        let spawned = std::thread::Builder::new().name("shots".into()).spawn(move || {
            while let Ok(a) = asked.recv() {
                let shot = match a {
                    Ask::Print(h) => shoot(hwnd_from_isize(h)),
                    Ask::Shrink(h, w, hh, px) => small(h, w, hh, px.to_vec()),
                };
                let Some(shot) = shot else { continue };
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
        State {
            tiles: Tiles::default(),
            ask,
            fresh: None,
            got,
            pictures: HashMap::new(),
            age: VecDeque::new(),
            seen: HashSet::new(),
            due: Vec::new(),
            taken: HashMap::new(),
            own: HashSet::new(),
            front: None,
            before: None,
        }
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
    let px = capture::print_window(h, r)?;
    // Minimized meanwhile: what was drawn is not the window any more.
    if !shown() {
        return None;
    }
    small(hwnd_to_isize(h), r.w as u32, r.h as u32, px)
}

/// Opaque BGRA in, a tile's picture out.
fn small(h: isize, w: u32, hh: u32, mut px: Vec<u8>) -> Option<Shot> {
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let small = gfx::shrink(&Pixmap::from_vec(px, IntSize::from_wh(w, hh)?)?, SIDE);
    Some((h, small.width(), small.height(), small.take()))
}

/// Another app's window lies over `r`, above `h`. Ours are left out of the
/// screen capture, so they do not count.
fn covered(h: HWND, r: WinRect, own_pid: u32) -> bool {
    let mut above = h;
    // Bounded: the z-order can change while it is walked.
    for _ in 0..2000 {
        let Ok(w) = (unsafe { GetWindow(above, GW_HWNDPREV) }) else { return false };
        above = w;
        if !unsafe { IsWindowVisible(w) }.as_bool()
            || winops::is_minimized(w)
            || tracker::cloaked(w)
            || tracker::window_pid(w) == own_pid
        {
            continue;
        }
        if winops::frame_rect(w).is_some_and(|o| o.x < r.x + r.w && r.x < o.x + o.w && o.y < r.y + r.h && r.y < o.y + o.h) {
            return true;
        }
    }
    true
}

/// Win+D or Win+M still held: the keys that show the desktop.
fn desktop_keys() -> bool {
    let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } < 0;
    (down(VK_LWIN.0) || down(VK_RWIN.0)) && (down(u16::from(b'D')) || down(u16::from(b'M')))
}

fn iconic(h: isize) -> bool {
    let h = hwnd_from_isize(h);
    unsafe { IsWindow(Some(h)) }.as_bool() && winops::is_minimized(h)
}

impl App {
    fn mini_minimized_windows(&self) -> Vec<isize> {
        let flying = self.scale.playing();
        let docked = |w: isize| iconic(w) || flying.contains(&w);
        self.running.iter().flat_map(|a| &a.windows).map(|&w| hwnd_to_isize(w)).filter(|&w| docked(w)).collect()
    }

    /// The tile of `h` from the pixels of its frame.
    fn mini_shrink(&self, h: HWND, r: WinRect, px: Arc<Vec<u8>>) {
        let _ = self.mini.ask.send(Ask::Shrink(hwnd_to_isize(h), r.w as u32, r.h as u32, px));
    }

    fn mini_arm(&self) {
        unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_MINI, SETTLE_MS, None) };
    }

    /// The capture has the whole window: it follows the Dock's display, and
    /// what lies on another one is black in it.
    fn mini_sees(&self, r: WinRect) -> bool {
        const SLACK: i32 = 16;
        let s = self.dock_screen();
        !self.mon.several()
            || (r.x >= s.x - SLACK && r.y >= s.y - SLACK && r.x + r.w <= s.x + s.w + SLACK && r.y + r.h <= s.y + s.h + SLACK)
    }

    /// The newest screen pixels of `h`, if nothing lies over it. False when
    /// the screen cannot give them.
    fn mini_read_screen(&mut self, h: HWND) -> bool {
        let s = self.dock_screen();
        let Some(r) = winops::frame_rect(h) else { return false };
        if !self.mini_sees(r) {
            return false;
        }
        // A maximized frame may reach a pixel past the screen: clip to it.
        let (x, y) = (r.x.max(s.x), r.y.max(s.y));
        let r = WinRect { x, y, w: (r.x + r.w).min(s.x + s.w) - x, h: (r.y + r.h).min(s.y + s.h) - y };
        if r.w <= 0 || r.h <= 0 || covered(h, r, self.own_pid) {
            return false;
        }
        let Some(c) = self.x.capture.as_mut() else { return false };
        c.poll();
        let Some(px) = c.region_bgra(r, None) else { return false };
        self.mini_shrink(h, r, Arc::new(px));
        true
    }

    /// The picture of `h` from the last desktop frame taken before the tick
    /// at which something else minimized it.
    fn mini_read_before(&mut self, h: HWND, tick: u32) {
        let Some((r, _)) = winops::restore_frame(h, None).filter(|(r, _)| self.mini_sees(*r)) else { return };
        let Some(px) = self.x.capture.as_mut().and_then(|c| c.region_bgra(r, Some(tick))) else { return };
        self.mini_shrink(h, r, Arc::new(px));
    }

    /// Pictures the shown window `h`; `screen`: from the screen if it can.
    fn mini_capture(&mut self, h: HWND, screen: bool) {
        let v = hwnd_to_isize(h);
        if self.settings.minimize_to_app
            || winops::is_minimized(h)
            || self.mini.taken.get(&v).is_some_and(|t| t.elapsed() < AGAIN)
        {
            return;
        }
        if !self.scale.playing().is_empty() {
            // Reading a whole window would cost the effect some frames, and it
            // may be in the picture.
            self.mini.due.push((v, Instant::now() + APPEARED));
            self.mini_arm_shot();
            return;
        }
        self.mini.taken.insert(v, Instant::now());
        // Where it is now, for the effects of a minimize made elsewhere.
        self.scale.remember(h, false);
        if !(screen && self.mini_read_screen(h)) {
            let _ = self.mini.ask.send(Ask::Print(v));
        }
    }

    /// The foreground moved: the window that was in front is pictured.
    pub(super) fn mini_foreground(&mut self) {
        let now = self.fg.map(hwnd_to_isize);
        if now == self.mini.front {
            return;
        }
        let old = std::mem::replace(&mut self.mini.front, now);
        self.mini.before = old;
        if let Some(old) = old.map(hwnd_from_isize)
            && self.running.iter().any(|a| a.windows.contains(&old))
        {
            self.mini_capture(old, true);
        }
    }

    /// Once a second: where the window in front is. A program may minimize it
    /// without a word, and the effect starts from there.
    pub(super) fn mini_note_front(&mut self) {
        if let Some(h) = self.fg.filter(|&h| !winops::is_minimized(h) && !self.scale.busy(h) && self.dock_key_of(h).is_some()) {
            self.scale.remember(h, false);
        }
    }

    fn mini_arm_shot(&self) {
        let Some(at) = self.mini.due.iter().map(|d| d.1).min() else { return };
        let wait = at.saturating_duration_since(Instant::now()).as_millis() as u32;
        unsafe { SetTimer(Some(self.bar_s.hwnd), TIMER_SHOT, wait.max(10), None) };
    }

    /// `TIMER_SHOT`: new windows have had time to draw.
    pub(super) fn mini_due(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.bar_s.hwnd), TIMER_SHOT);
        }
        let now = Instant::now() + Duration::from_millis(50);
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.mini.due).into_iter().partition(|d| d.1 <= now);
        self.mini.due = later;
        for (h, _) in due {
            self.mini_capture(hwnd_from_isize(h), false);
        }
        self.mini_arm_shot();
    }

    /// The window list changed.
    pub(super) fn mini_sync(&mut self) {
        let listed = self.mini_minimized_windows();
        let flying = self.scale.playing();
        if self.mini.tiles.sync(&listed, |h| iconic(h) || flying.contains(&h), Instant::now()) {
            self.mini_arm();
        }
        let alive = |h: &isize| unsafe { IsWindow(Some(hwnd_from_isize(*h))) }.as_bool();
        self.mini.pictures.retain(|h, _| alive(h));
        self.mini.age.retain(alive);
        self.mini.seen.retain(alive);
        self.mini.taken.retain(|h, _| alive(h));
        self.mini.own.retain(alive);
        self.mini.due.retain(|d| alive(&d.0));
        let at = Instant::now() + APPEARED;
        let mut new = false;
        for &w in self.running.iter().flat_map(|a| &a.windows) {
            if self.mini.seen.insert(hwnd_to_isize(w)) {
                self.mini.due.push((hwnd_to_isize(w), at));
                new = true;
            }
        }
        if new {
            self.mini_arm_shot();
        }
    }

    /// We are about to minimize `windows` into the Dock: their tiles come
    /// first. Only the window in front can be read from the screen.
    pub(super) fn mini_take(&mut self, windows: &[HWND]) {
        for &h in windows {
            // Staged on the press: read then.
            if self.scale.armed() != Some(h) {
                self.mini_stage(h);
            }
            self.scale.remember(h, true);
            self.mini.own.insert(hwnd_to_isize(h));
            self.mini.tiles.minimizing(hwnd_to_isize(h), Instant::now());
        }
        self.rebuild_dock();
    }

    /// Reads `h` off the screen if it is in front, for its tile and, right
    /// after, for the effect.
    pub(super) fn mini_stage(&mut self, h: HWND) {
        // In the air the screen shows no window: the tile's picture stays.
        if h != unsafe { GetForegroundWindow() }
            || winops::is_minimized(h)
            || self.settings.minimize_to_app
            || self.scale.busy(h)
        {
            return;
        }
        let Some(frame) = winops::frame_rect(h) else { return };
        if !self.mini_sees(frame) {
            if let Some(p) = system::capture(frame) {
                self.mini.keep(hwnd_to_isize(h), gfx::shrink(&p, SIDE));
            }
            return;
        }
        let Some(c) = self.x.capture.as_mut() else { return };
        c.poll();
        let Some(px) = c.region_bgra(frame, None).map(Arc::new) else { return };
        self.mini_shrink(h, frame, px.clone());
        self.mini.fresh = Some(Fresh { h: hwnd_to_isize(h), frame, at: Instant::now(), px });
    }

    /// Hide, not Minimize: no tile.
    pub(super) fn mini_hide(&mut self, h: HWND) {
        self.mini.own.insert(hwnd_to_isize(h));
        self.mini.tiles.hiding(hwnd_to_isize(h), Instant::now());
        winops::minimize(h);
    }

    pub(super) fn mini_desktop_shown(&mut self) {
        self.mini.tiles.desktop_shown(Instant::now());
    }

    /// `h` is being hidden, or put away with the whole desktop: neither is a
    /// minimize into the Dock, and no effect plays.
    pub(super) fn mini_quiet(&self, h: HWND) -> bool {
        self.mini.tiles.quiet(hwnd_to_isize(h), Instant::now()) || desktop_keys()
    }

    /// `h` went into the Dock by itself: its tile does not wait to be judged,
    /// the effect is about to fly to it.
    pub(super) fn mini_adopt(&mut self, h: HWND) {
        self.mini.tiles.minimizing(hwnd_to_isize(h), Instant::now());
        self.rebuild_dock();
    }

    /// The pixels of `h`, whose frame is `r`, premultiplied BGRA: off the
    /// screen while nothing lies over it, else drawn by the window itself.
    /// `gone`: from the last desktop frame before that tick.
    pub(super) fn mini_pixels(&mut self, h: HWND, r: WinRect, gone: Option<u32>) -> Option<Vec<u8>> {
        if let Some(f) = self.mini.fresh.take()
            && gone.is_none()
            && (f.h, f.frame) == (hwnd_to_isize(h), r)
            && f.at.elapsed() < FRESH
        {
            return Some(Arc::unwrap_or_clone(f.px));
        }
        let s = self.dock_screen();
        let whole = r.x >= s.x && r.y >= s.y && r.x + r.w <= s.x + s.w && r.y + r.h <= s.y + s.h;
        if gone.is_some() || (whole && !covered(h, r, self.own_pid)) {
            let sees = self.mini_sees(r);
            if let Some(c) = self.x.capture.as_mut().filter(|_| sees) {
                if gone.is_none() {
                    c.poll();
                }
                if let Some(px) = c.region_bgra(r, gone) {
                    return Some(px);
                }
            }
        }
        if gone.is_some() || unsafe { IsHungAppWindow(h) }.as_bool() {
            return None;
        }
        capture::print_window(h, r)
    }

    /// Windows reports a minimize or a restore, whoever made it.
    pub(super) fn mini_event(&mut self, h: HWND, start: bool, tick: u32) {
        if !start {
            self.mini.own.remove(&hwnd_to_isize(h));
            if self.mini.tiles.restored(hwnd_to_isize(h)) {
                self.rebuild_dock();
            }
            return;
        }
        if !self.running.iter().any(|a| a.windows.contains(&h)) {
            return;
        }
        let v = hwnd_to_isize(h);
        // Only the window that was in front is surely uncovered in that frame.
        if !self.mini.own.remove(&v)
            && !self.settings.minimize_to_app
            && (self.mini.front == Some(v) || self.mini.before == Some(v))
        {
            self.mini_read_before(h, tick);
        }
        if desktop_keys() {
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
        } else {
            self.restore_windows(key, &[h]);
        }
    }
}
