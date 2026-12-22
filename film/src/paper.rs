//! Cut-paper pictures: walls, icons and the windows of made-up apps.
use std::f32::consts::TAU;
use std::rc::Rc;

use macrust_ui::gfx::{self, Image, rgba};
use macrust_ui::text::{Text, Weight};
use macrust_ui::tiny_skia::{Color, FillRule, Path, PathBuilder, Pixmap, Transform};

pub const W: u32 = 1920;
pub const H: u32 = 1080;

pub fn hex(v: u32) -> Color {
    rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0)
}
pub const IVORY: u32 = 0xF0EEE6;
pub const CLAY: u32 = 0xD97757;
pub const OAT: u32 = 0xE3DACC;
pub const OLIVE: u32 = 0x788C5D;
pub const SKY: u32 = 0x6A9BCC;
pub const HEATHER: u32 = 0xCBCADB;
pub const CACTUS: u32 = 0xBCD1CA;
pub const SLATE: u32 = 0x141413;
pub const FIG: u32 = 0xC46686;
pub const KRAFT: u32 = 0xD4A27F;

/// A closed smooth curve through `pts`.
pub fn smooth(pts: &[(f32, f32)]) -> Path {
    let n = pts.len();
    let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let mut pb = PathBuilder::new();
    let s = mid(pts[n - 1], pts[0]);
    pb.move_to(s.0, s.1);
    for i in 0..n {
        let m = mid(pts[i], pts[(i + 1) % n]);
        pb.quad_to(pts[i].0, pts[i].1, m.0, m.1);
    }
    pb.close();
    pb.finish().unwrap()
}

/// A round of paper cut by hand.
pub fn blob(cx: f32, cy: f32, rx: f32, ry: f32, seed: f32) -> Path {
    let pts: Vec<_> = (0..14)
        .map(|i| {
            let a = i as f32 / 14.0 * TAU;
            let k = 1.0
                + 0.022 * (a * 2.0 + seed).sin()
                + 0.018 * (a * 3.0 + seed * 2.3).cos()
                + 0.012 * (a * 5.0 + seed * 5.1).sin();
            (cx + rx * k * a.cos(), cy + ry * k * a.sin())
        })
        .collect();
    smooth(&pts)
}

/// Ground whose edge runs through `ys`, evenly spaced across the frame.
pub fn hill(ys: &[f32]) -> Path {
    let step = (W as f32 + 400.0) / (ys.len() - 1) as f32;
    let mut pts: Vec<_> = ys
        .iter()
        .enumerate()
        .map(|(i, &y)| (-200.0 + i as f32 * step, y))
        .collect();
    pts.push((W as f32 + 900.0, H as f32 + 700.0));
    pts.push((-900.0, H as f32 + 700.0));
    smooth(&pts)
}

pub fn sheet(pm: &mut Pixmap, p: &Path, c: Color) {
    // A sheet lies on the one below: a tight, soft shadow.
    for (d, a) in [(9.0, 0.02), (6.0, 0.03), (3.0, 0.04)] {
        if let Some(q) = p.clone().transform(Transform::from_translate(d * 0.3, d)) {
            gfx::fill(pm, &q, rgba(20, 20, 19, a));
        }
    }
    gfx::fill(pm, p, c);
}

