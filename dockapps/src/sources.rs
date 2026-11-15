// SPDX-License-Identifier: GPL-3.0-or-later
//! Sources de données des dock-apps : lecture et analyse de `/proc` et `/sys`.
//!
//! Chaque analyseur est une fonction pure sur du texte ; les lectures passent
//! par [`Sys`], dont la racine est remplaçable pour les tests.
//!
//! # Place dans l'ensemble
//!
//! Ce module ne dessine rien et ne connaît pas Wayland. Il fournit les
//! mesures brutes que les dock-apps de `monitors`, `sysmon`, `top` et
//! `cpufreq` relèvent à chaque `tick` puis mettent en image. Séparer la
//! lecture (ici) du dessin (là-bas) permet de tester chaque analyseur sur un
//! texte écrit à la main, sans machine particulière.
//!
//! `/proc` et `/sys` sont des systèmes de fichiers virtuels du noyau Linux :
//! lire `/proc/stat` ou `/sys/class/power_supply/BAT0/capacity` ne touche
//! pas le disque, le noyau fabrique le texte au moment de la lecture.
//! Beaucoup de valeurs y sont des *compteurs cumulés* depuis le démarrage ;
//! un débit ou un taux s'obtient donc par différence entre deux relevés.
//!
//! # Notions Rust rencontrées ici
//!
//! - `Option<T>` : valeur présente (`Some`) ou absente (`None`). Rust n'a pas
//!   de `null` ; un fichier manquant ou un nombre illisible donne `None`,
//!   et l'appelant est obligé de traiter ce cas.
//! - Opérateur `?` sur une `Option` : « si c'est `None`, renvoyer `None`
//!   tout de suite », ce qui évite une cascade de tests imbriqués.
//! - Itérateurs chaînés (`lines().filter_map(...).collect()`) : on décrit
//!   une suite de transformations ; rien n'est calculé avant `collect`, qui
//!   construit le résultat final.
//! - `let … else` : déstructurer une valeur ou sortir du bloc (`continue`,
//!   `return`) si elle ne correspond pas au motif attendu.
//! - `saturating_sub` / `saturating_add` : soustraction et addition qui
//!   s'arrêtent à 0 ou au maximum au lieu de déborder, utiles quand un
//!   compteur du noyau repart à zéro.

use std::path::{Path, PathBuf};

/// Racine du système de fichiers à lire (`/` en production).
///
/// Toutes les lectures passent par cette structure plutôt que par des
/// chemins absolus : les tests construisent un `Sys` pointant vers un dossier
/// temporaire rempli de faux fichiers (voir `testutil::fixture` dans
/// `lib.rs`). Le champ `root` est privé (pas de `pub`) : on ne peut créer un
/// `Sys` que par [`Sys::at`] ou [`Default`].
#[derive(Debug, Clone)]
pub struct Sys {
    root: PathBuf,
}

/// `impl Trait for Type` : on implémente le trait standard `Default` pour
/// que `Sys::default()` désigne la vraie racine `/`, comme le font les
/// binaires (`Sys::default()` dans `waystep-net.rs`, par exemple).
impl Default for Sys {
    fn default() -> Self {
        Sys::at("/")
    }
}

