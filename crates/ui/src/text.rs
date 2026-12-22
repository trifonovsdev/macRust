//! Text rendering: ab_glyph outlines rasterized at quarter-pixel horizontal
//! offsets and cached, then alpha-blended straight into the pixmap.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub use ab_glyph::FontArc;
use ab_glyph::{Font, GlyphId, PxScale, ScaleFont, point};
use tiny_skia::{Color, Pixmap};

use crate::gfx::blend_premul;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular = 0,
    Medium = 1,
    Bold = 2,
}

/// A script the bundled faces lack and whose system fonts are too large to
/// load before something needs them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Script {
    Han,
    Kana,
    Hangul,
    Thai,
    Emoji,
}

pub fn script_of(c: char) -> Option<Script> {
    Some(match c as u32 {
        0x0E00..=0x0E7F => Script::Thai,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => Script::Hangul,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => Script::Kana,
        // Radicals and CJK punctuation, ideographs, compatibility and full-width forms.
        0x2E80..=0x303F | 0x3190..=0x31EF | 0x3200..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF65
        | 0xFFA0..=0xFFEF | 0x20000..=0x3FFFF => Script::Han,
        0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x1F000..=0x1FAFF => Script::Emoji,
        _ => return None,
    })
}

/// Joiners, direction marks and variation selectors. Without shaping they
/// have nothing to do, and a font lacking them would draw a box.
fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0000}'..='\u{E007F}')
}

struct GlyphBmp {
    left: i32,
    top: i32,
    w: usize,
    h: usize,
    cov: Vec<u8>,
}

#[derive(Hash, PartialEq, Eq)]
struct Key {
    font: u8,
    glyph: u16,
    size_q: u32,
    frac: u8,
}

pub struct Text {
    /// Index by `Weight`; then fallbacks for scripts the primary font lacks.
    primary: [FontArc; 3],
    /// Sorted by rank: the first one holding a glyph draws it.
    fallbacks: Vec<(u8, FontArc)>,
    /// Told once per script that text needs it; the host loads fonts off the
    /// UI thread and hands them back through `add_fallback_ranked`.
    on_missing: Option<Box<dyn Fn(Script)>>,
    requested: Cell<u8>,
    cache: RefCell<HashMap<Key, Option<GlyphBmp>>>,
    gamma: [u8; 256],
}

const SUBPIXEL: f32 = 4.0;

impl Text {
    pub fn new(regular: FontArc, medium: FontArc, bold: FontArc) -> Self {
        // Slightly fattened coverage: linear coverage blended in sRGB reads thin
        // compared with the platform text people are used to.
        let mut gamma = [0u8; 256];
        for (i, g) in gamma.iter_mut().enumerate() {
            *g = ((i as f32 / 255.0).powf(0.82) * 255.0).round() as u8;
        }
        Self { primary: [regular, medium, bold], fallbacks: Vec::new(), on_missing: None, requested: Cell::new(0), cache: RefCell::new(HashMap::new()), gamma }
    }

    /// The bundled Inter faces.
    pub fn bundled() -> Self {
        let load = |b: &'static [u8]| FontArc::try_from_slice(b).expect("bundled font parses");
        Self::new(
            load(include_bytes!("../fonts/Inter-Regular.ttf")),
            load(include_bytes!("../fonts/Inter-Medium.ttf")),
            load(include_bytes!("../fonts/Inter-Bold.ttf")),
        )
    }

    pub fn add_fallback(&mut self, font: FontArc) {
        self.add_fallback_ranked(font, 0);
    }

    /// Lower ranks are asked first; equal ranks keep the order of arrival.
    pub fn add_fallback_ranked(&mut self, font: FontArc, rank: u8) {
        let at = self.fallbacks.partition_point(|f| f.0 <= rank);
        self.fallbacks.insert(at, (rank, font));
        // Cache keys hold the font's position in the list.
        self.cache.get_mut().clear();
    }

    pub fn on_missing(&mut self, hook: Box<dyn Fn(Script)>) {
        self.on_missing = Some(hook);
    }