/// A sprig: an ink stem with paper leaves.
pub fn sprig(pm: &mut Pixmap, x: f32, y: f32, h: f32, lean: f32, leaf: Color) {
    let at = |t: f32| (x + lean * h * t * t, y - h * t);
    for i in 0..5 {
        let t = 0.28 + i as f32 * 0.17;
        let (px, py) = at(t);
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let l = h * (0.34 - 0.035 * i as f32);
        let a = -0.62 * side
            + if side < 0.0 {
                std::f32::consts::PI
            } else {
                0.0
            }
            + lean * 0.4;
        let (c, s) = (a.cos(), a.sin());
        let to = |u: f32, v: f32| (px + u * c - v * s, py + u * s + v * c);
        let mut pb = PathBuilder::new();
        pb.move_to(px, py);
        let (a1, b, a2) = (to(l * 0.45, -l * 0.34), to(l, 0.0), to(l * 0.5, l * 0.3));
        pb.quad_to(a1.0, a1.1, b.0, b.1);
        pb.quad_to(a2.0, a2.1, px, py);
        pb.close();
        sheet(pm, &pb.finish().unwrap(), leaf);
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    let (m, e) = (at(0.55), at(1.0));
    pb.quad_to(m.0 - lean * h * 0.12, m.1, e.0, e.1);
    gfx::stroke_round(pm, &pb.finish().unwrap(), hex(SLATE), 5.0);
}

pub fn flat(c: u32) -> Pixmap {
    let mut pm = Pixmap::new(W, H).unwrap();
    pm.fill(hex(c));
    pm
}

pub fn wall(n: usize) -> Pixmap {
    match n {
        // Title: a clay sun over olive ground.
        0 => {
            let mut p = flat(IVORY);
            sheet(&mut p, &blob(1530.0, 850.0, 235.0, 235.0, 0.4), hex(CLAY));
            sheet(
                &mut p,
                &hill(&[820.0, 850.0, 930.0, 960.0, 900.0, 830.0, 800.0]),
                hex(CACTUS),
            );
            sheet(
                &mut p,
                &hill(&[990.0, 930.0, 900.0, 940.0, 1010.0, 1010.0, 960.0]),
                hex(OLIVE),
            );
            p
        }
        1 => {
            let mut p = flat(HEATHER);
            sheet(&mut p, &blob(300.0, 420.0, 520.0, 470.0, 1.1), hex(SKY));
            sheet(
                &mut p,
                &hill(&[1010.0, 960.0, 960.0, 1000.0, 1000.0, 900.0, 860.0]),
                hex(IVORY),
            );
            sprig(&mut p, 1590.0, 1100.0, 430.0, 0.22, hex(OLIVE));
            p
        }
        2 => {
            let mut p = flat(OAT);
            sheet(&mut p, &blob(960.0, 1130.0, 900.0, 520.0, 2.0), hex(CLAY));
            sheet(&mut p, &blob(1310.0, 1150.0, 520.0, 330.0, 0.7), hex(KRAFT));
            sheet(&mut p, &blob(480.0, 1170.0, 470.0, 330.0, 3.4), hex(FIG));
            p
        }
        3 => {
            let mut p = flat(CACTUS);
            sheet(&mut p, &blob(1640.0, 210.0, 430.0, 400.0, 0.2), hex(IVORY));
            sheet(
                &mut p,
                &hill(&[760.0, 700.0, 640.0, 690.0, 800.0, 850.0, 820.0]),
                hex(OLIVE),
            );
            p
        }
        4 => {
            let mut p = flat(CLAY);
            sheet(&mut p, &blob(960.0, 520.0, 760.0, 420.0, 2.6), hex(OAT));
            sheet(&mut p, &blob(1420.0, 700.0, 330.0, 260.0, 1.4), hex(SKY));
            sheet(&mut p, &blob(560.0, 330.0, 280.0, 230.0, 0.3), hex(OLIVE));
            p
        }
        5 => {
            let mut p = flat(SKY);
            sheet(
                &mut p,
                &hill(&[420.0, 380.0, 460.0, 560.0, 520.0, 400.0, 350.0]),
                hex(HEATHER),
            );
            sheet(
                &mut p,
                &hill(&[820.0, 880.0, 860.0, 780.0, 760.0, 820.0, 860.0]),
                hex(IVORY),
            );
            p
        }
        6 => {
            let mut p = flat(OAT);
            sheet(&mut p, &blob(420.0, 300.0, 460.0, 400.0, 1.9), hex(CACTUS));
            sheet(&mut p, &blob(1500.0, 420.0, 480.0, 440.0, 0.9), hex(CLAY));
            p
        }
        7 => {
            let mut p = flat(OLIVE);
            sheet(
                &mut p,
                &blob(1560.0, 420.0, 640.0, 560.0, 1.3),
                hex(HEATHER),
            );
            sheet(&mut p, &blob(1330.0, 860.0, 380.0, 320.0, 2.2), hex(CLAY));
            p
        }
        _ => {
            let mut p = flat(IVORY);
            sheet(&mut p, &blob(1620.0, 250.0, 210.0, 210.0, 0.4), hex(CLAY));
            sheet(
                &mut p,
                &hill(&[960.0, 1000.0, 1010.0, 960.0, 900.0, 880.0, 900.0]),
                hex(CACTUS),
            );
            sprig(&mut p, 1660.0, 1100.0, 520.0, 0.12, hex(OLIVE));
            sprig(&mut p, 1500.0, 1110.0, 330.0, -0.2, hex(OLIVE));
            p
        }
    }
}

#[derive(Clone, Copy)]
pub enum Mark {
    Face,
    Globe,
    Mail,
    Note,
    Lines,
    Prompt,
    Gear,
    Photo,
    Chat,
}

pub fn icon(bg: u32, fg: u32, m: Mark) -> Rc<Image> {
    let mut pm = Pixmap::new(256, 256).unwrap();
    gfx::fill(
        &mut pm,
        &gfx::squircle(25.0, 25.0, 206.0, 206.0, 46.0).unwrap(),
        hex(bg),
    );
    let c = hex(fg);
    let line = |pm: &mut Pixmap, pts: &[(f32, f32)], w: f32| {
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        pts[1..].iter().for_each(|p| pb.line_to(p.0, p.1));
        gfx::stroke_round(pm, &pb.finish().unwrap(), c, w);
    };
    match m {
        Mark::Face => {
            line(&mut pm, &[(100.0, 95.0), (100.0, 116.0)], 13.0);
            line(&mut pm, &[(156.0, 95.0), (156.0, 116.0)], 13.0);
            let mut pb = PathBuilder::new();
            pb.move_to(82.0, 150.0);
            pb.quad_to(128.0, 194.0, 174.0, 150.0);
            gfx::stroke_round(&mut pm, &pb.finish().unwrap(), c, 13.0);
        }
        Mark::Globe => {
            gfx::stroke(&mut pm, &gfx::circle(128.0, 128.0, 56.0).unwrap(), c, 12.0);
            line(&mut pm, &[(72.0, 128.0), (184.0, 128.0)], 11.0);
            let mut pb = PathBuilder::new();
            pb.move_to(128.0, 72.0);
            pb.quad_to(176.0, 128.0, 128.0, 184.0);
            pb.quad_to(80.0, 128.0, 128.0, 72.0);
            gfx::stroke_round(&mut pm, &pb.finish().unwrap(), c, 11.0);
        }
        Mark::Mail => {
            gfx::fill(
                &mut pm,
                &gfx::squircle(66.0, 84.0, 124.0, 90.0, 12.0).unwrap(),
                c,
            );
            let mut pb = PathBuilder::new();
            pb.move_to(74.0, 96.0);
            pb.line_to(128.0, 136.0);
            pb.line_to(182.0, 96.0);
            gfx::stroke_round(&mut pm, &pb.finish().unwrap(), hex(bg), 10.0);
        }
        Mark::Note => macrust_ui::glyphs::music_note(&mut pm, 70.0, 68.0, 120.0, c),
        Mark::Lines => {
            for (i, w) in [106.0, 106.0, 66.0].iter().enumerate() {
                let y = 98.0 + 30.0 * i as f32;
                line(&mut pm, &[(75.0, y), (75.0 + w, y)], 13.0);
            }
        }
        Mark::Prompt => {
            line(
                &mut pm,
                &[(78.0, 96.0), (112.0, 126.0), (78.0, 156.0)],
                14.0,
            );
            line(&mut pm, &[(128.0, 160.0), (176.0, 160.0)], 14.0);
        }
        Mark::Gear => macrust_ui::glyphs::gear(&mut pm, 68.0, 68.0, 120.0, c),
        Mark::Photo => {
            gfx::fill(&mut pm, &gfx::circle(164.0, 96.0, 17.0).unwrap(), c);
            let mut pb = PathBuilder::new();
            pb.move_to(66.0, 178.0);
            pb.line_to(108.0, 112.0);
            pb.line_to(136.0, 152.0);
            pb.line_to(154.0, 130.0);
            pb.line_to(190.0, 178.0);
            pb.close();
            gfx::fill(&mut pm, &pb.finish().unwrap(), c);
        }
        Mark::Chat => {
            gfx::fill(
                &mut pm,
                &gfx::squircle(66.0, 78.0, 124.0, 84.0, 34.0).unwrap(),
                c,
            );
            let mut pb = PathBuilder::new();
            pb.move_to(92.0, 150.0);
            pb.line_to(86.0, 188.0);
            pb.line_to(128.0, 156.0);
            pb.close();
            gfx::fill(&mut pm, &pb.finish().unwrap(), c);
        }
    }
    Rc::new(Image::with_shadow(pm))
}

/// A cut-paper landscape used as a photo.
pub fn picture(w: u32, h: u32, seed: u32) -> Pixmap {
    let mut pm = Pixmap::new(w, h).unwrap();
    let set = [
        [CACTUS, CLAY, OLIVE, SLATE],
        [HEATHER, IVORY, SKY, OLIVE],
        [OAT, FIG, CLAY, KRAFT],
        [SKY, IVORY, CACTUS, OLIVE],
    ][seed as usize % 4];
    pm.fill(hex(set[0]));
    let (wf, hf) = (w as f32, h as f32);
    let k = seed as f32;
    gfx::fill(
        &mut pm,
        &blob(
            wf * (0.3 + 0.12 * (k * 1.7).sin().abs() * 3.0),
            hf * 0.36,
            hf * 0.17,
            hf * 0.17,
            k,
        ),
        hex(set[1]),
    );
    for (i, y) in [0.62f32, 0.8].iter().enumerate() {
        let mut pts: Vec<_> = (0..6)
            .map(|j| {
                (
                    wf * (j as f32 * 0.28 - 0.2),
                    hf * (y + 0.09 * (j as f32 * 1.9 + k + i as f32 * 2.0).sin()),
                )
            })
            .collect();
        pts.push((wf * 1.6, hf * 1.6));
        pts.push((-wf * 0.6, hf * 1.6));
        gfx::fill(&mut pm, &smooth(&pts), hex(set[2 + i]));
    }
    pm
}

#[derive(Clone, Copy)]
pub enum App {
    Letter,
    Chart,
    Photo,
    Chat,
    Code,
}

/// A window of a made-up Windows app, with Windows' own caption buttons.
pub fn window(ui: &Text, serif: &Text, app: App, title: &str, w: u32, h: u32, s: f32) -> Pixmap {
    let mut pm = Pixmap::new(w, h).unwrap();
    let (wf, hf) = (w as f32, h as f32);
    let dark = matches!(app, App::Code);
    let (bg, ink) = if dark {
        (hex(0x262624), hex(IVORY))
    } else {
        (hex(0xFAF9F5), hex(SLATE))
    };
    pm.fill(bg);
    let bar = 32.0 * s;
    gfx::fill_rect(
        &mut pm,
        0.0,
        0.0,
        wf,
        bar,
        if dark { hex(0x1C1C1A) } else { hex(0xEDEAE0) },
    );
    ui.draw(
        &mut pm,
        title,
        14.0 * s,
        20.5 * s,
        12.0 * s,
        Weight::Regular,
        gfx::fade(ink, 0.8),
        None,
    );
    let c = gfx::fade(ink, 0.75);
    let (y, r) = (bar / 2.0, 5.0 * s);
    let seg = |pm: &mut Pixmap, a: (f32, f32), b: (f32, f32)| {
        let mut pb = PathBuilder::new();
        pb.move_to(a.0, a.1);
        pb.line_to(b.0, b.1);
        gfx::stroke(pm, &pb.finish().unwrap(), c, s);
    };
    let x = wf - 23.0 * s;
    seg(&mut pm, (x - r, y - r), (x + r, y + r));
    seg(&mut pm, (x - r, y + r), (x + r, y - r));
    let x = x - 46.0 * s;
    gfx::stroke(
        &mut pm,
        &gfx::squircle(x - r, y - r, 2.0 * r, 2.0 * r, 1.5 * s).unwrap(),
        c,
        s,
    );
    let x = x - 46.0 * s;
    seg(&mut pm, (x - r, y), (x + r, y));

    let bars = |pm: &mut Pixmap, x: f32, y: f32, widths: &[f32], step: f32, col: Color| {
        for (i, w) in widths.iter().enumerate().filter(|w| *w.1 > 2.0) {
            let q = gfx::squircle(x, y + step * i as f32, *w, 7.0 * s, 3.5 * s).unwrap();
            gfx::fill(pm, &q, col);
        }
    };
    match app {
        App::Letter => {
            let m = wf * 0.13;
            serif.draw(
                &mut pm,
                "Notes on paper",
                m,
                bar + 74.0 * s,
                34.0 * s,
                Weight::Regular,
                ink,
                None,
            );
            let t = wf - 2.0 * m;
            let ws: Vec<f32> = [
                1.0, 0.94, 0.98, 0.6, 0.0, 0.97, 1.0, 0.9, 0.95, 0.42, 0.0, 1.0, 0.93, 0.7,
            ]
            .iter()
            .map(|k| (k * t).max(1.0))
            .collect();
            bars(
                &mut pm,
                m,
                bar + 104.0 * s,
                &ws,
                20.0 * s,
                gfx::fade(ink, 0.17),
            );
        }
        App::Chart => {
            let m = 34.0 * s;
            serif.draw(
                &mut pm,
                "Rainfall, mm",
                m,
                bar + 50.0 * s,
                24.0 * s,
                Weight::Regular,
                ink,
                None,
            );
            let base = hf - 40.0 * s;
            let n = 9;
            let step = (wf - 2.0 * m) / n as f32;
            for i in 0..n {
                let k = [0.35, 0.5, 0.42, 0.7, 0.95, 0.8, 0.58, 0.44, 0.3][i];
                let bh = (base - bar - 90.0 * s) * k;
                let q = gfx::squircle(m + step * i as f32, base - bh, step * 0.66, bh, 4.0 * s)
                    .unwrap();
                gfx::fill(&mut pm, &q, hex(if i == 4 { CLAY } else { SKY }));
            }
            gfx::fill_rect(
                &mut pm,
                m,
                base,
                wf - 2.0 * m - step * 0.34,
                1.5 * s,
                gfx::fade(ink, 0.4),
            );
        }
        App::Photo => {
            let p = picture(w, h - bar as u32, 0);
            pm.draw_pixmap(
                0,
                bar as i32,
                p.as_ref(),
                &Default::default(),
                Transform::identity(),
                None,
            );
        }
        App::Chat => {
            let mut y = bar + 24.0 * s;
            for (k, me) in [
                (0.5, false),
                (0.62, true),
                (0.38, false),
                (0.46, true),
                (0.58, false),
            ] {
                let bw = wf * k;
                let bh = 40.0 * s;
                let x = if me { wf - bw - 22.0 * s } else { 22.0 * s };
                gfx::fill(
                    &mut pm,
                    &gfx::squircle(x, y, bw, bh, 16.0 * s).unwrap(),
                    hex(if me { SKY } else { OAT }),
                );
                bars(
                    &mut pm,
                    x + 16.0 * s,
                    y + 16.5 * s,
                    &[bw - 32.0 * s],
                    0.0,
                    if me { hex(IVORY) } else { gfx::fade(ink, 0.35) },
                );
                y += 54.0 * s;
            }
        }
        App::Code => {
            let cols = [CLAY, SKY, IVORY, CACTUS, KRAFT];
            for i in 0..((hf - bar - 30.0 * s) / (19.0 * s)) as usize {
                let ind =
                    [0.0, 1.0, 1.0, 2.0, 2.0, 1.0, 0.0, 0.0, 1.0, 2.0, 1.0][i % 11] * 22.0 * s;
                let mut x = 24.0 * s + ind;
                for j in 0..(1 + (i * 7 + 2) % 4) {
                    let ww = (26.0 + ((i * 13 + j * 29) % 56) as f32) * s;
                    let q = gfx::squircle(
                        x,
                        bar + 22.0 * s + 19.0 * s * i as f32,
                        ww,
                        7.0 * s,
                        3.5 * s,
                    )
                    .unwrap();
                    gfx::fill(&mut pm, &q, gfx::fade(hex(cols[(i + j * 2) % 5]), 0.85));
                    x += ww + 9.0 * s;
                }
            }
        }
    }
    // Windows 11 corners.
    let mut out = Pixmap::new(w, h).unwrap();
    gfx::fill_from(
        &mut out,
        &gfx::squircle(0.0, 0.0, wf, hf, 8.0 * s).unwrap(),
        &pm,
    );
    out
}

/// The Windows pointer: white with a dark edge.
pub fn pointer(pm: &mut Pixmap, x: f32, y: f32, s: f32) {
    let pts = [
        (0.0, 0.0),
        (0.0, 17.0),
        (4.0, 13.2),
        (6.6, 19.2),
        (9.2, 18.1),
        (6.6, 12.2),
        (12.0, 12.2),
    ];
    let path = |dx: f32, dy: f32| {
        let mut pb = PathBuilder::new();
        pb.move_to(x + dx, y + dy);
        pts[1..]
            .iter()
            .for_each(|p| pb.line_to(x + dx + p.0 * s, y + dy + p.1 * s));
        pb.close();
        pb.finish().unwrap()
    };
    for (d, a) in [(4.0, 0.06), (2.5, 0.09)] {
        gfx::stroke_round(pm, &path(0.5, d), rgba(0, 0, 0, a), 4.0);
        gfx::fill(pm, &path(0.5, d), rgba(0, 0, 0, a));
    }
    let p = path(0.0, 0.0);
    pm.fill_path(
        &p,
        &gfx::paint(rgba(255, 255, 255, 1.0)),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    gfx::stroke_round(pm, &p, hex(SLATE), 1.1 * s);
    gfx::fill(pm, &p, rgba(255, 255, 255, 1.0));
}
