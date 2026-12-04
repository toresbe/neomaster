//! neomaster's panel UI: the stock grammar, as captured on 27 Nov 2026. The pointer picks the
//! view, the menu wheel moves within it, LEFT drills in, RIGHT backs out, GO acts; a long GO opens
//! the context menu while held.
//!
//! [`Ui`] is plain state. [`Ui::input`] and [`Ui::tick`] change it and return [`Effect`]s for the
//! core to carry out (click the panel, play something, set the volume); [`Ui::scene`] turns it
//! into a [`render::Scene`] (the layout is in `draw.rs`). Nothing here blocks or touches a device.

pub mod arc;
pub mod assets;
mod draw;
pub mod fake;
pub mod idle;
pub mod library;
pub mod motion;
pub mod settings_menu;
pub mod text;
pub mod volume;
pub mod wheel;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bs5_panel::{Button, Input};
use render::{Color, Image, Scene};

pub use assets::Assets;
pub use idle::IdleConfig;
use idle::{Idle, IdleAction};
pub use library::{Cover, CoverSource, Library, NowPlaying, PlayRequest, Queue, QueueEntry};

/// A monotonic timestamp, as a duration since an arbitrary fixed epoch.
pub type Time = Duration;

/// What the UI asks the rest of neomaster to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// One panel click (a list row, or the pointer crossing a zone).
    Click,
    /// Replace the play queue with this and play it.
    Play(PlayRequest),
    /// Append these (artist, album or track URIs) to the play queue.
    Enqueue(Vec<String>),
    /// Jump to this entry of the play queue.
    PlayQueueIndex(usize),
    /// Transport on the now-playing view: GO, LEFT, RIGHT.
    Transport(Transport),
    /// Absolute volume 0..=90, as the PC2 takes it.
    Volume(u8),
    SelectSource(&'static str),
    /// Blank-screen standby (false: LED on, backlight off) or wake (true: LED off, backlight on).
    Backlight(bool),
    /// Still blanked: turn the panel LED on again (the stock 10 s refresh).
    LedRefresh,
    /// Blank-screen standby stops local playback (stock `EnterBlankStandby`).
    StopLocalPlayback,
    /// The keyboard's standby key (the panel itself has none; see the open questions).
    Standby,
    /// The SETTINGS menu opened: the core should refresh [`Ui::set_facts`].
    SettingsOpened,
    /// Play this N.RADIO favourite (GO on a numbered slot of FAVOURITES).
    PlayPreset(u8),
    /// Long GO on a station, released on slot `number` of the ADD TO menu: that favourite is now
    /// this station (stock: nothing goes on the Masterlink).
    SetFavourite {
        number: u8,
        station: StationPick,
    },
    /// Play this station from the N.RADIO directory (GENRES, COUNTRIES, LANGUAGES, NAMES).
    PlayStation(StationPick),
    /// A choice was made in the SETTINGS menu: these are the settings now. The core saves them
    /// and applies what changed.
    SettingsChanged(Box<settings::Settings>),
}

/// A directory station picked on the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationPick {
    pub name: String,
    /// Music Assistant's item (`radiobrowser://radio/<uuid>`).
    pub uri: String,
    /// The stream itself, if Music Assistant cannot play the item.
    pub url: String,
}

/// What the panel's buttons do on the now-playing view (Tore's ask after the first BM5 test:
/// GO plays and pauses, LEFT and RIGHT step tracks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    PlayPause,
    /// A long GO on now-playing (stock: pauses, and now-playing shows PAUSE).
    Pause,
    Previous,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    NowPlaying,
    List,
    Covers,
    Menu,
    /// A two-column key/value page (SYSTEM INFO, NETWORK INFO).
    Info,
}

/// A pointer zone. Zones run from the bottom of the arc to the top: now-playing below the arc,
/// the labelled views, now-playing above it. The labelled ones sit at the stock label angles for
/// their count and the beam picks the nearest ([`arc`]).
#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub name: &'static str,
    pub kind: ViewKind,
    root: Root,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Root {
    None,
    Queue,
    Favourites,
    Titles,
    Albums,
    Artists,
    Covers,
    Mode,
    /// N.RADIO's FAVOURITES: the four colour lists, then the numbered slots.
    RadioFavourites,
    /// The N.RADIO directory by genre, country, language, and all stations by name.
    RadioGenres,
    RadioCountries,
    RadioLanguages,
    RadioNames,
    /// A SETTINGS section; its content is [`settings::menu`]'s.
    Settings(settings::menu::SectionId),
}

/// N.MUSIC as captured: now-playing at both ends, the lists in between.
pub fn n_music_zones() -> Vec<Zone> {
    use ViewKind::*;
    let z = |name, kind, root| Zone { name, kind, root };
    vec![
        z("NOW PLAYING", NowPlaying, Root::None),
        z("QUEUE", List, Root::Queue),
        z("FAVOURITES", List, Root::Favourites),
        z("TITLES", List, Root::Titles),
        z("ALBUMS", List, Root::Albums),
        z("ARTISTS", List, Root::Artists),
        z("COVERS", Covers, Root::Covers),
        z("MODE", Menu, Root::Mode),
        z("NOW PLAYING", NowPlaying, Root::None),
    ]
}

/// N.RADIO as captured (shot 0082, 2 Dec run): top to bottom MODE, GENRES, LANGUAGES,
/// COUNTRIES, NAMES, FAVOURITES; now-playing at both ends.
pub fn n_radio_zones() -> Vec<Zone> {
    use ViewKind::*;
    let z = |name, kind, root| Zone { name, kind, root };
    vec![
        z("NOW PLAYING", NowPlaying, Root::None),
        z("FAVOURITES", List, Root::RadioFavourites),
        z("NAMES", List, Root::RadioNames),
        z("COUNTRIES", List, Root::RadioCountries),
        z("LANGUAGES", List, Root::RadioLanguages),
        z("GENRES", List, Root::RadioGenres),
        z("MODE", Menu, Root::Mode),
        z("NOW PLAYING", NowPlaying, Root::None),
    ]
}

/// A.AUX as captured (C14, 2 Dec run): only MODE on the arc, now-playing at both ends.
pub fn a_aux_zones() -> Vec<Zone> {
    use ViewKind::*;
    let z = |name, kind, root| Zone { name, kind, root };
    vec![z("NOW PLAYING", NowPlaying, Root::None), z("MODE", Menu, Root::Mode), z("NOW PLAYING", NowPlaying, Root::None)]
}

/// The zone sets a source puts on the arc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZoneSet {
    Music,
    Radio,
    Aux,
    Settings,
}

/// A pointer value that shows zone `i` of `zones`: the bottom or top end for now-playing, the
/// label's own angle for the others.
pub fn zone_pointer(zones: &[Zone], i: usize) -> u8 {
    let labelled: Vec<usize> = (0..zones.len()).filter(|z| zones[*z].kind != ViewKind::NowPlaying).collect();
    match labelled.iter().position(|z| *z == i) {
        Some(k) => arc::pointer_at(arc::label_angles(labelled.len())[labelled.len() - 1 - k]),
        None if i == 0 => 0,
        None => arc::TOP,
    }
}

