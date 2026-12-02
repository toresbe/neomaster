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

/// Least time [`Deadline`] leaves to draw a frame and get it to the X server before vblank.
const BUDGET_MIN: Duration = Duration::from_micros(2_000);
/// Most: past this a frame may as well start as soon as the previous one is on screen.
const BUDGET_MAX: Duration = Duration::from_micros(12_000);
/// Until enough frames have been timed since the last pause: the first frames of a movement
/// tend to redraw more than the ones before the pause did.
const BUDGET_START: Duration = Duration::from_micros(8_000);
/// Frame times kept: a second's worth.
const COSTS: usize = 60;
/// Frame times needed before they alone set the budget.
const COSTS_MIN: usize = 10;
/// Safety margin on top of the frame times: a missed vblank adds to it, each frame that makes
/// its vblank takes a little back. Up/down = 100 settles where about 1 frame in 100 misses.
const MARGIN_START: Duration = Duration::from_micros(1_500);
const MARGIN_MIN: Duration = Duration::from_micros(1_000);
const MARGIN_MAX: Duration = Duration::from_micros(6_000);
const MARGIN_UP: Duration = Duration::from_micros(1_000);
const MARGIN_DOWN: Duration = Duration::from_micros(10);
/// Plan from the last vblank only while it is this many refreshes old (frames keep coming).
const FRESH_REFRESHES: u32 = 4;

/// When to start drawing a page-flipped frame: as late as possible before the vblank that will
/// show it, so it shows the newest scene.
///
/// With page flipping a frame goes on screen at the first vblank after the server flips to it.
/// Drawing as soon as the previous frame is on screen (just after a vblank) means the frame then
/// waits most of a refresh, and shows a scene that old. [`Deadline`] instead starts each frame a
/// *budget* before the next vblank: what recent frames took (90th percentile, from starting to
/// draw until the server had programmed the flip, [`Deadline::drawn`]) plus a margin. A frame
/// that misses its vblank (the server reports a later msc) widens the margin; frames that make
/// it narrow it slowly.
///
/// Vblank times come from PresentCompleteNotify (ust/msc). After a pause there is no recent
/// vblank to plan from, and the first frame starts at once (it shows at the next vblank anyway).
pub struct Deadline {
    first: Option<(Instant, u64)>,
    last: Option<(Instant, u64)>,
    costs: std::collections::VecDeque<Duration>,
    margin: Duration,
    /// The msc the frame being drawn aims at, if it waited for its start.
    target: Option<u64>,
}

impl Default for Deadline {
    fn default() -> Self {
        Self::new()
    }
}

impl Deadline {
    pub fn new() -> Deadline {
        Deadline { first: None, last: None, costs: Default::default(), margin: MARGIN_START, target: None }
    }

    /// How long before its vblank a frame starts.
    pub fn budget(&self) -> Duration {
        if self.costs.is_empty() {
            return BUDGET_START;
        }
        // The 90th percentile of recent frames; the margin covers the rest.
        let mut c: Vec<Duration> = self.costs.iter().copied().collect();
        c.sort_unstable();
        let need = c[c.len() * 9 / 10];
        let floor = if c.len() < COSTS_MIN { BUDGET_START } else { BUDGET_MIN };
        (need + self.margin).clamp(floor, BUDGET_MAX)
    }

    /// The refresh period, measured from the vblanks seen so far once they span a second.
    pub fn period(&self) -> Duration {
        match (self.first, self.last) {
            (Some((t0, m0)), Some((t1, m1))) if m1 >= m0 + 60 => (t1 - t0) / (m1 - m0) as u32,
            _ => PANEL_REFRESH,
        }
    }

    /// When to start the next frame; `None` to start now. Call when a scene is ready and the
    /// previous frame is on screen.
    pub fn plan(&mut self, now: Instant) -> Option<Instant> {
        self.target = None;
        let (v, msc) = self.last?;
        let p = self.period();
        let since = now.saturating_duration_since(v);
        if since > p * FRESH_REFRESHES {
            // A pause: what frames cost before it says little about the next movement.
            self.costs.clear();
            return None;
        }
        let k = (since.as_nanos() / p.as_nanos()) as u32 + 1;
        let start = (v + p * k).checked_sub(self.budget())?;
        if start <= now {
            return None;
        }
        self.target = Some(msc + k as u64);
        Some(start)
    }

