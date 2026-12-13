//! Exercise the Finder's real key/click, model and drawing routes with
//! synthetic files. This is a CPU renderer benchmark, not a DWM/FPS test.
//! cargo run --release -p macrust-ui --example finder_motion -- [shot-dir]

use std::rc::Rc;
use std::time::Instant;

use macrust_ui::files::art::{Art, PlaceIcon};
use macrust_ui::files::model::{Entry, Listing};
use macrust_ui::files::strings::FileStrings;
use macrust_ui::files::view::vk;
use macrust_ui::files::{Action, Browser, Place, Section};
use macrust_ui::gfx::{Image, rgba};
use macrust_ui::strings::Strings;
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::tiny_skia::Pixmap;
use macrust_ui::{Ctx, Mods};

const HOME: &str = r"C:\Demo\Downloads";
const NEXT: &str = r"C:\Demo\Pictures";

#[derive(Clone, Copy)]
enum Scenario {
    Navigate,
    View,
    Inspector,
    Look,
    Scroll,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Self::Navigate => "navigate",
            Self::View => "view",
            Self::Inspector => "inspector",
            Self::Look => "quick-look",
            Self::Scroll => "scroll",
        }
    }

    fn perform(self, b: &mut Browser, ctx: &Ctx, thumbnail: &Rc<Image>) {
        match self {
            Self::Navigate => {
                let (_, _, cy) = b.sidebar_rows()[1];
                let x = b.frame().sidebar.x + 36.0 * b.scale;
                b.mouse_down(x, cy, Mods::default(), false, &ctx.text);
                let result = b.mouse_up(x, cy, &ctx.text);
                assert!(result.iter().any(|a| matches!(a, Action::Navigate(path) if path == NEXT)));
                b.loaded(entries(false), vec![], true, None);
            }
            Self::View => {
                assert!(b.key(vk::KEY_2, Mods { ctrl: true, ..Default::default() }).is_some());
            }
            Self::Inspector => {
                assert!(b.key(vk::P, Mods { alt: true, ..Default::default() }).is_some());
                ready_icons(b, thumbnail);
            }
            Self::Look => {
                assert!(b.key(vk::SPACE, Mods::default()).is_some());
                ready_icons(b, thumbnail);
            }
            Self::Scroll => b.wheel(370.0, true),
        }
    }
}

fn entries(first: bool) -> Vec<Entry> {
    (0..460).map(|i| {
        let n = (i * 197 + 31) % 460;
        let name = match n {
            0 => "0-fixture.png".into(),
            _ if first => format!("Image {n:03} — a sample with a longer name.png"),
            _ => format!("Trip {n:03} — a sample with a longer name.png"),
        };
        Entry::new(name, false, 128 * n + 1, 0, 0)
    }).collect()
}

fn ready_icons(b: &mut Browser, thumbnail: &Rc<Image>) {
    for req in b.icon_requests() {
        b.icon_loaded(req.key, Some(thumbnail.clone()));
    }
}

fn thumbnail() -> Rc<Image> {
    let mut pm = Pixmap::new(768, 526).unwrap();
    pm.fill(rgba(63, 115, 154, 1.0));
    for (i, dst) in pm.data_mut().chunks_exact_mut(4).enumerate() {
        dst[0] = (i % 768) as u8;
        dst[1] = (22 + (i / 768) / 3) as u8;
    }
    Rc::new(Image::new(pm))
}

fn init(ctx: &Ctx, pic: &Rc<Image>, w: u32, h: u32, scale: f32) -> Browser {
    let fs = &FileStrings::EN;
    let mut b = Browser::new(fs, Rc::new(Art::new()), w as f32, h as f32, scale);
    b.sections = vec![Section { title: "Favourites", places: vec![
        Place { name: "Downloads".into(), path: HOME.into(), icon: PlaceIcon::Downloads, eject: false },
        Place { name: "Pictures".into(), path: NEXT.into(), icon: PlaceIcon::Pictures, eject: false },
    ] }];
    b.navigate(HOME);
    b.loaded(entries(true), vec![], true, None);
    b.list.select_only(b.list.position_of("0-fixture.png").unwrap());
    ready_icons(&mut b, pic);
    let mut pm = Pixmap::new(w, h).unwrap();
    b.draw(&mut pm, ctx);
    b.dirty = false;
    b
}

fn sort_ms() -> f64 {
    let path_names = (0..20_000).map(|i| {
        let n = (i * 9413 + 7453) % 20_000;
        Entry::new(format!("chapter {n} part {} №{}", n % 397, n % 793), false, n as u64, 0, 0)
    }).collect();
    let mut list = Listing::default();
    let began = Instant::now();
    list.extend(path_names);
    std::hint::black_box(list);
    began.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let snapshot_dir = std::env::args_os().nth(1);
    if let Some(dir) = &snapshot_dir { std::fs::create_dir_all(dir).unwrap(); }
    let ctx = Ctx::new(Text::bundled(), Theme { dark: false }, &Strings::EN);
    let pic = thumbnail();
    for (w, h, scale) in [(920, 560, 1.0), (1500, 900, 1.25)] {
        let mut pm = Pixmap::new(w, h).unwrap();
        for case in [Scenario::Navigate, Scenario::View, Scenario::Inspector, Scenario::Look, Scenario::Scroll] {
            let mut tries = Vec::new();
            let mut cold = Vec::new();
            let mut steady = Vec::new();
            let mut requested = 0;
            // Each repetition follows a new gesture. The clock deliberately
            // supplies the same 60-Hz samples to both versions.
            for trial in 0..6 {
                let mut b = init(&ctx, &pic, w, h, scale);
                case.perform(&mut b, &ctx, &pic);
                requested = b.timer_ms();
                for frame in 1..=12 {
                    b.tick(1.0 / 60.0);
                    if matches!(case, Scenario::Navigate | Scenario::Scroll) {
                        ready_icons(&mut b, &pic);
                    }
                    let start = Instant::now();
                    b.draw(&mut pm, &ctx);
                    if trial > 0 {
                        let ms = start.elapsed().as_secs_f64() * 1000.0;
                        tries.push(ms);
                        if frame == 1 { cold.push(ms); }
                        else if frame <= 9 { steady.push(ms); }
                    }
                    std::hint::black_box(&pm);
                    b.dirty = false;
                    if trial == 0 && frame == 7 && let Some(dir) = &snapshot_dir {
                        pm.save_png(std::path::Path::new(dir).join(format!("{w}-{}.png", case.name()))).unwrap();
                    }
                }
            }
            tries.sort_by(f64::total_cmp);
            cold.sort_by(f64::total_cmp);
            steady.sort_by(f64::total_cmp);
            println!("{w}x{h} {} request {requested} ms; raster p50 {:.2} ms p95 {:.2} ms n={}, cold p50 {:.2} ms, steady p95 {:.2} ms", case.name(),
                tries[tries.len() / 2], tries[tries.len() * 95 / 100], tries.len(), cold[cold.len() / 2], steady[steady.len() * 95 / 100]);
        }
    }
    let mut sort: Vec<_> = (0..7).map(|_| sort_ms()).collect();
    sort.sort_by(f64::total_cmp);
    println!("20k folder natural sort median {:.2} ms (fixed shuffled fixture)", sort[sort.len() / 2]);
}
