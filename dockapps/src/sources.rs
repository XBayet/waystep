// SPDX-License-Identifier: GPL-3.0-or-later
//! Data sources of the dock-apps: reading and parsing `/proc` and `/sys`.
//!
//! Each parser is a pure function over text; reads go through
//! [`Sys`], whose root can be replaced for tests.
//!
//! # Place in the whole
//!
//! This module draws nothing and knows nothing about Wayland. It provides the
//! raw measurements that the dock-apps of `monitors`, `sysmon`, `top` and
//! `cpufreq` sample on every `tick` and then turn into an image. Separating
//! reading (here) from drawing (there) makes it possible to test each parser
//! on hand-written text, without any particular machine.
//!
//! `/proc` and `/sys` are virtual file systems of the Linux kernel:
//! reading `/proc/stat` or `/sys/class/power_supply/BAT0/capacity` does not
//! touch the disk, the kernel produces the text at read time.
//! Many values there are *cumulative counters* since boot;
//! a rate is therefore obtained as the difference between two samples.
//!
//! # Rust notions met here
//!
//! - `Option<T>`: a value that is present (`Some`) or absent (`None`). Rust
//!   has no `null`; a missing file or an unreadable number gives `None`,
//!   and the caller is forced to handle that case.
//! - The `?` operator on an `Option`: "if it is `None`, return `None`
//!   right away", which avoids a cascade of nested checks.
//! - Chained iterators (`lines().filter_map(...).collect()`): one describes
//!   a sequence of transformations; nothing is computed before `collect`,
//!   which builds the final result.
//! - `let … else`: destructure a value or leave the block (`continue`,
//!   `return`) if it does not match the expected pattern.
//! - `saturating_sub` / `saturating_add`: subtraction and addition that
//!   stop at 0 or at the maximum instead of overflowing, useful when a
//!   kernel counter restarts from zero.

use std::path::{Path, PathBuf};

/// Root of the file system to read (`/` in production).
///
/// Every read goes through this structure rather than through absolute
/// paths: the tests build a `Sys` pointing to a temporary directory filled
/// with fake files (see `testutil::fixture` in `lib.rs`). The `root` field
/// is private (no `pub`): a `Sys` can only be created through [`Sys::at`] or
/// [`Default`].
#[derive(Debug, Clone)]
pub struct Sys {
    root: PathBuf,
}

/// `impl Trait for Type`: the standard `Default` trait is implemented so
/// that `Sys::default()` means the real root `/`, as the binaries use it
/// (`Sys::default()` in `waystep-net.rs`, for example).
impl Default for Sys {
    fn default() -> Self {
        Sys::at("/")
    }
}

impl Sys {
    /// Arbitrary root. `impl Into<PathBuf>` accepts anything that converts
    /// into a path (`&str`, `String`, `PathBuf`…): the caller does not have
    /// to convert it itself.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Sys { root: root.into() }
    }

    /// Real path of a file relative to the root. Any leading `/` is
    /// removed, otherwise `join` would restart from the absolute root and
    /// ignore the test root.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel.trim_start_matches('/'))
    }

    /// Content of a file, without trailing whitespace.
    ///
    /// Files in `/sys` end with a newline, which is removed so the value can
    /// be compared directly (`== "Battery"`). Any error (missing file,
    /// permissions) becomes `None`: `ok()` converts the I/O `Result` into an
    /// `Option`, dropping the error details, which a dock-app does not care
    /// about.
    pub fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.path(rel))
            .ok()
            .map(|s| s.trim_end().to_owned())
    }

    /// Names of the entries of a directory, sorted.
    ///
    /// A missing directory gives an empty list. Sorting makes the order
    /// deterministic (`hwmon0` before `hwmon1`), hence "first battery found"
    /// choices are reproducible.
    pub fn list(&self, rel: &str) -> Vec<String> {
        // `read_dir` returns a `Result` holding an iterator whose items are
        // themselves `Result`s. The first `flatten` ignores a failure to
        // open (no items), the second ignores unreadable entries. Non-UTF-8
        // names are dropped by `into_string().ok()`.
        let mut names: Vec<String> = std::fs::read_dir(self.path(rel))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        names
    }
}

