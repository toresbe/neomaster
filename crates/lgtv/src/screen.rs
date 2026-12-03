//! The policy for borrowing the TV as N.MUSIC's now-playing screen, sans-IO: what to do when
//! N.MUSIC starts and stops, given what the TV reported.
//!
//! * Showing: a TV that is off (unreachable, or in quick-start "Active Standby") is woken; the
//!   app in front is remembered unless it is ours.
//! * Hiding: only if our app is still in front. Someone who switched to something else on the
//!   TV meanwhile keeps it. A TV we woke goes back to standby; one that was on goes back to
//!   the app that was in front, or just closes ours.

/// What the TV said when it was asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observed {
    /// SSAP answered at all.
    pub reachable: bool,
    /// `getPowerState`'s state ("Active", "Active Standby", "Screen Off", ...).
    pub power: Option<String>,
    /// `getForegroundAppInfo`'s app id.
    pub foreground: Option<String>,
}

impl Observed {
    /// The picture is up (or the screen is merely blanked, which a launch undoes).
    pub fn on(&self) -> bool {
        self.reachable && matches!(self.power.as_deref(), None | Some("Active") | Some("Screen Off"))
    }
}

/// What showing did, for hiding later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    /// The TV was off and we woke it.
    pub woke: bool,
    /// The app in front before ours (not ours).
    pub previous: Option<String>,
}

/// Before showing: wake the TV? And what to remember.
pub fn show(before: &Observed, our_app: &str) -> Shown {
    let woke = !before.on();
    let previous = if woke { None } else { before.foreground.clone().filter(|a| a != our_app) };
    Shown { woke, previous }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hide {
    /// Our app is not in front (or the TV is off already): leave the TV alone.
    LeaveAlone,
    TurnOff,
    /// Bring this app back to the front.
    Launch(String),
    /// Close our app; the TV shows whatever was under it.
    Close,
}

pub fn hide(shown: &Shown, now: &Observed, our_app: &str) -> Hide {
    if !now.on() || now.foreground.as_deref() != Some(our_app) {
        return Hide::LeaveAlone;
    }
    match (&shown.woke, &shown.previous) {
        (true, _) => Hide::TurnOff,
        (false, Some(p)) => Hide::Launch(p.clone()),
        (false, None) => Hide::Close,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "no.toresbe.neomaster.nowplaying";

    fn obs(power: &str, fg: &str) -> Observed {
        Observed { reachable: true, power: Some(power.into()), foreground: Some(fg.into()) }
    }

    #[test]
    fn off_tv_is_woken_and_turned_off_again() {
        let s = show(&Observed::default(), APP);
        assert_eq!(s, Shown { woke: true, previous: None });
        assert_eq!(hide(&s, &obs("Active", APP), APP), Hide::TurnOff);
        let s = show(&obs("Active Standby", "com.webos.app.home"), APP);
        assert!(s.woke && s.previous.is_none());
    }

    #[test]
    fn on_tv_goes_back_to_what_it_showed() {
        let s = show(&obs("Active", "com.webos.app.hdmi2"), APP);
        assert_eq!(s, Shown { woke: false, previous: Some("com.webos.app.hdmi2".into()) });
        assert_eq!(hide(&s, &obs("Active", APP), APP), Hide::Launch("com.webos.app.hdmi2".into()));
        // already ours (N.MUSIC selected twice): nothing to go back to
        let s = show(&obs("Active", APP), APP);
        assert_eq!(hide(&s, &obs("Active", APP), APP), Hide::Close);
    }

    #[test]
    fn someone_elses_choice_wins() {
        let s = show(&Observed::default(), APP);
        assert_eq!(hide(&s, &obs("Active", "netflix"), APP), Hide::LeaveAlone);
        assert_eq!(hide(&s, &Observed::default(), APP), Hide::LeaveAlone);
        assert_eq!(hide(&s, &obs("Active Standby", APP), APP), Hide::LeaveAlone);
    }
}
