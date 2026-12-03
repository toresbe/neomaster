//! The TV actor: an LG webOS TV as N.MUSIC's now-playing screen.
//!
//! When N.MUSIC starts, the core sends [`TvCmd::Show`]: the actor wakes the TV if it is off
//! (Wake-on-LAN), and launches the now-playing app (tv/webos-nowplaying) over SSAP, handing it
//! Music Assistant's URL, token and the BM5's queue id as launch parameters, so the app holds
//! no secrets of its own. When N.MUSIC stops, [`TvCmd::Hide`] waits `hide_delay_s` (a quick
//! source change does not flash the TV) and hands the TV back: off again if we woke it, else
//! the app that was in front. If someone picked something else on the TV meanwhile, it is
//! left alone ([`lgtv::screen`]).
//!
//! The app plays no sound, so the TV's audio return to the room's video master (TOSLINK on
//! Tore's BeoSystem 3) carries nothing and the master's source does not change.
//!
//! The stock BeoFont.ttf is B&O's and not in the repository; the BM5 has it on its Windows disk
//! (`$NEOMASTER_STOCK_ASSETS`). The actor serves that file over HTTP on `font_port` and hands
//! the app its URL, so the TV draws in the BM5's own face ([`serve_font`]).
//!
//! Configuration: the settings' `[tv]` (`host` empty: no actor). The first contact shows a
//! pairing prompt on the TV; the key it gives, and the TV's certificate fingerprint, are kept in
//! `pairing_file`.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

use lgtv::client::{self, Options, Pairing, Session};
use lgtv::screen::{self, Hide, Observed, Shown};
use log::{debug, info, warn};
use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::music::QueueWatch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TvCmd {
    /// N.MUSIC plays: put the now-playing app on the TV.
    Show,
    /// N.MUSIC stopped: hand the TV back (after the hide delay).
    Hide,
}

/// Where the core sends [`TvCmd`]s.
pub trait TvOut: Send {
    fn send(&mut self, cmd: TvCmd);
}

impl TvOut for mpsc::UnboundedSender<TvCmd> {
    fn send(&mut self, cmd: TvCmd) {
        let _ = mpsc::UnboundedSender::send(self, cmd);
    }
}

/// No TV configured.
pub struct NoTv;
impl TvOut for NoTv {
    fn send(&mut self, _: TvCmd) {}
}

/// How long a woken TV gets to come up and answer SSAP with the picture on.
const WAKE_TIMEOUT: Duration = Duration::from_secs(40);

struct Config {
    host: String,
    mac: Option<lgtv::Mac>,
    broadcast: Ipv4Addr,
    app_id: String,
    wake: bool,
    hide_delay: Duration,
    pairing_file: PathBuf,
    ma_url: String,
    ma_token: Option<String>,
    /// Where the font server listens (None: no font served).
    font_port: Option<u16>,
}

fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("NEOMASTER_DATA_DIR") {
        return d.into();
    }
    if unsafe { libc::geteuid() } == 0 {
        return "/var/lib/neomaster".into();
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(".local/share"));
    base.join("neomaster")
}

fn load_pairing(path: &PathBuf) -> Pairing {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Pairing::default();
    };
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    Pairing { client_key: s("client_key"), cert_sha256: s("cert_sha256") }
}

fn save_pairing(path: &PathBuf, p: &Pairing) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let text = serde_json::to_string_pretty(&json!({ "client_key": p.client_key, "cert_sha256": p.cert_sha256 })).unwrap();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("tmp");
    let res = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|_| std::fs::rename(&tmp, path));
    match res {
        Ok(()) => info!("LG TV: pairing saved to {}", path.display()),
        Err(e) => warn!("LG TV: cannot save the pairing to {}: {e}", path.display()),
    }
}

struct Actor {
    cfg: Config,
    pairing: Pairing,
    queue: QueueWatch,
    /// What the last show did (None: the TV is not ours now).
    shown: Option<Shown>,
}

impl Actor {
    async fn connect(&mut self, opts: &Options) -> Result<Session, client::Error> {
        let s = client::connect(opts, &self.pairing).await?;
        if s.pairing != self.pairing {
            self.pairing = s.pairing.clone();
            save_pairing(&self.cfg.pairing_file, &self.pairing);
        }
        Ok(s)
    }

    /// Ask the TV how it is. Unreachable is "off".
    async fn observe(&mut self, opts: &Options) -> (Observed, Option<Session>) {
        match self.connect(opts).await {
            Ok(mut s) => {
                let power = s.power_state().await.unwrap_or_else(|e| {
                    debug!("LG TV: power state: {e}");
                    None
                });
                let foreground = s.foreground_app().await.unwrap_or_else(|e| {
                    debug!("LG TV: foreground app: {e}");
                    None
                });
                (Observed { reachable: true, power, foreground }, Some(s))
            }
            Err(e @ client::Error::CertificateChanged { .. }) | Err(e @ client::Error::Pairing(_)) => {
                warn!("LG TV: {e}");
                (Observed::default(), None)
            }
            Err(e) => {
                debug!("LG TV: {e}");
                (Observed::default(), None)
            }
        }
    }

