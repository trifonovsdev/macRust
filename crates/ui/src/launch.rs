//! Timing model for app launch feedback; independent of Win32 and paint timing.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::WinRect;
use crate::anim::{ease_out, smoothstep};

pub const ENTRANCE_S: f32 = 0.185;
const DUPLICATE_WINDOW: Duration = Duration::from_millis(550);
const MAX_RECENT: usize = 32;

/// A third-party window cannot be asked to suppress its own DWM transition.
/// Use the Dock thumbnail only when Windows' particular minimize/restore
/// animation is already off, and the user's general motion setting is on.
pub fn dock_thumbnail_allowed(client_motion: bool, native_minimize_motion: Option<bool>) -> bool {
    client_motion && native_minimize_motion == Some(false)
}

/// Ignore accidental double clicks even if a window appears between clicks.
/// Other apps never wait, and an app that failed can be retried after 550 ms.
#[derive(Default)]
pub struct LaunchBatch {
    entries: VecDeque<(String, Instant)>,
}

impl LaunchBatch {
    pub fn contains(&mut self, now: Instant, key: &str) -> bool {
        while self.entries.front().is_some_and(|(_, at)| now.saturating_duration_since(*at) >= DUPLICATE_WINDOW) {
            self.entries.pop_front();
        }
        self.entries.iter().any(|(k, _)| k == key)
    }

    pub fn start(&mut self, now: Instant, key: &str) -> bool {
        if self.contains(now, key) {
            return false;
        }
        if self.entries.len() >= MAX_RECENT {
            self.entries.pop_front();
        }
        self.entries.push_back((key.into(), now));
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub fn parse(arg: &str) -> Option<Self> {
        let (x, y) = arg.split_once(':')?;
        Some(Self { x: x.parse().ok()?, y: y.parse().ok()? })
    }

    pub fn arg(self) -> String {
        format!("{}:{}", self.x, self.y)
    }
}

/// Measured art and top edge of the visible Dock, in physical screen pixels.
/// A bare point from an older launcher can still be used for a simple lift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub center: Point,
    pub width: i32,
    pub clip: i32,
}

impl Anchor {
    pub fn parse(arg: &str) -> Option<Self> {
        let mut p = arg.split(':');
        let center = Point { x: p.next()?.parse().ok()?, y: p.next()?.parse().ok()? };
        let Some(w) = p.next() else { return Some(Self { center, width: 0, clip: 0 }) };
        let width = w.parse().ok()?;
        let clip = p.next()?.parse().ok()?;
        (p.next().is_none() && (8..=512).contains(&width)).then_some(Self { center, width, clip })
    }

    pub fn arg(self) -> String {
        if self.width == 0 {
            self.center.arg()
        } else {
            format!("{}:{}:{}", self.center.arg(), self.width, self.clip)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub origin: Point,
    pub alpha: u8,
    pub done: bool,
}

/// A short lift *toward* the final position, starting in the direction of
/// the Dock icon. Move, but do not resize the real window: it paints at
/// full resolution through the full entrance, including at a fractional DPI.
#[derive(Clone, Copy)]
pub struct Path {
    end: Point,
    dx: i32,
    dy: i32,
}

impl Path {
    pub fn new(window: WinRect, from: Option<Point>, scale: f32) -> Self {
        let delta = if let Some(p) = from {
            let dx = p.x as f32 - (window.x as f32 + window.w as f32 * 0.5);
            let dy = p.y as f32 - (window.y as f32 + window.h as f32 * 0.5);
            let k = 1.0 / dx.hypot(dy).max(1.0);
            (dx * k * 16.0, dy * k * 22.0)
        } else {
            (0.0, 15.0)
        };
        let s = scale.clamp(1.0, 4.0);
        Self { end: Point { x: window.x, y: window.y }, dx: (delta.0 * s).round() as i32, dy: (delta.1 * s).round() as i32 }
    }

    /// The clock starts only after the actual window paints. A compositor
    /// that receives a synchronous WM_PAINT late will still see alpha zero
    /// until it is safe to show the window's redirection surface.
    pub fn frame(self, elapsed_since_paint: Option<f32>, reduce_motion: bool) -> Frame {
        if reduce_motion {
            return Frame { origin: self.end, alpha: 255, done: true };
        }
        let t = (elapsed_since_paint.unwrap_or(0.0) / ENTRANCE_S).clamp(0.0, 1.0);
        let p = 1.0 - ease_out(t);
        let alpha = (255.0 * smoothstep(t / 0.77)).round() as u8;
        Frame {
            origin: Point { x: self.end.x + (self.dx as f32 * p).round() as i32, y: self.end.y + (self.dy as f32 * p).round() as i32 },
            alpha,
            done: t >= 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_thumbnail_never_competes_with_native_or_reduced_motion() {
        assert!(dock_thumbnail_allowed(true, Some(false)));
        assert!(!dock_thumbnail_allowed(true, Some(true)));
        assert!(!dock_thumbnail_allowed(false, Some(false)));
        assert!(!dock_thumbnail_allowed(true, None));
    }

    fn path() -> Path {
        Path::new(WinRect { x: -210, y: -10, w: 850, h: 600 }, Some(Point { x: -120, y: 910 }), 1.5)
    }

    #[test]
    fn window_never_shows_a_blank_paint() {
        let p = path();
        assert_eq!(p.frame(None, false), p.frame(Some(0.0), false));
        assert_eq!(p.frame(None, false).alpha, 0);
        assert!(p.frame(Some(0.045), false).alpha > 40);
    }

    #[test]
    fn monotonic_visible_and_exact_target_even_if_frames_are_skipped() {
        let p = path();
        for hz in [30.0, 60.0, 120.0, 144.0] {
            let mut last = p.frame(None, false);
            for i in 1..=16 {
                let f = p.frame(Some(i as f32 / hz), false);
                assert!(f.alpha >= last.alpha && f.origin.x >= last.origin.x && f.origin.y <= last.origin.y);
                last = f;
            }
        }
        let goal = Frame { origin: Point { x: -210, y: -10 }, alpha: 255, done: true };
        assert_eq!(p.frame(Some(ENTRANCE_S), false), goal);
        assert_eq!(p.frame(Some(1.0), false), goal);
        assert_eq!(p.frame(None, true), goal);
    }

    #[test]
    fn quick_launches_are_coalesced_by_key_only() {
        let mut batch = LaunchBatch::default();
        let now = Instant::now();
        assert!(batch.start(now, "files"));
        assert!(!batch.start(now + Duration::from_millis(10), "files"));
        assert!(batch.start(now + Duration::from_millis(15), "editor"));
        assert!(batch.contains(now + Duration::from_millis(300), "files"));
        assert!(batch.start(now + Duration::from_millis(551), "files"));
    }

    #[test]
    fn point_wire_format_roundtrips_with_negative_monitor_coordinates() {
        let p = Point { x: -1130, y: 248 };
        assert_eq!(Point::parse(&p.arg()), Some(p));
        for arg in ["0", "", "2:3:x", "a:13", "999999999999:2"] {
            assert_eq!(Point::parse(arg), None);
        }
    }

    #[test]
    fn anchor_wire_format_and_legacy_points_are_bounded() {
        let a = Anchor { center: Point { x: -1130, y: 248 }, width: 76, clip: 216 };
        assert_eq!(Anchor::parse(&a.arg()), Some(a));
        assert_eq!(Anchor::parse("-1130:248").unwrap().width, 0);
        for arg in ["42:17:60", "42:17:0:16", "42:17:65536:16", "42:17:65:x", "42:17:65:16:"] {
            assert!(Anchor::parse(arg).is_none());
        }
    }
}
