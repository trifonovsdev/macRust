//! Which minimized windows get a tile in the Dock, and in what order.
//!
//! Show Desktop (Win+D, our hot corner, Win+M, Aero Shake) minimizes windows
//! that come back together, and Windows does not say that it did. They are told
//! apart from real minimizes like this: a minimize we started is a tile at
//! once; one started elsewhere waits `SETTLE_MS`, and if others arrive with it
//! or a show-desktop gesture was just seen, the lot gets no tile.

use std::collections::HashSet;
use std::time::{Duration, Instant};

pub const SETTLE_MS: u32 = 200;
/// A show-desktop gesture covers the minimizes that follow this closely.
const DESKTOP: Duration = Duration::from_millis(800);
/// How long a minimize we asked for may take before its tile is dropped.
const PENDING: Duration = Duration::from_millis(2000);

#[derive(Default)]
pub struct Tiles {
    /// Windows with a tile, oldest first: new ones join next to the Trash.
    order: Vec<isize>,
    /// Minimized, but with no tile.
    hidden: HashSet<isize>,
    /// Minimized elsewhere, not judged yet.
    burst: Vec<isize>,
    /// Asked for by us and maybe not minimized yet.
    pending: Vec<(isize, Instant)>,
    desktop_at: Option<Instant>,
    seeded: bool,
}

impl Tiles {
    fn forget(&mut self, h: isize) {
        self.order.retain(|&w| w != h);
        self.burst.retain(|&w| w != h);
        self.pending.retain(|&(w, _)| w != h);
        self.hidden.remove(&h);
    }

    /// We are about to minimize `h` into the Dock.
    pub fn minimizing(&mut self, h: isize, now: Instant) {
        self.forget(h);
        self.order.push(h);
        self.pending.push((h, now));
    }

    /// We are about to hide `h` (Hide, not Minimize): no tile.
    pub fn hiding(&mut self, h: isize, now: Instant) {
        self.forget(h);
        self.hidden.insert(h);
        self.pending.push((h, now));
    }

    pub fn desktop_shown(&mut self, now: Instant) {
        self.desktop_at = Some(now);
    }

    /// `h` is not being minimized into the Dock: hidden, or put away with the
    /// rest of the desktop.
    pub fn quiet(&self, h: isize, now: Instant) -> bool {
        self.hidden.contains(&h) || self.desktop_at.is_some_and(|t| now.saturating_duration_since(t) < DESKTOP)
    }

    fn known(&self, h: isize) -> bool {
        self.order.contains(&h) || self.hidden.contains(&h) || self.burst.contains(&h)
    }

    /// Windows reports `h` minimized. True: call `settle` after `SETTLE_MS`.
    pub fn minimized(&mut self, h: isize) -> bool {
        if self.known(h) {
            return false;
        }
        self.burst.push(h);
        true
    }

    /// `h` is no longer minimized. True if it had a tile.
    pub fn restored(&mut self, h: isize) -> bool {
        let had = self.order.contains(&h);
        self.forget(h);
        had
    }

    /// Judges the minimizes collected since the last call. True if tiles were added.
    pub fn settle(&mut self, now: Instant) -> bool {
        let burst = std::mem::take(&mut self.burst);
        let desktop = self.desktop_at.is_some_and(|t| now.saturating_duration_since(t) < DESKTOP);
        if desktop || burst.len() > 1 {
            self.hidden.extend(burst);
            return false;
        }
        let added = !burst.is_empty();
        self.order.extend(burst);
        added
    }

    /// Brings the list up to date with the windows: `listed` are the minimized
    /// ones the Dock knows of now, `iconic` says whether a window still exists
    /// and is minimized (one on another virtual desktop is, though not listed).
    /// True: call `settle` after `SETTLE_MS`.
    pub fn sync(&mut self, listed: &[isize], iconic: impl Fn(isize) -> bool, now: Instant) -> bool {
        self.pending.retain(|&(h, at)| !iconic(h) && now.saturating_duration_since(at) < PENDING);
        let pending = &self.pending;
        let keep = |h: isize| iconic(h) || pending.iter().any(|&(w, _)| w == h);
        self.order.retain(|&h| keep(h));
        self.hidden.retain(|&h| keep(h));
        self.burst.retain(|&h| keep(h));
        // Already minimized when we started: tiles, whatever put them there.
        let first = !std::mem::replace(&mut self.seeded, true);
        let mut judge = false;
        for &h in listed {
            if first && !self.known(h) {
                self.order.push(h);
            } else {
                judge |= self.minimized(h);
            }
        }
        judge
    }

