//! Wheel-to-list motion models for the wheel lab (`neomaster --sim --wheel-lab`): different ways
//! of turning menu-wheel counts into list movement, to try side by side on the panel.
//!
//! [`Model::Stock`] is today's behaviour and the default ([`wheel::MenuWheel`] plus the 45 ms
//! ease); the normal UI never leaves it. The others change three things:
//!
//! - **Quantising**: whether counts pile up until a whole row's worth (as the stock does) or the
//!   list keeps a continuous position and the cursor follows the nearest row.
//! - **Showing the part-turn**: whether the list visibly moves under the wheel between rows,
//!   linearly or through a "magnetic" curve that holds near each row and hurries in between.
//! - **Easing**: an exponential ease (stock: 45 ms) or a spring that can overshoot a little.
//!
//! A continuous model settles the part-turn onto the nearest row shortly after the wheel stops.

use std::f32::consts::TAU;
use std::time::Duration;

use crate::wheel;

/// How the list's position eases towards where the model wants it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ease {
    /// `pos += (target - pos) * (1 - e^(-dt/tau))`, tau in seconds.
    Exp(f32),
    /// A damped spring: natural frequency `omega` (rad/s) and damping ratio `zeta`.
    Spring { omega: f32, zeta: f32 },
}

/// How a part-turn shows between rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Show {
    /// Not at all: the list moves only when a whole row is reached.
    Steps,
    /// The list follows the wheel one to one.
    Linear,
    /// The list follows through a curve that sticks near each row (0 = linear, 1 = flat at rows).
    Magnetic(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Stock,
    Follow,
    Magnetic,
    SpringSteps,
    LightSteps,
    FollowSpring,
}

impl Model {
    pub const ALL: [Model; 6] =
        [Model::Stock, Model::Follow, Model::Magnetic, Model::SpringSteps, Model::LightSteps, Model::FollowSpring];

    pub fn name(self) -> &'static str {
        match self {
            Model::Stock => "STOCK",
            Model::Follow => "FOLLOW + SNAP",
            Model::Magnetic => "MAGNETIC DETENTS",
            Model::SpringSteps => "SPRING STEPS",
            Model::LightSteps => "LIGHT STEPS",
            Model::FollowSpring => "FOLLOW + SPRING SNAP",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Model::Stock => "Today's: 7 counts a row, speed gain, 45 ms ease",
            Model::Follow => "List moves with the wheel, settles on the nearest row",
            Model::Magnetic => "Follows, but holds at each row and hops between",
            Model::SpringSteps => "Whole rows like stock, landing with a small bounce",
            Model::LightSteps => "4 counts a row, 20 ms ease: lighter, quicker steps",
            Model::FollowSpring => "Follows the wheel, springs onto the row when you stop",
        }
    }

    /// Counts per list row (a cover takes twice as many), the part-turn's look, and the ease.
    fn params(self) -> (f32, Show, Ease) {
        match self {
            Model::Stock => (7.0, Show::Steps, Ease::Exp(0.045)),
            Model::Follow => (7.0, Show::Linear, Ease::Exp(0.020)),
            Model::Magnetic => (7.0, Show::Magnetic(0.85), Ease::Exp(0.020)),
            Model::SpringSteps => (7.0, Show::Steps, Ease::Spring { omega: 42.0, zeta: 0.5 }),
            Model::LightSteps => (4.0, Show::Steps, Ease::Exp(0.020)),
            Model::FollowSpring => (7.0, Show::Linear, Ease::Spring { omega: 38.0, zeta: 0.55 }),
        }
    }

    fn continuous(self) -> bool {
        !matches!(self.params().1, Show::Steps)
    }
}

/// How long after the last count a continuous model settles onto the nearest row.
const SNAP_DELAY: Duration = Duration::from_millis(120);
/// How far past the first or last row a continuous list may be pulled, in rows.
const OVERPULL: f32 = 0.3;

/// Speed gain for the new models, in counts per second: 1 up to `RATE_LO`, rising to `GAIN_MAX`
/// at `RATE_HI`. Near where the stock gain starts (it is 7200 units/s of travel, 480 counts/s on
/// a slow turn) and saturates.
const RATE_LO: f32 = 450.0;
const RATE_HI: f32 = 1400.0;
const GAIN_MAX: f32 = 5.0;

fn gain(rate: f32) -> f32 {
    if rate <= RATE_LO {
        1.0
    } else {
        1.0 + (GAIN_MAX - 1.0) * ((rate - RATE_LO) / (RATE_HI - RATE_LO)).min(1.0)
    }
}

