//! Pull-down and context menus.

use std::rc::Rc;

use tiny_skia::{Color, Pixmap};

use crate::gfx::{self, rgba};
use crate::glass::{self, Backdrop, GlassStyle, Shape};
use crate::text::Weight;
use crate::symbols::{self, Symbol};
use crate::{Ctx, Key, glyphs};

/// What stands in front of a row's text.
#[derive(Clone)]
pub enum Icon {
    /// Takes the colour of the text.
    Symbol(Symbol),
    /// An app's own picture ("Open With").
    Image(Rc<gfx::Image>),
}

impl std::fmt::Debug for Icon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Icon::Symbol(s) => write!(f, "{s:?}"),
            Icon::Image(i) => write!(f, "Image({})", i.width()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MenuEntry {
    pub label: String,
    pub shortcut: String,
    pub tag: u32,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    /// The small grey title of a section ("Halves").
    pub header: bool,
    pub icon: Option<Icon>,
    /// Opens a submenu whose rows the host fetches when it is opened.
    pub lazy: bool,
    /// Rows of the submenu this row opens; empty for a plain command.
    pub children: Vec<MenuEntry>,
}

impl MenuEntry {
    pub fn item(label: impl Into<String>, tag: u32) -> Self {
        Self { label: label.into(), shortcut: String::new(), tag, enabled: true, checked: false, separator: false, header: false, icon: None, lazy: false, children: Vec::new() }
    }
    pub fn sep() -> Self {
        Self { separator: true, enabled: false, ..Self::item("", 0) }
    }
    pub fn header(label: impl Into<String>) -> Self {
        Self { header: true, enabled: false, ..Self::item(label, 0) }
    }
    pub fn icon(mut self, s: Symbol) -> Self {
        self.icon = Some(Icon::Symbol(s));
        self
    }
    pub fn image(mut self, i: Option<Rc<gfx::Image>>) -> Self {
        self.icon = i.map(Icon::Image);
        self
    }
    /// The host answers `MenuEvent::Submenu` by fetching the rows under `tag`.
    pub fn lazy(mut self) -> Self {
        self.lazy = true;
        self
    }
    pub fn has_submenu(&self) -> bool {
        self.lazy || !self.children.is_empty()
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = s.into();
        self
    }
}

impl MenuEntry {
    pub fn submenu(mut self, children: Vec<MenuEntry>) -> Self {
        self.enabled &= !children.is_empty();
        self.children = children;
        self
    }
}

#[derive(Debug, PartialEq)]
pub enum MenuEvent {
    Pick(u32),
    /// Open the submenu of this row; `y` is the row's top, window px.
    Submenu { row: usize, y: f32, keyboard: bool },
    CloseSubmenu,
}

// Points, measured on macOS 26.2 menus at 2x (rows 48 px apart, 70 px across a
// separator). 26.0 still had 22 pt rows (TAHOE-SPEC.md section 3).
const ITEM_H: f32 = 24.0;
const SEP_H: f32 = 11.0;
/// Section titles: 11 pt semibold, a little below the middle of their row.
const HEADER_FONT: f32 = 11.0;
const HEADER_MID: f32 = 13.8;
/// Space above the first and below the last row; the selection sits this far
/// from the panel edges on all sides.
const VPAD: f32 = 5.0;
const INSET: f32 = 5.0;
/// Text start of a plain row, and in a section where some row has an icon.
const LEFT: f32 = 16.0;
const LEFT_ICON: f32 = 38.5;
/// Centre of the icon column, the symbol's box and an app picture.
const ICON_X: f32 = 24.25;
const ICON: f32 = 12.0;
const PICTURE: f32 = 16.0;
/// A menu with a checked row moves everything over by this much; the mark is
/// centred at `CHECK_X`.
const CHECK_SHIFT: f32 = 7.5;
const CHECK_X: f32 = 14.0;
const RIGHT: f32 = 17.0;
const SHORTCUT_GAP: f32 = 24.0;
const SEP_INSET: f32 = 16.0;
/// Longer labels (window titles of browsers) end in an ellipsis.
const MAX_W: f32 = 480.0;
const FONT: f32 = 13.0;
const RADIUS: f32 = 12.5;
const SEL_RADIUS: f32 = 5.0;
/// Room for the shadow around the body.
pub const MARGIN_X: f32 = 24.0;
pub const MARGIN_TOP: f32 = 12.0;
pub const MARGIN_BOTTOM: f32 = 34.0;
/// Submenu arrow of a row: 5.5 x 9.5 pt of ink, 17 pt from the edge; submenus
/// overlap their parent by 5 pt.
const CHEVRON: f32 = 12.0;
const CHEVRON_RIGHT: f32 = 13.0;
pub const SUB_OVERLAP: f32 = 5.0;
/// Seconds per row while the pointer rests on a scroll arrow.
const SCROLL_STEP: f32 = 0.05;
/// The picked row blinks off for half of this before the menu closes.
const FLASH: f32 = 0.13;
/// macOS menus appear at once and fade out briefly.
const FADE_OUT: f32 = 0.2;

/// The row whose submenu has the pointer (mm_light_menu_submenu.png).
fn parent_row(dark: bool) -> Color {
    if dark { rgba(255, 255, 255, 0.12) } else { rgba(0, 0, 0, 0.13) }
}

fn selection(dark: bool) -> Color {
    // Tahoe darkens the accent in dark menus: (20,80,178), not systemBlue.
    if dark { rgba(20, 80, 178, 1.0) } else { rgba(0, 122, 255, 1.0) }
}

pub(crate) fn text_color(dark: bool) -> Color {
    if dark { rgba(242, 242, 242, 1.0) } else { rgba(0, 0, 0, 0.85) }
}

pub(crate) fn secondary(dark: bool) -> Color {
    if dark { rgba(255, 255, 255, 0.5) } else { rgba(0, 0, 0, 0.45) }
}

/// Shortcuts and section titles are as faint as disabled rows.
fn faint(dark: bool) -> Color {
    if dark { rgba(255, 255, 255, 0.3) } else { rgba(0, 0, 0, 0.27) }
}

pub(crate) fn disabled(dark: bool) -> Color {
    if dark { rgba(255, 255, 255, 0.25) } else { rgba(0, 0, 0, 0.25) }
}

pub(crate) fn separator(dark: bool) -> Color {
    if dark { rgba(255, 255, 255, 0.14) } else { rgba(0, 0, 0, 0.1) }
}

/// The menu sheet: shadow, near-opaque glass over `backdrop` (a flat fill
/// without one), a dark 1 px ring outside and a 0.5 pt light hairline inside.
pub(crate) fn sheet(pm: &mut Pixmap, ctx: &Ctx, backdrop: Option<&Backdrop>, shape: Shape, s: f32) {
    let dark = ctx.theme.dark;
    let Shape { x, y, w, h, r } = shape;
    ctx.shadow(r, 14.0 * s).draw(pm, x, y + 8.0 * s, w, h, gfx::fade(ctx.theme.shadow(), 0.7));
    match backdrop {
        Some(b) => b.draw(pm, shape, &GlassStyle::menu(dark, s)),
        None => {
            let fill = if dark { rgba(22, 22, 22, 1.0) } else { rgba(240, 240, 242, 1.0) };
            glass::hairline(pm, shape, 0.0, 1e4, fill, fill);
        }
    }
    let ring = if dark { rgba(0, 0, 0, 0.6) } else { rgba(0, 0, 0, 0.14) };
    glass::hairline(pm, shape, -1.0, 0.0, ring, ring);
    let rim = if dark { rgba(255, 255, 255, 0.4) } else { rgba(255, 255, 255, 0.7) };
    glass::hairline(pm, shape, 0.0, 0.5 * s, rim, rim);
}

/// For every row, whether its section has an icon column. Sections without
/// one start at the left even in a menu that has icons elsewhere.
fn icon_sections(entries: &[MenuEntry]) -> Vec<bool> {
    let mut out = Vec::with_capacity(entries.len());
    for part in entries.split_inclusive(|e| e.separator) {
        out.resize(out.len() + part.len(), part.iter().any(|e| e.icon.is_some()));
    }
    out
}

fn text_left(e: &MenuEntry, icons: bool) -> f32 {
    if icons && !e.header { LEFT_ICON } else { LEFT }
}

pub struct PopupMenu {
    entries: Vec<MenuEntry>,
    icons: Vec<bool>,
    scale: f32,
    hover: Option<usize>,
    /// Seconds since `close`, while fading out.
    closing: Option<f32>,
    /// Room for the checkmark, points.
    shift: f32,
    flash: Option<(usize, f32)>,
    body_w: f32,
    body_h: f32,
    /// First row shown while the menu is taller than the screen.
    top: usize,
    scrolls: bool,
    /// -1 or 1 while the pointer rests on a scroll arrow, and the time since the last step.
    scrolling: Option<(i32, f32)>,
    /// Row with the open submenu.
    sub: Option<usize>,
    last: (f32, f32),
    backdrop: Option<Backdrop>,
    /// Opaque id of the owner, so the host knows which menu this is.
    pub owner: u32,
    pub events: Vec<MenuEvent>,
}

impl PopupMenu {
    pub fn new(entries: Vec<MenuEntry>, owner: u32, scale: f32, ctx: &Ctx) -> Self {
        let s = scale;
        let mut text_w: f32 = 0.0;
        let mut short_w: f32 = 0.0;
        let mut h = VPAD * 2.0 * s;
        let icons = icon_sections(&entries);
        for (e, &icon) in entries.iter().zip(&icons) {
            if e.separator {
                h += SEP_H * s;
                continue;
            }
            h += ITEM_H * s;
            let (size, weight) = if e.header { (HEADER_FONT, Weight::Bold) } else { (FONT, Weight::Regular) };
            text_w = text_w.max(text_left(e, icon) * s + ctx.text.measure(&e.label, size * s, weight));
            if !e.shortcut.is_empty() {
                short_w = short_w.max(ctx.text.measure(&e.shortcut, FONT * s, Weight::Regular));
            }
            if e.has_submenu() {
                short_w = short_w.max((CHEVRON_RIGHT + CHEVRON - RIGHT) * s);
            }
        }
        let shift = if entries.iter().any(|e| e.checked) { CHECK_SHIFT } else { 0.0 };
        let gap = if short_w > 0.0 { SHORTCUT_GAP * s } else { 0.0 };
        let body_w = (shift * s + text_w + gap + short_w + RIGHT * s).clamp(170.0 * s, MAX_W * s).ceil();
        Self {
            entries,
            scale,
            hover: None,
            closing: None,
            shift,
            icons,
            flash: None,
            body_w,
            body_h: h.ceil(),
            top: 0,
            scrolls: false,
            scrolling: None,
            sub: None,
            last: (0.0, 0.0),
            backdrop: None,
            owner,
            events: Vec::new(),
        }
    }

    /// Longest body the screen has room for; a taller menu scrolls.
    pub fn limit_height(&mut self, max: f32) {
        // Two arrows and a few rows, whatever the caller found.
        let max = max.max((VPAD * 2.0 + ITEM_H * 5.0) * self.scale).floor();
        if self.body_h > max {
            self.body_h = max;
            self.scrolls = true;
        }
    }

    pub fn entry(&self, row: usize) -> Option<&MenuEntry> {
        self.entries.get(row)
    }

    pub fn submenu_row(&self) -> Option<usize> {
        self.sub
    }

    fn row_h(&self, i: usize) -> f32 {
        self.scale * if self.entries[i].separator { SEP_H } else { ITEM_H }
    }

    /// Rows on screen as (index, y inside the body, height), and whether there
    /// are more above and below.
    fn visible(&self) -> (Vec<(usize, f32, f32)>, bool, bool) {
        let s = self.scale;
        let arrow = ITEM_H * s;
        let above = self.scrolls && self.top > 0;
        let mut y = VPAD * s + if above { arrow } else { 0.0 };
        let end = self.body_h - VPAD * s + 0.5;
        let rest: f32 = (self.top..self.entries.len()).map(|i| self.row_h(i)).sum();
        let below = self.scrolls && y + rest > end;
        let end = if below { end - arrow } else { end };
        let mut out = Vec::new();
        for i in self.top..self.entries.len() {
            let h = self.row_h(i);
            if self.scrolls && y + h > end {
                break;
            }
            out.push((i, y, h));
            y += h;
        }
        (out, above, below)
    }

    /// Scrolls by rows; false at the end.
    fn scroll_by(&mut self, dir: i32) -> bool {
        if !self.scrolls {
            return false;
        }
        let (_, above, below) = self.visible();
        match dir {
            d if d < 0 && above => self.top -= 1,
            d if d > 0 && below => self.top += 1,
            _ => return false,
        }
        true
    }

    pub fn wheel(&mut self, delta: f32) {
        let steps = (delta / 40.0).round() as i32;
        for _ in 0..steps.abs() {
            self.scroll_by(-steps.signum());
        }
        self.hover = self.item_at(self.last.0, self.last.1);
        self.sync_sub(false);
    }

    fn reveal_row(&mut self, i: usize) {
        while i < self.top {
            self.top -= 1;
        }
        while !self.visible().0.iter().any(|r| r.0 == i) && self.scroll_by(1) {}
    }

    /// Asks the host to open or close the submenu that belongs to the hovered row.
    fn sync_sub(&mut self, keyboard: bool) {
        let want = self.hover.filter(|&i| self.entries[i].has_submenu());
        if want == self.sub {
            return;
        }
        if self.sub.is_some() {
            self.events.push(MenuEvent::CloseSubmenu);
        }
        self.sub = None;
        if let Some(row) = want
            && !keyboard
        {
            self.open_sub(row, false);
        }
    }

    fn open_sub(&mut self, row: usize, keyboard: bool) {
        let Some(&(_, y, _)) = self.visible().0.iter().find(|r| r.0 == row) else { return };
        self.sub = Some(row);
        self.events.push(MenuEvent::Submenu { row, y: y + self.body_offset().1 as f32, keyboard });
    }

    /// The rows of a lazy row's submenu have arrived.
    pub fn set_children(&mut self, row: usize, children: Vec<MenuEntry>) {
        if let Some(e) = self.entries.get_mut(row) {
            e.children = children;
        }
    }

    /// Opens the open submenu again, with the rows it has now.
    pub fn reopen_submenu(&mut self, keyboard: bool) {
        if let Some(row) = self.sub {
            self.open_sub(row, keyboard);
        }
    }

    /// Selects the next row that starts with `c`, as macOS menus do.
    pub fn type_select(&mut self, c: char) {
        if self.closing.is_some() || self.flash.is_some() {
            return;
        }
        let n = self.entries.len();
        let from = self.hover.map_or(0, |h| h + 1);
        let hit = (0..n).map(|i| (from + i) % n).find(|&i| {
            let e = &self.entries[i];
            e.enabled && !e.separator && e.label.to_lowercase().starts_with(&c.to_lowercase().to_string())
        });
        if let Some(i) = hit {
            self.hover = Some(i);
            self.reveal_row(i);
            self.sync_sub(true);
        }
    }

    /// The row that carries `tag`.
    pub fn row_of(&self, tag: u32) -> Option<usize> {
        self.entries.iter().position(|e| e.tag == tag)
    }

    /// The host closed the submenu (Left or Esc in it).
    pub fn submenu_closed(&mut self) {
        self.sub = None;
    }

    /// A row is highlighted.
    pub fn selected(&self) -> bool {
        self.hover.is_some()
    }

    /// Highlights the first command: a submenu opened from the keyboard.
    pub fn select_first(&mut self) {
        self.hover = self.entries.iter().position(|e| !e.separator && e.enabled);
    }

    /// What is behind the window, window-sized; the menu is glass over it.
    pub fn set_backdrop(&mut self, behind: &Pixmap) {
        self.backdrop = Some(Backdrop::new(behind));
    }

    /// Window size including the shadow margins.
    pub fn window_size(&self) -> (i32, i32) {
        let s = self.scale;
        ((self.body_w + 2.0 * MARGIN_X * s).ceil() as i32, (self.body_h + (MARGIN_TOP + MARGIN_BOTTOM) * s).ceil() as i32)
    }

    /// Offset of the menu body's top-left corner inside the window.
    pub fn body_offset(&self) -> (i32, i32) {
        ((MARGIN_X * self.scale).round() as i32, (MARGIN_TOP * self.scale).round() as i32)
    }

    pub fn body_size(&self) -> (f32, f32) {
        (self.body_w, self.body_h)
    }

    pub fn close(&mut self) {
        if self.closing.is_none() {
            self.closing = Some(0.0);
        }
    }

    pub fn closing(&self) -> bool {
        self.closing.is_some()
    }

    /// The fade-out finished; the host can hide the window.
    pub fn finished(&self) -> bool {
        self.closing.is_some_and(|t| t >= FADE_OUT)
    }

    pub fn animating(&self) -> bool {
        self.closing.is_some_and(|t| t < FADE_OUT) || self.flash.is_some() || self.scrolling.is_some()
    }

    fn alpha(&self) -> f32 {
        self.closing.map_or(1.0, |t| 1.0 - (t / FADE_OUT).clamp(0.0, 1.0))
    }

    pub fn update(&mut self, dt: f32) {
        if let Some(t) = &mut self.closing {
            *t += dt;
        }
        if let Some((dir, t)) = self.scrolling {
            let mut t = t + dt;
            let mut go = true;
            while go && t >= SCROLL_STEP {
                t -= SCROLL_STEP;
                go = self.scroll_by(dir);
            }
            self.scrolling = go.then_some((dir, t));
        }
        if let Some((i, t)) = self.flash {
            let t = t + dt;
            if t >= FLASH {
                self.flash = None;
                self.events.push(MenuEvent::Pick(self.entries[i].tag));
                self.close();
            } else {
                self.flash = Some((i, t));
            }
        }
    }

    fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        let (ox, oy) = self.body_offset();
        let (bx, by) = (x - ox as f32, y - oy as f32);
        if bx < 0.0 || bx > self.body_w {
            return None;
        }
        let (rows, ..) = self.visible();
        let i = rows.iter().find(|(_, cy, h)| by >= *cy && by < cy + h)?.0;
        (!self.entries[i].separator && self.entries[i].enabled).then_some(i)
    }

    /// -1 / 1 over the arrow that scrolls up / down.
    fn arrow_at(&self, x: f32, y: f32) -> Option<i32> {
        let (ox, oy) = self.body_offset();
        let (bx, by) = (x - ox as f32, y - oy as f32);
        let (_, above, below) = self.visible();
        let band = (ITEM_H + VPAD) * self.scale;
        if bx < 0.0 || bx > self.body_w || by < 0.0 || by > self.body_h {
            None
        } else if above && by < band {
            Some(-1)
        } else {
            (below && by > self.body_h - band).then_some(1)
        }
    }

    /// Moving right towards the open submenu crosses other rows; they must not
    /// take it away.
    fn heading_to_sub(&self, x: f32, y: f32) -> bool {
        let (dx, dy) = (x - self.last.0, y - self.last.1);
        self.sub.is_some() && dx > 0.0 && dy.abs() <= dx * 1.5
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        // A repeat of the last move (Windows sends them) must not take the row
        // back from the arrow keys.
        if self.hover.is_some() && self.last == (x, y) {
            return;
        }
        if self.flash.is_none() && self.closing.is_none() {
            self.scrolling = self.arrow_at(x, y).map(|d| (d, self.scrolling.map_or(0.0, |s| s.1)));
            if !self.heading_to_sub(x, y) {
                self.hover = self.item_at(x, y);
                self.sync_sub(false);
            }
        }
        self.last = (x, y);
    }

    pub fn mouse_leave(&mut self) {
        self.scrolling = None;
        if self.flash.is_none() {
            // The row stays lit while the pointer is in its submenu.
            self.hover = self.sub;
        }
    }

    /// Returns true if the click hit an item.
    pub fn mouse_up(&mut self, x: f32, y: f32) -> bool {
        if self.closing.is_some() || self.flash.is_some() {
            return true;
        }
        match self.item_at(x, y) {
            Some(i) => {
                self.hover = Some(i);
                if !self.entries[i].has_submenu() {
                    self.flash = Some((i, 0.0));
                } else {
                    self.sync_sub(false);
                }
                true
            }
            None => false,
        }
    }

    pub fn key(&mut self, key: Key) {
        if self.closing.is_some() || self.flash.is_some() {
            return;
        }
        let selectable: Vec<usize> =
            self.entries.iter().enumerate().filter(|(_, e)| !e.separator && e.enabled).map(|(i, _)| i).collect();
        if selectable.is_empty() {
            return;
        }
        let pos = self.hover.and_then(|h| selectable.iter().position(|&i| i == h));
        match key {
            Key::Down => {
                self.hover = Some(match pos {
                    Some(p) => selectable[(p + 1).min(selectable.len() - 1)],
                    None => selectable[0],
                })
            }
            Key::Up => {
                self.hover = Some(match pos {
                    Some(p) => selectable[p.saturating_sub(1)],
                    None => selectable[selectable.len() - 1],
                })
            }
            Key::Home => self.hover = selectable.first().copied(),
            Key::End => self.hover = selectable.last().copied(),
            Key::Enter | Key::Right => {
                if let Some(h) = self.hover {
                    if self.entries[h].has_submenu() {
                        self.open_sub(h, true);
                    } else if key == Key::Enter {
                        self.flash = Some((h, 0.0));
                    }
                }
            }
            _ => {}
        }
        if matches!(key, Key::Down | Key::Up | Key::Home | Key::End)
            && let Some(h) = self.hover
        {
            self.reveal_row(h);
            self.sync_sub(true);
        }
    }

    /// Whether Right would open a submenu instead of moving to the next menu.
    pub fn right_opens(&self) -> bool {
        self.hover.is_some_and(|h| self.entries[h].has_submenu())
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let s = self.scale;
        let dark = ctx.theme.dark;
        let a = self.alpha();
        if a <= 0.0 {
            return;
        }
        let (ox, oy) = self.body_offset();
        let (bx, by, bw, bh) = (ox as f32, oy as f32, self.body_w, self.body_h);
        let shape = Shape { x: bx, y: by, w: bw, h: bh, r: RADIUS * s };
        sheet(pm, ctx, self.backdrop.as_ref(), shape, s);

        let fs = FONT * s;
        let (rows, above, below) = self.visible();
        let mut arrow = |y: f32, up: bool| {
            let (cx, cy, r) = (bx + bw / 2.0, y + ITEM_H * s / 2.0, 4.0 * s);
            let d = if up { r / 2.0 } else { -r / 2.0 };
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(cx - r, cy + d);
            pb.line_to(cx, cy - d);
            pb.line_to(cx + r, cy + d);
            if let Some(p) = pb.finish() {
                gfx::stroke_round(pm, &p, text_color(dark), 1.4 * s);
            }
        };
        if above {
            arrow(by + VPAD * s, true);
        }
        if below {
            arrow(by + bh - (VPAD + ITEM_H) * s, false);
        }
        for (i, y, _) in rows {
            let e = &self.entries[i];
            let cy = by + y;
            if e.separator {
                let t = s.max(1.0).round();
                let ly = (cy + (SEP_H * s - t) / 2.0).round();
                gfx::fill_rect(pm, bx + SEP_INSET * s, ly, bw - 2.0 * SEP_INSET * s, t, separator(dark));
                continue;
            }
            let left = (self.shift + text_left(e, self.icons[i])) * s;
            if e.header {
                let hs = HEADER_FONT * s;
                let base = (cy + HEADER_MID * s + ctx.text.cap_height(hs) / 2.0).round();
                let label = ctx.text.ellipsize(&e.label, hs, Weight::Bold, bw - left - RIGHT * s);
                ctx.text.draw(pm, &label, (bx + left).round(), base, hs, Weight::Bold, faint(dark), None);
                continue;
            }
            let h = ITEM_H * s;
            let flash_off = matches!(self.flash, Some((fi, t)) if fi == i && t < FLASH / 2.0);
            // With its submenu open the row turns grey; the accent moves there.
            let parent = self.sub == Some(i);
            let lit = self.hover == Some(i) && e.enabled && !flash_off && !parent;
            if (lit || parent)
                && let Some(p) = gfx::squircle(bx + INSET * s, cy.round(), bw - 2.0 * INSET * s, h.round(), SEL_RADIUS * s)
            {
                gfx::fill(pm, &p, if parent { parent_row(dark) } else { selection(dark) });
            }
            let color = if lit {
                rgba(255, 255, 255, 1.0)
            } else if e.enabled {
                text_color(dark)
            } else {
                disabled(dark)
            };
            let base = (cy + h / 2.0 + ctx.text.cap_height(fs) / 2.0).round();
            if e.checked {
                let g = 11.0 * s;
                glyphs::checkmark(pm, (bx + CHECK_X * s - g / 2.0).round(), cy + (h - g) / 2.0, g, color);
            }
            let mid = (bx + (self.shift + ICON_X) * s, cy + h / 2.0);
            match &e.icon {
                Some(Icon::Symbol(sym)) => {
                    let g = ICON * s;
                    symbols::draw(pm, *sym, (mid.0 - g / 2.0).round(), (mid.1 - g / 2.0).round(), g, color);
                }
                Some(Icon::Image(img)) => {
                    let g = (PICTURE * s).round();
                    img.draw(pm, (mid.0 - g / 2.0).round(), (mid.1 - g / 2.0).round(), g, if e.enabled { 1.0 } else { 0.4 }, false);
                }
                None => {}
            }
            let short = if e.shortcut.is_empty() { 0.0 } else { ctx.text.measure(&e.shortcut, fs, Weight::Regular) + 8.0 * s };
            let tail = if e.has_submenu() { CHEVRON * s } else { short };
            let max_label = bw - left - RIGHT * s - tail;
            let label = ctx.text.ellipsize(&e.label, fs, Weight::Regular, max_label);
            ctx.text.draw(pm, &label, (bx + left).round(), base, fs, Weight::Regular, color, None);
            if !e.shortcut.is_empty() {
                let sw = ctx.text.measure(&e.shortcut, fs, Weight::Regular);
                let sc = if lit { rgba(255, 255, 255, 0.85) } else { faint(dark) };
                ctx.text.draw(pm, &e.shortcut, (bx + bw - RIGHT * s - sw).round(), base, fs, Weight::Regular, sc, None);
            }
            if e.has_submenu() {
                let g = CHEVRON * s;
                glyphs::chevron_right(pm, bx + bw - (CHEVRON_RIGHT + CHEVRON) * s, cy + (h - g) / 2.0, g, color);
            }
        }
        // The glass cannot be drawn translucent, so the finished menu fades as a whole.
        crate::panel::fade_all(pm, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_at_once_and_fades_out_briefly() {
        let ctx = Ctx::new(crate::text::Text::bundled(), crate::theme::Theme { dark: true }, &crate::strings::Strings::EN);
        let mut m = PopupMenu::new(vec![MenuEntry::item("One", 1), MenuEntry::sep(), MenuEntry::item("Two", 2)], 0, 1.0, &ctx);
        assert!(!m.animating());
        assert_eq!(m.alpha(), 1.0);
        assert_eq!(m.body_size().1, (2.0 * VPAD + 2.0 * ITEM_H + SEP_H).ceil());
        m.close();
        m.update(0.1);
        assert!(m.animating() && !m.finished());
        m.update(0.11);
        assert!(m.finished());
    }

    fn ctx() -> Ctx {
        Ctx::new(crate::text::Text::bundled(), crate::theme::Theme { dark: true }, &crate::strings::Strings::EN)
    }

    /// Centre of row `i`, window px.
    fn at(m: &PopupMenu, i: usize) -> (f32, f32) {
        let (ox, oy) = m.body_offset();
        let r = m.visible().0.into_iter().find(|r| r.0 == i).unwrap();
        (ox as f32 + 40.0, oy as f32 + r.1 + r.2 / 2.0)
    }

    fn with_sub() -> PopupMenu {
        let kids = vec![MenuEntry::item("Left", 10), MenuEntry::item("Right", 11)];
        PopupMenu::new(vec![MenuEntry::item("One", 1), MenuEntry::item("Move", 0).submenu(kids), MenuEntry::item("Two", 2)], 0, 1.0, &ctx())
    }

    #[test]
    fn a_long_window_title_does_not_widen_the_menu_past_its_limit() {
        let m = PopupMenu::new(vec![MenuEntry::item("w".repeat(500), 1)], 0, 1.5, &ctx());
        assert_eq!(m.body_size().0, MAX_W * 1.5);
    }

    #[test]
    fn hovering_a_row_opens_its_submenu_and_the_way_there_keeps_it() {
        let mut m = with_sub();
        let (x, y) = at(&m, 1);
        m.mouse_move(x, y);
        assert!(matches!(m.events[..], [MenuEvent::Submenu { row: 1, keyboard: false, .. }]));
        m.events.clear();
        // Diagonally right and down, over row 2.
        m.mouse_move(x + 20.0, y + 21.0);
        assert!(m.events.is_empty());
        m.mouse_leave();
        assert_eq!(m.hover, Some(1));
        // Straight down onto row 2 closes it.
        let (x2, y2) = at(&m, 2);
        m.mouse_move(x2, y2 - 4.0);
        assert_eq!(m.events, [MenuEvent::CloseSubmenu]);
        assert_eq!(m.submenu_row(), None);
    }

    #[test]
    fn only_sections_with_an_icon_indent_their_rows() {
        let rows = [
            MenuEntry::item("Open", 1).icon(Symbol::Open),
            MenuEntry::item("Open With", 2),
            MenuEntry::sep(),
            MenuEntry::header("More"),
            MenuEntry::item("Plain", 3),
        ];
        assert_eq!(icon_sections(&rows), [true, true, true, false, false]);
        assert_eq!(text_left(&rows[1], true), LEFT_ICON);
        let m = PopupMenu::new(rows.to_vec(), 0, 1.0, &ctx());
        // A title is not a command.
        let (x, y) = at(&m, 3);
        assert_eq!(m.item_at(x, y), None);
    }

    #[test]
    fn a_lazy_row_opens_before_its_rows_are_known() {
        let mut m = PopupMenu::new(vec![MenuEntry::item("Open With", 7).lazy()], 0, 1.0, &ctx());
        let (x, y) = at(&m, 0);
        m.mouse_move(x, y);
        assert!(matches!(m.events[..], [MenuEvent::Submenu { row: 0, .. }]));
        assert!(m.mouse_up(x, y) && m.flash.is_none());
        m.set_children(m.row_of(7).unwrap(), vec![MenuEntry::item("Notes", 8)]);
        assert_eq!(m.entry(0).unwrap().children.len(), 1);
    }

    #[test]
    fn typing_walks_through_rows_with_that_letter() {
        let rows = ["Copy", "Compress", "Rename", "Cut"].iter().enumerate().map(|(i, l)| MenuEntry::item(*l, i as u32).enabled(i != 1));
        let mut m = PopupMenu::new(rows.collect(), 0, 1.0, &ctx());
        let mut seen = Vec::new();
        for _ in 0..3 {
            m.type_select('c');
            seen.push(m.hover);
        }
        assert_eq!(seen, [Some(0), Some(3), Some(0)]);
        m.type_select('z');
        assert_eq!(m.hover, Some(0));
        m.key(Key::End);
        assert_eq!(m.hover, Some(3));
    }

    #[test]
    fn a_click_on_a_submenu_row_picks_nothing() {
        let mut m = with_sub();
        let (x, y) = at(&m, 1);
        assert!(m.mouse_up(x, y));
        m.update(1.0);
        assert!(!m.events.iter().any(|e| matches!(e, MenuEvent::Pick(_))));
    }

    #[test]
    fn the_keyboard_opens_submenus_only_on_right_or_enter() {
        let mut m = with_sub();
        m.key(Key::Down);
        m.key(Key::Down);
        assert!(m.events.is_empty() && m.right_opens());
        m.key(Key::Right);
        assert!(matches!(m.events[..], [MenuEvent::Submenu { row: 1, keyboard: true, .. }]));
    }

    #[test]
    fn a_menu_taller_than_the_screen_scrolls_to_its_last_row() {
        let rows: Vec<MenuEntry> = (0..60).map(|i| MenuEntry::item(format!("Row {i}"), i)).collect();
        let mut m = PopupMenu::new(rows, 0, 1.0, &ctx());
        m.limit_height(400.0);
        assert_eq!(m.body_size().1, 400.0);
        let (rows, above, below) = m.visible();
        assert!(!above && below && rows.len() < 60);
        for (_, y, h) in rows {
            assert!(y >= 0.0 && y + h <= 400.0);
        }
        // Rest on the lower arrow.
        let (ox, oy) = m.body_offset();
        m.mouse_move(ox as f32 + 50.0, oy as f32 + 390.0);
        for _ in 0..600 {
            m.update(1.0 / 60.0);
        }
        let (rows, above, below) = m.visible();
        assert!(above && !below && !m.animating());
        assert_eq!(rows.last().unwrap().0, 59);
        // And back with the keyboard: the selection is always on screen.
        m.hover = None;
        for _ in 0..60 {
            m.key(Key::Up);
            assert!(m.visible().0.iter().any(|r| Some(r.0) == m.hover));
        }
        assert_eq!((m.hover, m.top), (Some(0), 0));
    }
}
