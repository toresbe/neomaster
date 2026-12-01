//! Host side of the PC2's thermal loop (BeoMaster 5). Port of libpc2 `PC2FanControl`.
//!
//! The PC2 firmware reads an I2C temperature sensor every ~30 s and reports `IN 1c T ff` (T =
//! signed whole degrees C). The host answers with `f9 xx`, the duty of the fan PWM
//! ((xx >> 3) / 32). If no f9 arrives for 30-60 s the firmware falls back to almost full duty, so
//! a host that ignores this loop runs the fan at ~94 % from power-up (reports/pc2-firmware.md §4).
//!
//! B&O's BeoIpcML ("BM5FAN-Control", registry Software\Bang & Olufsen\BeoLinkMedia) also uses the
//! PC's CPU/HDD temperatures, so its exact output can't be reproduced from the case temperature
//! alone. This is an approximation fitted to its observed behaviour, with its registry defaults
//! (IdealTemp 37 C, HysTemp 5, MaxTemp 47 C): above Ideal+Hys the duty climbs by 0x19 per report,
//! a rising temperature adds 0x0c, a falling one removes 0x0c, otherwise it decays by 5; at or
//! above Max, or for implausible readings, it goes to full. Start value 0x80 (0x19 if already hot).
//!
//! The host's own temperatures (CPU, disk) can be fed in with
//! [`FanControl::set_host_temperatures`]. Each is put on the case sensor's scale: its own
//! [`Limits::ideal`] maps to [`FanControl::ideal`] and its [`Limits::maximum`] to
//! [`FanControl::maximum`], linearly in between. The loop above then runs on the hottest of the
//! case reading and the mapped host readings, so a hot CPU or disk drives the fan as a hot case
//! would. Without host readings the loop is exactly the case-only one.

/// Where a host temperature sits on the fan loop's scale, in degrees C.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Corresponds to the case sensor's ideal temperature.
    pub ideal: f32,
    /// Corresponds to the case sensor's maximum: at or above this the fan goes to full.
    pub maximum: f32,
}

/// VIA C7-D die (via-cputemp): about 55 C idle on Tore's BM5 (2026-12-01), already above every
/// threshold B&O used, so the CPU gets its own band. B&O's software didn't read the CPU at all.
pub const CPU_LIMITS: Limits = Limits { ideal: 65.0, maximum: 80.0 };
/// Disk (drivetemp): Tore's BM5 has a Kingston A400 SSD (34 C idle, rated to 70 C); the stock
/// BM5 shipped with a hard disk, typically rated to 55-60 C. B&O's BeoIpcML judged the case and
/// the disk (from Amitech TempMon), each with its own band, and let the worse one drive the fan.
pub const DISK_LIMITS: Limits = Limits { ideal: 45.0, maximum: 60.0 };

/// The host's own temperatures in degrees C, `None` where there is no reading.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HostTemperatures {
    pub cpu: Option<f32>,
    /// The hottest disk.
    pub disk: Option<f32>,
}

/// Host readings outside this range (degrees C) are taken as sensor faults and ignored.
const PLAUSIBLE_HOST: std::ops::RangeInclusive<f32> = 1.0..=150.0;

#[derive(Clone, Debug)]
pub struct FanControl {
    /// degrees C
    pub ideal: i32,
    /// degrees C
    pub hysteresis: i32,
    /// degrees C: at or above this, full duty
    pub maximum: i32,
    pub step_hot: i32,
    pub step_change: i32,
    pub step_decay: i32,
    pub cpu: Limits,
    pub disk: Limits,
    host: HostTemperatures,
    effective: i32,
    fan: i32,
    previous: i32,
    skip: bool,
}

impl Default for FanControl {
    fn default() -> Self {
        FanControl {
            ideal: 37,
            hysteresis: 5,
            maximum: 47,
            step_hot: 0x19,
            step_change: 0x0c,
            step_decay: 5,
            cpu: CPU_LIMITS,
            disk: DISK_LIMITS,
            host: HostTemperatures::default(),
            effective: 0,
            fan: -1,
            previous: 0,
            skip: true,
        }
    }
}

