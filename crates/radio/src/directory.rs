//! The N.RADIO station directory: Radio Browser's ~58,000 stations, kept on the BM5 so the
//! panel's GENRES, COUNTRIES, LANGUAGES and NAMES lists never wait on the network.
//!
//! Three steps, each cheap where it runs:
//!
//! - [`fetch`] (feature `directory`) pages through Radio Browser's API (`/json/stations`,
//!   10,000 working stations a page, plain HTTP) and keeps only what the panel needs.
//! - [`db`] (feature `directory`) writes them to SQLite in one transaction into a new file and
//!   renames it over the old one, so a refresh never leaves a half-written directory. On the
//!   panel side it reads the file back in one sorted pass into a [`Directory`].
//! - [`Directory`] is the in-memory form the UI browses: station names and URIs, and per genre,
//!   country and language the station indices, most popular first. Building it is a single
//!   pass over the rows; no list is computed while the wheel turns.
//!
//! Genres are the stock N.RADIO's 29 (from the BM5's `nradio.db` `genre` table), matched from
//! Radio Browser's free-form tags by [`genres_of`].

/// The stock genre names, in the stock database's order (alphabetical). Bit `i` of a station's
/// genre mask is `GENRES[i]`.
pub const GENRES: [&str; 29] = [
    "Children-Kids",
    "Classical",
    "College",
    "Comedy",
    "Country",
    "Decades",
    "Education",
    "Electronic Dance",
    "Folk",
    "Freeform-Eclectic",
    "Hip-Hop Rap",
    "Jazz",
    "Light-Easy",
    "Musicals",
    "News",
    "Oldies",
    "Pop",
    "PublicCommunity",
    "Radio Drama/Story",
    "Reggae",
    "Religion",
    "ReligiousMusic",
    "Rock",
    "SeasonalHoliday",
    "Soundtracks",
    "Sports",
    "Top 40",
    "Urban",
    "WorldTraditional",
];

/// Tag words that put a station in a genre (index into [`GENRES`]). A tag matches when it is one
/// of these, or when one of its words is (so "classic rock" and "rock nacional" are Rock).
const TAG_WORDS: &[(usize, &[&str])] = &[
    (0, &["children", "kids", "kinder", "kinderradio", "enfants", "infantil", "family"]),
    (1, &["classical", "klassik", "classique", "clasica", "clásica", "classica", "opera", "baroque", "symphony", "orchestra"]),
    (2, &["college", "university", "campus", "student", "universitaria"]),
    (3, &["comedy", "humor", "humour", "comedia"]),
    (4, &["country", "bluegrass", "americana"]),
    (5, &["50s", "60s", "70s", "80s", "90s", "2000s", "00s", "80's", "70's", "90's", "60's", "decades"]),
    (6, &["education", "educational", "educativa", "learning", "science"]),
    (
        7,
        &[
            "electronic",
            "dance",
            "house",
            "techno",
            "trance",
            "edm",
            "electro",
            "dnb",
            "drum and bass",
            "dubstep",
            "club",
            "electronica",
        ],
    ),
    (8, &["folk", "singer-songwriter", "volksmusik"]),
    (9, &["eclectic", "freeform", "variety", "various", "variada"]),
    (10, &["hip hop", "hiphop", "hip-hop", "rap", "trap"]),
    (11, &["jazz", "swing", "bebop", "bossa nova"]),
    (12, &["easy listening", "lounge", "chillout", "chill", "relax", "relaxing", "ambient", "smooth", "soft", "instrumental"]),
    (13, &["musicals", "musical", "broadway", "show tunes", "showtunes"]),
    (
        14,
        &[
            "news",
            "talk",
            "information",
            "noticias",
            "nachrichten",
            "info",
            "politics",
            "news talk",
            "talk radio",
            "radio hablada",
        ],
    ),
    (15, &["oldies", "classic hits", "retro", "golden", "nostalgia", "recuerdo"]),
    (16, &["pop", "adult contemporary", "hot adult contemporary"]),
    (17, &["public radio", "community radio", "community", "npr", "public", "bbc"]),
    (18, &["drama", "audiobook", "audiobooks", "hörspiel", "stories", "storytelling", "story", "radio drama"]),
    (19, &["reggae", "ska", "dancehall", "dub"]),
    (20, &["religion", "religious", "islam", "islamic", "quran", "catholic", "church", "sermon", "bible", "spiritual"]),
    (21, &["gospel", "christian", "worship", "praise", "ccm", "christian music"]),
    (22, &["rock", "metal", "alternative", "indie", "punk", "grunge", "hard rock", "classic rock"]),
    (23, &["christmas", "xmas", "holiday", "weihnachten", "navidad", "noel"]),
    (24, &["soundtrack", "soundtracks", "film", "movie", "movies", "score", "game music", "anime"]),
    (25, &["sport", "sports", "football", "soccer", "deportes", "sport radio"]),
    (26, &["top 40", "top40", "hits", "top hits", "charts", "chart", "mainstream", "chr"]),
    (27, &["rnb", "r&b", "soul", "funk", "urban", "r'n'b"]),
    (
        28,
        &[
            "world",
            "world music",
            "traditional",
            "latin",
            "salsa",
            "cumbia",
            "regional mexican",
            "schlager",
            "celtic",
            "african",
            "arabic",
            "bollywood",
            "greek",
            "balkan",
            "flamenco",
            "tango",
            "ethnic",
        ],
    ),
];

