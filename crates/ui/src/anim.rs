//! Spring physics for every moving value in the shell.
//!
//! Springs are parameterized the way SwiftUI does it: `response` is the period of
//! the undamped oscillation in seconds, `damping` is the damping ratio
//! (1.0 = critically damped, < 1.0 overshoots). Retargeting a moving spring keeps
//! its velocity, which is what makes interrupted animations look continuous.

use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    stiffness: f32,
    decay: f32,
    frequency: f32,
    regime: std::cmp::Ordering,
    epsilon: f32,
}

impl Spring {
    pub fn new(value: f32, response: f32, damping: f32) -> Self {
        let omega = TAU / response.max(0.01);
        let damping = damping.max(0.0);
        Self {
            value,
            velocity: 0.0,
            target: value,
            stiffness: omega * omega,
            decay: damping * omega,
            frequency: omega * (1.0 - damping * damping).abs().sqrt(),
            regime: damping.total_cmp(&1.0),
            epsilon: 0.0005,
        }
    }

    /// Settle threshold in the spring's own units (default 0.0005, right for 0..1 values).
    pub fn epsilon(mut self, epsilon: f32) -> Self {
        self.epsilon = epsilon;
        self
    }

    pub fn to(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Advances the spring; returns true while it is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.settled() {
            return false;
        }
        // A stalled frame slows the animation down instead of teleporting it.
        let t = dt.clamp(0.0, 0.064);
        if t == 0.0 {
            return true;
        }
        // Closed-form response relative to the *current* target. There is no
        // integration step to tune to the display refresh rate. For overdamping
        // use two decaying exponentials rather than cosh, which can overflow.
        let a = self.decay;
        let w = self.frequency;
        let (c, s) = match self.regime {
            std::cmp::Ordering::Less => {
                let (sin, cos) = (w * t).sin_cos();
                let envelope = (-a * t).exp();
                (envelope * cos, envelope * sin / w)
            }
            std::cmp::Ordering::Equal => {
                let envelope = (-a * t).exp();
                (envelope, envelope * t)
            }
            std::cmp::Ordering::Greater => {
                let slow = (-self.stiffness / (a + w) * t).exp();
                let fast = (-(a + w) * t).exp();
                ((slow + fast) * 0.5, (slow - fast) * 0.5 / w)
            }
        };
        let x = self.value - self.target;
        let v = self.velocity;
        self.value = self.target + x * c + (v + a * x) * s;
        self.velocity = v * c - (a * v + self.stiffness * x) * s;
        if (self.value - self.target).abs() < self.epsilon && self.velocity.abs() < self.epsilon * 8.0 {
            self.snap(self.target);
            return false;
        }
        true
    }

    pub fn settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }
}

/// A short confirmation pulse, not a progress animation: never repeat it.
pub const BOUNCE_PERIOD: f32 = 0.210;
pub const BOUNCE_APEX: f32 = 0.082;

/// Continuous velocity at the start, the apex, and the landing.
pub fn launch_bounce(t: f32) -> f32 {
    if t <= 0.0 || t >= BOUNCE_PERIOD {
        return 0.0;
    }
    let blend = if t < BOUNCE_APEX { t / BOUNCE_APEX } else { (BOUNCE_PERIOD - t) / (BOUNCE_PERIOD - BOUNCE_APEX) };
    smoothstep(blend)
}

pub fn smoothstep(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

pub fn ease_out(u: f32) -> f32 {
    let v = 1.0 - u.clamp(0.0, 1.0);
    1.0 - v * v * v
}

/// A value moving to a target over a fixed time along an easing curve: the
/// Dock's measured motions are timed curves, not springs.
#[derive(Clone, Copy)]
pub struct Tween {
    pub value: f32,
    from: f32,
    target: f32,
    t: f32,
    duration: f32,
    ease: fn(f32) -> f32,
}

impl Tween {
    pub fn new(value: f32) -> Self {
        Self { value, from: value, target: value, t: 0.0, duration: 0.0, ease: smoothstep }
    }

    pub fn to(&mut self, target: f32, duration: f32, ease: fn(f32) -> f32) {
        if target == self.target && (self.duration > 0.0 || self.value == target) {
            return;
        }
        *self = Self { value: self.value, from: self.value, target, t: 0.0, duration: duration.max(1e-3), ease };
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn finish(&mut self) {
        self.snap(self.target);
    }

    pub fn snap(&mut self, v: f32) {
        *self = Self::new(v);
    }

    pub fn step(&mut self, dt: f32) {
        if self.settled() {
            return;
        }
        self.t += dt;
        let u = (self.t / self.duration).min(1.0);
        self.value = self.from + (self.target - self.from) * (self.ease)(u);
        if u >= 1.0 {
            self.snap(self.target);
        }
    }

    pub fn settled(&self) -> bool {
        self.value == self.target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_motion_matches_across_refresh_rates() {
        for damping in [0.6, 1.0, 1.5] {
            let at = |hz: usize| {
                let mut s = Spring::new(0.0, 0.52, damping);
                for goal in [1.0, -0.5] {
                    s.to(goal);
                    for _ in 0..hz / 6 {
                        s.step(1.0 / hz as f32);
                    }
                }
                (s.value, s.velocity)
            };
            let (x, v) = at(60);
            for hz in [30, 90, 120, 144, 240] {
                let (y, u) = at(hz);
                assert!((x - y).abs() < 0.00001 && (v - u).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn spring_settles_on_target() {
        let mut s = Spring::new(0.0, 0.3, 1.0);
        s.to(1.0);
        let mut frames = 0;
        while s.step(1.0 / 120.0) {
            frames += 1;
            assert!(frames < 1000, "spring never settled");
        }
        assert_eq!(s.value, 1.0);
    }

    #[test]
    fn underdamped_spring_overshoots() {
        let mut s = Spring::new(0.0, 0.4, 0.5);
        s.to(1.0);
        let mut peak = 0.0f32;
        while s.step(1.0 / 120.0) {
            peak = peak.max(s.value);
        }
        assert!(peak > 1.05);
    }

    #[test]
    fn launch_pulse_has_a_fast_apex_and_one_exact_landing() {
        assert_eq!(launch_bounce(0.0), 0.0);
        assert_eq!(launch_bounce(BOUNCE_APEX), 1.0);
        assert_eq!(launch_bounce(BOUNCE_APEX * 0.5), 0.5);
        assert_eq!(launch_bounce(BOUNCE_PERIOD), 0.0);
        assert_eq!(launch_bounce(4.0), 0.0);
    }

    #[test]
    fn tween_reaches_its_target_on_time() {
        let mut t = Tween::new(0.0);
        t.to(1.0, 0.27, smoothstep);
        for _ in 0..16 {
            t.step(1.0 / 60.0);
        }
        assert!(t.value > 0.95 && t.value < 1.0);
        t.step(1.0 / 60.0);
        assert!(t.settled() && t.value == 1.0);
    }
}
