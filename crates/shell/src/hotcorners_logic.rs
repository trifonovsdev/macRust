//! Hot corners: what each may do, where its window sits, when it may fire.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Action {
    #[default]
    None,
    Mission,
    AppWindows,
    Desktop,
    Lock,
    Notifications,
}

/// The settings.txt words.
const NAMES: [(Action, &str); 6] = [
    (Action::None, "none"),
    (Action::Mission, "mission"),
    (Action::AppWindows, "app_windows"),
    (Action::Desktop, "desktop"),
    (Action::Lock, "lock"),
    (Action::Notifications, "notifications"),
];

impl Action {
    pub fn parse(v: &str) -> Option<Action> {
        NAMES.iter().find(|n| n.1.eq_ignore_ascii_case(v)).map(|n| n.0)
    }

    pub fn name(self) -> &'static str {
        NAMES.iter().find(|n| n.0 == self).map_or("none", |n| n.1)
    }
}

/// Side of a corner window, px: the pointer is clamped into the very corner,
/// so it needs next to nothing.
pub const SIZE: i32 = 2;

/// Top-left of the window of corner `i` (top left, top right, bottom left,
/// bottom right) on a `w` x `h` screen.
pub fn origin(i: usize, w: i32, h: i32) -> (i32, i32) {
    (if i % 2 == 1 { w - SIZE } else { 0 }, if i >= 2 { h - SIZE } else { 0 })
}

pub fn contains(i: usize, w: i32, h: i32, x: i32, y: i32) -> bool {
    let (l, t) = origin(i, w, h);
    x >= l && x < l + SIZE && y >= t && y < t + SIZE
}

/// Not in a full-screen app and not in the middle of a drag.
pub fn may_fire(button_held: bool, fullscreen: bool) -> bool {
    !button_held && !fullscreen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_unknown_words_are_refused() {
        for (a, n) in NAMES {
            assert_eq!(Action::parse(n), Some(a));
            assert_eq!(a.name(), n);
        }
        assert_eq!(Action::parse("Mission"), Some(Action::Mission));
        assert_eq!(Action::parse("launchpad"), None);
        assert_eq!(Action::default(), Action::None);
    }

    #[test]
    fn corners_sit_in_the_screen_corners() {
        for (i, (x, y)) in [(0, 0), (1919, 0), (0, 1079), (1919, 1079)].into_iter().enumerate() {
            assert!(contains(i, 1920, 1080, x, y), "{i}");
            assert!(!contains(i, 1920, 1080, 960, 540));
        }
    }

    #[test]
    fn never_while_dragging_or_full_screen() {
        assert!(may_fire(false, false));
        assert!(!may_fire(true, false));
        assert!(!may_fire(false, true));
    }
}
