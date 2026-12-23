//! Springs, as SwiftUI and Core Animation move things: described by how
//! long a swing takes (`response`, seconds) and how quickly it calms down
//! (`damping`, 1 = no overshoot, lower = a little wobble).

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    stiffness: f32,
    friction: f32,
    /// How near counts as there (distance, speed): px, unless `fine`.
    near: (f32, f32),
}

/// The longest step taken at once; frames are split into these.
const STEP: f32 = 1.0 / 240.0;

impl Spring {
    pub fn new(response: f32, damping: f32) -> Spring {
        let omega = std::f32::consts::TAU / response;
        Spring { value: 0.0, velocity: 0.0, target: 0.0, stiffness: omega * omega, friction: 2.0 * damping * omega, near: (0.05, 0.5) }
    }

    /// For values that run from 0 to 1 rather than over px.
    pub fn fine(mut self) -> Spring {
        self.near = (0.001, 0.01);
        self
    }

    /// A different feel from here on, keeping where it is and its speed.
    pub fn tune(&mut self, response: f32, damping: f32) {
        let omega = std::f32::consts::TAU / response;
        self.stiffness = omega * omega;
        self.friction = 2.0 * damping * omega;
    }

    /// Jump to `v` and stay there.
    pub fn snap(&mut self, v: f32) {
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    /// Start from `from` (keeping no speed), heading for `to`.
    pub fn launch(&mut self, from: f32, to: f32) {
        self.value = from;
        self.velocity = 0.0;
        self.target = to;
    }

    pub fn moving(&self) -> bool {
        (self.value - self.target).abs() > self.near.0 || self.velocity.abs() > self.near.1
    }

    /// Move on by `dt` seconds. Settles exactly on the target.
    pub fn step(&mut self, dt: f32) {
        if !self.moving() {
            self.value = self.target;
            self.velocity = 0.0;
            return;
        }
        let mut left = dt.min(0.1);
        while left > 0.0 {
            let h = left.min(STEP);
            let force = -self.stiffness * (self.value - self.target) - self.friction * self.velocity;
            self.velocity += force * h;
            self.value += self.velocity * h;
            left -= h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Spring, seconds: f32) -> (f32, f32) {
        let mut peak = s.value;
        let mut t = 0.0;
        while t < seconds {
            s.step(1.0 / 60.0);
            peak = peak.max(s.value);
            t += 1.0 / 60.0;
        }
        (s.value, peak)
    }

    #[test]
    fn settles_on_the_target() {
        let mut s = Spring::new(0.4, 0.8);
        s.launch(0.0, 100.0);
        let (end, peak) = run(&mut s, 1.5);
        assert_eq!(end, 100.0);
        assert!(!s.moving());
        // A little overshoot, as Apple's default springs have.
        assert!(peak > 100.0 && peak < 106.0, "peak {peak}");
    }

    #[test]
    fn critically_damped_never_overshoots() {
        let mut s = Spring::new(0.3, 1.0);
        s.launch(0.0, 50.0);
        let (_, peak) = run(&mut s, 1.0);
        assert!(peak <= 50.0 + 0.05, "peak {peak}");
    }

    #[test]
    fn mostly_there_after_one_response() {
        let mut s = Spring::new(0.35, 0.85);
        s.launch(0.0, 1.0);
        run(&mut s, 0.35);
        assert!((s.value - 1.0).abs() < 0.08, "{}", s.value);
    }
}
