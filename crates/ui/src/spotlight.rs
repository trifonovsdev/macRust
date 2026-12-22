//! The search panel: a text field with live results under it.

use std::cell::RefCell;
use std::rc::Rc;

use tiny_skia::{FillRule, Mask, Pixmap, Transform};

use crate::anim::{Spring, Tween, smoothstep};
use crate::gfx::{self, Image, rgba};
use crate::text::Weight;
use crate::{Ctx, Key, Mods, WinRect, glyphs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Glyph {
    App,
    Folder,
    Document,
    Calculator,
    Web,
    Settings,
}

#[derive(Clone)]
pub struct Row {
    pub title: String,
    pub subtitle: String,
    pub icon: Option<Rc<Image>>,
    pub glyph: Glyph,
}

#[derive(Debug, PartialEq)]
pub enum SpotEvent {
    Query(String),
    Run(usize),
    /// Ctrl+Enter: show the item in its folder.
    Reveal(usize),
    Close,
}

#[derive(Clone, Copy, PartialEq)]
struct ChromeKey {
    w: u32,
    h: u32,
    scale: u32,
    body_h: i32,
    corner: u8,
    dark: bool,
}

/// Target size and list rect.
type MaskKey = (ChromeKey, u32);

// Points.
const BODY_W: f32 = 680.0;
const FIELD_H: f32 = 54.0;
const ROW_H: f32 = 44.0;
const MAX_ROWS: usize = 8;
const LIST_PAD: f32 = 6.0;
const RADIUS: f32 = 20.0;
const MARGIN_X: f32 = 44.0;
const MARGIN_TOP: f32 = 30.0;
const MARGIN_BOTTOM: f32 = 70.0;
const QUERY_FONT: f32 = 22.0;
const BLINK: f32 = 0.53;
/// Open and close are timed curves, not a spring: the opening spring
/// overshot past 1, so the panel flipped between the crisp body and the
/// resampled layer on its last frames, a visible twitch.
const OPEN_S: f32 = 0.2;
const CLOSE_S: f32 = 0.15;

pub(crate) mod reveal;
use reveal::Pose;

pub struct Spotlight {
    scale: f32,
    screen_w: f32,
    screen_h: f32,
    query: Vec<char>,
    caret: usize,
    all_selected: bool,
    rows: Vec<Row>,
    sel: usize,
    visible: bool,
    reduce_motion: bool,
    open: Tween,
    list: Spring,
    /// Independent of count: eight results must not morph the corners
    /// eight times faster than a single result.
    corner: Spring,
    hl: Spring,
    scroll: Spring,
    blink: f32,
    layer: RefCell<Option<Pixmap>>,
    /// Shadow, panel and separator for one (target size, origin, height, theme).
    chrome: RefCell<Option<(ChromeKey, Pixmap)>>,
    /// Clip of the result list for icons and the highlight.
    list_mask: RefCell<Option<(MaskKey, Mask)>>,
    pub events: Vec<SpotEvent>,
}

impl Spotlight {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            screen_w: 1920.0,
            screen_h: 1080.0,
            query: Vec::new(),
            caret: 0,
            all_selected: false,
            rows: Vec::new(),
            sel: 0,
            visible: false,
            reduce_motion: false,
            open: Tween::new(0.0),
            list: Spring::new(0.0, 0.25, 1.0).epsilon(0.002),
            corner: Spring::new(0.0, 0.25, 1.0).epsilon(0.002),
            hl: Spring::new(0.0, 0.16, 1.0).epsilon(0.002),
            scroll: Spring::new(0.0, 0.22, 1.0).epsilon(0.002),
            blink: 0.0,
            layer: RefCell::new(None),
            chrome: RefCell::new(None),
            list_mask: RefCell::new(None),
            events: Vec::new(),
        }
    }

    pub fn set_screen(&mut self, w: f32, h: f32, scale: f32) {
        self.screen_w = w;
        self.screen_h = h;
        self.scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    }

    pub fn window_rect(&self) -> WinRect {
        let s = self.scale;
        let w = ((BODY_W + 2.0 * MARGIN_X) * s).ceil();
        let h = ((MARGIN_TOP + FIELD_H + 1.0 + MAX_ROWS as f32 * ROW_H + 2.0 * LIST_PAD + MARGIN_BOTTOM) * s).ceil();
        WinRect {
            x: ((self.screen_w - w) / 2.0).round() as i32,
            y: (self.screen_h * 0.2 - MARGIN_TOP * s).round() as i32,
            w: w as i32,
            h: h as i32,
        }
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
            self.finish_results();
        }
    }

    fn finish_results(&mut self) {
        self.list.snap(self.list.target);
        self.corner.snap(self.corner.target);
        self.hl.snap(self.hl.target);
        self.scroll.snap(self.scroll.target);
    }

    fn reveal(&mut self, to: f32, duration: f32) {
        let remaining = (self.open.value - to).abs();
        if self.reduce_motion || remaining == 0.0 {
            self.open.snap(to);
        } else {
            // Reverse from the last displayed pose. Short legs finish sooner
            // without a high initial velocity or overshooting either endpoint.
            self.open.to(to, duration * remaining.sqrt(), smoothstep);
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
        self.all_selected = !self.query.is_empty();
        self.caret = self.query.len();
        self.blink = 0.0;
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.reveal(0.0, CLOSE_S);
        if !self.shown() {
            self.finish_results();
        }
    }

    pub fn query(&self) -> String {
        self.query.iter().collect()
    }

    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.sel = 0;
        self.hl.snap(0.0);
        self.scroll.snap(0.0);
        let count = self.rows.len().min(MAX_ROWS) as f32;
        self.list.to(count);
        self.corner.to(f32::from(count > 0.0));
        if self.reduce_motion || !self.shown() {
            self.finish_results();
        }
    }

    /// Replaces the icon of a row once it is loaded.
    pub fn set_row_icon(&mut self, row: usize, icon: Rc<Image>) {
        if let Some(r) = self.rows.get_mut(row) {
            r.icon = Some(icon);
        }
    }

    pub fn selected(&self) -> Option<usize> {
        (!self.rows.is_empty()).then_some(self.sel)
    }

    pub fn animating(&self) -> bool {
        !self.open.settled()
            || (self.visible && (!self.list.settled() || !self.corner.settled() || !self.hl.settled() || !self.scroll.settled()))
    }

    pub fn update(&mut self, dt: f32) {
        self.open.step(dt);
        // Keep the content still during the fade. Once hidden, the native
        // host won't tick us again, so no outstanding spring may keep it busy.
        if !self.visible {
            if self.open.settled() {
                self.finish_results();
            }
            return;
        }
        self.list.step(dt);
        self.corner.step(dt);
        self.hl.step(dt);
        self.scroll.step(dt);
        self.blink += dt;
    }

    pub fn caret_visible(&self) -> bool {
        self.shown() && (self.blink < BLINK || ((self.blink / BLINK) as u32).is_multiple_of(2))
    }

    fn select(&mut self, i: usize) {
        if self.rows.is_empty() {
            return;
        }
        self.sel = i.min(self.rows.len() - 1);
        self.hl.to(self.sel as f32);
        let top = self.scroll.target;
        let max = MAX_ROWS as f32;
        if (self.sel as f32) < top {
            self.scroll.to(self.sel as f32);
        } else if self.sel as f32 > top + max - 1.0 {
            self.scroll.to(self.sel as f32 - max + 1.0);
        }
        if self.reduce_motion {
            self.hl.snap(self.hl.target);
            self.scroll.snap(self.scroll.target);
        }
    }

    fn edited(&mut self) {
        self.blink = 0.0;
        if matches!(self.events.last(), Some(SpotEvent::Query(_))) {
            self.events.pop();
        }
        self.events.push(SpotEvent::Query(self.query()));
    }

    fn delete_selection(&mut self) -> bool {
        if self.all_selected {
            self.query.clear();
            self.caret = 0;
            self.all_selected = false;
            return true;
        }
        false
    }

    pub fn char_input(&mut self, c: char) {
        if !self.visible || c.is_control() {
            return;
        }
        self.delete_selection();
        self.query.insert(self.caret, c);
        self.caret += 1;
        self.edited();
    }

    fn word_left(&self) -> usize {
        let mut i = self.caret;
        while i > 0 && self.query[i - 1] == ' ' {
            i -= 1;
        }
        while i > 0 && self.query[i - 1] != ' ' {
            i -= 1;
        }
        i
    }

    fn word_right(&self) -> usize {
        let n = self.query.len();
        let mut i = self.caret;
        while i < n && self.query[i] == ' ' {
            i += 1;
        }
        while i < n && self.query[i] != ' ' {
            i += 1;
        }
        i
    }

    pub fn key(&mut self, key: Key, mods: Mods) {
        if !self.visible {
            return;
        }
        self.blink = 0.0;
        match key {
            Key::Escape => {
                if self.query.is_empty() {
                    self.events.push(SpotEvent::Close);
                } else {
                    self.query.clear();
                    self.caret = 0;
                    self.all_selected = false;
                    self.edited();
                }
            }
            Key::Enter => {
                if let Some(i) = self.selected() {
                    self.events.push(if mods.ctrl { SpotEvent::Reveal(i) } else { SpotEvent::Run(i) });
                }
            }
            Key::Up => self.select(self.sel.saturating_sub(1)),
            Key::Down => self.select(self.sel + 1),
            Key::PageUp => self.select(self.sel.saturating_sub(MAX_ROWS)),
            Key::PageDown => self.select(self.sel + MAX_ROWS),
            Key::Tab => self.select(if mods.shift { self.sel.saturating_sub(1) } else { self.sel + 1 }),
            Key::Left => {
                self.all_selected = false;
                self.caret = if mods.ctrl { self.word_left() } else { self.caret.saturating_sub(1) };
            }
            Key::Right => {
                self.all_selected = false;
                self.caret = if mods.ctrl { self.word_right() } else { (self.caret + 1).min(self.query.len()) };
            }
            Key::Home => {
                self.all_selected = false;
                self.caret = 0;
            }
            Key::End => {
                self.all_selected = false;
                self.caret = self.query.len();
            }
            Key::SelectAll => self.all_selected = !self.query.is_empty(),
            Key::Backspace => {
                if !self.delete_selection() {
                    let from = if mods.ctrl { self.word_left() } else { self.caret.saturating_sub(1) };
                    if from == self.caret {
                        return;
                    }
                    self.query.drain(from..self.caret);
                    self.caret = from;
                }
                self.edited();
            }
            Key::Delete => {
                if !self.delete_selection() {
                    let to = if mods.ctrl { self.word_right() } else { (self.caret + 1).min(self.query.len()) };
                    if to == self.caret {
                        return;
                    }
                    self.query.drain(self.caret..to);
                }
                self.edited();
            }
        }
    }

    fn body_origin(&self) -> (f32, f32) {
        ((MARGIN_X * self.scale).round(), (MARGIN_TOP * self.scale).round())
    }

    fn pose(&self) -> Pose {
        let (x, y) = self.body_origin();
        Pose::new(x + BODY_W * self.scale * 0.5, y, self.scale, self.open.value)
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let s = self.scale;
        let (bx, by) = self.body_origin();
        if x < bx || x > bx + BODY_W * s {
            return None;
        }
        let list_top = by + (FIELD_H * s).round() + s.max(1.0).round() + LIST_PAD * s;
        let shown = self.list.value.min(MAX_ROWS as f32);
        let rel = (y - list_top) / (ROW_H * s);
        if rel < 0.0 || rel >= shown || y >= by + self.body_height() - 2.0 {
            return None;
        }
        let i = (rel + self.scroll.value).floor() as usize;
        (i < self.rows.len()).then_some(i)
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        let (x, y) = self.pose().inverse(x, y);
        if self.visible && let Some(i) = self.row_at(x, y)
            && i != self.sel
        {
            self.select(i);
        }
    }

    /// Returns false when the click landed outside the panel (the host closes it).
    pub fn mouse_down(&mut self, x: f32, y: f32, ctx: &Ctx) -> bool {
        if !self.visible {
            return false;
        }
        let (x, y) = self.pose().inverse(x, y);
        let s = self.scale;
        let (bx, by) = self.body_origin();
        if let Some(i) = self.row_at(x, y) {
            self.select(i);
            self.events.push(SpotEvent::Run(i));
            return true;
        }
        let in_field = x >= bx && x <= bx + BODY_W * s && y >= by && y <= by + FIELD_H * s;
        if in_field {
            let fs = QUERY_FONT * s;
            let tx = bx + 52.0 * s;
            let mut best = (f32::MAX, self.query.len());
            for i in 0..=self.query.len() {
                let w: String = self.query[..i].iter().collect();
                let d = (tx + ctx.text.measure(&w, fs, Weight::Regular) - x).abs();
                if d < best.0 {
                    best = (d, i);
                }
            }
            self.caret = best.1;
            self.all_selected = false;
            self.blink = 0.0;
            return true;
        }
        let body_h = self.body_height();
        x >= bx && x <= bx + BODY_W * s && y >= by && y <= by + body_h
    }

    pub fn wheel(&mut self, delta: f32) {
        if !self.visible {
            return;
        }
        let step = if delta > 0.0 { -1i32 } else { 1 };
        let next = (self.sel as i32 + step * 3).clamp(0, self.rows.len().saturating_sub(1) as i32);
        self.select(next as usize);
    }

    fn body_height(&self) -> f32 {
        let s = self.scale;
        let rows = self.list.value.clamp(0.0, MAX_ROWS as f32);
        let list = rows * ROW_H + (1.0 + 2.0 * LIST_PAD) * rows.min(1.0);
        ((FIELD_H + list) * s).round()
    }

    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        if self.open.value <= 0.0 {
            pm.data_mut().fill(0);
            return;
        }
        let (_, by) = self.body_origin();
        let bh = self.body_height();
        let height = ((by + bh + MARGIN_BOTTOM * self.scale).ceil() as u32).min(pm.height());
        let key = ChromeKey {
            w: pm.width(),
            h: height,
            scale: self.scale.to_bits(),
            body_h: bh as i32,
            corner: (self.corner.value * 255.0).round() as u8,
            dark: ctx.theme.dark,
        };
        if self.open.value >= 1.0 {
            self.draw_body(pm, ctx, key);
            return;
        }

        // Keep the layer in the *same* pixel space as the settled surface,
        // including the shadow. Crop unused rows, never translate its origin.
        let mut layer = self.layer.borrow_mut();
        let layer_h = if self.list.settled() && self.rows.is_empty() { height } else { pm.height() };
        if layer.as_ref().is_none_or(|l| l.width() != key.w || l.height() != layer_h) {
            *layer = Pixmap::new(key.w, layer_h);
        }
        let Some(l) = layer.as_mut() else {
            pm.data_mut().fill(0);
            return;
        };
        self.draw_body(l, ctx, key);
        self.pose().draw(l, height, pm);
    }

    fn draw_body(&self, pm: &mut Pixmap, ctx: &Ctx, key: ChromeKey) {
        let s = self.scale;
        let th = ctx.theme;
        let (bx, by) = self.body_origin();
        let bw = BODY_W * s;
        let bh = key.body_h as f32;
        let fh = FIELD_H * s;
        let pill = fh.round() * 0.5;
        let t = f32::from(key.corner) / 255.0;
        let shape = |inset: f32| gfx::morphing_capsule(
            bx + inset, by + inset, bw - 2.0 * inset, bh - 2.0 * inset, pill - inset, RADIUS * s - inset, t,
        );
        let separator = s.max(1.0).round();
        {
            let mut chrome = self.chrome.borrow_mut();
            if chrome.as_ref().is_none_or(|(k, _)| *k != key) {
                *chrome = Pixmap::new(key.w, key.h).map(|mut c| {
                    // The broad blur doesn't need a different texture for
                    // each subpixel of the morph. Keep its cache bounded.
                    let r = pill + (RADIUS * s - pill) * t;
                    ctx.shadow(RADIUS * s, 26.0 * s).draw(&mut c, bx, by + 16.0 * s, bw, bh, gfx::fade(th.shadow(), 1.1));
                    ctx.shadow(r.round(), 1.5 * s).draw(&mut c, bx, by, bw, bh, rgba(0, 0, 0, 0.1));
                    reveal::feather_shadow(&mut c, s);
                    if let Some(p) = shape(0.0) {
                        gfx::fill(&mut c, &p, th.panel());
                        gfx::stroke(&mut c, &p, th.panel_border(), 1.0);
                        gfx::glass_edge(&mut c, &p, s.max(1.0), th.dark, if th.dark { 0.65 } else { 0.80 });
                    }
                    if th.dark && let Some(p) = shape(1.0) {
                        gfx::stroke(&mut c, &p, th.panel_rim(), 1.0);
                    }
                    let extra = bh - fh.round();
                    if extra > separator {
                        // Do not draw the full-width rule through the corners
                        // while the first row is only a few pixels high.
                        let inset = (RADIUS * s * 1.55 - extra).max(0.0);
                        gfx::fill_rect(&mut c, bx + inset, by + fh.round(), bw - 2.0 * inset, separator, gfx::fade(th.separator(), t));
                    }
                    let gs = 21.0 * s;
                    glyphs::magnifier(&mut c, bx + 18.0 * s, by + fh / 2.0 - gs / 2.0, gs, th.secondary());
                    (key, c)
                });
            }
            let Some((_, c)) = chrome.as_ref() else {
                pm.data_mut().fill(0);
                return;
            };
            let (body, rest) = pm.data_mut().split_at_mut(c.data().len());
            body.copy_from_slice(c.data());
            rest.fill(0);
        }

        // Field.
        let fs = QUERY_FONT * s;
        let tx = bx + 52.0 * s;
        let base = (by + fh / 2.0 + ctx.text.cap_height(fs) / 2.0).round();
        let clip = Some((tx as i32, by as i32, (bx + bw - 16.0 * s) as i32, (by + fh) as i32));
        if self.query.is_empty() {
            ctx.text.draw(pm, ctx.strings.search_placeholder, tx, base, fs, Weight::Regular, th.field_placeholder(), clip);
        } else {
            let q = self.query();
            if self.all_selected {
                let w = ctx.text.measure(&q, fs, Weight::Regular).min(bx + bw - 16.0 * s - tx);
                if let Some(p) = gfx::squircle(tx - 1.0 * s, by + fh / 2.0 - 15.0 * s, w + 2.0 * s, 30.0 * s, 3.0 * s) {
                    gfx::fill(pm, &p, gfx::fade(th.accent(), 0.3));
                }
            }
            ctx.text.draw(pm, &q, tx, base, fs, Weight::Regular, th.label(), clip);
        }
        if self.caret_visible() && !self.all_selected {
            let pre: String = self.query[..self.caret].iter().collect();
            let cx = (tx + ctx.text.measure(&pre, fs, Weight::Regular)).min(bx + bw - 16.0 * s).round();
            gfx::fill_rect(pm, cx, by + fh / 2.0 - 13.0 * s, (2.0 * s).round().max(2.0), 26.0 * s, th.accent());
        }

        // Results, clipped to the list area while it grows or scrolls.
        if bh - fh.round() <= separator + 2.0 || self.rows.is_empty() {
            return;
        }
        let (lx0, ly0) = (bx as i32, (by + fh.round() + separator) as i32);
        let (lx1, ly1) = ((bx + bw) as i32, (by + bh - 2.0).round() as i32);
        let mkey = (key, pm.height());
        let mut masks = self.list_mask.borrow_mut();
        if masks.as_ref().is_none_or(|(k, _)| *k != mkey) {
            *masks = Mask::new(pm.width(), pm.height()).and_then(|mut m| {
                m.fill_path(&shape(1.0)?, FillRule::Winding, true, Transform::identity());
                let offset = |y: i32| y.clamp(0, pm.height() as i32) as usize * pm.width() as usize;
                m.data_mut()[..offset(ly0)].fill(0);
                m.data_mut()[offset(ly1)..].fill(0);
                Some((mkey, m))
            });
        }
        let mask = masks.as_ref().map(|(_, m)| m);
        let clip = Some((lx0, ly0, lx1, ly1));
        let rh = ROW_H * s;
        let top = ly0 as f32 + LIST_PAD * s;
        let scroll = self.scroll.value;
        let hy = top + (self.hl.value - scroll) * rh;
        if let Some(p) = gfx::squircle(bx + 8.0 * s, hy, bw - 16.0 * s, rh, 9.0 * s) {
            pm.fill_path(&p, &gfx::paint(th.accent()), FillRule::Winding, Transform::identity(), mask);
        }
        let first = scroll.floor().max(0.0) as usize;
        let last = ((scroll + MAX_ROWS as f32 + 1.0).ceil() as usize).min(self.rows.len());
        let mut tile: Option<Pixmap> = None;
        for i in first..last {
            let row = &self.rows[i];
            let y = top + (i as f32 - scroll) * rh;
            if y > ly1 as f32 || y + rh < ly0 as f32 {
                continue;
            }
            let lit = i == self.sel;
            let isz = 30.0 * s;
            let (ix, iy) = (bx + 18.0 * s, (y + rh / 2.0 - isz / 2.0).round());
            let inside = iy >= ly0 as f32 && iy + isz <= ly1 as f32;
            // Glyph icons are drawn straight when fully visible, else via a small
            // tile so the mask can clip them.
            let icon = |target: &mut Pixmap, x: f32, y: f32| match &row.icon {
                Some(img) => img.draw(target, x, y, isz, 1.0, false),
                None => match row.glyph {
                    Glyph::App => glyphs::app_tile(target, x, y, isz),
                    Glyph::Folder => glyphs::folder(target, x, y, isz),
                    Glyph::Document => glyphs::document(target, x, y, isz),
                    Glyph::Calculator => glyphs::calculator(target, x, y, isz),
                    Glyph::Web => glyphs::globe(target, x, y, isz),
                    Glyph::Settings => glyphs::settings_tile(target, x, y, isz),
                },
            };
            if inside {
                icon(pm, ix, iy);
            } else {
                let n = (isz * 1.3).ceil() as u32;
                let t = tile.get_or_insert_with(|| Pixmap::new(n, n).expect("tile"));
                t.fill(tiny_skia::Color::TRANSPARENT);
                let off = isz * 0.15;
                icon(t, off, off);
                pm.draw_pixmap(0, 0, t.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::from_translate((ix - off).round(), (iy - off).round()), mask);
            }
            let title_c = if lit { rgba(255, 255, 255, 1.0) } else { th.label() };
            let sub_c = if lit { rgba(255, 255, 255, 0.78) } else { th.secondary() };
            let text_x = bx + 60.0 * s;
            let max_w = bw - 60.0 * s - 18.0 * s;
            let tfs = 14.5 * s;
            let sfs = 11.5 * s;
            let t = ctx.text.ellipsize(&row.title, tfs, Weight::Medium, max_w);
            if row.subtitle.is_empty() {
                let b = (y + rh / 2.0 + ctx.text.cap_height(tfs) / 2.0).round();
                ctx.text.draw(pm, &t, text_x, b, tfs, Weight::Medium, title_c, clip);
            } else {
                ctx.text.draw(pm, &t, text_x, (y + 19.0 * s).round(), tfs, Weight::Medium, title_c, clip);
                let sub = ctx.text.ellipsize(&row.subtitle, sfs, Weight::Regular, max_w);
                ctx.text.draw(pm, &sub, text_x, (y + 35.0 * s).round(), sfs, Weight::Regular, sub_c, clip);
            }
        }
    }
}

