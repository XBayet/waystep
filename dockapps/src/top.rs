// SPDX-License-Identifier: GPL-3.0-or-later
//! Top des processus, d'après wmtop : les trois processus les plus gourmands,
//! en processeur ou en mémoire, depuis `/proc`. Un clic bascule le tri.
//!
//! # Place dans l'ensemble
//!
//! Lancé par le binaire `waystep-top`. Le module lit lui-même les fichiers
//! `/proc/<pid>/stat` (un dossier par processus, nommé par son identifiant
//! numérique, le PID), et s'appuie sur `sources` pour `/proc/stat` et
//! `/proc/meminfo`. Comme pour l'occupation du processeur dans `monitors`,
//! la part de processeur d'un processus est une différence de compteurs
//! entre deux relevés : le premier relevé n'affiche donc que des 0 %.
//!
//! # Notions Rust rencontrées ici
//!
//! - `HashMap<i32, (u64, u64)>` : table associative PID → compteurs, pour
//!   retrouver le relevé précédent de chaque processus.
//! - Tuples `(String, u64, u64)` : regrouper plusieurs valeurs de retour sans
//!   déclarer de structure.
//! - Découpage de chaîne par index d'octets (`text[a..b]`) et sa variante
//!   sûre `get(a..)`, qui renvoie `None` au lieu de planter.
//! - `sort_by` avec un comparateur, et `truncate` pour ne garder que les
//!   trois premiers.

use std::collections::HashMap;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::{self, Sys};

/// Taille de page pour `rss` (pages → kB).
///
/// Valeur fixe de 4 Kio, celle des PC x86-64 ; elle n'est pas lue sur le
/// système.
const PAGE_SIZE: u64 = 4096;

/// Analyse `/proc/<pid>/stat` : (commande, ticks utilisateur, ticks système).
/// La commande peut contenir espaces et parenthèses : entre la première `(`
/// et la dernière `)`.
///
/// Le fichier est une ligne de champs séparés par des espaces ; le deuxième
/// est le nom de la commande entre parenthèses. Comme ce nom est choisi par
/// le programme, il peut contenir `) ` : on ne peut pas découper bêtement
/// sur les espaces, d'où la recherche de la *dernière* `)`. Les champs
/// suivants sont alors numérotés à partir de l'état (champ 3 de la
/// documentation `proc(5)`). `utime` et `stime` sont les temps passés par le
/// processus en mode utilisateur et en mode noyau, en ticks. La mémoire
/// résidente (`rss`) n'est pas renvoyée ici : `Top::sample` la lit
/// directement.
///
/// `None` si le texte est tronqué ou mal formé.
pub fn parse_proc_stat(text: &str) -> Option<(String, u64, u64)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = text[open + 1..close].to_owned();
    let fields: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // Après l'état (champ 3), utime = 14, stime = 15 : index 11 et 12 ici.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some((comm, utime, stime))
}

/// Nombre de cœurs d'après `/proc/stat` (lignes `cpuN`).
///
/// La ligne `cpu` sans chiffre (le total) est exclue. Au moins 1, pour ne
/// jamais diviser par zéro. `is_some_and` teste à la fois la présence d'un
/// quatrième octet et qu'il est un chiffre.
pub fn core_count(text: &str) -> usize {
    text.lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit()))
        .count()
        .max(1)
}

/// Un processus affiché.
///
/// `cpu` est en pourcentage d'un cœur (0 à 100 par cœur, donc plus de 100
/// pour un programme multitâche) ; `mem` est une fraction (0 à 1) de la
/// mémoire totale. L'affichage multiplie `mem` par 100.
#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub name: String,
    pub cpu: f32,
    pub mem: f32,
}

/// Top des processus ; un clic bascule le tri processeur ↔ mémoire.
///
/// Les champs `prev*` gardent le relevé précédent : compteurs par PID, total
/// des ticks de la machine et nombre de cœurs. `rows` contient les trois
/// lignes affichées. `by_cpu` et `rows` sont publics (`pub`) : un code
/// extérieur au module peut les lire ou régler le tri ; les autres champs
/// restent privés.
pub struct Top {
    text: TextRenderer,
    sys: Sys,
    prev: HashMap<i32, (u64, u64)>,
    prev_total: u64,
    prev_cores: usize,
    pub by_cpu: bool,
    pub rows: Vec<Proc>,
}

impl Top {
    /// Crée le moniteur sans relever : la liste reste vide (affichage « … »)
    /// jusqu'au premier `tick`.
    pub fn new(sys: Sys) -> Self {
        Top {
            text: TextRenderer::new(),
            sys,
            prev: HashMap::new(),
            prev_total: 0,
            prev_cores: 1,
            by_cpu: true,
            rows: Vec::new(),
        }
    }

