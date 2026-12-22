//! The dock: magnification that keeps the icon under the cursor in place,
//! launch bounce, running indicators, labels, insert/remove animation, drag to
//! rearrange and the auto-hide slide.

use std::cell::RefCell;
use std::f32::consts::PI;
use std::rc::Rc;

use tiny_skia::Pixmap;

use crate::anim::{BOUNCE_PERIOD, Tween, ease_out, launch_bounce, smoothstep};
use crate::gfx::{self, Image, rgba};
use crate::glass;
use crate::text::Weight;
use crate::{Ctx, WinRect, glyphs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    /// Pinned and running apps.
    Apps,
    /// Folders, minimized windows and the recycle bin, right of the separator.
    Stacks,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fallback {
    App,
    Folder,
    Trash,
    /// A minimized window: `picture` with `icon` as a badge, or a plain
    /// window with `icon` on it when there is no picture.
    Window,
}

#[derive(Clone)]
pub struct DockEntry {
    pub key: String,
    pub label: String,
    pub icon: Option<Rc<Image>>,
    /// A minimized window's last picture.
    pub picture: Option<Rc<Image>>,
    pub running: bool,
    pub section: Section,
    pub fallback: Fallback,
    /// Kept in the Dock whether or not it runs.
    pub pinned: bool,
}

#[derive(Debug, PartialEq)]
pub enum DockEvent {
    Click(String),
    /// Context menu for an item; `x, y` is the top-center of its icon in window px.
    Menu { key: String, x: f32, y: f32 },
    /// Right click on the separator; `x, y` is the top of the bar there.
    SeparatorMenu { x: f32, y: f32 },
    /// A drag changed what is kept in the Dock: every pinned key, in order.
    Pins(Vec<String>),
}

#[derive(Clone, Copy, Debug)]
pub struct DockConfig {
    /// Icon size in points.
    pub icon: f32,
    /// Size of the icon under the cursor, in points.
    pub magnified: f32,
    pub magnify: bool,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self { icon: 52.0, magnified: 72.0, magnify: false }
    }
}

struct Slot {
    e: DockEntry,
    appear: Tween,
    removing: bool,
    /// Its picture had left when it started to go: only the gap closes.
    hollow: bool,
    bounce: Option<f32>,
    /// Share of its cell the slot takes; 0 while its icon is carried around.
    space: Tween,
    /// Dropped: the icon is still on its way from where it was let go.
    fly: Option<Fly>,
}

impl Slot {
    fn new(e: DockEntry, appear: Tween) -> Self {
        Self { e, appear, removing: false, hollow: false, bounce: None, space: Tween::new(1.0), fly: None }
    }

    fn app(&self) -> bool {
        self.e.section == Section::Apps && !self.removing
    }
}

/// Screen px of the icon box's top left corner where the flight started.
struct Fly {
    from: (f32, f32),
    t: Tween,
}

/// A button held on an app icon, not yet a drag.
struct Press {
    key: String,
    /// Window px.
    at: (f32, f32),
    /// The pointer inside the icon box, as a share of its size.
    grab: (f32, f32),
}

struct Drag {
    key: String,
    /// Screen px: the Dock window may move under a drag.
    cursor: (f32, f32),
    grab: (f32, f32),
    /// Releasing here takes the icon out of the Dock.
    remove: bool,
}

/// The room the others make for a carried icon, before the slot `before`
/// (None: at the end of the apps).
struct Gap {
    before: Option<String>,
    w: Tween,
}

/// An icon taken out of the Dock, fading where it was let go.
struct Poof {
    img: Option<Rc<Image>>,
    pos: (f32, f32),
    a: Tween,
}

#[derive(Clone, Copy)]
enum Cell {
    Slot(usize),
    Gap(usize),
    Separator,
}

struct Geo {
    /// Where everything ends up: tweens at their targets, no magnification.
    rest: bool,
    cells: Vec<(Cell, f32, f32)>,
    bg: (f32, f32, f32, f32),
    icon_bottom: f32,
    icon0: f32,
}

/// The icon that travels outside the Dock window.
struct Ghost<'a> {
    /// Screen px of the icon box's top left corner.
    pos: (f32, f32),
    alpha: f32,
    img: Option<&'a Rc<Image>>,
    /// Letting go here removes it.
    remove: bool,
}

/// Dark theme, Downloads folder, Trash.
type Stacks = (bool, Rc<Image>, Rc<Image>);

// Geometry, measured on macOS 26 screenshots in units of the visible tile
// (V). Icons carry Apple's canvas margin: the visible tile is ART of the
// icon box, so a cell of TILE boxes gives a pitch of 1.31 V.
/// Visible part of an icon in its box (Apple's 824/1024 grid).
const ART: f32 = 0.805;
const TILE: f32 = 1.31 * ART;
/// Bar height (1.62-1.72 V measured); the tile is centred in it.
const BAR: f32 = 1.67;
/// From the bar's end to the first tile: one gap (0.31 V), half of which is in the cell.
const SIDE: f32 = 0.155;
/// Extra width of the separator cell: tile to tile across it is 0.94 V.
const SEP_W: f32 = 0.63;
const SEP_H: f32 = 1.22;
/// The bar floats this many points above the bottom of the screen.
const GAP_BOTTOM: f32 = 5.5;
/// Launch hop height and the running dot's centre below the tile.
const HOP: f32 = 0.195;
/// Corner radius / bar height: 20 pt on a 72.5 pt bar.
const RADIUS: f32 = 0.276;
const DOT_BELOW: f32 = 0.2;
/// Measured at 60 fps: the gap for a new icon opens over 0.4 s (ease-out),
/// a removed icon's gap closes over 0.27 s (ease-in-out).
const INSERT_S: f32 = 0.4;
const REMOVE_S: f32 = 0.27;
/// Tahoe shows the label at once; the owner asked for a softer entrance, so it
/// fades in and rises LABEL_RISE pt. Moving to a neighbour keeps it shown.
const LABEL_IN_S: f32 = 0.16;
const LABEL_OUT_S: f32 = 0.12;
const LABEL_RISE: f32 = 4.0;
// Magnification, measured on macOS 26 (out/ref/TAHOE-MAGNIFY.md): a half
// cosine reaching zero RANGE base slots from the cursor, the Dock stays centred,
// the gap between icons and the bar's height do not scale. The zoom snaps on
// in MAG_IN_S and collapses in MAG_OUT_S (ease-in-out, no spring); the bell
// stays where the pointer left.
const RANGE: f32 = 3.0;
const MAG_IN_S: f32 = 0.08;
const MAG_OUT_S: f32 = 0.17;
/// Sum of the bell over the slots plus the separator's share: the widest the
/// magnified Dock gets, in base slots per unit of extra scale.
const MAG_SPREAD: f32 = 3.9 + 0.45;
/// Pointer travel that turns a press into a drag.
const DRAG_START: f32 = 5.0;
/// This many icon heights above the bar, letting go removes the icon.
const REMOVE_RISE: f32 = 1.5;
/// Auto-hide slide, both ways, ease-in-out (measured, TAHOE-DOCK-2.md 2.6).
const HIDE_S: f32 = 0.2;
const TIP_SPACE: f32 = 46.0;
/// Width of the window that carries a dragged icon and its label.
const GHOST_W: f32 = 200.0;
const EDGE_MARGIN: f32 = 130.0;
// Minimized windows, measured on macOS 26 (out/ref/macstories-finder-tahoe.png,
// a 36 px tile), in units of the visible tile: the picture is 1.16 wide and
// centred on the tile; the badge is 0.375 and hangs just below the tile.
const PIC_W: f32 = 1.16;
/// Height bound for tall windows (inferred: the reference has none).
const PIC_H: f32 = 1.0;
const BADGE: f32 = 0.375;
const BADGE_INSET: f32 = 0.025;
const BADGE_DROP: f32 = 0.05;
/// Icons never shrink below this many points to fit the screen.
const MIN_ICON: f32 = 16.0;

pub struct Dock {
    pub cfg: DockConfig,
    scale: f32,
    screen_w: f32,
    screen_h: f32,
    /// Top left corner of its display on the desktop, px.
    at: (i32, i32),
    slots: Vec<Slot>,
    mouse: Option<(f32, f32)>,
    last_mx: f32,
    slab: RefCell<glass::DockSlab>,
    /// Share of `cfg.icon` in use: below 1 when the Dock would not fit the screen.
    fit: Tween,
    /// Magnification amount, 0..1.
    mag: Tween,
    tip: Tween,
    tip_slot: Option<usize>,
    hover: Option<usize>,
    pressed: Option<usize>,
    menu_open: bool,
    initialized: bool,
    /// Live picture of what is behind the window; replaces the wallpaper.
    backdrop: Option<glass::Backdrop>,
    /// Drawn Downloads and Trash for this appearance.
    stacks: RefCell<Option<Stacks>>,
    press: Option<Press>,
    drag: Option<Drag>,
    gaps: Vec<Gap>,
    poof: Option<Poof>,
    /// 1 fully shown, 0 slid off the bottom of the screen.
    slide: Tween,
    /// The item files are being dragged over.
    drop_key: Option<String>,
    /// Tiles of windows on their way in or out: a gap until they land.
    away: Vec<String>,
    reduce_motion: bool,
    pub events: Vec<DockEvent>,
}

/// `d` in base slots from the cursor.
fn bell(d: f32) -> f32 {
    if d.abs() >= RANGE { 0.0 } else { (PI / 2.0 * d / RANGE).cos() }
}

impl Dock {
    pub fn new(cfg: DockConfig) -> Self {
        Self {
            cfg,
            scale: 1.0,
            screen_w: 1920.0,
            screen_h: 1080.0,
            at: (0, 0),
            slots: Vec::new(),
            mouse: None,
            last_mx: 0.0,
            slab: RefCell::default(),
            fit: Tween::new(1.0),
            mag: Tween::new(0.0),
            tip: Tween::new(0.0),
            tip_slot: None,
            hover: None,
            pressed: None,
            menu_open: false,
            initialized: false,
            backdrop: None,
            stacks: RefCell::new(None),
            press: None,
            drag: None,
            gaps: Vec::new(),
            poof: None,
            slide: Tween::new(1.0),
            drop_key: None,
            away: Vec::new(),
            reduce_motion: false,
            events: Vec::new(),
        }
    }

