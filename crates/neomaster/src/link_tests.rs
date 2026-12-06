//! The Masterlink loop end to end, without a device: the PC2 state machine (framing, assembly,
//! pacing), [`Link`] and the state machines, against a [`SimPc2`] that answers like the real one.
//! The capture replays feed the captured incoming telegrams in as USB packets (9 bytes at a time,
//! as the PC2 sends them) and compare the telegrams that reach the USB OUT endpoint with what B&O's
//! software sent.

use std::time::Duration;

use masterlink::protocol::clock::LocalTime;
use masterlink::protocol::node;
use masterlink::{BusState, LinkRole, LocalSource, LockMode, Telegram, TrackInfo};
use pc2::beo4;

use super::*;
use crate::sim_pc2::SimPc2;

/// One row of a captured conversation (as in `crates/masterlink/tests/common`).
pub struct Row {
    pub t: f64,
    pub out: bool,
    pub bytes: &'static [u8],
}

mod sc_vectors {
    use super::Row;
    include!("../../masterlink/tests/vectors/source_center_live.rs");
}
mod am_vectors {
    use super::Row;
    include!("../../masterlink/tests/vectors/audio_master_capture.rs");
}

type Bytes = Vec<u8>;

fn clock_2018() -> LocalTime {
    LocalTime { hour: 14, minute: 42, second: 28, day: 25, month: 12, year: 2018 }
}

struct Harness {
    pc2: pc2::Pc2,
    link: Link,
    sim: SimPc2,
    app: Vec<AppEffect>,
    now: Time,
    offset: f64,
}

impl Harness {
    fn new(cfg: Config) -> Harness {
        let mut h = Harness {
            pc2: pc2::Pc2::new(cfg.pc2_mode(), 0),
            link: Link::new(cfg),
            sim: SimPc2::new(),
            app: vec![],
            now: Time::ZERO,
            offset: 0.0,
        };
        // What the actor and the core do on connect
        h.pc2.init(h.now);
        let out = h.link.start(h.now);
        h.apply(out);
        h.pump();
        h
    }

    fn link_source() -> Harness {
        Harness::new(Config { clock: clock_2018, ..Config::new(LinkRole::SourceCenter) })
    }

    fn audio_master() -> Harness {
        Harness::new(Config { clock: clock_2018, ..Config::new(LinkRole::AudioMaster) })
    }

    fn apply(&mut self, out: Outputs) {
        for cmd in out.pc2 {
            match cmd {
                Pc2Cmd::Message(m) => self.pc2.send(m, self.now),
                Pc2Cmd::Telegram(t) => self.pc2.send_telegram(&t, self.now).expect("the PC2 would accept it"),
                Pc2Cmd::Restart(_) => unreachable!("the link glue never restarts the PC2"),
            }
        }
        self.app.extend(out.app);
    }

    /// Move packets both ways until nothing moves.
    fn pump(&mut self) {
        loop {
            let mut moved = false;
            while let Some(p) = self.pc2.poll_transmit() {
                self.sim.on_out(&p);
                moved = true;
            }
            while let Some(p) = self.sim.poll_in() {
                moved = true;
                for ev in self.pc2.on_usb_packet(&p, self.now) {
                    let out = self.link.pc2_event(ev, self.now);
                    self.apply(out);
                }
            }
            if !moved {
                return;
            }
        }
    }

    fn at(&mut self, t: f64) {
        let now = Duration::from_secs_f64(t + self.offset);
        if now > self.now {
            self.now = now;
        }
        self.pc2.tick(self.now);
        let out = self.link.tick(self.now);
        self.apply(out);
        self.pump();
    }

    fn incoming(&mut self, mlgw: &[u8]) {
        let t = Telegram::decode(mlgw).expect("valid telegram");
        self.sim.telegram(&t.encode());
        self.pump();
    }

    fn ir(&mut self, kind: u8, code: u8) {
        self.sim.ir(kind, code);
        self.pump();
    }

    fn act(&mut self, f: impl FnOnce(&mut Link, Time) -> Outputs) {
        let out = f(&mut self.link, self.now);
        self.apply(out);
        self.pump();
    }

    fn clear(&mut self) {
        self.sim.received.clear();
        self.app.clear();
    }

    /// Telegrams sent since the last clear, without the INFO track telegrams (the capture
    /// vectors were cut without them) and in the MLGW form (no checksum / EOT) if `mlgw`.
    fn sent(&self, mlgw: bool) -> Vec<Bytes> {
        self.sim
            .telegrams()
            .into_iter()
            .filter(|t| t[3] != masterlink::protocol::telegram_type::INFO)
            .map(|t| if mlgw { t[..t.len() - 2].to_vec() } else { t })
            .collect()
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x} ")).collect()
}

