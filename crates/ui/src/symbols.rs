//! Small line symbols in front of menu rows, in the manner of Tahoe's menus:
//! about 11 pt of ink, a 1.1 pt round pen.
//!
//! Each symbol is a short program over a 24 x 24 grid: `M x y`, `L x y`,
//! `H x`, `V y`, `C x1 y1 x2 y2 x y` and `Z` as in SVG, `R x y w h r` a
//! rounded rectangle, `O x y r` a circle, `A x y r from to` an arc in degrees
//! (clockwise from 3 o'clock) that starts its own line, `F` fills what
//! follows and `S` goes back to the pen, `X` mirrors left and right.

use tiny_skia::{Color, PathBuilder, Pixmap};

use crate::gfx;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Symbol {
    Alias,
    Archive,
    Bag,
    Bubble,
    Clock,
    Columns,
    Computer,
    Copy,
    Cut,
    Download,
    Duplicate,
    Eject,
    Eye,
    EyeSlash,
    Folder,
    FolderPlus,
    Gear,
    Grid,
    Info,
    Link,
    List,
    Lock,
    Minimize,
    More,
    Open,
    Paste,
    PathBar,
    Pencil,
    Person,
    Photo,
    Power,
    Restart,
    RotateLeft,
    RotateRight,
    Share,
    SidebarRight,
    Sleep,
    Sort,
    Terminal,
    TileBottom,
    TileBottomLeft,
    TileBottomRight,
    TileLeft,
    TileRight,
    TileTop,
    TileTopLeft,
    TileTopRight,
    Trash,
    Undo,
    Window,
    WindowPlus,
    X,
    XCircle,
}

/// Pen width on the grid: 1.1 pt when the grid is 12 pt.
const PEN: f32 = 2.2;
pub const GRID: f32 = 24.0;

impl Symbol {
    #[cfg(test)]
    const ALL: [Symbol; 53] = {
        use Symbol::*;
        [
            Alias, Archive, Bag, Bubble, Clock, Columns, Computer, Copy, Cut, Download, Duplicate, Eject, Eye, EyeSlash, Folder,
            FolderPlus, Gear, Grid, Info, Link, List, Lock, Minimize, More, Open, Paste, PathBar, Pencil, Person, Photo, Power,
            Restart, RotateLeft, RotateRight, Share, SidebarRight, Sleep, Sort, Terminal, TileBottom, TileBottomLeft,
            TileBottomRight, TileLeft, TileRight, TileTop, TileTopLeft, TileTopRight, Trash, Undo, Window, WindowPlus, X, XCircle,
        ]
    };