    pub fn set_screen(&mut self, w: f32, h: f32, scale: f32) {
        self.screen_w = w;
        self.screen_h = h;
        self.scale = scale;
        self.fit.snap(self.fit_target());
    }

    /// The Dock's display starts at `x, y` of the desktop. Rects and points
    /// called "screen" are desktop px; the wallpaper is sampled from the
    /// display's own corner.
    pub fn set_origin(&mut self, x: i32, y: i32) {
        self.at = (x, y);
    }

    /// Icon size in use, in points.
    fn icon_pt(&self) -> f32 {
        self.cfg.icon * self.fit.value
    }

    fn fit_target(&self) -> f32 {
        let n = self.slots.iter().filter(|s| !s.removing).count() as f32;
        let room = self.screen_w / self.scale - 16.0;
        // Width = icon * per_icon + the spread of the magnified icons, which
        // shrinks as the resting icon grows.
        let per_icon = n * TILE + (SEP_W + 2.0 * SIDE) * ART;
        let magnified = self.cfg.magnified.max(self.cfg.icon);
        let spread = if self.cfg.magnify { MAG_SPREAD - 0.45 } else { 0.0 };
        let icon = if per_icon * self.cfg.icon + spread * (magnified - self.cfg.icon) <= room {
            self.cfg.icon
        } else if per_icon > spread {
            (room - spread * magnified) / (per_icon - spread)
        } else {
            room / per_icon
        };
        (icon.clamp(MIN_ICON.min(self.cfg.icon), self.cfg.icon)) / self.cfg.icon
    }

    /// Height of the strip the dock keeps free at the bottom of the work area.
    pub fn reserved_height(&self) -> i32 {
        ((self.cfg.icon * ART * BAR + GAP_BOTTOM) * self.scale).ceil() as i32
    }

    pub fn window_rect(&self) -> WinRect {
        let r = self.local_rect();
        WinRect { x: r.x + self.at.0, y: r.y + self.at.1, ..r }
    }

    /// The window on its own display.
    fn local_rect(&self) -> WinRect {
        let s = self.scale;
        let tile = self.icon_pt() * TILE * s;
        let n = self.slots.len() as f32 + 1.0;
        let extra = (self.cfg.magnified / self.icon_pt() - 1.0).max(0.0) * MAG_SPREAD * tile / 2.0;
        let v = self.icon_pt() * ART;
        let w = (n * tile + (SEP_W * v + 2.0 * (SIDE * v + EDGE_MARGIN)) * s + 2.0 * extra).min(self.screen_w).ceil();
        let h = ((GAP_BOTTOM + (v * BAR - self.cfg.icon) / 2.0 + self.cfg.magnified.max(self.cfg.icon * 1.55) + TIP_SPACE) * s).ceil();
        WinRect { x: ((self.screen_w - w) / 2.0).round() as i32, y: (self.screen_h - h) as i32, w: w as i32, h: h as i32 }
    }

    /// Replaces the item list. Known keys keep their state, new ones grow in,
    /// missing ones shrink out where they were.
    pub fn set_entries(&mut self, entries: Vec<DockEntry>) {
        let keys = self.state_keys();
        let mut pool: Vec<Option<Slot>> = std::mem::take(&mut self.slots).into_iter().map(Some).collect();
        let mut next: Vec<Slot> = Vec::with_capacity(entries.len());
        for e in entries {
            let found = pool.iter().position(|s| s.as_ref().is_some_and(|s| s.e.key == e.key));
            if let Some(mut s) = found.and_then(|i| pool[i].take()) {
                s.e = e;
                if s.removing {
                    s.removing = false;
                    s.hollow = false;
                    s.appear.to(1.0, INSERT_S, ease_out);
                }
                next.push(s);
            } else {
                // Critically damped: neighbours slide apart in about 0.4 s, no overshoot.
                let mut appear = Tween::new(0.0);
                if self.initialized {
                    appear.to(1.0, INSERT_S, ease_out);
                } else {
                    appear.snap(1.0);
                }
                next.push(Slot::new(e, appear));
            }
        }
        // Items that went away shrink out roughly where they were.
        for (i, s) in pool.into_iter().enumerate() {
            if let Some(mut s) = s {
                s.removing = true;
                s.hollow = self.away.contains(&s.e.key);
                s.appear.to(0.0, REMOVE_S, smoothstep);
                next.insert(i.min(next.len()), s);
            }
        }
        self.slots = next;
        self.restore_keys(keys);
        let fit = self.fit_target();
        if !self.initialized {
            self.fit.snap(fit);
        } else if fit != self.fit.target() {
            self.fit.to(fit, self.secs(INSERT_S), ease_out);
        }
        self.initialized = true;
        // The carried app may have quit, or a new one moved the drop position.
        if let Some(d) = &self.drag {
            if self.slots.iter().any(|s| s.e.key == d.key && !s.removing) {
                self.retarget();
            } else {
                self.drag = None;
                self.press = None;
                self.close_gaps();
            }
        }
        self.refresh_hover();
    }

    fn state_keys(&self) -> [Option<String>; 2] {
        let key = |i: Option<usize>| i.and_then(|i| self.slots.get(i)).map(|s| s.e.key.clone());
        [key(self.tip_slot), key(self.pressed)]
    }

    /// Indices shift when items come and go; the label and the pressed state follow their item.
    fn restore_keys(&mut self, [tip, pressed]: [Option<String>; 2]) {
        let find = |k: Option<String>| k.and_then(|k| self.slots.iter().position(|s| s.e.key == k));
        self.tip_slot = find(tip);
        self.pressed = find(pressed);
        if self.tip_slot.is_none() {
            self.tip.snap(0.0);
        }
        self.hover = None;
    }

    /// One low hop; not tied to how long the launched process takes.
    pub fn bounce(&mut self, key: &str) {
        if let Some(s) = self.slots.iter_mut().find(|s| s.e.key == key) && s.bounce.is_none() {
            s.bounce = Some(0.0);
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.slots.iter().any(|s| s.e.key == key && !s.removing)
    }

    /// Screen rect (x, y, w, h in px) of the visible art of `key`'s icon, as
    /// drawn now (magnified, hopping), for animations that land on it. An item
    /// still sliding in answers with where it will rest.
    pub fn icon_rect(&self, key: &str) -> Option<(f32, f32, f32, f32)> {
        let wr = self.window_rect();
        let i = self.slots.iter().position(|s| s.e.key == key && !s.removing)?;
        let rest = !self.slots[i].appear.settled() || !self.fit.settled();
        let g = self.geo_at(wr.w as f32, wr.h as f32, rest);
        let &(_, x, w) = g.cells.iter().find(|c| matches!(c.0, Cell::Slot(j) if j == i))?;
        let (bx, by, size) = self.icon_box(&g, i, x, w);
        let (x, y, w, h) = if self.slots[i].e.fallback == Fallback::Window {
            picture_rect(self.slots[i].e.picture.as_deref(), bx, by, size)
        } else {
            let inset = size * (1.0 - ART) / 2.0;
            (bx + inset, by + inset, size * ART, size * ART)
        };
        Some((wr.x as f32 + x, wr.y as f32 + y, w, h))
    }

    /// The item now known as `old` is `new`: pinning or unpinning a running
    /// app changes its key, and it must not animate out and in again.
    pub fn rekey(&mut self, old: &str, new: &str) {
        if let Some(s) = self.slots.iter_mut().find(|s| s.e.key == old) {
            s.e.key = new.to_string();
        }
        for g in self.gaps.iter_mut().filter(|g| g.before.as_deref() == Some(old)) {
            g.before = Some(new.to_string());
        }
    }

    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
    }

    fn secs(&self, s: f32) -> f32 {
        if self.reduce_motion { 0.0 } else { s }
    }

    // -----------------------------------------------------------------------
    // Auto-hide

    /// Slides the Dock in or out; `animate` false jumps there.
    pub fn set_shown(&mut self, shown: bool, animate: bool) {
        let to = if shown { 1.0 } else { 0.0 };
        if animate && !self.reduce_motion {
            self.slide.to(to, HIDE_S, smoothstep);
        } else {
            self.slide.snap(to);
        }
    }

    /// Slid fully away: the host can take the window off the screen.
    pub fn hidden(&self) -> bool {
        self.slide.settled() && self.slide.value == 0.0
    }

    /// The bar's screen span at rest: (left, top, width).
    fn rest_bar(&self) -> (f32, f32, f32) {
        let wr = self.window_rect();
        let g = self.geo(wr.w as f32, wr.h as f32);
        let top = self.at.1 as f32 + self.screen_h - GAP_BOTTOM * self.scale - g.bg.3;
        (wr.x as f32 + g.bg.0, top.round(), g.bg.2)
    }

    /// The strip on the bottom screen edge that summons a hidden Dock.
    pub fn edge_strip(&self) -> WinRect {
        let (x, _, w) = self.rest_bar();
        let h = (2.0 * self.scale).round().max(1.0) as i32;
        WinRect { x: x.round() as i32, y: self.at.1 + self.screen_h as i32 - h, w: w.round() as i32, h }
    }

    /// The pointer is over the Dock window.
    pub fn pointer_inside(&self) -> bool {
        self.mouse.is_some()
    }

    /// A pointer here (screen px) keeps an auto-hidden Dock up.
    pub fn holds(&self, x: f32, y: f32) -> bool {
        let (bx, top, w) = self.rest_bar();
        x >= bx && x < bx + w && y >= top && y < self.at.1 as f32 + self.screen_h
    }

    // -----------------------------------------------------------------------
    // Dragging an app icon