impl Sys {
    /// Racine arbitraire. `impl Into<PathBuf>` accepte tout ce qui se
    /// convertit en chemin (`&str`, `String`, `PathBuf`…) : l'appelant n'a
    /// pas à convertir lui-même.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Sys { root: root.into() }
    }

    /// Chemin réel d'un fichier relatif à la racine. Le `/` initial
    /// éventuel est retiré, sinon `join` repartirait de la racine absolue et
    /// ignorerait celle des tests.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel.trim_start_matches('/'))
    }

    /// Contenu d'un fichier, sans les blancs de fin.
    ///
    /// Les fichiers de `/sys` se terminent par un saut de ligne, qu'on
    /// retire pour pouvoir comparer directement (`== "Battery"`). Toute
    /// erreur (fichier absent, droits) devient `None` : `ok()` convertit le
    /// `Result` d'entrée/sortie en `Option` en oubliant le détail de
    /// l'erreur, qui n'intéresse pas une dock-app.
    pub fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.path(rel))
            .ok()
            .map(|s| s.trim_end().to_owned())
    }

    /// Noms des entrées d'un dossier, triés.
    ///
    /// Un dossier absent donne une liste vide. Le tri rend l'ordre
    /// déterministe (`hwmon0` avant `hwmon1`), donc les choix « première
    /// batterie trouvée » reproductibles.
    pub fn list(&self, rel: &str) -> Vec<String> {
        // `read_dir` renvoie un `Result` d'itérateur dont chaque élément est
        // lui-même un `Result`. Le premier `flatten` ignore l'échec
        // d'ouverture (aucun élément), le second ignore les entrées
        // illisibles. Les noms non UTF-8 sont écartés par `into_string().ok()`.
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
///
/// Un tick (ou « jiffy ») est l'unité de temps comptable du noyau,
/// généralement 1/100 s. Seule la différence entre deux relevés a un sens :
/// voir [`cpu_usage`]. `Copy` : la structure est petite, on la copie au lieu
/// de l'emprunter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

/// Analyse `/proc/stat` : compteurs agrégés, puis un par cœur.
///
/// Les lignes utiles commencent par `cpu` (total de la machine) ou `cpuN`
/// (un cœur) ; les autres (`intr`, `ctxt`…) sont ignorées. Une ligne avec
/// moins de quatre nombres est écartée, faute de colonne `idle`. Le temps
/// « inactif » regroupe `idle` et `iowait` (attente de disque, pendant
/// laquelle le processeur ne travaille pas) ; tout le reste compte comme
/// occupé.
///
/// Renvoie un tuple : `None` pour le total si la ligne `cpu` manque.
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
///
/// Ticks occupés écoulés divisés par ticks totaux écoulés. Si aucun tick
/// n'est passé, ou si les compteurs ont reculé (relevés inversés, compteur
/// remis à zéro), le résultat est 0 plutôt qu'une division par zéro ou une
/// valeur absurde.
pub fn cpu_usage(prev: CpuTimes, now: CpuTimes) -> f32 {
    let total = now.total.saturating_sub(prev.total);
    if total == 0 {
        return 0.0;
    }
    (now.busy.saturating_sub(prev.busy) as f32 / total as f32).clamp(0.0, 1.0)
}

// --- Mémoire --------------------------------------------------------------------

/// Mémoire et swap, en kibioctets.
///
/// `available` est la mémoire réellement disponible pour de nouveaux
/// programmes, caches récupérables compris ; c'est la bonne base pour un
/// « taux d'occupation », contrairement à `MemFree` qui ignore les caches.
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
    ///
    /// `condition.then(|| …)` vaut `Some(résultat de la fermeture)` si la
    /// condition est vraie, `None` sinon : la dock-app peut ainsi masquer la
    /// jauge de swap au lieu d'afficher un faux 0 %.
    pub fn swap_fraction(&self) -> Option<f32> {
        (self.swap_total > 0).then(|| {
            (self.swap_total.saturating_sub(self.swap_free) as f32 / self.swap_total as f32)
                .clamp(0.0, 1.0)
        })
    }
}