/// The genre mask for a station's comma-separated Radio Browser tags.
pub fn genres_of(tags: &str) -> u32 {
    let mut mask = 0u32;
    for tag in tags.split(',') {
        let tag = tag.trim().to_lowercase();
        if tag.is_empty() {
            continue;
        }
        for (g, words) in TAG_WORDS {
            let hit = words.iter().any(|w| tag == *w || (!w.contains(' ') && tag.split([' ', '-', '/']).any(|t| t == *w)));
            if hit {
                mask |= 1 << g;
            }
        }
    }
    mask
}

/// The key a station name sorts by: lower case, leading punctuation and spaces dropped.
pub fn sort_key(name: &str) -> String {
    name.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// One station as the panel lists and plays it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirStation {
    pub name: Box<str>,
    /// Radio Browser's station UUID.
    pub uuid: Box<str>,
    /// The stream, for when Music Assistant's Radio Browser provider is off.
    pub url: Box<str>,
    pub country: Box<str>,
}

impl DirStation {
    /// What Music Assistant plays: its Radio Browser provider's item for this station.
    pub fn uri(&self) -> String {
        format!("radiobrowser://radio/{}", self.uuid)
    }
}

/// A genre, country or language and its stations (indices into [`Directory::stations`]),
/// most popular first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Category {
    pub name: String,
    pub stations: Vec<u32>,
}

/// The directory as the panel browses it. Stations are in name order, so NAMES is simply
/// `0..stations.len()`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directory {
    pub stations: Vec<DirStation>,
    /// Non-empty genres, in [`GENRES`] order.
    pub genres: Vec<Category>,
    /// By name.
    pub countries: Vec<Category>,
    /// By name.
    pub languages: Vec<Category>,
    /// When Radio Browser was read (seconds since the epoch), 0 if unknown.
    pub fetched: u64,
}

/// One row as [`Directory::build`] takes it, in name order.
pub struct Row {
    pub station: DirStation,
    pub genres: u32,
    /// Comma-separated language names.
    pub languages: String,
    /// Higher is more popular (Radio Browser's recent clicks, then votes).
    pub popularity: u32,
}