    /// A button is held on an app icon or one is being carried: the host keeps
    /// the mouse captured while this is true.
    pub fn captures(&self) -> bool {
        self.press.is_some() || self.drag.is_some()
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Esc or lost capture: the icon goes back where it was.
    pub fn cancel_drag(&mut self) {
        self.press = None;
        self.pressed = None;
        if let Some(d) = self.drag.take()
            && let Some(i) = self.slots.iter().position(|s| s.e.key == d.key)
        {
            let origin = self.origin(i);
            self.mouse = None;
            self.settle(&d, origin);
            self.refresh_hover();
        }
    }

    /// Position of slot `i` among the other apps.
    fn origin(&self, i: usize) -> usize {
        self.slots[..i].iter().filter(|s| s.app()).count()
    }

    fn pinned_keys(&self) -> Vec<String> {
        self.slots.iter().filter(|s| s.app() && s.e.pinned).map(|s| s.e.key.clone()).collect()
    }

    /// Screen px of the carried icon box's top left corner.
    fn carried_at(&self, d: &Drag) -> (f32, f32) {
        let size = self.icon_pt() * self.scale;
        (d.cursor.0 - d.grab.0 * size, d.cursor.1 - d.grab.1 * size)
    }

    fn start_drag(&mut self, cursor: (f32, f32)) {
        let Some(p) = &self.press else { return };
        let Some(i) = self.slots.iter().position(|s| s.e.key == p.key && s.app()) else {
            self.press = None;
            return;
        };
        let d = Drag { key: p.key.clone(), cursor, grab: p.grab, remove: false };
        // The gap starts where the icon was, so nothing moves on pick-up.
        let before = self.slots[i + 1..].iter().find(|s| s.app()).map(|s| s.e.key.clone());
        self.slots[i].space.snap(0.0);
        self.slots[i].fly = None;
        self.gaps.retain(|g| g.before != before);
        self.gaps.push(Gap { before, w: Tween::new(1.0) });
        self.drag = Some(d);
        self.pressed = None;
        self.tip.snap(0.0);
        self.mag.to(0.0, self.secs(MAG_OUT_S), smoothstep);
    }

    /// Where the carried icon would land among the other apps, and whether
    /// letting go would remove it instead.
    fn destination(&self, d: &Drag) -> (usize, bool) {
        let Some(i) = self.slots.iter().position(|s| s.e.key == d.key) else { return (0, false) };
        let pinned = self.slots[i].e.pinned;
        let (_, bar_top, _) = self.rest_bar();
        let above = d.cursor.1 < bar_top - REMOVE_RISE * self.cfg.icon * self.scale;
        let origin = self.origin(i);
        if above {
            return (origin, pinned);
        }
        let others = || self.slots.iter().enumerate().filter(move |&(j, _)| j != i).map(|(_, s)| s);
        let apps = others().filter(|s| s.app()).count();
        let kept = others().filter(|s| s.app() && s.e.pinned).count();
        let stacks = others().filter(|s| s.e.section == Section::Stacks && !s.removing).count();
        let tile = self.icon_pt() * TILE * self.scale;
        let sep = if stacks > 0 { SEP_W * self.icon_pt() * ART * self.scale } else { 0.0 };
        // Against the resting layout with the gap in it, so the answer cannot
        // oscillate while the icons are still sliding.
        let total = (apps + 1 + stacks) as f32 * tile + sep;
        let x = d.cursor.0 - self.at.0 as f32 - (self.screen_w - total) / 2.0;
        let at = ((x / tile).floor().max(0.0) as usize).min(apps);
        match pinned {
            true => (at.min(kept), false),
            // A running app pins among the kept ones, else it goes back.
            false => (if at <= kept { at } else { origin }, false),
        }
    }

    fn gap_key(&self, carried: &str, at: usize) -> Option<String> {
        self.slots.iter().filter(|s| s.app() && s.e.key != carried).nth(at).map(|s| s.e.key.clone())
    }

    fn retarget(&mut self) {
        let Some(d) = &self.drag else { return };
        let (at, remove) = self.destination(d);
        let before = (!remove).then(|| self.gap_key(&d.key, at));
        if let Some(d) = &mut self.drag {
            d.remove = remove;
        }
        let Some(before) = before else {
            self.close_gaps();
            return;
        };
        let dur = self.secs(INSERT_S);
        if !self.gaps.iter().any(|g| g.before == before) {
            self.gaps.push(Gap { before: before.clone(), w: Tween::new(0.0) });
        }
        // Every gap restarts together on the same curve, which keeps the
        // Dock's width while the room moves from one place to another.
        let moved = self.gaps.iter().any(|g| g.before == before && g.w.target() != 1.0);
        for g in &mut self.gaps {
            let to = if g.before == before { 1.0 } else { 0.0 };
            if moved {
                g.w.snap(g.w.value);
            }
            g.w.to(to, dur, ease_out);
        }
    }

    fn close_gaps(&mut self) {
        let dur = self.secs(REMOVE_S);
        for g in &mut self.gaps {
            g.w.to(0.0, dur, smoothstep);
        }
    }

    /// Puts the carried icon down as app number `at`, flying there.
    fn settle(&mut self, d: &Drag, at: usize) {
        let Some(i) = self.slots.iter().position(|s| s.e.key == d.key) else { return };
        let from = self.carried_at(d);
        let before = self.gap_key(&d.key, at);
        let room = self.gaps.iter().position(|g| g.before == before).map_or(0.0, |g| self.gaps.remove(g).w.value);
        let mut slot = self.slots.remove(i);
        let dur = self.secs(INSERT_S);
        slot.space.snap(room);
        slot.space.to(1.0, dur, ease_out);
        let mut t = Tween::new(0.0);
        t.to(1.0, dur, ease_out);
        slot.fly = Some(Fly { from, t });
        let to = match &before {
            Some(k) => self.slots.iter().position(|s| &s.e.key == k),
            None => self.slots.iter().position(|s| s.e.section == Section::Stacks),
        };
        let to = to.unwrap_or(self.slots.len());
        self.slots.insert(to, slot);
        for g in &mut self.gaps {
            g.w.snap(g.w.value);
            g.w.to(0.0, dur, ease_out);
        }
        self.tip_slot = None;
    }

    fn drop_drag(&mut self, d: Drag) {
        let Some(i) = self.slots.iter().position(|s| s.e.key == d.key) else { return };
        let before = self.pinned_keys();
        let (at, remove) = self.destination(&d);
        if remove {
            let pos = self.carried_at(&d);
            let mut a = Tween::new(1.0);
            a.to(0.0, self.secs(REMOVE_S), smoothstep);
            let mut slot = self.slots.remove(i);
            self.poof = Some(Poof { img: slot.e.icon.clone(), pos, a });
            self.close_gaps();
            // Still running: it moves to the unpinned end and grows back there.
            if slot.e.running {
                slot.e.pinned = false;
                slot.space.snap(0.0);
                slot.space.to(1.0, self.secs(INSERT_S), ease_out);
                let end = self.slots.iter().position(|s| s.e.section == Section::Stacks).unwrap_or(self.slots.len());
                self.slots.insert(end, slot);
            }
            self.tip_slot = None;
        } else {
            if at != self.origin(i) {
                // Only reachable for an unpinned app within the kept ones.
                self.slots[i].e.pinned = true;
            }
            self.settle(&d, at);
        }
        let after = self.pinned_keys();
        if after != before {
            self.events.push(DockEvent::Pins(after));
        }
    }

    // -----------------------------------------------------------------------
    // Files dragged over the Dock

    /// The item under window point `x, y`.
    pub fn item_at(&self, x: f32, y: f32) -> Option<String> {
        self.hit(x, y).map(|i| self.slots[i].e.key.clone())
    }

    /// Darkens and labels the item files would be dropped on.
    pub fn set_drop_target(&mut self, key: Option<&str>) {
        self.drop_key = key.map(String::from);
        self.refresh_hover();
    }

    /// Leaves the place of these tiles empty. True if that changed.
    pub fn set_away(&mut self, keys: Vec<String>) -> bool {
        let changed = self.away != keys;
        self.away = keys;
        changed
    }

    fn empty(&self, s: &Slot) -> bool {
        s.hollow || self.away.contains(&s.e.key)
    }

    // -----------------------------------------------------------------------
    // The window that carries a dragged icon

    /// The carried, landing or vanishing icon.
    fn ghost(&self) -> Option<Ghost<'_>> {
        if let Some(d) = &self.drag {
            let s = self.slots.iter().find(|s| s.e.key == d.key)?;
            return Some(Ghost { pos: self.carried_at(d), alpha: 1.0, img: s.e.icon.as_ref(), remove: d.remove });
        }
        if let Some(i) = self.slots.iter().position(|s| s.fly.is_some()) {
            let fly = self.slots[i].fly.as_ref()?;
            let wr = self.window_rect();
            let g = self.geo(wr.w as f32, wr.h as f32);
            let (_, x, w) = g.cells.iter().find(|c| matches!(c.0, Cell::Slot(j) if j == i))?;
            let to = (wr.x as f32 + x + (w - g.icon0) / 2.0, wr.y as f32 + g.icon_bottom - g.icon0);
            let u = fly.t.value;
            let pos = (fly.from.0 + (to.0 - fly.from.0) * u, fly.from.1 + (to.1 - fly.from.1) * u);
            return Some(Ghost { pos, alpha: 1.0, img: self.slots[i].e.icon.as_ref(), remove: false });
        }
        let p = self.poof.as_ref()?;
        Some(Ghost { pos: p.pos, alpha: p.a.value, img: p.img.as_ref(), remove: false })
    }

    pub fn ghost_rect(&self) -> Option<WinRect> {
        let (x, y) = self.ghost()?.pos;
        let s = self.scale;
        let size = self.icon_pt() * s;
        let w = (GHOST_W * s).max(size * 1.4).ceil();
        let top = (TIP_SPACE * s).ceil();
        Some(WinRect {
            x: (x + size / 2.0 - w / 2.0).round() as i32,
            y: (y - top).round() as i32,
            w: w as i32,
            h: (top + size * 1.15).ceil() as i32,
        })
    }

