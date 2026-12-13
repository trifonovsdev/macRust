//! A Genie-like horizontal-strip deformation. The host gives the compositor
//! one independent source/destination rectangle per strip, never a bitmap.

use crate::genie::Dir;
use crate::scale::{self, Path};

pub const STRIPS_MAX: usize = 64;
pub const WARP_SECONDS: f32 = 0.32;
pub const NOTIFY_MAX_MS: u32 = 28;
pub const RECENT_INPUT_MAX_MS: u32 = 250;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Edges {
    pub fn w(self) -> i32 {
        self.r - self.l
    }
    pub fn h(self) -> i32 {
        self.b - self.t
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strip {
    pub source: Edges,
    pub destination: Edges,
}

#[derive(Clone, Copy)]
pub struct Warp {
    window: Edges,
    icon_center: f32,
    icon_w: f32,
    clip: i32,
    count: usize,
}

impl Warp {
    pub fn new(path: Path, clip: i32, screen: (i32, i32), top: i32) -> Option<Self> {
        let (l, t, r, b) = path.win.edges();
        let (il, ti, ir, bi) = path.icon.edges();
        let w = r.checked_sub(l)?;
        let h = b.checked_sub(t)?;
        let (sw, sh) = screen;
        if !(160..=1920).contains(&w)
            || !(96..=1080).contains(&h)
            || l < 0
            || t < top
            || r > sw
            || b > clip
            || clip > sh
            || clip <= t
            || il < 0
            || ir > sw
            || ir - il < 8
            || ti < clip - 120
            || bi > sh + 16
        {
            return None;
        }
        let count = (h as usize).div_ceil(10).clamp(20, STRIPS_MAX);
        Some(Self {
            window: Edges { l, t, r, b },
            icon_center: (il + ir) as f32 * 0.5,
            icon_w: (ir - il) as f32,
            clip,
            count,
        })
    }

    pub fn count(self) -> usize {
        self.count
    }

    /// Reject a minimized icon, even if it is the DWM slot for the right HWND.
    /// No source scaling or ambiguous crop at rest is accepted.
    pub fn accepts(self, source: Edges) -> bool {
        source.l >= 0
            && source.t >= 0
            && source.w() == self.window.w()
            && source.h() == self.window.h()
    }

    pub fn strip(self, phase: f32, source: Edges, band: usize) -> Option<Strip> {
        if band >= self.count || !phase.is_finite() || phase >= 1.0 || !self.accepts(source) {
            return None;
        }
        let p = phase.clamp(0.0, 1.0);
        let h = self.window.h();
        let row = |i| (i * h as usize / self.count) as i32;
        let y0 = row(band);
        let y1 = row(band + 1);
        let slide = scale::ease((p - 0.07) / 0.93);
        let top = mix(self.window.t as f32, self.clip as f32, slide).round() as i32;
        let t = top + y0;
        let b = (top + y1).min(self.clip);
        if b <= t {
            return None;
        }
        let bend = scale::ease(p / 0.54);
        let y = (t + b) as f32 * 0.5;
        let u = ((y - self.window.t as f32) / ((self.clip - self.window.t - 10).max(1) as f32))
            .clamp(0.0, 1.0);
        let funnel = bend * 0.5 * (1.0 - (std::f32::consts::PI * u).cos());
        let neck = self.icon_w * mix(0.48, 0.93, scale::ease((p - 0.28) / 0.72));
        let l = mix(self.window.l as f32, self.icon_center - neck * 0.5, funnel).round() as i32;
        let r = mix(self.window.r as f32, self.icon_center + neck * 0.5, funnel).round() as i32;
        if r <= l {
            return None;
        }
        Some(Strip {
            source: Edges {
                t: source.t + y0,
                b: source.t + y0 + (b - t),
                ..source
            },
            destination: Edges { l, t, r, b },
        })
    }
}

fn mix(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

pub fn phase(dir: Dir, from: f32, elapsed: f32) -> (f32, bool) {
    let v = elapsed.max(0.0) / WARP_SECONDS;
    let p = match dir {
        Dir::Minimize => (from + v).min(1.0),
        Dir::Restore => (from - v).max(0.0),
    };
    (
        p,
        if dir == Dir::Minimize {
            p == 1.0
        } else {
            p == 0.0
        },
    )
}

/// A DWM thumbnail can have the correct dimensions and still be blank, stale
/// or an icon. The platform supplies only brief RGB sentinels, never an image.
const SENTINEL_FUZZ: u32 = 24;
pub fn colour_distance(a: u32, b: u32) -> u32 {
    [0, 8, 16]
        .into_iter()
        .map(|n| ((a >> n) & 255).abs_diff((b >> n) & 255))
        .sum()
}

pub fn informative_samples(colours: &[u32; 9]) -> bool {
    colours.iter().any(|&a| {
        colours
            .iter()
            .any(|&b| colour_distance(a, b) > 2 * SENTINEL_FUZZ)
    })
}

pub fn matching_samples(expected: [u32; 9], received: [u32; 9]) -> bool {
    informative_samples(&expected)
        && expected
            .into_iter()
            .zip(received)
            .all(|(a, b)| colour_distance(a, b) <= SENTINEL_FUZZ)
}

pub fn early_foreground(event: u32, now: u32, last_input: u32, still_foreground: bool) -> bool {
    still_foreground
        && now.wrapping_sub(event) <= NOTIFY_MAX_MS
        && event.wrapping_sub(last_input) <= RECENT_INPUT_MAX_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::Rect;

    fn sample() -> (Warp, Edges) {
        (
            Warp::new(
                Path {
                    win: Rect {
                        x: 74.0,
                        y: 58.0,
                        w: 841.0,
                        h: 533.0,
                    },
                    icon: Rect {
                        x: 601.0,
                        y: 702.0,
                        w: 60.0,
                        h: 64.0,
                    },
                },
                685,
                (1280, 768),
                24,
            )
            .unwrap(),
            Edges {
                l: 8,
                t: 2,
                r: 849,
                b: 535,
            },
        )
    }

    #[test]
    fn rest_covers_the_exact_window_and_source_without_strips_overlapping() {
        let (p, src) = sample();
        let mut y = p.window.t;
        for band in 0..p.count() {
            let b = p.strip(0.0, src, band).unwrap();
            assert_eq!(b.destination.t, y);
            assert_eq!(b.destination.l, p.window.l);
            assert_eq!(b.destination.r, p.window.r);
            assert_eq!(b.source.h(), b.destination.h());
            assert_eq!(b.source.t - src.t, y - p.window.t);
            y = b.destination.b;
        }
        assert_eq!(y, p.window.b);
        assert!(p.count() <= STRIPS_MAX);
    }

    #[test]
    fn contracted_frames_bend_without_exposing_clipped_or_minimized_icon_regions() {
        let (p, src) = sample();
        let narrow = p.strip(0.5, src, p.count() / 2).unwrap();
        assert!(narrow.destination.w() < p.window.w());
        assert!(narrow.destination.b <= p.clip);
        assert!(narrow.source.b <= src.b);
        for band in 0..p.count() {
            assert!(p.strip(1.0, src, band).is_none());
            assert!(
                p.strip(
                    0.5,
                    Edges {
                        l: 0,
                        t: 0,
                        r: 160,
                        b: 28
                    },
                    band
                )
                .is_none()
            );
        }
    }

    #[test]
    fn a_reversal_starts_at_the_last_presented_phase_and_completes_early() {
        let (p, d) = phase(Dir::Minimize, 0.0, 0.11);
        assert!(!d);
        let (next, d) = phase(Dir::Restore, p, 0.0);
        assert_eq!(next, p);
        assert!(!d);
        assert_eq!(phase(Dir::Restore, p, 0.13), (0.0, true));
    }

    #[test]
    fn rejects_other_monitors_and_out_of_budget_physical_dpi() {
        let p = Path {
            win: Rect {
                x: 138.0,
                y: 80.0,
                w: 1320.0,
                h: 780.0,
            },
            icon: Rect {
                x: 810.0,
                y: 904.0,
                w: 70.0,
                h: 70.0,
            },
        };
        assert!(Warp::new(p, 885, (1600, 1000), 40).is_some());
        assert!(
            Warp::new(
                Path {
                    win: Rect { x: -250.0, ..p.win },
                    ..p
                },
                885,
                (1600, 1000),
                40
            )
            .is_none()
        );
        assert!(Warp::new(p, 885, (1280, 1000), 40).is_none());
        assert!(
            Warp::new(
                Path {
                    win: Rect { h: 1190.0, ..p.win },
                    ..p
                },
                1385,
                (1600, 1500),
                40
            )
            .is_none()
        );
        assert!(
            Warp::new(
                Path {
                    icon: Rect {
                        x: 1600.0,
                        ..p.icon
                    },
                    ..p
                },
                885,
                (1600, 1000),
                40
            )
            .is_none()
        );
    }

    #[test]
    fn same_size_blank_or_flat_cover_cannot_masquerade_as_a_verified_source() {
        let outline = [0x00_00_00; 9];
        let mixed = [
            0x00_c0_80, 0x00_c0_80, 0x00_c0_80, 0x80_40_10, 0x80_40_10, 0x80_40_10, 0x20_10_b0,
            0x20_10_b0, 0x20_10_b0,
        ];
        let slightly_altered = mixed.map(|c| c + 0x03_01_01);
        assert!(matching_samples(mixed, slightly_altered));
        assert!(!matching_samples(mixed, outline));
        assert!(!matching_samples(outline, outline));
        // A flat cover whose colour sits halfway between two samples
        // would match a low-contrast source without the diversity bound.
        let mut ambiguous = [0x10_10_10; 9];
        ambiguous[8] = 0x28_10_10;
        assert!(!matching_samples(ambiguous, [0x1c_10_10; 9]));
        let mut tiled_icon = [mixed[0]; 9];
        tiled_icon[4] = mixed[4];
        assert!(!matching_samples(mixed, tiled_icon));
    }

    #[test]
    fn observer_requires_fresh_input_before_state_changes() {
        assert!(early_foreground(1200, 1210, 1180, true));
        assert!(early_foreground(u32::MAX - 5, 3, u32::MAX - 10, true));
        assert!(!early_foreground(1200, 1300, 1180, true));
        assert!(!early_foreground(1200, 1210, 410, true));
        assert!(!early_foreground(1200, 1210, 1180, false));
    }
}
