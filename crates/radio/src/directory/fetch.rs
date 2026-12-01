//! Read Radio Browser's station list.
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

/// Radio Browser servers to try, in order, when `all.api.radio-browser.info` cannot list them.
pub const FALLBACK_SERVERS: [&str; 2] = ["de1.api.radio-browser.info", "de2.api.radio-browser.info"];
pub const PAGE: usize = 10_000;
/// Radio Browser asks clients to say who they are.
pub const USER_AGENT: &str = concat!("neomaster/", env!("CARGO_PKG_VERSION"), " (BeoMaster 5)");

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
struct RbServer {
    name: String,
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

/// The API servers: `all.api.radio-browser.info`'s list, else [`FALLBACK_SERVERS`].
pub fn servers(agent: &ureq::Agent) -> Vec<String> {
    let listed: Vec<String> = get_bytes(agent, "http://all.api.radio-browser.info/json/servers")
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<RbServer>>(&b).ok())
        .map(|v| v.into_iter().map(|s| s.name).collect())
        .unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for s in listed.into_iter().chain(FALLBACK_SERVERS.iter().map(|s| s.to_string())) {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// ISO 639 code -> language name, from `/json/languages` (the name with most stations wins).
fn language_names(agent: &ureq::Agent, server: &str) -> HashMap<String, String> {
    let url = format!("http://{server}/json/languages?order=stationcount&reverse=true");
    let mut map = HashMap::new();
    if let Ok(v) =
        get_bytes(agent, &url).and_then(|b| serde_json::from_slice::<Vec<RbLanguage>>(&b).map_err(|e| Error(e.to_string())))
    {
        for l in v {
            if let Some(code) = l.iso_639.filter(|c| !c.is_empty()) {
                map.entry(code.to_lowercase()).or_insert(l.name);
            }
        }
    }
    map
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

fn keep(s: RbStation, langs: &HashMap<String, String>) -> Option<Fetched> {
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
        country: s.country.trim().to_string(),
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
pub fn parse_page(bytes: &[u8], langs: &HashMap<String, String>) -> Result<Vec<Fetched>, Error> {
    let v: Vec<RbStation> = serde_json::from_slice(bytes).map_err(|e| Error(format!("station page: {e}")))?;
    Ok(v.into_iter().filter_map(|s| keep(s, langs)).collect())
}

/// Read every working station, a page at a time, handing each page to `sink` (the database
/// writer) before reading the next. Returns how many stations there were.
pub fn fetch_all(mut sink: impl FnMut(Vec<Fetched>) -> Result<(), Error>) -> Result<usize, Error> {
    let agent = agent();
    let mut last = Error("no Radio Browser server answered".into());
    for server in servers(&agent) {
        let langs = language_names(&agent, &server);
        if langs.is_empty() {
            warn!("Radio Browser {server}: no language list; trying the next server");
            continue;
        }
        let mut total = 0;
        let result = (|| loop {
            let url = format!("http://{server}/json/stations?hidebroken=true&order=name&limit={PAGE}&offset={total}");
            let bytes = get_bytes(&agent, &url)?;
            let raw = bytes.len();
            let page = parse_page(&bytes, &langs)?;
            drop(bytes);
            let n = page.len();
            debug!("Radio Browser {server}: {n} stations at offset {total} ({raw} bytes)");
            sink(page)?;
            total += PAGE;
            if n == 0 || raw < 1000 {
                return Ok(());
            }
        })();
        match result {
            Ok(()) => {
                info!("Radio Browser {server}: directory read");
                return Ok(total);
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
          {"stationuuid":"a","name":" Deutschlandfunk ","url":"http://x","url_resolved":"http://y","country":"Germany",
           "languagecodes":"de","language":"german","tags":"news,talk","codec":"MP3","bitrate":128,"votes":100,"clickcount":20,
           "favicon":"","geo_lat":null},
          {"stationuuid":"b","name":"","url":"http://z"},
          {"stationuuid":"c","name":"Mixed","url":"http://m","languagecodes":"eng,DE,xx"}
        ]"#;
        let langs: HashMap<String, String> =
            [("de", "german"), ("en", "english")].into_iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let v = parse_page(page, &langs).unwrap();
        assert_eq!(v.len(), 2, "a station without a name is dropped");
        assert_eq!(v[0].name, "Deutschlandfunk");
        assert_eq!(v[0].url, "http://y");
        assert_eq!(v[0].languages, "German");
        assert_eq!(v[0].popularity, 80);
        assert_eq!(v[0].genres, super::super::genres_of("news"));
        assert_eq!(v[1].languages, "English,German");
    }
}