    /// Parcourt tous les processus, calcule leur part de processeur depuis le
    /// relevé précédent et leur part de mémoire, puis garde les trois
    /// premiers selon le tri courant. Renvoie vrai si les lignes affichées
    /// ont changé.
    ///
    /// Un processus apparu depuis le relevé précédent compte pour 0 % de
    /// processeur ; un processus disparu entre la liste du dossier et la
    /// lecture de son fichier est simplement ignoré.
    pub fn sample(&mut self) -> bool {
        // Étape 1 : grandeurs de la machine. Total des ticks (pour le temps
        // écoulé), nombre de cœurs, mémoire totale (1 kio par défaut pour ne
        // pas diviser par zéro si `/proc/meminfo` est illisible).
        let (total, cores) = match self.sys.read("proc/stat") {
            Some(stat) => {
                let (total, per_core) = sources::parse_stat(&stat);
                (
                    total.map_or(0, |t| t.total),
                    core_count(&stat).max(per_core.len()).max(1),
                )
            }
            None => (0, 1),
        };
        let mem_total_kb: f64 = self
            .sys
            .read("proc/meminfo")
            .as_deref()
            .and_then(sources::parse_meminfo)
            .map(|m| m.total as f64)
            .unwrap_or(1.0);

        // Étape 2 : un relevé par processus. Seules les entrées de `/proc`
        // dont le nom est un nombre sont des processus ; les autres
        // (`stat`, `meminfo`, `self`…) sont écartées par l'échec du `parse`.
        // `rss` est le champ 24 de la documentation, soit l'index 21 après
        // la parenthèse fermante ; il est exprimé en pages.
        let mut now: HashMap<i32, (u64, u64)> = HashMap::new();
        let mut infos: Vec<(i32, String, u64, u64, f64)> = Vec::new();
        for entry in self.sys.list("proc") {
            let Ok(pid) = entry.parse::<i32>() else {
                continue;
            };
            let Some(stat) = self.sys.read(&format!("proc/{pid}/stat")) else {
                continue;
            };
            let Some((name, utime, stime)) = parse_proc_stat(&stat) else {
                continue;
            };
            now.insert(pid, (utime, stime));
            let rss_kb: f64 = stat
                .rsplit(')')
                .next()
                .and_then(|rest| rest.split_whitespace().nth(21))
                .and_then(|pages| pages.parse::<u64>().ok())
                .map_or(0.0, |pages| (pages * PAGE_SIZE / 1024) as f64);
            infos.push((pid, name, utime, stime, rss_kb));
        }

        // Étape 3 : convertir en pourcentages.
        // Ticks consommés depuis le relevé précédent, ramenés à un cœur
        // (comme `top`) : un cœur plein affiche 100 %.
        let dt_per_core = if self.prev_total > 0 {
            total.saturating_sub(self.prev_total) as f64 / self.prev_cores.max(cores) as f64
        } else {
            0.0
        };
        let mut procs: Vec<Proc> = infos
            .into_iter()
            .map(|(pid, name, utime, stime, rss_kb)| {
                let cpu = match self.prev.get(&pid) {
                    Some(&(pu, ps)) if dt_per_core > 0.0 => {
                        let ticks = utime.saturating_sub(pu) + stime.saturating_sub(ps);
                        (ticks as f64 / dt_per_core * 100.0) as f32
                    }
                    _ => 0.0,
                };
                Proc {
                    name,
                    cpu,
                    mem: (rss_kb / mem_total_kb) as f32,
                }
            })
            .collect();
        // Étape 4 : le relevé courant devient la référence, puis tri
        // décroissant selon le critère choisi et conservation des trois
        // premiers. `self.prev = now` *déplace* la table : `now` n'est plus
        // utilisable ensuite, sans aucune copie.
        self.prev_total = total;
        self.prev_cores = cores;
        self.prev = now;
        procs.sort_by(|a, b| {
            let key = |p: &Proc| if self.by_cpu { p.cpu } else { p.mem };
            key(b).total_cmp(&key(a))
        });
        procs.truncate(3);
        let changed = procs != self.rows;
        self.rows = procs;
        changed
    }
}

