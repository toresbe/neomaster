//! SourceCenter tests: replay live captures of a BeoMaster 5 (original software) acting as source
//! center for a BeoSound 3000 audio master, and check we answer like it did.
//! Port of libpc2 masterlink/source_center_tests.cpp.

mod common;

use common::*;
use masterlink::protocol::node;
use masterlink::{SourceCenter, Time};

mod vectors {
    use super::common::Row;
    include!("vectors/source_center_live.rs");
}
use vectors::*;

fn at(t: f64) -> Time {
    at_offset(t, 100_000)
}

fn mlgw_host() -> FakeHost {
    FakeHost { mlgw: true, ..Default::default() }
}

fn replay(sc: &mut SourceCenter, host: &mut FakeHost, w: &[Row]) -> Vec<Bytes> {
    let mut expected = Vec::new();
    host.sent.clear();
    for row in w {
        sc.tick(host, at(row.t));
        if row.out {
            expected.push(row.bytes.to_vec());
        } else {
            sc.handle(host, &incoming(row.bytes), at(row.t));
        }
    }
    sc.tick(host, at(w.last().unwrap().t + 10.0));
    expected
}

/// Put the source center into "distributing <src>" before a replay
fn distribute(sc: &mut SourceCenter, host: &mut FakeHost, src: u8) {
    let req = incoming(&[
        0xc2, 0xc1, 0x01, 0x0b, src, 0x00, 0x00, 0x6c, 0x0a, 0x01, 0x00, 0x00, 0x00, 0x00, 0x02, 0x02, 0x01, 0xff, 0x02, 0x00,
    ]);
    sc.handle(host, &req, at(-50.0));
    host.sent.clear();
}

/// Kitchen joins N.MUSIC while the office plays it; then the audio master sends "all standby" (§6)
#[test]
fn replays_kitchen_join_and_all_standby() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    distribute(&mut sc, &mut host, 0x7a);
    let expected = replay(&mut sc, &mut host, LIVE_KITCHEN_AND_STANDBY);
    assert_eq!(diff(&expected, &host.sent), "");
    assert!(host.standby_seen);
    assert!(!sc.distributing());
}

/// Kitchen: N.MUSIC from standby -> N.RADIO -> the audio master's CD -> off (§6)
#[test]
fn replays_kitchen_source_changes() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    let expected = replay(&mut sc, &mut host, LIVE_KITCHEN_SOURCES);
    assert_eq!(diff(&expected, &host.sent), "");
    assert_eq!(host.started, vec![0x7a, 0xa1]);
    assert!(!sc.distributing());
}

/// Panel picks N.MUSIC, then N.RADIO: the video master asks the audio master, which orders us (§7)
#[test]
fn replays_panel_via_video_master() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    sc.set_local_playback(true);
    let expected = replay(&mut sc, &mut host, LIVE_PANEL);
    assert_eq!(diff(&expected, &host.sent), "");
    assert_eq!(sc.current_source(), 0xa1);
}

/// TV takes the bus from our N.RADIO, then the kitchen takes it back for N.MUSIC (§8)
#[test]
fn replays_tv_handover() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    sc.set_local_playback(true);
    distribute(&mut sc, &mut host, 0xa1);
    let expected = replay(&mut sc, &mut host, LIVE_TV);
    assert_eq!(diff(&expected, &host.sent), "");
}

#[test]
fn remote_key_matches_panel_telegram() {
    // captured: c0 c1 01 0a 00 47 00 20 05 02 00 01 ff ff 94  ("N.Music" to the video master)
    let mut host = mlgw_host();
    let sc = SourceCenter::new();
    sc.send_remote_key(&mut host, 0xc0, 0x94, node::AUDIO_MASTER);
    assert_eq!(host.sent, vec![vec![0xc0, 0xc1, 0x01, 0x0a, 0x00, 0x47, 0x00, 0x20, 0x05, 0x02, 0x00, 0x01, 0xff, 0xff, 0x94]]);
}

#[test]
fn idle_status_only_after_delay_and_without_local_playback() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    distribute(&mut sc, &mut host, 0x7a);
    let stop = incoming(&[0xc2, 0xc1, 0x01, 0x0a, 0x7a, 0x00, 0x00, 0x10, 0x00, 0x03]);
    sc.handle(&mut host, &stop, at(0.0));
    sc.tick(&mut host, at(1.0));
    assert_eq!(host.sent.len(), 0);
    sc.tick(&mut host, at(3.2));
    assert_eq!(host.sent.len(), 0);
    sc.tick(&mut host, at(3.4));
    assert_eq!(host.sent.len(), 1); // idle SOURCE_STATUS 47
}

/// The audio master releases our source (STANDBY_1, dest_src 7a): the stock BM5 sent the idle
/// status 3.3 s later (2 Dec 2026, 13:18:14.3 -> 13:18:17.6)
#[test]
fn release_announces_idle_later() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    distribute(&mut sc, &mut host, 0x7a);
    // captured: c2 c1 01 0a 7a 00 00 11 00 02
    let release = incoming(&[0xc2, 0xc1, 0x01, 0x0a, 0x7a, 0x00, 0x00, 0x11, 0x00, 0x02]);
    sc.handle(&mut host, &release, at(0.0));
    assert!(!sc.distributing());
    sc.tick(&mut host, at(3.2));
    assert_eq!(host.sent.len(), 0);
    sc.tick(&mut host, at(3.4));
    assert_eq!(host.sent.len(), 1);
    assert_eq!(host.sent[0][5], 0x47);
}