impl FanControl {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one IN 1c temperature; returns the f9 duty to send. The first report after the host
    /// opens the device is stale (firmware detail): call [`FanControl::skip_next`] after (re)opening.
    pub fn on_temperature(&mut self, celsius: i8) -> u8 {
        let case = celsius as i32;
        // An implausible case reading means full duty whatever the host says, so it isn't masked
        let t = if case < 0 {
            case
        } else {
            [self.host.cpu.map(|c| (c, self.cpu)), self.host.disk.map(|c| (c, self.disk))]
                .into_iter()
                .flatten()
                .map(|(c, lim)| self.on_case_scale(c, lim))
                .fold(case, i32::max)
        };
        self.effective = t;
        if t < 0 || t >= self.maximum {
            // Implausible or too hot: full duty (B&O does the same for invalid/low and high readings)
            self.fan = 0xff;
        } else if self.fan < 0 {
            self.fan = if t > self.ideal + self.hysteresis { self.step_hot } else { 0x80 };
        } else if t > self.ideal + self.hysteresis {
            self.fan += self.step_hot;
        } else if t > self.previous {
            self.fan += self.step_change;
        } else if t < self.previous {
            self.fan -= self.step_change;
        } else {
            self.fan -= self.step_decay;
        }
        self.fan = self.fan.clamp(0, 0xff);
        self.previous = t;
        self.fan as u8
    }

    /// The host's latest CPU and disk temperatures, used from the next case report on.
    /// Implausible readings are dropped.
    pub fn set_host_temperatures(&mut self, t: HostTemperatures) {
        let ok = |v: Option<f32>| v.filter(|c| PLAUSIBLE_HOST.contains(c));
        self.host = HostTemperatures { cpu: ok(t.cpu), disk: ok(t.disk) };
    }

    pub fn host_temperatures(&self) -> HostTemperatures {
        self.host
    }

    /// The temperature the last report was judged by: the hottest of the case reading and the
    /// host readings on the case sensor's scale.
    pub fn effective(&self) -> i32 {
        self.effective
    }

    /// A host reading on the case sensor's scale, rounded to whole degrees.
    fn on_case_scale(&self, celsius: f32, lim: Limits) -> i32 {
        let span = (lim.maximum - lim.ideal).max(1.0);
        let scaled = self.ideal as f32 + (celsius - lim.ideal) * (self.maximum - self.ideal) as f32 / span;
        scaled.round().clamp(-1000.0, 1000.0) as i32
    }

    pub fn skip_next(&mut self) {
        self.skip = true;
    }

    /// True (once) if this report should be ignored as stale; clears the flag.
    pub fn consume_skip(&mut self) -> bool {
        std::mem::replace(&mut self.skip, false)
    }

    pub fn duty(&self) -> i32 {
        self.fan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_host(cpu: Option<f32>, disk: Option<f32>) -> FanControl {
        let mut f = FanControl::new();
        f.set_host_temperatures(HostTemperatures { cpu, disk });
        f
    }

    /// Idle readings from Tore's BM5 (CPU 55 C, SSD 34 C) leave the case-only loop as it was.
    #[test]
    fn cool_host_changes_nothing() {
        let mut plain = FanControl::new();
        let mut f = with_host(Some(55.0), Some(34.0));
        for t in [35, 35, 36, 36, 43, 44, 40, 38] {
            assert_eq!(f.on_temperature(t), plain.on_temperature(t), "case {t}");
            assert_eq!(f.effective(), t as i32);
        }
    }

    /// A busy CPU counts as a hot case: 75 C is two thirds of the way from 65 to 80, which is
    /// 37 + 6.7 -> 44 C on the case scale, above Ideal + Hys (42), so the duty climbs.
    #[test]
    fn hot_cpu_drives_the_fan() {
        let mut f = with_host(Some(75.0), None);
        assert_eq!(f.on_temperature(35), 0x19);
        assert_eq!(f.effective(), 44);
        assert_eq!(f.on_temperature(35), 0x32);
    }

    #[test]
    fn cpu_or_disk_at_maximum_is_full_duty() {
        assert_eq!(with_host(Some(80.0), None).on_temperature(30), 0xff);
        assert_eq!(with_host(None, Some(60.0)).on_temperature(30), 0xff);
    }

    /// The disk between its ideal and maximum adds the rising/falling steps as the case would.
    #[test]
    fn warming_disk_counts_as_rising() {
        let mut f = with_host(None, Some(45.0));
        assert_eq!(f.on_temperature(35), 0x80); // judged as 37
        f.set_host_temperatures(HostTemperatures { cpu: None, disk: Some(49.0) });
        assert_eq!(f.on_temperature(35), 0x8c); // judged as 39.7 -> 40: rising
        assert_eq!(f.effective(), 40);
    }

    #[test]
    fn implausible_host_readings_are_ignored() {
        let mut f = with_host(Some(0.0), Some(200.0));
        assert_eq!(f.host_temperatures(), HostTemperatures::default());
        assert_eq!(f.on_temperature(35), 0x80);
        assert_eq!(f.effective(), 35);
    }

    /// A bad case reading still means full duty, even with cool host readings.
    #[test]
    fn bad_case_reading_is_not_masked_by_the_host() {
        assert_eq!(with_host(Some(70.0), Some(40.0)).on_temperature(-1), 0xff);
    }
}
