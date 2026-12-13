//! Physical geometry and temporal confirmation for fullscreen shell suppression.

use std::time::{Duration, Instant};

use macrust_ui::WinRect;

const ENTER: Duration = Duration::from_millis(150);
const ENTER_TOOL: Duration = Duration::from_millis(320);
const LEAVE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoverKind {
    App,
    OwnedTool,
}

impl CoverKind {
    pub fn from_style(owned: bool, tool: bool, app_window: bool) -> Self {
        if owned && tool && !app_window { Self::OwnedTool } else { Self::App }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cover<K> {
    pub window: K,
    pub kind: CoverKind,
}

/// Both rectangles are physical pixels. Allow only a single pixel of DPI
/// rounding per edge, not the invisible resize border or the work-area gap.
pub fn covers_monitor(frame: WinRect, monitor: WinRect, framed_maximized: bool) -> bool {
    !framed_maximized
        && frame.w > 0
        && frame.h > 0
        && monitor.w > 0
        && monitor.h > 0
        && frame.x <= monitor.x.saturating_add(1)
        && frame.y <= monitor.y.saturating_add(1)
        && frame.x.saturating_add(frame.w) >= monitor.x.saturating_add(monitor.w).saturating_sub(1)
        && frame.y.saturating_add(frame.h) >= monitor.y.saturating_add(monitor.h).saturating_sub(1)
}

pub struct Confirm<K> {
    pending: Option<(Option<Cover<K>>, Instant)>,
}

impl<K> Default for Confirm<K> {
    fn default() -> Self {
        Self { pending: None }
    }
}

impl<K: Copy + Eq> Confirm<K> {
    /// Returns a visibility change only after two observations of the same
    /// classification, separated by the required quiet interval. Never use
    /// a stale Explorer app-bar notification as a final state.
    pub fn observe(&mut self, hidden: bool, cover: Option<Cover<K>>, now: Instant) -> Option<bool> {
        if hidden == cover.is_some() {
            self.pending = None;
            return None;
        }
        let since = match self.pending {
            Some((prior, start)) if prior == cover => start,
            _ => {
                self.pending = Some((cover, now));
                return None;
            }
        };
        let dwell = match cover.map(|c| c.kind) {
            Some(CoverKind::App) => ENTER,
            Some(CoverKind::OwnedTool) => ENTER_TOOL,
            None => LEAVE,
        };
        if now.saturating_duration_since(since) < dwell {
            return None;
        }
        self.pending = None;
        Some(cover.is_some())
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: WinRect = WinRect { x: 0, y: 0, w: 1920, h: 1080 };
    const LEFT: WinRect = WinRect { x: -2560, y: -64, w: 2560, h: 1440 };
    const fn app(id: u32) -> Option<Cover<u32>> {
        Some(Cover { window: id, kind: CoverKind::App })
    }
    const TOOL: Option<Cover<u32>> = Some(Cover { window: 10, kind: CoverKind::OwnedTool });

    #[test]
    fn maximized_viewer_is_not_borderless_fullscreen_and_dpi_allowance_is_small() {
        let invisible_frame = WinRect { x: -8, y: -8, w: 1936, h: 1096 };
        assert!(covers_monitor(invisible_frame, MAIN, false)); // the old GetWindowRect test accepted this
        let actual_frame = WinRect { y: 24, h: 1056, ..MAIN };
        assert!(!covers_monitor(actual_frame, MAIN, false));
        // An ordinary maximized frame may reach the physical edges when the
        // taskbar auto-hides. Explicit borderless video is still eligible.
        assert!(!covers_monitor(MAIN, MAIN, true));
        assert!(covers_monitor(MAIN, MAIN, false));
        assert!(covers_monitor(WinRect { y: 1, h: 1078, ..MAIN }, MAIN, false));
        assert!(!covers_monitor(WinRect { y: 2, h: 1078, ..MAIN }, MAIN, false));
        assert!(!covers_monitor(WinRect::default(), MAIN, false));
    }

    #[test]
    fn only_a_display_actually_covered_by_the_frame_is_suppressed() {
        assert!(!covers_monitor(LEFT, MAIN, false));
        assert!(!covers_monitor(MAIN, LEFT, false));
        assert!(covers_monitor(LEFT, LEFT, false));
        let spanning = WinRect { w: 4480, ..LEFT };
        assert!(covers_monitor(spanning, MAIN, false));
    }

    #[test]
    fn ownership_alone_does_not_exclude_a_video_window() {
        assert_eq!(CoverKind::from_style(true, false, false), CoverKind::App);
        assert_eq!(CoverKind::from_style(false, true, false), CoverKind::App);
        assert_eq!(CoverKind::from_style(true, true, true), CoverKind::App);
        assert_eq!(CoverKind::from_style(true, true, false), CoverKind::OwnedTool);
    }

    #[test]
    fn opening_and_closing_a_transient_viewer_never_hides_the_dock() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let mut gate = Confirm::default();
        for (ms, cover) in [(0, TOOL), (50, TOOL), (150, TOOL), (300, None), (600, None), (620, app(1)), (720, None)] {
            assert_eq!(gate.observe(false, cover, at(ms)), None, "t={ms}");
        }
        assert!(!gate.pending());
    }

    #[test]
    fn a_recreated_hwnd_and_stale_timer_cannot_confirm_the_previous_window() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let mut gate = Confirm::default();
        assert_eq!(gate.observe(false, app(1), at(0)), None);
        assert_eq!(gate.observe(false, app(2), at(140)), None);
        assert_eq!(gate.observe(false, app(2), at(151)), None);
        assert_eq!(gate.observe(false, app(2), at(289)), None);
        assert_eq!(gate.observe(false, app(2), at(290)), Some(true));
        assert!(!gate.pending());
    }

    #[test]
    fn true_fullscreen_switches_without_flash_and_exit_is_confirmed_once() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let mut gate = Confirm::default();
        assert_eq!(gate.observe(false, app(1), at(0)), None);
        assert_eq!(gate.observe(false, app(1), at(150)), Some(true));
        assert_eq!(gate.observe(true, None, at(175)), None);
        assert_eq!(gate.observe(true, app(2), at(230)), None);
        assert!(!gate.pending());
        assert_eq!(gate.observe(true, None, at(310)), None);
        assert_eq!(gate.observe(true, None, at(409)), None);
        assert_eq!(gate.observe(true, None, at(410)), Some(false));
        assert_eq!(gate.observe(false, None, at(800)), None);
    }

    #[test]
    fn persistent_owned_tool_fullscreen_is_not_disabled() {
        let origin = Instant::now();
        let mut gate = Confirm::default();
        assert_eq!(gate.observe(false, TOOL, origin), None);
        assert_eq!(gate.observe(false, TOOL, origin + Duration::from_millis(319)), None);
        assert_eq!(gate.observe(false, TOOL, origin + Duration::from_millis(320)), Some(true));
    }
}