    /// The tiles to show among `listed`, in Dock order.
    pub fn tiles<'a>(&'a self, listed: &'a [isize]) -> impl Iterator<Item = isize> + 'a {
        self.order.iter().copied().filter(|h| listed.contains(h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(t: &Tiles, listed: &[isize]) -> Vec<isize> {
        t.tiles(listed).collect()
    }

    #[test]
    fn our_minimize_has_a_tile_before_windows_reports_it() {
        let (mut t, now) = (Tiles::default(), Instant::now());
        t.sync(&[], |_| false, now);
        t.minimizing(1, now);
        assert!(!t.sync(&[], |_| false, now));
        assert_eq!(shown(&t, &[1]), [1]);
        assert!(!t.minimized(1));
        t.sync(&[1], |_| true, now);
        assert_eq!(shown(&t, &[1]), [1]);
        assert!(t.restored(1));
        assert!(shown(&t, &[1]).is_empty());
    }

    #[test]
    fn a_minimize_that_never_happens_loses_its_tile() {
        let (mut t, now) = (Tiles::default(), Instant::now());
        t.minimizing(1, now);
        t.sync(&[], |_| false, now + PENDING);
        assert!(shown(&t, &[1]).is_empty());
    }

    #[test]
    fn one_from_elsewhere_gets_a_tile_after_settling() {
        let (mut t, now) = (Tiles::default(), Instant::now());
        t.sync(&[], |_| false, now);
        assert!(t.minimized(3));
        assert!(shown(&t, &[3]).is_empty());
        assert!(t.settle(now));
        assert_eq!(shown(&t, &[3]), [3]);
    }

    #[test]
    fn show_desktop_leaves_no_tiles_and_earlier_ones_stay() {
        let (mut t, now) = (Tiles::default(), Instant::now());
        t.sync(&[], |_| false, now);
        t.minimizing(1, now);
        for h in [2, 3, 4] {
            t.minimized(h);
        }
        assert!(!t.settle(now));
        assert_eq!(shown(&t, &[1, 2, 3, 4]), [1]);
        // A later look at the windows must not bring them in.
        assert!(!t.sync(&[1, 2, 3, 4], |_| true, now));
        // Back, then minimized alone: an ordinary tile.
        t.restored(2);
        t.minimized(2);
        t.settle(now);
        assert_eq!(shown(&t, &[1, 2, 3, 4]), [1, 2]);
        // A single window hidden by a gesture we saw.
        t.desktop_shown(now);
        t.minimized(5);
        assert!(!t.settle(now));
        assert_eq!(shown(&t, &[1, 2, 5]), [1, 2]);
    }

    #[test]
    fn minimized_at_startup_and_other_desktops() {
        let (mut t, now) = (Tiles::default(), Instant::now());
        assert!(!t.sync(&[7, 8], |_| true, now));
        assert_eq!(shown(&t, &[7, 8]), [7, 8]);
        // 7's desktop is switched away and back: same place, no second look.
        assert!(!t.sync(&[8], |_| true, now));
        assert_eq!(shown(&t, &[8]), [8]);
        assert!(!t.sync(&[8, 7], |_| true, now));
        assert_eq!(shown(&t, &[7, 8]), [7, 8]);
        // Closed: gone.
        t.sync(&[8], |h| h == 8, now);
        assert_eq!(shown(&t, &[7, 8]), [8]);
    }

    #[test]
    fn hide_is_not_minimize() {
        let (mut t, now) = (Tiles::default(), Instant::now());
        t.sync(&[], |_| false, now);
        t.hiding(1, now);
        assert!(!t.minimized(1));
        t.sync(&[1], |_| true, now);
        t.settle(now);
        assert!(shown(&t, &[1]).is_empty());
    }
}