/// "" when both hold the same telegrams, in any order.
fn diff(expected: &[Bytes], got: &[Bytes]) -> String {
    let (mut e, mut g) = (expected.to_vec(), got.to_vec());
    e.sort();
    g.sort();
    let mut out = String::new();
    for x in &e {
        if let Some(i) = g.iter().position(|y| y == x) {
            g.remove(i);
        } else {
            out += &format!("\n    missing: {}", hex(x));
        }
    }
    for y in &g {
        out += &format!("\n    extra:   {}", hex(y));
    }
    out
}

type Action = (f64, Box<dyn FnMut(&mut Link, Time) -> Outputs>);

/// Feed a window, running `actions` (panel intents) at their capture times. Rows at the times in
/// `ours` are telegrams our own panel sent (the MLGW logged them like any other): they are
/// expected from us instead of fed in.
fn replay(h: &mut Harness, rows: &[Row], mut actions: Vec<Action>, ours: &[f64]) -> Vec<Bytes> {
    let mut expected = vec![];
    actions.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let mut actions = actions.into_iter().peekable();
    for row in rows {
        while actions.peek().is_some_and(|(t, _)| *t <= row.t) {
            let (t, mut f) = actions.next().unwrap();
            h.at(t);
            h.act(|l, now| f(l, now));
        }
        h.at(row.t);
        if row.out || ours.iter().any(|t| (t - row.t).abs() < 1e-6) {
            expected.push(row.bytes.to_vec());
        } else {
            h.incoming(row.bytes);
        }
    }
    for (t, mut f) in actions {
        h.at(t);
        h.act(|l, now| f(l, now));
    }
    let last = rows.last().unwrap().t;
    h.at(last + 10.0);
    expected
}

/// SOURCE_CONNECT for `src` from the audio master, as the captures carry it
fn source_connect(src: u8) -> Vec<u8> {
    vec![0xc2, 0xc1, 0x01, 0x0b, src, 0x00, 0x00, 0x6c, 0x0a, 0x01, 0x00, 0x00, 0x00, 0x00, 0x02, 0x02, 0x01, 0xff, 0x02, 0x00]
}

// ---------------------------------------------------------------- start-up

#[test]
fn startup_as_link_source() {
    let h = Harness::link_source();
    // F1, ML START with the source center default address 0x29, F6 option for configuration 7
    assert_eq!(h.sim.commands()[..3], [vec![0xf1], vec![0x80, 0x29, 0x00], vec![0xf6, 0x10, 0x80, 0x80, 0x83, 0x07, 0x00, 0x00]]);
    // the idle SOURCE_STATUS, as the BM5 announces itself (LIVE_KITCHEN_AND_STANDBY, 21.924 s)
    let idle = sc_vectors::LIVE_KITCHEN_AND_STANDBY.last().unwrap().bytes.to_vec();
    assert_eq!(h.sent(true), vec![idle]);
}

#[test]
fn startup_as_audio_master() {
    let h = Harness::audio_master();
    assert_eq!(h.sim.commands()[..3], [vec![0xf1], vec![0x80, 0x01, 0x00], vec![0xf6, 0x10, 0xc1, 0x80, 0x83, 0x05, 0x00, 0x00]]);
    // idle status, clock, LINK_INFO probe, one at a time through the pacer
    let sent = h.sent(false);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[1][7], masterlink::protocol::payload_type::PROGRAMMING_STATUS);
    assert_eq!(sent[2], [0xc0, 0xc1, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x01, 0x02, 0x00, 0x9b, 0x00]);
}

// ---------------------------------------------------------------- capture replays, link source

#[test]
fn replays_kitchen_join_and_all_standby() {
    let mut h = Harness::link_source();
    h.offset = 100.0;
    h.at(-50.0);
    h.incoming(&source_connect(0x7a));
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::NMusic)]);
    h.clear();
    let expected = replay(&mut h, sc_vectors::LIVE_KITCHEN_AND_STANDBY, vec![], &[]);
    assert_eq!(diff(&expected, &h.sent(true)), "");
    // the kitchen's GO for N.MUSIC (SOURCE_CONTROL), then the audio master's "all standby":
    // stop the player, blank the panel
    assert_eq!(
        h.app,
        vec![
            AppEffect::SourceKey { source: LocalSource::NMusic, key: beo4::GO },
            AppEffect::Stop,
            AppEffect::ClearSource,
            AppEffect::Standby
        ]
    );
    assert!(!h.link.mixer().distributing_on_ml);
}