/// Analyse `/proc/meminfo`.
///
/// Le fichier est une suite de lignes `Clé:   valeur kB`. `MemTotal` est
/// obligatoire (sinon `None`) ; le swap absent compte pour 0.
pub fn parse_meminfo(text: &str) -> Option<Mem> {
    // Fermeture locale qui cherche une clé et lit le premier nombre qui suit.
    // Elle *capture* `text` par emprunt, sans qu'on ait à le passer en
    // argument. Chaque `?` interrompt la recherche sur cette ligne dès qu'un
    // morceau manque (préfixe différent, pas de `:`, pas de nombre).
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
///
/// La charge est le nombre moyen de processus prêts à tourner ou en attente
/// de disque. Les deux champs suivants du fichier sont ignorés. Il faut
/// trois nombres valides, sinon `None` : `it.next()?` traite la fin du texte,
/// `.ok()?` un nombre illisible.
pub fn parse_loadavg(text: &str) -> Option<[f32; 3]> {
    let mut it = text.split_ascii_whitespace().map(|f| f.parse::<f32>());
    Some([it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?])
}

// --- Réseau ---------------------------------------------------------------------------

/// Compteurs cumulés d'une interface réseau (octets).
///
/// Contrairement à [`CpuTimes`], la structure contient une `String` (le nom),
/// qui possède de la mémoire allouée : elle ne peut pas être `Copy`, seulement
/// `Clone` (copie explicite).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// Analyse `/proc/net/dev`.
///
/// Les deux lignes d'en-tête n'ont pas de `:` et sont donc écartées par
/// `split_once(':')?`. Une ligne dont un champ n'est pas un nombre est
/// écartée en entier : `collect::<Option<_>>()` transforme une suite
/// d'`Option` en une seule `Option` de vecteur, qui vaut `None` dès qu'un
/// élément est `None`.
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
///
/// Le résultat est un *emprunt* (`&Iface`) d'un élément de la tranche reçue :
/// aucune copie, mais il ne peut pas survivre à `ifaces`. Le compilateur le
/// vérifie grâce aux durées de vie implicites (le `&` de sortie est lié au
/// `&` d'entrée). `None` si seule `lo` existe.
pub fn busiest_iface(ifaces: &[Iface]) -> Option<&Iface> {
    ifaces
        .iter()
        .filter(|i| i.name != "lo")
        .max_by_key(|i| i.rx.saturating_add(i.tx))
}

// --- Batterie ---------------------------------------------------------------------------

/// État de charge, d'après le fichier `status` de la batterie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Charging,
    Discharging,
    Full,
    /// Branchée mais ni en charge ni pleine (seuil de charge atteint…).
    Idle,
}

/// Relevé d'une batterie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// Niveau de charge, 0 à 100.
    pub percent: u8,
    pub status: BatteryStatus,
}