/// SETTINGS: the normal menu's 7 sections or the hidden menu's 9, with MODE above them and
/// now-playing at both ends. The stock label angles put the hidden menu's sections exactly at
/// the pointer positions captured there (84 SYSTEM INFO, 79 SYSTEM SETTINGS, 75 MAINTENANCE, 71
/// and 66 MUSIC SERVICES, 61 SERVICE SETTINGS, 56 and 52 PRODUCT INFO, 46 NETWORK INFO, 41
/// NETWORK SETTINGS, 36 ROLES).
pub fn settings_zones(hidden: bool) -> Vec<Zone> {
    use settings::menu::SectionId::*;
    use ViewKind::*;
    let sections: &[settings::menu::SectionId] = if hidden {
        &[
            Roles,
            NetworkSettings,
            NetworkInfo,
            ProductInfo,
            ServiceSettings,
            MusicServices,
            Maintenance,
            SystemSettings,
            SystemInfo,
        ]
    } else {
        &[Roles, NetworkInfo, ServiceSettings, MusicServices, Maintenance, SystemSettings, SystemInfo]
    };
    let mut v = vec![Zone { name: "NOW PLAYING", kind: NowPlaying, root: Root::None }];
    for &id in sections {
        let kind = if matches!(id, SystemInfo | ProductInfo | NetworkInfo) { Info } else { Menu };
        v.push(Zone { name: id.title(), kind, root: Root::Settings(id) });
    }
    v.push(Zone { name: "MODE", kind: Menu, root: Root::Mode });
    v.push(Zone { name: "NOW PLAYING", kind: NowPlaying, root: Root::None });
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Artist(usize),
    Album(usize),
    Track(usize),
    /// An entry of the play queue (index into the queue).
    Queued(usize),
    /// The QUEUE view's first row (stock: PREVIOUS QUEUE, above the queue itself).
    PreviousQueue,
    Label(&'static str),
    Source(&'static str),
    /// A numbered N.RADIO favourite slot, filled or empty (1..=99).
    Slot(u8),
    /// A genre, country or language of the N.RADIO directory (index into its list).
    RadioGroup(RadioList, u32),
    /// A station of the N.RADIO directory (index into its stations).
    Station(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RadioList {
    Genres,
    Countries,
    Languages,
}

struct Level {
    items: Vec<Item>,
    cursor: usize,
    /// Where the list is drawn, easing towards `cursor`.
    scroll: f32,
    /// Sorted by name, so the wheel shows the first letter while it turns.
    alphabetical: bool,
    /// Tracks show their number ("N - title"): the album and track lists, not TITLES.
    numbered: bool,
}

impl Level {
    fn new(items: Vec<Item>) -> Level {
        Level { items, cursor: 0, scroll: 0.0, alphabetical: false, numbered: false }
    }

    /// The same list with the cursor (and the drawn position) on row `i`.
    fn at(mut self, i: usize) -> Level {
        self.cursor = i.min(self.items.len().saturating_sub(1));
        self.scroll = self.cursor as f32;
        self
    }
}

/// Art cache keys: an atlas slot, or a sleeve generated from an average colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ArtKey {
    Slot(u32),
    Rgb(u32),
}

/// The long-GO menu: four colour favourites, ADD TO QUEUE (where it opens), then playlists.
const CONTEXT_ENTRIES: [&str; 10] = ["RED", "GREEN", "YELLOW", "BLUE", "ADD TO  QUEUE", "01", "02", "03", "04", "05"];
const CONTEXT_DEFAULT: usize = 4;

/// Which long-GO menu is open.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ContextKind {
    /// N.MUSIC's: [`CONTEXT_ENTRIES`].
    Music,
    /// N.RADIO's ADD TO on a station: the numbered favourite slots, opening on 01; releasing GO
    /// puts the station in the slot under the cursor.
    AddTo(StationPick),
}

/// How many numbered slots FAVOURITES and ADD TO show: the highest one in use and one more, at
/// least [`MIN_SLOTS`] (the stock showed 01-08 and more below; its exact count is not captured).
const MIN_SLOTS: u8 = 10;

/// What plays from outside the library (AirPlay): the now-playing view shows this instead of
/// the library's track while it is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct External {
    /// The source's name, e.g. "AIRPLAY".
    pub source: String,
    /// Who is playing, e.g. a phone's name; may be empty.
    pub from: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The cover, ideally [`COVER_SIZE`] square (it is scaled to fit).
    pub cover: Option<Arc<Image>>,
    pub paused: bool,
}

/// The now-playing cover's size on screen, in pixels.
pub const COVER_SIZE: u32 = 512;
/// The MODE list when no settings say otherwise ([`Ui::set_settings`] relabels it).
const SOURCES: [&str; 4] = ["N.MUSIC", "N.RADIO", "A.AUX", "SETTINGS"];

/// A change of view: the old content fades out, the screen stays black, the new content fades
/// in (measured on the stock UI at 60 fps: about 100 ms, 230 ms and 100 ms).
#[derive(Clone, Copy, Debug)]
struct Switch {
    /// The zone whose content fades out (None after the zone set changed).
    from: Option<usize>,
    start: Time,
}

pub const FADE_OUT: Duration = Duration::from_millis(100);
pub const FADE_BLACK: Duration = Duration::from_millis(230);
pub const FADE_IN: Duration = Duration::from_millis(100);
/// How long the volume arc stays after the last change, then how long it takes to fade (stock).
const VOLUME_HOLD: Duration = volume::HOLD;
const VOLUME_FADE: Duration = volume::FADE_OUT;
/// How long the wheel's letter stays after the last step.
const LETTER_HOLD: Duration = Duration::from_millis(1000);

pub struct Ui {
    lib: Library,
    assets: Assets,
    font: render::Font,
    /// Covers made into images so far (atlas slots, colour sleeves).
    art: HashMap<ArtKey, Arc<Image>>,
    zones: Vec<Zone>,
    /// One navigation stack per zone, so leaving a zone and coming back returns to the same place.
    stacks: Vec<Vec<Level>>,
    /// The pointer as the stock uses it: the panel's value snapped at the ends ([`arc::snap`]).
    pointer: u8,
    /// The panel's last pointer value, for the snapping's hysteresis.
    pointer_raw: u8,
    /// The beam's angle as drawn (radians, up is positive), easing towards the pointer's.
    beam: f32,
    beam_glow: arc::BeamGlow,
    /// The menu wheel's part-turn (stock units, see [`wheel`]).
    menu_wheel: wheel::MenuWheel,
    /// The wheel lab (`--wheel-lab`): LEFT and RIGHT cycle the motion models instead of
    /// navigating, and the active one's name is drawn. Off in the normal UI.
    lab: bool,
    /// How the wheel moves lists: [`motion::DEFAULT`], or whichever the lab picked.
    motion: motion::Motion,
    queue: Vec<QueueEntry>,
    /// Music Assistant's index of `queue[0]`, and the entry playing now.
    queue_first: usize,
    queue_current: Option<usize>,
    /// No source picked since boot (or since the room let go of us): the arc's label follows
    /// the pointer, but the view stays the MODE list (2 Dec run, shots 0304-0312).
    no_source: bool,
    /// The directory list an N.RADIO station was picked from, and where in it: LEFT and RIGHT
    /// on now-playing step through it (C7). `None`: the favourites, which the core steps.
    radio_list: Option<(Vec<u32>, usize)>,
    now: Option<NowPlaying>,
    external: Option<External>,
    /// A source with nothing to show but its name (A.AUX): now-playing shows only that.
    plain_source: Option<String>,
    volume: u8,
    volume_shown_until: Time,
    /// The volume wheel's part-step (see [`volume`]).
    volume_wheel: volume::VolumeWheel,
    /// False when the room's master owns the volume (link source): the arc then shows full, as
    /// the stock does when it cannot know the level.
    volume_known: bool,
    /// The arc's level when it last started moving, and when; when the arc last appeared.
    volume_level_from: f32,
    volume_level_at: Time,
    volume_shown_since: Time,
    /// Long GO: the context menu, open while GO is held (the row under the cursor).
    context: Option<usize>,
    context_kind: ContextKind,
    context_scroll: f32,
    go_long: bool,
    last_step: Time,
    last_frame: Option<Time>,
    switch: Option<Switch>,
    /// The return timer fired (or a first standby press): the view shows now-playing until the
    /// pointer moves.
    idle_now_playing: bool,
    /// Return to now-playing, the standby tick and blank-screen standby, as the stock UI does.
    idle: Idle,
    /// The MODE list, top to bottom.
    sources: Vec<&'static str>,
    /// The MODE label of the N.RADIO slot (N.RADIO, or RADIO when renamed).
    radio_source: &'static str,
    /// N.RADIO's presets: number and name, by number.
    presets: Vec<(u8, String)>,
    /// The N.RADIO station directory (empty until loaded).
    radio_dir: Arc<radio::directory::Directory>,
    /// The SETTINGS menu and the settings it shows.
    settings_menu: settings_menu::SettingsMenu,
}

pub const MAX_VOLUME: u8 = 90;

impl Ui {
    /// The UI with the drawn assets and the bundled face; see [`Ui::with_assets`].
    pub fn new(lib: Library) -> Ui {
        Ui::with_assets(lib, Assets::builtin())
    }

    pub fn with_assets(lib: Library, assets: Assets) -> Ui {
        let zones = n_music_zones();
        let mut ui = Ui {
            lib,
            font: assets.font(),
            assets,
            art: HashMap::new(),
            stacks: Vec::new(),
            zones,
            pointer: 64,
            pointer_raw: 64,
            beam: arc::angle(64),
            beam_glow: arc::BeamGlow::default(),
            menu_wheel: wheel::MenuWheel::default(),
            lab: false,
            motion: motion::Motion::new(motion::DEFAULT),
            queue: Vec::new(),
            queue_first: 0,
            queue_current: None,
            no_source: true,
            radio_list: None,
            now: None,
            external: None,
            plain_source: None,
            volume: 34, // stock default
            volume_shown_until: Time::ZERO,
            volume_wheel: volume::VolumeWheel::default(),
            volume_known: true,
            volume_level_from: 0.0,
            volume_level_at: Time::ZERO,
            volume_shown_since: Time::ZERO,
            context: None,
            context_kind: ContextKind::Music,
            context_scroll: CONTEXT_DEFAULT as f32,
            go_long: false,
            last_step: Time::ZERO,
            last_frame: None,
            switch: None,
            idle_now_playing: false,
            idle: Idle::new(IdleConfig::default(), Time::ZERO),
            sources: SOURCES.to_vec(),
            radio_source: "N.RADIO",
            presets: Vec::new(),
            radio_dir: Arc::default(),
            settings_menu: settings_menu::SettingsMenu::default(),
        };
        ui.reset_stacks();
        ui
    }

    pub fn assets(&self) -> &Assets {
        &self.assets
    }

    fn reset_stacks(&mut self) {
        self.stacks = (0..self.zones.len()).map(|i| vec![self.root_level(self.zones[i].root)]).collect();
    }

    fn root_level(&self, root: Root) -> Level {
        let lib = &self.lib;
        let sorted = |mut l: Level| {
            l.alphabetical = true;
            l
        };
        match root {
            Root::None => Level::new(vec![]),
            Root::Queue => {
                let items = std::iter::once(Item::PreviousQueue).chain((0..self.queue.len()).map(Item::Queued)).collect();
                // on the track playing, the row after PREVIOUS QUEUE
                Level::new(items).at(self.queue_current.map_or(0, |c| c + 1))
            }
            Root::Favourites => {
                Level::new(["RED", "GREEN", "YELLOW", "BLUE", "RECENTLY ADDED"].into_iter().map(Item::Label).collect())
            }
            Root::Titles => {
                let mut t: Vec<usize> = (0..lib.tracks.len()).collect();
                t.sort_by(|a, b| lib.tracks[*a].sort.cmp(&lib.tracks[*b].sort));
                sorted(Level::new(t.into_iter().map(Item::Track).collect()))
            }
            Root::Albums | Root::Covers => {
                let l = Level::new(lib.albums_in_order().into_iter().map(Item::Album).collect());
                if root == Root::Albums {
                    sorted(l)
                } else {
                    l
                }
            }
            Root::Artists => {
                let mut a: Vec<usize> = (0..lib.artists.len()).collect();
                a.sort_by(|x, y| lib.artists[*x].sort.cmp(&lib.artists[*y].sort));
                sorted(Level::new(a.into_iter().map(Item::Artist).collect()))
            }
            Root::Mode => Level::new(self.sources.iter().copied().map(Item::Source).collect()),
            Root::RadioFavourites => Level::new(
                ["RED", "GREEN", "YELLOW", "BLUE"]
                    .into_iter()
                    .map(Item::Label)
                    .chain((1..=self.slot_count()).map(Item::Slot))
                    .collect(),
            ),
            Root::RadioGenres => {
                Level::new((0..self.radio_dir.genres.len() as u32).map(|i| Item::RadioGroup(RadioList::Genres, i)).collect())
            }
            Root::RadioCountries => sorted(Level::new(
                (0..self.radio_dir.countries.len() as u32).map(|i| Item::RadioGroup(RadioList::Countries, i)).collect(),
            )),
            Root::RadioLanguages => sorted(Level::new(
                (0..self.radio_dir.languages.len() as u32).map(|i| Item::RadioGroup(RadioList::Languages, i)).collect(),
            )),
            // the directory's stations are stored in name order
            Root::RadioNames => sorted(Level::new((0..self.radio_dir.stations.len() as u32).map(Item::Station).collect())),
            // the settings sections keep their own place (settings_menu)
            Root::Settings(_) => Level::new(vec![]),
        }
    }

    /// The zone whose view shows: the pointer's, or MODE before any source is picked.
    fn zone_index(&self) -> usize {
        if self.no_source {
            if let Some(m) = self.zones.iter().position(|z| z.root == Root::Mode) {
                return m;
            }
        }
        self.pointer_zone()
    }

    /// The zone the pointer picks (the label lit on the arc).
    fn pointer_zone(&self) -> usize {
        if self.idle_now_playing {
            return 0;
        }
        self.zone_at(self.pointer)
    }

    /// The zone the stock UI shows with the (snapped) pointer at `p`: now-playing once the beam is
    /// off the arc, otherwise the label nearest the beam.
    fn zone_at(&self, p: u8) -> usize {
        let a = arc::angle(p);
        let labelled = self.labelled_zones();
        if labelled.is_empty() || a < arc::BELOW_ARC {
            return 0;
        }
        if a > arc::ABOVE_ARC {
            return self.zones.len() - 1;
        }
        // labels are listed top first, zones bottom first
        let from_top = arc::label_index(a, arc::label_angles(labelled.len()));
        labelled[labelled.len() - 1 - from_top]
    }

    /// The zones with a label on the arc, bottom first.
    fn labelled_zones(&self) -> Vec<usize> {
        (0..self.zones.len()).filter(|i| self.zones[*i].kind != ViewKind::NowPlaying).collect()
    }

    /// The panel's pointer value as the stock uses it, after `raw` arrives.
    fn snapped(&self, raw: u8) -> u8 {
        arc::snap(raw, self.pointer_raw)
    }

    fn set_pointer(&mut self, raw: u8) {
        self.pointer = self.snapped(raw);
        self.pointer_raw = raw;
    }

    pub fn zone(&self) -> &Zone {
        &self.zones[self.zone_index()]
    }

    fn level_mut(&mut self) -> Option<&mut Level> {
        let z = self.zone_index();
        if matches!(self.zones[z].kind, ViewKind::NowPlaying | ViewKind::Info) {
            return None;
        }
        self.stacks[z].last_mut()
    }

    fn level(&self) -> Option<&Level> {
        self.level_of(self.zone_index())
    }

    fn level_of(&self, z: usize) -> Option<&Level> {
        if matches!(self.zones[z].kind, ViewKind::NowPlaying | ViewKind::Info) {
            return None;
        }
        self.stacks[z].last()
    }

    fn label(&self, item: Item) -> String {
        match item {
            Item::Artist(a) => self.lib.artists[a].name.clone(),
            Item::Album(a) => self.lib.albums[a].title.clone(),
            Item::Track(t) => self.lib.tracks[t].title.clone(),
            Item::Queued(q) => self.queue.get(q).map(|e| text::numbered(e.number, &e.title)).unwrap_or_default(),
            Item::PreviousQueue => "PREVIOUS QUEUE".to_string(),
            Item::Label(s) | Item::Source(s) => s.to_string(),
            Item::Slot(n) => self.slot_label(n),
            Item::RadioGroup(l, i) => self.radio_group(l, i).map(|c| c.name.clone()).unwrap_or_default(),
            Item::Station(i) => self.radio_dir.stations.get(i as usize).map(|s| s.name.to_string()).unwrap_or_default(),
        }
    }

    /// A row as a list shows it: tracks numbered in the album and track lists.
    fn row_label(&self, level: &Level, item: Item) -> String {
        match item {
            Item::Track(t) if level.numbered => text::numbered(self.lib.tracks[t].number, &self.lib.tracks[t].title),
            _ => self.label(item),
        }
    }

    /// A favourite slot as FAVOURITES and ADD TO show it: "01 BBC World Service", or only
    /// "01" while empty.
    fn slot_label(&self, n: u8) -> String {
        match self.presets.iter().find(|(p, _)| *p == n) {
            Some((_, name)) => format!("{n:02} {name}"),
            None => format!("{n:02}"),
        }
    }

    fn slot_count(&self) -> u8 {
        let highest = self.presets.iter().map(|(n, _)| *n).max().unwrap_or(0);
        highest.saturating_add(1).clamp(MIN_SLOTS, radio::presets::MAX_NUMBER)
    }

    fn radio_group(&self, list: RadioList, i: u32) -> Option<&radio::directory::Category> {
        let d = &self.radio_dir;
        match list {
            RadioList::Genres => d.genres.get(i as usize),
            RadioList::Countries => d.countries.get(i as usize),
            RadioList::Languages => d.languages.get(i as usize),
        }
    }

    /// The Music Assistant URI of a browsable item.
    fn uri_of(&self, item: Item) -> Option<&str> {
        match item {
            Item::Artist(a) => Some(&self.lib.artists[a].uri),
            Item::Album(a) => Some(&self.lib.albums[a].uri),
            Item::Track(t) => Some(&self.lib.tracks[t].uri),
            Item::Queued(q) => self.queue.get(q).and_then(|e| e.uri.as_deref()),
            _ => None,
        }
    }

    /// The arc shows N.RADIO's zones.
    pub fn in_radio(&self) -> bool {
        self.zone_set() == ZoneSet::Radio
    }

    fn zone_set(&self) -> ZoneSet {
        if self.zones.iter().any(|z| matches!(z.root, Root::Settings(_))) {
            ZoneSet::Settings
        } else if self.zones.iter().any(|z| z.root == Root::RadioFavourites) {
            ZoneSet::Radio
        } else if self.zones.iter().any(|z| z.root == Root::Artists) {
            ZoneSet::Music
        } else {
            ZoneSet::Aux
        }
    }

    /// Start with N.MUSIC's lists to browse, as if it had been picked in MODE, rather than in
    /// the after-boot no-source state (tests and demos).
    pub fn browsing(mut self) -> Ui {
        self.no_source = false;
        self
    }

    /// No source picked since boot, or since the room let go of us.
    pub fn no_source(&self) -> bool {
        self.no_source
    }

    pub fn in_settings(&self) -> bool {
        self.zones.iter().any(|z| matches!(z.root, Root::Settings(_)))
    }

    /// LEFT on `item` in `from`. As the stock does (C2): an artist opens the whole album list,
    /// on that artist's albums; an album opens the whole track list, on that album's tracks.
    /// Neither is filtered, and RIGHT goes back.
    fn drill(&self, item: Item, from: &Level) -> Option<Level> {
        let lib = &self.lib;
        match item {
            Item::Artist(a) => {
                // albums by artist, in ARTISTS order, each artist's newest first
                let mut artists: Vec<usize> = (0..lib.artists.len()).collect();
                artists.sort_by(|x, y| lib.artists[*x].sort.cmp(&lib.artists[*y].sort));
                let mut seen = vec![false; lib.albums.len()];
                let mut albums = Vec::with_capacity(lib.albums.len());
                let mut at = None;
                for ar in artists {
                    if ar == a {
                        at = Some(albums.len());
                    }
                    for &al in &lib.artists[ar].albums {
                        if !std::mem::replace(&mut seen[al], true) {
                            albums.push(al);
                        }
                    }
                }
                albums.extend(lib.albums_in_order().into_iter().filter(|al| !seen[*al]));
                let at = at.filter(|_| !lib.artists[a].albums.is_empty()).unwrap_or(0);
                Some(Level::new(albums.into_iter().map(Item::Album).collect()).at(at))
            }
            Item::Album(a) => {
                // the albums in the order of the list LEFT was pressed in
                let order: Vec<usize> = if from.items.iter().all(|i| matches!(i, Item::Album(_))) {
                    from.items.iter().filter_map(|i| if let Item::Album(x) = i { Some(*x) } else { None }).collect()
                } else {
                    lib.albums_in_order()
                };
                let mut tracks = Vec::with_capacity(lib.tracks.len());
                let mut at = 0;
                for al in order {
                    if al == a {
                        at = tracks.len();
                    }
                    tracks.extend(lib.albums[al].tracks.iter().copied());
                }
                tracks.extend((0..lib.tracks.len()).filter(|t| lib.tracks[*t].album.is_none()));
                let mut l = Level::new(tracks.into_iter().map(Item::Track).collect()).at(at);
                l.numbered = true;
                Some(l)
            }
            Item::Label(_) => Some(Level::new(vec![])),
            Item::RadioGroup(l, i) => {
                Some(Level::new(self.radio_group(l, i)?.stations.iter().map(|s| Item::Station(*s)).collect()))
            }
            _ => None,
        }
    }

    /// LEFT in the view shown: drill into the item under the cursor.
    fn drill_current(&self) -> Option<Level> {
        let level = self.level()?;
        let item = *level.items.get(level.cursor)?;
        self.drill(item, level)
    }

    fn current_item(&self) -> Option<Item> {
        self.level().and_then(|l| l.items.get(l.cursor).copied())
    }

    /// N.RADIO's presets (number, name), for FAVOURITES' numbered slots and ADD TO.
    pub fn set_radio_presets(&mut self, presets: Vec<(u8, String)>) {
        if presets == self.presets {
            return;
        }
        self.presets = presets;
        let l = self.root_level(Root::RadioFavourites);
        if let Some(z) = self.zones.iter().position(|z| z.root == Root::RadioFavourites) {
            let cursor = self.stacks[z][0].cursor;
            self.stacks[z] = vec![l.at(cursor)];
        }
    }

    /// The N.RADIO station directory, for GENRES, COUNTRIES, LANGUAGES and NAMES. Shared, not
    /// copied: the lists are built once when it is loaded.
    pub fn set_radio_directory(&mut self, dir: Arc<radio::directory::Directory>) {
        self.radio_dir = dir;
        for (z, zone) in self.zones.iter().enumerate() {
            if matches!(zone.root, Root::RadioGenres | Root::RadioCountries | Root::RadioLanguages | Root::RadioNames) {
                self.stacks[z] = vec![self.root_level(zone.root)];
            }
        }
    }

    /// Swap the arc's zones to follow a source picked elsewhere (a link room, the remote):
    /// N.RADIO's lists for N.RADIO, MODE alone for A.AUX (when [`Ui::set_plain_source`] says
    /// so), N.MUSIC's lists for the others. SETTINGS stays, unless no source was picked yet.
    pub fn show_source_zones(&mut self, radio: bool, now: Time) {
        let set = if radio {
            ZoneSet::Radio
        } else if self.plain_source.is_some() {
            ZoneSet::Aux
        } else {
            ZoneSet::Music
        };
        let was_none = std::mem::replace(&mut self.no_source, false);
        if !was_none && (self.in_settings() || set == self.zone_set()) {
            return;
        }
        let source = match set {
            ZoneSet::Radio => self.radio_source,
            ZoneSet::Aux => "A.AUX",
            _ => self.sources.first().copied().unwrap_or("N.MUSIC"),
        };
        self.swap_zones(Self::zones_of(set, false), source, now);
    }

    fn zones_of(set: ZoneSet, hidden: bool) -> Vec<Zone> {
        match set {
            ZoneSet::Music => n_music_zones(),
            ZoneSet::Radio => n_radio_zones(),
            ZoneSet::Aux => a_aux_zones(),
            ZoneSet::Settings => settings_zones(hidden),
        }
    }

    /// Back to the state after boot, before any source is picked (stock, when the room lets go
    /// of us: C12, C15): N.MUSIC's labels on the arc, but only the label follows the pointer and
    /// the view stays the MODE list; nothing playing. The backlight is left alone (see
    /// [`Ui::blank`]).
    pub fn clear_source(&mut self, now: Time) {
        self.no_source = true;
        self.now = None;
        self.external = None;
        self.plain_source = None;
        self.radio_list = None;
        self.context = None;
        self.idle_now_playing = false;
        self.idle.set_playing(false);
        let first = self.sources.first().copied().unwrap_or("N.MUSIC");
        self.swap_zones(n_music_zones(), first, now);
    }

    /// New zones; MODE keeps its cursor on `source`.
    fn swap_zones(&mut self, zones: Vec<Zone>, source: &'static str, now: Time) {
        self.zones = zones;
        self.reset_stacks();
        if let Some(z) = self.zones.iter().position(|z| z.root == Root::Mode) {
            let i = self.sources.iter().position(|x| *x == source).unwrap_or(0);
            self.stacks[z][0].cursor = i;
            self.stacks[z][0].scroll = i as f32;
        }
        self.switch = Some(Switch { from: None, start: now });
    }

    /// The QUEUE view after the queue changed: on the track playing, unless it is being looked
    /// at, when it keeps its row.
    fn refresh_queue(&mut self) {
        let q = self.root_level(Root::Queue);
        if let Some(z) = self.zones.iter().position(|z| z.root == Root::Queue) {
            let shown = self.zone_index() == z;
            let l = &mut self.stacks[z][0];
            let cursor = if shown { l.cursor.min(q.items.len().saturating_sub(1)) } else { q.cursor };
            l.items = q.items;
            l.cursor = cursor;
            if !shown {
                l.scroll = cursor as f32;
            }
        }
    }

    /// Start (or redirect) the fade between views whenever the zone shown changes.
    fn note_view_change(&mut self, before: usize, now: Time) {
        if self.zone_index() == before {
            return;
        }
        match self.switch {
            // Still fading out or black: the new target simply replaces the old one.
            Some(sw) if now.saturating_sub(sw.start) < FADE_OUT + FADE_BLACK => {}
            // Fading in (or done): fade the shown view out again.
            _ => self.switch = Some(Switch { from: Some(before), start: now }),
        }
    }

    /// Feed one panel input.
    pub fn input(&mut self, input: Input, now: Time) -> Vec<Effect> {
        let mut fx = Vec::new();
        let before = self.zone_index();
        let source_active = self.now.as_ref().is_some_and(|n| n.playing) || self.idle.playing();
        if self.idle.input(now, source_active) {
            // Any input while blanked turns the backlight on and is otherwise swallowed, so the
            // first touch does not also scroll.
            fx.push(Effect::Backlight(true));
            if let Input::Pointer(p) = input {
                self.set_pointer(p);
                self.beam = arc::angle(self.pointer);
            }
            return fx;
        }
        if let Some(fx) = self.settings_input(input, now) {
            return fx;
        }
        match input {
            Input::Pointer(p) => {
                // one click per label crossed, also while no source shows only the MODE list
                let label = self.pointer_zone();
                self.idle_now_playing = false;
                self.set_pointer(p);
                if self.pointer_zone() != label {
                    fx.push(Effect::Click);
                }
            }
            Input::MenuWheel(counts) if self.list_motion() => fx.extend(self.list_wheel(counts, now)),
            Input::Pressed(b @ (Button::Left | Button::Right)) if self.lab => fx.extend(self.lab_cycle(b == Button::Right)),
            Input::Released(Button::Left | Button::Right) | Input::LongPress(Button::Left | Button::Right) if self.lab => {}
            Input::MenuWheel(counts) => {
                let steps = self.wheel_steps(counts, now);
                if steps != 0 {
                    fx.extend(self.step(steps));
                    self.last_step = now;
                }
            }
            Input::VolumeWheel(counts) => {
                let steps = self.volume_wheel.turn(counts, now);
                if steps != 0 {
                    let v = (self.volume as i32 + steps).clamp(0, MAX_VOLUME as i32) as u8;
                    self.show_volume(now);
                    if v != self.volume {
                        self.volume = v;
                        fx.push(Effect::Volume(v));
                    }
                }
            }
            Input::Pressed(Button::Go) => self.go_long = false,
            // A.AUX's now-playing is only its name: the stock ignores GO, LEFT and RIGHT there
            Input::Pressed(_) | Input::Released(_) | Input::LongPress(_)
                if self.on_now_playing() && self.plain_source.is_some() =>
            {
                self.go_long = true;
            }
            // a long GO on now-playing pauses (stock), and the release plays nothing
            Input::LongPress(Button::Go) if self.on_now_playing() => {
                self.go_long = true;
                fx.extend(self.transport(Transport::Pause));
            }
            Input::LongPress(Button::Go) => fx.extend(self.open_context()),
            Input::Released(Button::Go) if self.context.is_none() && !self.go_long && self.on_now_playing() => {
                fx.extend(self.transport(Transport::PlayPause));
            }
            Input::Pressed(b @ (Button::Left | Button::Right)) if self.on_now_playing() => {
                let next = b == Button::Right;
                match self.radio_step(if next { 1 } else { -1 }) {
                    Some(step) => fx.extend(step),
                    None => fx.extend(self.transport(if next { Transport::Next } else { Transport::Previous })),
                }
            }
            Input::Released(Button::Go) => {
                if let Some(entry) = self.context.take() {
                    let kind = std::mem::replace(&mut self.context_kind, ContextKind::Music);
                    match kind {
                        ContextKind::Music if entry == CONTEXT_DEFAULT => {
                            if let Some(item) = self.current_item() {
                                fx.extend(self.enqueue(item));
                            }
                        }
                        ContextKind::Music => {}
                        ContextKind::AddTo(station) => {
                            let number = entry as u8 + 1;
                            self.store_favourite(number, &station.name);
                            fx.push(Effect::SetFavourite { number, station });
                        }
                    }
                } else if !self.go_long {
                    fx.extend(self.go(now));
                }
            }
            Input::Pressed(Button::Left) => {
                if let Some(level) = self.drill_current() {
                    let z = self.zone_index();
                    self.stacks[z].push(level);
                    fx.push(Effect::Click);
                }
            }
            Input::Pressed(Button::Right) => {
                let z = self.zone_index();
                if self.stacks[z].len() > 1 && self.zones[z].kind != ViewKind::NowPlaying {
                    self.stacks[z].pop();
                    fx.push(Effect::Click);
                }
            }
            _ => {}
        }
        self.note_view_change(before, now);
        fx
    }

    /// A long GO in a list: N.MUSIC's menu on an artist, album or track, ADD TO on an N.RADIO
    /// station.
    fn open_context(&mut self) -> Vec<Effect> {
        let (kind, at) = match self.current_item() {
            Some(Item::Track(_) | Item::Album(_) | Item::Artist(_)) => (ContextKind::Music, CONTEXT_DEFAULT),
            Some(Item::Station(i)) => match self.station_pick(i) {
                Some(pick) => (ContextKind::AddTo(pick), 0),
                None => return vec![],
            },
            _ => return vec![],
        };
        self.go_long = true;
        self.context_kind = kind;
        self.context = Some(at);
        self.context_scroll = at as f32;
        vec![Effect::Click]
    }

    /// The long-GO menu's rows.
    fn context_entries(&self) -> Vec<String> {
        match self.context_kind {
            ContextKind::Music => CONTEXT_ENTRIES.iter().map(|e| e.to_string()).collect(),
            ContextKind::AddTo(_) => (1..=self.slot_count()).map(|n| self.slot_label(n)).collect(),
        }
    }

    /// Show a station in favourite slot `number` at once; the core saves it and sends the
    /// presets back.
    fn store_favourite(&mut self, number: u8, name: &str) {
        let mut presets = self.presets.clone();
        presets.retain(|(n, _)| *n != number);
        presets.push((number, name.to_string()));
        presets.sort_by_key(|(n, _)| *n);
        self.set_radio_presets(presets);
    }

    fn station_pick(&self, i: u32) -> Option<StationPick> {
        let st = self.radio_dir.stations.get(i as usize)?;
        Some(StationPick { name: st.name.to_string(), uri: st.uri(), url: st.url.to_string() })
    }

    /// LEFT or RIGHT on N.RADIO's now-playing, for a station picked from a directory list: the
    /// station `delta` rows from it in that list (C7). `None` where the core steps (favourites,
    /// N.MUSIC, AirPlay).
    fn radio_step(&mut self, delta: i32) -> Option<Vec<Effect>> {
        if !self.in_radio() {
            return None;
        }
        let (list, at) = self.radio_list.as_mut()?;
        let new = *at as i32 + delta;
        if new < 0 || new >= list.len() as i32 {
            return Some(vec![]);
        }
        *at = new as usize;
        let station = list[new as usize];
        let pick = self.station_pick(station)?;
        self.now_playing_station(station);
        Some(vec![Effect::Click, Effect::PlayStation(pick)])
    }

    /// Show a directory station on now-playing at once, until Music Assistant reports it.
    fn now_playing_station(&mut self, i: u32) {
        let Some(st) = self.radio_dir.stations.get(i as usize) else { return };
        self.now = Some(NowPlaying {
            title: st.name.to_string(),
            artist: format!("N.RADIO · {}", st.country),
            playing: true,
            ..Default::default()
        });
        self.idle.set_playing(true);
    }

    /// N.RADIO tuned a favourite (a Beo4 number, the favourites list, a link room): LEFT and
    /// RIGHT on now-playing step the favourites again.
    pub fn radio_tuned_favourite(&mut self) {
        self.radio_list = None;
    }

    /// A short standby (the keyboard's S in `--sim`). As captured on the stock UI: the first
    /// press while browsing only returns to now-playing; a press on now-playing is the real
    /// standby, which the core sends on and which comes back as [`Ui::blank`].
    pub fn standby(&mut self, now: Time) -> Vec<Effect> {
        if self.idle.blanked() {
            return vec![Effect::Standby];
        }
        let source_active = self.now.as_ref().is_some_and(|n| n.playing) || self.idle.playing();
        self.idle.input(now, source_active);
        self.context = None;
        if self.zone().kind != ViewKind::NowPlaying {
            let before = self.zone_index();
            self.idle_now_playing = true;
            self.note_view_change(before, now);
            return vec![];
        }
        vec![Effect::Standby]
    }

    /// Local playback started or stopped (paused counts as stopped). While something plays, the
    /// idle blank waits for the long timeout (stock: 12 h) instead of the first half-hour tick.
    pub fn set_playing(&mut self, playing: bool) {
        self.idle.set_playing(playing);
    }

    /// Show what an outside source (AirPlay) plays, or `None` to go back to the library's track.
    pub fn set_external(&mut self, external: Option<External>) {
        self.external = external;
    }

    /// A source that has no track, cover or sender (A.AUX, a line in): now-playing shows just its
    /// name. `None` goes back to the library's track (or the outside source's).
    pub fn set_plain_source(&mut self, name: Option<&str>) {
        self.plain_source = name.map(str::to_owned);
    }

    pub fn plain_source(&self) -> Option<&str> {
        self.plain_source.as_deref()
    }

    pub fn external(&self) -> Option<&External> {
        self.external.as_ref()
    }

    pub fn external_mut(&mut self) -> Option<&mut External> {
        self.external.as_mut()
    }

    /// Something started playing by itself (a device began AirPlay streaming): show
    /// now-playing, waking the panel from blank-screen standby if needed.
    pub fn show_now_playing(&mut self, now: Time) -> Vec<Effect> {
        let woke = self.idle.input(now, true);
        self.context = None;
        self.idle_now_playing = true;
        // a source plays now: out of the after-boot MODE list (the arc keeps N.MUSIC's labels)
        self.no_source = false;
        if woke {
            vec![Effect::Backlight(true)]
        } else {
            vec![]
        }
    }

    /// Our source stopped. As the stock UI does on its source-status event, blank at once unless
    /// something local still listens (`local_listener`, e.g. the audio master's speakers on TV).
    pub fn source_stopped(&mut self, local_listener: bool, now: Time) -> Vec<Effect> {
        self.idle.set_playing(false);
        if local_listener {
            return vec![];
        }
        self.blank(now)
    }

    /// The idle timeouts (stock defaults; meant to come from config).
    pub fn idle_config(&mut self) -> &mut IdleConfig {
        &mut self.idle.cfg
    }

    pub fn blanked(&self) -> bool {
        self.idle.blanked()
    }

    fn step(&mut self, steps: i32) -> Vec<Effect> {
        if let Some(c) = self.context {
            let len = self.context_entries().len();
            let c = self.context.insert(c);
            let new = (*c as i32 + steps).clamp(0, len as i32 - 1) as usize;
            if new == *c {
                return vec![];
            }
            *c = new;
            return vec![Effect::Click];
        }
        let Some(level) = self.level_mut() else { return vec![] };
        if level.items.is_empty() {
            return vec![];
        }
        let new = (level.cursor as i32 + steps).clamp(0, level.items.len() as i32 - 1) as usize;
        if new == level.cursor {
            return vec![];
        }
        level.cursor = new;
        vec![Effect::Click]
    }

    /// Items to move for `counts` of the menu wheel, the stock way: scaled by a gain that grows
    /// with how fast the list is already moving, in whole rows (or covers).
    pub(crate) fn wheel_steps(&mut self, counts: i32, now: Time) -> i32 {
        let covers = self.context.is_none() && self.zone().kind == ViewKind::Covers;
        let item = if covers { wheel::COVER_UNITS } else { wheel::ROW_UNITS };
        let behind = match self.context {
            Some(c) => c as f32 - self.context_scroll,
            None => self.level().map_or(0.0, |l| l.cursor as f32 - l.scroll),
        };
        self.menu_wheel.turn(counts, now, behind * item as f32, item)
    }

    /// The now-playing view is showing (pointer at either end, or the idle return).
    fn on_now_playing(&self) -> bool {
        self.zone().kind == ViewKind::NowPlaying
    }

    fn transport(&mut self, t: Transport) -> Vec<Effect> {
        // shown at once; Music Assistant's report follows
        match t {
            Transport::PlayPause => {
                if let Some(np) = self.now.as_mut() {
                    np.playing = !np.playing;
                }
            }
            Transport::Pause => {
                if let Some(np) = self.now.as_mut() {
                    np.playing = false;
                }
                if let Some(e) = self.external.as_mut() {
                    e.paused = true;
                }
            }
            _ => {}
        }
        vec![Effect::Click, Effect::Transport(t)]
    }

    fn go(&mut self, now: Time) -> Vec<Effect> {
        match self.current_item() {
            Some(Item::Source(s)) => {
                // SETTINGS, N.RADIO and A.AUX have their own zones on the arc; any other source
                // shows N.MUSIC's.
                let set = if s == "SETTINGS" {
                    ZoneSet::Settings
                } else if s == self.radio_source {
                    ZoneSet::Radio
                } else if s == "A.AUX" {
                    ZoneSet::Aux
                } else {
                    ZoneSet::Music
                };
                let was_none = std::mem::replace(&mut self.no_source, false);
                let mut fx = vec![];
                if was_none || set != self.zone_set() {
                    let hidden = set == ZoneSet::Settings && self.take_settings_combo(now);
                    self.swap_zones(Self::zones_of(set, hidden), s, now);
                    if set == ZoneSet::Settings {
                        fx.extend(self.settings_opened(hidden));
                    }
                }
                fx.push(Effect::SelectSource(s));
                fx
            }
            Some(item @ (Item::Track(_) | Item::Album(_) | Item::Artist(_))) => {
                // GO on a track queues that track alone (stock, C2); an album or artist all of it
                let Some(uri) = self.uri_of(item).map(str::to_owned) else { return vec![] };
                let req = PlayRequest { uri, start: None };
                // Show it at once; Music Assistant's own report replaces this when it comes.
                self.now = self.guess_now_playing(item);
                self.idle.set_playing(true);
                vec![Effect::Play(req)]
            }
            // GO on a genre, country or language opens it, as LEFT does
            Some(Item::RadioGroup(..)) => {
                let z = self.zone_index();
                match self.drill_current() {
                    Some(level) => {
                        self.stacks[z].push(level);
                        vec![Effect::Click]
                    }
                    None => vec![],
                }
            }
            Some(Item::Station(i)) => {
                let Some(pick) = self.station_pick(i) else { return vec![] };
                // LEFT and RIGHT on now-playing step through this list (C7)
                if let Some(l) = self.level() {
                    let list: Vec<u32> =
                        l.items.iter().filter_map(|it| if let Item::Station(s) = it { Some(*s) } else { None }).collect();
                    let at = list.iter().position(|s| *s == i).unwrap_or(0);
                    self.radio_list = Some((list, at));
                }
                self.now_playing_station(i);
                vec![Effect::Click, Effect::PlayStation(pick)]
            }
            Some(Item::Slot(n)) => {
                // an empty slot does nothing
                let Some((_, name)) = self.presets.iter().find(|(p, _)| *p == n).cloned() else { return vec![] };
                self.radio_list = None;
                // Shown at once; Music Assistant's report replaces it when the stream starts.
                self.now = Some(NowPlaying { title: name, artist: format!("N.RADIO {n}"), playing: true, ..Default::default() });
                self.idle.set_playing(true);
                vec![Effect::Click, Effect::PlayPreset(n)]
            }
            Some(Item::Queued(q)) => {
                if let Some(e) = self.queue.get(q) {
                    let np = NowPlaying {
                        title: e.title.clone(),
                        number: e.number,
                        artist: e.artist.clone(),
                        uri: e.uri.clone(),
                        cover: e.cover,
                        playing: true,
                        ..Default::default()
                    };
                    self.now = Some(np);
                }
                // jumps there without changing the queue (stock)
                self.queue_current = Some(q);
                self.idle.set_playing(true);
                vec![Effect::PlayQueueIndex(self.queue_first + q)]
            }
            _ => vec![],
        }
    }

    /// Timers: return to now-playing, the standby tick, the LED refresh while blanked.
    pub fn tick(&mut self, now: Time) -> Vec<Effect> {
        let mut fx = Vec::new();
        for a in self.idle.tick(now) {
            match a {
                IdleAction::ReturnToNowPlaying => {
                    if self.context.is_none() {
                        let before = self.zone_index();
                        self.idle_now_playing = true;
                        self.note_view_change(before, now);
                    }
                }
                IdleAction::Blank => {
                    self.context = None;
                    self.idle_now_playing = true;
                    fx.extend(Self::blank_effects());
                }
                IdleAction::LedRefresh => fx.push(Effect::LedRefresh),
            }
        }
        fx
    }

    fn blank_effects() -> [Effect; 2] {
        [Effect::StopLocalPlayback, Effect::Backlight(false)]
    }

    /// When the next frame is due: in one frame while something moves, at the end of the volume
    /// overlay or the wheel letter, or never.
    pub fn next_frame(&self, now: Time) -> Option<Time> {
        if self.idle.blanked() {
            return None;
        }
        // One frame after the last one drawn, so a caller that checks "is it due yet" at the
        // deadline finds it due.
        let next = self.last_frame.unwrap_or(now) + Duration::from_micros(16_667);
        let soon = Some(next);
        // Judged by the last frame drawn, not by `now`: the frame that shows the end of a fade
        // is still owed when the caller asks after the fade's end.
        let drawn = self.last_frame.unwrap_or(Time::ZERO);
        let moving = self.level().is_some_and(|l| (l.scroll - l.cursor as f32).abs() > 0.002)
            || (self.list_motion() && self.motion.busy())
            || (self.lab && self.motion.speed(now).0 > 0.0)
            || self.context.is_some_and(|c| (self.context_scroll - c as f32).abs() > 0.002)
            || self.switch.is_some()
            || self.beam != arc::angle(self.pointer);
        if moving {
            return soon;
        }
        // The beam dims as it stops, while the arc is showing.
        let glow =
            if self.zones[self.zone_index()].kind == ViewKind::NowPlaying { None } else { self.beam_glow.next_change(next) };
        let volume_end = self.volume_shown_until + VOLUME_FADE;
        let changing = drawn < self.volume_level_at + volume::LEVEL_TIME || drawn < self.volume_shown_since + volume::FADE_IN;
        let volume = (self.volume_shown_until > Time::ZERO && drawn < volume_end)
            .then_some(if now < self.volume_shown_until && !changing { self.volume_shown_until } else { next });
        let letter_end = self.last_step + LETTER_HOLD;
        let letter = (drawn < letter_end && self.level().is_some_and(|l| l.alphabetical)).then_some(letter_end);
        [volume, letter, glow].into_iter().flatten().min()
    }

    /// The next timer [`Ui::tick`] needs, if any.
    pub fn next_timer(&self) -> Option<Time> {
        self.idle.next_deadline()
    }

    /// Show the volume arc (again) at `now`, its level moving from where it is shown.
    fn show_volume(&mut self, now: Time) {
        if self.volume_shown_until == Time::ZERO || now >= self.volume_shown_until + VOLUME_FADE {
            self.volume_shown_since = now;
            self.volume_level_from = self.volume_level_target();
        } else {
            self.volume_level_from = self.volume_level_shown(now);
        }
        self.volume_level_at = now;
        self.volume_shown_until = now + VOLUME_HOLD;
    }

    /// The arc's level as drawn at `now`: towards the volume's in 0.1 s.
    pub(crate) fn volume_level_shown(&self, now: Time) -> f32 {
        let to = self.volume_level_target();
        let t = now.saturating_sub(self.volume_level_at).as_secs_f32() / volume::LEVEL_TIME.as_secs_f32();
        self.volume_level_from + (to - self.volume_level_from) * t.min(1.0)
    }

    /// The level the arc is heading for: the volume's, or full when it is not known
    /// (`BS5System_OnAudioVolumeChange` shows 100 % then).
    fn volume_level_target(&self) -> f32 {
        volume::level(if self.volume_known { self.volume } else { MAX_VOLUME }, MAX_VOLUME)
    }

    /// Whether neomaster knows the volume (audio master) or the room's master owns it (link
    /// source); in the second case the arc shows full.
    pub fn set_volume_known(&mut self, known: bool) {
        self.volume_known = known;
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    /// The volume as the PC2 reports it (or a neutral value where the room's master owns it).
    /// Updates what the wheel turns from; emits nothing.
    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume.min(MAX_VOLUME);
    }

    /// Blank-screen standby now (standby, long standby, or our source released): local
    /// playback stops, LED on, backlight off until the next input.
    pub fn blank(&mut self, now: Time) -> Vec<Effect> {
        if !self.idle.blank(now) {
            return vec![];
        }
        self.context = None;
        self.idle_now_playing = true;
        self.switch = None;
        Self::blank_effects().to_vec()
    }

    /// Show another library (the mirror changed). Every list keeps its place where the item
    /// it was on still exists.
    pub fn set_library(&mut self, lib: Library) {
        // per zone: for each level, the URI under its cursor
        let saved: Vec<Vec<Option<String>>> = self
            .stacks
            .iter()
            .map(|st| st.iter().map(|l| l.items.get(l.cursor).and_then(|i| self.uri_of(*i)).map(str::to_owned)).collect())
            .collect();
        self.lib = lib;
        self.art.clear();
        self.reset_stacks();
        for (z, path) in saved.into_iter().enumerate() {
            if matches!(self.zones[z].root, Root::Queue | Root::Mode | Root::Settings(_)) {
                continue;
            }
            for (depth, uri) in path.iter().enumerate() {
                let Some(uri) = uri else { break };
                let Some(level) = self.stacks[z].get_mut(depth) else { break };
                let found = level.items.iter().position(|i| match *i {
                    Item::Artist(a) => self.lib.artists[a].uri == *uri,
                    Item::Album(a) => self.lib.albums[a].uri == *uri,
                    Item::Track(t) => self.lib.tracks[t].uri == *uri,
                    _ => false,
                });
                let Some(pos) = found else { break };
                level.cursor = pos;
                level.scroll = pos as f32;
                if depth + 1 < path.len() {
                    let item = level.items[pos];
                    let drilled = self.drill(item, &self.stacks[z][depth]);
                    match drilled {
                        Some(next) => self.stacks[z].push(next),
                        None => break,
                    }
                }
            }
        }
        if let Some(np) = self.now.as_mut() {
            // the cover's atlas slot may have moved
            np.cover = Self::cover_in(&self.lib, np.uri.as_deref(), np.album_uri.as_deref()).unwrap_or(np.cover);
        }
    }

    pub fn library(&self) -> &Library {
        &self.lib
    }

    /// A cover from the library for a track or album URI.
    fn cover_in(lib: &Library, track: Option<&str>, album: Option<&str>) -> Option<Cover> {
        let from_album = album.and_then(|a| lib.album_by_uri(a)).map(|a| lib.albums[a].cover);
        let from_track = track.and_then(|t| lib.track_by_uri(t)).map(|t| lib.tracks[t].cover);
        from_album.filter(|c| c.slot.is_some()).or(from_track.filter(|c| c.slot.is_some())).or(from_album).or(from_track)
    }

    /// What Music Assistant says plays now (`None`: nothing queued). Its cover comes from the
    /// library when the report has none of its own.
    pub fn set_now_playing(&mut self, np: Option<NowPlaying>) {
        self.now = np.map(|mut np| {
            if np.cover == Cover::default() {
                np.cover = Self::cover_in(&self.lib, np.uri.as_deref(), np.album_uri.as_deref()).unwrap_or_default();
            }
            // keep the large cover while the same item plays (MA reports every state change)
            if np.art.is_none() {
                if let Some(old) = &self.now {
                    if old.uri == np.uri && old.cover == np.cover {
                        np.art = old.art.clone();
                    }
                }
            }
            np
        });
        let playing = self.now.as_ref().is_some_and(|n| n.playing);
        self.idle.set_playing(playing);
    }

    /// The large cover for the now-playing view, fetched for the item with this URI.
    pub fn set_now_playing_art(&mut self, uri: Option<&str>, art: Arc<Image>) {
        if let Some(np) = self.now.as_mut().filter(|n| n.uri.as_deref() == uri) {
            np.art = Some(art);
        }
    }

    pub fn now_playing(&self) -> Option<&NowPlaying> {
        self.now.as_ref()
    }

    /// The play queue as Music Assistant has it: all of it, the tracks played included.
    pub fn set_queue(&mut self, queue: Queue) {
        self.queue = queue.entries;
        self.queue_first = queue.first;
        self.queue_current = queue.current;
        self.refresh_queue();
    }

    /// The album `delta` albums from the one playing, in ALBUMS order (the remote's album
    /// step). From nothing, or an album outside the library: the first or last album.
    pub fn album_step(&self, delta: i32) -> Option<String> {
        let order = self.lib.albums_in_order();
        if order.is_empty() {
            return None;
        }
        let playing = self.now.as_ref().and_then(|n| n.album_uri.as_deref()).and_then(|u| self.lib.album_by_uri(u));
        let at = playing.and_then(|a| order.iter().position(|x| *x == a));
        let i = match at {
            Some(i) => (i as i32 + delta).rem_euclid(order.len() as i32) as usize,
            None if delta < 0 => order.len() - 1,
            None => 0,
        };
        Some(self.lib.albums[order[i]].uri.clone())
    }

    /// What GO on `item` will most likely play, until Music Assistant says.
    fn guess_now_playing(&self, item: Item) -> Option<NowPlaying> {
        let lib = &self.lib;
        let (track, album) = match item {
            Item::Track(t) => (Some(t), lib.tracks[t].album),
            Item::Album(a) => (lib.albums[a].tracks.first().copied(), Some(a)),
            Item::Artist(a) => {
                let album = lib.artists[a].albums.first().copied();
                (album.and_then(|al| lib.albums[al].tracks.first().copied()), album)
            }
            _ => return None,
        };
        let mut np = NowPlaying { playing: true, ..Default::default() };
        if let Some(t) = track {
            np.title = lib.tracks[t].title.clone();
            np.number = lib.tracks[t].number;
            np.artist = lib.tracks[t].artist.clone();
            np.uri = Some(lib.tracks[t].uri.clone());
            np.cover = lib.tracks[t].cover;
        }
        if let Some(a) = album {
            np.album = lib.albums[a].title.clone();
            np.album_uri = Some(lib.albums[a].uri.clone());
            if np.artist.is_empty() {
                np.artist = lib.albums[a].artist.clone();
            }
            if np.cover.slot.is_none() {
                np.cover = lib.albums[a].cover;
            }
        }
        Some(np)
    }

    /// ADD TO QUEUE: Music Assistant appends `item`; the queue view shows the library's tracks
    /// of it until MA reports the real queue.
    fn enqueue(&mut self, item: Item) -> Vec<Effect> {
        let Some(uri) = self.uri_of(item).map(str::to_owned) else { return vec![] };
        let lib = &self.lib;
        let tracks: Vec<usize> = match item {
            Item::Track(t) => vec![t],
            Item::Album(a) => lib.albums[a].tracks.clone(),
            Item::Artist(a) => lib.artists[a].albums.iter().flat_map(|al| lib.albums[*al].tracks.clone()).collect(),
            _ => vec![],
        };
        let entries: Vec<QueueEntry> = tracks
            .into_iter()
            .map(|t| QueueEntry {
                title: lib.tracks[t].title.clone(),
                number: lib.tracks[t].number,
                artist: lib.tracks[t].artist.clone(),
                uri: Some(lib.tracks[t].uri.clone()),
                cover: lib.tracks[t].cover,
            })
            .collect();
        self.queue.extend(entries);
        self.refresh_queue();
        vec![Effect::Enqueue(vec![uri])]
    }

    fn animate(&mut self, now: Time) {
        let dt = self.last_frame.map(|t| now.saturating_sub(t).as_secs_f32()).unwrap_or(1.0).min(0.25);
        self.last_frame = Some(now);
        // One row per wheel tick, eased over a few frames.
        let k = 1.0 - (-dt / 0.045).exp();
        let ease = |pos: &mut f32, target: f32| {
            *pos += (target - *pos) * k;
            if (*pos - target).abs() <= 0.002 {
                *pos = target;
            }
        };
        if self.list_motion() {
            let mut motion = self.motion.clone();
            if let Some(l) = self.level_mut() {
                motion.animate(&mut l.scroll, l.cursor as f32, dt, now);
            }
            self.motion = motion;
        } else if let Some(l) = self.level_mut() {
            let target = l.cursor as f32;
            ease(&mut l.scroll, target);
        }
        if let Some(c) = self.context {
            ease(&mut self.context_scroll, c as f32);
        }
        // the beam, as SelectorBeamControl_Update does it
        let target = arc::angle(self.pointer);
        self.beam = arc::ease(self.beam, target, dt);
        let moving = (self.beam - target).abs() > arc::SETTLED;
        self.beam_glow.step(moving, now, dt);
        if self.switch.is_some_and(|sw| now >= sw.start + FADE_OUT + FADE_BLACK + FADE_IN) {
            self.switch = None;
        }
    }

    /// Build the frame for `now`.
    pub fn scene(&mut self, now: Time) -> Scene {
        let mut s = Scene::new(Color::BLACK);
        if self.idle.blanked() {
            return s;
        }
        self.animate(now);
        self.paint(&mut s, now);
        if self.lab {
            self.paint_lab(&mut s, now);
        }
        s
    }

    /// The wheel lab: LEFT and RIGHT cycle the wheel's motion models, the active one named at the
    /// top of the screen (see [`motion`]). For trying them on the panel, not for the normal UI.
    pub fn wheel_lab(mut self) -> Ui {
        self.lab = true;
        self
    }

    /// The model the wheel lab uses now.
    pub fn motion_model(&self) -> motion::Model {
        self.motion.model()
    }

    /// The motion model drives this list (not the context menu, which keeps the stock wheel).
    /// STOCK is the same [`wheel::MenuWheel`] and ease, run through [`motion::Motion`].
    fn list_motion(&self) -> bool {
        self.context.is_none()
    }

    fn lab_cycle(&mut self, forward: bool) -> Vec<Effect> {
        let all = motion::Model::ALL;
        let i = all.iter().position(|m| *m == self.motion.model()).unwrap_or(0);
        let next = if forward { (i + 1) % all.len() } else { (i + all.len() - 1) % all.len() };
        self.motion.set_model(all[next]);
        self.menu_wheel = wheel::MenuWheel::default();
        log::info!("wheel lab: {}", all[next].name());
        vec![Effect::Click]
    }

    fn list_wheel(&mut self, counts: i32, now: Time) -> Vec<Effect> {
        let covers = self.zone().kind == ViewKind::Covers;
        let item = if covers { wheel::COVER_UNITS } else { wheel::ROW_UNITS };
        let Some((cursor, len)) = self.level().map(|l| (l.cursor, l.items.len())) else { return vec![] };
        if len == 0 {
            return vec![];
        }
        let pending = self.level().map_or(0.0, |l| l.cursor as f32 - l.scroll) * item as f32;
        let steps = self.motion.turn(counts, now, pending, item, covers, len);
        let new = (cursor as i32 + steps).clamp(0, len as i32 - 1) as usize;
        self.motion.unspent(steps, new as i32 - cursor as i32, new == 0, new == len - 1);
        if new == cursor {
            return vec![];
        }
        if let Some(l) = self.level_mut() {
            l.cursor = new;
        }
        self.last_step = now;
        vec![Effect::Click]
    }

    fn paint_lab(&mut self, s: &mut Scene, now: Time) {
        let m = self.motion.model();
        let all = motion::Model::ALL;
        let n = all.iter().position(|x| *x == m).unwrap_or(0) + 1;
        let white = Color::rgb(255, 255, 255);
        let grey = Color::rgb(140, 140, 140);
        // top right, clear of the arc's labels and the list
        let right = render::Align::Right;
        s.fill(render::Rect::new(590, 6, 430, 100), Color::BLACK.with_opacity(0.75));
        s.text(1000, 40, 26, white, right, format!("{}  {n}/{}", m.name(), all.len()));
        s.text(1000, 70, 17, grey, right, m.description());
        s.text(1000, 96, 15, grey, right, "<  >  change model");
        // what the wheel does: to tell a slow panel from the end of the list
        let (rate, peak, gain) = self.motion.speed(now);
        let (row, rows) = self.level().map_or((0, 0), |l| (l.cursor + 1, l.items.len()));
        let left = render::Align::Left;
        s.text(24, 680, 15, grey, left, format!("{rate:.0} counts/s (peak {peak:.0})  x{gain:.1}"));
        s.text(24, 702, 15, grey, left, format!("row {row} of {rows}"));
    }

    /// Whether [`Ui::art`] has this cover ready.
    fn has_art(&self, cover: Cover) -> bool {
        match (cover.slot, cover.rgb) {
            (Some(slot), _) if self.lib.covers.is_some() => self.art.contains_key(&ArtKey::Slot(slot)),
            (_, Some(rgb)) => self.art.contains_key(&ArtKey::Rgb(rgb)),
            _ => true,
        }
    }

    /// A cover as an image: the atlas slot, else a sleeve in the cover's average colour, else
    /// the stock default cover. Made once and kept.
    fn art(&mut self, cover: Cover) -> Arc<Image> {
        if let (Some(slot), Some(src)) = (cover.slot, self.lib.covers.clone()) {
            if let Some(img) = self.art.get(&ArtKey::Slot(slot)) {
                return img.clone();
            }
            if let Some(img) = src.cover(slot) {
                self.art.insert(ArtKey::Slot(slot), img.clone());
                return img;
            }
        }
        let Some(rgb) = cover.rgb else { return self.assets.cover_medium.clone() };
        let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
        self.art
            .entry(ArtKey::Rgb(rgb))
            .or_insert_with(|| {
                let (r, g, b) = (r as f32, g as f32, b as f32);
                Image::from_fn(256, 256, |x, y| {
                    let shade = 1.25 - 0.6 * (x + y) / 512.0;
                    let ring = ((x - 176.0).hypot(y - 88.0) - 60.0).abs() < 14.0;
                    let k = if ring { shade * 1.25 } else { shade };
                    let c = |v: f32| (v * k).round().clamp(0.0, 255.0) as u8;
                    [c(r), c(g), c(b), 255]
                })
            })
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bs5_panel::COUNTS_PER_STEP as STEP;

    fn ms(n: u64) -> Time {
        Duration::from_millis(n)
    }

    #[test]
    fn covers_by_the_cursor_are_named_ahead() {
        let zones = n_music_zones();
        let z = zones.iter().position(|z| z.name == "COVERS").unwrap();
        let mut ui = ui_at(zone_pointer(&zones, z));
        let s = ui.scene(ms(5000));
        assert!(!s.upcoming.is_empty());
        // a few new ones a frame, so the rest follow in later frames
        assert!(s.upcoming.len() <= 4, "{}", s.upcoming.len());
        let mut seen = 0;
        for k in 1..10 {
            seen = ui.scene(ms(5000 + 17 * k)).upcoming.len();
        }
        assert!(seen > s.upcoming.len(), "{seen}");
    }

    /// The UI with N.MUSIC picked (out of the after-boot no-source state), pointer at `pointer`.
    fn ui_at(pointer: u8) -> Ui {
        let mut ui = Ui::new(Library::generate());
        ui.no_source = false;
        ui.input(Input::Pointer(pointer), ms(0));
        ui
    }

    fn texts(s: &Scene) -> usize {
        s.items.iter().filter(|p| matches!(p, render::Primitive::Text { .. })).count()
    }

    #[test]
    fn external_source_replaces_the_library_track_on_now_playing() {
        let mut ui = ui_at(5);
        let cover = Image::new(2, 2, vec![0; 16]);
        ui.set_external(Some(External {
            source: "AIRPLAY".into(),
            from: "Tore's iPhone".into(),
            title: "All of Me".into(),
            artist: "Django Reinhardt".into(),
            album: "Legendary Recordings".into(),
            cover: Some(cover.clone()),
            paused: true,
        }));
        let scene = ui.scene(ms(10_000));
        let texts: Vec<&str> = scene
            .items
            .iter()
            .filter_map(|p| match p {
                render::Primitive::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"AIRPLAY · Tore's iPhone"), "{texts:?}");
        assert!(texts.contains(&"PAUSE"), "paused, PAUSE takes the title's place: {texts:?}");
        assert!(texts.contains(&"Django Reinhardt / Legendary Recordings"), "{texts:?}");
        let drawn = |s: &Scene| s.items.iter().any(|p| matches!(p, render::Primitive::Image(d) if Arc::ptr_eq(&d.image, &cover)));
        assert!(drawn(&scene));
        ui.set_external(None);
        assert!(!drawn(&ui.scene(ms(20_000))));
    }

    #[test]
    fn plain_source_shows_only_its_name_on_now_playing() {
        let mut ui = ui_at(5);
        let texts_of = |s: &Scene| -> Vec<String> {
            s.items
                .iter()
                .filter_map(|p| match p {
                    render::Primitive::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let images = |s: &Scene| s.items.iter().filter(|p| matches!(p, render::Primitive::Image(_))).count();
        ui.set_now_playing(Some(NowPlaying {
            title: "Some Track".into(),
            artist: "Someone".into(),
            playing: true,
            ..Default::default()
        }));
        let before = ui.scene(ms(10_000));
        assert!(texts_of(&before).contains(&"Some Track".to_string()));
        ui.set_plain_source(Some("A.AUX"));
        let scene = ui.scene(ms(20_000));
        let texts = texts_of(&scene);
        assert!(texts.contains(&"A.AUX".to_string()), "{texts:?}");
        // no cover, no title, no caption
        assert!(images(&scene) < images(&before));
        assert!(!texts.iter().any(|t| t.contains("Some")), "{texts:?}");
        assert_eq!(texts.len(), texts_of(&before).len() - 1, "{texts:?}");
        // it wins over an outside source's view
        ui.set_external(Some(External { source: "AIRPLAY".into(), title: "x".into(), ..Default::default() }));
        assert!(!texts_of(&ui.scene(ms(30_000))).contains(&"x".to_string()));
        ui.set_plain_source(None);
        assert!(texts_of(&ui.scene(ms(40_000))).contains(&"x".to_string()));
    }

    #[test]
    fn show_now_playing_wakes_a_blanked_panel() {
        let mut ui = ui_at(40);
        assert_eq!(ui.zone().kind, ViewKind::List);
        assert!(!ui.blank(ms(0)).is_empty());
        assert_eq!(ui.show_now_playing(ms(100)), vec![Effect::Backlight(true)]);
        assert!(!ui.blanked());
        assert_eq!(ui.zone().kind, ViewKind::NowPlaying);
        assert_eq!(ui.show_now_playing(ms(200)), vec![]);
    }

    #[test]
    fn pointer_picks_the_view_and_clicks_on_zone_change() {
        let mut ui = ui_at(76);
        assert_eq!(ui.zone().name, "ARTISTS");
        assert_eq!(ui.input(Input::Pointer(77), ms(1)), vec![]);
        assert_eq!(ui.input(Input::Pointer(70), ms(2)), vec![Effect::Click]);
        assert_eq!(ui.zone().name, "ALBUMS");
        ui.input(Input::Pointer(120), ms(3));
        assert_eq!(ui.zone().kind, ViewKind::NowPlaying);
    }

    #[test]
    fn wheel_counts_become_steps_with_one_click_each() {
        // MAGNETIC DETENTS: 7 counts a row, and the cursor (with its click) moves at half a row
        let mut ui = ui_at(76);
        assert_eq!(ui.input(Input::MenuWheel(3), ms(1)), vec![]);
        assert_eq!(ui.input(Input::MenuWheel(1), ms(50)), vec![Effect::Click]);
        assert_eq!(ui.level().unwrap().cursor, 1);
        // a part-turn left for longer than the snap is gone: 3 more counts later do not move it
        assert_eq!(ui.input(Input::MenuWheel(3), ms(1000)), vec![]);
        assert_eq!(ui.level().unwrap().cursor, 1);
        ui.input(Input::MenuWheel(-3 * STEP), ms(3)); // clamps at the top
        assert_eq!(ui.level().unwrap().cursor, 0);
    }

    #[test]
    fn left_drills_right_backs_and_zones_keep_their_place() {
        let mut ui = ui_at(76);
        ui.input(Input::MenuWheel(2 * STEP), ms(1));
        ui.input(Input::Pressed(Button::Left), ms(2)); // artist -> albums
        ui.input(Input::Pressed(Button::Left), ms(3)); // album -> tracks
        assert!(matches!(ui.current_item(), Some(Item::Track(_))));
        ui.input(Input::Pointer(70), ms(4));
        ui.input(Input::Pointer(76), ms(5));
        assert!(matches!(ui.current_item(), Some(Item::Track(_))));
        ui.input(Input::Pressed(Button::Right), ms(6));
        ui.input(Input::Pressed(Button::Right), ms(7));
        assert_eq!(ui.current_item(), Some(Item::Artist(2)));
    }

    #[test]
    fn go_plays_and_long_go_enqueues() {
        let mut ui = ui_at(62);
        ui.input(Input::Pressed(Button::Go), ms(1));
        let fx = ui.input(Input::Released(Button::Go), ms(50));
        assert!(matches!(fx[..], [Effect::Play(_)]));
        ui.input(Input::Pressed(Button::Go), ms(100));
        ui.input(Input::LongPress(Button::Go), ms(900)); // opens on ADD TO QUEUE
        let fx = ui.input(Input::Released(Button::Go), ms(1000));
        assert!(matches!(fx[..], [Effect::Enqueue(ref u)] if u.len() == 1));
        ui.input(Input::Pointer(30), ms(1100));
        assert_eq!(ui.zone().name, "QUEUE");
        assert_eq!(ui.level().unwrap().items.len(), 2, "PREVIOUS QUEUE and the track");
    }

    /// C2: GO on a track queues that track alone, not the album from it.
    #[test]
    fn go_on_a_track_in_an_album_plays_only_that_track() {
        let mut ui = ui_at(70); // ALBUMS
        ui.input(Input::Pressed(Button::Left), ms(1)); // album -> the track list, at its tracks
        ui.input(Input::MenuWheel(STEP), ms(2)); // the second track
        ui.input(Input::Pressed(Button::Go), ms(3));
        let fx = ui.input(Input::Released(Button::Go), ms(4));
        let lib = Library::generate();
        let album = &lib.albums[lib.albums_in_order()[0]];
        let track = &lib.tracks[album.tracks[1]];
        assert_eq!(fx, vec![Effect::Play(PlayRequest { uri: track.uri.clone(), start: None })]);
        // shown at once, before Music Assistant reports it
        assert_eq!(ui.now_playing().unwrap().title, track.title);
        assert!(ui.is_playing(Item::Track(album.tracks[1])));
    }

    /// C2: LEFT on an artist opens the whole album list at that artist's albums, LEFT on an
    /// album the whole track list at its tracks, numbered; TITLES has no numbers.
    #[test]
    fn left_opens_the_whole_list_at_the_item() {
        let lib = Library::generate();
        let mut ui = ui_at(76); // ARTISTS
        ui.input(Input::MenuWheel(3 * STEP), ms(1));
        let Some(Item::Artist(a)) = ui.current_item() else { panic!() };
        ui.input(Input::Pressed(Button::Left), ms(2));
        let l = ui.level().unwrap();
        assert_eq!(l.items.len(), lib.albums.len(), "not filtered");
        assert_eq!(ui.current_item(), Some(Item::Album(lib.artists[a].albums[0])));
        ui.input(Input::Pressed(Button::Left), ms(3));
        let l = ui.level().unwrap();
        assert_eq!(l.items.len(), lib.tracks.len(), "not filtered");
        let first = lib.albums[lib.artists[a].albums[0]].tracks[0];
        assert_eq!(ui.current_item(), Some(Item::Track(first)));
        assert_eq!(ui.row_label(l, Item::Track(first)), format!("1 - {}", lib.tracks[first].title));
        // RIGHT goes back to the album, then the artist
        ui.input(Input::Pressed(Button::Right), ms(4));
        assert_eq!(ui.current_item(), Some(Item::Album(lib.artists[a].albums[0])));
        ui.input(Input::Pressed(Button::Right), ms(5));
        assert_eq!(ui.current_item(), Some(Item::Artist(a)));
        // TITLES: no numbers
        ui.input(Input::Pointer(62), ms(6));
        let l = ui.level().unwrap();
        let t = ui.current_item().unwrap();
        assert_eq!(ui.row_label(l, t), ui.label(t));
    }

    #[test]
    fn a_new_library_keeps_every_list_in_place() {
        let mut ui = ui_at(76); // ARTISTS
        ui.input(Input::MenuWheel(3 * STEP), ms(1));
        ui.input(Input::Pressed(Button::Left), ms(2)); // artist -> albums
        let before = ui.current_item().map(|i| ui.uri_of(i).unwrap().to_owned());
        // the same library with one artist more, sorted first
        let mut lib = Library::generate();
        lib.artists.push(library::Artist { name: "0 First".into(), albums: vec![], uri: "x://new".into(), sort: "0".into() });
        ui.set_library(lib);
        assert_eq!(ui.stacks[ui.zone_index()].len(), 2, "still drilled into the artist");
        assert_eq!(ui.current_item().map(|i| ui.uri_of(i).unwrap().to_owned()), before);
        ui.input(Input::Pressed(Button::Right), ms(3));
        assert_eq!(ui.level().unwrap().cursor, 4, "the artist moved down one row with it");
    }

    #[test]
    fn album_step_follows_the_albums_list() {
        let mut ui = ui_at(0);
        let lib = Library::generate();
        let order = lib.albums_in_order();
        assert_eq!(ui.album_step(1), Some(lib.albums[order[0]].uri.clone()), "nothing playing: the first");
        ui.set_now_playing(Some(NowPlaying {
            album_uri: Some(lib.albums[order[5]].uri.clone()),
            playing: true,
            ..Default::default()
        }));
        assert_eq!(ui.album_step(1), Some(lib.albums[order[6]].uri.clone()));
        assert_eq!(ui.album_step(-1), Some(lib.albums[order[4]].uri.clone()));
        // a report without a cover takes the album's from the library
        assert_eq!(ui.now_playing().unwrap().cover, lib.albums[order[5]].cover);
    }

    /// QUEUE as captured (C5): PREVIOUS QUEUE, then the whole queue with the played tracks,
    /// the current one marked; GO jumps without changing it.
    #[test]
    fn the_queue_shows_all_of_it_and_go_jumps_in_it() {
        let mut ui = ui_at(5);
        let e = |t: &str, n| QueueEntry { title: t.into(), number: Some(n), uri: Some(format!("x://{t}")), ..Default::default() };
        ui.set_queue(Queue { entries: vec![e("One", 1), e("Two", 2), e("Three", 3)], first: 10, current: Some(1) });
        ui.input(Input::Pointer(34), ms(1)); // QUEUE
        assert_eq!(ui.zone().name, "QUEUE");
        let l = ui.level().unwrap();
        assert_eq!(l.items[0], Item::PreviousQueue);
        assert_eq!(ui.label(l.items[0]), "PREVIOUS QUEUE");
        assert_eq!(ui.current_item(), Some(Item::Queued(1)), "on the track playing");
        assert_eq!(ui.label(Item::Queued(0)), "1 - One", "played tracks stay, numbered");
        assert!(ui.is_playing(Item::Queued(1)));
        ui.input(Input::MenuWheel(STEP), ms(2));
        assert_eq!(go(&mut ui, 3), vec![Effect::PlayQueueIndex(12)], "MA's own index");
        assert!(ui.is_playing(Item::Queued(2)));
        // PREVIOUS QUEUE does nothing yet
        ui.input(Input::MenuWheel(-3 * STEP), ms(1000));
        assert_eq!(ui.current_item(), Some(Item::PreviousQueue));
        assert_eq!(go(&mut ui, 1001), vec![]);
    }

    #[test]
    fn now_playing_go_toggles_and_left_right_step_tracks() {
        let mut ui = ui_at(5); // NOW PLAYING
        ui.set_now_playing(Some(NowPlaying { title: "x".into(), playing: true, ..Default::default() }));
        ui.input(Input::Pressed(Button::Go), ms(1));
        assert_eq!(ui.input(Input::Released(Button::Go), ms(2)), vec![Effect::Click, Effect::Transport(Transport::PlayPause)]);
        assert!(!ui.now_playing().unwrap().playing, "shown paused at once");
        assert_eq!(ui.input(Input::Pressed(Button::Left), ms(3)), vec![Effect::Click, Effect::Transport(Transport::Previous)]);
        assert_eq!(ui.input(Input::Pressed(Button::Right), ms(4)), vec![Effect::Click, Effect::Transport(Transport::Next)]);
        // a long GO on now-playing opens nothing and plays nothing
        ui.input(Input::Pressed(Button::Go), ms(10));
        ui.input(Input::LongPress(Button::Go), ms(900));
        assert_eq!(ui.input(Input::Released(Button::Go), ms(1000)), vec![]);
        // elsewhere LEFT still drills in
        ui.input(Input::Pointer(76), ms(1100));
        assert_eq!(ui.input(Input::Pressed(Button::Left), ms(1200)), vec![Effect::Click]);
    }

    #[test]
    fn long_go_elsewhere_in_the_menu_does_not_enqueue() {
        let mut ui = ui_at(62);
        ui.input(Input::Pressed(Button::Go), ms(100));
        ui.input(Input::LongPress(Button::Go), ms(900));
        ui.input(Input::MenuWheel(-STEP), ms(950)); // to BLUE
        let fx = ui.input(Input::Released(Button::Go), ms(1000));
        assert!(fx.is_empty());
    }

    #[test]
    fn an_unknown_volume_shows_full() {
        let mut ui = ui_at(0);
        ui.set_volume_known(false);
        ui.set_volume(45);
        ui.input(Input::VolumeWheel(4), ms(1));
        assert_eq!(ui.volume_level_shown(ms(200)), volume::level(MAX_VOLUME, MAX_VOLUME));
    }

    #[test]
    fn volume_is_clamped_and_reported() {
        let mut ui = ui_at(0);
        // stock: 3.47 counts a step, at most every 100 ms, at most 2 steps (1 after a rest)
        assert_eq!(ui.input(Input::VolumeWheel(3), ms(1)), vec![]);
        assert_eq!(ui.input(Input::VolumeWheel(1), ms(2)), vec![Effect::Volume(35)]);
        assert_eq!(ui.input(Input::VolumeWheel(20), ms(150)), vec![Effect::Volume(37)]);
        for i in 0..40 {
            ui.input(Input::VolumeWheel(20), ms(300 + 110 * i));
        }
        assert_eq!(ui.volume(), MAX_VOLUME);
    }

    #[test]
    fn blanks_on_the_half_hour_tick_and_swallows_the_waking_input() {
        let mut ui = ui_at(76);
        assert_eq!(ui.tick(ms(1_799_999)), vec![]);
        assert_eq!(ui.tick(ms(1_800_000)), vec![Effect::StopLocalPlayback, Effect::Backlight(false)]);
        assert!(ui.scene(ms(1_800_001)).items.is_empty());
        assert_eq!(ui.tick(ms(1_810_000)), vec![Effect::LedRefresh]);
        assert_eq!(ui.input(Input::MenuWheel(STEP), ms(1_815_000)), vec![Effect::Backlight(true)]);
        assert_eq!(ui.zone().kind, ViewKind::NowPlaying);
        ui.input(Input::Pointer(77), ms(1_815_100));
        assert_eq!(ui.level().unwrap().cursor, 0); // the waking wheel turn did not scroll
    }

    #[test]
    fn returns_to_now_playing_after_three_minutes_once_something_plays() {
        let mut ui = ui_at(62);
        assert_eq!(ui.next_timer(), Some(ms(1_800_000))); // nothing playing: no return timer
        ui.input(Input::Pressed(Button::Go), ms(1));
        ui.input(Input::Released(Button::Go), ms(50));
        ui.input(Input::Pointer(76), ms(1000));
        ui.tick(ms(180_999));
        assert_eq!(ui.zone().name, "ARTISTS");
        ui.tick(ms(181_000));
        assert_eq!(ui.zone().kind, ViewKind::NowPlaying);
    }

    #[test]
    fn playing_keeps_the_screen_on_for_twelve_hours() {
        let mut ui = ui_at(62);
        ui.input(Input::Pressed(Button::Go), ms(1));
        ui.input(Input::Released(Button::Go), ms(50)); // plays (fake library)
        let t0 = 50;
        for k in 1..24u64 {
            assert!(!ui.tick(ms(t0 + k * 1_800_000)).contains(&Effect::Backlight(false)));
        }
        assert_eq!(ui.tick(ms(t0 + 24 * 1_800_000)), vec![Effect::StopLocalPlayback, Effect::Backlight(false)]);
    }

    #[test]
    fn first_standby_returns_to_now_playing_second_is_standby() {
        let mut ui = ui_at(76);
        assert_eq!(ui.standby(ms(10)), vec![]);
        assert_eq!(ui.zone().kind, ViewKind::NowPlaying);
        assert_eq!(ui.standby(ms(20)), vec![Effect::Standby]);
        // the core sends it on and the room's standby comes back as blank()
        assert_eq!(ui.blank(ms(21)), vec![Effect::StopLocalPlayback, Effect::Backlight(false)]);
        assert_eq!(ui.blank(ms(22)), vec![]);
    }

    #[test]
    fn source_stopped_blanks_unless_something_local_listens() {
        let mut ui = ui_at(0);
        ui.set_playing(true);
        assert_eq!(ui.source_stopped(true, ms(10)), vec![]);
        assert!(!ui.blanked());
        assert_eq!(ui.source_stopped(false, ms(20)), vec![Effect::StopLocalPlayback, Effect::Backlight(false)]);
        assert!(ui.blanked());
    }

    #[test]
    fn scrolling_animates_then_settles() {
        let mut ui = ui_at(76);
        // let the beam reach the pointer and dim
        for f in 0..180 {
            ui.scene(ms(17 * f));
        }
        assert_eq!(ui.next_frame(ms(3100)), None);
        ui.input(Input::MenuWheel(5 * STEP), ms(3101));
        assert!(ui.next_frame(ms(3101)).is_some());
        for f in 0..60 {
            ui.scene(ms(3101 + 17 * f));
        }
        assert_eq!(ui.next_frame(ms(4200)), None);
    }

    #[test]
    fn a_view_change_fades_out_goes_black_and_fades_in() {
        let mut ui = ui_at(76);
        ui.scene(ms(0));
        ui.scene(ms(600));
        let before = texts(&ui.scene(ms(990)));
        ui.input(Input::Pointer(70), ms(1000)); // ARTISTS -> ALBUMS
        let black = texts(&ui.scene(ms(1200))); // only the arc's labels
        assert!(black < before, "content is gone while black ({before} -> {black})");
        let back = texts(&ui.scene(ms(1500)));
        assert!(back > black, "content is back after the fade ({black} -> {back})");
        // then nothing more once the beam has dimmed
        for f in 0..20 {
            ui.scene(ms(1500 + 17 * f));
        }
        assert_eq!(ui.next_frame(ms(1900)), None);
    }

    #[test]
    fn the_frame_ending_a_fade_is_still_owed_after_the_fade() {
        let mut ui = ui_at(76);
        ui.scene(ms(0));
        ui.scene(ms(900));
        ui.input(Input::Pointer(70), ms(1000));
        ui.scene(ms(1425)); // the last frame inside the fade
        let due = ui.next_frame(ms(1445)).expect("one more frame");
        assert!(due <= ms(1445));
        ui.scene(ms(1445));
        for f in 1..20 {
            ui.scene(ms(1445 + 17 * f));
        }
        assert_eq!(ui.next_frame(ms(1800)), None, "the beam's dimming was all that was left");
    }

    #[test]
    fn the_pointer_picks_zones_as_the_stock_does() {
        // N.MUSIC as captured on 27 Nov 2026 (ui/INDEX.md): 0-15 and 100+ now-playing
        for (p, name) in [
            (5u8, "NOW PLAYING"),
            (34, "QUEUE"),
            (52, "FAVOURITES"),
            (62, "TITLES"),
            (70, "ALBUMS"),
            (76, "ARTISTS"),
            (81, "COVERS"),
            (90, "MODE"),
        ] {
            assert_eq!(ui_at(p).zone().name, name, "pointer {p}");
        }
        let top = ui_at(110);
        assert_eq!(top.zone_index(), top.zones.len() - 1);
        // every zone's own pointer value shows it
        for set in [n_music_zones(), settings_zones(false), settings_zones(true)] {
            let mut ui = ui_at(64);
            ui.zones = set.clone();
            for i in 0..set.len() {
                assert_eq!(ui.zone_at(zone_pointer(&set, i)), i, "{}", set[i].name);
            }
        }
    }

    #[test]
    fn the_beam_eases_and_snaps_off_the_top() {
        let mut ui = ui_at(64);
        ui.scene(ms(0));
        ui.input(Input::Pointer(94), ms(1));
        ui.input(Input::Pointer(96), ms(2)); // moving up past 94: off the top
        assert_eq!(ui.pointer, arc::TOP);
        ui.scene(ms(17));
        assert!(ui.beam < arc::angle(arc::TOP));
        for f in 2..40 {
            ui.scene(ms(17 * f));
        }
        assert_eq!(ui.beam, arc::angle(arc::TOP));
        ui.input(Input::Pointer(110), ms(690));
        ui.input(Input::Pointer(100), ms(700)); // coming back down: not snapped
        assert_eq!(ui.pointer, 100);
        assert_eq!(ui.zone().name, "MODE");
    }

    #[test]
    fn go_on_settings_swaps_the_arc() {
        let mut ui = ui_at(92); // MODE
        ui.input(Input::MenuWheel(3 * STEP), ms(1)); // to SETTINGS
        ui.input(Input::Pressed(Button::Go), ms(2));
        let fx = ui.input(Input::Released(Button::Go), ms(3));
        assert_eq!(fx, vec![Effect::SettingsOpened, Effect::SelectSource("SETTINGS")]);
        ui.input(Input::Pointer(75), ms(4));
        assert_eq!(ui.zone().name, "SYSTEM SETTINGS");
        ui.input(Input::Pointer(92), ms(5));
        ui.input(Input::MenuWheel(-3 * STEP), ms(6)); // back to N.MUSIC
        ui.input(Input::Pressed(Button::Go), ms(7));
        ui.input(Input::Released(Button::Go), ms(8));
        ui.input(Input::Pointer(76), ms(9));
        assert_eq!(ui.zone().name, "ARTISTS");
    }

    /// N.RADIO picked in MODE: the arc shows the stock order, FAVOURITES holds the colour lists
    /// and numbered slots (empty ones as a bare number), GO on a filled one plays that number,
    /// and N.MUSIC puts its own lists back.
    #[test]
    fn n_radio_shows_its_favourites() {
        let mut ui = ui_at(92); // MODE
        ui.set_radio_presets(vec![(1, "BBC World Service".into()), (8, "Deutschlandfunk".into())]);
        ui.input(Input::MenuWheel(STEP), ms(1)); // N.RADIO
        ui.input(Input::Pressed(Button::Go), ms(2));
        assert_eq!(ui.input(Input::Released(Button::Go), ms(3)), vec![Effect::SelectSource("N.RADIO")]);
        assert!(ui.in_radio());
        let top_first: Vec<&str> = ui.labelled_zones().into_iter().rev().map(|z| ui.zones[z].name).collect();
        assert_eq!(top_first, ["MODE", "GENRES", "LANGUAGES", "COUNTRIES", "NAMES", "FAVOURITES"]);
        // the stock's pointer ranges (C6)
        for (p, name) in [(33u8, "FAVOURITES"), (48, "NAMES"), (58, "COUNTRIES"), (69, "LANGUAGES"), (79, "GENRES"), (90, "MODE")]
        {
            assert_eq!(ui.zone_at(p), ui.zones.iter().position(|z| z.name == name).unwrap(), "pointer {p}");
        }
        let favs = n_radio_zones().iter().position(|z| z.root == Root::RadioFavourites).unwrap();
        ui.input(Input::Pointer(zone_pointer(&n_radio_zones(), favs)), ms(10_000));
        assert_eq!(ui.zone().name, "FAVOURITES");
        let labels: Vec<String> = ui.level().unwrap().items.iter().map(|i| ui.label(*i)).collect();
        assert_eq!(labels[..6], ["RED", "GREEN", "YELLOW", "BLUE", "01 BBC World Service", "02"]);
        assert_eq!(labels[11], "08 Deutschlandfunk");
        assert_eq!(labels.len(), 4 + MIN_SLOTS as usize);
        ui.input(Input::MenuWheel(5 * STEP), ms(10_010)); // slot 02, empty
        assert_eq!(go(&mut ui, 10_015), vec![]);
        ui.input(Input::MenuWheel(6 * STEP), ms(10_020)); // slot 08
        ui.input(Input::Pressed(Button::Go), ms(10_025));
        assert_eq!(ui.input(Input::Released(Button::Go), ms(10_030)), vec![Effect::Click, Effect::PlayPreset(8)]);
        assert_eq!(ui.now_playing().unwrap().title, "Deutschlandfunk");
        assert!(!ui.scene(ms(11_000)).items.is_empty());
        // a link room starts N.MUSIC: its lists come back
        ui.show_source_zones(false, ms(12_000));
        assert!(!ui.in_radio());
        assert!(ui.zones.iter().any(|z| z.name == "ARTISTS"));
    }

    fn go(ui: &mut Ui, t: u64) -> Vec<Effect> {
        ui.input(Input::Pressed(Button::Go), ms(t));
        ui.input(Input::Released(Button::Go), ms(t + 1))
    }

    fn directory() -> Arc<radio::directory::Directory> {
        use radio::directory::{genres_of, DirStation, Directory, Row};
        let row = |name: &str, country: &str, tags: &str, pop: u32| Row {
            station: DirStation {
                name: name.into(),
                uuid: name.into(),
                url: format!("http://{name}").into(),
                country: country.into(),
            },
            genres: genres_of(tags),
            languages: "German".into(),
            popularity: pop,
        };
        Arc::new(Directory::build(
            vec![
                row("Bayern 3", "Germany", "pop", 10),
                row("Deutschlandfunk", "Germany", "news", 500),
                row("SWR3", "Germany", "pop", 90),
            ],
            1,
        ))
    }

    /// The directory on the N.RADIO arc: GENRES opens a genre (GO or LEFT), its stations come
    /// most popular first, and GO plays one through Music Assistant's Radio Browser item.
    #[test]
    fn n_radio_browses_the_directory() {
        let mut ui = ui_at(92);
        ui.set_radio_directory(directory());
        ui.input(Input::MenuWheel(STEP), ms(1)); // N.RADIO
        go(&mut ui, 2);
        let zones = n_radio_zones();
        let genres = zones.iter().position(|z| z.root == Root::RadioGenres).unwrap();
        ui.input(Input::Pointer(zone_pointer(&zones, genres)), ms(10_000));
        assert_eq!(ui.zone().name, "GENRES");
        assert_eq!(ui.label(ui.current_item().unwrap()), "News");
        ui.input(Input::MenuWheel(STEP), ms(10_010)); // Pop
        assert_eq!(go(&mut ui, 10_020), vec![Effect::Click]);
        assert_eq!(ui.label(ui.current_item().unwrap()), "SWR3", "most popular first");
        let fx = go(&mut ui, 10_040);
        assert!(
            matches!(&fx[..], [Effect::Click, Effect::PlayStation(p)] if p.uri == "radiobrowser://radio/SWR3" && p.url == "http://SWR3"),
            "{fx:?}"
        );
        let names = zones.iter().position(|z| z.root == Root::RadioNames).unwrap();
        ui.input(Input::Pointer(zone_pointer(&zones, names)), ms(20_000));
        assert_eq!(ui.zone().name, "NAMES");
        assert_eq!(ui.label(ui.current_item().unwrap()), "Bayern 3");
        assert!(!ui.scene(ms(21_000)).items.is_empty());
    }

    /// C6: long GO on a station opens ADD TO with the slots, on 01; the release puts the station
    /// in the slot under the cursor.
    #[test]
    fn long_go_on_a_station_adds_it_to_a_favourite_slot() {
        let mut ui = ui_at(92);
        ui.set_radio_directory(directory());
        ui.set_radio_presets(vec![(1, "BBC World Service".into())]);
        ui.input(Input::MenuWheel(STEP), ms(1)); // N.RADIO
        go(&mut ui, 2);
        let zones = n_radio_zones();
        let names = zones.iter().position(|z| z.root == Root::RadioNames).unwrap();
        ui.input(Input::Pointer(zone_pointer(&zones, names)), ms(10_000));
        assert_eq!(ui.label(ui.current_item().unwrap()), "Bayern 3");
        ui.input(Input::Pressed(Button::Go), ms(10_010));
        assert_eq!(ui.input(Input::LongPress(Button::Go), ms(11_000)), vec![Effect::Click]);
        assert_eq!(ui.context, Some(0), "opens on 01");
        assert_eq!(ui.context_entries()[..2], ["01 BBC World Service", "02"]);
        ui.input(Input::MenuWheel(STEP), ms(11_100)); // 02
        let fx = ui.input(Input::Released(Button::Go), ms(11_200));
        assert!(matches!(&fx[..], [Effect::SetFavourite { number: 2, station }] if station.name == "Bayern 3"), "{fx:?}");
        assert_eq!(ui.slot_label(2), "02 Bayern 3", "shown at once");
        assert!(ui.context.is_none());
        // a long GO on 01 replaces it
        ui.input(Input::Pressed(Button::Go), ms(12_000));
        ui.input(Input::LongPress(Button::Go), ms(13_000));
        let fx = ui.input(Input::Released(Button::Go), ms(13_100));
        assert!(matches!(&fx[..], [Effect::SetFavourite { number: 1, .. }]), "{fx:?}");
    }

    /// C7: LEFT and RIGHT on N.RADIO's now-playing step through the list the station came
    /// from; after a favourite, the core steps (as the Beo4's arrows do).
    #[test]
    fn n_radio_now_playing_steps_the_list_the_station_came_from() {
        let mut ui = ui_at(92);
        ui.set_radio_directory(directory());
        ui.input(Input::MenuWheel(STEP), ms(1)); // N.RADIO
        go(&mut ui, 2);
        let zones = n_radio_zones();
        let names = zones.iter().position(|z| z.root == Root::RadioNames).unwrap();
        ui.input(Input::Pointer(zone_pointer(&zones, names)), ms(10_000));
        go(&mut ui, 10_010); // Bayern 3
        ui.input(Input::Pointer(5), ms(10_100)); // now-playing
        let fx = ui.input(Input::Pressed(Button::Right), ms(10_200));
        assert!(matches!(&fx[..], [Effect::Click, Effect::PlayStation(p)] if p.name == "Deutschlandfunk"), "{fx:?}");
        assert_eq!(ui.now_playing().unwrap().title, "Deutschlandfunk");
        let fx = ui.input(Input::Pressed(Button::Left), ms(10_300));
        assert!(matches!(&fx[..], [Effect::Click, Effect::PlayStation(p)] if p.name == "Bayern 3"), "{fx:?}");
        assert_eq!(ui.input(Input::Pressed(Button::Left), ms(10_400)), vec![], "the top of the list");
        ui.radio_tuned_favourite();
        assert_eq!(ui.input(Input::Pressed(Button::Right), ms(10_500)), vec![Effect::Click, Effect::Transport(Transport::Next)]);
    }

    /// C14: A.AUX shows only MODE on the arc, and its text-only now-playing ignores the keys.
    #[test]
    fn a_aux_has_only_mode_and_ignores_keys_on_now_playing() {
        let mut ui = ui_at(92);
        ui.input(Input::MenuWheel(2 * STEP), ms(1)); // A.AUX
        assert_eq!(go(&mut ui, 2), vec![Effect::SelectSource("A.AUX")]);
        ui.set_plain_source(Some("A.AUX"));
        let names: Vec<&str> = ui.zones.iter().map(|z| z.name).collect();
        assert_eq!(names, ["NOW PLAYING", "MODE", "NOW PLAYING"]);
        ui.input(Input::Pointer(64), ms(10_000));
        assert_eq!(ui.zone().name, "MODE");
        ui.input(Input::Pointer(5), ms(10_100));
        for b in [Button::Go, Button::Left, Button::Right] {
            assert_eq!(ui.input(Input::Pressed(b), ms(10_200)), vec![]);
            assert_eq!(ui.input(Input::LongPress(b), ms(11_000)), vec![]);
            assert_eq!(ui.input(Input::Released(b), ms(11_100)), vec![]);
        }
        // the core follows a source picked elsewhere: still MODE alone while A.AUX is set
        ui.show_source_zones(false, ms(12_000));
        assert_eq!(ui.zones.len(), 3);
        ui.set_plain_source(None);
        ui.show_source_zones(false, ms(13_000));
        assert!(ui.zones.iter().any(|z| z.name == "ARTISTS"));
    }

    /// After boot, before a source is picked (shots 0304-0312): the label follows the pointer
    /// (one click per label), the view stays the MODE list, and GO there picks a source.
    #[test]
    fn before_a_source_is_picked_only_the_label_moves() {
        let mut ui = Ui::new(Library::generate());
        assert!(ui.no_source());
        ui.input(Input::Pointer(76), ms(0));
        assert_eq!(ui.zone().name, "MODE");
        assert_eq!(ui.zones[ui.pointer_zone()].name, "ARTISTS");
        assert_eq!(ui.input(Input::Pointer(70), ms(10)), vec![Effect::Click]);
        assert_eq!(ui.zones[ui.pointer_zone()].name, "ALBUMS");
        assert_eq!(ui.zone().name, "MODE");
        assert!(ui.switch.is_none(), "no fade: the view did not change");
        ui.input(Input::Pointer(5), ms(20));
        assert_eq!(ui.zone().name, "MODE", "not now-playing either");
        assert_eq!(ui.current_item(), Some(Item::Source("N.MUSIC")));
        assert_eq!(go(&mut ui, 30), vec![Effect::SelectSource("N.MUSIC")]);
        assert!(!ui.no_source());
        assert_eq!(ui.zone().kind, ViewKind::NowPlaying);
        // the room lets go: back to the state after boot
        ui.set_now_playing(Some(NowPlaying { title: "x".into(), playing: true, ..Default::default() }));
        ui.clear_source(ms(100));
        assert!(ui.no_source() && ui.now_playing().is_none());
        assert_eq!(ui.zone().name, "MODE");
        // a source started elsewhere ends it too
        ui.show_source_zones(true, ms(200));
        assert!(!ui.no_source() && ui.in_radio());
    }

    /// C3 and C5: a long GO on now-playing pauses, and PAUSE takes the title's place; the
    /// title carries the track number while playing.
    #[test]
    fn long_go_on_now_playing_pauses_and_shows_pause() {
        let mut ui = ui_at(5);
        ui.set_now_playing(Some(NowPlaying { title: "Fratres".into(), number: Some(3), playing: true, ..Default::default() }));
        let has = |ui: &mut Ui, t: &str, at| {
            ui.scene(ms(at)).items.iter().any(|p| matches!(p, render::Primitive::Text { text, .. } if text == t))
        };
        assert!(has(&mut ui, "3 - Fratres", 10_000));
        ui.input(Input::Pressed(Button::Go), ms(10_010));
        assert_eq!(ui.input(Input::LongPress(Button::Go), ms(11_000)), vec![Effect::Click, Effect::Transport(Transport::Pause)]);
        assert_eq!(ui.input(Input::Released(Button::Go), ms(11_100)), vec![]);
        assert!(has(&mut ui, "PAUSE", 11_200));
        assert!(!has(&mut ui, "3 - Fratres", 11_300));
    }

    #[test]
    fn every_view_draws() {
        let mut ui = ui_at(64);
        for (i, p) in [0u8, 30, 50, 62, 70, 76, 82, 92].into_iter().enumerate() {
            let t = ms(10_000 * (i as u64 + 1));
            ui.input(Input::Pointer(p), t);
            assert!(!ui.scene(t + ms(1000)).items.is_empty(), "pointer {p}");
        }
    }
}
