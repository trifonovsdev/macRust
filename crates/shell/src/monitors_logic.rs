//! Which monitor holds what: order, the display of a window or a point, where
//! the Dock lives and when a push against a bottom edge moves it.
//!
//! Display 0 is always the primary monitor and starts at (0, 0) of the
//! desktop; the others may lie at negative coordinates.

use std::time::{Duration, Instant};

use macrust_ui::WinRect;

#[derive(Clone, PartialEq, Debug)]
pub struct Monitor {
    /// The GDI device name (`\\.\DISPLAY1`), the only id that outlives a layout change.
    pub name: String,
    pub rect: WinRect,
    pub scale: f32,
    pub primary: bool,
}

fn right(r: WinRect) -> i32 {
    r.x + r.w
}

fn bottom(r: WinRect) -> i32 {
    r.y + r.h
}

fn overlap(a: WinRect, b: WinRect) -> i64 {
    let w = right(a).min(right(b)) - a.x.max(b.x);
    let h = bottom(a).min(bottom(b)) - a.y.max(b.y);
    if w > 0 && h > 0 { w as i64 * h as i64 } else { 0 }
}

/// The primary first, then left to right and top to bottom. Monitors without
/// a size and mirrors of another one are dropped.
pub fn order(mut mons: Vec<Monitor>) -> Vec<Monitor> {
    mons.retain(|m| m.rect.w > 0 && m.rect.h > 0);
    mons.sort_by_key(|m| (!m.primary, m.rect.x, m.rect.y));
    let mut out: Vec<Monitor> = Vec::new();
    for m in mons {
        if !out.iter().any(|o| o.rect == m.rect) {
            out.push(m);
        }
    }
    out
}

/// The display that holds the point, else the nearest one.
pub fn at_point(rects: &[WinRect], x: i32, y: i32) -> usize {
    let far = |r: WinRect| {
        let dx = (r.x - x).max(x - (right(r) - 1)).max(0) as i64;
        let dy = (r.y - y).max(y - (bottom(r) - 1)).max(0) as i64;
        dx * dx + dy * dy
    };
    (0..rects.len()).min_by_key(|&i| far(rects[i])).unwrap_or(0)
}

/// The display most of a window is on, else the one nearest to its centre.
pub fn owner(rects: &[WinRect], r: WinRect) -> usize {
    let mut best = (0, 0);
    for (i, m) in rects.iter().enumerate() {
        let a = overlap(*m, r);
        if a > best.1 {
            best = (i, a);
        }
    }
    if best.1 > 0 { best.0 } else { at_point(rects, r.x + r.w / 2, r.y + r.h / 2) }
}

/// Where the Dock goes when the layout changes: it stays on its monitor. A
/// Dock on the primary follows the primary; one whose monitor is gone returns
/// to it.
pub fn dock_after(old: &[Monitor], dock: usize, new: &[Monitor]) -> usize {
    if dock == 0 {
        return 0;
    }
    old.get(dock).and_then(|m| new.iter().position(|n| n.name == m.name)).unwrap_or(0)
}

/// The middle part of a display's bottom edge where a push calls the Dock, as
/// a strip one pixel high. None where another monitor lies below: the pointer
/// passes there and cannot push.
pub fn edge_zone(rects: &[WinRect], i: usize) -> Option<WinRect> {
    let r = *rects.get(i)?;
    // A third of the width. Not measured.
    let w = r.w / 3;
    let (mut x0, mut x1) = (r.x + (r.w - w) / 2, r.x + (r.w + w) / 2);
    for o in rects.iter().filter(|o| o.y <= bottom(r) && bottom(**o) > bottom(r)) {
        let (a, b) = (o.x.max(x0), right(*o).min(x1));
        if a >= b {
            continue;
        }
        // Keep the longer free side.
        if a - x0 >= x1 - b { x1 = a } else { x0 = b }
    }
    (x1 - x0 >= w / 4 && x1 > x0).then_some(WinRect { x: x0, y: bottom(r) - 1, w: x1 - x0, h: 1 })
}

/// How far past the edge the pointer was pushed. The distances and times are
/// not measured: a deliberate push, not a pointer that only lands on the edge.
#[derive(Default)]
pub struct Push {
    since: Option<(Instant, Instant)>,
    sum: i32,
}

const PUSH_PX: i32 = 150;
const PUSH_TIME: Duration = Duration::from_millis(250);
const PUSH_PAUSE: Duration = Duration::from_millis(400);

impl Push {
    /// `over`: pixels past the edge this movement asked for. True once, when
    /// the push is long and firm enough.
    pub fn push(&mut self, over: i32, now: Instant) -> bool {
        if over <= 0 {
            return false;
        }
        let start = match self.since {
            Some((start, last)) if now.saturating_duration_since(last) <= PUSH_PAUSE => start,
            _ => {
                self.sum = 0;
                now
            }
        };
        self.since = Some((start, now));
        self.sum = self.sum.saturating_add(over);
        let done = self.sum >= PUSH_PX && now.saturating_duration_since(start) >= PUSH_TIME;
        if done {
            *self = Self::default();
        }
        done
    }
}

/// The bar at full strength: the one with an open menu, else the one on the
/// display of the foreground window.
pub fn active_bar(menu: Option<usize>, foreground: usize, count: usize) -> usize {
    menu.into_iter().chain([foreground]).find(|&i| i < count).unwrap_or(0)
}

