//! The Apps window of macOS 26 (Spotlight's Applications view): a search field
//! over a scrolling grid or list of the installed apps.
//!
//! Sizes marked "measured" come from 2x screenshots of macOS 26 in press
//! coverage (the alphabetical grid and the categories view); the rest is
//! inferred, since those pictures show no hover, selection, list or empty state.
//! The category chips are left out: Windows has no category data to fill them.

use std::cell::RefCell;
use std::rc::Rc;

use tiny_skia::Pixmap;

use crate::anim::{Spring, Tween, smoothstep};
use crate::gfx::{self, Image, rgba};
use crate::glass::{Backdrop, Shape};
use crate::menu;
use crate::search::{Entry, Index, Kind};
use crate::spotlight::reveal::Pose;
use crate::text::Weight;
use crate::{Ctx, Key, Mods, WinRect, glyphs};

// Points. Measured: panel 640 x 545, radius about 28.
const BODY_W: f32 = 640.0;
const BODY_H: f32 = 545.0;
const RADIUS: f32 = 28.0;
/// Field height down to the separator (measured) and its inset (measured).
const FIELD_H: f32 = 56.0;
const RULE_INSET: f32 = 19.5;
/// Field glyph, text start and text size (measured).
const GLYPH: f32 = 22.0;
const GLYPH_X: f32 = 21.0;
const TEXT_X: f32 = 60.0;
const QUERY_FONT: f32 = 24.0;
/// The view button: 20 pt, 21 pt from the right edge (measured).
const MORE: f32 = 20.0;
const MORE_RIGHT: f32 = 21.0;
/// Five columns of 121.6 pt between 16 pt sides, rows of 104 (measured).
const SIDE: f32 = 16.0;
const CELL_W: f32 = 121.6;
const CELL_H: f32 = 104.0;
/// The icon box; the visible tile is 0.805 of it, about 61 pt (measured 60-64).
const ICON: f32 = 76.0;
/// From a cell's top to the visible tile and to the label's middle (measured).
const ICON_TOP: f32 = 10.0;
const LABEL_MID: f32 = 86.5;
const LABEL_FONT: f32 = 13.0;
/// Section title band and the space above the rule under a section (measured).
const HEADER_H: f32 = 33.0;
const HEADER_MID: f32 = 21.0;
const SECTION_GAP: f32 = 16.0;
/// List view (inferred).
const ROW_H: f32 = 36.0;
const ROW_ICON: f32 = 30.0;
/// Highlight corner radius (inferred).
const SEL_RADIUS: f32 = 12.0;
const MARGIN_X: f32 = 44.0;
const MARGIN_TOP: f32 = 30.0;
const MARGIN_BOTTOM: f32 = 70.0;
/// The same curves as the search panel.
const OPEN_S: f32 = 0.2;
const CLOSE_S: f32 = 0.15;
/// Wheel travel of one notch.
const NOTCH: f32 = 80.0;
const MAX_QUERY: usize = 100;
const MAX_RECENT: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct AppItem {
    pub name: String,
    /// What to open (`shell:AppsFolder\…`).
    pub target: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Grid,
    List,
}

#[derive(Clone, PartialEq, Debug)]
pub enum AppsEvent {
    Open(usize),
    /// Right click on an app; window pixels.
    Menu { item: usize, x: f32, y: f32 },
    /// The view button; window pixels of its bottom left corner.
    ViewMenu { x: f32, y: f32 },
    Close,
}