#[test]
fn replays_kitchen_source_changes() {
    let mut h = Harness::link_source();
    h.offset = 100.0;
    h.clear();
    let expected = replay(&mut h, sc_vectors::LIVE_KITCHEN_SOURCES, vec![], &[]);
    assert_eq!(diff(&expected, &h.sent(true)), "");
    assert_eq!(
        h.app,
        vec![
            AppEffect::Play(LocalSource::NMusic),
            AppEffect::SourceKey { source: LocalSource::NMusic, key: beo4::GO },
            AppEffect::Stop, // STANDBY_0 for N.MUSIC: released, as the stock UI ...
            AppEffect::ClearSource,
            AppEffect::Standby,
            AppEffect::Play(LocalSource::NRadio), // ... then SOURCE_CONNECT for N.RADIO
            AppEffect::Stop,
            AppEffect::ClearSource,
            AppEffect::Standby,
        ]
    );
}

/// The panel picks N.MUSIC, then N.RADIO: we send the Beo4 keys to the video master at the
/// captured moments, it asks the audio master, which connects us.
#[test]
fn replays_panel_via_video_master() {
    let mut h = Harness::link_source();
    h.offset = 100.0;
    h.clear();
    let expected = replay(
        &mut h,
        sc_vectors::LIVE_PANEL,
        vec![
            (16.070, Box::new(|l: &mut Link, now| l.select_source(LocalSource::NMusic, now))),
            (28.741, Box::new(|l: &mut Link, now| l.select_source(LocalSource::NRadio, now))),
        ],
        &[16.070, 28.741],
    );
    assert_eq!(diff(&expected, &h.sent(true)), "");
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::NMusic), AppEffect::Play(LocalSource::NRadio)]);
    assert_eq!(h.link.playing(), Some(LocalSource::NRadio));
}

#[test]
fn replays_tv_handover() {
    let mut h = Harness::link_source();
    h.offset = 100.0;
    h.at(-50.0);
    h.act(|l, now| l.select_source(LocalSource::NRadio, now));
    h.incoming(&source_connect(0xa1));
    h.clear();
    let expected = replay(&mut h, sc_vectors::LIVE_TV, vec![], &[]);
    assert_eq!(diff(&expected, &h.sent(true)), "");
}

// ---------------------------------------------------------------- capture replays, audio master

/// The 2018 captures: SystemConfiguration 6, no lock traffic, N.MUSIC on CD (8d), RADIO 6f.
/// Started just before `window_start`, so the periodic clock broadcast stays out of the window.
fn am_2018(window_start: f64) -> Harness {
    let mut h = Harness::new(Config {
        system_configuration: 6,
        lock_mode: LockMode::Off,
        n_music: 0x8d,
        n_radio: 0x6f,
        clock: clock_2018,
        ..Config::new(LinkRole::AudioMaster)
    });
    h.offset = 1.0 - window_start;
    h
}

#[test]
fn replays_link_room_conversation() {
    let mut h = am_2018(137.0);
    h.clear();
    let expected = replay(&mut h, am_vectors::CONVERSATION_137_420, vec![], &[]);
    assert_eq!(diff(&expected, &h.sent(false)), "");
    let am = h.link.audio_master().unwrap();
    assert_eq!(am.state(), BusState::Distributing);
    assert_eq!(am.current_source(), 0x8d);
    assert!(h.link.mixer().distributing_on_ml);
    // rooms asked for CD (our N.MUSIC slot), then RADIO (N.RADIO), then CD again
    assert_eq!(h.app.first(), Some(&AppEffect::Play(LocalSource::NMusic)));
    assert!(h.app.contains(&AppEffect::Play(LocalSource::NRadio)));
    // ... and sent SOURCE_CONTROL keys for it (0d: 1e, 1e, 1f)
    assert!(h.app.contains(&AppEffect::SourceKey { source: LocalSource::NMusic, key: 0x1e }));
}

/// The audio master picks TV (a video master source), then goes to standby (735 s - 780 s)
#[test]
fn replays_tv_and_standby() {
    let mut h = am_2018(735.0);
    h.clear();
    let expected = replay(
        &mut h,
        am_vectors::TV_735_780,
        vec![(735.9, Box::new(|l: &mut Link, now| l.select_tv(now))), (779.7, Box::new(|l: &mut Link, now| l.standby(now)))],
        &[],
    );
    assert_eq!(diff(&expected, &h.sent(false)), "");
    assert!(!h.link.mixer().transmitting_from_ml);
    assert!(!h.link.mixer().speakers_on);
    assert_eq!(h.link.audio_master().unwrap().state(), BusState::Idle);
}