/// The magnetic curve on a part-turn `r` in -0.5..=0.5: zero slope at 0 when `k` is 1, and
/// continuous with the neighbouring row at ±0.5.
fn magnetic(r: f32, k: f32) -> f32 {
    r - k * (TAU * r).sin() / TAU
}

/// The wheel's state under one model.
#[derive(Clone, Debug)]
pub struct Motion {
    model: Model,
    stock: wheel::MenuWheel,
    /// Steps models: counts not yet a whole row (reset when the direction changes).
    counts: f32,
    /// Continuous models: the part-turn, in rows, from the cursor (-0.5..=0.5).
    residual: f32,
    last: Option<Duration>,
    /// Smoothed wheel speed, counts per second.
    rate: f32,
    /// The spring's velocity, rows per second.
    velocity: f32,
    /// The fastest smoothed speed of the current spin, counts per second.
    peak: f32,
}

impl Default for Motion {
    fn default() -> Self {
        Motion::new(Model::Stock)
    }
}

impl Motion {
    pub fn new(model: Model) -> Motion {
        Motion {
            model,
            stock: wheel::MenuWheel::default(),
            counts: 0.0,
            residual: 0.0,
            last: None,
            rate: 0.0,
            velocity: 0.0,
            peak: 0.0,
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Change model, keeping nothing of the old one's part-turn.
    pub fn set_model(&mut self, model: Model) {
        *self = Motion::new(model);
    }

    /// One report's `counts` at `now`: rows to move (positive is down the list). `pending_units`
    /// and `item` are for the stock model (see [`wheel::MenuWheel::turn`]); `covers` doubles
    /// the counts per item for the others.
    pub fn turn(&mut self, counts: i32, now: Duration, pending_units: f32, item: i32, covers: bool) -> i32 {
        if self.model == Model::Stock {
            self.track_speed(counts, now);
            return self.stock.turn(counts, now, pending_units, item);
        }
        let gap = self.last.map(|t| now.saturating_sub(t));
        self.last = Some(now);
        // speed: counts over the gap since the last report, smoothed; a pause starts again
        match gap {
            Some(g) if g < Duration::from_millis(150) => {
                let r = counts.unsigned_abs() as f32 / g.as_secs_f32().max(0.008);
                self.rate += (r - self.rate) * 0.35;
                self.peak = self.peak.max(self.rate);
            }
            _ => {
                self.rate = 0.0;
                self.peak = 0.0;
                // a settled part-turn is gone (the snap may not have been drawn yet)
                if gap.is_some_and(|g| g >= SNAP_DELAY) {
                    self.residual = 0.0;
                }
            }
        }
        let (per_row, _, _) = self.model.params();
        let per_item = if covers { 2.0 * per_row } else { per_row };
        let delta = counts as f32 * gain(self.rate) / per_item;
        if self.model.continuous() {
            self.residual += delta;
            let steps = self.residual.round();
            self.residual -= steps;
            steps as i32
        } else {
            if delta != 0.0 && self.counts != 0.0 && delta.signum() != self.counts.signum() {
                self.counts = 0.0;
            }
            self.counts += delta;
            let steps = self.counts.trunc();
            self.counts -= steps;
            steps as i32
        }
    }

    /// Stock: only the speed, for the lab's read-out.
    fn track_speed(&mut self, counts: i32, now: Duration) {
        let gap = self.last.map(|t| now.saturating_sub(t));
        self.last = Some(now);
        self.peak = if gap.is_some_and(|g| g < Duration::from_millis(150)) { self.peak } else { 0.0 };
        match gap {
            Some(g) if g < Duration::from_millis(150) => {
                let r = counts.unsigned_abs() as f32 / g.as_secs_f32().max(0.008);
                self.rate += (r - self.rate) * 0.35;
            }
            _ => self.rate = 0.0,
        }
        self.peak = self.peak.max(self.rate);
    }

    /// The wheel's smoothed speed (counts/s) at `now`, the peak of the current spin, and the new
    /// models' gain at that speed: for the lab's read-out.
    pub fn speed(&self, now: Duration) -> (f32, f32, f32) {
        let live = self.last.is_some_and(|t| now.saturating_sub(t) < Duration::from_millis(150));
        let rate = if live { self.rate } else { 0.0 };
        let g = if self.model == Model::Stock { 1.0 } else { gain(rate) };
        (rate, self.peak, g)
    }

    /// The list could move only `moved` of the `steps` [`Motion::turn`] asked for; `first` and
    /// `last` say whether the cursor is now at either end.
    pub fn unspent(&mut self, steps: i32, moved: i32, first: bool, last: bool) {
        if !self.model.continuous() {
            if steps != moved {
                self.counts = 0.0;
            }
            return;
        }
        self.residual += (steps - moved) as f32;
        let lo = if first { -OVERPULL } else { -0.5 };
        let hi = if last { OVERPULL } else { 0.5 };
        self.residual = self.residual.clamp(lo, hi);
    }

    /// Where the list should be drawn for a cursor at `cursor`, in rows.
    pub fn target(&self, cursor: f32) -> f32 {
        match self.model.params().1 {
            Show::Steps => cursor,
            Show::Linear => cursor + self.residual,
            Show::Magnetic(k) => cursor + magnetic(self.residual, k),
        }
    }

    /// Something still moves without input: a spring in motion or a part-turn to settle.
    pub fn busy(&self) -> bool {
        self.velocity.abs() > 0.01 || self.residual.abs() > 0.002
    }

    /// Move `pos` towards `cursor` (plus the part-turn) over `dt` seconds at `now`.
    pub fn animate(&mut self, pos: &mut f32, cursor: f32, dt: f32, now: Duration) {
        if self.residual != 0.0 && self.last.is_none_or(|t| now.saturating_sub(t) >= SNAP_DELAY) {
            self.residual = 0.0;
        }
        let target = self.target(cursor);
        match self.model.params().2 {
            Ease::Exp(tau) => {
                let k = 1.0 - (-dt / tau).exp();
                *pos += (target - *pos) * k;
                self.velocity = 0.0;
            }
            Ease::Spring { omega, zeta } => {
                // semi-implicit Euler in small steps: the BM5 draws a frame every 30-50 ms
                let n = (dt / 0.002).ceil().max(1.0) as usize;
                let h = dt / n as f32;
                for _ in 0..n {
                    let a = omega * omega * (target - *pos) - 2.0 * zeta * omega * self.velocity;
                    self.velocity += a * h;
                    *pos += self.velocity * h;
                }
                if (*pos - target).abs() <= 0.002 && self.velocity.abs() < 0.05 {
                    self.velocity = 0.0;
                }
            }
        }
        if (*pos - target).abs() <= 0.002 && self.velocity == 0.0 {
            *pos = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn follow_moves_the_cursor_at_half_a_row_and_shows_the_rest() {
        let mut m = Motion::new(Model::Follow);
        assert_eq!(m.turn(3, ms(0), 0.0, 105, false), 0);
        assert!((m.target(0.0) - 3.0 / 7.0).abs() < 1e-5);
        assert_eq!(m.turn(1, ms(100), 0.0, 105, false), 1); // 4/7 rounds to the next row
        assert!((m.target(1.0) - (1.0 - 3.0 / 7.0)).abs() < 1e-5);
    }

    #[test]
    fn follow_settles_after_the_wheel_stops() {
        let mut m = Motion::new(Model::Follow);
        m.turn(2, ms(0), 0.0, 105, false);
        let mut pos = 0.0;
        for t in (16..400).step_by(16) {
            m.animate(&mut pos, 0.0, 0.016, ms(t));
        }
        assert_eq!(pos, 0.0);
        assert!(!m.busy());
    }

    #[test]
    fn the_ends_hold_a_short_overpull() {
        let mut m = Motion::new(Model::Follow);
        let steps = m.turn(-20, ms(0), 0.0, 105, false);
        m.unspent(steps, 0, true, false);
        assert!((m.target(0.0) + OVERPULL).abs() < 1e-5);
    }

    #[test]
    fn magnetic_is_continuous_between_rows() {
        let k = 0.85;
        assert!((magnetic(0.5, k) - 0.5).abs() < 1e-5);
        assert!((magnetic(-0.5, k) + 0.5).abs() < 1e-5);
        assert!(magnetic(0.1, k) < 0.1 * 0.5);
    }

    #[test]
    fn light_steps_are_4_counts_a_row() {
        let mut m = Motion::new(Model::LightSteps);
        let rows: i32 = (0..8).map(|i| m.turn(1, ms(i * 100), 0.0, 105, false)).sum();
        assert_eq!(rows, 2);
    }

    #[test]
    fn the_spring_lands_on_the_row() {
        let mut m = Motion::new(Model::SpringSteps);
        let mut pos = 0.0;
        let mut peak: f32 = 0.0;
        for t in 0..60 {
            m.animate(&mut pos, 1.0, 0.033, ms(t * 33));
            peak = peak.max(pos);
        }
        assert_eq!(pos, 1.0);
        assert!(peak > 1.02, "a little overshoot: {peak}");
    }

    #[test]
    fn stock_is_the_menu_wheel() {
        let mut m = Motion::default();
        let rows: i32 = (0..7).map(|i| m.turn(1, ms(i * 200), 0.0, 105, false)).sum();
        assert_eq!(rows, 1);
    }
}
