//! Channel numbers and Beo4 keys to presets, sans-IO.

use std::time::Duration;

use log::{debug, info};

use crate::presets::{Preset, Presets};

/// How long Beo4 digit entry stays open after the last digit. The stock BM5 commits the number
/// this long after the last digit, a single digit included, whether or not a longer favourite
/// could follow, and each digit restarts the wait (2 Dec 2026 stock run, C6: a 1.04 s gap
/// combined two digits, a 2.35 s gap split them).
pub const DIGIT_TIMEOUT: Duration = Duration::from_millis(2000);

// Beo4 codes (pc2::beo4); repeated so this crate does not depend on the PC2 crate.
const DIGIT_9: u8 = 0x09;
const ARROW_UP: u8 = 0x1e;
const ARROW_DOWN: u8 = 0x1f;

/// Play this preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tune {
    pub preset: Preset,
}

/// Tracks the playing preset and Beo4 digit entry. Feed it what arrives with `now`; each call
/// returns the preset to play, if any.
#[derive(Debug, Default)]
pub struct Tuner {
    presets: Presets,
    /// The number playing (0: none).
    current: u8,
    /// Digits typed so far and when the entry times out.
    entry: Option<(u8, Duration)>,
    /// `last` changed since [`Tuner::take_dirty`].
    dirty: bool,
}

impl Tuner {
    pub fn new(presets: Presets) -> Self {
        Tuner { presets, current: 0, entry: None, dirty: false }
    }

    pub fn presets(&self) -> &Presets {
        &self.presets
    }

    /// Change the list (an edit from the panel or a resolved URI). The playing number stays.
    pub fn presets_mut(&mut self) -> &mut Presets {
        self.dirty = true;
        &mut self.presets
    }

    /// The preset playing, if it is one.
    pub fn current(&self) -> Option<&Preset> {
        self.presets.get(self.current)
    }