#[test]
fn replays_tv_and_standby_second_time() {
    let mut h = am_2018(1627.0);
    h.clear();
    let expected = replay(
        &mut h,
        am_vectors::TV_1627_1642,
        vec![(1627.4, Box::new(|l: &mut Link, now| l.select_tv(now))), (1641.1, Box::new(|l: &mut Link, now| l.standby(now)))],
        &[],
    );
    assert_eq!(diff(&expected, &h.sent(false)), "");
}

/// While listening to the video master's TV, a room asks for A.MEM (our N.MUSIC slot in that
/// setup): we take the bus back and play it for the room (984 s)
#[test]
fn replays_taking_bus_back_from_video_master() {
    let mut h = Harness::new(Config {
        system_configuration: 6,
        lock_mode: LockMode::Off,
        n_music: ml_source::A_MEM,
        clock: clock_2018,
        ..Config::new(LinkRole::AudioMaster)
    });
    h.offset = 1.0 - 899.0;
    h.at(899.0);
    h.act(|l, now| l.select_tv(now));
    h.incoming(&[0xc1, 0xc0, 0x01, 0x14, 0x00, 0x00, 0x00, 0x44, 0x07, 0x05, 0x02, 0x0b, 0x00, 0x02, 0x01, 0x00, 0x00]);
    assert_eq!(h.link.audio_master().unwrap().state(), BusState::ListeningToVm);
    assert!(h.link.mixer().transmitting_from_ml);
    h.clear();
    let expected = replay(&mut h, am_vectors::AMEM_FROM_TV_984_986, vec![], &[]);
    assert_eq!(diff(&expected, &h.sent(false)), "");
    assert!(!h.link.mixer().transmitting_from_ml);
    assert_eq!(h.link.audio_master().unwrap().current_source(), ml_source::A_MEM);
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::NMusic)]);
}

#[test]
fn replays_all_standby_from_link_room() {
    let mut h = am_2018(1500.0);
    h.at(1500.0);
    h.incoming(&[0xc1, 0x01, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x45, 0x07, 0x01, 0x02, 0x6f, 0x00, 0x02, 0x01, 0x00, 0x00]);
    h.at(1502.0);
    assert_eq!(h.link.audio_master().unwrap().state(), BusState::Distributing);
    assert_eq!(h.link.playing(), Some(LocalSource::NRadio));
    h.clear();
    let expected = replay(&mut h, am_vectors::STANDBY_ALL_1593_1595, vec![], &[]);
    assert_eq!(diff(&expected, &h.sent(false)), "");
    assert_eq!(h.app, vec![AppEffect::Stop, AppEffect::Standby]);
    assert!(!h.link.mixer().distributing_on_ml);
}

// ---------------------------------------------------------------- the role table

fn remote_key(key: u8) -> Bytes {
    // c0 c1 01 0a 00 47 00 20 05 02 | 00 01 ff ff <key>, as the panel sends it
    vec![0xc0, 0xc1, 0x01, 0x0a, 0x00, 0x47, 0x00, 0x20, 0x05, 0x02, 0x00, 0x01, 0xff, 0xff, key]
}

#[test]
fn link_source_volume_is_beo4_keys() {
    let mut h = Harness::link_source();
    h.act(|l, _| {
        l.rebase_volume(45);
        Outputs::default()
    });
    h.clear();
    h.act(|l, now| l.set_volume(47, now)); // a two-step change: still one key, as the stock
    assert_eq!(h.sent(true), vec![remote_key(beo4::VOL_UP)]);
    h.clear();
    h.act(|l, now| l.set_volume(46, now)); // one step down
    assert_eq!(h.sent(true), vec![remote_key(beo4::VOL_DOWN)]);
    assert!(h.sim.commands().iter().all(|c| c[0] != 0xeb), "no PC2 volume in this role");
}

#[test]
fn audio_master_volume_goes_to_the_pc2() {
    let mut h = Harness::audio_master();
    h.clear();
    h.act(|l, now| l.set_volume(40, now));
    assert_eq!(h.sim.commands(), vec![vec![0xeb, 40]]);
    // the PC2 reports it back (IN 03), and the UI hears about it
    assert_eq!(h.app, vec![AppEffect::Volume(40)]);
    assert!(h.sent(false).is_empty());
}

