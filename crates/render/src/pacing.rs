//! When to put the next frame on screen.
//!
//! The panel refreshes at 60 Hz, but scenes arrive at the panel's report rate (one every 8 ms
//! while the pointer moves). Presenting faster than the refresh shows nothing new and costs the
//! C7 a full redraw each time. [`Pacer`] spaces presents at least one refresh apart, and lets the
//! first frame after a pause go at once, so a single input is never delayed.
//!
//! The render loop asks [`Pacer::due`] before drawing; until then newer scenes replace older
//! ones. Scenes that arrive in between are where a later change could blend two renders into
//! one refresh for smoother motion: the loop would draw them instead of skipping them.

use std::time::{Duration, Instant};

/// The BM5 panel's refresh: 63.5 MHz pixel clock, 1328 x 798 total.
pub const PANEL_REFRESH: Duration = Duration::from_nanos(16_689_000);

pub struct Pacer {
    interval: Duration,
    last: Option<Instant>,
}

impl Pacer {
    /// Presents at least `interval` apart; `Duration::ZERO` presents every scene.
    pub fn new(interval: Duration) -> Pacer {
        Pacer { interval, last: None }
    }

    /// From `NEOMASTER_MAX_FPS` (0 = no limit), else one panel refresh.
    pub fn from_env() -> Pacer {
        let interval = match std::env::var("NEOMASTER_MAX_FPS").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(fps) if fps > 0.0 => Duration::from_secs_f64(1.0 / fps),
            Some(_) => Duration::ZERO,
            None => PANEL_REFRESH,
        };
        Pacer::new(interval)
    }

    /// When the next present may start: `None` if it may start now.
    pub fn due(&self, now: Instant) -> Option<Instant> {
        let next = self.last? + self.interval;
        (next > now).then_some(next)
    }

    /// A present started at `at`.
    pub fn presented(&mut self, at: Instant) {
        self.last = Some(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_presents_but_never_delays_the_first() {
        let t0 = Instant::now();
        let mut p = Pacer::new(PANEL_REFRESH);
        assert_eq!(p.due(t0), None);
        p.presented(t0);
        assert_eq!(p.due(t0 + Duration::from_millis(8)), Some(t0 + PANEL_REFRESH));
        assert_eq!(p.due(t0 + Duration::from_millis(20)), None);
    }

    #[test]
    fn zero_interval_never_waits() {
        let t0 = Instant::now();
        let mut p = Pacer::new(Duration::ZERO);
        p.presented(t0);
        assert_eq!(p.due(t0), None);
    }
}