// --- CPU ---------------------------------------------------------------------

/// Cumulative counters of a CPU (in ticks).
///
/// A tick (or "jiffy") is the kernel's accounting time unit, usually
/// 1/100 s. Only the difference between two samples is meaningful:
/// see [`cpu_usage`]. `Copy`: the structure is small, so it is copied rather
/// than borrowed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

/// Parses `/proc/stat`: aggregated counters, then one per core.
///
/// The useful lines start with `cpu` (machine total) or `cpuN`
/// (one core); the others (`intr`, `ctxt`…) are ignored. A line with
/// fewer than four numbers is dropped, since it lacks the `idle` column.
/// "Idle" time groups `idle` and `iowait` (waiting for the disk, during
/// which the CPU does no work); everything else counts as busy.
///
/// Returns a tuple: `None` for the total if the `cpu` line is missing.
pub fn parse_stat(text: &str) -> (Option<CpuTimes>, Vec<CpuTimes>) {
    let mut all = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(name) = fields.next().filter(|n| n.starts_with("cpu")) else {
            continue;
        };
        // user nice system idle iowait irq softirq steal (guest is already in user).
        let v: Vec<u64> = fields.take(8).filter_map(|f| f.parse().ok()).collect();
        if v.len() < 4 {
            continue;
        }
        let total: u64 = v.iter().sum();
        let idle = v[3] + v.get(4).copied().unwrap_or(0);
        let times = CpuTimes {
            busy: total.saturating_sub(idle),
            total,
        };
        if name == "cpu" {
            all = Some(times);
        } else {
            cores.push(times);
        }
    }
    (all, cores)
}

/// Usage ratio (0 to 1) between two samples.
///
/// Elapsed busy ticks divided by elapsed total ticks. If no tick has
/// passed, or if the counters went backwards (samples swapped, counter
/// reset), the result is 0 rather than a division by zero or an absurd
/// value.
pub fn cpu_usage(prev: CpuTimes, now: CpuTimes) -> f32 {
    let total = now.total.saturating_sub(prev.total);
    if total == 0 {
        return 0.0;
    }
    (now.busy.saturating_sub(prev.busy) as f32 / total as f32).clamp(0.0, 1.0)
}

// --- Memory ------------------------------------------------------------------

/// Memory and swap, in kibibytes.
///
/// `available` is the memory really available for new programs, including
/// reclaimable caches; it is the right basis for a "usage ratio", unlike
/// `MemFree` which ignores caches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mem {
    pub total: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

impl Mem {
    /// Fraction of memory in use (0 to 1), reclaimable caches excluded.
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.total.saturating_sub(self.available) as f32 / self.total as f32).clamp(0.0, 1.0)
    }

    /// Fraction of swap in use; `None` without swap.
    ///
    /// `condition.then(|| …)` is `Some(result of the closure)` if the
    /// condition is true, `None` otherwise: the dock-app can thus hide the
    /// swap gauge instead of showing a fake 0 %.
    pub fn swap_fraction(&self) -> Option<f32> {
        (self.swap_total > 0).then(|| {
            (self.swap_total.saturating_sub(self.swap_free) as f32 / self.swap_total as f32)
                .clamp(0.0, 1.0)
        })
    }
}

/// Parses `/proc/meminfo`.
///
/// The file is a series of `Key:   value kB` lines. `MemTotal` is
/// mandatory (otherwise `None`); missing swap counts as 0.
pub fn parse_meminfo(text: &str) -> Option<Mem> {
    // Local closure that looks for a key and reads the first number after it.
    // It *captures* `text` by borrow, without having to pass it as an
    // argument. Each `?` abandons the search on that line as soon as a piece
    // is missing (different prefix, no `:`, no number).
    let field = |key: &str| -> Option<u64> {
        text.lines().find_map(|l| {
            let rest = l.strip_prefix(key)?.strip_prefix(':')?;
            rest.split_ascii_whitespace().next()?.parse().ok()
        })
    };
    let total = field("MemTotal")?;
    // Kernels older than 3.14: no MemAvailable.
    let available = field("MemAvailable").or_else(|| {
        Some(field("MemFree")? + field("Buffers").unwrap_or(0) + field("Cached").unwrap_or(0))
    })?;
    Some(Mem {
        total,
        available,
        swap_total: field("SwapTotal").unwrap_or(0),
        swap_free: field("SwapFree").unwrap_or(0),
    })
}