    pub fn draw_ghost(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let (Some(wr), Some(Ghost { pos: (x, y), alpha, img, remove })) = (self.ghost_rect(), self.ghost()) else { return };
        let s = self.scale;
        let size = self.icon_pt() * s;
        let (ix, iy) = (x - wr.x as f32, y - wr.y as f32);
        match img {
            Some(img) => img.draw(pm, ix, iy, size, alpha, false),
            None => glyphs::app_tile(pm, ix, iy, size),
        }
        if remove {
            let tile_top = iy + size * (1.0 - ART) / 2.0;
            self.bubble(pm, ctx, ctx.strings.remove, ix + size / 2.0, tile_top, 1.0, |sx, sy| {
                ctx.vibrancy.as_ref().map(|v| v.sample_frost((wr.x - self.at.0) as f32 + sx, (wr.y - self.at.1) as f32 + sy))
            });
        }
    }

    /// The label capsule whose pointer ends just above `anchor`; `behind` is
    /// the blurred colour of what is under a window point.
    #[allow(clippy::too_many_arguments)]
    fn bubble(&self, pm: &mut Pixmap, ctx: &Ctx, text: &str, cx: f32, anchor: f32, a: f32, behind: impl Fn(f32, f32) -> Option<[f32; 3]>) {
        let s = self.scale;
        let th = ctx.theme;
        let ww = pm.width() as f32;
        let fs = 13.0 * s;
        let label = ctx.text.ellipsize(text, fs, Weight::Regular, (280.0 * s).min(ww - 28.0 * s));
        let tw = ctx.text.measure(&label, fs, Weight::Regular);
        let (pw, ph) = ((tw + 24.0 * s).round(), (23.0 * s).round());
        let (tip_w, tip_h) = (11.0 * s, 5.5 * s);
        let px = (cx - pw / 2.0).clamp(2.0, (ww - pw - 2.0).max(2.0)).round();
        let py = (anchor - 9.0 * s - tip_h - ph + (1.0 - a) * LABEL_RISE * s).round();
        if let Some(path) = glyphs::bubble(px, py, pw, ph, cx, tip_w, tip_h) {
            // Dark glass: the blurred backdrop at about 0.45; light glass: about 67% white.
            let tone = |c: [f32; 3]| {
                let f = |v: f32| if th.dark { v * 0.45 } else { v + (255.0 - v) * 0.67 };
                tiny_skia::Color::from_rgba8(f(c[0]) as u8, f(c[1]) as u8, f(c[2]) as u8, 255)
            };
            let my = py + ph / 2.0;
            let samples: Option<Vec<tiny_skia::Color>> =
                [px + ph / 2.0, px + pw / 2.0, px + pw - ph / 2.0].iter().map(|&sx| behind(sx, my).map(tone)).collect();
            match samples.and_then(|c| {
                tiny_skia::LinearGradient::new(
                    tiny_skia::Point::from_xy(px + ph / 2.0, my),
                    tiny_skia::Point::from_xy(px + pw - ph / 2.0, my),
                    c.iter().enumerate().map(|(k, c)| tiny_skia::GradientStop::new(k as f32 * 0.5, gfx::fade(*c, a))).collect(),
                    tiny_skia::SpreadMode::Pad,
                    tiny_skia::Transform::identity(),
                )
            }) {
                Some(sh) => gfx::fill_shader(pm, &path, sh),
                None => gfx::fill(pm, &path, gfx::fade(th.tooltip(), a)),
            }
            let rim = if th.dark { rgba(255, 255, 255, 0.16) } else { rgba(255, 255, 255, 0.5) };
            gfx::stroke(pm, &path, gfx::fade(rim, a), (0.5 * s).max(1.0));
        }
        let base = py + ph / 2.0 + ctx.text.cap_height(fs) / 2.0;
        ctx.text.draw(pm, &label, px + (pw - tw) / 2.0, base, fs, Weight::Regular, gfx::fade(th.label(), a), None);
    }

    /// Screen y of the bar's top edge.
    pub fn bar_top(&self) -> f32 {
        let wr = self.window_rect();
        wr.y as f32 + self.geo(wr.w as f32, wr.h as f32).bg.1
    }