/// Order of names in the user's language: digits and signs, then the user's
/// own script, then the other one. `ё` sorts with `е`.
pub fn sort_key(name: &str, ru: bool) -> (u8, String) {
    let folded: String = name.trim().to_lowercase().chars().map(|c| if c == 'ё' { 'е' } else { c }).collect();
    let group = match folded.chars().next() {
        Some(c) if !c.is_alphabetic() => 0,
        Some('а'..='я') => if ru { 1 } else { 2 },
        Some('a'..='z' | 'à'..='ɏ') => if ru { 2 } else { 1 },
        Some(_) => 3,
        None => 0,
    };
    (group, folded)
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    item: usize,
    row: usize,
    /// Content px: origin at the top left of the scrolled area.
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Default)]
struct Layout {
    cells: Vec<Cell>,
    /// The "recent" title and the rule under that section.
    header: Option<f32>,
    rule: Option<f32>,
    height: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct ChromeKey {
    w: u32,
    h: u32,
    scale: u32,
    dark: bool,
    backdrop: u32,
}

pub struct Apps {
    scale: f32,
    screen_w: f32,
    screen_h: f32,
    items: Vec<AppItem>,
    index: Index,
    /// Targets used lately, newest first.
    recent: Vec<String>,
    loaded: bool,
    view: View,
    query: String,
    all_selected: bool,
    layout: Layout,
    /// A cell of `layout`.
    sel: Option<usize>,
    hover: Option<usize>,
    pressed: Option<usize>,
    pointer: Option<(f32, f32)>,
    scroll: Spring,
    open: Tween,
    visible: bool,
    reduce_motion: bool,
    caret_on: bool,
    backdrop: Option<Backdrop>,
    backdrop_id: u32,
    chrome: RefCell<Option<(ChromeKey, Pixmap)>>,
    content: RefCell<Option<Pixmap>>,
    layer: RefCell<Option<Pixmap>>,
    pub events: Vec<AppsEvent>,
}

/// Installers fill the Start menu with uninstallers, help files and links,
/// which Windows lists among the apps. Search still finds them.
fn is_program(name: &str, target: &str) -> bool {
    let (name, target) = (name.to_lowercase(), target.to_lowercase());
    let id = target.strip_prefix("shell:appsfolder\\").unwrap_or(&target);
    if id.starts_with("http://") || id.starts_with("https://") {
        return false;
    }
    let file = id.rsplit(['\\', '/']).next().unwrap_or(id);
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    if ["chm", "hlp", "txt", "rtf", "htm", "html", "pdf", "md", "url", "log", "ini"].contains(&ext) {
        return false;
    }
    let numbered = stem.strip_prefix("unins").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let removes = name == "uninstall" || (name.starts_with("uninstall ") && name != "uninstall tool") || name.starts_with("удалить ") || name.starts_with("деинсталл");
    if numbered || removes || (ext == "exe" && ["uninstall", "uninstaller", "uninst"].contains(&stem)) {
        return false;
    }
    // Windows makes up this id for shortcuts that point at no program.
    let words = ["readme", "documentation", "release notes", "manual", "faq", "website", "web site", "документация", "справка", "руководство"];
    !(id.starts_with("microsoft.autogenerated.") && words.iter().any(|w| name.contains(w)))
}

impl Apps {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            screen_w: 1920.0,
            screen_h: 1080.0,
            items: Vec::new(),
            index: Index::default(),
            recent: Vec::new(),
            loaded: false,
            view: View::Grid,
            query: String::new(),
            all_selected: false,
            layout: Layout::default(),
            sel: None,
            hover: None,
            pressed: None,
            pointer: None,
            scroll: Spring::new(0.0, 0.25, 1.0).epsilon(0.25),
            open: Tween::new(0.0),
            visible: false,
            reduce_motion: false,
            caret_on: true,
            backdrop: None,
            backdrop_id: 0,
            chrome: RefCell::new(None),
            content: RefCell::new(None),
            layer: RefCell::new(None),
            events: Vec::new(),
        }
    }

    /// Replaces the installed apps. Entries with one name are one app (the
    /// Start menu often links a program twice).
    pub fn set_catalogue(&mut self, apps: impl IntoIterator<Item = AppItem>, ru: bool) {
        let keep = self.selected().map(|i| self.items[i].target.clone());
        let mut list: Vec<((u8, String), AppItem)> = apps.into_iter().filter(|a| is_program(&a.name, &a.target)).map(|a| (sort_key(&a.name, ru), a)).collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list.dedup_by(|a, b| a.0 == b.0);
        self.items = list.into_iter().map(|(_, a)| a).collect();
        self.index = Index::default();
        self.index.extend(self.items.iter().map(|a| Entry::new(a.name.clone(), a.target.clone(), Kind::App)));
        self.loaded = true;
        self.hover = None;
        self.pressed = None;
        self.relayout();
        self.sel = keep
            .and_then(|t| self.layout.cells.iter().position(|c| self.items[c.item].target == t))
            .or_else(|| (!self.query.is_empty() && !self.layout.cells.is_empty()).then_some(0));
        self.clamp_scroll();
    }

    pub fn items(&self) -> &[AppItem] {
        &self.items
    }

    /// The app was used; it leads the "recent" row the next time.
    pub fn note_used(&mut self, target: &str) {
        self.recent.retain(|t| t != target);
        self.recent.insert(0, target.to_string());
        // Some may be uninstalled by now; keep a few spare.
        self.recent.truncate(MAX_RECENT * 2);
    }

    pub fn set_screen(&mut self, w: f32, h: f32, scale: f32) {
        self.screen_w = w;
        self.screen_h = h;
        self.scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        self.backdrop = None;
        self.relayout();
        self.clamp_scroll();
    }

    /// Body size in points: smaller only on small screens.
    fn body(&self) -> (f32, f32) {
        let w = (self.screen_w / self.scale - 32.0).min(BODY_W);
        let h = (self.screen_h / self.scale - 160.0).min(BODY_H);
        (w.max(2.0 * SIDE + CELL_W), h.max(FIELD_H + CELL_H))
    }

    pub fn window_rect(&self) -> WinRect {
        let s = self.scale;
        let (bw, bh) = self.body();
        let w = ((bw + 2.0 * MARGIN_X) * s).ceil();
        let h = ((bh + MARGIN_TOP + MARGIN_BOTTOM) * s).ceil();
        WinRect {
            x: ((self.screen_w - w) / 2.0).round() as i32,
            y: ((self.screen_h - bh * s) / 2.0 - MARGIN_TOP * s).round() as i32,
            w: w as i32,
            h: h as i32,
        }
    }

    /// What is behind the window, captured just before it opens.
    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
        self.backdrop_id = self.backdrop_id.wrapping_add(1);
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// True while the window must stay on screen (open, or fading out).
    pub fn shown(&self) -> bool {
        self.visible || !self.open.settled() || self.open.value > 0.0
    }

    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
        if reduce {
            self.open.finish();
            self.scroll.snap(self.scroll.target);
        }
    }

    pub fn show(&mut self) {
        if self.visible {
            return;
        }
        let resuming = self.shown();
        self.visible = true;
        self.reveal(1.0, OPEN_S);
        if resuming {
            return;
        }
        self.query.clear();
        self.all_selected = false;
        self.caret_on = true;
        self.sel = None;
        self.hover = None;
        self.pressed = None;
        self.pointer = None;
        self.scroll.snap(0.0);
        self.relayout();
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.pressed = None;
        self.reveal(0.0, CLOSE_S);
    }

    fn reveal(&mut self, to: f32, duration: f32) {
        let remaining = (self.open.value - to).abs();
        if self.reduce_motion || remaining == 0.0 {
            self.open.snap(to);
        } else {
            self.open.to(to, duration * remaining.sqrt(), smoothstep);
        }
    }

    pub fn animating(&self) -> bool {
        !self.open.settled() || (self.visible && !self.scroll.settled())
    }

    pub fn update(&mut self, dt: f32) {
        self.open.step(dt);
        if !self.visible {
            if self.open.settled() {
                self.scroll.snap(self.scroll.target);
            }
            return;
        }
        if !self.scroll.settled() {
            self.scroll.step(dt);
            // Content moved under a resting pointer.
            self.hover = self.pointer.and_then(|(x, y)| self.cell_at(x, y));
        }
    }

    pub fn blink(&mut self) {
        self.caret_on = !self.caret_on;
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn view(&self) -> View {
        self.view
    }

    pub fn set_view(&mut self, view: View) {
        if view == self.view {
            return;
        }
        self.view = view;
        self.restart();
    }

    /// The selected item of the catalogue.
    pub fn selected(&self) -> Option<usize> {
        self.sel.and_then(|i| self.layout.cells.get(i)).map(|c| c.item)
    }

    /// Items on screen or a row away from it: the ones that need icons.
    pub fn wanted(&self) -> impl Iterator<Item = usize> + '_ {
        let top = self.scroll.value;
        let bottom = top + self.viewport().3;
        let spare = CELL_H * self.scale;
        self.layout
            .cells
            .iter()
            .filter(move |c| c.y + c.h > top - spare && c.y < bottom + spare)
            .map(|c| c.item)
    }

    /// The scrolled area in window px: x, y, width, height.
    fn viewport(&self) -> (f32, f32, f32, f32) {
        let s = self.scale;
        let (bw, bh) = self.body();
        let (bx, by) = self.body_origin();
        let top = by + (FIELD_H * s).round() + s.max(1.0).round();
        (bx, top, (bw * s).round(), (by + (bh * s).round() - top - (4.0 * s).round()).max(1.0))
    }

    fn body_origin(&self) -> (f32, f32) {
        ((MARGIN_X * self.scale).round(), (MARGIN_TOP * self.scale).round())
    }

    fn columns(&self) -> usize {
        match self.view {
            View::Grid => (((self.body().0 - 2.0 * SIDE) / CELL_W + 0.01) as usize).max(1),
            View::List => 1,
        }
    }

    fn relayout(&mut self) {
        let s = self.scale;
        let bw = self.body().0;
        let cols = self.columns();
        let (cw, ch) = match self.view {
            View::Grid => ((bw - 2.0 * SIDE) / cols as f32, CELL_H),
            View::List => (bw - 2.0 * SIDE, ROW_H),
        };
        let mut out = Layout::default();
        let mut y = 0.0f32;
        let mut row = 0;
        let mut place = |out: &mut Layout, items: &[usize], y: &mut f32| {
            for line in items.chunks(cols) {
                for (col, &item) in line.iter().enumerate() {
                    out.cells.push(Cell {
                        item,
                        row,
                        x: (SIDE + col as f32 * cw) * s,
                        y: *y * s,
                        w: cw * s,
                        h: ch * s,
                    });
                }
                row += 1;
                *y += ch;
            }
        };
        if self.query.trim().is_empty() {
            if self.view == View::Grid {
                let recent: Vec<usize> = self
                    .recent
                    .iter()
                    .filter_map(|t| self.items.iter().position(|a| &a.target == t))
                    .take(cols.min(MAX_RECENT))
                    .collect();
                if !recent.is_empty() {
                    out.header = Some(0.0);
                    y = HEADER_H;
                    place(&mut out, &recent, &mut y);
                    y += SECTION_GAP;
                    out.rule = Some(y * s);
                    y += 8.0;
                }
            } else {
                y = 6.0;
            }
            let all: Vec<usize> = (0..self.items.len()).collect();
            if out.header.is_none() && self.view == View::Grid {
                y = 6.0;
            }
            place(&mut out, &all, &mut y);
        } else {
            let hits = self.index.search(&self.query, self.items.len());
            y = 6.0;
            place(&mut out, &hits, &mut y);
        }
        out.height = (y + 8.0) * s;
        self.layout = out;
    }

    /// New contents: back to the top, the first match picked.
    fn restart(&mut self) {
        self.relayout();
        self.sel = (!self.query.trim().is_empty() && !self.layout.cells.is_empty()).then_some(0);
        self.hover = None;
        self.pressed = None;
        self.scroll.snap(0.0);
    }

    fn max_scroll(&self) -> f32 {
        (self.layout.height - self.viewport().3).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.scroll.target > max || self.scroll.value > max {
            self.scroll.snap(max);
        }
    }

    fn scroll_to(&mut self, y: f32) {
        self.scroll.to(y.clamp(0.0, self.max_scroll()));
        if self.reduce_motion {
            self.scroll.snap(self.scroll.target);
        }
    }

    fn select(&mut self, i: usize) {
        let Some(last) = self.layout.cells.len().checked_sub(1) else { return };
        let i = i.min(last);
        self.sel = Some(i);
        let c = self.layout.cells[i];
        let view = self.viewport().3;
        let top = self.scroll.target;
        if c.row == 0 {
            // Show the section title and the padding too.
            self.scroll_to(0.0);
        } else if c.y < top {
            self.scroll_to(c.y);
        } else if c.y + c.h > top + view {
            self.scroll_to(c.y + c.h - view);
        }
    }

    /// The cell `rows` rows away, in the nearest column.
    fn step_rows(&mut self, rows: isize) {
        let Some(from) = self.sel.and_then(|i| self.layout.cells.get(i).copied()) else {
            self.select(0);
            return;
        };
        let Some(last) = self.layout.cells.last() else { return };
        let row = (from.row as isize + rows).clamp(0, last.row as isize) as usize;
        let best = self
            .layout
            .cells
            .iter()
            .enumerate()
            .filter(|(_, c)| c.row == row)
            .min_by(|a, b| (a.1.x - from.x).abs().total_cmp(&(b.1.x - from.x).abs()));
        if let Some((i, _)) = best {
            self.select(i);
        }
    }

    pub fn char_input(&mut self, c: char) {
        if !self.visible || c.is_control() || (c == ' ' && self.query.is_empty()) {
            return;
        }
        if std::mem::take(&mut self.all_selected) {
            self.query.clear();
        }
        if self.query.chars().count() >= MAX_QUERY {
            return;
        }
        self.query.push(c);
        self.caret_on = true;
        self.restart();
    }

    pub fn key(&mut self, key: Key, mods: Mods) {
        if !self.visible {
            return;
        }
        self.caret_on = true;
        let page = ((self.viewport().3 / (CELL_H * self.scale)) as isize).max(1);
        match key {
            Key::Escape => {
                if self.query.is_empty() {
                    self.events.push(AppsEvent::Close);
                } else {
                    self.query.clear();
                    self.all_selected = false;
                    self.restart();
                }
            }
            Key::Enter => {
                if let Some(i) = self.selected() {
                    self.events.push(AppsEvent::Open(i));
                }
            }
            Key::Left | Key::Right => {
                self.all_selected = false;
                let forward = key == Key::Right;
                match self.sel {
                    Some(i) => self.select(if forward { i + 1 } else { i.saturating_sub(1) }),
                    None => self.select(0),
                }
            }
            Key::Tab => match self.sel {
                Some(i) => self.select(if mods.shift { i.saturating_sub(1) } else { i + 1 }),
                None => self.select(0),
            },
            Key::Up => self.step_rows(-1),
            Key::Down => self.step_rows(1),
            Key::PageUp => self.step_rows(-page),
            Key::PageDown => self.step_rows(page),
            Key::Home => self.select(0),
            Key::End => self.select(usize::MAX),
            Key::SelectAll => self.all_selected = !self.query.is_empty(),
            Key::Backspace | Key::Delete => {
                if std::mem::take(&mut self.all_selected) {
                    self.query.clear();
                } else if key == Key::Delete || self.query.is_empty() {
                    return;
                } else if mods.ctrl {
                    let kept = self.query.trim_end().rfind(' ').map_or(0, |i| i + 1);
                    self.query.truncate(kept);
                } else {
                    self.query.pop();
                }
                self.restart();
            }
        }
    }

    fn pose(&self) -> Pose {
        let (x, y) = self.body_origin();
        Pose::new(x + self.body().0 * self.scale * 0.5, y, self.scale, self.open.value)
    }

    /// `x, y` in unscaled-pose window px.
    fn cell_at(&self, x: f32, y: f32) -> Option<usize> {
        let (vx, vy, vw, vh) = self.viewport();
        if x < vx || x >= vx + vw || y < vy || y >= vy + vh {
            return None;
        }
        let (x, y) = (x - vx, y - vy + self.scroll.value);
        self.layout.cells.iter().position(|c| x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h)
    }

    fn more_rect(&self) -> (f32, f32, f32) {
        let s = self.scale;
        let (bx, by) = self.body_origin();
        let d = MORE * s;
        (bx + (self.body().0 - MORE_RIGHT) * s - d, by + (FIELD_H * s - d) / 2.0, d)
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) -> bool {
        if !self.visible {
            return false;
        }
        let (x, y) = self.pose().inverse(x, y);
        self.pointer = Some((x, y));
        let hover = self.cell_at(x, y);
        std::mem::replace(&mut self.hover, hover) != hover
    }

    pub fn mouse_leave(&mut self) {
        self.pointer = None;
        self.hover = None;
        self.pressed = None;
    }

    /// Returns false when the click landed outside the panel (the host closes it).
    pub fn mouse_down(&mut self, x: f32, y: f32) -> bool {
        if !self.visible {
            return false;
        }
        let (x, y) = self.pose().inverse(x, y);
        let s = self.scale;
        let (bx, by) = self.body_origin();
        let (bw, bh) = self.body();
        if x < bx || x > bx + bw * s || y < by || y > by + bh * s {
            return false;
        }
        let (mx, my, d) = self.more_rect();
        if x >= mx && x <= mx + d && y >= my && y <= my + d {
            self.events.push(AppsEvent::ViewMenu { x: mx, y: my + d + 6.0 * s });
            return true;
        }
        self.pressed = self.cell_at(x, y);
        if let Some(i) = self.pressed {
            self.sel = Some(i);
        }
        true
    }

    /// Opens the app the button went down on, if it comes up on it.
    pub fn mouse_up(&mut self, x: f32, y: f32) {
        let pressed = self.pressed.take();
        if !self.visible || pressed.is_none() {
            return;
        }
        let (x, y) = self.pose().inverse(x, y);
        if self.cell_at(x, y) == pressed
            && let Some(c) = pressed.and_then(|i| self.layout.cells.get(i))
        {
            self.events.push(AppsEvent::Open(c.item));
        }
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        if !self.visible {
            return;
        }
        let (px, py) = self.pose().inverse(x, y);
        if let Some(i) = self.cell_at(px, py) {
            self.sel = Some(i);
            self.events.push(AppsEvent::Menu { item: self.layout.cells[i].item, x, y });
        }
    }

    pub fn wheel(&mut self, delta: f32) {
        if !self.visible || !delta.is_finite() {
            return;
        }
        let to = self.scroll.target - delta / 120.0 * NOTCH * self.scale;
        self.scroll_to(to);
        self.hover = self.pointer.and_then(|(x, y)| self.cell_at(x, y));
    }

    /// `icon` answers with the loaded icon of a catalogue item.
    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx, icon: &dyn Fn(usize) -> Option<Rc<Image>>) {
        if self.open.value <= 0.0 {
            pm.data_mut().fill(0);
            return;
        }
        if self.open.value >= 1.0 {
            self.draw_body(pm, ctx, icon);
            return;
        }
        let mut layer = self.layer.borrow_mut();
        if layer.as_ref().is_none_or(|l| l.width() != pm.width() || l.height() != pm.height()) {
            *layer = Pixmap::new(pm.width(), pm.height());
        }
        let Some(l) = layer.as_mut() else {
            pm.data_mut().fill(0);
            return;
        };
        self.draw_body(l, ctx, icon);
        self.pose().draw(l, pm.height(), pm);
    }

    /// Shadow, glass and the fixed parts of the field.
    fn draw_chrome(&self, pm: &mut Pixmap, ctx: &Ctx) {
        let s = self.scale;
        let (bx, by) = self.body_origin();
        let (bw, bh) = self.body();
        let shape = Shape { x: bx, y: by, w: (bw * s).round(), h: (bh * s).round(), r: RADIUS * s };
        menu::sheet(pm, ctx, self.backdrop.as_ref(), shape, s);
        let ink = menu::secondary(ctx.theme.dark);
        glyphs::apps_mono(pm, bx + GLYPH_X * s, by + (FIELD_H - GLYPH) / 2.0 * s, GLYPH * s, ink);
        let t = s.max(1.0).round();
        gfx::fill_rect(pm, bx + RULE_INSET * s, by + (FIELD_H * s).round(), shape.w - 2.0 * RULE_INSET * s, t, menu::separator(ctx.theme.dark));
        let (mx, my, d) = self.more_rect();
        if let Some(c) = gfx::circle(mx + d / 2.0, my + d / 2.0, d / 2.0 - 0.75 * s) {
            gfx::stroke(pm, &c, ink, 1.5 * s);
        }
        for i in [-1.0f32, 0.0, 1.0] {
            if let Some(c) = gfx::circle(mx + d / 2.0 + i * 4.5 * s, my + d / 2.0, 1.4 * s) {
                gfx::fill(pm, &c, ink);
            }
        }
    }

    fn draw_body(&self, pm: &mut Pixmap, ctx: &Ctx, icon: &dyn Fn(usize) -> Option<Rc<Image>>) {
        let s = self.scale;
        let th = ctx.theme;
        let key = ChromeKey { w: pm.width(), h: pm.height(), scale: s.to_bits(), dark: th.dark, backdrop: self.backdrop_id };
        {
            let mut chrome = self.chrome.borrow_mut();
            if chrome.as_ref().is_none_or(|(k, _)| *k != key) {
                *chrome = Pixmap::new(key.w, key.h).map(|mut c| {
                    self.draw_chrome(&mut c, ctx);
                    (key, c)
                });
            }
            let Some((_, c)) = chrome.as_ref() else {
                pm.data_mut().fill(0);
                return;
            };
            pm.data_mut().copy_from_slice(c.data());
        }

        // Field.
        let (bx, by) = self.body_origin();
        let fs = QUERY_FONT * s;
        let tx = bx + TEXT_X * s;
        let right = self.more_rect().0 - 12.0 * s;
        let mid = by + FIELD_H * s / 2.0;
        let base = (mid + ctx.text.cap_height(fs) / 2.0).round();
        let clip = Some((tx as i32, by as i32, right as i32, (by + FIELD_H * s) as i32));
        let width = ctx.text.measure(&self.query, fs, Weight::Regular);
        // A long query shows its end, where the caret is.
        let x = tx - (width - (right - tx - 3.0 * s)).max(0.0);
        if self.query.is_empty() {
            ctx.text.draw(pm, ctx.strings.apps_placeholder, tx + 2.0 * s, base, fs, Weight::Regular, th.field_placeholder(), clip);
        } else {
            if self.all_selected
                && let Some(p) = gfx::squircle(tx - s, mid - 15.0 * s, width.min(right - tx) + 2.0 * s, 30.0 * s, 3.0 * s)
            {
                gfx::fill(pm, &p, gfx::fade(th.accent(), 0.3));
            }
            ctx.text.draw(pm, &self.query, x, base, fs, Weight::Regular, th.label(), clip);
        }
        if self.caret_on && !self.all_selected {
            gfx::fill_rect(pm, (x + width).round(), mid - 14.0 * s, (2.0 * s).round().max(2.0), 28.0 * s, th.accent());
        }
        self.draw_content(pm, ctx, icon);
    }

    fn draw_content(&self, pm: &mut Pixmap, ctx: &Ctx, icon: &dyn Fn(usize) -> Option<Rc<Image>>) {
        let s = self.scale;
        let th = ctx.theme;
        let (vx, vy, vw, vh) = self.viewport();
        // Its own surface, so icons and labels are cut at the edges.
        let mut content = self.content.borrow_mut();
        let (w, h) = (vw as u32, vh as u32);
        if content.as_ref().is_none_or(|c| c.width() != w || c.height() != h) {
            *content = Pixmap::new(w, h);
        }
        let Some(c) = content.as_mut() else { return };
        c.data_mut().fill(0);

        if self.layout.cells.is_empty() {
            let text = if self.loaded { ctx.strings.no_results } else { ctx.strings.apps_loading };
            let fs = 15.0 * s;
            let x = ((vw - ctx.text.measure(text, fs, Weight::Regular)) / 2.0).round();
            ctx.text.draw(c, text, x, (vh * 0.42).round(), fs, Weight::Regular, menu::secondary(th.dark), None);
        }
        let scroll = self.scroll.value.round();
        if let Some(y) = self.layout.header {
            let fs = LABEL_FONT * s;
            let base = (y + HEADER_MID * s - scroll + ctx.text.cap_height(fs) / 2.0).round();
            ctx.text.draw(c, ctx.strings.apps_recent, (RULE_INSET * s).round(), base, fs, Weight::Bold, th.label(), None);
        }
        if let Some(y) = self.layout.rule {
            let t = s.max(1.0).round();
            gfx::fill_rect(c, RULE_INSET * s, (y - scroll).round(), vw - 2.0 * RULE_INSET * s, t, menu::separator(th.dark));
        }
        let wash = |a: f32| if th.dark { rgba(255, 255, 255, a) } else { rgba(0, 0, 0, a * 0.65) };
        let fs = LABEL_FONT * s;
        for (i, cell) in self.layout.cells.iter().enumerate() {
            let y = cell.y - scroll;
            if y + cell.h <= 0.0 || y >= vh {
                continue;
            }
            let Some(app) = self.items.get(cell.item) else { continue };
            let fill = if self.sel == Some(i) {
                Some(wash(0.14))
            } else if self.hover == Some(i) {
                Some(wash(0.07))
            } else {
                None
            };
            let darken = self.pressed == Some(i);
            let img = icon(cell.item);
            let draw_icon = |c: &mut Pixmap, x: f32, y: f32, size: f32| match &img {
                Some(img) => img.draw(c, x, y, size, 1.0, darken),
                None => glyphs::app_tile(c, x, y, size),
            };
            match self.view {
                View::Grid => {
                    if let Some(color) = fill
                        && let Some(p) = gfx::squircle(cell.x + 4.0 * s, y + 2.0 * s, cell.w - 8.0 * s, cell.h - 4.0 * s, SEL_RADIUS * s)
                    {
                        gfx::fill(c, &p, color);
                    }
                    let size = ICON * s;
                    let margin = size * (1.0 - 0.805) / 2.0;
                    let ix = (cell.x + (cell.w - size) / 2.0).round();
                    draw_icon(c, ix, (y + ICON_TOP * s - margin).round(), size);
                    let label = ctx.text.ellipsize(&app.name, fs, Weight::Regular, cell.w - 16.0 * s);
                    let lx = (cell.x + (cell.w - ctx.text.measure(&label, fs, Weight::Regular)) / 2.0).round();
                    let base = (y + LABEL_MID * s + ctx.text.cap_height(fs) / 2.0).round();
                    ctx.text.draw(c, &label, lx, base, fs, Weight::Regular, th.label(), None);
                }
                View::List => {
                    if let Some(color) = fill
                        && let Some(p) = gfx::squircle(cell.x, y + s, cell.w, cell.h - 2.0 * s, 8.0 * s)
                    {
                        gfx::fill(c, &p, color);
                    }
                    let size = ROW_ICON * s;
                    draw_icon(c, (cell.x + 10.0 * s).round(), (y + (cell.h - size) / 2.0).round(), size);
                    let x = cell.x + 50.0 * s;
                    let label = ctx.text.ellipsize(&app.name, fs, Weight::Regular, cell.w - 60.0 * s);
                    let base = (y + cell.h / 2.0 + ctx.text.cap_height(fs) / 2.0).round();
                    ctx.text.draw(c, &label, x.round(), base, fs, Weight::Regular, th.label(), None);
                }
            }
        }
        blend_sparse(pm, c, vx as usize, vy as usize);
    }
}