    fn font(&self, idx: u8) -> &FontArc {
        if (idx as usize) < 3 { &self.primary[idx as usize] } else { &self.fallbacks[idx as usize - 3].1 }
    }

    /// Picks the font that has the glyph: the requested weight, else a fallback.
    fn resolve(&self, c: char, w: Weight) -> (u8, GlyphId) {
        let f = &self.primary[w as usize];
        let id = f.glyph_id(c);
        if id.0 != 0 || c.is_control() {
            return (w as u8, id);
        }
        // Asked for even when a loaded font has the glyph: ideographs should
        // come from the system language's font, not from whichever came first.
        if let (Some(hook), Some(script)) = (&self.on_missing, script_of(c)) {
            let bit = 1u8 << script as u8;
            if self.requested.get() & bit == 0 {
                self.requested.set(self.requested.get() | bit);
                hook(script);
            }
        }
        for (i, (_, fb)) in self.fallbacks.iter().enumerate() {
            let id = fb.glyph_id(c);
            if id.0 != 0 {
                return (3 + i as u8, id);
            }
        }
        (w as u8, id)
    }

    /// `size` is the em size in px, like CSS font-size.
    fn scale(font: &FontArc, size: f32) -> PxScale {
        let upem = font.units_per_em().unwrap_or(2048.0);
        let height = font.ascent_unscaled() - font.descent_unscaled();
        PxScale::from(size * height / upem)
    }

    pub fn ascent(&self, size: f32, w: Weight) -> f32 {
        let f = &self.primary[w as usize];
        f.as_scaled(Self::scale(f, size)).ascent()
    }

    /// Height of capital letters, for optical vertical centering.
    pub fn cap_height(&self, size: f32) -> f32 {
        size * 0.727
    }

    pub fn measure(&self, s: &str, size: f32, w: Weight) -> f32 {
        let mut x = 0.0;
        let mut prev: Option<(u8, GlyphId)> = None;
        for c in s.chars().filter(|&c| !invisible(c)) {
            let (fi, id) = self.resolve(c, w);
            let f = self.font(fi);
            let sf = f.as_scaled(Self::scale(f, size));
            if let Some((pf, pid)) = prev
                && pf == fi
            {
                x += sf.kern(pid, id);
            }
            x += sf.h_advance(id);
            prev = Some((fi, id));
        }
        x
    }

    /// Cuts `s` with an ellipsis so it fits in `max_w`.
    pub fn ellipsize(&self, s: &str, size: f32, w: Weight, max_w: f32) -> String {
        if self.measure(s, size, w) <= max_w {
            return s.to_string();
        }
        let ell = self.measure("…", size, w);
        let mut out = String::new();
        let mut x = 0.0;
        for c in s.chars() {
            let cw = self.measure(c.encode_utf8(&mut [0; 4]), size, w);
            if x + cw + ell > max_w {
                break;
            }
            x += cw;
            out.push(c);
        }
        let trimmed = out.trim_end().to_string();
        trimmed + "…"
    }