/// Première batterie du système (`/sys/class/power_supply`), s'il y en a une.
/// Les batteries de périphériques (souris, casque) sont ignorées.
///
/// Chaque entrée de `/sys/class/power_supply` est une alimentation (`AC`
/// pour le secteur, `BAT0`…). On garde la première de type `Battery` dont la
/// portée (`scope`) n'est pas `Device`. Le pourcentage vient de `capacity`
/// quand le pilote le fournit, sinon du rapport `energy_now/energy_full`
/// (en µWh) ou `charge_now/charge_full` (en µAh) selon le pilote. Un état
/// inconnu (`Not charging`, `Unknown`) devient [`BatteryStatus::Idle`].
pub fn read_battery(sys: &Sys) -> Option<Battery> {
    const DIR: &str = "sys/class/power_supply";
    sys.list(DIR).into_iter().find_map(|name| {
        // `find_map` essaie chaque entrée et garde le premier `Some`. Dans
        // cette fermeture, `?` et `return None` signifient « pas celle-ci,
        // entrée suivante ».
        let read = |file: &str| sys.read(&format!("{DIR}/{name}/{file}"));
        if read("type")? != "Battery" || read("scope").as_deref() == Some("Device") {
            return None;
        }
        let ratio = |now: &str, full: &str| -> Option<f64> {
            let (now, full): (f64, f64) = (read(now)?.parse().ok()?, read(full)?.parse().ok()?);
            (full > 0.0).then(|| now / full * 100.0)
        };
        // Trois sources possibles, essayées dans l'ordre par `or_else`.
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

/// Relevé d'une sonde de température.
///
/// Seulement `PartialEq` (pas `Eq`) : un `f32` ne peut pas être `Eq`, car
/// `NaN != NaN`.
#[derive(Debug, Clone, PartialEq)]
pub struct Temp {
    /// Nom de la puce (`coretemp`, `k10temp`…) ou de la zone thermique.
    pub chip: String,
    /// Libellé de la sonde (`Package id 0`, `Tctl`…), s'il existe.
    pub label: String,
    pub celsius: f32,
}

/// Toutes les sondes : `hwmon` d'abord, zones thermiques à défaut.
///
/// `hwmon` (hardware monitoring) expose les capteurs des pilotes matériels :
/// un dossier par puce, des fichiers `tempN_input` en millidegrés et un
/// libellé facultatif `tempN_label`. Les zones thermiques (`thermal_zoneN`)
/// sont l'interface ACPI, plus pauvre ; on ne s'en sert que si `hwmon` n'a
/// rien donné, pour ne pas compter deux fois les mêmes sondes.
pub fn read_temps(sys: &Sys) -> Vec<Temp> {
    const HWMON: &str = "sys/class/hwmon";
    let mut temps = Vec::new();
    // Étape 1 : parcourir chaque puce `hwmon` et chacune de ses sondes de
    // température (`temp*_input` ; les `fan*`, `in*`… sont ignorés).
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
    // Étape 2 : repli sur les zones thermiques, en ignorant les autres
    // entrées du dossier (`cooling_device*`, ventilateurs et autres
    // organes de refroidissement).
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
    // Étape 3 : filtrage final. `retain` garde en place les éléments pour
    // lesquels la fermeture renvoie vrai.
    // Valeurs aberrantes (sonde débranchée : −273 °C, 0 ou plus de 150 °C).
    temps.retain(|t| t.celsius > 0.0 && t.celsius < 150.0);
    temps
}

/// Sonde à afficher : celle du processeur si on la reconnaît, sinon la plus chaude.
///
/// Trois essais successifs : un libellé de boîtier processeur connu (Intel
/// `Package id 0`, AMD `Tctl`/`Tdie`), puis une puce connue pour être celle
/// du processeur, puis n'importe quelle sonde. À chaque niveau, la plus
/// chaude l'emporte.
pub fn main_temp(temps: &[Temp]) -> Option<&Temp> {
    const CPU_CHIPS: [&str; 5] = [
        "coretemp",
        "k10temp",
        "zenpower",
        "cpu_thermal",
        "x86_pkg_temp",
    ];
    const CPU_LABELS: [&str; 3] = ["Package id 0", "Tctl", "Tdie"];
    // Comparateur partagé par les trois essais. `total_cmp` ordonne aussi
    // les flottants spéciaux, là où `<` ne donne pas d'ordre total. Le
    // double `&&` vient de ce que `iter()` produit des `&Temp` et que
    // `max_by` passe des références vers ces éléments.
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

/// Occupation d'un système de fichiers.
///
/// On ne garde pas la taille totale brute : une partie est réservée à root
/// (souvent 5 % en ext4), ni utilisée ni disponible pour l'utilisateur.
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
///
/// Appel système `statvfs` (via le crate `rustix`, qui l'expose sans
/// `unsafe`). Les tailles sont données en blocs de `f_frsize` octets :
/// utilisé = blocs totaux − blocs libres ; disponible = blocs libres pour un
/// utilisateur ordinaire (`f_bavail`, hors réserve root). Chemin inexistant :
/// `None`.
///
/// Contrairement aux autres lectures, celle-ci ne passe pas par [`Sys`] : la
/// racine des tests n'a pas d'effet ici.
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
///
/// La tuile n'a de place que pour quatre caractères. On divise par 1024
/// tant que la valeur arrondie aurait quatre chiffres (seuil 999,5 et non
/// 1000, pour que 999,7 ne s'affiche pas « 1000 »). Une décimale n'est
/// gardée que sous 10 (même raisonnement avec 9,95). Valeur négative ou
/// non finie (`NaN`, infini) : « 0 ».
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

// Tests : chaque analyseur est nourri de textes écrits à la main qui imitent
// le vrai format du noyau, cas limites compris (fichier incomplet, compteurs
// qui reculent, sondes aberrantes, batterie de souris à ignorer). Les
// lectures de `/sys` utilisent une arborescence factice (`fixture`).
// `use super::*` importe tout le module parent dans le module de test.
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

    // Seul test qui lit la vraie machine : on ne vérifie que la cohérence
    // (bornes), pas des valeurs exactes.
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

    // Garantit le format sur quatre caractères au plus, y compris aux seuils
    // de changement d'unité et pour les valeurs invalides.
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
