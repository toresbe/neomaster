//! Pointer clicks against the stock BM5 (2 Dec 2026 panel capture, C10): one click for each
//! zone the pointer crosses, in both directions, and none while it stays inside a zone.

use std::time::Duration;

use bs5_panel::Input;
use ui::{Effect, Library, Ui};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Sweep the pointer over `points`, one report every 30 ms (the stock A/Z pace), from `t0`.
/// Returns the clicks and the zone changes seen.
fn sweep(ui: &mut Ui, points: impl Iterator<Item = u8>, t0: u64) -> (usize, usize) {
    let (mut clicks, mut changes) = (0, 0);
    let mut zone = ui.zone().name;
    for (i, p) in points.enumerate() {
        let fx = ui.input(Input::Pointer(p), ms(t0 + 30 * i as u64));
        clicks += fx.iter().filter(|e| matches!(e, Effect::Click)).count();
        if ui.zone().name != zone {
            changes += 1;
            zone = ui.zone().name;
        }
    }
    (clicks, changes)
}

#[test]
fn one_click_per_zone_crossing_both_ways() {
    let mut ui = Ui::new(Library::generate()).browsing();
    ui.input(Input::Pointer(0), ms(0));
    let (up_clicks, up_changes) = sweep(&mut ui, 1..=127, 100);
    assert!(up_changes >= 6, "the sweep crosses every N.MUSIC zone: {up_changes}");
    assert_eq!(up_clicks, up_changes);
    let (down_clicks, down_changes) = sweep(&mut ui, (0..127).rev(), 10_000);
    assert_eq!(down_changes, up_changes);
    assert_eq!(down_clicks, down_changes);
}

#[test]
fn no_click_inside_a_zone() {
    let mut ui = Ui::new(Library::generate()).browsing();
    ui.input(Input::Pointer(76), ms(0));
    let zone = ui.zone().name;
    for (i, p) in [75, 76, 77, 76, 75].into_iter().enumerate() {
        assert_eq!(ui.input(Input::Pointer(p), ms(100 + 30 * i as u64)), vec![], "{p}");
        assert_eq!(ui.zone().name, zone);
    }
}