// --- Load --------------------------------------------------------------------

/// Parses `/proc/loadavg`: load averages over 1, 5 and 15 minutes.
///
/// The load is the average number of processes ready to run or waiting
/// for the disk. The next two fields of the file are ignored. Three valid
/// numbers are required, otherwise `None`: `it.next()?` handles the end of
/// the text, `.ok()?` an unreadable number.
pub fn parse_loadavg(text: &str) -> Option<[f32; 3]> {
    let mut it = text.split_ascii_whitespace().map(|f| f.parse::<f32>());
    Some([it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?])
}

// --- Network -----------------------------------------------------------------

/// Cumulative counters of a network interface (bytes).
///
/// Unlike [`CpuTimes`], this structure holds a `String` (the name), which
/// owns allocated memory: it cannot be `Copy`, only `Clone` (explicit
/// copy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// Parses `/proc/net/dev`.
///
/// The two header lines have no `:` and are therefore dropped by
/// `split_once(':')?`. A line where one field is not a number is dropped
/// entirely: `collect::<Option<_>>()` turns a sequence of `Option`s into a
/// single `Option` of a vector, which is `None` as soon as one item is
/// `None`.
pub fn parse_net_dev(text: &str) -> Vec<Iface> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let v: Vec<u64> = rest
                .split_ascii_whitespace()
                .map(|f| f.parse().ok())
                .collect::<Option<_>>()?;
            // 16 columns: receive (bytes at 0), transmit (bytes at 8).
            (v.len() >= 9).then(|| Iface {
                name: name.trim().to_owned(),
                rx: v[0],
                tx: v[8],
            })
        })
        .collect()
}

/// Default interface to follow: apart from loopback, the one with the most traffic.
///
/// The result is a *borrow* (`&Iface`) of an item of the given slice:
/// no copy, but it cannot outlive `ifaces`. The compiler checks this
/// through implicit lifetimes (the output `&` is tied to the input `&`).
/// `None` if only `lo` exists.
pub fn busiest_iface(ifaces: &[Iface]) -> Option<&Iface> {
    ifaces
        .iter()
        .filter(|i| i.name != "lo")
        .max_by_key(|i| i.rx.saturating_add(i.tx))
}

// --- Battery -----------------------------------------------------------------

/// Charge state, from the battery's `status` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Charging,
    Discharging,
    Full,
    /// Plugged in but neither charging nor full (charge threshold reached…).
    Idle,
}

/// Reading of a battery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// Charge level, 0 to 100.
    pub percent: u8,
    pub status: BatteryStatus,
}

/// First battery of the system (`/sys/class/power_supply`), if there is one.
/// Peripheral batteries (mouse, headset) are ignored.
///
/// Each entry of `/sys/class/power_supply` is a power supply (`AC`
/// for mains, `BAT0`…). The first one of type `Battery` whose `scope` is not
/// `Device` is kept. The percentage comes from `capacity` when the driver
/// provides it, otherwise from the ratio `energy_now/energy_full` (in µWh)
/// or `charge_now/charge_full` (in µAh) depending on the driver. An unknown
/// state (`Not charging`, `Unknown`) becomes [`BatteryStatus::Idle`].
pub fn read_battery(sys: &Sys) -> Option<Battery> {
    const DIR: &str = "sys/class/power_supply";
    sys.list(DIR).into_iter().find_map(|name| {
        // `find_map` tries each entry and keeps the first `Some`. Inside
        // this closure, `?` and `return None` mean "not this one, next
        // entry".
        let read = |file: &str| sys.read(&format!("{DIR}/{name}/{file}"));
        if read("type")? != "Battery" || read("scope").as_deref() == Some("Device") {
            return None;
        }
        let ratio = |now: &str, full: &str| -> Option<f64> {
            let (now, full): (f64, f64) = (read(now)?.parse().ok()?, read(full)?.parse().ok()?);
            (full > 0.0).then_some(now / full * 100.0)
        };
        // Three possible sources, tried in order through `or_else`.
        let percent = read("capacity")
            .and_then(|c| c.parse::<f64>().ok())
            .or_else(|| ratio("energy_now", "energy_full"))
            .or_else(|| ratio("charge_now", "charge_full"))?;
        let status = match read("status").as_deref() {
            Some("Charging") => BatteryStatus::Charging,
            Some("Discharging") => BatteryStatus::Discharging,
            Some("Full") => BatteryStatus::Full,
            _ => BatteryStatus::Idle,
        };
        Some(Battery {
            percent: percent.round().clamp(0.0, 100.0) as u8,
            status,
        })
    })
}