    fn opts(&self) -> Options {
        Options::new(&self.cfg.host)
    }

    async fn show(&mut self) {
        let opts = self.opts();
        let (before, mut session) = self.observe(&opts).await;
        let plan = screen::show(&before, &self.cfg.app_id);
        if plan.woke {
            let (Some(mac), true) = (self.cfg.mac, self.cfg.wake) else {
                info!("LG TV: off, and waking it is not configured; not showing N.MUSIC");
                return;
            };
            info!("LG TV: waking {} ({mac})", self.cfg.host);
            drop(session.take());
            let deadline = Instant::now() + WAKE_TIMEOUT;
            loop {
                let unicast = self.cfg.host.parse().ok();
                if let Err(e) = lgtv::wol::wake_to(mac, self.cfg.broadcast, unicast).await {
                    warn!("LG TV: Wake-on-LAN: {e}");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                let (now, s) = self.observe(&opts).await;
                if now.on() {
                    session = s;
                    break;
                }
                if Instant::now() >= deadline {
                    warn!("LG TV: did not come on within {WAKE_TIMEOUT:?} (is \"Turn on via Wi-Fi/LAN\" enabled?)");
                    return;
                }
            }
        }
        let Some(mut s) = session else { return };
        let mut params = json!({ "source": "N.MUSIC", "ma_url": self.cfg.ma_url });
        if let Some(t) = &self.cfg.ma_token {
            params["ma_token"] = json!(t);
        }
        if let Some(q) = self.queue.borrow().clone() {
            params["queue_id"] = json!(q);
        }
        if let (Some(port), Some(ip)) = (self.cfg.font_port, local_ip_towards(&self.cfg.host)) {
            params["font_url"] = json!(format!("http://{ip}:{port}/{FONT_PATH}"));
        }
        match s.launch(&self.cfg.app_id, Some(params)).await {
            Ok(()) => {
                info!("LG TV: showing N.MUSIC (woke it: {}, in front before: {:?})", plan.woke, plan.previous);
                self.shown = Some(plan);
            }
            Err(e) => warn!("LG TV: launching {}: {e} (is the app installed?)", self.cfg.app_id),
        }
    }

    async fn hide(&mut self) {
        let Some(shown) = self.shown.take() else { return };
        let opts = self.opts();
        let (now, session) = self.observe(&opts).await;
        let Some(mut s) = session else { return };
        let action = screen::hide(&shown, &now, &self.cfg.app_id);
        info!("LG TV: N.MUSIC stopped: {action:?}");
        let res = match action {
            Hide::LeaveAlone => Ok(()),
            Hide::TurnOff => s.turn_off().await,
            Hide::Launch(app) => s.launch(&app, None).await,
            Hide::Close => s.close(&self.cfg.app_id).await,
        };
        if let Err(e) = res {
            warn!("LG TV: {e}");
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<TvCmd>) {
        let mut hide_at: Option<Instant> = None;
        loop {
            let cmd = match hide_at {
                Some(t) => tokio::select! {
                    c = rx.recv() => c,
                    _ = tokio::time::sleep_until(t) => {
                        hide_at = None;
                        self.hide().await;
                        continue;
                    }
                },
                None => rx.recv().await,
            };
            match cmd {
                None => return,
                Some(TvCmd::Show) => {
                    let pending_hide = hide_at.take().is_some();
                    // Still ours from before a quick source change: nothing to do.
                    if !(pending_hide && self.shown.is_some()) {
                        self.show().await;
                    }
                }
                Some(TvCmd::Hide) => hide_at = Some(Instant::now() + self.cfg.hide_delay),
            }
        }
    }
}

/// The path the font is served at.
const FONT_PATH: &str = "BeoFont.ttf";

/// Our address on the route to the TV (a UDP "connect" sends nothing).
fn local_ip_towards(host: &str) -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((host, 9)).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

/// The HTTP response for one request line: the font for `GET /BeoFont.ttf`, 404 otherwise.
/// CORS is open because the app's page comes from the TV (`file://`), and browsers fetch web
/// fonts in CORS mode.
fn font_response(request_line: &str, font: &[u8]) -> Vec<u8> {
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = path.split('?').next().unwrap_or("");
    let ok = (method == "GET" || method == "HEAD") && path.trim_start_matches('/') == FONT_PATH;
    let (status, ctype, body): (&str, &str, &[u8]) =
        if ok { ("200 OK", "font/ttf", font) } else { ("404 Not Found", "text/plain", b"not found\n") };
    let mut r = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\nCache-Control: max-age=86400\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    if method != "HEAD" {
        r.extend_from_slice(body);
    }
    r
}

/// Serve the stock font to the TV app. Returns false if there is none to serve.
fn serve_font(rt: &tokio::runtime::Runtime, port: u16) -> bool {
    let Some(root) = std::env::var_os(ui::assets::STOCK_ASSETS_ENV).filter(|d| !d.is_empty()) else {
        info!("LG TV: ${} unset; the TV app uses its own font", ui::assets::STOCK_ASSETS_ENV);
        return false;
    };
    let Some(path) = ui::assets::stock_font_path(std::path::Path::new(&root)) else {
        info!("LG TV: no BeoFont.ttf under {}; the TV app uses its own font", root.to_string_lossy());
        return false;
    };
    let font: std::sync::Arc<[u8]> = match std::fs::read(&path) {
        Ok(b) => b.into(),
        Err(e) => {
            warn!("LG TV: {}: {e}", path.display());
            return false;
        }
    };
    let listener = match rt.block_on(tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))) {
        Ok(l) => l,
        Err(e) => {
            warn!("LG TV: font server on port {port}: {e}");
            return false;
        }
    };
    info!("LG TV: serving {} on port {port}", path.display());
    rt.spawn(async move {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        loop {
            let Ok((stream, peer)) = listener.accept().await else { continue };
            let font = font.clone();
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                let read = tokio::time::timeout(Duration::from_secs(5), stream.read_line(&mut line)).await;
                if !matches!(read, Ok(Ok(n)) if n > 0) {
                    return;
                }
                // the rest of the request (headers) is not needed
                debug!("LG TV: font server: {peer} {}", line.trim_end());
                let _ = stream.get_mut().write_all(&font_response(&line, &font)).await;
                let _ = stream.get_mut().shutdown().await;
            });
        }
    });
    true
}

