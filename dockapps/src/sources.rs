// SPDX-License-Identifier: GPL-3.0-or-later
//! Sources de données des dock-apps : lecture et analyse de `/proc` et `/sys`.
//!
//! Chaque analyseur est une fonction pure sur du texte ; les lectures passent
//! par [`Sys`], dont la racine est remplaçable pour les tests.

use std::path::{Path, PathBuf};

/// Racine du système de fichiers à lire (`/` en production).
#[derive(Debug, Clone)]
pub struct Sys {
    root: PathBuf,
}

impl Default for Sys {
    fn default() -> Self {
        Sys::at("/")
    }
}

impl Sys {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Sys { root: root.into() }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel.trim_start_matches('/'))
    }

    /// Contenu d'un fichier, sans les blancs de fin.
    pub fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.path(rel))
            .ok()
            .map(|s| s.trim_end().to_owned())
    }

    /// Noms des entrées d'un dossier, triés.
    pub fn list(&self, rel: &str) -> Vec<String> {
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

// --- Processeur ---------------------------------------------------------------

/// Compteurs cumulés d'un processeur (en ticks).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

/// Analyse `/proc/stat` : compteurs agrégés, puis un par cœur.
pub fn parse_stat(text: &str) -> (Option<CpuTimes>, Vec<CpuTimes>) {
    let mut all = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(name) = fields.next().filter(|n| n.starts_with("cpu")) else {
            continue;
        };
        // user nice system idle iowait irq softirq steal (guest est déjà dans user).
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

/// Taux d'occupation (0 à 1) entre deux relevés.
pub fn cpu_usage(prev: CpuTimes, now: CpuTimes) -> f32 {
    let total = now.total.saturating_sub(prev.total);
    if total == 0 {
        return 0.0;
    }
    (now.busy.saturating_sub(prev.busy) as f32 / total as f32).clamp(0.0, 1.0)
}

// --- Mémoire --------------------------------------------------------------------

/// Mémoire et swap, en kibioctets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mem {
    pub total: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

impl Mem {
    /// Part de mémoire utilisée (0 à 1), caches récupérables exclus.
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.total.saturating_sub(self.available) as f32 / self.total as f32).clamp(0.0, 1.0)
    }

    /// Part de swap utilisée ; `None` sans swap.
    pub fn swap_fraction(&self) -> Option<f32> {
        (self.swap_total > 0).then(|| {
            (self.swap_total.saturating_sub(self.swap_free) as f32 / self.swap_total as f32)
                .clamp(0.0, 1.0)
        })
    }
}

/// Analyse `/proc/meminfo`.
pub fn parse_meminfo(text: &str) -> Option<Mem> {
    let field = |key: &str| -> Option<u64> {
        text.lines().find_map(|l| {
            let rest = l.strip_prefix(key)?.strip_prefix(':')?;
            rest.split_ascii_whitespace().next()?.parse().ok()
        })
    };
    let total = field("MemTotal")?;
    // Noyaux antérieurs à 3.14 : pas de MemAvailable.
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

// --- Charge -------------------------------------------------------------------------

/// Analyse `/proc/loadavg` : charges moyennes sur 1, 5 et 15 minutes.
pub fn parse_loadavg(text: &str) -> Option<[f32; 3]> {
    let mut it = text.split_ascii_whitespace().map(|f| f.parse::<f32>());
    Some([it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?])
}

// --- Réseau ---------------------------------------------------------------------------

/// Compteurs cumulés d'une interface réseau (octets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// Analyse `/proc/net/dev`.
pub fn parse_net_dev(text: &str) -> Vec<Iface> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let v: Vec<u64> = rest
                .split_ascii_whitespace()
                .map(|f| f.parse().ok())
                .collect::<Option<_>>()?;
            // 16 colonnes : réception (octets en 0), émission (octets en 8).
            (v.len() >= 9).then(|| Iface {
                name: name.trim().to_owned(),
                rx: v[0],
                tx: v[8],
            })
        })
        .collect()
}

/// Interface à suivre par défaut : hors boucle locale, celle qui a le plus de trafic.
pub fn busiest_iface(ifaces: &[Iface]) -> Option<&Iface> {
    ifaces
        .iter()
        .filter(|i| i.name != "lo")
        .max_by_key(|i| i.rx.saturating_add(i.tx))
}

// --- Batterie ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Charging,
    Discharging,
    Full,
    /// Branchée mais ni en charge ni pleine (seuil de charge atteint…).
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// Niveau de charge, 0 à 100.
    pub percent: u8,
    pub status: BatteryStatus,
}