/// No idle status while something plays here
#[test]
fn release_with_local_playback_announces_nothing() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    sc.set_local_playback(true);
    distribute(&mut sc, &mut host, 0x7a);
    let release = incoming(&[0xc2, 0xc1, 0x01, 0x0a, 0x7a, 0x00, 0x00, 0x11, 0x00, 0x02]);
    sc.handle(&mut host, &release, at(0.0));
    sc.tick(&mut host, at(10.0));
    assert!(host.sent.is_empty());
}

/// Startup as the stock BM5 (2 Dec 2026, 11:27:37.9): LINK_INFO from node 02 to the video
/// master, then the audio master, then the idle status
#[test]
fn startup_probes_both_masters() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    sc.start(&mut host, at(0.0));
    assert_eq!(host.sent.len(), 3);
    assert_eq!(host.sent[0], [0xc0, 0x02, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x0a, 0x01, 0x00]);
    assert_eq!(host.sent[1], [0xc1, 0x02, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x0a, 0x01, 0x00]);
    assert_eq!(host.sent[2][5], 0x47);
}

/// SOURCE_CONNECT short form: byte 2 is a channel/track number (decompiled, 0x42339c4). The
/// captured requests carry 00, so they ask for none; a number is passed to the host.
#[test]
fn source_connect_passes_the_channel_number() {
    use masterlink::protocol::source_connect::{parse_request, Request};
    let captured = [0x00, 0x00, 0x00, 0x00, 0x02, 0x02, 0x01, 0xff, 0x02, 0x00];
    assert_eq!(parse_request(&captured), Request::default());
    let mut with_channel = captured;
    with_channel[2] = 0x05;
    with_channel[8] = 0x0c;
    assert_eq!(parse_request(&with_channel), Request { channel: Some(5), timer_play: true, ..Default::default() });

    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    let mut req = vec![0xc2, 0xc1, 0x01, 0x0b, 0xa1, 0x00, 0x00, 0x6c, 0x0a, 0x01];
    req.extend_from_slice(&with_channel);
    sc.handle(&mut host, &incoming(&req), at(0.0));
    assert_eq!(host.channels, vec![(0xa1, 5)]);
    assert_eq!(host.started, vec![0xa1]);
}

/// Long standby from our own panel, as the stock BM5 did it on 2 Dec 2026 (PC2 capture, S held
/// 3 s): LINK_INFO request to the audio master from node 02, the lock (PC2 command 24) once it
/// answers, then STANDBY_1 to ALL from node 02 and the stopped and idle SOURCE_STATUS.
#[test]
fn all_standby_from_this_room() {
    const MASTER_PRESENT: [u8; 13] = [0xc1, 0x02, 0x01, 0x0b, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x0a, 0x01, 0x00];
    const ANSWER: [u8; 13] = [0x02, 0xc1, 0x01, 0x14, 0x00, 0x00, 0x00, 0x04, 0x03, 0x04, 0x01, 0x01, 0x01];
    const RELEASE: [u8; 10] = [0x80, 0x02, 0x01, 0x0a, 0x00, 0x00, 0x00, 0x11, 0x00, 0x01];
    // 13:19:10.635 and .760: STATUS_INFO 7a "released", then 0x47 idle
    const RELEASED_7A: [u8; 36] = [
        0x83, 0xc2, 0x01, 0x14, 0x00, 0x7a, 0x00, 0x87, 0x1a, 0x04, 0x7a, 0x01, 0x00, 0x00, 0x1f, 0xbe, 0x01, 0xff, 0xff, 0xff,
        0xff, 0x06, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0x01,
    ];
    const IDLE_47: [u8; 41] = [
        0x83, 0xc2, 0x01, 0x14, 0x00, 0x47, 0x00, 0x87, 0x1f, 0x04, 0x47, 0x01, 0x00, 0x00, 0x1f, 0xbe, 0x01, 0x00, 0x00, 0x00,
        0xff, 0x00, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x03, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    distribute(&mut sc, &mut host, 0x7a);
    host.sent.clear();
    sc.all_standby(&mut host, at(0.0));
    assert_eq!(host.sent, vec![MASTER_PRESENT.to_vec()]);
    assert_eq!(host.lock_requests, 0, "the lock waits for the audio master's answer");
    sc.all_standby(&mut host, at(0.05)); // a second press while waiting changes nothing
    assert_eq!(host.sent.len(), 1);
    sc.handle(&mut host, &incoming(&ANSWER), at(0.094));
    assert_eq!(host.lock_requests, 1);
    sc.bus_lock_granted(&mut host, at(0.218));
    assert_eq!(host.lock_releases, 1);
    assert!(!host.distributing);
    assert_eq!(host.sent[1..], [RELEASE.to_vec(), RELEASED_7A.to_vec(), IDLE_47.to_vec()]);
    assert!(!sc.distributing());
    // a late grant does nothing
    sc.bus_lock_granted(&mut host, at(0.3));
    assert_eq!(host.sent.len(), 4);
}

/// Without an answer or a grant the all-standby still goes out, after both timeouts.
#[test]
fn all_standby_without_lock_grant() {
    let mut host = mlgw_host();
    let mut sc = SourceCenter::new();
    sc.all_standby(&mut host, at(0.0));
    assert_eq!(sc.next_deadline(), Some(at(0.0) + SourceCenter::MASTER_PRESENT_TIMEOUT));
    sc.tick(&mut host, at(0.6));
    assert_eq!(host.lock_requests, 1);
    assert_eq!(sc.next_deadline(), Some(at(0.6) + SourceCenter::LOCK_TIMEOUT));
    sc.tick(&mut host, at(1.0));
    assert_eq!(host.sent.len(), 1);
    sc.tick(&mut host, at(2.7));
    assert_eq!(host.sent[1], vec![0x80, 0x02, 0x01, 0x0a, 0x00, 0x00, 0x00, 0x11, 0x00, 0x01]);
    assert_eq!(sc.next_deadline(), None);
}
