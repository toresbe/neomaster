//! The large now-playing cover for N.MUSIC: fetched from MA's image proxy and decoded on one
//! thread of its own, with the upcoming tracks' covers decoded ahead so that a track change
//! (or NEXT) shows its cover at once.
//!
//! The cover wanted on screen always goes first. Prefetches wait until the screen has had
//! [`PREFETCH_DELAY`] to settle after a change, so they do not take the single C7 core from the
//! track change's own drawing.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use log::debug;
use tokio::sync::mpsc;

use crate::core::Event;
use crate::music::MusicEvent;

/// Decoded covers kept: the one playing, the next two and the one before (512² RGBA is 1 MiB).
const KEEP: usize = 4;
/// Covers queued for prefetching, at most; older ones are dropped.
const MAX_PREFETCH: usize = 3;
/// Quiet time after the shown cover changes before prefetches run.
const PREFETCH_DELAY: Duration = Duration::from_millis(1500);

/// Turns JPEG bytes into a cover image, fetching them first if need be. Blocking.
pub type Decode = Box<dyn Fn(&str) -> Result<Arc<render::Image>, String> + Send>;

#[derive(Default)]
struct State {
    /// Decoded covers by proxy id, most recently used last.
    ready: VecDeque<(String, Arc<render::Image>)>,
    /// The cover to show (proxy id) and the item it is for, until it is sent.
    want: Option<(String, Option<String>)>,
    /// Covers to decode ahead.
    prefetch: VecDeque<String>,
    /// The cover last asked for, and when it changed.
    shown: Option<String>,
    shown_at: Option<Instant>,
}

impl State {
    fn take_ready(&mut self, proxy: &str) -> Option<Arc<render::Image>> {
        let i = self.ready.iter().position(|(p, _)| p == proxy)?;
        let entry = self.ready.remove(i)?;
        let image = entry.1.clone();
        self.ready.push_back(entry);
        Some(image)
    }

    fn is_ready(&self, proxy: &str) -> bool {
        self.ready.iter().any(|(p, _)| p == proxy)
    }

    /// The next cover to decode: the wanted one, else a prefetch once things are quiet.
    /// `Err(wait)`: nothing to do for `wait` (or until woken).
    fn next_job(&mut self, now: Instant) -> Result<String, Option<Duration>> {
        if let Some((p, _)) = &self.want {
            if !self.is_ready(p) {
                return Ok(p.clone());
            }
        }
        while self.prefetch.front().is_some_and(|p| self.is_ready(p)) {
            self.prefetch.pop_front();
        }
        if self.prefetch.is_empty() {
            return Err(None);
        }
        let since = self.shown_at.map_or(PREFETCH_DELAY, |t| now.saturating_duration_since(t));
        match PREFETCH_DELAY.checked_sub(since).filter(|d| !d.is_zero()) {
            Some(wait) => Err(Some(wait)),
            None => Ok(self.prefetch.pop_front().expect("not empty")),
        }
    }

    fn insert(&mut self, proxy: String, image: Arc<render::Image>) {
        if !self.is_ready(&proxy) {
            self.ready.push_back((proxy, image));
            while self.ready.len() > KEEP {
                self.ready.pop_front();
            }
        }
    }
}

pub struct ArtLoader {
    shared: Arc<(Mutex<State>, Condvar)>,
    events: mpsc::UnboundedSender<Event>,
}

impl ArtLoader {
    pub fn spawn(events: mpsc::UnboundedSender<Event>, decode: Decode) -> ArtLoader {
        let shared: Arc<(Mutex<State>, Condvar)> = Default::default();
        let worker = shared.clone();
        let tx = events.clone();
        std::thread::Builder::new()
            .name("np-art".into())
            .spawn(move || work(&worker, &tx, decode))
            .expect("spawning the now-playing cover thread");
        ArtLoader { shared, events }
    }

    /// Show `proxy`'s cover for the item `uri`: at once if it is decoded already, else as soon
    /// as it is.
    pub fn show(&self, proxy: &str, uri: Option<String>) {
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().unwrap();
        if s.shown.as_deref() != Some(proxy) {
            s.shown = Some(proxy.to_owned());
            s.shown_at = Some(Instant::now());
        }
        if let Some(image) = s.take_ready(proxy) {
            s.want = None;
            drop(s);
            debug!("N.MUSIC: now-playing cover {proxy} ready");
            let _ = self.events.send(Event::Music(MusicEvent::Art { uri, image }));
            return;
        }
        s.want = Some((proxy.to_owned(), uri));
        cv.notify_one();
    }