#[test]
fn audio_master_source_turns_speakers_on_in_bo_order() {
    let mut h = Harness::audio_master();
    h.clear();
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    assert_eq!(
        h.sim.commands(),
        vec![
            vec![0xe3, 0xa2, 0xff, 0x00, 0x00], // volume 34, loudness, bass -1 (B&O's)
            vec![0xe7, 0x00],
            vec![0xe5, 0x01, 0x00, 0x00, 0x00], // transmit locally
            vec![0xea, 0xff],
            vec![0xea, 0x81], // speakers on, then unmute
        ]
    );
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::NMusic), AppEffect::Volume(34)]);
    h.clear();
    h.act(|l, now| l.standby(now));
    assert_eq!(h.sim.commands(), vec![vec![0xea, 0x80], vec![0xea, 0x00], vec![0xe7, 0x01], vec![0xe5, 0x00, 0x00, 0x00, 0x01]]);
    assert_eq!(h.app, vec![AppEffect::Stop, AppEffect::Standby]);
}

#[test]
fn link_source_picks_by_beo4_key_and_plays_when_connected() {
    let mut h = Harness::link_source();
    h.clear();
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    assert_eq!(h.sent(true), vec![remote_key(beo4::N_MUSIC)]);
    assert!(h.app.is_empty(), "nothing plays before the master connects us");
    h.incoming(&source_connect(0x7a));
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::NMusic)]);
    // A.AUX rides on the N.MUSIC slot in this role: already on the link, so it switches now,
    // with no Beo4 key (stock, 2 Dec C14), only N.MUSIC's "nothing known" track info
    h.clear();
    h.act(|l, now| l.select_source(LocalSource::AAux, now));
    assert!(h.sent(true).is_empty(), "no key");
    assert!(h.sim.telegrams().iter().any(|t| t.windows(9).any(|w| w == b"undefined")));
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::AAux)]);
    // with the room elsewhere (released us), A.AUX sends the N.MUSIC key (stock, C15)
    h.incoming(&[0xc2, 0xc1, 0x01, 0x0a, 0x7a, 0x00, 0x00, 0x11, 0x00, 0x02]);
    h.clear();
    h.act(|l, now| l.select_source(LocalSource::AAux, now));
    assert_eq!(h.sent(true), vec![remote_key(beo4::N_MUSIC)]);
}

#[test]
fn short_standby_by_role() {
    let mut h = Harness::link_source();
    h.clear();
    h.act(|l, now| l.standby(now));
    assert_eq!(h.sent(true), vec![remote_key(beo4::STANDBY)]);
    assert_eq!(h.app, vec![AppEffect::ClearSource, AppEffect::Standby]);

    // audio master with a link room listening: speakers off, but the room keeps our source
    let mut h = Harness::audio_master();
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    h.at(10.0);
    h.incoming(&[0xc1, 0x04, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x45, 0x07, 0x01, 0x02, 0x7a, 0x00, 0x02, 0x01, 0x00, 0x00]);
    h.at(12.0); // no video master: we take the bus
    assert!(h.link.audio_master().unwrap().listeners().contains(&0x04));
    h.clear();
    h.act(|l, now| l.standby(now));
    assert!(!h.link.mixer().speakers_on);
    assert!(h.link.mixer().distributing_on_ml);
    assert_eq!(h.app, vec![AppEffect::Standby], "the player keeps going for the link room");
}

#[test]
fn long_standby_as_link_source() {
    let mut h = Harness::link_source();
    h.incoming(&source_connect(0x7a));
    h.clear();
    h.act(|l, now| l.all_standby(now));
    // as the stock BM5 (2 Dec 2026): LINK_INFO request to the audio master from node 02, then
    // the "leaving N.MUSIC" placeholders; nothing else until the audio master answers
    let sent = h.sent(true);
    assert_eq!(sent, vec![vec![0xc1, 0x02, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x0a, 0x01, 0x00]]);
    let info = h.sim.telegrams();
    assert_eq!(info.len(), 8);
    assert_eq!(&info[1][15..22], b"N.MUSIC");
    assert!(info[5].windows(9).any(|w| w == b"undefined"));
    assert!(h.sim.commands().is_empty());
    assert_eq!(h.app, vec![AppEffect::Stop]);
    // the answer: the lock (24, granted by IN 44 01), released at once, routing off, then
    // STANDBY_1 to ALL from node 02 and the stopped and idle SOURCE_STATUS
    h.clear();
    h.incoming(&[0x02, 0xc1, 0x01, 0x14, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x01, 0x01, 0x01]);
    assert_eq!(h.sim.commands(), vec![vec![0x24], vec![0xe4, 0x01], vec![0xe7, 0x01], vec![0xe5, 0x00, 0x00, 0x00, 0x01]]);
    let sent = h.sent(true);
    assert_eq!(sent[0], [0x80, 0x02, 0x01, 0x0a, 0x00, 0x00, 0x00, 0x11, 0x00, 0x01]);
    let captured: Vec<Bytes> =
        sc_vectors::LIVE_KITCHEN_AND_STANDBY.iter().filter(|r| r.out && r.t > 21.0).map(|r| r.bytes.to_vec()).collect();
    assert_eq!(sent[1..], captured[..]);
    // the stop blanks the panel and forgets the source, as a release does
    assert_eq!(h.app, vec![AppEffect::ClearSource, AppEffect::Standby]);
}

