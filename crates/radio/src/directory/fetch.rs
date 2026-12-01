//! Read Radio Browser's station list, following its client guidelines
//! (<https://api.radio-browser.info/>): servers from a DNS lookup of `all.api.radio-browser.info`
//! in random order, the next one on failure; HTTPS; a descriptive User-Agent; `countrycode`
//! rather than the deprecated `country`; and a click reported through `/json/url/<uuid>` when a
//! listener starts a station ([`count_click`]). The full list is read at most weekly
//! ([`super::db::MAX_AGE`]).
//!
//! `GET /json/stations?hidebroken=true&limit=10000&offset=N` returns working stations a page at
//! a time (about 12 MB of JSON per page; asking for all at once gets a 502). Each page is parsed
//! into [`Fetched`] rows holding only the fields the panel uses and dropped before the next one
//! is read, so memory stays at about one page however large the directory grows.

use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

use log::{debug, info, warn};
use serde::Deserialize;

/// Radio Browser servers to try (shuffled) when the DNS lookup gives none.
pub const FALLBACK_SERVERS: [&str; 2] = ["de1.api.radio-browser.info", "de2.api.radio-browser.info"];
pub const PAGE: usize = 10_000;
/// Radio Browser asks clients to say who they are.
pub const USER_AGENT: &str =
    concat!("neomaster/", env!("CARGO_PKG_VERSION"), " (BeoMaster 5; +https://github.com/toresbe/neomaster)");

/// One station as kept from Radio Browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub uuid: String,
    pub name: String,
    pub url: String,
    pub country: String,
    /// Language names (English, lower case as Radio Browser has them), comma-separated.
    pub languages: String,
    pub genres: u32,
    pub codec: String,
    pub bitrate: u32,
    pub popularity: u32,
}

#[derive(Deserialize)]
struct RbStation {
    stationuuid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    url_resolved: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    countrycode: String,
    /// Deprecated by Radio Browser; only used when the code is not in the country list.
    #[serde(default)]
    country: String,
    #[serde(default)]
    languagecodes: Option<String>,
    #[serde(default)]
    language: String,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    codec: String,
    #[serde(default)]
    bitrate: u32,
    #[serde(default)]
    votes: u32,
    #[serde(default)]
    clickcount: u32,
}

#[derive(Deserialize)]
struct RbLanguage {
    name: String,
    #[serde(default)]
    iso_639: Option<String>,
}

#[derive(Deserialize)]
struct RbCountry {
    name: String,
    #[serde(default)]
    iso_3166_1: String,
}

/// The names the station rows refer to by code.
#[derive(Debug, Default)]
pub struct Lookups {
    /// ISO 639 code -> language name.
    pub languages: HashMap<String, String>,
    /// ISO 3166-1 code -> country name.
    pub countries: HashMap<String, String>,
}

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn get_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, Error> {
    let resp = agent.get(url).call().map_err(|e| Error(format!("{url}: {e}")))?;
    let mut buf = Vec::new();
    resp.into_body().into_reader().read_to_end(&mut buf).map_err(|e| Error(format!("{url}: {e}")))?;
    Ok(buf)
}

/// A random number, good enough to shuffle a server list.
fn random_seed() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    (t ^ (u64::from(std::process::id()) << 32)) | 1
}