/// Start the actor if `[tv] host` is set.
pub fn spawn(
    rt: &tokio::runtime::Runtime,
    tv: &settings::Tv,
    ma: &settings::MusicAssistant,
    queue: QueueWatch,
) -> Option<mpsc::UnboundedSender<TvCmd>> {
    if tv.host.trim().is_empty() {
        return None;
    }
    let mac = match tv.mac.trim() {
        "" => None,
        m => match m.parse() {
            Ok(m) => Some(m),
            Err(e) => {
                warn!("LG TV: tv.mac {e}; it will not be woken");
                None
            }
        },
    };
    let broadcast = tv.wol_broadcast.parse().unwrap_or_else(|_| {
        warn!("LG TV: tv.wol_broadcast {:?} is not an IPv4 address; using 255.255.255.255", tv.wol_broadcast);
        Ipv4Addr::BROADCAST
    });
    let pairing_file = if tv.pairing_file.is_empty() { data_dir().join("lgtv.json") } else { PathBuf::from(&tv.pairing_file) };
    let ma_url = std::env::var("MA_URL").ok().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| ma.url.clone());
    let cfg = Config {
        host: tv.host.trim().to_string(),
        mac,
        broadcast,
        app_id: tv.app_id.clone(),
        wake: tv.wake,
        hide_delay: Duration::from_secs(tv.hide_delay_s.into()),
        pairing_file,
        ma_url,
        ma_token: ma.token(),
        font_port: (tv.font_port != 0 && serve_font(rt, tv.font_port)).then_some(tv.font_port),
    };
    info!("LG TV: {} is N.MUSIC's now-playing screen (app {})", cfg.host, cfg.app_id);
    let pairing = load_pairing(&cfg.pairing_file);
    let (tx, rx) = mpsc::unbounded_channel();
    rt.spawn(Actor { cfg, pairing, queue, shown: None }.run(rx));
    Some(tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_server_answers() {
        let r = String::from_utf8_lossy(&font_response("GET /BeoFont.ttf HTTP/1.1\r\n", b"TTF")).to_string();
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n"), "{r}");
        assert!(r.contains("Content-Type: font/ttf\r\n") && r.contains("Access-Control-Allow-Origin: *"));
        assert!(r.contains("Content-Length: 3\r\n") && r.ends_with("\r\n\r\nTTF"));
        let h = String::from_utf8_lossy(&font_response("HEAD /BeoFont.ttf?v=1 HTTP/1.1", b"TTF")).to_string();
        assert!(h.starts_with("HTTP/1.1 200") && h.ends_with("\r\n\r\n"));
        for bad in ["GET / HTTP/1.1", "GET /etc/passwd HTTP/1.1", "POST /BeoFont.ttf HTTP/1.1", ""] {
            assert!(String::from_utf8_lossy(&font_response(bad, b"TTF")).starts_with("HTTP/1.1 404"), "{bad:?}");
        }
    }
}