#[test]
fn long_standby_as_audio_master() {
    let mut h = Harness::audio_master();
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    h.clear();
    h.act(|l, now| l.all_standby(now));
    let cmds = h.sim.commands();
    assert_eq!(cmds.first(), Some(&vec![0xea, 0x80]), "speakers off first");
    assert!(cmds.contains(&vec![0x24]) && cmds.contains(&vec![0xe4, 0x01]), "under the bus lock");
    assert_eq!(h.sent(false)[0][..10], [0x80, 0xc1, 0x01, 0x0a, 0x00, 0x00, 0x00, 0x11, 0x00, 0x01]);
    assert_eq!(h.app, vec![AppEffect::Stop, AppEffect::Standby]);
}

// ---------------------------------------------------------------- IR from the PC2

#[test]
fn ir_acts_only_as_audio_master() {
    let mut h = Harness::link_source();
    h.clear();
    for code in [beo4::N_MUSIC, beo4::VOL_UP, beo4::STANDBY] {
        h.ir(0x01, code);
    }
    h.ir(beo4::TYPE_HELD, beo4::STANDBY);
    assert!(h.sim.received.is_empty() && h.app.is_empty(), "the room's master has its own eye");

    let mut h = Harness::audio_master();
    h.clear();
    h.ir(0x01, beo4::N_MUSIC);
    assert_eq!(h.link.playing(), Some(LocalSource::NMusic));
    assert!(h.link.mixer().speakers_on);
    h.clear();
    h.ir(0x01, beo4::VOL_UP);
    assert_eq!(h.sim.commands(), vec![vec![0xeb, 35]]);
    h.clear();
    h.ir(0x01, beo4::GO); // transport keys go to the playing source
    assert_eq!(h.app, vec![AppEffect::SourceKey { source: LocalSource::NMusic, key: beo4::GO }]);
    h.clear();
    h.ir(0x01, beo4::STANDBY);
    assert!(!h.link.mixer().speakers_on);
    assert_eq!(h.app, vec![AppEffect::Stop, AppEffect::Standby]);
    h.clear();
    h.ir(beo4::TYPE_HELD, beo4::STANDBY); // held: everything off
    assert_eq!(h.sent(false)[0][..10], [0x80, 0xc1, 0x01, 0x0a, 0x00, 0x00, 0x00, 0x11, 0x00, 0x01]);
}

#[test]
fn ir_tv_listens_to_the_video_master() {
    let mut h = Harness::audio_master();
    h.clear();
    h.ir(0x01, beo4::TV);
    // (lock) then LINK_INFO to the video master, as in the TV captures
    assert!(h.sim.commands().contains(&vec![0x24]));
    assert_eq!(h.sent(false)[0], [0xc0, 0xc1, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x01, 0x02, 0x00, 0x9b, 0x00]);
}

// ---------------------------------------------------------------- track info (PR #10)

#[test]
fn track_info_follows_the_connect_and_track_changes() {
    let mut h = Harness::link_source();
    h.clear();
    h.incoming(&source_connect(0x7a));
    let all = h.sim.telegrams();
    let info: Vec<_> = all.iter().filter(|t| t[3] == masterlink::protocol::telegram_type::INFO).collect();
    assert_eq!(info.len(), 7, "DISPLAY_DATA and six METADATA");
    let first_info = all.iter().position(|t| t[3] == masterlink::protocol::telegram_type::INFO).unwrap();
    assert!(first_info >= 3, "after the connect replies");
    assert_eq!(info[0][..8], [node::ALL_SOURCE_USERS, node::SOURCE_CENTER, 0x01, 0x2c, 0x00, 0x7a, 0x00, 0x06]);
    h.clear();
    let track = TrackInfo { title: "Loungemeister".into(), artist: "Ugress".into(), ..TrackInfo::unknown() };
    h.act(|l, now| l.track_info(track, now));
    assert_eq!(h.sim.telegrams().len(), 7);
    // not distributing: nothing goes out
    let mut h = Harness::link_source();
    h.clear();
    h.act(|l, now| l.track_info(TrackInfo::unknown(), now));
    assert!(h.sim.telegrams().is_empty());
}

// ---------------------------------------------------------------- track info (2 Dec 2026 stock run)

fn info_sets(h: &Harness) -> Vec<Vec<Bytes>> {
    let info: Vec<Bytes> = h.sim.telegrams().into_iter().filter(|t| t[3] == masterlink::protocol::telegram_type::INFO).collect();
    info.chunks(7).map(|c| c.to_vec()).collect()
}