// --- Temperature -------------------------------------------------------------

/// Reading of a temperature sensor.
///
/// Only `PartialEq` (not `Eq`): an `f32` cannot be `Eq`, because
/// `NaN != NaN`.
#[derive(Debug, Clone, PartialEq)]
pub struct Temp {
    /// Name of the chip (`coretemp`, `k10temp`…) or of the thermal zone.
    pub chip: String,
    /// Label of the sensor (`Package id 0`, `Tctl`…), if any.
    pub label: String,
    pub celsius: f32,
}

/// All sensors: `hwmon` first, thermal zones as a fallback.
///
/// `hwmon` (hardware monitoring) exposes the sensors of hardware drivers:
/// one directory per chip, `tempN_input` files in millidegrees and an
/// optional `tempN_label`. Thermal zones (`thermal_zoneN`) are the ACPI
/// interface, which is poorer; they are only used if `hwmon` gave nothing,
/// so the same sensors are not counted twice.
pub fn read_temps(sys: &Sys) -> Vec<Temp> {
    const HWMON: &str = "sys/class/hwmon";
    let mut temps = Vec::new();
    // Step 1: walk every `hwmon` chip and each of its temperature sensors
    // (`temp*_input`; `fan*`, `in*`… are ignored).
    for hw in sys.list(HWMON) {
        let chip = sys.read(&format!("{HWMON}/{hw}/name")).unwrap_or_default();
        for file in sys.list(&format!("{HWMON}/{hw}")) {
            let Some(stem) = file
                .strip_suffix("_input")
                .filter(|s| s.starts_with("temp"))
            else {
                continue;
            };
            let Some(milli) = sys
                .read(&format!("{HWMON}/{hw}/{file}"))
                .and_then(|v| v.parse::<f32>().ok())
            else {
                continue;
            };
            temps.push(Temp {
                chip: chip.clone(),
                label: sys
                    .read(&format!("{HWMON}/{hw}/{stem}_label"))
                    .unwrap_or_default(),
                celsius: milli / 1000.0,
            });
        }
    }
    // Step 2: fall back on thermal zones, ignoring the other entries of the
    // directory (`cooling_device*`, fans and other cooling devices).
    if temps.is_empty() {
        const THERMAL: &str = "sys/class/thermal";
        for zone in sys.list(THERMAL) {
            if !zone.starts_with("thermal_zone") {
                continue;
            }
            if let Some(milli) = sys
                .read(&format!("{THERMAL}/{zone}/temp"))
                .and_then(|v| v.parse::<f32>().ok())
            {
                temps.push(Temp {
                    chip: sys
                        .read(&format!("{THERMAL}/{zone}/type"))
                        .unwrap_or(zone.clone()),
                    label: String::new(),
                    celsius: milli / 1000.0,
                });
            }
        }
    }
    // Step 3: final filtering. `retain` keeps in place the items for which
    // the closure returns true.
    // Aberrant values (disconnected sensor: −273 °C, 0 or more than 150 °C).
    temps.retain(|t| t.celsius > 0.0 && t.celsius < 150.0);
    temps
}