    /// What is behind the dock window right now, window-sized.
    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(glass::Backdrop::new(behind));
    }

    /// Back to the wallpaper material: the picture is of another display.
    pub fn clear_backdrop(&mut self) {
        self.backdrop = None;
    }

    /// While a Dock menu is open the zoom holds; it collapses when the menu
    /// closes with the pointer outside.
    pub fn set_menu_open(&mut self, open: bool) {
        self.menu_open = open;
        if open {
            self.tip.to(0.0, LABEL_OUT_S, |u| u);
        } else if self.mouse.is_none() {
            self.mag.to(0.0, MAG_OUT_S, smoothstep);
        }
    }

    pub fn animating(&self) -> bool {
        self.tracking()
            || !self.fit.settled()
            || !self.mag.settled()
            || !self.tip.settled()
            || !self.slide.settled()
            || self.poof.is_some()
            || self.gaps.iter().any(|g| !g.w.settled())
            || self.slots.iter().any(|s| !s.appear.settled() || !s.space.settled() || s.fly.is_some() || s.bounce.is_some())
    }

    fn tracking(&self) -> bool {
        self.cfg.magnify && self.mouse.is_some_and(|(x, _)| self.last_mx != x)
    }

    pub fn update(&mut self, dt: f32) {
        if let Some((x, _)) = self.mouse && self.tracking() {
            // Smooth the centre of magnification only, never pointer events.
            // A 12 ms time constant suppresses input jitter at any refresh rate.
            self.last_mx += (x - self.last_mx) * (1.0 - (-dt.max(0.0) / 0.012).exp());
            if (x - self.last_mx).abs() <= 0.15 * self.scale {
                self.last_mx = x;
            }
        }
        self.fit.step(dt);
        self.mag.step(dt);
        self.tip.step(dt);
        self.slide.step(dt);
        if let Some(p) = &mut self.poof {
            p.a.step(dt);
            if p.a.settled() {
                self.poof = None;
            }
        }
        for g in &mut self.gaps {
            g.w.step(dt);
        }
        self.gaps.retain(|g| !(g.w.settled() && g.w.value == 0.0));
        for s in &mut self.slots {
            s.appear.step(dt);
            s.space.step(dt);
            if let Some(f) = &mut s.fly {
                f.t.step(dt);
                if f.t.settled() {
                    s.fly = None;
                }
            }
            if let Some(t) = s.bounce {
                let t2 = t + dt.max(0.0);
                s.bounce = (t2 < BOUNCE_PERIOD).then_some(t2);
            }
        }
        if self.slots.iter().any(|s| s.removing && s.appear.settled()) {
            let keys = self.state_keys();
            // A gap in front of a leaving slot moves to the next one that stays.
            for g in &mut self.gaps {
                if let Some(i) = self.slots.iter().position(|s| Some(&s.e.key) == g.before.as_ref())
                    && self.slots[i].removing
                    && self.slots[i].appear.settled()
                {
                    g.before = self.slots[i + 1..].iter().find(|s| s.app()).map(|s| s.e.key.clone());
                }
            }
            self.slots.retain(|s| !(s.removing && s.appear.settled()));
            self.restore_keys(keys);
        }
        self.refresh_hover();
    }

    fn geo(&self, win_w: f32, win_h: f32) -> Geo {
        self.geo_at(win_w, win_h, false)
    }

    fn geo_at(&self, win_w: f32, win_h: f32, rest: bool) -> Geo {
        let s = self.scale;
        let now = |t: &Tween| if rest { t.target() } else { t.value };
        let icon_pt = self.cfg.icon * now(&self.fit);
        let icon0 = icon_pt * s;
        let tile0 = icon0 * TILE;
        let mut cells = Vec::with_capacity(self.slots.len() + 1);
        let has_apps = self.slots.iter().any(|x| x.e.section == Section::Apps);
        let mut sep_done = false;
        // Every gap goes right before its slot; the ones at the end of the apps
        // go before the separator.
        let gap_cells = |cells: &mut Vec<(Cell, f32, f32)>, before: Option<&str>| {
            for (k, gap) in self.gaps.iter().enumerate() {
                if gap.before.as_deref() == before {
                    cells.push((Cell::Gap(k), 0.0, tile0 * now(&gap.w).max(0.0)));
                }
            }
        };
        let mut end_done = false;
        for (i, sl) in self.slots.iter().enumerate() {
            if sl.e.section == Section::Stacks && !end_done {
                gap_cells(&mut cells, None);
                end_done = true;
            }
            if sl.e.section == Section::Stacks && !sep_done && has_apps {
                cells.push((Cell::Separator, 0.0, SEP_W * icon0 * ART));
                sep_done = true;
            }
            gap_cells(&mut cells, Some(&sl.e.key));
            cells.push((Cell::Slot(i), 0.0, tile0 * now(&sl.appear).max(0.0) * now(&sl.space)));
        }
        if !end_done {
            gap_cells(&mut cells, None);
        }
        let total0: f32 = cells.iter().map(|c| c.2).sum();
        let start0 = (win_w - total0) / 2.0;
        let amount = if self.cfg.magnify && !rest { self.mag.value.clamp(0.0, 1.0) } else { 0.0 };
        let maxf = (self.cfg.magnified / icon_pt).max(1.0);
        let mx = self.last_mx;
        // The gap between icon boxes keeps its width; boxes and the separator scale.
        let gap0 = tile0 - icon0;
        let mut cum0 = start0;
        let mut total = 0.0;
        for (c, _, width) in &mut cells {
            let w0 = *width;
            if amount > 0.0 {
                let f = 1.0 + (maxf - 1.0) * amount * bell((mx - (cum0 + w0 / 2.0)) / tile0);
                *width = match c {
                    Cell::Slot(i) => {
                        let a = self.slots[*i].appear.value.max(0.0) * self.slots[*i].space.value;
                        (tile0 - gap0) * a * f + gap0 * a
                    }
                    Cell::Gap(k) => {
                        let a = self.gaps[*k].w.value.max(0.0);
                        (tile0 - gap0) * a * f + gap0 * a
                    }
                    Cell::Separator => w0 * f,
                };
            }
            cum0 += w0;
            total += *width;
        }
        // Centred on the screen whatever the cursor does (measured).
        let start = (win_w - total) / 2.0;
        let mut x = start;
        for (_, left, width) in &mut cells {
            *left = x;
            x += *width;
        }
        let v = icon0 * ART;
        let bh = v * BAR;
        let side = SIDE * v;
        // Whole pixels, so the hairline rim stays one crisp device pixel.
        let (x0, x1) = ((start - side).round(), (start + total + side).round());
        let bh = bh.round();
        // Auto-hide moves the bar and everything on it below the screen edge.
        let sunk = ((1.0 - self.slide.value) * (bh + GAP_BOTTOM * s)).round();
        let bg = (x0, (win_h - GAP_BOTTOM * s - bh).round() + sunk, x1 - x0, bh);
        // The box bottom: the tile is centred in the bar, the box adds the canvas margin.
        let icon_bottom = bg.1 + bh / 2.0 + icon0 / 2.0;
        Geo { rest, cells, bg, icon_bottom, icon0 }
    }

    fn icon_box(&self, g: &Geo, slot: usize, x: f32, w: f32) -> (f32, f32, f32) {
        let sl = &self.slots[slot];
        let now = |t: &Tween| if g.rest { t.target() } else { t.value };
        let a = now(&sl.appear).clamp(0.0, 1.0) * now(&sl.space).clamp(0.0, 1.0);
        // The cell is the box plus a gap that never scales (see geo).
        let size = (w - g.icon0 * (TILE - 1.0) * a).max(0.0);
        let lift = sl.bounce.map(launch_bounce).unwrap_or(0.0) * g.icon0 * ART * HOP;
        (x + (w - size) / 2.0, g.icon_bottom - size - lift, size)
    }

    /// The slot under window point `x, y`.
    fn hit(&self, mx: f32, my: f32) -> Option<usize> {
        let wr = self.window_rect();
        let g = self.geo(wr.w as f32, wr.h as f32);
        let mut hit = None;
        for (c, x, w) in &g.cells {
            if let Cell::Slot(i) = c
                && mx >= *x
                && mx < x + w
                && !self.slots[*i].removing
            {
                let (_, iy, _) = self.icon_box(&g, *i, *x, *w);
                if my >= iy.min(g.bg.1) - 2.0 * self.scale {
                    hit = Some(*i);
                }
            }
        }
        hit
    }

    fn refresh_hover(&mut self) {
        let drop = self.drop_key.as_deref().and_then(|k| self.slots.iter().position(|s| s.e.key == k));
        self.hover = match self.mouse {
            _ if self.drag.is_some() => None,
            Some((mx, my)) => self.hit(mx, my),
            None => None,
        };
        if let Some(h) = drop.or(self.hover)
            && !self.menu_open
        {
            self.tip_slot = Some(h);
            self.tip.to(1.0, LABEL_IN_S, ease_out);
        } else {
            self.tip.to(0.0, LABEL_OUT_S, |u| u);
        }
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        let wr = self.window_rect();
        let cursor = (wr.x as f32 + x, wr.y as f32 + y);
        if self.drag.is_none()
            && let Some(p) = &self.press
            && (x - p.at.0).hypot(y - p.at.1) > DRAG_START * self.scale
        {
            self.start_drag(cursor);
        }
        if let Some(d) = &mut self.drag {
            d.cursor = cursor;
            self.retarget();
            return;
        }
        if self.mouse.is_none() || !self.cfg.magnify {
            self.last_mx = x;
        }
        self.mouse = Some((x, y));
        self.mag.to(1.0, MAG_IN_S, smoothstep);
        self.refresh_hover();
    }

    pub fn mouse_leave(&mut self) {
        self.mouse = None;
        if !self.menu_open {
            self.mag.to(0.0, MAG_OUT_S, smoothstep);
        }
        self.pressed = None;
        self.refresh_hover();
    }

    pub fn mouse_down(&mut self, x: f32, y: f32) {
        self.press = None;
        self.mouse_move(x, y);
        self.pressed = self.hover;
        let Some(i) = self.pressed.filter(|&i| self.slots[i].app()) else { return };
        let wr = self.window_rect();
        let g = self.geo(wr.w as f32, wr.h as f32);
        if let Some((_, cx, cw)) = g.cells.iter().find(|c| matches!(c.0, Cell::Slot(j) if j == i)) {
            let (ix, iy, size) = self.icon_box(&g, i, *cx, *cw);
            let grab = |p: f32, o: f32| if size > 0.0 { ((p - o) / size).clamp(0.0, 1.0) } else { 0.5 };
            self.press = Some(Press { key: self.slots[i].e.key.clone(), at: (x, y), grab: (grab(x, ix), grab(y, iy)) });
        }
    }

    /// The item the button is down on.
    pub fn pressed_key(&self) -> Option<&str> {
        self.pressed.and_then(|i| self.slots.get(i)).map(|s| s.e.key.as_str())
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) {
        self.mouse_move(x, y);
        self.press = None;
        if let Some(d) = self.drag.take() {
            self.pressed = None;
            // The pointer may be far outside the window by now.
            self.mouse = None;
            self.drop_drag(d);
            self.refresh_hover();
            return;
        }
        if let (Some(p), Some(h)) = (self.pressed, self.hover)
            && p == h
        {
            self.events.push(DockEvent::Click(self.slots[p].e.key.clone()));
        }
        self.pressed = None;
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        if self.drag.is_some() {
            return;
        }
        self.mouse_move(x, y);
        let wr = self.window_rect();
        let g = self.geo(wr.w as f32, wr.h as f32);
        let reach = 6.0 * self.scale;
        if let Some((_, sx, sw)) = g.cells.iter().find(|c| matches!(c.0, Cell::Separator))
            && (x - (sx + sw / 2.0)).abs() <= reach.max(sw / 2.0)
            && y >= g.bg.1
        {
            self.events.push(DockEvent::SeparatorMenu { x: sx + sw / 2.0, y: g.bg.1 });
            return;
        }
        if let Some(h) = self.hover {
            let wr = self.window_rect();
            let g = self.geo(wr.w as f32, wr.h as f32);
            if let Some((_, cx, cw)) = g.cells.iter().find(|c| matches!(c.0, Cell::Slot(i) if i == h)) {
                let (ix, iy, size) = self.icon_box(&g, h, *cx, *cw);
                self.events.push(DockEvent::Menu { key: self.slots[h].e.key.clone(), x: ix + size / 2.0, y: iy });
            }
        }
    }

    /// The drawn Downloads folder and Trash for this appearance.
    fn stack_images(&self, dark: bool) -> Option<(Rc<Image>, Rc<Image>)> {
        let mut cache = self.stacks.borrow_mut();
        if cache.as_ref().is_none_or(|(d, _, _)| *d != dark) {
            let n = 256.0;
            let mut folder = Pixmap::new(n as u32, n as u32)?;
            glyphs::stack_folder(&mut folder, 0.0, 0.0, n);
            let mut trash = Pixmap::new(n as u32, n as u32)?;
            glyphs::stack_trash(&mut trash, 0.0, 0.0, n, dark);
            *cache = Some((dark, Rc::new(Image::with_shadow(folder)), Rc::new(Image::new(trash))));
        }
        cache.as_ref().map(|(_, f, t)| (f.clone(), t.clone()))
    }

    /// Blurred colour of what is behind window point `x, y`.
    fn behind(&self, ctx: &Ctx, wr: WinRect, x: f32, y: f32) -> Option<[f32; 3]> {
        match (&self.backdrop, &ctx.vibrancy) {
            (Some(b), _) => Some(b.vib.sample_frost(x, y)),
            (None, Some(v)) => Some(v.sample_frost(wr.x as f32 + x, wr.y as f32 + y)),
            (None, None) => None,
        }
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let wr = self.local_rect();
        let (ww, wh) = (pm.width() as f32, pm.height() as f32);
        let g = self.geo(ww, wh);
        let s = self.scale;
        let th = ctx.theme;
        let (bx, by, bw, bh) = g.bg;
        if bw <= 1.0 {
            return;
        }
        let v0 = g.icon0 * ART;

        // Nearly transparent pixels still take mouse input on a layered window:
        // they keep the hover alive in the gaps between magnified icons and on
        // the bottom screen edge, where alpha 0 would fall through.
        let mut top = by;
        for (c, x, w) in &g.cells {
            if let Cell::Slot(i) = c {
                top = top.min(self.icon_box(&g, *i, *x, *w).1);
            }
        }
        if self.mouse.is_none() {
            top = by;
        }
        gfx::put_rect(pm, bx, top, bw + 1.0, wh - top.floor(), [0, 0, 0, 1]);

        // No shadow: macOS 26 draws none under the dock.
        let shape = glass::Shape { x: bx, y: by, w: bw, h: bh, r: bh * RADIUS };
        match (&self.backdrop, &ctx.vibrancy) {
            (Some(b), _) => self.slab.borrow_mut().draw(pm, &b.vib, (0.0, 0.0), shape, th.dark, s),
            (None, Some(v)) => self.slab.borrow_mut().draw(pm, v, (wr.x as f32, wr.y as f32), shape, th.dark, s),
            (None, None) => {
                if let Some(path) = gfx::squircle(bx, by, bw, bh, shape.r) {
                    gfx::fill(pm, &path, th.dock_fallback());
                }
            }
        }

        for (c, x, w) in &g.cells {
            match c {
                Cell::Gap(_) => {}
                Cell::Separator => {
                    let h = SEP_H * v0;
                    let lw = s.round().max(1.0);
                    // Lighter than the glass in dark mode, darker in light mode,
                    // by a fixed step rather than a tint (measured).
                    add_rect(pm, (x + w / 2.0 - lw / 2.0).round(), (by + (bh - h) / 2.0).round(), lw, h.round(), if th.dark { 66.0 } else { -57.0 });
                }
                Cell::Slot(i) => {
                    let sl = &self.slots[*i];
                    let (ix, iy, size) = self.icon_box(&g, *i, *x, *w);
                    // A landing icon is drawn by the carrying window.
                    if size < 1.0 || sl.fly.is_some() || self.empty(sl) {
                        continue;
                    }
                    let alpha = sl.appear.value.clamp(0.0, 1.0);
                    let darken = (self.pressed == Some(*i) && self.hover == Some(*i))
                        || self.drop_key.as_deref() == Some(sl.e.key.as_str());
                    let stack = match sl.e.fallback {
                        Fallback::Folder | Fallback::Trash if sl.e.icon.is_none() => self.stack_images(th.dark),
                        _ => None,
                    };
                    match (&sl.e.icon, stack, sl.e.fallback) {
                        (_, _, Fallback::Window) => {
                            window_tile(pm, &sl.e, ix, iy, size, alpha, darken, th.dark, s);
                        }
                        (Some(img), _, _) => img.draw(pm, ix, iy, size, alpha, darken),
                        (None, Some((folder, _)), Fallback::Folder) => folder.draw(pm, ix, iy, size, alpha, darken),
                        (None, Some((_, trash)), Fallback::Trash) => trash.draw(pm, ix, iy, size, alpha, darken),
                        _ => glyphs::app_tile(pm, ix, iy, size),
                    }
                    if sl.e.running && alpha > 0.5 && sl.fly.is_none() {
                        let cx = ix + size / 2.0;
                        // Under the visible tile at rest, not under the icon's canvas margin.
                        let art_bottom = iy + size - size * (1.0 - ART) / 2.0;
                        let cy = art_bottom.max(g.icon_bottom - g.icon0 * (1.0 - ART) / 2.0) + DOT_BELOW * v0;
                        if let Some(p) = gfx::circle(cx, cy, 2.0 * s) {
                            let dot = if th.dark { rgba(255, 255, 255, 0.88) } else { rgba(0, 0, 0, 0.88) };
                            gfx::fill(pm, &p, gfx::fade(dot, alpha));
                        }
                    }
                }
            }
        }

        // Label above the hovered icon: a glass capsule with a pointer.
        if let Some(t) = self.tip_slot
            && self.tip.value > 0.01
            && t < self.slots.len()
            && !self.empty(&self.slots[t])
            && let Some((_, x, w)) = g.cells.iter().find(|c| matches!(c.0, Cell::Slot(i) if i == t))
        {
            let (ix, iy, size) = self.icon_box(&g, t, *x, *w);
            // The label rides the launch hop with its icon (measured).
            let lift = g.icon_bottom - size - iy;
            let a = self.tip.value.clamp(0.0, 1.0);
            // The bar's top, or the tile's when magnification lifts it out of the bar.
            let rest_top = g.icon_bottom - size + size * (1.0 - ART) / 2.0;
            let anchor = by.min(rest_top - v0 * (BAR - 1.0) / 2.0) - lift;
            self.bubble(pm, ctx, &self.slots[t].e.label, ix + size / 2.0, anchor, a, |sx, sy| self.behind(ctx, wr, sx, sy));
        }
    }
}