impl Default for Spotlight {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{strings::Strings, text::Text, theme::Theme};

    fn rows(count: usize) -> Vec<Row> {
        (0..count).map(|i| Row { title: format!("Item {i}"), subtitle: String::new(), icon: None, glyph: Glyph::App }).collect()
    }

    fn surface(sp: &Spotlight) -> Pixmap {
        let r = sp.window_rect();
        Pixmap::new(r.w as u32, r.h as u32).unwrap()
    }

    fn clear_edges(pm: &Pixmap) {
        let (w, h) = (pm.width(), pm.height());
        let clear = |x, y| pm.pixel(x, y).unwrap().alpha() == 0;
        assert!((0..w).all(|x| clear(x, 0) && clear(x, h - 1)));
        assert!((0..h).all(|y| clear(0, y) && clear(w - 1, y)));
    }

    #[test]
    fn rendered_handoff_has_no_offset_in_either_direction() {
        let mut ctx = Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::RU);
        let mut sp = Spotlight::new();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            sp.set_screen(1920.0, 1080.0, scale);
            ctx.theme.dark = !ctx.theme.dark;
            let mut pm = surface(&sp);
            let sample = |sp: &Spotlight, pm: &mut Pixmap| {
                sp.draw(pm, &ctx);
                clear_edges(pm);
                let line = (57.0 * scale) as u32;
                let mid = pm.width() / 2;
                let peak = pm.pixel(mid, line).unwrap().alpha();
                assert!(peak > 240);
                let inside = |x, y| pm.pixel(x, y).unwrap().alpha() > peak / 2;
                let x = (0..mid).find(|&x| inside(x, line)).unwrap();
                let y = (0..line).find(|&y| inside(mid, y)).unwrap();
                (x, y)
            };
            sp.show();
            sp.update(OPEN_S - 1.0 / 120.0);
            let opening = sample(&sp, &mut pm);
            sp.update(2.0 / 120.0);
            let still = sample(&sp, &mut pm);
            sp.hide();
            sp.update(1.0 / 120.0);
            let closing = sample(&sp, &mut pm);
            for (x, y) in [opening, closing] {
                assert!(x.abs_diff(still.0) <= 1 && y.abs_diff(still.1) <= 1, "scale={scale}: {x},{y} vs {still:?}");
            }
            sp.update(CLOSE_S);
            sp.draw(&mut pm, &ctx);
            assert!(pm.data().iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn corners_blend_in_both_directions_even_for_eight_results() {
        let ctx = Ctx::new(Text::bundled(), Theme { dark: true }, &Strings::EN);
        let mut sp = Spotlight::new();
        let mut pm = surface(&sp);
        sp.show();
        sp.update(OPEN_S);
        // Pixel contour through the top left corner, not just the input radius.
        let mut left = |sp: &Spotlight| {
            sp.draw(&mut pm, &ctx);
            (0..100u32).find(|&x| pm.pixel(x, 32).unwrap().alpha() > 127).unwrap()
        };
        let pill = left(&sp);
        let mut last = pill;
        for count in [8, 0] {
            sp.set_rows(rows(count));
            for _ in 0..28 {
                sp.update(1.0 / 120.0);
                let x = left(&sp);
                assert!(x.abs_diff(last) <= 1, "corner jumped {last} -> {x}");
                last = x;
            }
            if count > 0 {
                assert!(last + 3 <= pill);
            } else {
                assert!(last.abs_diff(pill) <= 1);
            }
        }
    }

    #[test]
    fn reversal_preserves_input_selection_and_live_results_then_sleeps() {
        let ctx = Ctx::new(Text::bundled(), Theme { dark: true }, &Strings::EN);
        let mut sp = Spotlight::new();
        sp.show();
        sp.char_input('ф');
        sp.char_input('а');
        assert_eq!(sp.events, [SpotEvent::Query("фа".into())]);
        sp.events.clear();
        sp.set_rows(rows(18));
        sp.key(Key::PageDown, Mods::default());
        sp.key(Key::Left, Mods::default());
        sp.update(0.055);
        for i in 0..100 {
            let before = (sp.open.value, sp.list.value, sp.scroll.value, sp.corner.value, sp.caret_visible());
            sp.hide();
            sp.hide();
            assert_eq!(before.0, sp.open.value);
            sp.char_input('!');
            sp.key(Key::Enter, Mods::default());
            sp.wheel(-1.0);
            assert!(!sp.mouse_down(70.0, 115.0, &ctx));
            assert!(sp.events.is_empty());
            sp.update(1.0 / 240.0);
            let closing = sp.open.value;
            assert!(closing > 0.0 && closing <= before.0);
            sp.show();
            sp.show();
            assert_eq!(closing, sp.open.value);
            assert_eq!((sp.list.value, sp.scroll.value, sp.corner.value, sp.caret_visible()), (before.1, before.2, before.3, before.4));
            assert_eq!(sp.selected(), Some(8));
            assert!(!sp.all_selected);
            assert_eq!(sp.caret, 1);
            sp.update(1.0 / [60.0, 120.0, 144.0, 240.0][i % 4]);
        }
        sp.char_input('т');
        assert_eq!(sp.query(), "фта");
        sp.set_rows(Vec::new());
        sp.update(0.016);
        sp.hide();
        sp.update(CLOSE_S);
        assert!(!sp.shown() && !sp.animating());
        sp.show();
        assert!(sp.all_selected);
        sp.hide();
        assert!(!sp.shown() && !sp.animating());
    }

    #[test]
    fn hit_testing_tracks_the_scaled_layer_and_live_dpi_changes() {
        let ctx = Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::EN);
        let mut sp = Spotlight::new();
        sp.set_rows(rows(12));
        sp.show();
        sp.update(0.065);
        for scale in [1.0, 1.25, 2.0] {
            sp.set_screen(2500.0, 1600.0, scale);
            let mut pm = surface(&sp);
            sp.draw(&mut pm, &ctx);
            clear_edges(&pm);
            let (bx, by) = sp.body_origin();
            let cx = bx + BODY_W * scale * 0.5;
            let row_end = by + (FIELD_H * scale).round() + scale.round() + (LIST_PAD + ROW_H) * scale;
            let y = by + (row_end - by - 0.5) * (0.96 + 0.04 * sp.open.value) + 7.0 * scale * (1.0 - sp.open.value);
            assert!(y > row_end);
            assert!(sp.mouse_down(cx, y, &ctx));
            assert_eq!(sp.events.pop(), Some(SpotEvent::Run(0)));
        }
        sp.set_reduce_motion(true);
        sp.key(Key::Escape, Mods::default());
        assert_eq!(sp.events.pop(), Some(SpotEvent::Close));
        sp.hide();
        assert!(!sp.shown() && !sp.animating());
    }

    #[test]
    fn reduced_motion_finishes_reveals_and_small_selection_moves() {
        let mut sp = Spotlight::new();
        sp.show();
        sp.update(0.016);
        assert!(sp.animating());
        sp.set_reduce_motion(true);
        assert!(!sp.animating());
        sp.set_rows(rows(12));
        sp.select(9);
        assert_eq!(sp.hl.value, 9.0);
        assert_eq!(sp.scroll.value, 2.0);
        assert!(!sp.animating());
        sp.hide();
        assert!(!sp.shown());
    }

    #[test]
    fn open_and_close_are_monotonic_and_end_exactly() {
        let mut sp = Spotlight::new();
        sp.show();
        let mut last = 0.0;
        for _ in 0..60 {
            sp.update(1.0 / 120.0);
            assert!(sp.open.value >= last && sp.open.value <= 1.0);
            last = sp.open.value;
        }
        assert_eq!(sp.open.value, 1.0);
        sp.hide();
        for _ in 0..60 {
            sp.update(1.0 / 120.0);
            assert!(sp.open.value <= last && sp.open.value >= 0.0);
            last = sp.open.value;
        }
        assert_eq!(sp.open.value, 0.0);
        assert!(!sp.shown());
    }
}