    fn program(self) -> &'static str {
        match self {
            Symbol::Alias => "M 4.5 19.5 V 14 C 4.5 11 6 9.5 9 9.5 H 19.5 M 14.8 4.8 L 19.5 9.5 L 14.8 14.2",
            Symbol::Archive => {
                "R 2.5 4 19 5 1.6 M 4.3 9 V 17.5 C 4.3 19.2 5.1 20 6.8 20 H 17.2 C 18.9 20 19.7 19.2 19.7 17.5 V 9 M 9.5 13 H 14.5"
            }
            Symbol::Bag => {
                "M 5.6 7.8 H 18.4 L 19.4 18 C 19.6 19.9 18.7 20.8 16.9 20.8 H 7.1 C 5.3 20.8 4.4 19.9 4.6 18 Z M 8.5 10.5 V 7 C 8.5 2.3 15.5 2.3 15.5 7 V 10.5"
            }
            Symbol::Bubble => {
                "M 6 4 H 18 C 20.2 4 21.3 5.1 21.3 7.3 V 13.7 C 21.3 15.9 20.2 17 18 17 H 12 L 8 20.8 V 17 H 6 C 3.8 17 2.7 15.9 2.7 13.7 V 7.3 C 2.7 5.1 3.8 4 6 4 Z M 12 7.2 V 10.8 F O 12 13.6 1.25"
            }
            Symbol::Clock => "O 12 12 9.2 M 12 6.4 V 12 H 7.8",
            Symbol::Columns => "R 2.5 4.5 19 15 3.2 M 8.9 4.5 V 19.5 M 15.1 4.5 V 19.5",
            Symbol::Computer => "R 2.3 4 19.4 12.6 2.8 M 12 16.6 V 20.2 M 8 20.2 H 16",
            Symbol::Copy => {
                "M 5.7 7.8 H 9.6 L 14.8 13 V 19.1 C 14.8 20.7 14 21.5 12.4 21.5 H 5.7 C 4.1 21.5 3.3 20.7 3.3 19.1 V 10.2 C 3.3 8.6 4.1 7.8 5.7 7.8 Z M 9.4 8 V 11 C 9.4 12.4 10.1 13.1 11.5 13.1 H 14.6 M 8.2 4.9 C 8.2 3.3 9 2.5 10.6 2.5 H 14.9 L 20.7 8.3 V 14.8 C 20.7 16.4 19.9 17.2 18.3 17.2 M 14.7 2.7 V 6.2 C 14.7 7.6 15.4 8.3 16.8 8.3 H 20.4"
            }
            Symbol::Cut => "O 5.6 7 2.9 O 5.6 17 2.9 M 8.1 8.5 L 21.3 16.6 M 8.1 15.5 L 21.3 7.4",
            Symbol::Download => "O 12 12 9.2 M 12 7 V 16.6 M 8.2 12.9 L 12 16.7 L 15.8 12.9",
            Symbol::Duplicate => {
                "R 7.8 7.8 13.4 13.4 3 M 5.8 16.2 C 3.8 16.2 2.8 15.2 2.8 13.2 V 5.8 C 2.8 3.8 3.8 2.8 5.8 2.8 H 13.2 C 15.2 2.8 16.2 3.8 16.2 5.8 M 14.5 11.3 V 17.7 M 11.3 14.5 H 17.7"
            }
            Symbol::Eject => "M 12 4.2 L 20.2 13.6 H 3.8 Z M 4 18.8 H 20",
            Symbol::Eye => EYE,
            Symbol::EyeSlash => {
                "M 9.3 6 C 10.2 5.7 11.1 5.6 12 5.6 C 16.2 5.6 19.6 7.8 22 12 C 21.2 13.4 20.3 14.6 19.2 15.6 M 6 7.5 C 4.4 8.6 3.1 10.1 2 12 C 4.4 16.2 7.8 18.4 12 18.4 C 13.5 18.4 14.9 18.1 16.1 17.6 M 9.7 10 C 8.2 12.6 11 16 14.2 14.4 M 4 3.6 L 20.2 20.6"
            }
            Symbol::Folder => {
                "M 2.4 6.9 C 2.4 5.1 3.3 4.2 5.1 4.2 H 8.5 C 9 4.2 9.5 4.4 9.9 4.7 L 11.5 6 H 18.9 C 20.7 6 21.6 6.9 21.6 8.7 V 17.1 C 21.6 18.9 20.7 19.8 18.9 19.8 H 5.1 C 3.3 19.8 2.4 18.9 2.4 17.1 Z M 5.6 9.7 H 18.4"
            }
            Symbol::FolderPlus => {
                "M 14.2 6 H 11.5 L 9.9 4.7 C 9.5 4.4 9 4.2 8.5 4.2 H 5.1 C 3.3 4.2 2.4 5.1 2.4 6.9 V 17.1 C 2.4 18.9 3.3 19.8 5.1 19.8 H 18.9 C 20.7 19.8 21.6 18.9 21.6 17.1 V 13 M 5.6 9.7 H 13.5 M 19.2 3 V 10 M 15.7 6.5 H 22.7"
            }
            Symbol::Gear => {
                "O 12 12 7.2 O 12 12 2.6 M 12 4.6 V 2.6 M 12 19.4 V 21.4 M 4.6 12 H 2.6 M 19.4 12 H 21.4 M 6.8 6.8 L 5.4 5.4 M 17.2 17.2 L 18.6 18.6 M 6.8 17.2 L 5.4 18.6 M 17.2 6.8 L 18.6 5.4"
            }
            Symbol::Grid => "R 3.4 3.4 7 7 1.8 R 13.6 3.4 7 7 1.8 R 3.4 13.6 7 7 1.8 R 13.6 13.6 7 7 1.8",
            Symbol::Info => "M 8.6 10.3 H 12.4 V 19.4 M 8.2 19.4 H 16.4 F O 11.9 5.4 1.9",
            Symbol::Link => {
                "M 10.6 7.6 L 13.2 5 C 14.9 3.3 17.3 3.3 19 5 C 20.7 6.7 20.7 9.1 19 10.8 L 15.6 14.2 C 14 15.8 11.7 15.9 10 14.4 M 13.4 16.4 L 10.8 19 C 9.1 20.7 6.7 20.7 5 19 C 3.3 17.3 3.3 14.9 5 13.2 L 8.4 9.8 C 10 8.2 12.3 8.1 14 9.6"
            }
            Symbol::List => "M 9 5.6 H 21 M 9 12 H 21 M 9 18.4 H 21 F O 4.2 5.6 1.6 O 4.2 12 1.6 O 4.2 18.4 1.6",
            Symbol::Lock => "R 5.2 10.4 13.6 10.4 2.8 M 8.2 10.4 V 7.4 C 8.2 2 15.8 2 15.8 7.4 V 10.4",
            Symbol::Minimize => "R 2.6 4.5 18.8 15 3.2 M 8.4 12 H 15.6",
            Symbol::More => "O 12 12 9.2 F O 7.8 12 1.35 O 12 12 1.35 O 16.2 12 1.35",
            Symbol::Open => "R 3.4 3.4 17.2 17.2 4.2 M 8.7 15.3 L 15 9 M 9.8 8.8 H 15.2 V 14.2",
            Symbol::Paste => {
                "M 5.7 7.8 H 9.6 L 14.8 13 V 19.1 C 14.8 20.7 14 21.5 12.4 21.5 H 5.7 C 4.1 21.5 3.3 20.7 3.3 19.1 V 10.2 C 3.3 8.6 4.1 7.8 5.7 7.8 Z M 9.4 8 V 11 C 9.4 12.4 10.1 13.1 11.5 13.1 H 14.6 F M 7.4 5.6 V 4.9 C 7.4 3.2 8.3 2.3 10 2.3 H 18.2 C 19.9 2.3 20.8 3.2 20.8 4.9 V 15.4 C 20.8 17.1 19.9 18 18.2 18 H 17 V 12.1 L 10.5 5.6 Z"
            }
            Symbol::PathBar => "R 2.5 4.5 19 15 3.2 M 2.5 15.2 H 21.5",
            Symbol::Pencil => {
                "F M 3.4 20.6 L 5.3 15.7 L 15.5 5.5 L 18.5 8.5 L 8.3 18.7 Z M 16.6 4.4 L 17.8 3.2 C 18.5 2.5 19.3 2.5 20 3.2 L 20.8 4 C 21.5 4.7 21.5 5.5 20.8 6.2 L 19.6 7.4 Z"
            }
            Symbol::Person => "O 12 12 9.2 F O 12 9.6 3.2 M 5.9 17.9 C 7 15.3 9.2 14.2 12 14.2 C 14.8 14.2 17 15.3 18.1 17.9 C 14.9 21 9.1 21 5.9 17.9 Z",
            Symbol::Photo => "R 2.4 4.4 19.2 15.2 3.2 M 3.2 17.4 L 8.3 12.7 L 12 16 L 16 11.4 L 21 16.6 F O 7.8 8.9 1.7",
            Symbol::Power => "A 12 12.8 8.2 -52 232 M 12 2.9 V 11.4",
            Symbol::Restart => "M 18.2 4.6 V 19.4 L 5 12 Z",
            Symbol::RotateLeft => "X A 12 13 7.7 -15 275 M 9.6 1.9 L 13.2 5.4 L 9.6 8.9",
            Symbol::RotateRight => "A 12 13 7.7 -15 275 M 9.6 1.9 L 13.2 5.4 L 9.6 8.9",
            Symbol::Share => {
                "M 8.6 9.2 H 7.2 C 5.4 9.2 4.5 10.1 4.5 11.9 V 18.3 C 4.5 20.1 5.4 21 7.2 21 H 16.8 C 18.6 21 19.5 20.1 19.5 18.3 V 11.9 C 19.5 10.1 18.6 9.2 16.8 9.2 H 15.4 M 12 14.6 V 2.8 M 8.6 6 L 12 2.6 L 15.4 6"
            }
            Symbol::SidebarRight => "R 2.5 4.5 19 15 3.2 M 14.8 4.5 V 19.5 M 17.4 8.2 H 19 M 17.4 11.4 H 19",
            Symbol::Sleep => "O 12 12 9.2 M 4 15 H 20",
            Symbol::Sort => "M 7 19.8 V 4.4 M 2.9 8.4 L 7 4.3 L 11.1 8.4 M 17 4.2 V 19.6 M 12.9 15.6 L 17 19.7 L 21.1 15.6",
            Symbol::Terminal => "R 2.5 4.5 19 15 3.2 M 6.6 8.8 L 9.8 12 L 6.6 15.2 M 11.8 15.4 H 16.6",
            Symbol::TileBottom => "R 2.3 4.4 19.4 15.2 3 F R 5 12.4 14 4.6 1",
            Symbol::TileBottomLeft => "R 2.3 4.4 19.4 15.2 3 F R 5 12.4 6.6 4.6 1",
            Symbol::TileBottomRight => "R 2.3 4.4 19.4 15.2 3 F R 12.4 12.4 6.6 4.6 1",
            Symbol::TileLeft => "R 2.3 4.4 19.4 15.2 3 F R 5 7 6.6 10 1",
            Symbol::TileRight => "R 2.3 4.4 19.4 15.2 3 F R 12.4 7 6.6 10 1",
            Symbol::TileTop => "R 2.3 4.4 19.4 15.2 3 F R 5 7 14 4.6 1",
            Symbol::TileTopLeft => "R 2.3 4.4 19.4 15.2 3 F R 5 7 6.6 4.6 1",
            Symbol::TileTopRight => "R 2.3 4.4 19.4 15.2 3 F R 12.4 7 6.6 4.6 1",
            Symbol::Trash => {
                "M 3.4 6 H 20.6 M 8.8 6 V 4.9 C 8.8 3.4 9.6 2.6 11.1 2.6 H 12.9 C 14.4 2.6 15.2 3.4 15.2 4.9 V 6 M 5.2 6 L 6.1 18.6 C 6.2 20.4 7.1 21.3 8.9 21.3 H 15.1 C 16.9 21.3 17.8 20.4 17.9 18.6 L 18.8 6 M 10 10 L 10.2 17 M 14 10 L 13.8 17"
            }
            Symbol::Undo => "M 8.4 4 L 4 8.4 L 8.4 12.8 M 4 8.4 H 14 C 17.8 8.4 20.2 10.6 20.2 14 C 20.2 17.4 17.8 19.6 14 19.6 H 10.4",
            Symbol::Window => "R 2.3 4.2 19.4 15.6 3.6 F O 6.3 8.2 1.05 O 9.6 8.2 1.05 O 12.9 8.2 1.05",
            Symbol::WindowPlus => "R 2.3 4.2 19.4 15.6 3.2 M 12 8.4 V 15.6 M 8.4 12 H 15.6",
            Symbol::X => "M 5 5 L 19 19 M 19 5 L 5 19",
            Symbol::XCircle => "O 12 12 9.2 M 8.8 8.8 L 15.2 15.2 M 15.2 8.8 L 8.8 15.2",
        }
    }
}