/// Where a minimized window's picture sits in the icon box at `ix, iy`,
/// keeping its proportions; without one, a plain 16:10 window.
fn picture_rect(picture: Option<&Image>, ix: f32, iy: f32, size: f32) -> (f32, f32, f32, f32) {
    let v = size * ART;
    let (w, h) = picture.map_or((16.0, 10.0), |p| (p.width() as f32, p.base().height() as f32));
    let k = (PIC_W * v / w).min(PIC_H * v / h);
    let (w, h) = (w * k, h * k);
    (ix + (size - w) / 2.0, iy + (size - h) / 2.0, w, h)
}

#[allow(clippy::too_many_arguments)]
fn window_tile(pm: &mut Pixmap, e: &DockEntry, ix: f32, iy: f32, size: f32, alpha: f32, darken: bool, dark: bool, scale: f32) {
    let (x, y, w, h) = picture_rect(e.picture.as_deref(), ix, iy, size);
    // Whole pixels keep the hairline and the picture's edges crisp.
    let (x, y, w, h) = (x.round(), y.round(), w.round().max(1.0), h.round().max(1.0));
    let v = size * ART;
    let Some(path) = gfx::squircle(x, y, w, h, (v * 0.035).max(scale)) else { return };
    match &e.picture {
        Some(p) => {
            let lvl = p.level(w.max(h), darken);
            let t = tiny_skia::Transform::from_row(w / lvl.width() as f32, 0.0, 0.0, h / lvl.height() as f32, x, y);
            let shader = tiny_skia::Pattern::new(lvl.as_ref(), tiny_skia::SpreadMode::Pad, tiny_skia::FilterQuality::Bilinear, alpha, t);
            gfx::fill_shader(pm, &path, shader);
        }
        None => {
            let dim = if darken { 0.6 } else { 1.0 };
            let tone = |v: f32| (v * dim) as u8;
            let (body, strip) = if dark { (58.0, 74.0) } else { (248.0, 224.0) };
            gfx::fill(pm, &path, rgba(tone(body), tone(body), tone(body), alpha));
            gfx::fill_rect(pm, x + scale, y + scale, w - 2.0 * scale, (h * 0.17).round(), rgba(tone(strip), tone(strip), tone(strip), alpha));
        }
    }
    let rim = if dark { rgba(255, 255, 255, 0.2) } else { rgba(0, 0, 0, 0.16) };
    gfx::stroke(pm, &path, gfx::fade(rim, alpha), scale.round().max(1.0));
    let icon = |pm: &mut Pixmap, x: f32, y: f32, side: f32| match &e.icon {
        Some(img) => img.draw(pm, x, y, side, alpha, darken),
        None => glyphs::app_tile(pm, x, y, side),
    };
    if e.picture.is_some() {
        let (art, boxed) = (BADGE * v, BADGE * v / ART);
        let margin = (boxed - art) / 2.0;
        let right = x + w - BADGE_INSET * v;
        let bottom = iy + size / 2.0 + v / 2.0 + BADGE_DROP * v;
        icon(pm, right - art - margin, bottom - art - margin, boxed);
    } else {
        // The icon itself says whose window it is.
        let boxed = h * 0.82;
        icon(pm, x + (w - boxed) / 2.0, y + h * 0.56 - boxed / 2.0, boxed);
    }
}