/// Fisher-Yates with xorshift: spreads clients over the servers, as Radio Browser asks.
pub fn shuffle<T>(v: &mut [T], mut seed: u64) {
    seed |= 1;
    for i in (1..v.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        v.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

/// The host name of an address (reverse DNS), as Radio Browser's guide does it.
fn reverse_lookup(addr: &std::net::SocketAddr) -> Option<String> {
    // SAFETY: a zeroed sockaddr_storage is valid; we fill in the family that fits it.
    let (ss, len) = unsafe {
        let mut ss: libc::sockaddr_storage = std::mem::zeroed();
        let len = match addr {
            std::net::SocketAddr::V4(a) => {
                let sin = &mut *(&mut ss as *mut libc::sockaddr_storage as *mut libc::sockaddr_in);
                sin.sin_family = libc::AF_INET as libc::sa_family_t;
                sin.sin_port = a.port().to_be();
                sin.sin_addr = libc::in_addr { s_addr: u32::from_ne_bytes(a.ip().octets()) };
                std::mem::size_of::<libc::sockaddr_in>()
            }
            std::net::SocketAddr::V6(a) => {
                let sin6 = &mut *(&mut ss as *mut libc::sockaddr_storage as *mut libc::sockaddr_in6);
                sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                sin6.sin6_port = a.port().to_be();
                sin6.sin6_addr = libc::in6_addr { s6_addr: a.ip().octets() };
                std::mem::size_of::<libc::sockaddr_in6>()
            }
        };
        (ss, len as libc::socklen_t)
    };
    let mut host = [0 as libc::c_char; 256];
    // SAFETY: ss and host are ours and sized as passed.
    let r = unsafe {
        libc::getnameinfo(
            &ss as *const libc::sockaddr_storage as *const libc::sockaddr,
            len,
            host.as_mut_ptr(),
            host.len() as libc::socklen_t,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        )
    };
    if r != 0 {
        return None;
    }
    // SAFETY: getnameinfo wrote a NUL-terminated string into host.
    let name = unsafe { std::ffi::CStr::from_ptr(host.as_ptr()) }.to_string_lossy().trim_end_matches('.').to_string();
    name.ends_with(".api.radio-browser.info").then_some(name)
}

/// The API servers, in random order: the DNS lookup of `all.api.radio-browser.info` with each
/// address's reverse name, else [`FALLBACK_SERVERS`].
pub fn servers() -> Vec<String> {
    use std::net::ToSocketAddrs;
    let mut out: Vec<String> = Vec::new();
    if let Ok(addrs) = ("all.api.radio-browser.info", 443).to_socket_addrs() {
        for a in addrs {
            if let Some(name) = reverse_lookup(&a) {
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    if out.is_empty() {
        out = FALLBACK_SERVERS.iter().map(|s| s.to_string()).collect();
    }
    shuffle(&mut out, random_seed());
    out
}

/// The language and country names, from `/json/languages` and `/json/countries` (for a code
/// with several names, the one with most stations wins).
fn lookups(agent: &ureq::Agent, server: &str) -> Lookups {
    fn list<T: for<'de> Deserialize<'de>>(agent: &ureq::Agent, url: &str) -> Vec<T> {
        get_bytes(agent, url).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    let mut l = Lookups::default();
    for x in list::<RbLanguage>(agent, &format!("https://{server}/json/languages?order=stationcount&reverse=true")) {
        if let Some(code) = x.iso_639.filter(|c| !c.is_empty()) {
            l.languages.entry(code.to_lowercase()).or_insert(x.name);
        }
    }
    for x in list::<RbCountry>(agent, &format!("https://{server}/json/countries?order=stationcount&reverse=true")) {
        if !x.iso_3166_1.is_empty() {
            l.countries.entry(x.iso_3166_1.to_uppercase()).or_insert(x.name);
        }
    }
    l
}

/// Check the way to Radio Browser without reading the station list: the servers found and how
/// many languages and countries the first one lists.
pub fn check() -> Result<(String, usize, usize), Error> {
    let agent = agent();
    for server in servers() {
        let l = lookups(&agent, &server);
        if !l.languages.is_empty() {
            return Ok((server, l.languages.len(), l.countries.len()));
        }
    }
    Err(Error("no Radio Browser server answered".into()))
}

/// Tell Radio Browser a listener started this station (`/json/url/<uuid>`): its popularity
/// ranking, which our lists sort by, is built from these. Counted once a day per station and
/// address. Blocking; tries the servers in random order.
pub fn count_click(uuid: &str) -> Result<(), Error> {
    let agent = agent();
    let mut last = Error("no Radio Browser server answered".into());
    for server in servers() {
        match get_bytes(&agent, &format!("https://{server}/json/url/{uuid}")) {
            Ok(_) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Three-letter codes some stations use, to the two-letter ones Radio Browser's list has.
fn two_letter(code: &str) -> &str {
    match code {
        "eng" => "en",
        "spa" => "es",
        "deu" | "ger" => "de",
        "fra" | "fre" => "fr",
        "ita" => "it",
        "por" => "pt",
        "rus" => "ru",
        "nld" | "dut" => "nl",
        "cmn" | "zho" | "chi" => "zh",
        "nor" | "nob" | "nno" => "no",
        "swe" => "sv",
        "dan" => "da",
        "pol" => "pl",
        "ara" => "ar",
        c => c,
    }
}

/// Title case for a language name ("english" -> "English").
fn title(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn keep(s: RbStation, look: &Lookups) -> Option<Fetched> {
    let langs = &look.languages;
    let name = s.name.trim().to_string();
    let url = if s.url_resolved.trim().is_empty() { s.url.trim().to_string() } else { s.url_resolved.trim().to_string() };
    if name.is_empty() || url.is_empty() {
        return None;
    }
    // Languages from the ISO codes (clean), else nothing: the free-text field has 600 spellings.
    let mut names: Vec<String> = Vec::new();
    for code in s.languagecodes.as_deref().unwrap_or("").split(',') {
        let code = code.trim().to_lowercase();
        if let Some(n) = langs.get(two_letter(&code)).or_else(|| langs.get(&code)) {
            let n = title(n);
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    let _ = s.language;
    Some(Fetched {
        uuid: s.stationuuid,
        name,
        url,
        country: look
            .countries
            .get(&s.countrycode.trim().to_uppercase())
            .cloned()
            .unwrap_or_else(|| s.country.trim().to_string()),
        languages: names.join(","),
        genres: super::genres_of(&s.tags),
        codec: s.codec,
        bitrate: s.bitrate,
        // Recent listeners (clicks in the last day) say more than votes, which are easily
        // stuffed; votes only break ties.
        popularity: s.clickcount.saturating_mul(4).saturating_add((s.votes / 1000).min(3)),
    })
}

/// Parse one page of `/json/stations`.
pub fn parse_page(bytes: &[u8], names: &Lookups) -> Result<(Vec<Fetched>, usize), Error> {
    let v: Vec<RbStation> = serde_json::from_slice(bytes).map_err(|e| Error(format!("station page: {e}")))?;
    let listed = v.len();
    Ok((v.into_iter().filter_map(|s| keep(s, names)).collect(), listed))
}

/// Read every working station, a page at a time, handing each page to `sink` (the database
/// writer) before reading the next. Tries the servers in random order. Returns how many
/// stations Radio Browser listed.
pub fn fetch_all(mut sink: impl FnMut(Vec<Fetched>) -> Result<(), Error>) -> Result<usize, Error> {
    let agent = agent();
    let mut last = Error("no Radio Browser server answered".into());
    for server in servers() {
        let names = lookups(&agent, &server);
        if names.languages.is_empty() || names.countries.is_empty() {
            warn!("Radio Browser {server}: no language or country list; trying the next server");
            continue;
        }
        let mut offset = 0;
        let result = (|| loop {
            let url = format!("https://{server}/json/stations?hidebroken=true&order=name&limit={PAGE}&offset={offset}");
            let bytes = get_bytes(&agent, &url)?;
            let (page, listed) = parse_page(&bytes, &names)?;
            debug!("Radio Browser {server}: {listed} stations at offset {offset} ({} bytes)", bytes.len());
            drop(bytes);
            sink(page)?;
            offset += listed;
            // a short page is the last one: no extra request for an empty one
            if listed < PAGE {
                return Ok(());
            }
        })();
        match result {
            Ok(()) => {
                info!("Radio Browser {server}: {offset} stations read");
                return Ok(offset);
            }
            Err(e) => {
                warn!("Radio Browser {server}: {e}");
                last = e;
            }
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_the_panel_needs() {
        let page = br#"[
          {"stationuuid":"a","name":" Deutschlandfunk ","url":"http://x","url_resolved":"http://y","country":"Old name","countrycode":"DE",
           "languagecodes":"de","language":"german","tags":"news,talk","codec":"MP3","bitrate":128,"votes":100,"clickcount":20,
           "favicon":"","geo_lat":null},
          {"stationuuid":"b","name":"","url":"http://z"},
          {"stationuuid":"c","name":"Mixed","url":"http://m","languagecodes":"eng,DE,xx","countrycode":"ZZ","country":"Elsewhere"}
        ]"#;
        let map = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let names = Lookups { languages: map(&[("de", "german"), ("en", "english")]), countries: map(&[("DE", "Germany")]) };
        let (v, listed) = parse_page(page, &names).unwrap();
        assert_eq!(listed, 3);
        assert_eq!(v.len(), 2, "a station without a name is dropped");
        assert_eq!(v[0].name, "Deutschlandfunk");
        assert_eq!(v[0].url, "http://y");
        assert_eq!(v[0].languages, "German");
        assert_eq!(v[0].popularity, 80);
        assert_eq!(v[0].genres, super::super::genres_of("news"));
        assert_eq!(v[1].languages, "English,German");
        assert_eq!(v[0].country, "Germany", "from the code");
        assert_eq!(v[1].country, "Elsewhere", "unknown code: the old field");
    }

    #[test]
    fn shuffle_keeps_every_server() {
        let mut v: Vec<u32> = (0..10).collect();
        shuffle(&mut v, 12345);
        let mut sorted = v.clone();
        sorted.sort();
        assert_eq!(sorted, (0..10).collect::<Vec<_>>());
        assert_ne!(v, sorted);
    }
}