impl Directory {
    /// Build the lists from rows already sorted by name: one pass, then one sort per category.
    pub fn build(rows: impl IntoIterator<Item = Row>, fetched: u64) -> Directory {
        use std::collections::HashMap;
        let mut stations = Vec::new();
        let mut pop = Vec::new();
        let mut genres: Vec<Vec<u32>> = vec![Vec::new(); GENRES.len()];
        let mut countries: HashMap<Box<str>, Vec<u32>> = HashMap::new();
        let mut languages: HashMap<String, Vec<u32>> = HashMap::new();
        for r in rows {
            let i = stations.len() as u32;
            for (g, list) in genres.iter_mut().enumerate() {
                if r.genres & (1 << g) != 0 {
                    list.push(i);
                }
            }
            if !r.station.country.is_empty() {
                countries.entry(r.station.country.clone()).or_default().push(i);
            }
            for l in r.languages.split(',').map(str::trim).filter(|l| !l.is_empty()) {
                languages.entry(l.to_string()).or_default().push(i);
            }
            pop.push(r.popularity);
            stations.push(r.station);
        }
        let by_pop = |mut v: Vec<u32>| {
            // stable: equal popularity keeps name order
            v.sort_by_key(|i| std::cmp::Reverse(pop[*i as usize]));
            v
        };
        let named = |m: Vec<(String, Vec<u32>)>| {
            let mut v: Vec<Category> = m.into_iter().map(|(name, s)| Category { name, stations: by_pop(s) }).collect();
            v.sort_by_key(|c| sort_key(&c.name));
            v
        };
        let countries = named(countries.into_iter().map(|(k, v)| (k.into(), v)).collect());
        let languages = named(languages.into_iter().collect());
        let genres = genres
            .into_iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(g, s)| Category { name: GENRES[g].to_string(), stations: by_pop(s) })
            .collect();
        Directory { stations, genres, countries, languages, fetched }
    }

    pub fn is_empty(&self) -> bool {
        self.stations.is_empty()
    }

    /// The station Music Assistant plays as `uri` (`radiobrowser://radio/<uuid>`), with its
    /// first genre (in [`GENRES`] order), for what link rooms are told. A linear scan: call it
    /// when a station starts, not per frame.
    pub fn lookup(&self, uri: &str) -> Option<(&DirStation, Option<&str>)> {
        let uuid = uri.strip_prefix("radiobrowser://radio/")?;
        let i = self.stations.iter().position(|s| &*s.uuid == uuid)?;
        let genre = self.genres.iter().find(|g| g.stations.contains(&(i as u32))).map(|g| g.name.as_str());
        Some((&self.stations[i], genre))
    }
}

#[cfg(feature = "directory")]
pub mod db;
#[cfg(feature = "directory")]
pub mod fetch;

#[cfg(test)]
mod tests {
    use super::*;

    fn bit(name: &str) -> u32 {
        1 << GENRES.iter().position(|g| *g == name).unwrap()
    }

    #[test]
    fn tags_map_to_the_stock_genres() {
        assert_eq!(genres_of("classic rock, 70s"), bit("Rock") | bit("Decades"));
        assert_eq!(genres_of("News, Talk"), bit("News"));
        assert_eq!(genres_of("deep house,techno"), bit("Electronic Dance"));
        assert_eq!(genres_of("hip-hop"), bit("Hip-Hop Rap"));
        assert_eq!(genres_of("public radio,npr"), bit("PublicCommunity"));
        assert_eq!(genres_of("moi merino,estación"), 0);
        assert_eq!(genres_of(""), 0);
        // whole words only: "popular" is not Pop, "rockabilly" is not Rock
        assert_eq!(genres_of("popular,rockabilly"), 0);
    }

    #[test]
    fn lists_are_built_in_one_pass() {
        let row = |name: &str, country: &str, langs: &str, genres: u32, pop: u32| Row {
            station: DirStation { name: name.into(), uuid: name.into(), url: "".into(), country: country.into() },
            genres,
            languages: langs.into(),
            popularity: pop,
        };
        let d = Directory::build(
            vec![
                row("Bayern 3", "Germany", "German", bit("Pop"), 10),
                row("Deutschlandfunk", "Germany", "German", bit("News"), 500),
                row("NRK P1", "Norway", "Norwegian", bit("Pop") | bit("News"), 50),
            ],
            7,
        );
        assert_eq!(d.genres.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["News", "Pop"]);
        assert_eq!(d.genres[0].stations, [1, 2], "most popular first");
        assert_eq!(d.genres[1].stations, [2, 0]);
        assert_eq!(d.countries[0].name, "Germany");
        assert_eq!(d.countries[0].stations, [1, 0]);
        assert_eq!(d.languages.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["German", "Norwegian"]);
        assert_eq!(d.stations[1].uri(), "radiobrowser://radio/Deutschlandfunk");
        assert_eq!(d.fetched, 7);
    }
}
