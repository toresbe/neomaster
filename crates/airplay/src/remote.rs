//! DACP: remote control of the AirPlay sender, so the panel's LEFT, RIGHT and GO (and a link
//! room's Beo4) can skip and pause what a phone plays.
//!
//! An AirPlay 1 sender that accepts remote control (iOS's Music app and Control Center do; Music
//! Assistant does not) tells the receiver three things at session set-up, which shairport-sync
//! passes on in the metadata pipe:
//!
//! - `ssnc daid`: its DACP-ID, e.g. `6C5A186F9E094998`;
//! - `ssnc acre`: the Active-Remote token, e.g. `2267602874`;
//! - `ssnc dapo`: the port of its DACP server, found by shairport-sync's Avahi monitor as
//!   `iTunes_Ctrl_<DACP-ID>._dacp._tcp` (arrives a moment after the stream starts);
//!
//! and `ssnc clip` is its address. A command is then a plain HTTP request to the sender:
//!
//! ```text
//! GET /ctrl-int/1/nextitem HTTP/1.1
//! Host: <address>:<port>
//! Active-Remote: <token>
//! ```
//!
//! answered `204 No Content`. As captured from Tore's iPhone (iOS AirPlay/1005.13.1), the
//! address is IPv6 link-local (`fe80::...`) with no interface, so [`Remote::send`] tries each
//! interface until one connects.
//!
//! This is what shairport-sync's own D-Bus `RemoteControl` interface does; neomaster talks DACP
//! itself because shairport-sync, running as neomaster's user, cannot claim its D-Bus name on
//! the system bus.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, SocketAddrV6, TcpStream};
use std::time::Duration;

/// A DACP command (the path under `/ctrl-int/1/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    PlayPause,
    Pause,
    Play,
    Next,
    Previous,
}

impl Command {
    pub fn path(self) -> &'static str {
        match self {
            Command::PlayPause => "/ctrl-int/1/playpause",
            Command::Pause => "/ctrl-int/1/pause",
            Command::Play => "/ctrl-int/1/playresume",
            Command::Next => "/ctrl-int/1/nextitem",
            Command::Previous => "/ctrl-int/1/previtem",
        }
    }
}

/// Where and how to reach the sender's DACP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub address: IpAddr,
    pub port: u16,
    pub active_remote: String,
}

const TIMEOUT: Duration = Duration::from_secs(2);

impl Remote {
    /// The request as sent.
    pub fn request(&self, cmd: Command) -> String {
        let host = match self.address {
            IpAddr::V6(a) => format!("[{a}]:{}", self.port),
            IpAddr::V4(a) => format!("{a}:{}", self.port),
        };
        format!(
            "GET {} HTTP/1.1\r\nHost: {host}\r\nActive-Remote: {}\r\nConnection: close\r\n\r\n",
            cmd.path(),
            self.active_remote
        )
    }

    /// Send `cmd` and return the HTTP status (204 means done). Blocks for up to a few seconds;
    /// call it off the core task.
    pub fn send(&self, cmd: Command) -> io::Result<u16> {
        let mut stream = self.connect()?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        stream.write_all(self.request(cmd).as_bytes())?;
        let mut buf = [0u8; 256];
        let n = stream.read(&mut buf)?;
        parse_status(&buf[..n]).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an HTTP response"))
    }

    fn connect(&self) -> io::Result<TcpStream> {
        match self.address {
            IpAddr::V6(a) if a.segments()[0] & 0xffc0 == 0xfe80 => {
                // link-local: the pipe gives no interface, so try them all
                let mut last = io::Error::new(io::ErrorKind::NotFound, "no network interface");
                for scope in interface_indices() {
                    let sa = SocketAddr::V6(SocketAddrV6::new(a, self.port, 0, scope));
                    match TcpStream::connect_timeout(&sa, TIMEOUT) {
                        Ok(s) => return Ok(s),
                        Err(e) => last = e,
                    }
                }
                Err(last)
            }
            a => TcpStream::connect_timeout(&SocketAddr::new(a, self.port), TIMEOUT),
        }
    }
}

/// `HTTP/1.1 204 No Content` -> 204.
fn parse_status(resp: &[u8]) -> Option<u16> {
    let line = std::str::from_utf8(resp).ok()?.lines().next()?;
    let mut parts = line.split_whitespace();
    parts.next().filter(|p| p.starts_with("HTTP/"))?;
    parts.next()?.parse().ok()
}

/// The indices of the network interfaces other than loopback, from `/sys/class/net`.
fn interface_indices() -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name() != "lo")
        .filter_map(|e| std::fs::read_to_string(e.path().join("ifindex")).ok()?.trim().parse().ok())
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn request_and_status() {
        let r = Remote { address: "fe80::4ee:e87:a0a:a557".parse().unwrap(), port: 57778, active_remote: "2267602874".into() };
        assert_eq!(
            r.request(Command::Next),
            "GET /ctrl-int/1/nextitem HTTP/1.1\r\nHost: [fe80::4ee:e87:a0a:a557]:57778\r\nActive-Remote: 2267602874\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(parse_status(b"HTTP/1.1 204 No Content\r\n\r\n"), Some(204));
        assert_eq!(parse_status(b"garbage"), None);
    }

    #[test]
    fn sends_to_a_fake_sender() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 204 No Content\r\nDAAP-Server: iTunes\r\n\r\n").unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        let r = Remote { address: "127.0.0.1".parse().unwrap(), port, active_remote: "42".into() };
        assert_eq!(r.send(Command::PlayPause).unwrap(), 204);
        let req = t.join().unwrap();
        assert!(req.starts_with("GET /ctrl-int/1/playpause HTTP/1.1\r\n") && req.contains("Active-Remote: 42\r\n"), "{req}");
    }
}
