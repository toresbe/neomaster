# N.RADIO presets

A B&O system picks a radio station by number. neomaster keeps a numbered preset list and plays
each preset as a Music Assistant (MA) radio station on the BM5's MA player.

## Where numbers come from

| Input | Path | Handled in |
|---|---|---|
| A link room or timer asks us (link source) for N.RADIO at a channel | SOURCE_CONNECT short form, byte 2 (`masterlink::protocol::source_connect`) | `SourceCenter` -> `Effect::SourceChannel` |
| A room asks us (audio master) for N.RADIO at a channel | GOTO_SOURCE / LINK_CONNECT_COMMAND_1, byte 2 (`link_connect::requested_channel`) | `AudioMaster` -> `Effect::SourceChannel` |
| Beo4 digits, ▲ ▼ in a link room | SOURCE_CONTROL `<source> <key>` | `Effect::SourceKey` |
| Beo4 digits, ▲ ▼ at the BM5 (audio master) | the PC2's IR eye | `Link::ir_key` -> `AppEffect::SourceKey` |
| The panel | MODE > N.RADIO swaps the arc to (top first) MODE, GENRES, LANGUAGES, COUNTRIES, NAMES, FAVOURITES; GO on a numbered FAVOURITES slot (`ui::Effect::PlayPreset`) | `Core::radio_preset` (debug: `neomaster debug radio N`) |
| The panel, long GO on a station | ADD TO menu of the numbered slots, opening on 01; the release stores the station there (`ui::Effect::SetFavourite`) and the file is saved | `Core::effects` |

`radio::Tuner` turns these into a preset: a channel plays that preset; Beo4 digits commit
2.0 s after the last one, as the stock BM5 does (a single digit waits too; 1 then 2 within 2 s =
12; each digit restarts the wait), and a number with no preset behind it is ignored; ▲ ▼ step to the next defined
preset, wrapping. N.RADIO picked without a number resumes the last preset (saved), else the first.
The arc follows N.RADIO started from a link room or the remote too (`Ui::show_source_zones`).
When a room connects N.RADIO with a channel, the core starts that preset directly, not the last
one first. A repeat request for the preset already playing (the timer's follow-up GOTO_SOURCE)
changes nothing.

The wake-up timer of 27 Nov 2026, 06:59 (`work/ml_wake_timer_0700.txt` in rea-local) is a test:
`core::tests::wake_up_timer_plays_preset_8` replays its two SOURCE_CONNECTs and the RELEASE.

## The preset file

Until the settings file lands, the presets have their own file: `$NEOMASTER_RADIO_PRESETS`, else
`/etc/neomaster/radio-presets.toml` as root (the BM5), else
`$XDG_CONFIG_HOME/neomaster/radio-presets.toml`. `radio::Presets` is plain serde data, so it can
move into the settings file as a `[n_radio]` table unchanged.

```toml
last = 8                       # the preset played last; neomaster rewrites this

[[preset]]
number = 8                     # 1-99
name = "Deutschlandfunk"
uri = "library://radio/3"      # any MA URI; leave it out to look the name up
```

A preset with a name and no `uri` is looked up the first time it plays: the MA library first, then
every radio provider (`music/search`, media type radio; exact name, then prefix, then the first
hit). A station found by search is added to the MA library, and its `library://radio/<id>` URI is
written back to the file. Name matching is a convenience: check what it picked (the log says) and
put the URI you want in the file. In a test, "NRK P1" matched "NRK P1 Buskerud".

Searching needs a radio provider in MA. Radio Browser (`radiobrowser`) has no account and covers
the stations tested; TuneIn works too.

## Music Assistant

The N.RADIO actor (`crates/neomaster/src/radio_actor.rs`) plays with
`player_queues/play_media` (option `replace`) on the BM5's queue, and stops that queue when N.RADIO
stops or another source takes over. It takes the server, the queue and the token from the
settings' `[music_assistant]` (`url`, `player_id`, and `MA_TOKEN` or `token_file`; `MA_URL` and
`NEOMASTER_MA_PLAYER` override them for a run); without them N.RADIO tunes and logs but plays
nothing. Several quick presses only start the newest station.

Tested on 27 Nov 2026 against MA 2.10.13 with a silent Sendspin player (`bm5_player` on the ALSA
`null` device) and `neomaster --headless` driven over the debug socket: the timer's SOURCE_CONNECT
found and played Deutschlandfunk (Radio Browser), a link room's digit 1 switched to preset 1, and
RELEASE stopped the queue.

## Importing the stock presets

The stock BeoSound 5 software keeps N.RADIO in SQLite, `E:\Cache\Data\nradio.db` on the BM5's
data partition (`/dev/sda3`, label "Data"). Copied from Tore's BM5 on 28 Nov 2026 (read-only
mount) and read:

- `favorite_list` rows 1-4 are the colour lists RED, GREEN, YELLOW and BLUE (99 items each, all
  empty here). Rows 5-103 are lists named `01` to `99` with room for one item each: **these are the
  numbered presets**, the numbers Beo4 digits and link channels select.
