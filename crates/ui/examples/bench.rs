//! Times the shell's hot paths without Windows. Each line is the median of
//! five rounds, per iteration, with the fastest and slowest round.
//!
//! cargo run --release -p macrust-ui --example bench

use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

use macrust_ui::dock::{Dock, DockConfig, DockEntry, Fallback, Section};
use macrust_ui::files::Browser;
use macrust_ui::files::art::Art;
use macrust_ui::files::layout::View;
use macrust_ui::files::model::Entry;
use macrust_ui::files::strings::FileStrings;
use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::menu::{MenuEntry, PopupMenu};
use macrust_ui::menubar::{MenuBar, Status};
use macrust_ui::strings::Strings;
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::wallpaper::{self, Vibrancy};
use macrust_ui::{Ctx, WinRect};

const ROUNDS: usize = 5;

fn bench(name: &str, iterations: usize, mut f: impl FnMut(usize)) {
    for i in 0..iterations.min(8) {
        f(i);
    }
    let mut ms: Vec<f64> = (0..ROUNDS)
        .map(|_| {
            let t = Instant::now();
            for i in 0..iterations {
                f(i);
            }
            t.elapsed().as_secs_f64() * 1000.0 / iterations as f64
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!("{name:<34} {:>8.3} ms  ({:.3} .. {:.3})", ms[ROUNDS / 2], ms[0], ms[ROUNDS - 1]);
}

fn icon(i: usize) -> Rc<Image> {
    let mut pm = Pixmap::new(256, 256).expect("icon");
    if let Some(p) = gfx::squircle(24.0, 24.0, 208.0, 208.0, 46.0) {
        gfx::fill(&mut pm, &p, rgba(40 + 20 * i as u8, 120, 220, 1.0));
    }
    Rc::new(Image::with_shadow(pm))
}

fn pixmap(r: WinRect) -> Pixmap {
    Pixmap::new(r.w.max(1) as u32, r.h.max(1) as u32).expect("window pixmap")
}

fn main() {
    let start = Instant::now();
    for scale in [1.0f32, 2.0] {
        let (w, h) = (1920.0 * scale, 1080.0 * scale);
        let wall = wallpaper::procedural(w as u32, h as u32, true);
        let mut ctx = Ctx::new(Text::bundled(), Theme { dark: true }, &Strings::EN);
        ctx.vibrancy = Some(Vibrancy::new(&wall));
        let x = scale as u32;

        bench(&format!("wallpaper material {x}x"), 3, |_| {
            black_box(Vibrancy::new(&wall));
        });

        let mut dock = Dock::new(DockConfig { magnify: true, ..DockConfig::default() });
        dock.set_screen(w, h, scale);
        dock.set_entries(
            (0..10)
                .map(|i| DockEntry {
                    key: format!("app{i}"),
                    label: format!("Application {i}"),
                    icon: Some(icon(i)),
                    picture: None,
                    running: i % 2 == 0,
                    section: Section::Apps,
                    fallback: Fallback::App,
                    pinned: true,
                })
                .collect(),
        );
        let r = dock.window_rect();
        let mut pm = pixmap(r);
        bench(&format!("dock magnification frame {x}x"), 120, |i| {
            let px = r.w as f32 * (0.35 + 0.3 * (i % 60) as f32 / 60.0);
            dock.mouse_move(px, r.h as f32 - 30.0 * scale);
            dock.update(1.0 / 120.0);
            dock.draw(&mut pm, &ctx);
        });
        let mut behind = pixmap(r);
        behind.data_mut().copy_from_slice(&wall.data()[..(r.w * r.h * 4) as usize]);
        bench(&format!("dock glass on new backdrop {x}x"), 40, |_| {
            dock.set_backdrop(&behind);
            dock.draw(&mut pm, &ctx);
        });

        let mut bar = MenuBar::new();
        bar.set_screen(w, scale, &ctx);
        let mut bpm = pixmap(bar.window_rect());
        bench(&format!("menu bar relayout + draw {x}x"), 200, |i| {
            let status = Status {
                app: "Finder".into(),
                menus: ["File", "Edit", "View", "Go"].map(String::from).to_vec(),
                lang: "EN".into(),
                battery: Some((82, false)),
                wifi: Some(true),
                clock: Strings::EN.clock(5, 21, 10, 14, (i % 60) as u32),
                ..Status::default()
            };
            bar.set_status(status, &ctx);
            bar.draw(&mut bpm, &ctx);
        });

        let entries: Vec<MenuEntry> = (0..14)
            .map(|i| if i % 5 == 4 { MenuEntry::sep() } else { MenuEntry::item(format!("Menu command number {i}"), i).shortcut("Ctrl+N") })
            .collect();
        let mut menu = PopupMenu::new(entries, 0, scale, &ctx);
        let (mw, mh) = menu.window_size();
        let mut mpm = pixmap(WinRect { x: 0, y: 0, w: mw, h: mh });
        let mut under = mpm.clone();
        under.data_mut().copy_from_slice(&wall.data()[..(mw * mh * 4) as usize]);
        menu.set_backdrop(&under);
        bench(&format!("popup menu draw {x}x"), 100, |i| {
            menu.mouse_move(mw as f32 / 2.0, mh as f32 * (i % 20) as f32 / 20.0);
            menu.draw(&mut mpm, &ctx);
        });
        bench(&format!("glass sheet on new backdrop {x}x"), 30, |_| {
            menu.set_backdrop(&under);
            menu.draw(&mut mpm, &ctx);
        });
    }

    let ctx = Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::EN);
    let mut b = Browser::new(&FileStrings::EN, Rc::new(Art::new()), 1440.0, 900.0, 1.0);
    let _ = b.navigate("C:\\big");
    let entries = (0..2_000).map(|i| Entry::new(format!("A file with a fairly long name {i}.dat"), i % 50 == 0, i * 1000, 0, 0)).collect();
    b.loaded(entries, Vec::new(), true, None);
    let _ = b.set_view(View::List);
    for _ in 0..45 {
        b.tick(1.0 / 120.0);
    }
    let mut pm = Pixmap::new(1440, 900).expect("finder pixmap");
    bench("finder list frame 1440x900", 60, |i| {
        b.wheel(if i % 60 < 30 { 37.0 } else { -37.0 }, false);
        b.draw(&mut pm, &ctx);
    });
    println!("total {:.0} s", start.elapsed().as_secs_f64());
}
