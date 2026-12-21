//! Rendering of the file manager window. Content is drawn first and the
//! toolbar, headers and bars on top, so nothing scrolled needs clipping.

use tiny_skia::{Color, GradientStop, LinearGradient, Pixmap, Point, SpreadMode, Transform};

use super::art::{self, Dir, PlaceIcon};
use super::format;
use super::layout::{self, Columns, Frame, Grid, Rect, View};
use super::model::{self, Column, Entry, Listing};
use super::pixels;
use super::view::columns::Child;
use super::view::{Browser, Hit, IconSlot, Load, Section};
use crate::Ctx;
use crate::gfx::{self, Image, fade, rgba};
use crate::text::{Text, Weight};

/// Sidebar glass and its foreground text do not move with the selection.
pub(super) struct SidebarCache {
    glass: Pixmap,
    foreground: Pixmap,
    settled: Option<Pixmap>,
    scale: f32,
    dark: bool,
    active: bool,
    path: String,
    sections: Vec<Section>,
    hit: Hit,
    selected_y: Option<f32>,
}

struct PreviewSelection {
    name: String,
    kind: String,
    size: u64,
    modified: u64,
    dir: bool,
}

/// A single bounded raster per pane. The animated frames translate/fade
/// the ready layer; they do not scale photos, draw shadows and typeset the
/// same metadata 60 times a second.
pub(super) struct PreviewLayer {
    pm: Pixmap,
    scale: f32,
    dark: bool,
    view: View,
    path: String,
    selected_n: usize,
    selected: Option<PreviewSelection>,
    image_epoch: u64,
    date: format::Civil,
    tz: i64,
    media: f32,
}

impl PreviewLayer {
    fn new(pm: Pixmap, b: &Browser, dark: bool, media: f32) -> Self {
        Self {
            pm, scale: b.scale, dark, view: b.view,
            path: b.path.clone(), selected_n: b.list.selected_count(),
            selected: b.preview_entry().map(|e| PreviewSelection {
                name: e.name.clone(), kind: b.list.kinds.of(e).into(),
                size: e.size, modified: e.modified, dir: e.dir,
            }),
            image_epoch: b.image_epoch, date: b.now, tz: b.tz, media,
        }
    }

    fn matches(&self, b: &Browser, dark: bool, w: u32, h: u32, media: f32) -> bool {
        self.pm.width() == w && self.pm.height() == h && self.scale == b.scale && self.dark == dark
            && self.view == b.view && self.path == b.path && self.selected_n == b.list.selected_count()
            && self.image_epoch == b.image_epoch && self.date == b.now && self.tz == b.tz
            && self.media == media
            && match (&self.selected, b.preview_entry()) {
                (Some(a), Some(e)) => a.name == e.name && a.kind == b.list.kinds.of(e)
                    && a.size == e.size && a.modified == e.modified && a.dir == e.dir,
                (None, None) => true,
                _ => false,
            }
    }
}

fn layer_pixmap(old: Option<Pixmap>, w: u32, h: u32) -> Option<Pixmap> {
    if u64::from(w) * u64::from(h) > layout::PREVIEW_LAYER_PIXELS {
        return None;
    }
    old.filter(|p| p.width() == w && p.height() == h).or_else(|| Pixmap::new(w, h))
}

#[derive(Clone, Copy, PartialEq)]
struct SkinKey {
    w: u32,
    h: u32,
    scale: u32,
    dark: bool,
}

pub(super) struct GlassSkin {
    key: SkinKey,
    pm: Pixmap,
    pad: i32,
}

struct Pal {
    dark: bool,
    base: Color,
    content: Color,
    panel: Color,
    panel_edge: Color,
    stripe: Color,
    label: Color,
    secondary: Color,
    tertiary: Color,
    separator: Color,
    accent: Color,
    sel: Color,
    tile: Color,
    control: Color,
    control_edge: Color,
    control_on: Color,
    hover: Color,
    field: Color,
    text_sel: Color,
}

impl Pal {
    fn new(ctx: &Ctx, active: bool) -> Self {
        let t = &ctx.theme;
        let d = t.dark;
        let pick = |l: Color, dk: Color| if d { dk } else { l };
        let sel = pick(rgba(0, 99, 225, 1.0), rgba(0, 88, 208, 1.0));
        let sel_dim = pick(rgba(220, 220, 222, 1.0), rgba(70, 70, 74, 1.0));
        Self {
            dark: d,
            base: pick(rgba(245, 246, 249, 1.0), rgba(31, 32, 36, 1.0)),
            content: pick(rgba(255, 255, 255, 1.0), rgba(30, 30, 32, 1.0)),
            panel: pick(rgba(248, 249, 252, 1.0), rgba(48, 49, 54, 1.0)),
            panel_edge: pick(rgba(0, 0, 0, 0.07), rgba(255, 255, 255, 0.08)),
            stripe: pick(rgba(0, 0, 0, 0.04), rgba(255, 255, 255, 0.035)),
            label: t.label(),
            secondary: t.secondary(),
            tertiary: t.tertiary(),
            separator: t.separator(),
            accent: t.accent(),
            sel: if active { sel } else { sel_dim },
            tile: pick(rgba(0, 0, 0, 0.08), rgba(255, 255, 255, 0.12)),
            control: pick(rgba(255, 255, 255, 1.0), rgba(255, 255, 255, 0.16)),
            control_edge: pick(rgba(0, 0, 0, 0.08), rgba(255, 255, 255, 0.05)),
            control_on: pick(rgba(28, 33, 49, 0.09), rgba(255, 255, 255, 0.16)),
            hover: pick(rgba(0, 0, 0, 0.05), rgba(255, 255, 255, 0.07)),
            field: pick(rgba(255, 255, 255, 1.0), rgba(30, 30, 32, 1.0)),
            text_sel: pick(rgba(179, 215, 255, 1.0), rgba(63, 99, 139, 1.0)),
        }
    }

    /// Text on a selection: white when the window is active, else the label color.
    fn on_sel(&self, active: bool) -> Color {
        if active { rgba(255, 255, 255, 1.0) } else { self.label }
    }
}

fn rounded(pm: &mut Pixmap, r: Rect, radius: f32, c: Color) {
    if let Some(p) = gfx::surface(r.x, r.y, r.w, r.h, radius) {
        gfx::fill(pm, &p, c);
    }
}

/// The inset surface picks up cool ambient light at the top and a subtle
/// neutral shade along the lower edge. Use a single fill, not a blur pass.
fn glass_fill(pm: &mut Pixmap, r: Rect, radius: f32, top: Color, bottom: Color) {
    let Some(path) = gfx::surface(r.x, r.y, r.w, r.h, radius) else { return };
    let shader = LinearGradient::new(
        Point::from_xy(r.x, r.y), Point::from_xy(r.x + 0.10 * r.w, r.bottom()),
        vec![GradientStop::new(0.0, top), GradientStop::new(1.0, bottom)],
        SpreadMode::Pad, Transform::identity(),
    );
    if let Some(shader) = shader {
        gfx::fill_shader(pm, &path, shader);
    } else {
        gfx::fill(pm, &path, top);
    }
}

fn rounded_stroke(pm: &mut Pixmap, r: Rect, radius: f32, c: Color, w: f32) {
    if let Some(p) = gfx::surface(r.x + w / 2.0, r.y + w / 2.0, r.w - w, r.h - w, radius) {
        gfx::stroke(pm, &p, c, w);
    }
}

fn selection_pill(sb: Rect, y: f32, s: f32) -> Rect {
    Rect::new(sb.x + layout::SB_SEL_L * s, y - layout::SB_SEL_H * s * 0.5,
        sb.w - (layout::SB_SEL_L + layout::SB_SEL_R) * s, layout::SB_SEL_H * s)
}

fn snap(r: Rect) -> Rect {
    let x = r.x.round();
    let y = r.y.round();
    Rect::new(x, y, (r.x + r.w).round() - x, (r.y + r.h).round() - y)
}

/// Baseline that centers capital letters on `cy`.
fn baseline(text: &Text, cy: f32, size: f32) -> f32 {
    (cy + text.cap_height(size) / 2.0).round()
}