/// Sensor to display: the CPU one if it is recognized, otherwise the hottest.
///
/// Three successive attempts: a known CPU package label (Intel
/// `Package id 0`, AMD `Tctl`/`Tdie`), then a chip known to be the CPU
/// one, then any sensor. At each level, the hottest wins.
pub fn main_temp(temps: &[Temp]) -> Option<&Temp> {
    const CPU_CHIPS: [&str; 5] = [
        "coretemp",
        "k10temp",
        "zenpower",
        "cpu_thermal",
        "x86_pkg_temp",
    ];
    const CPU_LABELS: [&str; 3] = ["Package id 0", "Tctl", "Tdie"];
    // Comparator shared by the three attempts. `total_cmp` also orders
    // special floats, where `<` gives no total order. The double `&&` comes
    // from `iter()` yielding `&Temp` and `max_by` passing references to
    // those items.
    let by_heat = |a: &&Temp, b: &&Temp| a.celsius.total_cmp(&b.celsius);
    temps
        .iter()
        .filter(|t| CPU_LABELS.contains(&t.label.as_str()))
        .max_by(by_heat)
        .or_else(|| {
            temps
                .iter()
                .filter(|t| CPU_CHIPS.contains(&t.chip.as_str()))
                .max_by(by_heat)
        })
        .or_else(|| temps.iter().max_by(by_heat))
}

// --- Disks -------------------------------------------------------------------

/// Usage of a file system.
///
/// The raw total size is not kept: part of it is reserved for root
/// (often 5 % on ext4), neither used nor available to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    /// Bytes used.
    pub used: u64,
    /// Bytes available to the user.
    pub available: u64,
}

impl DiskUsage {
    /// Usage ratio as `df` shows it: used / (used + available).
    pub fn used_fraction(&self) -> f32 {
        let total = self.used.saturating_add(self.available);
        if total == 0 {
            0.0
        } else {
            self.used as f32 / total as f32
        }
    }
}

/// Usage of the file system that contains `path`.
///
/// `statvfs` system call (through the `rustix` crate, which exposes it
/// without `unsafe`). Sizes are given in blocks of `f_frsize` bytes:
/// used = total blocks − free blocks; available = blocks free for an
/// ordinary user (`f_bavail`, excluding the root reserve). Nonexistent path:
/// `None`.
///
/// Unlike the other reads, this one does not go through [`Sys`]: the test
/// root has no effect here.
pub fn disk_usage(path: &Path) -> Option<DiskUsage> {
    let s = rustix::fs::statvfs(path).ok()?;
    let block = s.f_frsize;
    Some(DiskUsage {
        used: s.f_blocks.saturating_sub(s.f_bfree).saturating_mul(block),
        available: s.f_bavail.saturating_mul(block),
    })
}

// --- Formatting --------------------------------------------------------------