#[test]
fn pause_resends_the_set_with_state_02() {
    let mut h = Harness::link_source();
    h.incoming(&source_connect(0x7a));
    h.clear();
    h.act(|l, now| l.set_paused(true, now));
    let sets = info_sets(&h);
    assert_eq!(sets.len(), 1, "the whole set, once");
    // METADATA byte 3 (payload offset 3, telegram offset 13): 02 paused
    assert!(sets[0][1..].iter().all(|t| t[13] == 0x02));
    h.clear();
    h.act(|l, now| l.set_paused(true, now));
    assert!(info_sets(&h).is_empty(), "no change, nothing sent");
    h.act(|l, now| l.set_paused(false, now));
    assert!(info_sets(&h)[0][1..].iter().all(|t| t[13] == 0x01));
}

#[test]
fn n_radio_station_goes_out_four_times() {
    let mut h = Harness::link_source();
    h.act(|l, now| l.radio_info(TrackInfo::radio("News", "Germany", "Deutschlandfunk"), now));
    assert!(info_sets(&h).is_empty(), "nothing while N.RADIO is not on the link");
    h.incoming(&source_connect(0xa1));
    for t in [0.5, 1.0, 1.5, 2.0, 3.0, 5.0] {
        h.at(t);
    }
    let sets = info_sets(&h);
    assert_eq!(sets.len(), 4);
    for set in &sets {
        assert_eq!(&set[0][15..22], b"N.RADIO");
        // field 1 empty, then genre, country, station name, NONE, Unknown
        assert_eq!(set[1].len(), 26);
        assert!(set[2].windows(4).any(|w| w == b"News"));
        assert!(set[3].windows(7).any(|w| w == b"Germany"));
        assert!(set[4].windows(15).any(|w| w == b"Deutschlandfunk"));
    }
    // a new station: the set again, four times
    h.clear();
    h.act(|l, now| l.radio_info(TrackInfo::radio("Classical", "Norway", "NRK Klassisk"), now));
    for i in 1..=20 {
        h.at(5.0 + i as f64 * 0.25);
    }
    assert_eq!(info_sets(&h).len(), 4);
}

#[test]
fn leaving_n_music_for_n_radio_sends_the_placeholders() {
    let mut h = Harness::link_source();
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    h.incoming(&source_connect(0x7a));
    h.clear();
    h.act(|l, now| l.select_source(LocalSource::NRadio, now));
    // the N.RADIO key, then N.MUSIC's "nothing known" set (stock, 12:09:57)
    assert_eq!(h.sent(true), vec![remote_key(beo4::PHONO)]);
    let sets = info_sets(&h);
    assert_eq!(sets.len(), 1);
    assert_eq!(&sets[0][0][15..22], b"N.MUSIC");
    assert!(sets[0][1].windows(13).any(|w| w == b"Unknown Genre"));
    assert!(sets[0][4].windows(9).any(|w| w == b"undefined"));
}

// ---------------------------------------------------------------- AirPlay

#[test]
fn airplay_as_link_source_rides_on_n_music_and_releases_without_standby() {
    let mut h = Harness::link_source();
    h.clear();
    // a phone starts streaming: the N.MUSIC key to the room's master, play once connected
    h.act(|l, now| l.select_source(LocalSource::AirPlay, now));
    assert_eq!(h.sent(true), vec![remote_key(beo4::N_MUSIC)]);
    assert!(h.app.is_empty());
    h.incoming(&source_connect(0x7a));
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::AirPlay)]);
    // the room gets the track as our source's name and fields
    let info: Vec<Bytes> = h.sim.telegrams().into_iter().filter(|t| t[3] == masterlink::protocol::telegram_type::INFO).collect();
    assert_eq!(&info[0][15..22], b"AIRPLAY");
    h.clear();
    let track = TrackInfo { title: "All of Me".into(), artist: "Django Reinhardt".into(), ..TrackInfo::unknown() };
    h.act(|l, now| l.track_info(track, now));
    let info = h.sim.telegrams();
    assert_eq!(info.len(), 7);
    assert!(info.iter().any(|t| t.windows(9).any(|w| w == b"All of Me")));
    // the phone stops: the player stops, nothing goes to the room's master
    h.clear();
    h.act(|l, now| l.release_source(LocalSource::AirPlay, now));
    assert!(h.sent(true).is_empty(), "no STANDBY to the room's master");
    assert_eq!(h.app, vec![AppEffect::Stop]);
    assert_eq!(h.link.snapshot().selected, None, "the slot is N.MUSIC's again");
}

