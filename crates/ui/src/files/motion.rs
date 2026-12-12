//! A few independent chrome transitions. None changes the hit regions or
//! delays committing a selection, changing views, or navigating folders.

use super::layout::View;
use crate::anim::{Spring, Tween, ease_out};

pub(super) struct Motion {
    pub segment: Spring,
    pub sidebar: Spring,
    pub placement: bool,
    pub inspector: Tween,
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
            inspector: Tween::new(1.0),
            media: Tween::new(1.0),
            contents: Tween::new(1.0),
            reveal_next_listing: false,
        }
    }
}

impl Motion {
    pub fn layout(&mut self, old: View, new: View, animated: bool) {
        let to = |v| f32::from(v == View::List);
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
        if self.segment.settled() { f32::from(view == View::List) } else { self.segment.value.clamp(0.0, 1.0) }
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

    pub fn show_preview(&mut self, animated: bool) {
        transition(&mut self.inspector, animated, 0.185);
    }

    pub fn thumbnail_arrived(&mut self, animated: bool) {
        transition(&mut self.media, animated, 0.145);
    }

    pub fn animating(&self) -> bool {
        !self.segment.settled() || !self.sidebar.settled() || !self.inspector.settled() || !self.media.settled() || !self.contents.settled()
    }

    pub fn step(&mut self, dt: f32) {
        self.segment.step(dt);
        self.sidebar.step(dt);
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

fn transition(t: &mut Tween, animated: bool, duration: f32) {
    if animated {
        t.snap(0.0);
        t.to(1.0, duration, ease_out);
    } else {
        t.snap(1.0);
    }
}
