//! Renders the app logo (README) and the icon sizes for the .exe.
//!
//! cargo run --release -p macrust-ui --example logo -- docs assets

use macrust_ui::gfx::{self, rgba};
use macrust_ui::glyphs;
use macrust_ui::tiny_skia::{GradientStop, LinearGradient, Pixmap, Point, SpreadMode, Transform};

fn logo(size: u32) -> Pixmap {
    let n = size as f32;
    let mut pm = Pixmap::new(size, size).unwrap();
    // Small sizes get less margin, so the 16 px icon is not a speck.
    let small = size <= 32;
    let inset = if small { (n * 0.03).round() } else { n * 0.09 };
    let side = n - 2.0 * inset;
    let tile = gfx::squircle(inset, inset, side, side, side * 0.225).unwrap();
    if !small {
        gfx::ShadowTex::new(side * 0.225, n * 0.02).draw(&mut pm, inset, inset + n * 0.012, side, side, rgba(0, 0, 0, 0.26));
    }
    // One hue, iron oxide, lit from above.
    let rust = LinearGradient::new(
        Point::from_xy(0.0, inset),
        Point::from_xy(0.0, inset + side),
        vec![GradientStop::new(0.0, rgba(236, 114, 64, 1.0)), GradientStop::new(1.0, rgba(194, 60, 24, 1.0))],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap();
    gfx::fill_shader(&mut pm, &tile, rust);
    let g = if small { (side * 0.7).round() } else { side * 0.62 };
    let at = if small { ((n - g) / 2.0).round() } else { (n - g) / 2.0 };
    glyphs::logo(&mut pm, at, at, g, rgba(255, 255, 255, 1.0), size >= 48);
    pm
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let docs = args.first().cloned().unwrap_or_else(|| "docs".into());
    let assets = args.get(1).cloned().unwrap_or_else(|| "assets".into());
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::create_dir_all(&assets).unwrap();
    logo(512).save_png(format!("{docs}/logo.png")).unwrap();
    for s in [16, 24, 32, 48, 64, 128, 256] {
        logo(s).save_png(format!("{assets}/icon-{s}.png")).unwrap();
    }
}