/// Cuts the middle of `s` so it fits, keeping its end (and so the
/// extension) visible, as Finder does: "Apple-iPhon…-250909.zip".
pub(super) fn ellipsize_middle(text: &Text, s: &str, size: f32, w: Weight, max_w: f32) -> String {
    if text.measure(s, size, w) <= max_w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let ell = text.measure("…", size, w);
    let budget = max_w - ell;
    if budget <= 0.0 {
        return "…".into();
    }
    let widths: Vec<f32> = chars.iter().map(|c| text.measure(c.encode_utf8(&mut [0; 4]), size, w)).collect();
    // Keep a little more of the head than of the tail.
    let (mut head, mut tail) = (0usize, 0usize);
    let (mut hw, mut tw) = (0.0f32, 0.0f32);
    loop {
        let take_head = hw <= tw * 1.2;
        let progressed = if take_head && head + tail < chars.len() && hw + tw + widths[head] <= budget {
            hw += widths[head];
            head += 1;
            true
        } else if head + tail < chars.len() && hw + tw + widths[chars.len() - 1 - tail] <= budget {
            tw += widths[chars.len() - 1 - tail];
            tail += 1;
            true
        } else if head + tail < chars.len() && hw + tw + widths[head] <= budget {
            hw += widths[head];
            head += 1;
            true
        } else {
            false
        };
        if !progressed {
            break;
        }
    }
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Up to two lines for an icon label: a long name breaks by characters
/// (preferring a break after a space, dash, underscore or dot) and the
/// second line is cut in the middle.
pub(super) fn label_lines(text: &Text, s: &str, size: f32, max_w: f32) -> Vec<String> {
    let w = Weight::Regular;
    if text.measure(s, size, w) <= max_w {
        return vec![s.to_string()];
    }
    let chars: Vec<char> = s.chars().collect();
    let mut x = 0.0;
    let mut fit = 0;
    for (i, c) in chars.iter().enumerate() {
        x += text.measure(c.encode_utf8(&mut [0; 4]), size, w);
        if x > max_w {
            break;
        }
        fit = i + 1;
    }
    let fit = fit.max(1);
    let soft = (fit * 2 / 5..fit).rev().find(|&i| matches!(chars[i], ' ' | '-' | '_' | '.')).map(|i| i + 1);
    let cut = soft.unwrap_or(fit);
    let first: String = chars[..cut].iter().collect::<String>().trim_end().to_string();
    let rest: String = chars[cut..].iter().collect::<String>().trim_start().to_string();
    let second = ellipsize_middle(text, &rest, size, w, max_w);
    vec![first, second]
}

impl Browser {
    pub fn draw(&self, pm: &mut Pixmap, ctx: &Ctx) {
        let f = self.frame();
        let p = Pal::new(ctx, self.active);
        // Opaque content is the majority of the surface. The sidebar layer
        // covers the rest, so there is no second window-sized compositing pass.
        pm.fill(p.content);
        self.draw_content(pm, ctx, &f, &p);
        if !self.editing() && self.motion.contents.value < 1.0 {
            // Keep the new content at its true click coordinates. A short
            // dissolve, rather than moving a stale clickable screenshot.
            let c = f.content;
            gfx::fill_rect(pm, c.x, c.y, c.w, c.h, fade(p.content, 0.21 * (1.0 - self.motion.contents.value)));
        }
        self.draw_toolbar(pm, ctx, &f, &p);
        if f.scope.h > 0.0 {
            self.draw_scope(pm, ctx, &f, &p);
        }
        if self.view == View::List {
            self.draw_header(pm, ctx, &f, &p);
        } else if self.scroll_y() > 0.0 {
            // Content scrolled under the toolbar gets an edge, as in Tahoe.
            gfx::fill_rect(pm, f.content.x, f.content.y, f.content.w, f.s.max(1.0).round(), p.separator);
        }
        if self.view != View::Columns && (f.preview.w > 0.0 || self.motion.inspector(false) > 0.0) {
            self.draw_inspector(pm, ctx, &f, &p);
        } else {
            self.preview_layer.borrow_mut().take();
        }
        self.draw_bottom(pm, ctx, &f, &p);
        self.draw_sidebar(pm, ctx, &f, &p);
        self.draw_lights(pm, &f, &p);
        if self.quick_look || self.look_phase > 0.0 {
            self.draw_quick_look(pm, ctx, &f, &p);
        } else {
            self.quick_look_layer.borrow_mut().take();
        }
    }

    fn icon_image(&self, e: &Entry) -> Option<&Image> {
        if e.dir {
            return Some(&self.art.folder);
        }
        let (key, size, thumb) = self.icon_key(e)?;
        match self.icons.get(&key) {
            Some(IconSlot::Ready(img)) => Some(img),
            _ if thumb => {
                // Until the thumbnail is in, show the type icon if we have it.
                let ext_key = format!("e{size}:{}", e.ext);
                match self.icons.get(&ext_key) {
                    Some(IconSlot::Ready(img)) => Some(img),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn draw_icon(&self, pm: &mut Pixmap, e: &Entry, x: f32, y: f32, size: f32, dark: bool) {
        match self.icon_image(e) {
            Some(img) => {
                // Thumbnails are not square: fit the larger side, center the other.
                let (iw, ih) = (img.base().width() as f32, img.base().height() as f32);
                let k = size / iw.max(ih);
                let (dw, dh) = (iw * k, ih * k);
                img.draw(pm, (x + (size - dw) / 2.0).round(), (y + (size - dh) / 2.0).round(), size.round(), 1.0, false);
            }
            None => {
                let doc = if dark { &self.art.document_dark } else { &self.art.document };
                doc.draw(pm, x.round(), y.round(), size.round(), 1.0, false);
            }
        }
    }

    fn draw_quick_look(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let sheet = f.quick_look();
        if sheet.h < 130.0 * s || sheet.w < 150.0 * s {
            return;
        }
        let phase = crate::anim::smoothstep(self.look_phase);
        let dy = ((1.0 - phase) * 12.0 * s).round() as i32;
        // A very large sheet stays functional without allocating an
        // animation layer or repeatedly repainting it during a reveal.
        let Some((w, h, pad)) = f.quick_look_layer() else {
            self.quick_look_layer.borrow_mut().take();
            if phase > 0.0 && let Some(e) = self.preview_entry() {
                pixels::dim(pm, phase * 0.24);
                self.paint_look_panel(pm, ctx, p, sheet, s, e, 1.0);
            }
            return;
        };
        let mut slot = self.quick_look_layer.borrow_mut();
        let valid = slot.as_ref().is_some_and(|c| {
            (!self.quick_look && c.pm.width() == w && c.pm.height() == h)
                || c.matches(self, p.dark, w, h, 1.0)
        });
        if !valid {
            let old = slot.take().map(|c| c.pm);
            if let Some(mut pic) = layer_pixmap(old, w, h)
                && let Some(e) = self.preview_entry()
            {
                pic.fill(Color::TRANSPARENT);
                let local = Rect::new(pad as f32, pad as f32, sheet.w, sheet.h);
                self.paint_look_panel(&mut pic, ctx, p, local, s, e, 1.0);
                *slot = Some(PreviewLayer::new(pic, self, p.dark, 1.0));
            }
        }
        if phase <= 0.0 {
            return;
        }
        pixels::dim(pm, phase * 0.24);
        if let Some(pic) = slot.as_ref() {
            pixels::over(pm, &pic.pm, sheet.x as i32 - pad, sheet.y as i32 - pad + dy, phase);
        } else if let Some(e) = self.preview_entry() {
            // Extreme DPI / allocation failure: keep the original direct
            // paint path rather than keeping a giant raster per window.
            self.paint_look_panel(pm, ctx, p, Rect { y: sheet.y + dy as f32, ..sheet }, s, e, phase);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_look_panel(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal, sheet: Rect, s: f32, e: &Entry, phase: f32) {
        let cx = sheet.x + sheet.w / 2.0;
        let radius = 19.0 * s;
        ctx.shadow(radius, 15.0 * s).draw(pm, sheet.x, sheet.y + 7.0 * s, sheet.w, sheet.h, rgba(0, 0, 0, 0.39 * phase));
        glass_fill(
            pm, sheet, radius, fade(p.panel, phase),
            fade(if p.dark { rgba(38, 40, 48, 1.0) } else { rgba(239, 245, 253, 1.0) }, phase),
        );
        if let Some(rim) = gfx::surface(sheet.x + s, sheet.y + s, sheet.w - 2.0 * s, sheet.h - 2.0 * s, radius - s) {
            gfx::glass_edge(pm, &rim, s.max(1.0), p.dark, phase * 0.85);
        }
        rounded_stroke(pm, sheet, radius, fade(p.panel_edge, phase), s);
        let close = super::view::sheet_close(sheet, s);
        let cy = close.y + close.h / 2.0;
        art::clear_button(pm, close.x + close.w / 2.0, cy, 17.0 * s, fade(p.tertiary, phase), fade(p.panel, phase));
        let fs = 13.0 * s;
        let title = ellipsize_middle(&ctx.text, &e.name, fs, Weight::Bold, sheet.w - 88.0 * s);
        let tw = ctx.text.measure(&title, fs, Weight::Bold);
        ctx.text.draw(pm, &title, (cx - tw / 2.0).round(), baseline(&ctx.text, cy, fs), fs, Weight::Bold, fade(p.label, phase), None);
        let image = self.preview_image();
        let img = image.or_else(|| self.icon_image(e)).unwrap_or(if p.dark { &self.art.document_dark } else { &self.art.document });
        let (w, h) = (img.base().width() as f32, img.base().height() as f32);
        let max_side = if image.is_some() { f32::INFINITY } else { 154.0 * s };
        let k = ((sheet.w - 44.0 * s) / w).min((sheet.h - 94.0 * s) / h).min(max_side / w.max(h));
        let k = k * (0.958 + 0.042 * phase);
        let x = (cx - w * k * 0.5).round();
        let y = (sheet.y + (sheet.h - h * k) * 0.5 + 2.0 * s).round();
        img.draw(pm, x, y, k * w.max(h), phase, false);
        let kind = self.list.kinds.of(e);
        let info = if e.dir { kind.to_owned() } else { format!("{kind} · {}", format::size(e.size, self.strings.ru)) };
        let fs = 12.0 * s;
        let info = ctx.text.ellipsize(&info, fs, Weight::Regular, sheet.w - 40.0 * s);
        let tw = ctx.text.measure(&info, fs, Weight::Regular);
        let base = baseline(&ctx.text, sheet.bottom() - 20.0 * s, fs);
        ctx.text.draw(pm, &info, (cx - tw / 2.0).round(), base, fs, Weight::Regular, fade(p.secondary, phase), None);
    }

    fn draw_inspector(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let open = f.preview.w > 0.0;
        let t = self.motion.inspector(open);
        if open && t >= 1.0 {
            self.draw_preview(pm, ctx, f, p);
            return;
        }
        // On exit the grid already has its real click coordinates again.
        // The small noninteractive overlay moves out on top of it.
        let pane = if open { *f } else { f.with_preview(true) };
        let r = snap(pane.preview);
        if t <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let (w, h) = (r.w as u32, r.h as u32);
        let mut slot = self.preview_layer.borrow_mut();
        if slot.as_ref().is_none_or(|c| !c.matches(self, p.dark, w, h, self.motion.media.value)) {
            let old = slot.take().map(|c| c.pm);
            if let Some(mut layer) = layer_pixmap(old, w, h) {
                let mut local = pane;
                local.preview = Rect::new(0.0, 0.0, r.w, r.h);
                self.draw_preview(&mut layer, ctx, &local, p);
                *slot = Some(PreviewLayer::new(layer, self, p.dark, self.motion.media.value));
            }
        }
        if let Some(layer) = slot.as_ref() {
            let dx = (14.0 * f.s * (1.0 - t)).round() as i32;
            pixels::over(pm, &layer.pm, r.x as i32 + dx, r.y as i32, t);
        } else if open {
            self.draw_preview(pm, ctx, f, p);
        }
    }

    /// The inspector never opens a file or launches its default app. It
    /// uses the existing shell thumbnail worker and catalogued metadata.
    fn draw_preview(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let r = snap(f.preview);
        let s = f.s;
        let hair = s.round().max(1.0);
        let pad = (18.0 * s).round();
        let width = r.w - 2.0 * pad;
        let cx = r.x + 0.5 * r.w;
        let clip = Some((r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32));
        gfx::fill_rect(pm, r.x, r.y, r.w, r.h, p.content);
        gfx::fill_rect(pm, r.x, r.y + 6.0 * s, hair, r.h - 12.0 * s, p.separator);
        let center = |pm: &mut Pixmap, text: &str, cy: f32, size: f32, weight: Weight, color: Color| {
            let text = ellipsize_middle(&ctx.text, text, size, weight, width);
            let tw = ctx.text.measure(&text, size, weight);
            ctx.text.draw(pm, &text, (cx - tw * 0.5).round(), baseline(&ctx.text, cy, size), size, weight, color, clip);
        };
        let Some(e) = self.preview_entry() else {
            let n = self.list.selected_count();
            let label = if n == 0 { self.strings.no_selection.to_owned() } else { format::status(n, 0, None, self.strings.ru) };
            center(pm, &label, r.y + r.h * 0.5, 13.0 * s, Weight::Medium, p.secondary);
            return;
        };
        let mut y = r.y + pad;
        let side = width.min((r.h - 110.0 * s).max(0.0)).round();
        if side > 32.0 * s {
            if let Some(img) = self.preview_image() {
                let (iw, ih) = (img.base().width() as f32, img.base().height() as f32);
                let scale = side / iw.max(ih);
                let (dw, dh) = ((iw * scale).round(), (ih * scale).round());
                let (x, top) = ((cx - dw / 2.0).round(), (y + (side - dh) * 0.35).round());
                ctx.shadow(2.0 * s, 4.0 * s).draw(pm, x, top + 2.0 * s, dw, dh, rgba(0, 0, 0, 0.18));
                img.draw(pm, x, top, side, 0.60 + 0.40 * self.motion.media.value, false);
                y = top + dh;
            } else {
                let size = side.min(122.0 * s);
                self.draw_icon(pm, e, cx - size * 0.5, y, size, p.dark);
                y += size;
            }
        }
        y += 24.0 * s;
        center(pm, &e.name, y, 14.0 * s, Weight::Bold, p.label);
        let kind = self.list.kinds.of(e);
        let detail = if e.dir { kind.to_owned() } else { format!("{kind} · {}", format::size(e.size, self.strings.ru)) };
        center(pm, &detail, y + 21.0 * s, 12.0 * s, Weight::Regular, p.secondary);
        y += 47.0 * s;
        if r.bottom() - y < 74.0 * s {
            return;
        }
        let x = r.x + pad;
        gfx::fill_rect(pm, x, y.round(), width, hair, p.separator);
        y += 21.0 * s;
        let fs = 12.0 * s;
        ctx.text.draw(pm, self.strings.info, x, baseline(&ctx.text, y, fs), fs, Weight::Bold, p.label, clip);
        let date = format::date(e.modified, self.now, self.tz, self.strings.ru);
        let size = if e.dir { String::new() } else { format::size(e.size, self.strings.ru) };
        let weight = Weight::Regular;
        y += 14.0 * s;
        for (label, value) in [(self.strings.kind, kind), (self.strings.size, size.as_str()), (self.strings.modified, date.as_str())] {
            if value.is_empty() {
                continue;
            }
            let lw = ctx.text.measure(label, fs, weight);
            let vw = ctx.text.measure(value, fs, weight);
            let stacked = lw + vw + 14.0 * s > width;
            let row_h = if stacked { 42.0 } else { 26.0 } * s;
            if y + row_h > r.bottom() - 6.0 * s {
                break;
            }
            let base = baseline(&ctx.text, y + 12.0 * s, fs);
            ctx.text.draw(pm, label, x, base, fs, weight, p.secondary, clip);
            let (vx, vy) = if stacked { (x, base + 17.0 * s) } else { ((x + width - vw).round(), base) };
            let shown = ctx.text.ellipsize(value, fs, weight, width);
            ctx.text.draw(pm, &shown, vx, vy, fs, weight, p.label, clip);
            y += row_h;
        }
    }

    // -- content ----------------------------------------------------------

    fn draw_content(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let c = f.content;
        let s = f.s;
        let clip = Some((c.x as i32, c.y as i32, c.right() as i32, c.bottom() as i32));
        match self.view {
            View::List => self.draw_list(pm, ctx, f, p, clip),
            View::Icons => self.draw_grid(pm, ctx, f, p, clip),
            View::Columns => self.draw_columns(pm, ctx, f, p),
        }
        if self.drop_hover == Some(None) {
            let w = (2.0 * s).round();
            rounded_stroke(pm, snap(Rect::new(c.x + 2.0 * s, c.y + 2.0 * s, c.w - 4.0 * s, c.h - 4.0 * s)), 6.0 * s, p.accent, w);
        }
        if let Some(b) = self.band() {
            let sy = self.scroll_y();
            let r = Rect::new(c.x + b.x, c.y + b.y - sy, b.w, b.h);
            let top = r.y.max(c.y);
            let bottom = r.bottom().min(c.bottom());
            if bottom > top {
                let r = snap(Rect::new(r.x, top, r.w, bottom - top));
                let (fill, edge) = if p.dark {
                    (rgba(255, 255, 255, 0.12), rgba(255, 255, 255, 0.4))
                } else {
                    (rgba(0, 0, 0, 0.08), rgba(0, 0, 0, 0.3))
                };
                gfx::fill_rect(pm, r.x, r.y, r.w, r.h, fill);
                let t = s.max(1.0).round();
                gfx::fill_rect(pm, r.x, r.y, r.w, t, edge);
                gfx::fill_rect(pm, r.x, r.bottom() - t, r.w, t, edge);
                gfx::fill_rect(pm, r.x, r.y, t, r.h, edge);
                gfx::fill_rect(pm, r.right() - t, r.y, t, r.h, edge);
            }
        }
        if let Some(t) = self.scrollbar() {
            let a = self.scrollbar_alpha();
            if a > 0.0 {
                let col = if p.dark { rgba(255, 255, 255, 0.45 * a) } else { rgba(0, 0, 0, 0.42 * a) };
                rounded(pm, t, t.w / 2.0, col);
            }
        }
        let msg = match &self.load {
            Load::Failed(code) => Some(match *code {
                5 => self.strings.access_denied,
                2 | 3 | 123 | 161 | 267 => self.strings.not_found,
                21 => self.strings.not_ready,
                _ => self.strings.cannot_open,
            }),
            Load::Done if self.list.is_empty() && (!self.list.filter().is_empty() || self.searching_deep()) => {
                Some(self.strings.no_matches)
            }
            Load::Done if self.list.is_empty() => Some(self.strings.empty),
            _ => None,
        };
        if let Some(m) = msg {
            let fs = 13.0 * s;
            let mw = ctx.text.measure(m, fs, Weight::Regular);
            let x = (c.x + (c.w - mw) / 2.0).round();
            ctx.text.draw(pm, m, x, baseline(&ctx.text, c.y + c.h * 0.42, fs), fs, Weight::Regular, p.tertiary, clip);
        }
    }

    fn draw_list(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal, clip: Option<(i32, i32, i32, i32)>) {
        let c = f.content;
        let s = f.s;
        let sy = self.scroll_y();
        let rh = layout::ROW_H * s;
        let n = self.list.len();
        let cols = Columns::new(c.w, s);
        // Stripes fill the whole view, past the last row too, as in Finder.
        let first = ((sy - layout::LIST_PAD * s) / rh).floor().max(0.0) as usize;
        let last = ((sy + c.h - layout::LIST_PAD * s) / rh).ceil().max(0.0) as usize;
        for i in first..=last {
            if i % 2 == 1 {
                let y = c.y + layout::row_y(i, s) - sy;
                let y0 = y.max(c.y);
                let y1 = (y + rh).min(c.bottom());
                if y1 > y0 {
                    gfx::fill_rect(pm, c.x, y0.round(), c.w, (y1 - y0).round(), p.stripe);
                }
            }
        }
        let fs = layout::ROW_FONT * s;
        let renaming = self.renaming().map(|r| r.0.to_string());
        for pos in layout::row_range(sy, sy + c.h, n, s) {
            let Some(e) = self.list.entry(pos) else { continue };
            let y = (c.y + layout::row_y(pos, s) - sy).round();
            let selected = self.list.is_selected(pos);
            let row = Rect::new(c.x + layout::ROW_INSET * s, y, c.w - 2.0 * layout::ROW_INSET * s, rh.round());
            if selected {
                let r = 5.0 * s;
                rounded(pm, row, r, p.sel);
                // Neighbouring selected rows join into one block.
                if pos > 0 && self.list.is_selected(pos - 1) {
                    gfx::fill_rect(pm, row.x, row.y, row.w, (rh / 2.0).round(), p.sel);
                }
                if self.list.is_selected(pos + 1) {
                    gfx::fill_rect(pm, row.x, row.y + (rh / 2.0).round(), row.w, row.h - (rh / 2.0).round(), p.sel);
                }
            }
            if self.drop_hover == Some(Some(pos)) {
                rounded_stroke(pm, snap(row), 5.0 * s, p.accent, (2.0 * s).round());
            }
            let fg = if selected { p.on_sel(self.active) } else { p.label };
            let fg2 = if selected { fade(p.on_sel(self.active), 0.85) } else { p.secondary };
            let cy = y + rh / 2.0;
            let base = baseline(&ctx.text, cy, fs);
            for &(col, cx, cw) in &cols.cols {
                let x0 = c.x + cx;
                match col {
                    Column::Name => {
                        let ix = x0 + layout::COL_PAD * s;
                        let isz = (layout::LIST_ICON * s).round();
                        self.draw_icon(pm, e, ix, (cy - isz / 2.0).round(), isz, p.dark);
                        if renaming.as_deref() == Some(e.name.as_str()) {
                            continue;
                        }
                        let tx = (ix + isz + 6.0 * s).round();
                        let max = x0 + cw - tx - 6.0 * s;
                        let name = ellipsize_middle(&ctx.text, model::leaf(&e.name), fs, Weight::Regular, max);
                        ctx.text.draw(pm, &name, tx, base, fs, Weight::Regular, fg, clip);
                        // A search result also says which folder it is in.
                        if let Some(dir) = model::parent(&e.name) {
                            let at = tx + ctx.text.measure(&name, fs, Weight::Regular) + 8.0 * s;
                            let room = x0 + cw - at - 6.0 * s;
                            if room > 24.0 * s {
                                let dir = ellipsize_middle(&ctx.text, &dir, fs, Weight::Regular, room);
                                ctx.text.draw(pm, &dir, at.round(), base, fs, Weight::Regular, fg2, clip);
                            }
                        }
                    }
                    Column::Modified => {
                        let d = format::date(e.modified, self.now, self.tz, self.strings.ru);
                        let d = ctx.text.ellipsize(&d, fs, Weight::Regular, cw - 2.0 * layout::COL_PAD * s);
                        ctx.text.draw(pm, &d, (x0 + layout::COL_PAD * s).round(), base, fs, Weight::Regular, fg2, clip);
                    }
                    Column::Size => {
                        let t = if e.dir { "--".to_string() } else { format::size(e.size, self.strings.ru) };
                        let tw = ctx.text.measure(&t, fs, Weight::Regular);
                        ctx.text.draw(pm, &t, (x0 + cw - layout::COL_PAD * s - tw).round(), base, fs, Weight::Regular, fg2, clip);
                    }
                    Column::Kind => {
                        let k = ctx.text.ellipsize(self.list.kinds.of(e), fs, Weight::Regular, cw - 2.0 * layout::COL_PAD * s);
                        ctx.text.draw(pm, &k, (x0 + layout::COL_PAD * 1.6 * s).round(), base, fs, Weight::Regular, fg2, clip);
                    }
                }
            }
        }
        self.draw_rename(pm, ctx, p, layout::ROW_FONT * s);
    }

    fn draw_columns(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let c = f.content;
        let chain = self.column_paths();
        let n = chain.len();
        let child = self.child_column();
        let hair = s.round().max(1.0);
        let visible = |r: &Rect| r.right() > c.x && r.x < c.right();
        for i in 0..=n {
            let r = self.column_rect(i);
            if !visible(&r) {
                continue;
            }
            if i == n && child == Child::Preview {
                let frame = Frame { preview: r, ..*f };
                self.draw_preview(pm, ctx, &frame, p);
                continue;
            }
            let clip = Some((r.x.max(c.x) as i32, c.y as i32, r.right().min(c.right()) as i32, c.bottom() as i32));
            if i + 1 == n {
                self.draw_column(pm, ctx, p, r, self.scroll_y(), &self.list, None, clip);
                self.draw_rename(pm, ctx, p, layout::ROW_FONT * s);
            } else {
                let path = match &child {
                    _ if i < n => chain.get(i),
                    Child::Folder(path) => Some(path),
                    _ => None,
                };
                let Some(path) = path else { continue };
                if let Some(col) = self.column(path) {
                    // The folder this column leads to.
                    let next = chain.get(i + 1).map(|p| model::leaf(p));
                    self.draw_column(pm, ctx, p, r, col.scroll.round(), &col.list, Some(next), clip);
                    if col.failed && col.list.is_empty() {
                        let fs = 13.0 * s;
                        let m = ctx.text.ellipsize(self.strings.cannot_open, fs, Weight::Regular, r.w - 16.0 * s);
                        let w = ctx.text.measure(&m, fs, Weight::Regular);
                        ctx.text.draw(pm, &m, (r.x + (r.w - w) / 2.0).round(), baseline(&ctx.text, c.y + c.h * 0.42, fs), fs, Weight::Regular, p.tertiary, clip);
                    }
                }
            }
            gfx::fill_rect(pm, (r.right() - hair).round(), c.y, hair, c.h, p.separator);
        }
    }

    /// Rows of one column. `trail` is None for the focused column, else the
    /// name of the item that leads to the next one.
    #[allow(clippy::too_many_arguments)]
    fn draw_column(
        &self,
        pm: &mut Pixmap,
        ctx: &Ctx,
        p: &Pal,
        r: Rect,
        sy: f32,
        list: &Listing,
        trail: Option<Option<&str>>,
        clip: Option<(i32, i32, i32, i32)>,
    ) {
        let s = self.scale;
        let rh = layout::ROW_H * s;
        let fs = layout::ROW_FONT * s;
        let renaming = trail.is_none().then(|| self.renaming().map(|r| r.0.to_string())).flatten();
        for pos in layout::row_range(sy, sy + r.h, list.len(), s) {
            let Some(e) = list.entry(pos) else { continue };
            let y = (r.y + layout::row_y(pos, s) - sy).round();
            let row = Rect::new(r.x + layout::ROW_INSET * s, y, r.w - 2.0 * layout::ROW_INSET * s, rh.round());
            let selected = match trail {
                None => list.is_selected(pos),
                Some(next) => next.is_some_and(|n| e.name.eq_ignore_ascii_case(n) || e.lower == n.to_lowercase()),
            };
            if selected {
                let color = if trail.is_none() { p.sel } else { p.tile };
                // Clipped by hand: fills ignore the text clip.
                if y + rh > r.y && y < r.bottom() {
                    rounded(pm, row, 5.0 * s, color);
                }
            }
            if trail.is_none() && self.drop_hover == Some(Some(pos)) {
                rounded_stroke(pm, snap(row), 5.0 * s, p.accent, (2.0 * s).round());
            }
            let on_blue = selected && trail.is_none();
            let fg = if on_blue { p.on_sel(self.active) } else { p.label };
            let cy = y + rh / 2.0;
            let ix = row.x + 6.0 * s;
            let isz = (layout::LIST_ICON * s).round();
            self.draw_icon(pm, e, ix, (cy - isz / 2.0).round(), isz, p.dark);
            let tx = (ix + isz + 6.0 * s).round();
            let right = row.right() - if e.dir { 16.0 * s } else { 4.0 * s };
            if renaming.as_deref() != Some(e.name.as_str()) {
                let name = ellipsize_middle(&ctx.text, &e.name, fs, Weight::Regular, right - tx);
                ctx.text.draw(pm, &name, tx, baseline(&ctx.text, cy, fs), fs, Weight::Regular, fg, clip);
            }
            if e.dir {
                let mark = if on_blue { fade(fg, 0.9) } else { p.tertiary };
                art::chevron(pm, (row.right() - 8.0 * s).round(), cy, 7.0 * s, Dir::Right, mark, (1.3 * s).max(1.0));
            }
        }
    }

    fn draw_grid(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal, clip: Option<(i32, i32, i32, i32)>) {
        let c = f.content;
        let s = f.s;
        let sy = self.scroll_y();
        let g = Grid::new(c.w, s);
        let fs = layout::LABEL_FONT * s;
        let line = layout::LABEL_LINE * s;
        let renaming = self.renaming().map(|r| r.0.to_string());
        for pos in g.range(sy, sy + c.h, self.list.len()) {
            let Some(e) = self.list.entry(pos) else { continue };
            let cell = g.cell(pos);
            let tile = g.tile(pos);
            let tile = Rect::new(c.x + tile.x, c.y + tile.y - sy, tile.w, tile.h);
            let selected = self.list.is_selected(pos);
            if selected {
                rounded(pm, tile, 6.0 * s, p.tile);
            }
            if self.drop_hover == Some(Some(pos)) {
                rounded_stroke(pm, tile, 6.0 * s, p.accent, (2.0 * s).round());
            }
            let isz = (layout::ICON * s).round();
            self.draw_icon(pm, e, tile.x + (tile.w - isz) / 2.0, tile.y + (tile.h - isz) / 2.0, isz, p.dark);
            if renaming.as_deref() == Some(e.name.as_str()) {
                continue;
            }
            let max_w = g.pitch_x - 8.0 * s;
            let lines = label_lines(&ctx.text, model::leaf(&e.name), fs, max_w);
            let mut ly = tile.bottom() + layout::LABEL_GAP * s;
            let cx = c.x + cell.x + cell.w / 2.0;
            for l in &lines {
                let lw = ctx.text.measure(l, fs, Weight::Regular);
                if selected {
                    let pad = 4.0 * s;
                    let r = snap(Rect::new(cx - lw / 2.0 - pad, ly, lw + 2.0 * pad, line));
                    rounded(pm, r, 4.0 * s, p.sel);
                }
                let fg = if selected { p.on_sel(self.active) } else { p.label };
                ctx.text.draw(pm, l, (cx - lw / 2.0).round(), baseline(&ctx.text, ly + line / 2.0, fs), fs, Weight::Regular, fg, clip);
                ly += line;
            }
        }
        self.draw_rename(pm, ctx, p, fs);
    }

    fn draw_rename(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal, fs: f32) {
        let s = self.scale;
        let (Some((_, field)), Some(r)) = (self.renaming(), self.rename_box(Some(&ctx.text))) else { return };
        let r = snap(r);
        // Focus ring, then the white box.
        rounded(pm, Rect::new(r.x - 3.0 * s, r.y - 3.0 * s, r.w + 6.0 * s, r.h + 6.0 * s), 6.0 * s, fade(p.accent, 0.45));
        rounded(pm, r, 3.0 * s, p.field);
        self.draw_field_text(pm, ctx, p, field, r.x + 3.0 * s, r.y + r.h / 2.0, fs, r);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_field_text(&self, pm: &mut Pixmap, ctx: &Ctx, p: &Pal, field: &super::field::Field, x: f32, cy: f32, fs: f32, clip: Rect) {
        let s = self.scale;
        let text = field.text();
        let (a, b) = field.selection();
        let clip_i = Some((clip.x as i32, clip.y as i32, clip.right() as i32, clip.bottom() as i32));
        let lh = (fs * 1.25).round();
        if a != b {
            let x0 = x + ctx.text.measure(&field.prefix(a), fs, Weight::Regular);
            let x1 = x + ctx.text.measure(&field.prefix(b), fs, Weight::Regular);
            let r0 = x0.max(clip.x);
            let r1 = x1.min(clip.right());
            if r1 > r0 {
                gfx::fill_rect(pm, r0.round(), (cy - lh / 2.0).round(), (r1 - r0).round(), lh, p.text_sel);
            }
        }
        ctx.text.draw(pm, &text, x.round(), baseline(&ctx.text, cy, fs), fs, Weight::Regular, p.label, clip_i);
        if a == b && self.caret_on() {
            let cx = (x + ctx.text.measure(&field.prefix(field.caret), fs, Weight::Regular)).round();
            if cx < clip.right() {
                gfx::fill_rect(pm, cx, (cy - lh / 2.0).round(), (1.5 * s).round().max(1.0), lh, p.label);
            }
        }
    }

    // -- chrome -----------------------------------------------------------

    fn control(&self, pm: &mut Pixmap, ctx: &Ctx, r: Rect, p: &Pal) {
        let r = snap(r);
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let key = SkinKey { w: r.w as u32, h: r.h as u32, scale: self.scale.to_bits(), dark: p.dark };
        let mut cache = self.control_skin.borrow_mut();
        let k = if let Some(k) = cache.iter().position(|e| e.key == key) {
            k
        } else {
            let pad = (11.0 * self.scale).ceil() as i32;
            let Some(mut skin) = Pixmap::new(key.w + 2 * pad as u32, key.h + 2 * pad as u32) else {
                self.paint_control(pm, ctx, r, p);
                return;
            };
            self.paint_control(&mut skin, ctx, Rect::new(pad as f32, pad as f32, r.w, r.h), p);
            // Window resizing can produce many intermediate search widths.
            // Keep enough for both themes and current controls, not a bitmap
            // for every width the user dragged through.
            if cache.len() >= 14 {
                cache.remove(0);
            }
            cache.push(GlassSkin { key, pm: skin, pad });
            cache.len() - 1
        };
        let skin = &cache[k];
        pm.draw_pixmap(
            r.x as i32 - skin.pad, r.y as i32 - skin.pad, skin.pm.as_ref(),
            &tiny_skia::PixmapPaint::default(), Transform::identity(), None,
        );
    }

    fn paint_control(&self, pm: &mut Pixmap, ctx: &Ctx, r: Rect, p: &Pal) {
        let s = self.scale;
        if !p.dark {
            let sh = ctx.shadow(r.h / 2.0, 3.0 * s);
            sh.draw(pm, r.x, r.y + 1.0 * s, r.w, r.h, rgba(0, 0, 0, 0.1));
        }
        let top = if p.dark { rgba(255, 255, 255, 0.20) } else { p.control };
        let bottom = if p.dark { rgba(255, 255, 255, 0.115) } else { rgba(250, 251, 253, 1.0) };
        glass_fill(pm, r, r.h / 2.0, top, bottom);
        if let Some(rim) = gfx::surface(r.x + s, r.y + s, r.w - 2.0 * s, r.h - 2.0 * s, r.h / 2.0 - s) {
            gfx::glass_edge(pm, &rim, s.max(1.0), p.dark, 0.66);
        }
        rounded_stroke(pm, r, r.h / 2.0, p.control_edge, s.max(1.0).round() * 0.75);
    }

    fn draw_toolbar(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        gfx::fill_rect(pm, f.toolbar.x, f.toolbar.y, f.toolbar.w, f.toolbar.h, p.content);
        let pressed = |h: Hit| self.hover == h;
        let lw = (1.7 * s).max(1.2);

        // Back / forward.
        self.control(pm, ctx, f.nav, p);
        let half = f.nav.w / 2.0;
        for (i, (hit, enabled)) in [(Hit::Back, self.can_back()), (Hit::Forward, self.can_forward())].into_iter().enumerate() {
            let r = Rect::new(f.nav.x + i as f32 * half, f.nav.y, half, f.nav.h);
            if enabled && pressed(hit) {
                let inset = 3.0 * s;
                rounded(pm, snap(Rect::new(r.x + inset, r.y + inset, r.w - 2.0 * inset, r.h - 2.0 * inset)), (r.h - 2.0 * inset) / 2.0, p.hover);
            }
            let col = if enabled { p.label } else { p.tertiary };
            let dir = if i == 0 { Dir::Left } else { Dir::Right };
            art::chevron(pm, (r.x + r.w / 2.0).round(), f.nav.y + f.nav.h / 2.0, 13.0 * s, dir, col, lw);
        }

        // View switch.
        self.control(pm, ctx, f.view_seg, p);
        let seg = f.view_seg.w / 3.0;
        let inset = 3.0 * s;
        let moving_x = f.view_seg.x + inset + seg * self.motion.segment(self.view);
        let lens = Rect::new(moving_x, f.view_seg.y + inset, seg - 2.0 * inset, f.view_seg.h - 2.0 * inset);
        glass_fill(pm, lens, lens.h * 0.5, p.control_on, fade(p.control_on, 0.71));
        rounded_stroke(pm, lens, lens.h * 0.5, p.control_edge, s.max(1.0) * 0.6);
        let views = [(Hit::ViewIcons, View::Icons), (Hit::ViewList, View::List), (Hit::ViewColumns, View::Columns)];
        for (i, (hit, v)) in views.into_iter().enumerate() {
            let r = Rect::new(f.view_seg.x + i as f32 * seg, f.view_seg.y, seg, f.view_seg.h);
            let inset = 3.0 * s;
            let inner = snap(Rect::new(r.x + inset, r.y + inset, r.w - 2.0 * inset, r.h - 2.0 * inset));
            if self.view != v && pressed(hit) {
                rounded(pm, inner, inner.h / 2.0, p.hover);
            }
            let (cx, cy) = ((r.x + r.w / 2.0).round(), (r.y + r.h / 2.0).round());
            match v {
                View::Icons => art::grid_glyph(pm, cx, cy, 15.0 * s, p.label, (1.3 * s).max(1.0)),
                View::List => art::list_glyph(pm, cx, cy, 15.0 * s, p.label, (1.4 * s).max(1.0)),
                View::Columns => art::columns_glyph(pm, cx, cy, 15.0 * s, p.label, (1.3 * s).max(1.0)),
            }
        }

        // New folder.
        self.control(pm, ctx, f.new_folder, p);
        if pressed(Hit::NewFolder) {
            let inset = 3.0 * s;
            let r = snap(Rect::new(f.new_folder.x + inset, f.new_folder.y + inset, f.new_folder.w - 2.0 * inset, f.new_folder.h - 2.0 * inset));
            rounded(pm, r, r.h / 2.0, p.hover);
        }
        art::new_folder_glyph(
            pm,
            (f.new_folder.x + f.new_folder.w / 2.0).round(),
            (f.new_folder.y + f.new_folder.h / 2.0).round(),
            18.0 * s,
            p.label,
            (1.4 * s).max(1.0),
        );

        // Show Preview: a split-view symbol whose right panel fills on activation.
        if f.preview_button.w > 0.0 {
            self.control(pm, ctx, f.preview_button, p);
            let r = f.preview_button;
            let cx = r.x + r.w * 0.5;
            let cy = r.y + r.h * 0.5;
            let on = f.preview.w > 0.0;
            if on || pressed(Hit::Preview) {
                let inset = 3.0 * s;
                let inner = snap(Rect::new(r.x + inset, r.y + inset, r.w - 2.0 * inset, r.h - 2.0 * inset));
                rounded(pm, inner, inner.h / 2.0, if on { fade(p.accent, 0.13) } else { p.hover });
            }
            let glyph = snap(Rect::new(cx - 8.5 * s, cy - 7.0 * s, 17.0 * s, 14.0 * s));
            let ink = if on { p.accent } else { p.label };
            let stroke = (1.4 * s).max(1.0);
            rounded_stroke(pm, glyph, 3.0 * s, ink, stroke);
            let line = (glyph.right() - 6.0 * s).round();
            gfx::fill_rect(pm, line, glyph.y + s, stroke.round(), glyph.h - 2.0 * s, ink);
            if on {
                rounded(pm, Rect::new(line + s, glyph.y + s, 4.0 * s, glyph.h - 2.0 * s), s, fade(ink, 0.46));
            }
        }

        // Search field.
        let r = snap(f.search);
        if self.search_focus {
            let k = 3.0 * s;
            rounded(pm, Rect::new(r.x - k, r.y - k, r.w + 2.0 * k, r.h + 2.0 * k), (r.h + 2.0 * k) / 2.0, fade(p.accent, 0.4));
        }
        self.control(pm, ctx, r, p);
        art::magnifier(pm, r.x + 17.0 * s, r.y + r.h / 2.0, 14.0 * s, p.secondary, (1.5 * s).max(1.0));
        let fs = layout::SEARCH_FONT * s;
        let tx = self.field_x(false).unwrap_or(r.x);
        let clip = Rect::new(tx - 2.0 * s, r.y, r.right() - tx - r.h * 0.8, r.h);
        if self.search.is_empty() && !self.search_focus {
            ctx.text.draw(pm, self.strings.search, tx.round(), baseline(&ctx.text, r.y + r.h / 2.0, fs), fs, Weight::Regular, p.tertiary, None);
        } else {
            self.draw_field_text(pm, ctx, p, &self.search, tx, r.y + r.h / 2.0, fs, clip);
        }
        if !self.search.is_empty() {
            let d = 14.0 * s;
            art::clear_button(pm, r.right() - r.h / 2.0, r.y + r.h / 2.0, d, p.tertiary, p.control_solid());
        }

        // Title: the folder's name, bold, between the buttons.
        let fs = layout::TITLE_FONT * s;
        let max = f.view_seg.x - f.title_x - 12.0 * s;
        if max > 20.0 * s {
            let t = ctx.text.ellipsize(self.title(), fs, Weight::Bold, max);
            ctx.text.draw(pm, &t, f.title_x.round(), baseline(&ctx.text, f.toolbar.h / 2.0, fs), fs, Weight::Bold, p.label, None);
        }
    }

    fn draw_scope(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let bar = f.scope;
        gfx::fill_rect(pm, bar.x, bar.y, bar.w, bar.h, p.content);
        gfx::fill_rect(pm, bar.x, bar.bottom() - s.max(1.0).round(), bar.w, s.max(1.0).round(), p.separator);
        let fs = layout::HEADER_FONT * s;
        let base = baseline(&ctx.text, bar.y + bar.h / 2.0, fs);
        ctx.text.draw(pm, self.strings.search_in, (bar.x + 16.0 * s).round(), base, fs, Weight::Medium, p.secondary, None);
        let buttons = layout::scope_buttons(bar, s);
        let items = [(Hit::ScopeFolder, self.strings.this_folder, false), (Hit::ScopeSubfolders, self.strings.subfolders, true)];
        for (r, (hit, label, deep)) in buttons.into_iter().zip(items) {
            let on = self.deep.wanted == deep;
            if on || self.hover == hit {
                rounded(pm, snap(r), r.h / 2.0, if on { p.control_on } else { p.hover });
            }
            let weight = if on { Weight::Medium } else { Weight::Regular };
            let t = ctx.text.ellipsize(label, fs, weight, r.w - 12.0 * s);
            let w = ctx.text.measure(&t, fs, weight);
            ctx.text.draw(pm, &t, (r.x + (r.w - w) / 2.0).round(), base, fs, weight, if on { p.label } else { p.secondary }, None);
        }
    }

    fn draw_header(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let h = f.header;
        gfx::fill_rect(pm, h.x, h.y, h.w, h.h, p.content);
        let t = s.max(1.0).round();
        gfx::fill_rect(pm, h.x, h.bottom() - t, h.w, t, p.separator);
        let fs = layout::HEADER_FONT * s;
        let cols = Columns::new(f.content.w, s);
        let sort = self.list.sort;
        let cy = h.y + h.h / 2.0;
        for (i, &(col, cx, cw)) in cols.cols.iter().enumerate() {
            let x0 = h.x + cx;
            let on = sort.column == col;
            let (weight, color) = if on { (Weight::Medium, p.label) } else { (Weight::Regular, p.secondary) };
            let label = self.strings.column(col);
            let lx = if col == Column::Name { x0 + (layout::COL_PAD + layout::LIST_ICON + 6.0) * s } else { x0 + layout::COL_PAD * s };
            let lw = ctx.text.measure(label, fs, weight);
            let lx = if col == Column::Size { x0 + cw - layout::COL_PAD * s - lw } else if col == Column::Kind { x0 + layout::COL_PAD * 1.6 * s } else { lx };
            let max = cw - 2.0 * layout::COL_PAD * s - 14.0 * s;
            let shown = ctx.text.ellipsize(label, fs, weight, max);
            ctx.text.draw(pm, &shown, lx.round(), baseline(&ctx.text, cy, fs), fs, weight, color, None);
            if on {
                let ax = if col == Column::Size { lx - 10.0 * s } else { x0 + cw - 14.0 * s };
                let dir = if sort.ascending { Dir::Up } else { Dir::Down };
                art::chevron(pm, ax.round(), cy, 8.0 * s, dir, p.secondary, (1.4 * s).max(1.0));
            }
            if i > 0 {
                gfx::fill_rect(pm, x0.round(), (h.y + 7.0 * s).round(), t, (h.h - 14.0 * s).round(), p.separator);
            }
        }
    }

    fn draw_bottom(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let t = s.max(1.0).round();
        let fs = layout::STATUS_FONT * s;
        let top = if f.pathbar.h > 0.0 { f.pathbar.y } else { f.status.y };
        gfx::fill_rect(pm, f.status.x, top, f.status.w, f.h - top, p.content);
        gfx::fill_rect(pm, f.status.x, top.round(), f.status.w, t, p.separator);
        if f.pathbar.h > 0.0 {
            let crumbs = self.crumbs();
            let boxes = self.crumb_boxes(&ctx.text);
            let cy = f.pathbar.y + f.pathbar.h / 2.0;
            let clip = Some((f.pathbar.x as i32, f.pathbar.y as i32, f.pathbar.right() as i32, f.pathbar.bottom() as i32));
            for (i, ((_, name), (bx, bw))) in crumbs.iter().zip(&boxes).enumerate() {
                let isz = (12.0 * s).round();
                if bx + bw < f.pathbar.x {
                    continue;
                }
                if i == 0 && model::parent(&crumbs[0].0).is_none() {
                    art::place(pm, PlaceIcon::Drive, bx.round(), (cy - isz / 2.0).round(), isz, p.secondary);
                } else if *bx >= f.pathbar.x {
                    self.art.folder.draw(pm, bx.round(), (cy - isz / 2.0).round(), isz, 1.0, false);
                }
                let col = if self.hover == Hit::Crumb(i) && i + 1 < crumbs.len() { p.label } else { p.secondary };
                let shown = ctx.text.ellipsize(name, fs, Weight::Regular, 220.0 * s);
                ctx.text.draw(pm, &shown, (bx + isz + 4.0 * s).round(), baseline(&ctx.text, cy, fs), fs, Weight::Regular, col, clip);
                if i + 1 < crumbs.len() {
                    let ax = bx + bw + 9.0 * s;
                    if ax > f.pathbar.x {
                        art::chevron(pm, ax.round(), cy, 7.0 * s, Dir::Right, p.tertiary, (1.3 * s).max(1.0));
                    }
                }
            }
            gfx::fill_rect(pm, f.status.x, f.status.y.round(), f.status.w, t, p.separator);
        }
        let status = || format::status(self.list.len(), self.list.selected_count(), self.free, self.strings.ru);
        let text = if self.searching_deep() && self.deep.running {
            format!("{} {}", self.strings.searching, status())
        } else if self.deep.truncated {
            format!("{} {}", self.strings.search_capped, self.list.len())
        } else if self.load == Load::Loading && self.list.is_empty() {
            self.strings.loading.to_string()
        } else {
            status()
        };
        let tw = ctx.text.measure(&text, fs, Weight::Regular);
        let x = f.status.x + (f.status.w - tw) / 2.0;
        ctx.text.draw(pm, &text, x.round(), baseline(&ctx.text, f.status.y + f.status.h / 2.0, fs), fs, Weight::Regular, p.secondary, None);
    }

    fn draw_sidebar(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let w = (f.sidebar.right().round() as u32).min(pm.width());
        let h = pm.height();
        let hit = match self.hover {
            Hit::Place(..) | Hit::Eject(..) => self.hover,
            _ => Hit::None,
        };
        let mut cache = self.sidebar_cache.borrow_mut();
        let valid = cache.as_ref().is_some_and(|c| {
            c.glass.width() == w && c.glass.height() == h && c.scale == f.s && c.dark == p.dark
                && c.active == self.active && c.hit == hit && c.path == self.path && c.sections == self.sections
        });
        if !valid {
            let same_glass = cache.as_ref().is_some_and(|c| c.glass.width() == w && c.glass.height() == h
                && c.scale == f.s && c.dark == p.dark);
            let reuse = cache.take();
            let parts = reuse.map(|c| (c.glass, c.foreground));
            let (g, a) = parts.map_or((None, None), |(g, a)| (Some(g), Some(a)));
            let glass = g.filter(|g| g.width() == w && g.height() == h).or_else(|| Pixmap::new(w,h));
            let foreground = a.filter(|a| a.width() == w && a.height() == h).or_else(|| Pixmap::new(w,h));
            let (Some(mut glass), Some(mut foreground)) = (glass, foreground) else { return };
            if !same_glass {
                glass.fill(p.base);
                self.paint_sidebar_glass(&mut glass, ctx, f, p);
            }
            foreground.fill(Color::TRANSPARENT);
            self.paint_sidebar_labels(&mut foreground, ctx, f, p);
            *cache = Some(SidebarCache {
                glass, foreground, settled: None, scale: f.s, dark: p.dark, active: self.active, path: self.path.clone(),
                sections: self.sections.clone(), hit, selected_y: self.active_place_y(&self.path),
            });
        }
        if let Some(layer) = cache.as_mut() {
            let paint = tiny_skia::PixmapPaint::default();
            let moving = self.motion.placement && !self.motion.sidebar.settled();
            if !moving && layer.settled.is_none() {
                let mut ready = layer.glass.clone();
                self.draw_sidebar_pill(&mut ready, f, p, layer.selected_y);
                ready.draw_pixmap(0, 0, layer.foreground.as_ref(), &paint, Transform::identity(), None);
                layer.settled = Some(ready);
            }
            let source = if moving { &layer.glass } else { layer.settled.as_ref().unwrap_or(&layer.glass) };
            let stride = pm.width() as usize * 4;
            let row = w as usize * 4;
            for (dst, src) in pm.data_mut().chunks_exact_mut(stride).zip(source.data().chunks_exact(row)) {
                dst[..row].copy_from_slice(src);
            }
            if moving {
                let y = (self.motion.sidebar.value * f.s * 2.0).round() * 0.5;
                self.draw_sidebar_pill(pm, f, p, Some(y));
                pixels::over(pm, &layer.foreground, 0, 0, 1.0);
            }
        }
        gfx::fill_rect(pm, w as f32, f.sidebar.y + 12.0 * f.s, 1.0, f.sidebar.h - 24.0 * f.s, p.panel_edge);
    }

    fn draw_sidebar_pill(&self, pm: &mut Pixmap, f: &Frame, p: &Pal, y: Option<f32>) {
        let sb = snap(f.sidebar);
        if let Some(y) = y && y >= sb.y + 20.0 * f.s && y < sb.bottom() - 15.0 * f.s {
            let pill = selection_pill(sb, y, f.s);
            let color = if self.active { gfx::mix(p.control_on, fade(p.accent, 0.22), 0.34) } else { p.control_on };
            glass_fill(pm, pill, layout::SB_SEL_RADIUS * f.s, color, fade(color, 0.75));
            rounded_stroke(pm, pill, layout::SB_SEL_RADIUS * f.s, p.control_edge, f.s * 0.7);
        }
    }

    fn paint_sidebar_glass(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let sb = snap(f.sidebar);
        let r = layout::SIDEBAR_R * s;
        let sh = ctx.shadow(r, 5.0 * s);
        sh.draw(pm, sb.x, sb.y + 1.0 * s, sb.w, sb.h, if p.dark { rgba(0, 0, 0, 0.35) } else { rgba(0, 0, 0, 0.07) });
        let bottom = if p.dark { rgba(39, 40, 46, 1.0) } else { rgba(235, 239, 246, 1.0) };
        glass_fill(pm, sb, r, p.panel, bottom);
        rounded_stroke(pm, sb, r, p.panel_edge, s.max(1.0).round() * 0.75);
        if let Some(rim) = gfx::surface(sb.x + s, sb.y + s, sb.w - 2.0 * s, sb.h - 2.0 * s, r - s) {
            gfx::glass_edge(pm, &rim, s.max(1.0), p.dark, 0.80);
        }
    }

    fn paint_sidebar_labels(&self, pm: &mut Pixmap, ctx: &Ctx, f: &Frame, p: &Pal) {
        let s = f.s;
        let sb = snap(f.sidebar);
        let clip = Some((sb.x as i32, sb.y as i32, sb.right() as i32, sb.bottom() as i32));
        let hf = layout::SB_HEADER_FONT * s;
        for (si, cy) in self.section_headers().into_iter().enumerate() {
            let Some(sec) = self.sections.get(si) else { continue };
            if cy > sb.bottom() {
                break;
            }
            let col = if p.dark { rgba(235, 235, 245, 0.45) } else { rgba(60, 60, 67, 0.55) };
            ctx.text.draw(pm, sec.title, (sb.x + 17.0 * s).round(), baseline(&ctx.text, cy, hf), hf, Weight::Bold, col, clip);
        }
        let fs = layout::SB_FONT * s;
        for (si, pi, cy) in self.sidebar_rows() {
            if cy - layout::SB_ROW_H * s / 2.0 > sb.bottom() - 6.0 * s {
                break;
            }
            let place = &self.sections[si].places[pi];
            let current = !self.path.is_empty() && model::same_path(&place.path, &self.path);
            let hovered = self.hover == Hit::Place(si, pi) || self.hover == Hit::Eject(si, pi);
            if hovered && !current {
                rounded(pm, selection_pill(sb, cy, s), layout::SB_SEL_RADIUS * s, p.hover);
            }
            let col = if current && self.active { p.accent } else { p.label };
            let icol = if current && self.active { p.accent } else { fade(p.label, 0.8) };
            let isz = (layout::SB_ICON * s).round();
            art::place(pm, place.icon, (sb.x + layout::SB_ICON_X * s).round(), (cy - isz / 2.0).round(), isz, icol);
            let tx = (sb.x + layout::SB_TEXT_X * s).round();
            let right = if place.eject { sb.right() - 34.0 * s } else { sb.right() - 12.0 * s };
            let name = ctx.text.ellipsize(&place.name, fs, Weight::Regular, right - tx);
            ctx.text.draw(pm, &name, tx, baseline(&ctx.text, cy, fs), fs, Weight::Regular, col, clip);
            if place.eject {
                let e = (12.0 * s).round();
                let ec = if self.hover == Hit::Eject(si, pi) { p.label } else { p.secondary };
                art::eject(pm, (sb.right() - 26.0 * s).round(), (cy - e / 2.0).round(), e, ec);
            }
        }
    }

    fn draw_lights(&self, pm: &mut Pixmap, f: &Frame, p: &Pal) {
        let colors = [rgba(255, 95, 87, 1.0), rgba(254, 188, 46, 1.0), rgba(40, 200, 64, 1.0)];
        let lit = self.active || self.lights_hover;
        for (i, c) in colors.into_iter().enumerate() {
            let r = f.light(i);
            let (cx, cy, rad) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w / 2.0);
            let fill = if lit { c } else if p.dark { rgba(255, 255, 255, 0.18) } else { rgba(0, 0, 0, 0.13) };
            if let Some(path) = gfx::circle(cx, cy, rad) {
                gfx::fill(pm, &path, fill);
                if lit {
                    gfx::stroke(pm, &path, rgba(0, 0, 0, 0.12), (0.5 * f.s).max(0.6));
                }
            }
            if self.lights_hover {
                art::light_glyph(pm, i, r.x, r.y, r.w, rgba(0, 0, 0, 0.55));
            }
        }
    }
}

impl Pal {
    /// The opaque version of the control fill, for marks cut out of glyphs.
    fn control_solid(&self) -> Color {
        if self.dark { rgba(70, 70, 74, 1.0) } else { rgba(255, 255, 255, 1.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_ellipsis_keeps_the_extension() {
        let t = Text::bundled();
        let s = ellipsize_middle(&t, "Apple-iPhone-17-color-lineup-250909.zip", 13.0, Weight::Regular, 150.0);
        assert!(s.contains('…'));
        assert!(s.ends_with(".zip"), "{s}");
        assert!(s.starts_with("Apple"));
        assert!(t.measure(&s, 13.0, Weight::Regular) <= 150.0);
        assert_eq!(ellipsize_middle(&t, "short.txt", 13.0, Weight::Regular, 150.0), "short.txt");
    }

    #[test]
    fn labels_break_in_two_lines() {
        let t = Text::bundled();
        let l = label_lines(&t, "Apple-iPhone-17-color-lineup-250909.zip", 12.0, 104.0);
        assert_eq!(l.len(), 2);
        assert!(l[0].ends_with('-'), "{l:?}");
        assert!(l[1].ends_with(".zip"));
        for line in &l {
            assert!(t.measure(line, 12.0, Weight::Regular) <= 104.0, "{line}");
        }
        assert_eq!(label_lines(&t, "Docs", 12.0, 104.0), ["Docs"]);
    }
}