/// Première batterie du système (`/sys/class/power_supply`), s'il y en a une.
/// Les batteries de périphériques (souris, casque) sont ignorées.
pub fn read_battery(sys: &Sys) -> Option<Battery> {
    const DIR: &str = "sys/class/power_supply";
    sys.list(DIR).into_iter().find_map(|name| {
        let read = |file: &str| sys.read(&format!("{DIR}/{name}/{file}"));
        if read("type")? != "Battery" || read("scope").as_deref() == Some("Device") {
            return None;
        }
        let ratio = |now: &str, full: &str| -> Option<f64> {
            let (now, full): (f64, f64) = (read(now)?.parse().ok()?, read(full)?.parse().ok()?);
            (full > 0.0).then(|| now / full * 100.0)
        };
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

// --- Température -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Temp {
    /// Nom de la puce (`coretemp`, `k10temp`…) ou de la zone thermique.
    pub chip: String,
    /// Libellé de la sonde (`Package id 0`, `Tctl`…), s'il existe.
    pub label: String,
    pub celsius: f32,
}

/// Toutes les sondes : `hwmon` d'abord, zones thermiques à défaut.
pub fn read_temps(sys: &Sys) -> Vec<Temp> {
    const HWMON: &str = "sys/class/hwmon";
    let mut temps = Vec::new();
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
    // Valeurs aberrantes (sonde débranchée : −273 °C, 0 ou plus de 150 °C).
    temps.retain(|t| t.celsius > 0.0 && t.celsius < 150.0);
    temps
}

/// Sonde à afficher : celle du processeur si on la reconnaît, sinon la plus chaude.
pub fn main_temp(temps: &[Temp]) -> Option<&Temp> {
    const CPU_CHIPS: [&str; 5] = [
        "coretemp",
        "k10temp",
        "zenpower",
        "cpu_thermal",
        "x86_pkg_temp",
    ];
    const CPU_LABELS: [&str; 3] = ["Package id 0", "Tctl", "Tdie"];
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

// --- Disques ------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    /// Octets utilisés.
    pub used: u64,
    /// Octets disponibles pour l'utilisateur.
    pub available: u64,
}

impl DiskUsage {
    /// Taux d'occupation comme l'affiche `df` : utilisé / (utilisé + disponible).
    pub fn used_fraction(&self) -> f32 {
        let total = self.used.saturating_add(self.available);
        if total == 0 {
            0.0
        } else {
            self.used as f32 / total as f32
        }
    }
}

/// Occupation du système de fichiers qui contient `path`.
pub fn disk_usage(path: &Path) -> Option<DiskUsage> {
    let s = rustix::fs::statvfs(path).ok()?;
    let block = s.f_frsize;
    Some(DiskUsage {
        used: s.f_blocks.saturating_sub(s.f_bfree).saturating_mul(block),
        available: s.f_bavail.saturating_mul(block),
    })
}

// --- Mise en forme ---------------------------------------------------------------------------

/// Quantité en base 1024, sur quatre caractères au plus : `850`, `1.5K`, `33K`, `128G`.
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
        // +150 occupés sur +300 ticks.
        assert_eq!(cpu_usage(a_all.unwrap(), b_all.unwrap()), 0.5);
        assert_eq!(cpu_usage(a_cores[0], b_cores[0]), 1.0);
        assert_eq!(cpu_usage(a_cores[1], b_cores[1]), 0.0);
        // Aucun tick écoulé, ou compteurs qui reculent : pas de division par zéro.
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
        // Sans MemAvailable ni swap.
        let m =
            parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 350 kB\n")
                .unwrap();
        assert_eq!(m.used_fraction(), 0.5);
        assert_eq!(m.swap_fraction(), None);
        assert_eq!(parse_meminfo("n'importe quoi"), None);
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
        // Sans fichier capacity : rapport energy_now / energy_full.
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
        // Sans sonde de processeur reconnue : la plus chaude.
        assert_eq!(main_temp(&temps[..1]).unwrap().celsius, 71.85);

        // Repli sur les zones thermiques.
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

    #[test]
    fn disk_usage_of_root() {
        let d = disk_usage(Path::new("/")).unwrap();
        assert!(d.used + d.available > 0);
        assert!((0.0..=1.0).contains(&d.used_fraction()));
        assert_eq!(disk_usage(Path::new("/chemin/qui/n/existe/pas")), None);
        assert_eq!(
            DiskUsage {
                used: 0,
                available: 0
            }
            .used_fraction(),
            0.0
        );
    }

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
}