/// Whether a display stays covered by its full-screen window. Only the
/// foreground window is examined, so a film goes on hiding the bar of its
/// display while the user works on another one.
pub fn keeps_cover(display: usize, foreground: usize, cover_alive: impl FnOnce() -> bool) -> bool {
    foreground != display && cover_alive()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32, primary: bool) -> Monitor {
        Monitor { name: name.into(), rect: WinRect { x, y, w, h }, scale: 1.0, primary }
    }

    fn rects(m: &[Monitor]) -> Vec<WinRect> {
        m.iter().map(|m| m.rect).collect()
    }

    /// Primary, a larger one to the left and one above.
    fn desk() -> Vec<Monitor> {
        order(vec![mon("B", -2560, -200, 2560, 1440, false), mon("C", 0, -1080, 1920, 1080, false), mon("A", 0, 0, 1920, 1080, true)])
    }

    #[test]
    fn primary_comes_first_and_mirrors_or_empty_monitors_are_dropped() {
        let names = |v: &[Monitor]| v.iter().map(|m| m.name.clone()).collect::<Vec<_>>().join(" ");
        assert_eq!(names(&desk()), "A B C");
        let m = order(vec![mon("B", 0, 0, 1920, 1080, false), mon("A", 0, 0, 1920, 1080, true), mon("Z", 0, 0, 0, 0, false)]);
        assert_eq!(names(&m), "A");
        assert!(order(Vec::new()).is_empty());
    }

    #[test]
    fn points_and_windows_find_their_display_at_negative_coordinates() {
        let r = rects(&desk());
        assert_eq!(at_point(&r, 0, 0), 0);
        assert_eq!(at_point(&r, -1, 0), 1);
        assert_eq!(at_point(&r, 100, -1), 2);
        // In the gap under the left one and far off to the right.
        assert_eq!(at_point(&r, -500, 1300), 1);
        assert_eq!(at_point(&r, 9000, 500), 0);
        assert_eq!(at_point(&[], 5, 5), 0);
        // Maximized with invisible borders that reach the neighbour.
        assert_eq!(owner(&r, WinRect { x: -2568, y: -208, w: 2576, h: 1456 }), 1);
        assert_eq!(owner(&r, WinRect { x: -100, y: 100, w: 800, h: 600 }), 0);
        // Minimized windows sit at -32000.
        assert_eq!(owner(&r, WinRect { x: -32000, y: -32000, w: 160, h: 28 }), 1);
    }

    #[test]
    fn the_dock_keeps_its_monitor_and_returns_to_the_primary_when_it_is_gone() {
        let old = desk();
        // B moved to the right and changed its resolution.
        let moved = order(vec![mon("A", 0, 0, 1920, 1080, true), mon("C", 0, -1080, 1920, 1080, false), mon("B", 1920, 0, 3840, 2160, false)]);
        assert_eq!(moved[dock_after(&old, 1, &moved)].name, "B");
        assert_eq!(dock_after(&old, 1, &moved[..1]), 0);
        assert_eq!(dock_after(&old, 7, &moved), 0);
        // The primary role moved to B: a Dock on the primary goes along.
        let swapped = order(vec![mon("B", 0, 0, 2560, 1440, true), mon("A", 2560, 0, 1920, 1080, false)]);
        assert_eq!(swapped[dock_after(&old, 0, &swapped)].name, "B");
        assert_eq!(swapped[dock_after(&old, 1, &swapped)].name, "B");
    }

    #[test]
    fn a_push_works_only_where_the_pointer_stops() {
        let r = rects(&desk());
        assert_eq!(edge_zone(&r, 1), Some(WinRect { x: -1707, y: 1239, w: 853, h: 1 }));
        // C lies right above the primary.
        assert_eq!(edge_zone(&r, 2), None);
        assert_eq!(edge_zone(&r, 9), None);
        // A monitor below the left half leaves the right part of the middle.
        let half = [WinRect { x: 0, y: 0, w: 1920, h: 1080 }, WinRect { x: -900, y: 1080, w: 1800, h: 900 }];
        assert_eq!(edge_zone(&half, 0), Some(WinRect { x: 900, y: 1079, w: 380, h: 1 }));
        // A taller neighbour beside it takes nothing away.
        let side = [WinRect { x: 0, y: 0, w: 1920, h: 1080 }, WinRect { x: 1920, y: 0, w: 2560, h: 1440 }];
        assert_eq!(edge_zone(&side, 0), Some(WinRect { x: 640, y: 1079, w: 640, h: 1 }));
    }

    #[test]
    fn a_firm_push_fires_once_and_a_touch_does_not() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut p = Push::default();
        // One fast throw against the edge.
        assert!(!p.push(400, at(0)));
        // Resting there, then a small nudge much later.
        assert!(!p.push(20, at(2000)));
        assert!(!p.push(0, at(2010)) && !p.push(-5, at(2020)));
        let mut fired = Vec::new();
        for i in 0..40 {
            if p.push(12, at(5000 + i * 10)) {
                fired.push(i * 10);
            }
        }
        assert_eq!(fired, [250]);
    }

    #[test]
    fn the_active_bar_follows_the_menu_then_the_foreground() {
        assert_eq!(active_bar(Some(2), 1, 3), 2);
        assert_eq!(active_bar(None, 1, 3), 1);
        // Its display was unplugged.
        assert_eq!(active_bar(Some(2), 1, 2), 1);
        assert_eq!(active_bar(None, 2, 2), 0);
    }

    #[test]
    fn a_film_keeps_its_display_covered_while_another_one_is_used() {
        assert!(keeps_cover(1, 0, || true));
        assert!(!keeps_cover(1, 1, || true));
        assert!(!keeps_cover(1, 0, || false));
    }
}