/// Relevé toutes les 3 s : parcourir tout `/proc` coûte plus cher que les
/// autres relevés.
impl DockApp for Top {
    fn app_id(&self) -> String {
        "waystep-top".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(3))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    // Le clic ne change que le critère ; le nouveau tri s'applique au
    // relevé suivant.
    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.by_cpu = !self.by_cpu;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.text(
            "TOP",
            7.5,
            true,
            color::DIM,
            INNER.x,
            20.0,
            11.0,
            Align::Left,
        );
        g.text(
            if self.by_cpu { "CPU" } else { "MEM" },
            7.5,
            true,
            color::INK,
            INNER.x + 20.0,
            INNER.w - 20.0,
            11.0,
            Align::Right,
        );
        // Une ligne par processus : nom à gauche (tronqué si trop long),
        // pourcentage coloré à droite. Liste vide : « … » au centre.
        for (i, p) in self.rows.iter().enumerate() {
            let y = 22.0 + 13.0 * i as f32;
            let pct = if self.by_cpu { p.cpu } else { p.mem * 100.0 };
            g.text(
                &p.name,
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w - 28.0,
                y,
                Align::Left,
            );
            g.text(
                &format!("{:.0}%", pct),
                7.0,
                true,
                level_color(pct / 100.0),
                INNER.x + INNER.w - 27.0,
                27.0,
                y,
                Align::Right,
            );
        }
        if self.rows.is_empty() {
            g.text(
                "…",
                10.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                34.0,
                Align::Center,
            );
        }
    }
}

// Tests : analyse de `/proc/<pid>/stat` sur une ligne réelle dont le nom
// contient un espace, comptage des cœurs, puis classement sur deux relevés
// successifs d'un `/proc` factice à deux processus.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::fixture;

    const STAT_A: &str = "1234 (mon app) S 1 1 1 0 -1 4194560 1 0 0 0 120 40 0 0 20 0 1 0 5678 30000000 512 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n";

    #[test]
    fn proc_stat_is_parsed_even_with_spaces_and_parens() {
        let (name, utime, stime) = parse_proc_stat(STAT_A).unwrap();
        assert_eq!(name, "mon app");
        assert_eq!(utime, 120);
        assert_eq!(stime, 40);
        assert_eq!(parse_proc_stat("1234 (x) S"), None);
        assert_eq!(parse_proc_stat(""), None);
    }

    #[test]
    fn cores_are_counted() {
        let stat = "cpu  1 1 1 1 1 1 1 1\ncpu0 1 1 1 1 1 1 1 1\ncpu1 1 1 1 1 1 1 1 1\nintr 0\n";
        assert_eq!(core_count(stat), 2);
        assert_eq!(core_count(""), 1);
    }

    #[test]
    fn top_processes_are_ranked() {
        let sys = fixture(
            "top",
            &[
                ("proc/stat", "cpu  200 0 0 700 0 0 0 0 0 0\ncpu0 100 0 0 350 0 0 0 0 0 0\ncpu1 100 0 0 350 0 0 0 0 0 0\nintr 0\n"),
                ("proc/meminfo", "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\n"),
                ("proc/1234/stat", STAT_A),
                ("proc/1235/stat", "1235 (autre) S 1 1 1 0 -1 4194560 1 0 0 0 20 5 0 0 20 0 1 0 5678 12000000 205 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n"),
            ],
        );
        let mut t = Top::new(sys.clone());
        t.sample();
        assert_eq!(
            t.rows.len(),
            2,
            "premier relevé : cpu à zéro, classement par mémoire"
        );
        assert_eq!(t.rows[0].name, "mon app");
        assert!(t.rows[0].mem > t.rows[1].mem);

        // Deuxième relevé : le cpu a avancé pour les deux processus.
        std::fs::write(
            sys.path("proc/stat"),
            "cpu  400 0 0 800 0 0 0 0 0 0\ncpu0 200 0 0 400 0 0 0 0 0 0\ncpu1 200 0 0 400 0 0 0 0 0 0\nintr 0\n",
        )
        .unwrap();
        std::fs::write(
            sys.path("proc/1234/stat"),
            "1234 (mon app) S 1 1 1 0 -1 4194560 1 0 0 0 220 60 0 0 20 0 1 0 5678 30000000 512 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            sys.path("proc/1235/stat"),
            "1235 (autre) S 1 1 1 0 -1 4194560 1 0 0 0 40 10 0 0 20 0 1 0 5678 12000000 205 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n",
        )
        .unwrap();
        assert!(t.sample());
        assert_eq!(t.rows[0].name, "mon app");
        assert!(t.rows[0].cpu > t.rows[1].cpu);

        // Tri par mémoire au clic.
        assert!(t.on_click(0.0, 0.0, 0x110));
        assert!(!t.by_cpu);
        t.sample();
        assert_eq!(t.rows[0].name, "mon app");
    }
}