/// Source-over at `x, y`, skipping empty pixels: most of the scrolled area is
/// empty, and a full-size composite costs more than everything on it.
fn blend_sparse(dst: &mut Pixmap, src: &Pixmap, x: usize, y: usize) {
    let (dw, dh) = (dst.width() as usize, dst.height() as usize);
    let w = (src.width() as usize).min(dw.saturating_sub(x));
    let rows = src.data().chunks_exact(src.width() as usize * 4).take(dh.saturating_sub(y));
    for (row, line) in rows.enumerate() {
        let at = ((y + row) * dw + x) * 4;
        let out = &mut dst.data_mut()[at..at + w * 4];
        for (d, s) in out.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
            if s[3] == 0 {
                continue;
            }
            let inv = 255 - u32::from(s[3]);
            for k in 0..4 {
                d[k] = (u32::from(s[k]) + (u32::from(d[k]) * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

impl Default for Apps {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{strings::Strings, text::Text, theme::Theme};

    fn item(name: &str) -> AppItem {
        AppItem { name: name.into(), target: format!("t:{name}") }
    }

    fn open(n: usize) -> Apps {
        let mut a = Apps::new();
        a.set_catalogue((0..n).map(|i| item(&format!("App {i:03}"))), false);
        a.show();
        a.update(1.0);
        a
    }

    fn names(a: &Apps) -> Vec<&str> {
        a.layout.cells.iter().map(|c| a.items[c.item].name.as_str()).collect()
    }

    /// Window px of the middle of a cell.
    fn mid(a: &Apps, i: usize) -> (f32, f32) {
        let c = a.layout.cells[i];
        let (vx, vy, ..) = a.viewport();
        (vx + c.x + c.w / 2.0, vy + c.y + c.h / 2.0 - a.scroll.value)
    }

    fn settle(a: &mut Apps) {
        for _ in 0..600 {
            a.update(1.0 / 120.0);
        }
    }

    #[test]
    fn names_sort_in_the_users_language() {
        let list = ["Zoom", "Яндекс", "7-Zip", "ёж", "Ель", "Edge", "Жук"];
        let sorted = |ru| {
            let mut a = Apps::new();
            a.set_catalogue(list.iter().map(|n| item(n)), ru);
            a.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(sorted(true), ["7-Zip", "ёж", "Ель", "Жук", "Яндекс", "Edge", "Zoom"]);
        assert_eq!(sorted(false), ["7-Zip", "Edge", "Zoom", "ёж", "Ель", "Жук", "Яндекс"]);
    }

    #[test]
    fn one_name_is_one_app() {
        let mut a = Apps::new();
        a.set_catalogue([item("Edge"), item("edge"), item("Paint")], false);
        assert_eq!(a.items().len(), 2);
    }

    #[test]
    fn typing_filters_and_enter_opens_the_first_match() {
        let mut a = Apps::new();
        a.set_catalogue(["Paint", "Notepad", "Блокнот", "Калькулятор"].map(item), true);
        a.show();
        a.key(Key::Enter, Mods::default());
        assert!(a.events.is_empty());
        for c in "блок".chars() {
            a.char_input(c);
        }
        assert_eq!(names(&a), ["Блокнот"]);
        a.key(Key::Enter, Mods::default());
        assert_eq!(a.events.pop(), Some(AppsEvent::Open(a.items.iter().position(|i| i.name == "Блокнот").unwrap())));
        a.char_input('щ');
        assert!(names(&a).is_empty() && a.selected().is_none());
        a.key(Key::Enter, Mods::default());
        a.key(Key::Down, Mods::default());
        assert!(a.events.is_empty());
        a.key(Key::Escape, Mods::default());
        assert_eq!((a.query(), a.layout.cells.len()), ("", 4));
        a.key(Key::Escape, Mods::default());
        assert_eq!(a.events, [AppsEvent::Close]);
    }

    #[test]
    fn arrows_cross_the_grid_and_the_recent_row() {
        let mut a = Apps::new();
        a.set_catalogue((0..23).map(|i| item(&format!("App {i:03}"))), false);
        a.note_used("t:App 020");
        a.note_used("t:gone");
        a.note_used("t:App 007");
        a.show();
        assert_eq!(names(&a)[..3], ["App 007", "App 020", "App 000"]);
        assert!(a.layout.header.is_some() && a.layout.rule.is_some());
        let at = |a: &Apps| a.items[a.selected().unwrap()].name.clone();
        a.key(Key::Down, Mods::default());
        assert_eq!(at(&a), "App 007");
        a.key(Key::Right, Mods::default());
        a.key(Key::Down, Mods::default());
        assert_eq!(at(&a), "App 001");
        a.key(Key::Down, Mods::default());
        assert_eq!(at(&a), "App 006");
        a.key(Key::Up, Mods::default());
        a.key(Key::Up, Mods::default());
        assert_eq!(at(&a), "App 020");
        a.key(Key::Left, Mods::default());
        a.key(Key::Left, Mods::default());
        assert_eq!(at(&a), "App 007");
        a.key(Key::End, Mods::default());
        settle(&mut a);
        assert_eq!(at(&a), "App 022");
        assert!(a.scroll.value > 0.0 && a.scroll.value <= a.max_scroll());
        a.key(Key::Home, Mods::default());
        settle(&mut a);
        assert_eq!(a.scroll.value, 0.0);
    }

    #[test]
    fn scrolling_is_smooth_bounded_and_only_near_rows_want_icons() {
        let mut a = open(400);
        let first: Vec<usize> = a.wanted().collect();
        assert!(first.len() <= 35 && first.contains(&0));
        a.wheel(-120.0);
        a.update(1.0 / 120.0);
        assert!(a.scroll.value > 0.0 && a.scroll.value < NOTCH && a.animating());
        a.wheel(-1.0e9);
        settle(&mut a);
        assert_eq!(a.scroll.value, a.max_scroll());
        assert!(!a.animating());
        let last: Vec<usize> = a.wanted().collect();
        assert!(last.len() <= 35 && last.contains(&399) && !last.contains(&0));
    }

    #[test]
    fn click_opens_only_where_it_started_and_right_click_asks_for_a_menu() {
        for scale in [1.0, 1.25, 2.0] {
            let mut a = open(30);
            a.set_screen(2560.0, 1600.0, scale);
            let (x, y) = mid(&a, 6);
            assert!(a.mouse_down(x, y));
            a.mouse_up(x, y);
            assert_eq!(a.events.pop(), Some(AppsEvent::Open(6)));
            assert!(a.mouse_down(x, y));
            let (x2, y2) = mid(&a, 7);
            a.mouse_up(x2, y2);
            assert!(a.events.is_empty());
            a.right_click(x2, y2);
            assert_eq!(a.events.pop(), Some(AppsEvent::Menu { item: 7, x: x2, y: y2 }));
            let (mx, my, d) = a.more_rect();
            assert!(a.mouse_down(mx + d / 2.0, my + d / 2.0));
            assert!(matches!(a.events.pop(), Some(AppsEvent::ViewMenu { .. })));
            assert!(!a.mouse_down(2.0, 2.0));
        }
    }

    #[test]
    fn closing_stops_input_and_motion_and_reopening_starts_clean() {
        let mut a = open(30);
        a.char_input('a');
        a.set_view(View::List);
        a.hide();
        a.char_input('b');
        a.key(Key::Enter, Mods::default());
        assert!(a.events.is_empty() && a.animating());
        a.update(1.0);
        assert!(!a.shown() && !a.animating());
        a.show();
        assert_eq!((a.query(), a.selected(), a.view()), ("", None, View::List));
        a.set_reduce_motion(true);
        assert!(!a.animating());
    }

    #[test]
    fn only_programs_are_listed() {
        let dir = r"shell:AppsFolder\{6D809377-6AF0-444B-8957-A3773F02200E}\Foo\";
        for (name, id) in [("Foo", "foo.exe"), ("Uninstall Tool", "UninstallTool.exe"), ("Manual Labour", "game.exe")] {
            assert!(is_program(name, &format!("{dir}{id}")), "{name}");
        }
        for (name, id) in [("Uninstall Foo", "foo.exe"), ("Foo", "unins000.exe"), ("Foo Help", "foo.chm"), ("Удалить Foo", "x.exe")] {
            assert!(!is_program(name, &format!("{dir}{id}")), "{name}");
        }
        assert!(is_program("Half-Life", r"shell:AppsFolder\steam://rungameid/70"));
        assert!(is_program("Calculator", r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert!(!is_program("Foo on the Web", r"shell:AppsFolder\https://foo.example/"));
        assert!(!is_program("pgAdmin documentation", r"shell:AppsFolder\Microsoft.AutoGenerated.{F1A2}"));
    }

    #[test]
    fn draws_within_the_window_on_small_and_large_screens() {
        let ctx = Ctx::new(Text::bundled(), Theme { dark: true }, &Strings::RU);
        for (w, h, scale) in [(1920.0, 1080.0, 1.0), (1366.0, 768.0, 1.5), (3840.0, 2160.0, 2.0), (640.0, 480.0, 1.0)] {
            let mut a = open(12);
            a.set_screen(w, h, scale);
            let r = a.window_rect();
            let mut pm = Pixmap::new(r.w as u32, r.h as u32).unwrap();
            a.draw(&mut pm, &ctx, &|_| None);
            assert_eq!(pm.pixel(0, 0).unwrap().alpha(), 0);
            assert!(pm.pixel(r.w as u32 / 2, r.h as u32 / 2).unwrap().alpha() > 200);
            a.hide();
            a.update(1.0);
            a.draw(&mut pm, &ctx, &|_| None);
            assert!(pm.data().iter().all(|&b| b == 0));
        }
    }
}