- `favorite_list_item` holds the stations (`entity_type` 12): name, stream URL, country, and the
  `station.id` in the 66,000-station directory B&O's service filled in.
- Tore's presets: 1 BBC World Service, 2 KUOW FM, 3 NRK Nyheter, 5 NRK Jazz, 6 WFMU, 7 Radio Nova,
  8 Deutschlandfunk. Preset 8 matches the wake-up timer's channel 8 on the link.

`radio::stock` (feature `stock`) reads this, and the example writes the preset file:

```sh
sudo mount -t ntfs-3g -o ro /dev/sda3 /mnt/e     # on the BM5; never read-write, Windows must boot
cp /mnt/e/Cache/Data/nradio.db /tmp/ && sudo umount /mnt/e
cargo run -p radio --features stock --example import_stock -- /tmp/nradio.db /etc/neomaster/radio-presets.toml
```

The stock stream URL becomes the preset's URI; Music Assistant plays a plain http(s) URL as a
radio station (`builtin://radio/<url>`), so no name matching is involved. All seven of Tore's
URLs resolved in MA 2.10.13. `crates/radio/radio-presets.example.toml` is that import.

## What BeoNetRadio.exe showed (older N.RADIO)

Before the SQLite database turned up, `BeoNetRadio.exe` (the older Delphi N.RADIO, Ghidra project
`work/ghidra-radio`, annotations `work/ghidra-annotations/beonetradio_presets.tsv`) was read:
the same four colour lists capped by `MaxItemsInColorPlaylist` = 99, the last item per colour in
`LastPlayedColoredFavItem.beo`, a DBISAM database (`RadioFiles`, `RadioFavoriteMaster`,
`RadioFavoriteDetails`), and Beo4 input as BeoIpc `Digit`, `ShiftDigit`, `StepUp`, `StepDown`
commands. BeoSound5.exe's database labels are annotated in `work/ghidra-bs5exe`
(`work/ghidra-annotations/bs5exe_nradio_presets.tsv`).

Still unknown: the stock digit timeout, and whether the stock software lets a channel number
reach into the colour lists.

## The station directory (GENRES, COUNTRIES, LANGUAGES, NAMES)

Beyond the presets, N.RADIO browses Radio Browser's directory of working stations (about
58,000) on the panel. The stock BM5's own catalogue (66,406 stations in `nradio.db`) is a frozen
snapshot: of 60 random streams, 45 still answered on 1 Dec 2026. Radio Browser is maintained,
drops dead streams daily, and Music Assistant plays its stations natively.

How it stays fast on the C7:

- **On disk, not on the network.** `radio::directory::db` keeps the directory in SQLite at
  `$NEOMASTER_RADIO_DIRECTORY`, else `/var/lib/neomaster/radio-directory.db` (root), else
  `$XDG_DATA_HOME/neomaster/radio-directory.db`. No list ever waits on Radio Browser or MA.
- **Fetched in pages, written in one go.** `radio::directory::fetch` reads
  `/json/stations?hidebroken=true` 10,000 stations at a time (one request for everything gets a
  502), keeps only name, stream, country, ISO languages, genre mask and popularity, and hands each
  page to the writer before reading the next. The writer inserts everything in one transaction
  with one prepared statement into a new file (journal and sync off) and renames it over the old
  one; a failed refresh leaves the old directory in place.
- **Loaded once into ready lists.** `db::load` is one sorted query; `Directory::build` makes every
  genre, country and language list in one pass (most listened first, Radio Browser's recent
  clicks). The UI shares it (`Arc`) and draws only the rows on screen.
- **Polite to Radio Browser.** Following <https://api.radio-browser.info/>: servers come from a
  DNS lookup of `all.api.radio-browser.info` (reverse names), shuffled, with the next one tried
  on failure; HTTPS; a User-Agent naming neomaster and its repository; country names from
  `countrycode` (the `country` field is deprecated); the full list at most once a week per box;
  and a click reported (`/json/url/<uuid>`) when a Radio Browser station starts playing, since
  the popularity the lists sort by is built from those clicks.
- **Refreshed in the background.** neomaster loads the file at start-up and refreshes it when it
  is missing or a week old, on its own thread at nice 19.

Measured on the BM5 (VIA C7-D, bookworm, neomaster running): refresh 38 s, 15.5 MB file, peak
24 MB RSS; load 1.9 s; 58,767 stations, 29 genres, 224 countries, 138 languages. Desktop:
refresh 10.6 s, load 0.47 s. `cargo run -p radio --features directory --example directory`
repeats the measurement.

Genres are the stock N.RADIO's 29 (`nradio.db`'s `genre` table), matched from Radio Browser's
free-form tags (`radio::directory::genres_of`); stations without a recognised tag are only under
COUNTRIES, LANGUAGES and NAMES. GO on a station plays its `radiobrowser://radio/<uuid>` item in
Music Assistant (needs MA's Radio Browser provider), falling back to the bare stream URL.

Not done yet: storing a directory station as a numbered preset from the panel, and a fast way
through NAMES' 58,000 rows (the wheel moves one row per step there).
