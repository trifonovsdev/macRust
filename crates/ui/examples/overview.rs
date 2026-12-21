//! Renders the app switcher over a mock desktop.
//!
//! cargo run --release -p macrust-ui --example overview -- <out dir>

use std::rc::Rc;

use macrust_ui::Ctx;
use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::strings::Strings;
use macrust_ui::switcher::{Switcher, SwitcherItem};
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::{Pixmap, PixmapPaint, Transform};
use macrust_ui::wallpaper;

fn blit(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    dst.draw_pixmap(x, y, src.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
}

/// Wallpaper with a couple of busy windows, to judge the glass and contrast.
fn desktop(w: u32, h: u32, s: f32, dark: bool) -> Pixmap {
    let mut pm = wallpaper::procedural(w, h, dark);
    for (x, y, ww, wh) in [(90.0, 80.0, 620.0, 420.0), (520.0, 260.0, 700.0, 430.0)] {
        let p = gfx::squircle(x * s, y * s, ww * s, wh * s, 16.0 * s).unwrap();
        gfx::fill(&mut pm, &p, if dark { rgba(30, 30, 30, 1.0) } else { rgba(255, 255, 255, 1.0) });
        for i in 0..14 {
            let c = if i % 5 == 0 { rgba(200, 40, 50, 1.0) } else { rgba(128, 128, 132, 1.0) };
            gfx::fill_rect(&mut pm, (x + 30.0) * s, (y + 40.0 + 26.0 * i as f32) * s, (ww - 120.0) * s, 10.0 * s, c);
        }
    }
    pm
}

fn icon(rgb: [u8; 3]) -> Rc<Image> {
    let mut src = Pixmap::new(256, 256).unwrap();
    src.fill(rgba(rgb[0], rgb[1], rgb[2], 1.0));
    let dot = gfx::circle(128.0, 128.0, 58.0).unwrap();
    gfx::fill(&mut src, &dot, rgba(255, 255, 255, 0.92));
    Rc::new(Image::with_shadow(gfx::mac_icon(&src).unwrap().pixmap))
}

fn items(n: usize) -> Vec<SwitcherItem> {
    const NAMES: [&str; 6] = ["Finder", "Google Chrome", "Telegram", "Visual Studio Code", "Музыка", "Adobe Photoshop 2026 (Beta)"];
    const COLORS: [[u8; 3]; 6] = [[40, 130, 240], [240, 180, 30], [40, 160, 220], [30, 90, 170], [240, 50, 80], [20, 30, 70]];
    (0..n)
        .map(|i| SwitcherItem { name: NAMES[i % 6].into(), icon: (i != 6).then(|| icon(COLORS[i % 6])) })
        .collect()
}

fn switcher(out: &str, name: &str, scale: f32, dark: bool, n: usize, selected: usize) {
    let ctx = Ctx::new(Text::bundled(), Theme { dark }, &Strings::RU);
    let (w, h) = ((1440.0 * scale) as u32, (800.0 * scale) as u32);
    let mut screen = desktop(w, h, scale, dark);
    let mut sw = Switcher::new(items(n), selected, scale, w as f32);
    let (ww, wh) = sw.window_size();
    let (x, y) = ((w as i32 - ww) / 2, (h as i32 - wh) / 2);
    let mut behind = Pixmap::new(ww as u32, wh as u32).unwrap();
    blit(&mut behind, &screen, -x, -y);
    sw.set_backdrop(&behind);
    let mut pm = Pixmap::new(ww as u32, wh as u32).unwrap();
    sw.draw(&mut pm, &ctx);
    blit(&mut screen, &pm, x, y);
    screen.save_png(format!("{out}/{name}.png")).unwrap();
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "out".into());
    std::fs::create_dir_all(&out).unwrap();
    for (scale, dark) in [(1.0, false), (1.0, true), (2.0, false), (2.0, true)] {
        let tag = format!("{}x_{}", scale as u32, if dark { "dark" } else { "light" });
        switcher(&out, &format!("switcher_{tag}"), scale, dark, 6, 1);
    }
    switcher(&out, "switcher_many", 1.0, false, 18, 17);
    switcher(&out, "switcher_long_name", 1.0, true, 6, 5);
}
