//! A few independent chrome transitions. None changes the hit regions or
//! delays committing a selection, changing views, or navigating folders.

use super::layout::View;
use crate::anim::{Spring, Tween, ease_out, smoothstep};

pub(super) struct Motion {
    pub segment: Spring,
    pub sidebar: Spring,
    pub placement: bool,
    inspector: Tween,
    pub media: Tween,
    pub contents: Tween,
    /// The next new listing may get a short reveal. File watcher refreshes
    /// never claim this flag, so a busy folder does not pulse continuously.
    pub reveal_next_listing: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            segment: Spring::new(0.0, 0.18, 1.0).epsilon(0.002),
            sidebar: Spring::new(0.0, 0.20, 1.0).epsilon(0.1),
            placement: false,
            inspector: Tween::new(0.0),
            media: Tween::new(1.0),
            contents: Tween::new(1.0),
            reveal_next_listing: false,
        }
    }
}

impl Motion {
    pub fn layout(&mut self, old: View, new: View, animated: bool) {
        let to = position;
        if animated {
            if self.segment.settled() {
                self.segment.snap(to(old));
            }
            self.segment.to(to(new));
            self.show_contents(true);
        } else {
            self.segment.snap(to(new));
        }
    }

    pub fn segment(&self, view: View) -> f32 {
        if self.segment.settled() { position(view) } else { self.segment.value.clamp(0.0, 2.0) }
    }

    pub fn navigate(&mut self, from: Option<f32>, to: Option<f32>, animated: bool) {
        self.reveal_next_listing = animated;
        self.contents.snap(1.0);
        if let (Some(from), Some(to), true) = (from, to, animated) {
            if !self.placement || self.sidebar.settled() {
                self.sidebar.snap(from);
            }
            self.placement = true;
            self.sidebar.to(to);
        } else {
            self.placement = false;
            self.sidebar.snap(to.unwrap_or_default());
        }
    }

    pub fn show_contents(&mut self, animated: bool) {
        transition(&mut self.contents, animated, 0.135);
    }

    pub fn set_inspector(&mut self, open: bool, animated: bool) {
        let target = f32::from(open);
        if !animated {
            self.inspector.snap(target);
            return;
        }
        // The preference can be on before the first frame; when idle
        // start at the actual previous endpoint. A reversal in flight
        // keeps the exact current position and opacity.
        if self.inspector.settled() {
            self.inspector.snap(1.0 - target);
        }
        let duration = if open { 0.185 } else { 0.145 };
        self.inspector.to(target, duration, smoothstep);
        self.media.snap(1.0);
    }

    pub fn inspector(&self, open: bool) -> f32 {
        if self.inspector.settled() { f32::from(open) } else { self.inspector.value }
    }

    pub fn inspector_moving(&self) -> bool {
        !self.inspector.settled()
    }

    pub fn thumbnail_arrived(&mut self, animated: bool) {
        // Fade one layer at a time; the opening pane already introduces
        // the thumbnail with its own opacity ramp.
        transition(&mut self.media, animated && self.inspector.settled(), 0.145);
    }

    pub fn animating(&self) -> bool {
        !self.segment.settled() || !self.sidebar.settled() || !self.inspector.settled() || !self.media.settled() || !self.contents.settled()
    }

    pub fn step(&mut self, dt: f32) {
        // A suspended message pump isn't a request to replay an old
        // transition. The springs otherwise intentionally cap long steps.
        if dt >= 0.16 {
            self.segment.snap(self.segment.target);
            self.sidebar.snap(self.sidebar.target);
        } else {
            // Recover at most one missed scheduling slice; normal frame
            // deltas are applied only once.
            self.segment.step(dt.min(0.064));
            self.sidebar.step(dt.min(0.064));
            if dt > 0.064 {
                self.segment.step(dt - 0.064);
                self.sidebar.step(dt - 0.064);
            }
        }
        self.inspector.step(dt);
        self.media.step(dt);
        self.contents.step(dt);
    }

    pub fn finish(&mut self) {
        self.segment.snap(self.segment.target);
        self.sidebar.snap(self.sidebar.target);
        self.inspector.finish();
        self.media.finish();
        self.contents.finish();
        self.reveal_next_listing = false;
    }
}

/// The view's place in the toolbar's segmented control.
fn position(v: View) -> f32 {
    match v {
        View::Icons => 0.0,
        View::List => 1.0,
        View::Columns => 2.0,
    }
}

fn transition(t: &mut Tween, animated: bool, duration: f32) {
    if animated {
        t.snap(0.0);
        t.to(1.0, duration, ease_out);
    } else {
        t.snap(1.0);
    }
}