#[test]
fn airplay_ending_after_the_room_moved_on_sends_nothing() {
    let mut h = Harness::link_source();
    h.act(|l, now| l.select_source(LocalSource::AirPlay, now));
    // the room's master never connected us (switched to something else)
    h.clear();
    h.act(|l, now| l.release_source(LocalSource::AirPlay, now));
    assert!(h.sent(true).is_empty(), "no STANDBY for a room that listens to something else");
    // picking N.MUSIC while AirPlay played: ending AirPlay leaves N.MUSIC alone
    let mut h = Harness::link_source();
    h.act(|l, now| l.select_source(LocalSource::AirPlay, now));
    h.incoming(&source_connect(0x7a));
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    assert_eq!(h.link.playing(), Some(LocalSource::NMusic));
    h.clear();
    h.act(|l, now| l.release_source(LocalSource::AirPlay, now));
    assert!(h.sent(true).is_empty() && h.app.is_empty());
}

#[test]
fn airplay_as_audio_master_is_a_aux_on_the_link() {
    let mut h = Harness::audio_master();
    h.clear();
    h.act(|l, now| l.select_source(LocalSource::AirPlay, now));
    assert!(h.link.mixer().speakers_on);
    assert_eq!(h.app[0], AppEffect::Play(LocalSource::AirPlay));
    // a link room asks for A.AUX (0x97): it gets AirPlay, distributed as A.AUX
    h.at(10.0);
    h.incoming(&[0xc1, 0x04, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x45, 0x07, 0x01, 0x02, 0x97, 0x00, 0x02, 0x01, 0x00, 0x00]);
    h.at(12.0);
    assert_eq!(h.link.snapshot().current_source, masterlink::protocol::source::A_AUX);
    assert_eq!(h.link.playing(), Some(LocalSource::AirPlay));
    assert!(!h.app.contains(&AppEffect::Play(LocalSource::AAux)));
    h.clear();
    h.act(|l, now| l.release_source(LocalSource::AirPlay, now));
    // only the player stops: speakers and the link stay as they are
    assert_eq!(h.app, vec![AppEffect::Stop]);
    assert!(h.link.mixer().speakers_on);
    assert!(h.sent(false).is_empty());
}

// ---------------------------------------------------------------- PC2 housekeeping

#[test]
fn temperature_is_answered_with_fan_duty() {
    let mut h = Harness::link_source();
    h.sim.temperature(40); // the first report after opening is stale and skipped
    h.pump();
    h.clear();
    h.sim.temperature(40);
    h.pump();
    assert_eq!(h.sim.commands().len(), 1);
    assert_eq!(h.sim.commands()[0][0], 0xf9);
}

/// HA MLGW log, 6 Dec 2026 17:42:45: two rooms went from our N.MUSIC to N.RADIO. The station's
/// info goes out (empty fields until the station is known), never the music track, and the
/// radio keeps playing.
#[test]
fn room_switching_music_to_radio_announces_the_station_not_the_track() {
    let mut h = Harness::link_source();
    h.act(|l, now| l.select_source(LocalSource::NMusic, now));
    h.incoming(&source_connect(0x7a));
    let track = TrackInfo {
        title: "Blue Jay Way".into(),
        artist: "The Beatles".into(),
        album: "Magical Mystery Tour".into(),
        ..TrackInfo::unknown()
    };
    h.act(|l, now| l.track_info(track, now));
    h.clear();
    h.incoming(&source_connect(0xa1));
    assert_eq!(h.app, vec![AppEffect::Play(LocalSource::NRadio)], "no stop after the start");
    h.act(|l, now| l.radio_info(TrackInfo::radio("News", "United Kingdom", "BBC World Service"), now));
    // the music player may still report its last track while it winds down
    let late = TrackInfo { title: "Blue Jay Way".into(), artist: "The Beatles".into(), ..TrackInfo::unknown() };
    h.act(|l, now| l.track_info(late, now));
    h.act(|l, now| l.set_paused(true, now));
    for t in [0.5, 1.0, 1.5, 2.0, 3.0] {
        h.at(t);
    }
    let sets = info_sets(&h);
    assert!(sets.len() >= 2);
    for set in &sets {
        assert_eq!(&set[0][15..22], b"N.RADIO");
        assert!(set.iter().all(|t| t[5] == 0xa1));
        for t in set {
            for word in [&b"Beatles"[..], b"Blue Jay", b"Magical"] {
                assert!(!t.windows(word.len()).any(|w| w == word), "music track leaked into N.RADIO");
            }
        }
    }
    assert!(sets.last().unwrap()[4].windows(17).any(|w| w == b"BBC World Service"));
}