    /// Greedy word wrap into at most `max_lines`; the last line is ellipsized.
    pub fn wrap(&self, s: &str, size: f32, w: Weight, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for para in s.split('\n') {
            let mut cur = String::new();
            for word in para.split_whitespace() {
                let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
                if cur.is_empty() || self.measure(&cand, size, w) <= max_w {
                    cur = cand;
                } else {
                    lines.push(std::mem::take(&mut cur));
                    cur = word.to_string();
                }
            }
            lines.push(cur);
            if lines.len() > max_lines {
                break;
            }
        }
        lines.retain(|l| !l.is_empty());
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                *last = self.ellipsize(&format!("{last} …"), size, w, max_w);
            }
        }
        for l in &mut lines {
            if self.measure(l, size, w) > max_w {
                *l = self.ellipsize(l, size, w, max_w);
            }
        }
        lines
    }

    /// Draws `s` with its baseline at `baseline`; returns the advance width.
    /// `clip` is an optional pixel box `(x0, y0, x1, y1)`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        pm: &mut Pixmap,
        s: &str,
        x: f32,
        baseline: f32,
        size: f32,
        w: Weight,
        color: Color,
        clip: Option<(i32, i32, i32, i32)>,
    ) -> f32 {
        let by = baseline.round() as i32;
        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let (cx0, cy0, cx1, cy1) = clip.unwrap_or((0, 0, pw, ph));
        let (cx0, cy0, cx1, cy1) = (cx0.max(0), cy0.max(0), cx1.min(pw), cy1.min(ph));
        let (cr, cg, cb, ca) = (color.red(), color.green(), color.blue(), color.alpha());
        let mut pen = x;
        let mut prev: Option<(u8, GlyphId)> = None;
        let mut cache = self.cache.borrow_mut();
        let data = pm.data_mut();
        for c in s.chars().filter(|&c| !invisible(c)) {
            let (fi, id) = self.resolve(c, w);
            let f = self.font(fi);
            let scale = Self::scale(f, size);
            let sf = f.as_scaled(scale);
            if let Some((pf, pid)) = prev
                && pf == fi
            {
                pen += sf.kern(pid, id);
            }
            prev = Some((fi, id));
            let mut ix = pen.floor();
            let mut frac = ((pen - ix) * SUBPIXEL).round() as u8;
            if frac as f32 >= SUBPIXEL {
                ix += 1.0;
                frac = 0;
            }
            let key = Key { font: fi, glyph: id.0, size_q: (size * 16.0) as u32, frac };
            let bmp = cache.entry(key).or_insert_with(|| {
                let g = id.with_scale_and_position(scale, point(frac as f32 / SUBPIXEL, 0.0));
                let og = f.outline_glyph(g)?;
                let b = og.px_bounds();
                let (gw, gh) = (b.width() as usize, b.height() as usize);
                if gw == 0 || gh == 0 {
                    return None;
                }
                let mut cov = vec![0u8; gw * gh];
                og.draw(|px, py, v| {
                    let i = py as usize * gw + px as usize;
                    if i < cov.len() {
                        cov[i] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                });
                Some(GlyphBmp { left: b.min.x.floor() as i32, top: b.min.y.floor() as i32, w: gw, h: gh, cov })
            });
            if let Some(b) = bmp {
                let gx = ix as i32 + b.left;
                let gy = by + b.top;
                for row in 0..b.h as i32 {
                    let py = gy + row;
                    if py < cy0 || py >= cy1 {
                        continue;
                    }
                    for col in 0..b.w as i32 {
                        let px = gx + col;
                        if px < cx0 || px >= cx1 {
                            continue;
                        }
                        let v = b.cov[(row * b.w as i32 + col) as usize];
                        if v == 0 {
                            continue;
                        }
                        let a = self.gamma[v as usize] as f32 / 255.0 * ca;
                        let i = ((py * pw + px) * 4) as usize;
                        blend_premul(&mut data[i..i + 4], cr * a, cg * a, cb * a, a);
                    }
                }
            }
            pen += sf.h_advance(id);
        }
        pen - x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn scripts_are_told_apart() {
        for (c, s) in [('中', Script::Han), ('。', Script::Han), ('あ', Script::Kana), ('한', Script::Hangul), ('ก', Script::Thai), ('🎵', Script::Emoji)] {
            assert_eq!(script_of(c), Some(s), "{c}");
        }
        assert_eq!(script_of('a'), None);
        assert_eq!(script_of('ы'), None);
    }

    #[test]
    fn a_missing_script_is_asked_for_once() {
        let mut t = Text::bundled();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        t.on_missing(Box::new(move |s| log.borrow_mut().push(s)));
        t.measure("Latin Кириллица", 13.0, Weight::Regular);
        assert!(asked.borrow().is_empty());
        t.measure("中文 中文 한", 13.0, Weight::Regular);
        t.measure("中", 13.0, Weight::Bold);
        assert_eq!(*asked.borrow(), [Script::Han, Script::Hangul]);
    }

    #[test]
    fn selectors_take_no_room() {
        let t = Text::bundled();
        assert_eq!(t.measure("a\u{FE0F}\u{200D}b", 13.0, Weight::Regular), t.measure("ab", 13.0, Weight::Regular));
    }
}
