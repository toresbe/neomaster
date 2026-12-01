//! The host's CPU and disk temperatures for the PC2 fan loop ([`pc2::FanControl`]), read straight
//! from the kernel's hwmon sysfs files.
//!
//! On the BM5 (Debian 12, kernel 6.1) there are two sources:
//! - `via_cputemp` (loaded at boot) for the C7-D die. It still registers with the deprecated
//!   `hwmon_device_register()`, so its `/sys/class/hwmon/hwmonN` has no `name` or `temp*_input`:
//!   they sit on the platform device (`hwmonN/device/`, `/sys/devices/platform/via_cputemp.0`).
//! - `drivetemp` for SATA disks (SMART/SCT through libata). It isn't loaded automatically;
//!   tools/deploy/box/setup.sh adds it to /etc/modules-load.d. Reading it doesn't wake a disk in
//!   standby on an SSD; the BM5 here has one (Kingston A400).
//!
//! There are no thermal zones, no Super-I/O sensor chip and no lm-sensors on the box, so a sensors
//! crate (libsensors bindings, sysinfo) would add nothing over reading a few files, and the usual
//! hwmon crates don't follow the deprecated layout above.

use std::path::{Path, PathBuf};
use std::time::Duration;

use log::{debug, info};
use pc2::HostTemperatures;
use tokio::sync::watch;

pub const SYSFS_HWMON: &str = "/sys/class/hwmon";
/// The PC2 reports its case temperature every ~30 s; reading twice as often keeps the host
/// readings fresh for each report.
pub const INTERVAL: Duration = Duration::from_secs(15);

const CPU_DRIVERS: &[&str] = &["via_cputemp", "coretemp", "k10temp", "k8temp", "cpu_thermal"];
const DISK_DRIVERS: &[&str] = &["drivetemp", "nvme"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Cpu,
    Disk,
}

/// One hwmon temperature input.
#[derive(Clone, Debug, PartialEq)]
struct Sensor {
    kind: Kind,
    driver: String,
    input: PathBuf,
}

fn read_trimmed(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// Every CPU and disk temperature input under `root` (normally [`SYSFS_HWMON`]).
fn discover(root: &Path) -> Vec<Sensor> {
    let Ok(dirs) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = dirs.flatten().map(|e| e.path()).collect();
    dirs.sort();
    let mut sensors = Vec::new();
    for dir in dirs {
        // Modern drivers put name and temp*_input in hwmonN; old-style ones on the device.
        for base in [dir.clone(), dir.join("device")] {
            let Some(driver) = read_trimmed(&base.join("name")) else { continue };
            let kind = if CPU_DRIVERS.contains(&driver.as_str()) {
                Kind::Cpu
            } else if DISK_DRIVERS.contains(&driver.as_str()) {
                Kind::Disk
            } else {
                break;
            };
            let Ok(files) = std::fs::read_dir(&base) else { break };
            let mut inputs: Vec<PathBuf> = files
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("temp") && n.ends_with("_input"))
                })
                .collect();
            inputs.sort();
            sensors.extend(inputs.into_iter().map(|input| Sensor { kind, driver: driver.clone(), input }));
            break;
        }
    }
    sensors
}

/// The hottest reading of each kind, in degrees C. Unreadable inputs (a disk gone to sleep, a
/// SMART command that failed) are left out.
fn read(sensors: &[Sensor]) -> HostTemperatures {
    let mut t = HostTemperatures::default();
    for s in sensors {
        let Some(c) = read_trimmed(&s.input).and_then(|v| v.parse::<i64>().ok()).map(|m| m as f32 / 1000.0) else {
            continue;
        };
        let slot = match s.kind {
            Kind::Cpu => &mut t.cpu,
            Kind::Disk => &mut t.disk,
        };
        *slot = Some(slot.map_or(c, |o: f32| o.max(c)));
    }
    t
}

/// Read the host temperatures under `root` every `interval` and publish them. The sensors are
/// looked up once (hwmon devices don't come and go on the BM5); none found means `None`s.
pub async fn run(root: PathBuf, interval: Duration, tx: watch::Sender<HostTemperatures>) {
    let sensors = tokio::task::spawn_blocking(move || discover(&root)).await.unwrap_or_default();
    if sensors.is_empty() {
        info!("No CPU or disk temperature sensors found: the fan follows the PC2's case sensor alone");
        return;
    }
    for s in &sensors {
        info!("Fan loop uses {:?} temperature from {} ({})", s.kind, s.driver, s.input.display());
    }
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        let s = sensors.clone();
        // drivetemp's read is a SMART command to the disk: keep it off the runtime's threads
        let Ok(t) = tokio::task::spawn_blocking(move || read(&s)).await else { return };
        debug!("Host temperatures: CPU {:?} C, disk {:?} C", t.cpu, t.disk);
        if tx.send(t).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }

    /// The BM5's layout (2026-12-01): via_cputemp's files on the platform device, drivetemp's in
    /// hwmon1, plus a sensor neither kind (ignored).
    fn bm5_tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(&r.join("hwmon0/device/name"), "via_cputemp\n");
        write(&r.join("hwmon0/device/temp1_input"), "55000\n");
        write(&r.join("hwmon0/device/temp1_label"), "Core 0\n");
        write(&r.join("hwmon0/uevent"), "");
        write(&r.join("hwmon1/name"), "drivetemp\n");
        write(&r.join("hwmon1/temp1_input"), "34000\n");
        write(&r.join("hwmon2/name"), "acpitz\n");
        write(&r.join("hwmon2/temp1_input"), "90000\n");
        d
    }

    #[test]
    fn finds_old_and_new_style_hwmon_sensors() {
        let d = bm5_tree();
        let s = discover(d.path());
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!((s[0].kind, s[0].driver.as_str()), (Kind::Cpu, "via_cputemp"));
        assert_eq!((s[1].kind, s[1].driver.as_str()), (Kind::Disk, "drivetemp"));
        assert_eq!(read(&s), HostTemperatures { cpu: Some(55.0), disk: Some(34.0) });
    }

    #[test]
    fn hottest_disk_wins_and_unreadable_inputs_are_skipped() {
        let d = bm5_tree();
        write(&d.path().join("hwmon3/name"), "drivetemp\n");
        write(&d.path().join("hwmon3/temp1_input"), "41500\n");
        let s = discover(d.path());
        assert_eq!(read(&s).disk, Some(41.5));
        fs::remove_file(d.path().join("hwmon0/device/temp1_input")).unwrap();
        assert_eq!(read(&s), HostTemperatures { cpu: None, disk: Some(41.5) });
    }

    #[test]
    fn no_hwmon_means_no_sensors() {
        assert!(discover(Path::new("/nonexistent/hwmon")).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn publishes_readings() {
        let d = bm5_tree();
        let (tx, mut rx) = watch::channel(HostTemperatures::default());
        tokio::spawn(run(d.path().to_path_buf(), INTERVAL, tx));
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), HostTemperatures { cpu: Some(55.0), disk: Some(34.0) });
    }
}
