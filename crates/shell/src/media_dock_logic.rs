//! Deliberate Dock access in a recognisable, screen-filling Telegram viewer.
//! Leave ordinary and explicit full-screen video controls alone at rest.

use std::time::{Duration, Instant};

use macrust_ui::WinRect;

const DWELL: Duration = Duration::from_millis(280);
const TRANSFER: Duration = Duration::from_millis(1600);
// The native viewer does not expose its private playback layout/app zoom.
// Keep out of the lower control/thumbnail band conservatively or decline on
// smaller displays. The native A/B visual/control check is still required.
const LOWER_GUARD_DP: f32 = 360.0;
const UPPER_GUARD_DP: f32 = 108.0;

pub fn qt_viewer_class(class: &str) -> bool {
    class.strip_prefix("Qt")
        .and_then(|rest| rest.split_once("QWindow"))
        .is_some_and(|(version, _)| {
            let version = version.strip_suffix('d').unwrap_or(version);
            !version.is_empty() && version.bytes().all(|c| c.is_ascii_digit())
        })
}

pub fn telegram_image(path: &str) -> bool {
    path.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("Telegram.exe"))
}

pub fn viewer_title(title: &str) -> bool {
    let title = title.strip_suffix(" - Telegram")
        .or_else(|| title.strip_suffix(" - Telegram Desktop"))
        .unwrap_or(title);
    matches!(title,
        "Media viewer" | "Просмотр медиа" | "Переглядач медіа" | "Medienbetrachter")
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placement {
    pub dock: WinRect,
    display_bottom: i32,
    edge: i32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zone {
    Elsewhere,
    Edge,
    Passage,
    Dock,
}

impl Placement {
    pub fn new(display: WinRect, dock: WinRect, scale: f32) -> Option<Self> {
        if !scale.is_finite() || !(0.5..=6.0).contains(&scale)
            || display.w <= 0 || dock.w <= 0 || dock.h <= 0
            || dock.x < display.x
            || dock.x.checked_add(dock.w)? > display.x.checked_add(display.w)?
        {
            return None;
        }
        let bottom = display.y.checked_add(display.h)?;
        let below = (LOWER_GUARD_DP * scale).ceil() as i32;
        let above = (UPPER_GUARD_DP * scale).ceil() as i32;
        let y = bottom.checked_sub(below)?.checked_sub(dock.h)?;
        if y < display.y.checked_add(above)? {
            return None;
        }
        Some(Self { dock: WinRect { y, ..dock }, display_bottom: bottom, edge: (2.0 * scale).ceil() as i32 })
    }

    pub fn zone(self, x: i32, y: i32) -> Zone {
        if x < self.dock.x || x >= self.dock.x + self.dock.w || y >= self.display_bottom || y < self.dock.y {
            Zone::Elsewhere
        } else if y >= self.display_bottom - self.edge {
            Zone::Edge
        } else if y < self.dock.y + self.dock.h {
            Zone::Dock
        } else {
            Zone::Passage
        }
    }
}

#[derive(Default)]
pub struct Reveal {
    armed: bool,
    edge_since: Option<Instant>,
    transfer_until: Option<Instant>,
}

impl Reveal {
    pub fn shown(&self) -> bool { self.transfer_until.is_some() }

    pub fn reset(&mut self) -> bool {
        let was_shown = self.shown();
        *self = Self::default();
        was_shown
    }

    /// Requires pointer movement to the edge after entering the viewer. A
    /// pointer already at the bottom cannot reveal/reopen the Dock on its own.
    pub fn sample(&mut self, zone: Zone, now: Instant) -> Option<bool> {
        if let Some(until) = self.transfer_until {
            if zone == Zone::Dock {
                self.transfer_until = Some(now + TRANSFER);
            } else if zone == Zone::Elsewhere || now >= until {
                self.reset();
                return Some(false);
            }
            return None;
        }
        if zone != Zone::Edge {
            self.armed = true;
            self.edge_since = None;
        } else if self.armed
            && now.saturating_duration_since(*self.edge_since.get_or_insert(now)) >= DWELL
        {
            self.transfer_until = Some(now + TRANSFER);
            self.edge_since = None;
            return Some(true);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DISPLAY: WinRect = WinRect { x: 0, y: 0, w: 1920, h: 1080 };
    const DOCK: WinRect = WinRect { x: 540, y: 978, w: 840, h: 102 };

    #[test]
    fn exact_viewer_identity_does_not_match_another_app_or_telegram_chat() {
        assert!(qt_viewer_class("Qt6102dQWindowOwnDCIcon"));
        assert!(!qt_viewer_class("QtQWindow"));
        assert!(!qt_viewer_class("Chrome_WidgetWin_1"));
        assert!(telegram_image(r"C:\Apps\TELEGRAM.EXE"));
        assert!(!telegram_image("TelegramHelper.exe"));
        assert!(viewer_title("Media viewer - Telegram"));
        assert!(viewer_title("Просмотр медиа"));
        assert!(viewer_title("Переглядач медіа"));
        assert!(viewer_title("Medienbetrachter"));
        assert!(!viewer_title("Просмотр медиа (4)"));
        assert!(!viewer_title("Telegram"));
    }

    #[test]
    fn lifted_dock_is_clear_of_the_edges_and_suppressed_without_room() {
        let p = Placement::new(DISPLAY, DOCK, 1.0).unwrap();
        assert_eq!(p.dock.y + p.dock.h, 720);
        assert_eq!(p.zone(800, 1079), Zone::Edge);
        assert_eq!(p.zone(800, 1077), Zone::Passage);
        assert_eq!(p.zone(800, p.dock.y), Zone::Dock);
        assert_eq!(p.zone(120, 1079), Zone::Elsewhere);
        assert_eq!(p.zone(800, 1080), Zone::Elsewhere);
        assert!(Placement::new(WinRect { h: 720, ..DISPLAY }, DOCK, 2.0).is_none());
        let left = WinRect { x: -2560, y: -64, w: 2560, h: 1440 };
        let p = Placement::new(left, WinRect { x: -2100, ..DOCK }, 1.5).unwrap();
        assert_eq!(p.dock.y + p.dock.h, -64 + 1440 - 540);
        assert_eq!(p.zone(-2000, left.y + left.h - 1), Zone::Edge);
        assert_eq!(p.zone(800, left.y + left.h - 1), Zone::Elsewhere);
    }

    #[test]
    fn dwell_preserves_video_at_rest_and_transfer_does_not_reopen() {
        use Zone::*;
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut r = Reveal::default();
        assert_eq!(r.sample(Edge, ms(0)), None);
        assert_eq!(r.sample(Edge, ms(400)), None);
        assert_eq!(r.sample(Elsewhere, ms(450)), None);
        assert_eq!(r.sample(Edge, ms(500)), None);
        assert_eq!(r.sample(Edge, ms(779)), None);
        assert_eq!(r.sample(Passage, ms(780)), None); // brief brush resets
        assert_eq!(r.sample(Edge, ms(800)), None);
        assert_eq!(r.sample(Edge, ms(1080)), Some(true));
        assert_eq!(r.sample(Passage, ms(1200)), None);
        assert_eq!(r.sample(Dock, ms(2500)), None);
        assert_eq!(r.sample(Elsewhere, ms(2600)), Some(false));
        assert_eq!(r.sample(Edge, ms(2700)), None);
        assert_eq!(r.sample(Edge, ms(4000)), None);
        assert!(!r.shown());
    }

    #[test]
    fn no_pointer_or_new_viewer_cancels_the_reveal_and_stale_dwell() {
        use Zone::*;
        let t = Instant::now();
        let mut r = Reveal::default();
        assert_eq!(r.sample(Passage, t), None);
        assert_eq!(r.sample(Edge, t), None);
        assert!(!r.reset());
        assert_eq!(r.sample(Edge, t + DWELL), None);
        assert_eq!(r.sample(Elsewhere, t + DWELL), None);
        assert_eq!(r.sample(Edge, t + DWELL), None);
        assert_eq!(r.sample(Edge, t + DWELL * 2), Some(true));
        assert_eq!(r.sample(Edge, t + DWELL * 2 + TRANSFER), Some(false));
        assert!(!r.reset());
    }
}