    /// True once after the list or the last-played number changed: time to save.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    fn tune(&mut self, number: u8) -> Option<Tune> {
        let Some(p) = self.presets.get(number).cloned() else {
            info!("N.RADIO: no preset {number}");
            return None;
        };
        if number == self.current {
            debug!("N.RADIO: preset {number} again");
        } else {
            info!("N.RADIO: preset {number}, {}", p.label());
        }
        self.current = number;
        if self.presets.last != number {
            self.presets.last = number;
            self.dirty = true;
        }
        Some(Tune { preset: p })
    }

    /// A channel number from a link room (SOURCE_CONNECT, GOTO_SOURCE) or the panel.
    pub fn channel(&mut self, number: u8) -> Option<Tune> {
        self.entry = None;
        self.tune(number)
    }

    /// N.RADIO was picked without a number: the last preset, else the first one.
    pub fn resume(&mut self) -> Option<Tune> {
        self.entry = None;
        let n = match self.presets.get(self.presets.last) {
            Some(p) => p.number,
            None => self.presets.iter().next()?.number,
        };
        self.tune(n)
    }

    /// N.RADIO stopped.
    pub fn stopped(&mut self) {
        self.current = 0;
        self.entry = None;
    }

    /// A Beo4 key while N.RADIO plays (from the local IR eye or a link room's SOURCE_CONTROL).
    /// Digits pick a preset (two digits for 10-99), ▲ ▼ step through them. Other keys: `None`.
    pub fn key(&mut self, code: u8, now: Duration) -> Option<Tune> {
        match code {
            0..=DIGIT_9 => {
                // Up to two digits (favourites go to 99); a third starts a new number.
                let typed = match self.entry.take() {
                    Some((d, due)) if now < due && d < 10 => d * 10 + code,
                    _ => code,
                };
                debug!("N.RADIO: digits {typed}, waiting for more");
                self.entry = Some((typed, now + DIGIT_TIMEOUT));
                None
            }
            ARROW_UP | ARROW_DOWN => {
                self.entry = None;
                let step = if code == ARROW_UP { 1 } else { -1 };
                let n = self.presets.step(self.current, step)?.number;
                self.tune(n)
            }
            _ => None,
        }
    }

    /// When [`Tuner::tick`] needs calling: digits waiting to be committed. A number with no
    /// favourite behind it is then ignored, as the stock BM5 does.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.entry.map(|(_, due)| due)
    }

    pub fn tick(&mut self, now: Duration) -> Option<Tune> {
        match self.entry {
            Some((d, due)) if now >= due => {
                self.entry = None;
                self.tune(d)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn tuner() -> Tuner {
        let mut p = Presets::default();
        for (n, name) in [(1, "NRK P1"), (2, "P2"), (8, "Deutschlandfunk"), (12, "Radio Paradise")] {
            p.set(Preset::new(n, name, format!("library://radio/{n}")));
        }
        Tuner::new(p)
    }

    fn num(t: Option<Tune>) -> Option<u8> {
        t.map(|t| t.preset.number)
    }

    #[test]
    fn link_channel_plays_that_preset() {
        let mut t = tuner();
        // this morning's wake-up timer: SOURCE_CONNECT channel 8
        assert_eq!(t.channel(8).unwrap().preset.name, "Deutschlandfunk");
        assert_eq!(t.current().unwrap().number, 8);
        assert!(t.take_dirty(), "last changed");
        assert!(!t.take_dirty());
        assert!(t.channel(9).is_none(), "no preset 9");
        assert_eq!(t.current().unwrap().number, 8, "a missing preset keeps the station");
    }

    #[test]
    fn a_single_digit_waits_the_full_timeout() {
        let mut t = tuner();
        assert_eq!(t.key(8, MS(0)), None, "no 80-89, but stock waits all the same");
        assert_eq!(t.tick(MS(1999)), None);
        assert_eq!(num(t.tick(DIGIT_TIMEOUT)), Some(8));
        assert_eq!(t.next_deadline(), None);
    }

    #[test]
    fn two_digits_commit_after_the_last_one() {
        let mut t = tuner();
        assert_eq!(t.key(1, MS(0)), None);
        assert_eq!(t.next_deadline(), Some(DIGIT_TIMEOUT));
        // the stock run's combined case: 1.04 s between the digits
        assert_eq!(t.key(2, MS(1040)), None, "two digits still wait");
        assert_eq!(t.next_deadline(), Some(MS(1040) + DIGIT_TIMEOUT), "each digit restarts the wait");
        assert_eq!(t.tick(MS(2500)), None);
        assert_eq!(num(t.tick(MS(3040))), Some(12));
    }

    #[test]
    fn a_gap_longer_than_the_timeout_splits_the_digits() {
        let mut t = tuner();
        // the stock run's split case: 2.35 s between 1 and 2
        assert_eq!(t.key(1, MS(0)), None);
        assert_eq!(num(t.tick(DIGIT_TIMEOUT)), Some(1));
        assert_eq!(t.key(2, MS(2350)), None);
        assert_eq!(num(t.tick(MS(2350) + DIGIT_TIMEOUT)), Some(2));
    }

    #[test]
    fn an_empty_slot_is_ignored() {
        let mut t = tuner();
        t.channel(8);
        assert_eq!(t.key(4, MS(0)), None);
        assert_eq!(t.tick(DIGIT_TIMEOUT), None, "no favourite 4");
        assert_eq!(t.next_deadline(), None);
        assert_eq!(t.current().unwrap().number, 8, "the station plays on");
        // 1 then 3 = 13: empty too, even though 1 alone is a favourite
        t.key(1, MS(5000));
        t.key(3, MS(5500));
        assert_eq!(t.tick(MS(7500)), None);
        assert_eq!(t.current().unwrap().number, 8);
    }

    #[test]
    fn a_third_digit_starts_a_new_number() {
        let mut t = tuner();
        t.key(1, MS(0));
        t.key(2, MS(100));
        t.key(8, MS(200));
        assert_eq!(num(t.tick(MS(2200))), Some(8));
    }

    #[test]
    fn an_arrow_cancels_digit_entry() {
        let mut t = tuner();
        t.channel(8);
        t.key(1, MS(0));
        assert_eq!(num(t.key(ARROW_UP, MS(500))), Some(12));
        assert_eq!(t.next_deadline(), None);
    }

    #[test]
    fn arrows_step_and_wrap() {
        let mut t = tuner();
        t.channel(8);
        assert_eq!(num(t.key(ARROW_UP, MS(0))), Some(12));
        assert_eq!(num(t.key(ARROW_UP, MS(0))), Some(1));
        assert_eq!(num(t.key(ARROW_DOWN, MS(0))), Some(12));
        assert_eq!(t.key(0x35, MS(0)), None, "GO is not ours");
    }

    #[test]
    fn resume_plays_the_last_preset_or_the_first() {
        let mut t = tuner();
        assert_eq!(num(t.resume()), Some(1));
        t.channel(12);
        t.stopped();
        assert!(t.current().is_none());
        assert_eq!(num(t.resume()), Some(12));
        assert!(Tuner::new(Presets::default()).resume().is_none());
    }
}