/// Adds `delta` (0..255 steps, negative darkens) to the colour of an opaque
/// region of a premultiplied pixmap, keeping its alpha.
fn add_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, delta: f32) {
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let (x0, x1) = ((x as i32).clamp(0, pw), ((x + w) as i32).clamp(0, pw));
    let (y0, y1) = ((y as i32).clamp(0, ph), ((y + h) as i32).clamp(0, ph));
    let stride = pw as usize * 4;
    let data = pm.data_mut();
    for yy in y0..y1 {
        for xx in x0..x1 {
            let o = yy as usize * stride + xx as usize * 4;
            let a = data[o + 3] as f32;
            for k in 0..3 {
                data[o + k] = (data[o + k] as f32 + delta * a / 255.0).clamp(0.0, a).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str) -> DockEntry {
        DockEntry { key: key.into(), label: key.into(), icon: None, picture: None, running: false, section: Section::Apps, fallback: Fallback::App, pinned: true }
    }

    fn icon_y(d: &Dock, key: &str) -> f32 {
        let wr = d.window_rect();
        let g = d.geo(wr.w as f32, wr.h as f32);
        let i = d.slots.iter().position(|s| s.e.key == key).unwrap();
        let (_, x, w) = g.cells.iter().find(|c| matches!(c.0, Cell::Slot(j) if j == i)).copied().unwrap();
        d.icon_box(&g, i, x, w).1
    }

    #[test]
    fn one_fast_hop_without_restarting_or_waiting_for_a_window() {
        let mut d = Dock::new(DockConfig::default());
        d.set_entries(vec![entry("a"), entry("b")]);
        let rest = icon_y(&d, "b");
        d.bounce("b");
        for _ in 0..10 {
            d.update(1.0 / 120.0);
        }
        assert!(icon_y(&d, "b") < rest - 6.0);
        let age = d.slots[1].bounce;
        d.bounce("b");
        assert_eq!(d.slots[1].bounce, age);
        for _ in 0..16 {
            d.update(1.0 / 120.0);
        }
        assert_eq!(icon_y(&d, "b"), rest);
        assert!(d.slots[1].bounce.is_none() && !d.animating());
    }

    #[test]
    fn magnification_follows_the_measured_profile_and_timing() {
        let mut d = Dock::new(DockConfig { magnify: true, icon: 52.0, magnified: 104.0 });
        d.set_entries((0..8).map(|i| entry(&i.to_string())).collect());
        let wr = d.window_rect();
        let (ww, wh) = (wr.w as f32, wr.h as f32);
        let g0 = d.geo(ww, wh);
        let (_, x, w) = g0.cells[3];
        d.mouse_move(x + w / 2.0, wh - 20.0);
        // Fully on after 0.08 s.
        for _ in 0..10 {
            d.update(1.0 / 120.0);
        }
        assert_eq!(d.mag.value, 1.0);
        let g1 = d.geo(ww, wh);
        let box_of = |g: &Geo, i: usize| g.cells[i].2 - (g0.cells[i].2 - d.cfg.icon);
        // Box scale at 0, 1, 2 slots: 2, 1.87, 1.5 (cos(pi d / 6)).
        for (i, want) in [(3, 2.0), (2, 1.866), (4, 1.866), (1, 1.5), (5, 1.5), (7, 1.0)] {
            let got = box_of(&g1, i) / d.cfg.icon;
            assert!((got - want).abs() < 0.01, "slot {i}: {got} vs {want}");
        }
        // Centred on the window whatever the cursor does, and inside it.
        let (first, last) = (g1.cells[0], g1.cells[g1.cells.len() - 1]);
        assert!(((first.1 + last.1 + last.2) / 2.0 - ww / 2.0).abs() < 0.5);
        assert!(g1.bg.0 >= 0.0 && g1.bg.0 + g1.bg.2 <= ww);
        // Collapses in 0.17 s: half way at 85 ms.
        d.mouse_leave();
        let mut t = 0.0;
        while t < 0.085 - 1e-4 {
            d.update(1.0 / 200.0);
            t += 1.0 / 200.0;
        }
        assert!((d.mag.value - 0.5).abs() < 0.03, "{}", d.mag.value);
        for _ in 0..240 {
            d.update(1.0 / 120.0);
        }
        assert!(d.tip.value < 0.01 && !d.animating());
    }

    #[test]
    fn magnification_tracks_a_new_target_and_stops_rendering() {
        let mut d = Dock::new(DockConfig { magnify: true, icon: 52.0, magnified: 104.0 });
        d.mouse_move(100.0, 20.0);
        d.mouse_move(300.0, 20.0);
        d.update(1.0 / 120.0);
        assert!(d.last_mx > 100.0 && d.last_mx < 300.0 && d.tracking());
        for _ in 0..60 {
            d.update(1.0 / 120.0);
        }
        assert!(!d.animating());
        assert_eq!(d.last_mx, 300.0);
        d.mouse_leave();
        d.mouse_move(500.0, 20.0);
        assert_eq!(d.last_mx, 500.0);
    }

    #[test]
    fn bar_follows_the_measured_proportions() {
        let mut d = Dock::new(DockConfig::default());
        d.set_entries(vec![entry("a"), entry("b"), entry("c")]);
        let wr = d.window_rect();
        let g = d.geo(wr.w as f32, wr.h as f32);
        let v = d.cfg.icon * ART;
        let (bx, by, _, bh) = g.bg;
        // The bar is snapped to whole pixels.
        assert!((bh - v * BAR).abs() <= 0.5);
        assert!((wr.h as f32 - (by + bh) - GAP_BOTTOM).abs() <= 0.5);
        let (_, x0, w0) = g.cells[0];
        let (_, x1, _) = g.cells[1];
        assert!(((x1 - x0) / v - 1.31).abs() < 1e-3, "pitch");
        // End padding equals the gap between tiles.
        let first_tile = x0 + (w0 - v) / 2.0;
        assert!(((first_tile - bx) - 0.31 * v).abs() <= 0.5);
        // The tile is centred in the bar.
        let tile_top = g.icon_bottom - g.icon0 + g.icon0 * (1.0 - ART) / 2.0;
        assert!(((tile_top - by) - (by + bh - (tile_top + v))).abs() < 1e-3);
        assert!((g.bg.0.fract(), by.fract(), bh.fract()) == (0.0, 0.0, 0.0));
    }

    #[test]
    fn new_item_slides_in_over_about_0_4_s_without_overshoot() {
        let mut d = Dock::new(DockConfig::default());
        d.set_entries(vec![entry("a")]);
        d.set_entries(vec![entry("a"), entry("b")]);
        let (mut t, mut peak, mut at95) = (0.0f32, 0.0f32, None);
        while d.animating() && t < 2.0 {
            d.update(1.0 / 120.0);
            t += 1.0 / 120.0;
            let v = d.slots[1].appear.value;
            peak = peak.max(v);
            if v >= 0.95 && at95.is_none() {
                at95 = Some(t);
            }
        }
        assert!(peak <= 1.0 + 1e-4, "overshoot {peak}");
        // Ease-out over 0.4 s: most of the way early, settled at 0.4 s.
        let at95 = at95.unwrap();
        assert!((0.2..0.3).contains(&at95), "95% at {at95} s");
        assert!((t - 0.4).abs() < 0.02, "settled at {t} s");
    }

    #[test]
    fn icon_rect_is_the_tile_in_screen_px() {
        let mut d = Dock::new(DockConfig::default());
        d.set_screen(1920.0, 1080.0, 1.0);
        d.set_entries(vec![entry("a"), entry("b"), entry("c")]);
        let (ax, ay, aw, ah) = d.icon_rect("a").unwrap();
        let (bx, _, _, _) = d.icon_rect("b").unwrap();
        let v = d.cfg.icon * ART;
        assert!((aw - v).abs() < 1e-3 && (ah - v).abs() < 1e-3);
        assert!(((bx - ax) / v - 1.31).abs() < 1e-3);
        // Centred in the bar, which sits at the bottom of the screen.
        let top = d.bar_top();
        let bh = (v * BAR).round();
        assert!(((ay - top) - (top + bh - (ay + ah))).abs() < 1.0);
        assert!((1080.0 - (top + bh) - GAP_BOTTOM).abs() <= 1.0);
        assert!(d.icon_rect("zzz").is_none());
    }

    /// Pinned a, b, c, a running d and e, then Downloads and Trash.
    fn drag_dock() -> Dock {
        let mut d = Dock::new(DockConfig::default());
        d.set_screen(1920.0, 1080.0, 1.0);
        d.set_entries(drag_entries(&["a", "b", "c"], &["d", "e"]));
        d
    }

    fn drag_entries(pinned: &[&str], open: &[&str]) -> Vec<DockEntry> {
        let mut out: Vec<DockEntry> = pinned.iter().map(|k| entry(k)).collect();
        out.extend(open.iter().map(|k| DockEntry { pinned: false, running: true, ..entry(k) }));
        out.extend(["dl", "trash"].iter().map(|k| DockEntry { section: Section::Stacks, ..entry(k) }));
        out
    }

    /// Window point at the middle of `key`'s icon, at rest.
    fn mid(d: &Dock, key: &str) -> (f32, f32) {
        let wr = d.window_rect();
        let (x, y, w, h) = d.icon_rect(key).unwrap();
        (x + w / 2.0 - wr.x as f32, y + h / 2.0 - wr.y as f32)
    }

    fn drag(d: &mut Dock, key: &str, to: (f32, f32)) {
        let (x, y) = mid(d, key);
        d.mouse_down(x, y);
        d.mouse_move(x + 8.0, y);
        d.mouse_move(to.0, to.1);
    }

    fn settle(d: &mut Dock) {
        for _ in 0..240 {
            d.update(1.0 / 120.0);
        }
        assert!(!d.animating());
    }

    fn keys(d: &Dock) -> Vec<&str> {
        d.slots.iter().map(|s| s.e.key.as_str()).collect()
    }

    fn bar_width(d: &Dock) -> f32 {
        let wr = d.window_rect();
        d.geo(wr.w as f32, wr.h as f32).bg.2
    }

    #[test]
    fn five_points_of_travel_separate_a_click_from_a_drag() {
        let mut d = drag_dock();
        let (x, y) = mid(&d, "b");
        d.mouse_down(x, y);
        d.mouse_move(x + 3.0, y + 4.0);
        assert!(d.captures() && !d.dragging());
        d.mouse_up(x + 3.0, y + 4.0);
        assert_eq!(std::mem::take(&mut d.events), vec![DockEvent::Click("b".into())]);
        d.mouse_down(x, y);
        d.mouse_move(x + 6.0, y);
        assert!(d.dragging() && d.ghost_rect().is_some());
        // Back where it started it is still a drag, never a click.
        d.mouse_move(x, y);
        d.mouse_up(x, y);
        assert!(d.events.is_empty() && !d.captures());
        settle(&mut d);
        assert!(d.ghost_rect().is_none() && d.gaps.is_empty());
    }

    #[test]
    fn a_held_stack_is_never_carried() {
        let mut d = drag_dock();
        let (x, y) = mid(&d, "trash");
        d.mouse_down(x, y);
        d.mouse_move(x - 100.0, y);
        assert!(!d.captures() && !d.dragging());
    }

    #[test]
    fn reorder_both_ways_keeping_the_width() {
        let mut d = drag_dock();
        let width = bar_width(&d);
        let to = mid(&d, "c");
        drag(&mut d, "a", to);
        for _ in 0..12 {
            d.update(1.0 / 120.0);
            assert!((bar_width(&d) - width).abs() <= 1.0, "{} vs {width}", bar_width(&d));
        }
        d.mouse_up(to.0, to.1);
        assert_eq!(d.events, vec![DockEvent::Pins(vec!["b".into(), "c".into(), "a".into()])]);
        for _ in 0..60 {
            d.update(1.0 / 120.0);
            assert!((bar_width(&d) - width).abs() <= 1.0);
        }
        settle(&mut d);
        assert_eq!(keys(&d), ["b", "c", "a", "d", "e", "dl", "trash"]);
        d.events.clear();
        let to = mid(&d, "b");
        drag(&mut d, "a", to);
        d.mouse_up(to.0, to.1);
        assert_eq!(d.events, vec![DockEvent::Pins(vec!["a".into(), "b".into(), "c".into()])]);
        // A kept app cannot go past the kept ones, let alone the separator.
        settle(&mut d);
        let to = mid(&d, "trash");
        drag(&mut d, "a", to);
        d.mouse_up(to.0, to.1);
        settle(&mut d);
        assert_eq!(keys(&d), ["b", "c", "a", "d", "e", "dl", "trash"]);
    }

    #[test]
    fn a_running_app_pins_among_the_kept_ones() {
        let mut d = drag_dock();
        let to = mid(&d, "b");
        drag(&mut d, "e", to);
        d.mouse_up(to.0, to.1);
        assert_eq!(d.events, vec![DockEvent::Pins(vec!["a".into(), "e".into(), "b".into(), "c".into()])]);
        d.events.clear();
        // Past the other running apps it just goes back.
        settle(&mut d);
        let to = mid(&d, "trash");
        drag(&mut d, "d", to);
        d.mouse_up(to.0, to.1);
        assert!(d.events.is_empty());
        settle(&mut d);
        assert_eq!(keys(&d), ["a", "e", "b", "c", "d", "dl", "trash"]);
    }

    #[test]
    fn far_above_the_bar_removes_a_kept_icon() {
        let mut d = drag_dock();
        let width = bar_width(&d);
        let (x, y) = mid(&d, "b");
        let far = (x, y - 3.0 * d.cfg.icon);
        let near = y - d.cfg.icon;
        drag(&mut d, "b", (x, near));
        assert!(!d.drag.as_ref().unwrap().remove);
        d.mouse_move(far.0, far.1);
        assert!(d.drag.as_ref().unwrap().remove);
        settle_drag(&mut d);
        assert!(bar_width(&d) < width - d.cfg.icon / 2.0);
        d.mouse_up(far.0, far.1);
        assert_eq!(d.events, vec![DockEvent::Pins(vec!["a".into(), "c".into()])]);
        assert!(d.ghost_rect().is_some(), "it fades where it was let go");
        settle(&mut d);
        assert_eq!(keys(&d), ["a", "c", "d", "e", "dl", "trash"]);
    }

    fn settle_drag(d: &mut Dock) {
        for _ in 0..240 {
            d.update(1.0 / 120.0);
        }
    }

    #[test]
    fn an_unpinned_running_app_stays_until_quit() {
        let mut d = drag_dock();
        let mut list = drag_entries(&["a", "b", "c"], &["d", "e"]);
        list[1].running = true;
        d.set_entries(list);
        let (x, y) = mid(&d, "b");
        drag(&mut d, "b", (x, 0.0 - 200.0));
        d.mouse_up(x, y - 400.0);
        settle(&mut d);
        assert_eq!(keys(&d), ["a", "c", "d", "e", "b", "dl", "trash"]);
        assert!(!d.slots[4].e.pinned && d.icon_rect("b").is_some());
    }

    #[test]
    fn cancel_returns_the_icon() {
        let mut d = drag_dock();
        let to = mid(&d, "c");
        drag(&mut d, "a", to);
        settle_drag(&mut d);
        d.cancel_drag();
        assert!(!d.captures() && d.events.is_empty());
        settle(&mut d);
        assert_eq!(keys(&d), ["a", "b", "c", "d", "e", "dl", "trash"]);
        assert!(d.slots.iter().all(|s| s.space.value == 1.0) && d.gaps.is_empty());
        // The button that comes up afterwards does nothing.
        d.mouse_up(to.0, to.1);
        assert!(d.events.iter().all(|e| !matches!(e, DockEvent::Pins(_))));
    }

    #[test]
    fn entries_change_under_a_drag() {
        let mut d = drag_dock();
        let to = mid(&d, "a");
        drag(&mut d, "d", to);
        // A new app starts: the drag goes on.
        d.set_entries(drag_entries(&["a", "b", "c"], &["d", "e", "f"]));
        assert!(d.dragging());
        settle_drag(&mut d);
        // The carried app quits: the drag ends and nothing is pinned.
        d.set_entries(drag_entries(&["a", "b", "c"], &["e", "f"]));
        assert!(!d.dragging() && !d.captures());
        settle(&mut d);
        d.mouse_up(to.0, to.1);
        assert!(!d.events.iter().any(|e| matches!(e, DockEvent::Pins(_))));
        assert_eq!(keys(&d), ["a", "b", "c", "e", "f", "dl", "trash"]);
        assert!(d.gaps.is_empty());
    }

    #[test]
    fn a_new_key_keeps_the_icon_in_place() {
        let mut d = drag_dock();
        d.rekey("d", "D.exe");
        d.set_entries(drag_entries(&["a", "b", "c"], &["D.exe", "e"]));
        assert!(!d.animating() && d.slots.len() == 7);
    }

    #[test]
    fn on_another_display_everything_moves_with_it_and_looks_the_same() {
        let mut ctx = Ctx::new(crate::text::Text::bundled(), crate::theme::Theme { dark: true }, &crate::strings::Strings::EN);
        ctx.vibrancy = Some(crate::wallpaper::Vibrancy::new(&crate::wallpaper::procedural(1920, 1080, true)));
        let draw = |d: &Dock| {
            let r = d.window_rect();
            let mut pm = Pixmap::new(r.w as u32, r.h as u32).unwrap();
            d.draw(&mut pm, &ctx);
            pm
        };
        let mut d = Dock::new(DockConfig::default());
        d.set_entries((0..6).map(|i| entry(&format!("k{i}"))).collect());
        d.set_screen(1920.0, 1080.0, 1.0);
        let (win, icon, strip, top, pic) = (d.window_rect(), d.icon_rect("k2").unwrap(), d.edge_strip(), d.bar_top(), draw(&d));
        d.set_origin(-1920, -300);
        assert_eq!(d.window_rect(), WinRect { x: win.x - 1920, y: win.y - 300, ..win });
        assert_eq!(d.edge_strip(), WinRect { x: strip.x - 1920, y: strip.y - 300, ..strip });
        assert_eq!(d.icon_rect("k2").unwrap(), (icon.0 - 1920.0, icon.1 - 300.0, icon.2, icon.3));
        assert_eq!(d.bar_top(), top - 300.0);
        assert!(d.holds(-960.0, 779.0) && !d.holds(-960.0, 780.0) && !d.holds(960.0, 1079.0));
        assert!(draw(&d).data() == pic.data());
    }

    #[test]
    fn auto_hide_slides_below_the_screen_in_0_2_s() {
        let mut d = drag_dock();
        let (_, top, _) = d.rest_bar();
        d.set_shown(false, true);
        for _ in 0..12 {
            d.update(1.0 / 120.0);
        }
        assert!(!d.hidden() && d.bar_top() > top + 20.0);
        for _ in 0..14 {
            d.update(1.0 / 120.0);
        }
        assert!(d.hidden() && d.bar_top() >= 1080.0 && !d.animating());
        let strip = d.edge_strip();
        assert_eq!((strip.y + strip.h, strip.h), (1080, 2));
        assert!(d.holds(960.0, 1079.0) && !d.holds(960.0, top - 2.0) && !d.holds(5.0, 1079.0));
        d.set_shown(true, false);
        assert_eq!(d.bar_top(), top);
    }

    #[test]
    fn the_separator_has_its_own_menu() {
        let mut d = drag_dock();
        let wr = d.window_rect();
        let g = d.geo(wr.w as f32, wr.h as f32);
        let (_, x, w) = g.cells.iter().find(|c| matches!(c.0, Cell::Separator)).copied().unwrap();
        d.right_click(x + w / 2.0, g.bg.1 + g.bg.3 / 2.0);
        assert!(matches!(d.events[..], [DockEvent::SeparatorMenu { .. }]));
    }

    #[test]
    fn files_over_an_item_darken_and_label_it() {
        let mut d = drag_dock();
        let (x, y) = mid(&d, "trash");
        assert_eq!(d.item_at(x, y).as_deref(), Some("trash"));
        d.set_drop_target(Some("trash"));
        assert_eq!(d.tip_slot, Some(6));
        d.set_drop_target(None);
        settle(&mut d);
    }

    fn window_entry(key: &str, w: u32, h: u32) -> DockEntry {
        let picture = Image::new(Pixmap::new(w, h).unwrap());
        DockEntry { section: Section::Stacks, fallback: Fallback::Window, pinned: false, picture: Some(Rc::new(picture)), ..entry(key) }
    }

    #[test]
    fn a_window_tile_keeps_its_proportions_inside_the_cell() {
        let mut d = drag_dock();
        let mut list = drag_entries(&["a"], &[]);
        list.insert(2, window_entry("wide", 192, 108));
        list.insert(3, window_entry("tall", 100, 200));
        d.set_entries(list);
        // Asked before it has slid in, it already answers with its resting place.
        let early = d.icon_rect("wide").unwrap();
        settle(&mut d);
        let late = d.icon_rect("wide").unwrap();
        assert!((early.0 - late.0).abs() <= 1.0 && (early.2 - late.2).abs() < 1e-3, "{early:?} {late:?}");
        let v = d.cfg.icon * ART;
        assert!((late.2 - PIC_W * v).abs() < 1e-3 && (late.2 / late.3 - 16.0 / 9.0).abs() < 1e-3);
        let tall = d.icon_rect("tall").unwrap();
        assert!((tall.3 - v).abs() < 1e-3 && (tall.2 / tall.3 - 0.5).abs() < 1e-3);
        // A window tile is never carried around.
        let (x, y) = mid(&d, "wide");
        d.mouse_down(x, y);
        d.mouse_move(x - 100.0, y);
        assert!(!d.dragging());
    }

    #[test]
    fn a_tile_whose_window_has_left_stays_empty_while_its_gap_closes() {
        let mut d = drag_dock();
        let mut list = drag_entries(&["a"], &[]);
        list.insert(2, window_entry("win", 192, 108));
        d.set_entries(list.clone());
        settle(&mut d);
        let empty = |d: &Dock| d.slots.iter().find(|s| s.e.key == "win").map(|s| d.empty(s));
        d.set_away(vec!["win".into()]);
        let tile = list.remove(2);
        d.set_entries(list.clone());
        d.set_away(Vec::new());
        assert_eq!(empty(&d), Some(true));
        // Minimized again before the gap has closed.
        list.insert(2, tile);
        d.set_entries(list);
        assert_eq!(empty(&d), Some(false));
    }

    #[test]
    fn many_windows_still_fit_the_screen() {
        for magnify in [false, true] {
            let mut d = Dock::new(DockConfig { magnify, ..DockConfig::default() });
            d.set_screen(1280.0, 720.0, 1.0);
            d.set_entries(drag_entries(&["a", "b", "c"], &["d"]));
            let mut list = drag_entries(&["a", "b", "c"], &["d"]);
            list.splice(5..5, (0..30).map(|i| window_entry(&format!("w{i}"), 160, 90)));
            d.set_entries(list);
            settle(&mut d);
            assert!(d.icon_pt() < d.cfg.icon);
            let wr = d.window_rect();
            let g = d.geo(wr.w as f32, wr.h as f32);
            assert!(g.bg.0 >= 0.0 && g.bg.2 <= 1280.0, "{:?}", g.bg);
            // Back to full size once they are gone.
            d.set_entries(drag_entries(&["a", "b", "c"], &["d"]));
            settle(&mut d);
            assert_eq!(d.icon_pt(), d.cfg.icon);
        }
    }
}