/// A network rate given in bytes per second, written in bits per second
/// as network speeds are (decimal prefixes: 1 Mb/s = 1,000,000 bits/s):
/// "0 b/s", "16 kb/s", "2.5 Mb/s", "940 Mb/s".
pub fn bit_rate(bytes_per_sec: f64) -> String {
    const UNITS: [&str; 4] = ["b/s", "kb/s", "Mb/s", "Gb/s"];
    let mut v = if bytes_per_sec.is_finite() {
        (bytes_per_sec * 8.0).max(0.0)
    } else {
        0.0
    };
    let mut unit = 0;
    while v >= 999.5 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if unit > 0 && v < 9.95 {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

/// Quantity in base 1024, at most four characters: `850`, `1.5K`, `33K`, `128G`.
///
/// The tile only has room for four characters. The value is divided by 1024
/// as long as the rounded value would have four digits (threshold 999.5 and
/// not 1000, so that 999.7 is not shown as "1000"). One decimal is kept only
/// below 10 (same reasoning with 9.95). Negative or non-finite value
/// (`NaN`, infinity): "0".
pub fn human(n: f64) -> String {
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    let mut v = if n.is_finite() { n.max(0.0) } else { 0.0 };
    let mut unit = 0;
    while v >= 999.5 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{v:.0}")
    } else if v < 9.95 {
        format!("{v:.1}{}", UNITS[unit])
    } else {
        format!("{v:.0}{}", UNITS[unit])
    }
}

// Tests: each parser is fed hand-written texts that mimic the real kernel
// format, edge cases included (incomplete file, counters going backwards,
// aberrant sensors, mouse battery to ignore). Reads from `/sys` use a fake
// tree (`fixture`).
// `use super::*` imports the whole parent module into the test module.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::fixture;

    #[test]
    fn cpu_usage_between_two_samples() {
        let a = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\ncpu1 50 0 50 350 50 0 0 0 0 0\nintr 1\n";
        let b = "cpu  200 0 150 800 150 0 0 0 0 0\ncpu0 150 0 100 350 50 0 0 0 0 0\ncpu1 50 0 50 450 100 0 0 0 0 0\n";
        let (a_all, a_cores) = parse_stat(a);
        let (b_all, b_cores) = parse_stat(b);
        assert_eq!(a_cores.len(), 2);
        assert_eq!(
            a_all.unwrap(),
            CpuTimes {
                busy: 200,
                total: 1000
            }
        );
        // +150 busy out of +300 ticks.
        assert_eq!(cpu_usage(a_all.unwrap(), b_all.unwrap()), 0.5);
        assert_eq!(cpu_usage(a_cores[0], b_cores[0]), 1.0);
        assert_eq!(cpu_usage(a_cores[1], b_cores[1]), 0.0);
        // No tick elapsed, or counters going backwards: no division by zero.
        assert_eq!(cpu_usage(a_all.unwrap(), a_all.unwrap()), 0.0);
        assert_eq!(cpu_usage(b_all.unwrap(), a_all.unwrap()), 0.0);
        assert_eq!(parse_stat("cpu 1 2\n"), (None, vec![]));
    }

    #[test]
    fn meminfo_fractions() {
        let m = parse_meminfo(
            "MemTotal:       16000000 kB\nMemFree:         1000000 kB\nMemAvailable:    4000000 kB\nSwapTotal:       8000000 kB\nSwapFree:        6000000 kB\n",
        )
        .unwrap();
        assert_eq!(m.used_fraction(), 0.75);
        assert_eq!(m.swap_fraction(), Some(0.25));
        // Without MemAvailable or swap.
        let m =
            parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 350 kB\n")
                .unwrap();
        assert_eq!(m.used_fraction(), 0.5);
        assert_eq!(m.swap_fraction(), None);
        assert_eq!(parse_meminfo("garbage"), None);
    }

    #[test]
    fn loadavg() {
        assert_eq!(
            parse_loadavg("1.25 0.90 0.70 2/345 6789\n"),
            Some([1.25, 0.9, 0.7])
        );
        assert_eq!(parse_loadavg("1.25 x"), None);
    }

    #[test]
    fn net_dev_counters() {
        let text = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 5000 10 0 0 0 0 0 0 5000 10 0 0 0 0 0 0\n  eth0: 1000 5 0 0 0 0 0 0 200 3 0 0 0 0 0 0\nwlan0:9000000 5 0 0 0 0 0 0 800 3 0 0 0 0 0 0\n";
        let ifaces = parse_net_dev(text);
        assert_eq!(ifaces.len(), 3);
        assert_eq!(
            ifaces[1],
            Iface {
                name: "eth0".into(),
                rx: 1000,
                tx: 200
            }
        );
        assert_eq!(busiest_iface(&ifaces).unwrap().name, "wlan0");
        assert!(busiest_iface(&ifaces[..1]).is_none());
    }

    #[test]
    fn battery_from_sysfs() {
        let sys = fixture(
            "bat",
            &[
                ("sys/class/power_supply/AC/type", "Mains\n"),
                ("sys/class/power_supply/hid-mouse/type", "Battery\n"),
                ("sys/class/power_supply/hid-mouse/scope", "Device\n"),
                ("sys/class/power_supply/hid-mouse/capacity", "12\n"),
                ("sys/class/power_supply/BAT0/type", "Battery\n"),
                ("sys/class/power_supply/BAT0/capacity", "87\n"),
                ("sys/class/power_supply/BAT0/status", "Charging\n"),
            ],
        );
        assert_eq!(
            read_battery(&sys),
            Some(Battery {
                percent: 87,
                status: BatteryStatus::Charging
            })
        );
        // Without a capacity file: energy_now / energy_full ratio.
        let sys = fixture(
            "bat2",
            &[
                ("sys/class/power_supply/BAT1/type", "Battery\n"),
                ("sys/class/power_supply/BAT1/energy_now", "25000000\n"),
                ("sys/class/power_supply/BAT1/energy_full", "50000000\n"),
                ("sys/class/power_supply/BAT1/status", "Not charging\n"),
            ],
        );
        assert_eq!(
            read_battery(&sys),
            Some(Battery {
                percent: 50,
                status: BatteryStatus::Idle
            })
        );
        assert_eq!(
            read_battery(&fixture(
                "nobat",
                &[("sys/class/power_supply/AC/type", "Mains\n")]
            )),
            None
        );
    }

    #[test]
    fn temperatures_prefer_the_cpu_package() {
        let sys = fixture(
            "temp",
            &[
                ("sys/class/hwmon/hwmon0/name", "nvme\n"),
                ("sys/class/hwmon/hwmon0/temp1_input", "71850\n"),
                ("sys/class/hwmon/hwmon1/name", "coretemp\n"),
                ("sys/class/hwmon/hwmon1/temp1_input", "54000\n"),
                ("sys/class/hwmon/hwmon1/temp1_label", "Package id 0\n"),
                ("sys/class/hwmon/hwmon1/temp2_input", "51000\n"),
                ("sys/class/hwmon/hwmon1/temp2_label", "Core 0\n"),
                ("sys/class/hwmon/hwmon1/temp3_input", "-273000\n"),
            ],
        );
        let temps = read_temps(&sys);
        assert_eq!(temps.len(), 3);
        let main = main_temp(&temps).unwrap();
        assert_eq!((main.chip.as_str(), main.celsius), ("coretemp", 54.0));
        // No recognized CPU sensor: the hottest one.
        assert_eq!(main_temp(&temps[..1]).unwrap().celsius, 71.85);

        // Fallback on thermal zones.
        let sys = fixture(
            "thermal",
            &[
                ("sys/class/thermal/thermal_zone0/temp", "42000\n"),
                ("sys/class/thermal/thermal_zone0/type", "acpitz\n"),
                ("sys/class/thermal/cooling_device0/cur_state", "0\n"),
            ],
        );
        let temps = read_temps(&sys);
        assert_eq!(temps.len(), 1);
        assert_eq!((temps[0].chip.as_str(), temps[0].celsius), ("acpitz", 42.0));
        assert!(read_temps(&fixture("notemp", &[])).is_empty());
    }

    // The only test that reads the real machine: only consistency (bounds) is
    // checked, not exact values.
    #[test]
    fn disk_usage_of_root() {
        let d = disk_usage(Path::new("/")).unwrap();
        assert!(d.used + d.available > 0);
        assert!((0.0..=1.0).contains(&d.used_fraction()));
        assert_eq!(disk_usage(Path::new("/path/that/does/not/exist")), None);
        assert_eq!(
            DiskUsage {
                used: 0,
                available: 0
            }
            .used_fraction(),
            0.0
        );
    }

    // Guarantees the four-character-at-most format, including at the unit
    // change thresholds and for invalid values.
    #[test]
    fn human_readable_quantities() {
        let cases = [
            (0.0, "0"),
            (850.0, "850"),
            (999.0, "999"),
            (1000.0, "1.0K"),
            (1536.0, "1.5K"),
            (34_000.0, "33K"),
            (1_048_576.0, "1.0M"),
            (137_438_953_472.0, "128G"),
            (f64::NAN, "0"),
            (-5.0, "0"),
        ];
        for (n, want) in cases {
            assert_eq!(human(n), want, "{n}");
            assert!(human(n).chars().count() <= 4);
        }
    }

    #[test]
    fn network_rates_are_in_bits_per_second() {
        let cases = [
            (0.0, "0 b/s"),
            (100.0, "800 b/s"),
            (2048.0, "16 kb/s"),
            (312_500.0, "2.5 Mb/s"),
            (117_500_000.0, "940 Mb/s"),
            (125_000_000.0, "1.0 Gb/s"),
            (f64::NAN, "0 b/s"),
            (-5.0, "0 b/s"),
        ];
        for (n, want) in cases {
            assert_eq!(bit_rate(n), want, "{n}");
        }
    }
}
