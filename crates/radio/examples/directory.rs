//! Refresh the N.RADIO station directory and report how long each step takes.
//!
//!     cargo run --release -p radio --features directory --example directory -- [PATH]
//!
//! PATH defaults to the path neomaster uses (`radio::directory::db::default_path`). `--check`
//! only finds the servers and reads the small language and country lists.

use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger_lite();
    if std::env::args().nth(1).as_deref() == Some("--check") {
        println!("servers (shuffled): {:?}", radio::directory::fetch::servers());
        let (server, langs, countries) = radio::directory::fetch::check()?;
        println!("{server}: {langs} languages, {countries} countries over HTTPS");
        return Ok(());
    }
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from).unwrap_or_else(radio::directory::db::default_path);
    let t = Instant::now();
    let n = radio::directory::db::refresh(&path)?;
    let fetch = t.elapsed();
    let t = Instant::now();
    let d = radio::directory::db::load(&path)?;
    let load = t.elapsed();
    let size = std::fs::metadata(&path)?.len();
    println!("{n} stations, {:.1} MB, refresh {:.1} s, load {:.2} s", size as f64 / 1e6, fetch.as_secs_f32(), load.as_secs_f32());
    println!("{} genres, {} countries, {} languages", d.genres.len(), d.countries.len(), d.languages.len());
    for g in &d.genres {
        let top: Vec<&str> = g.stations.iter().take(3).map(|i| &*d.stations[*i as usize].name).collect();
        println!("  {:<18} {:>6}  {}", g.name, g.stations.len(), top.join(" | "));
    }
    Ok(())
}

/// Log to stderr at info without pulling in a logger crate.
fn env_logger_lite() {
    struct L;
    impl log::Log for L {
        fn enabled(&self, m: &log::Metadata) -> bool {
            m.level() <= log::Level::Info
        }
        fn log(&self, r: &log::Record) {
            if self.enabled(r.metadata()) {
                eprintln!("{} {}", r.level(), r.args());
            }
        }
        fn flush(&self) {}
    }
    let _ = log::set_logger(&L);
    log::set_max_level(log::LevelFilter::Info);
}
