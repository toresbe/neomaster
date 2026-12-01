//! The directory's SQLite file: written whole by [`refresh`], read whole by [`load`].
//!
//! The file is `$NEOMASTER_RADIO_DIRECTORY`, else `radio-directory.db` in neomaster's data
//! directory (`/var/lib/neomaster` as root, else `$XDG_DATA_HOME/neomaster`). A refresh writes a
//! new file with journalling and syncing off (it is thrown away if anything fails), inserts
//! every page in one transaction with one prepared statement, and only then renames it over the
//! old file. [`load`] reads it in one query, already sorted by name.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use log::info;
use rusqlite::{params, Connection, OpenFlags};

use super::fetch::{self, Fetched};
use super::{sort_key, DirStation, Directory, Row};

pub const FILE_NAME: &str = "radio-directory.db";
/// A directory older than this is read again (Radio Browser drops dead streams daily; a week
/// is plenty for a radio's catalogue).
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("NEOMASTER_RADIO_DIRECTORY") {
        return PathBuf::from(p);
    }
    let root = std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m) == 0).unwrap_or(false);
    if root {
        return Path::new("/var/lib/neomaster").join(FILE_NAME);
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("neomaster").join(FILE_NAME)
}

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Io(std::io::Error),
    Fetch(fetch::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sql(e) => write!(f, "sqlite: {e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Fetch(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sql(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
impl From<fetch::Error> for Error {
    fn from(e: fetch::Error) -> Self {
        Error::Fetch(e)
    }
}

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE station (
    uuid TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    sort TEXT NOT NULL,
    url TEXT NOT NULL,
    country TEXT NOT NULL,
    languages TEXT NOT NULL,
    genres INTEGER NOT NULL,
    codec TEXT NOT NULL,
    bitrate INTEGER NOT NULL,
    popularity INTEGER NOT NULL
) WITHOUT ROWID;
";

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Write `stations` (pages of them) into a new database at `path`. Used by [`refresh`] and by
/// tests with canned pages.
pub fn write(
    path: &Path,
    pages: impl FnOnce(&mut dyn FnMut(Vec<Fetched>) -> Result<(), fetch::Error>) -> Result<usize, fetch::Error>,
) -> Result<usize, Error> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("db.tmp");
    let _ = std::fs::remove_file(&tmp);
    let result = (|| -> Result<usize, Error> {
        let mut db = Connection::open(&tmp)?;
        db.execute_batch("PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; PRAGMA page_size = 4096;")?;
        db.execute_batch(SCHEMA)?;
        let tx = db.transaction()?;
        let mut count = 0usize;
        {
            let mut ins = tx.prepare(
                "INSERT OR IGNORE INTO station (uuid, name, sort, url, country, languages, genres, codec, bitrate, popularity) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            let mut insert_err = None;
            let mut sink = |page: Vec<Fetched>| -> Result<(), fetch::Error> {
                for s in page {
                    let r = ins.execute(params![
                        s.uuid,
                        s.name,
                        sort_key(&s.name),
                        s.url,
                        s.country,
                        s.languages,
                        s.genres,
                        s.codec,
                        s.bitrate,
                        s.popularity
                    ]);
                    match r {
                        Ok(n) => count += n,
                        Err(e) => {
                            insert_err = Some(e);
                            return Err(fetch::Error("database insert failed".into()));
                        }
                    }
                }
                Ok(())
            };
            let fetched = pages(&mut sink);
            if let Some(e) = insert_err {
                return Err(e.into());
            }
            fetched?;
        }
        tx.execute("CREATE INDEX station_sort ON station (sort)", [])?;
        tx.execute("INSERT INTO meta (key, value) VALUES ('fetched', ?1)", [now_secs().to_string()])?;
        tx.commit()?;
        db.execute_batch("PRAGMA optimize;")?;
        drop(db);
        // make the new file durable before it replaces the old one
        std::fs::File::open(&tmp)?.sync_all()?;
        Ok(count)
    })();
    match result {
        Ok(n) => {
            std::fs::rename(&tmp, path)?;
            Ok(n)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Read Radio Browser into a new directory file and swap it in. Blocking (network and disk):
/// run it on its own thread, at low priority.
pub fn refresh(path: &Path) -> Result<usize, Error> {
    let started = std::time::Instant::now();
    let n = write(path, |sink| fetch::fetch_all(sink))?;
    info!("N.RADIO directory: {n} stations written to {} in {:.1} s", path.display(), started.elapsed().as_secs_f32());
    Ok(n)
}

/// How old the directory file is, or `None` if there is none (or it cannot be read).
pub fn age(path: &Path) -> Option<Duration> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let fetched: String = db.query_row("SELECT value FROM meta WHERE key = 'fetched'", [], |r| r.get(0)).ok()?;
    let fetched: u64 = fetched.parse().ok()?;
    Some(Duration::from_secs(now_secs().saturating_sub(fetched)))
}

/// Read the whole directory for the panel, in one sorted query.
pub fn load(path: &Path) -> Result<Directory, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let fetched: u64 = db
        .query_row("SELECT value FROM meta WHERE key = 'fetched'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut q = db.prepare("SELECT name, uuid, url, country, languages, genres, popularity FROM station ORDER BY sort")?;
    let rows = q.query_map([], |r| {
        Ok(Row {
            station: DirStation {
                name: r.get::<_, String>(0)?.into(),
                uuid: r.get::<_, String>(1)?.into(),
                url: r.get::<_, String>(2)?.into(),
                country: r.get::<_, String>(3)?.into(),
            },
            languages: r.get(4)?,
            genres: r.get(5)?,
            popularity: r.get(6)?,
        })
    })?;
    let rows: Vec<Row> = rows.collect::<Result<_, _>>()?;
    Ok(Directory::build(rows, fetched))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(uuid: &str, name: &str, country: &str, langs: &str, tags: &str, pop: u32) -> Fetched {
        Fetched {
            uuid: uuid.into(),
            name: name.into(),
            url: format!("http://{uuid}"),
            country: country.into(),
            languages: langs.into(),
            genres: super::super::genres_of(tags),
            popularity: pop,
            ..Default::default()
        }
    }

    #[test]
    fn write_then_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join(FILE_NAME);
        let n = write(&path, |sink| {
            sink(vec![
                st("b", "Deutschlandfunk", "Germany", "German", "news", 500),
                st("a", "'Bayern 3", "Germany", "German", "pop", 9),
            ])?;
            // a repeated station (pages overlap when the list changes while paging) counts once
            sink(vec![
                st("b", "Deutschlandfunk", "Germany", "German", "news", 500),
                st("c", "NRK P1", "Norway", "Norwegian", "pop,news", 50),
            ])?;
            Ok(3)
        })
        .unwrap();
        assert_eq!(n, 3);
        assert!(age(&path).unwrap() < Duration::from_secs(60));
        let d = load(&path).unwrap();
        let names: Vec<&str> = d.stations.iter().map(|s| &*s.name).collect();
        assert_eq!(names, ["'Bayern 3", "Deutschlandfunk", "NRK P1"], "sorted ignoring leading punctuation");
        assert_eq!(d.genres.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["News", "Pop"]);
        assert_eq!(d.countries[0].stations, [1, 0]);
        assert!(d.fetched > 0);
    }

    #[test]
    fn a_failed_refresh_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        write(&path, |sink| {
            sink(vec![st("a", "One", "", "", "", 0)])?;
            Ok(1)
        })
        .unwrap();
        let err = write(&path, |sink| {
            sink(vec![st("x", "Half", "", "", "", 0)])?;
            Err(fetch::Error("network gone".into()))
        });
        assert!(err.is_err());
        assert_eq!(load(&path).unwrap().stations.len(), 1, "old directory still there");
        assert!(!path.with_extension("db.tmp").exists());
    }
}