    /// A frame took `cost` from starting to draw until the server had programmed its flip.
    pub fn drawn(&mut self, cost: Duration) {
        if self.costs.len() == COSTS {
            self.costs.pop_front();
        }
        self.costs.push_back(cost);
    }

    /// A frame went on screen at vblank `msc`, at `at`. Returns whether it missed the vblank it
    /// was planned for (`None` if it was not planned).
    pub fn shown(&mut self, msc: u64, at: Instant) -> Option<bool> {
        match self.first {
            // A restarted msc count (or a clock step) starts the period estimate over.
            Some((t0, m0)) if msc > m0 && at > t0 => {}
            _ => self.first = Some((at, msc)),
        }
        self.last = Some((at, msc));
        let target = self.target.take()?;
        let missed = msc > target;
        self.margin = if missed {
            (self.margin + MARGIN_UP).min(MARGIN_MAX)
        } else {
            self.margin.saturating_sub(MARGIN_DOWN).max(MARGIN_MIN)
        };
        Some(missed)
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

    #[test]
    fn deadline_starts_a_budget_before_the_next_vblank() {
        let t0 = Instant::now();
        let mut d = Deadline::new();
        // Nothing seen yet: start at once.
        assert_eq!(d.plan(t0), None);
        d.shown(100, t0);
        let now = t0 + Duration::from_millis(2);
        assert_eq!(d.plan(now), Some(t0 + PANEL_REFRESH - BUDGET_START));
        // A few fast frames don't lower it yet.
        d.drawn(Duration::from_millis(2));
        assert_eq!(d.budget(), BUDGET_START);
        // Frames took 3 ms (an outlier of 9 ms is ignored): budget 3 ms plus the margin, once
        // there are enough of them.
        for ms in [2, 3, 3, 3, 3, 2, 3, 3, 3, 3, 3, 9] {
            d.drawn(Duration::from_millis(ms));
        }
        assert_eq!(d.budget(), Duration::from_millis(3) + MARGIN_START);
        // Made it: the margin shrinks a little.
        assert_eq!(d.shown(101, t0 + PANEL_REFRESH), Some(false));
        assert_eq!(d.budget(), Duration::from_millis(3) + MARGIN_START - MARGIN_DOWN);
        // Missed (shown a vblank late): it grows.
        d.plan(t0 + PANEL_REFRESH + Duration::from_millis(2));
        assert_eq!(d.shown(103, t0 + PANEL_REFRESH * 3), Some(true));
        assert_eq!(d.budget(), Duration::from_millis(3) + MARGIN_START - MARGIN_DOWN + MARGIN_UP);
    }

    #[test]
    fn deadline_starts_at_once_when_late_or_after_a_pause() {
        let t0 = Instant::now();
        let mut d = Deadline::new();
        d.shown(1, t0);
        // Already past this vblank's start time.
        assert_eq!(d.plan(t0 + PANEL_REFRESH - Duration::from_millis(1)), None);
        assert_eq!(d.shown(2, t0 + PANEL_REFRESH), None, "unplanned frames leave the margin alone");
        assert_eq!(d.margin, MARGIN_START);
        // Long after the last vblank: start at once, and forget what frames cost before.
        for _ in 0..20 {
            d.drawn(Duration::from_millis(2));
        }
        assert!(d.budget() < BUDGET_START);
        assert_eq!(d.plan(t0 + Duration::from_secs(1)), None);
        assert_eq!(d.budget(), BUDGET_START);
    }

    #[test]
    fn deadline_measures_the_period() {
        let t0 = Instant::now();
        let p = Duration::from_micros(16_700);
        let mut d = Deadline::new();
        d.shown(10, t0);
        d.shown(130, t0 + p * 120);
        assert_eq!(d.period(), p);
        // Next vblank after a frame 3 ms past the last one.
        let last = t0 + p * 120;
        assert_eq!(d.plan(last + Duration::from_millis(3)), Some(last + p - BUDGET_START));
    }
}