const EYE: &str =
    "M 2 12 C 4.4 7.8 7.8 5.6 12 5.6 C 16.2 5.6 19.6 7.8 22 12 C 19.6 16.2 16.2 18.4 12 18.4 C 7.8 18.4 4.4 16.2 2 12 Z O 12 12 3.1";

struct Pen<'a> {
    pm: &'a mut Pixmap,
    x: f32,
    y: f32,
    k: f32,
    color: Color,
    mirror: bool,
    fill: bool,
    pb: PathBuilder,
    at: (f32, f32),
}

impl Pen<'_> {
    fn px(&self, x: f32) -> f32 {
        self.x + self.k * if self.mirror { GRID - x } else { x }
    }

    fn py(&self, y: f32) -> f32 {
        self.y + self.k * y
    }

    fn flush(&mut self) {
        let Some(p) = std::mem::replace(&mut self.pb, PathBuilder::new()).finish() else { return };
        if self.fill {
            gfx::fill(self.pm, &p, self.color);
        } else {
            gfx::stroke_round(self.pm, &p, self.color, PEN * self.k);
        }
    }

    fn line(&mut self, x: f32, y: f32) {
        self.at = (x, y);
        self.pb.line_to(self.px(x), self.py(y));
    }

    fn curve(&mut self, a: (f32, f32), b: (f32, f32), to: (f32, f32)) {
        self.at = to;
        self.pb.cubic_to(self.px(a.0), self.py(a.1), self.px(b.0), self.py(b.1), self.px(to.0), self.py(to.1));
    }

    fn start(&mut self, x: f32, y: f32) {
        self.at = (x, y);
        self.pb.move_to(self.px(x), self.py(y));
    }

    fn arc(&mut self, cx: f32, cy: f32, r: f32, from: f32, to: f32) {
        let n = ((to - from).abs() / 90.0).ceil().max(1.0) as usize;
        let step = (to - from).to_radians() / n as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
        let mut a = from.to_radians();
        self.start(cx + r * a.cos(), cy + r * a.sin());
        for _ in 0..n {
            let (x0, y0) = self.at;
            let b = a + step;
            let (x1, y1) = (cx + r * b.cos(), cy + r * b.sin());
            self.curve((x0 - k * a.sin(), y0 + k * a.cos()), (x1 + k * b.sin(), y1 - k * b.cos()), (x1, y1));
            a = b;
        }
    }
}