    /// Decode these covers ahead (the next ones in the queue, nearest first).
    pub fn prefetch<'a>(&self, proxies: impl IntoIterator<Item = &'a str>) {
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().unwrap();
        let mut added = false;
        for p in proxies {
            if s.is_ready(p) || s.prefetch.iter().any(|q| q == p) || s.want.as_ref().is_some_and(|(w, _)| w == p) {
                continue;
            }
            s.prefetch.push_back(p.to_owned());
            added = true;
        }
        while s.prefetch.len() > MAX_PREFETCH {
            s.prefetch.pop_front();
        }
        if added {
            cv.notify_one();
        }
    }
}

fn work(shared: &(Mutex<State>, Condvar), events: &mpsc::UnboundedSender<Event>, decode: Decode) {
    let (lock, cv) = shared;
    let mut s = lock.lock().unwrap();
    loop {
        let proxy = match s.next_job(Instant::now()) {
            Ok(p) => p,
            Err(None) => {
                s = cv.wait(s).unwrap();
                continue;
            }
            Err(Some(wait)) => {
                s = cv.wait_timeout(s, wait).unwrap().0;
                continue;
            }
        };
        drop(s);
        let t0 = Instant::now();
        let result = decode(&proxy);
        let took = t0.elapsed();
        s = lock.lock().unwrap();
        let wanted = s.want.as_ref().is_some_and(|(p, _)| *p == proxy);
        match result {
            Ok(image) => {
                debug!("N.MUSIC: cover {proxy} decoded in {took:?}{}", if wanted { "" } else { " ahead" });
                s.insert(proxy, image.clone());
                if wanted {
                    let (_, uri) = s.want.take().expect("wanted");
                    let _ = events.send(Event::Music(MusicEvent::Art { uri, image }));
                }
            }
            Err(e) => {
                debug!("N.MUSIC: now-playing cover {proxy}: {e}");
                if wanted {
                    s.want = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> Arc<render::Image> {
        render::Image::new(1, 1, vec![0, 0, 0, 255])
    }

    #[test]
    fn wanted_first_prefetch_after_the_delay() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.prefetch.extend(["b".to_owned(), "c".to_owned()]);
        s.want = Some(("a".into(), None));
        s.shown_at = Some(t0);
        assert_eq!(s.next_job(t0), Ok("a".into()));
        s.insert("a".into(), img());
        assert_eq!(s.next_job(t0 + Duration::from_millis(500)), Err(Some(Duration::from_millis(1000))));
        assert_eq!(s.next_job(t0 + PREFETCH_DELAY), Ok("b".into()));
        s.insert("c".into(), img());
        assert_eq!(s.next_job(t0 + PREFETCH_DELAY), Err(None));
    }

    #[test]
    fn keeps_the_most_recent() {
        let mut s = State::default();
        for p in ["a", "b", "c", "d"] {
            s.insert(p.into(), img());
        }
        assert!(s.take_ready("a").is_some());
        s.insert("e".into(), img());
        assert!(s.is_ready("a") && !s.is_ready("b") && s.is_ready("e"));
        assert_eq!(s.ready.len(), KEEP);
    }

    #[test]
    fn shows_a_prefetched_cover_at_once() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let loader = ArtLoader::spawn(tx, Box::new(|_| Ok(img())));
        loader.show("a", Some("uri:a".into()));
        let Some(Event::Music(MusicEvent::Art { uri, .. })) = rx.blocking_recv() else { panic!() };
        assert_eq!(uri.as_deref(), Some("uri:a"));
        // Pretend b was decoded ahead.
        loader.shared.0.lock().unwrap().insert("b".into(), img());
        loader.show("b", Some("uri:b".into()));
        let Ok(Event::Music(MusicEvent::Art { uri, .. })) = rx.try_recv() else { panic!("not at once") };
        assert_eq!(uri.as_deref(), Some("uri:b"));
    }
}