/// Draws `symbol` in the box of `size` px whose top-left corner is `x, y`.
pub fn draw(pm: &mut Pixmap, symbol: Symbol, x: f32, y: f32, size: f32, color: Color) {
    let mut p =
        Pen { pm, x, y, k: size / GRID, color, mirror: false, fill: false, pb: PathBuilder::new(), at: (0.0, 0.0) };
    let mut words = symbol.program().split_ascii_whitespace();
    while let Some(op) = words.next() {
        let mut n = || words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
        match op {
            "M" => {
                let (x, y) = (n(), n());
                p.start(x, y);
            }
            "L" => {
                let (x, y) = (n(), n());
                p.line(x, y);
            }
            "H" => {
                let y = p.at.1;
                p.line(n(), y);
            }
            "V" => {
                let x = p.at.0;
                p.line(x, n());
            }
            "C" => {
                let (a, b, to) = ((n(), n()), (n(), n()), (n(), n()));
                p.curve(a, b, to);
            }
            "Z" => p.pb.close(),
            "O" => {
                let (cx, cy, r) = (n(), n(), n());
                p.arc(cx, cy, r, 0.0, 360.0);
                p.pb.close();
            }
            "A" => {
                let (cx, cy, r, from, to) = (n(), n(), n(), n(), n());
                p.arc(cx, cy, r, from, to);
            }
            "R" => {
                let (x, y, w, h, r) = (n(), n(), n(), n(), n());
                let q = r * 0.448;
                p.start(x + r, y);
                p.line(x + w - r, y);
                p.curve((x + w - q, y), (x + w, y + q), (x + w, y + r));
                p.line(x + w, y + h - r);
                p.curve((x + w, y + h - q), (x + w - q, y + h), (x + w - r, y + h));
                p.line(x + r, y + h);
                p.curve((x + q, y + h), (x, y + h - q), (x, y + h - r));
                p.line(x, y + r);
                p.curve((x, y + q), (x + q, y), (x + r, y));
                p.pb.close();
            }
            "F" | "S" => {
                p.flush();
                p.fill = op == "F";
            }
            "X" => p.mirror = !p.mirror,
            _ => debug_assert!(false, "unknown op {op}"),
        }
    }
    p.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every program parses (no missing number, no stray word) and its ink
    /// stays inside the box, so no row clips its symbol.
    #[test]
    fn every_symbol_draws_inside_its_box() {
        for sym in Symbol::ALL {
            let mut need = 0;
            for w in sym.program().split_ascii_whitespace() {
                if w.parse::<f32>().is_ok() {
                    assert!(need > 0, "{sym:?}: extra number");
                    need -= 1;
                } else {
                    assert_eq!(need, 0, "{sym:?}: a number is missing before {w}");
                    need = match w {
                        "M" | "L" => 2,
                        "H" | "V" => 1,
                        "C" => 6,
                        "O" => 3,
                        "A" | "R" => 5,
                        "Z" | "F" | "S" | "X" => 0,
                        _ => panic!("{sym:?}: unknown op {w}"),
                    };
                }
            }
            assert_eq!(need, 0, "{sym:?}: cut short");
            let mut pm = Pixmap::new(68, 68).unwrap();
            draw(&mut pm, sym, 10.0, 10.0, 48.0, Color::BLACK);
            let mut ink = 0;
            for (i, p) in pm.pixels().iter().enumerate() {
                if p.alpha() > 40 {
                    ink += 1;
                    let (x, y) = (i % 68, i / 68);
                    assert!((9..59).contains(&x) && (9..59).contains(&y), "{sym:?} leaves its box at {x},{y}");
                }
            }
            assert!(ink > 60, "{sym:?} is empty");
        }
    }
}
