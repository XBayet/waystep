// SPDX-License-Identifier: GPL-3.0-or-later
//! Fréquence du processeur, d'après wmcpufreq : fréquence actuelle la plus
//! élevée, plage min–max, depuis `/sys/devices/system/cpu/*/cpufreq`.
//!
//! ## Place dans l'ensemble
//!
//! Le binaire `src/bin/waystep-cpufreq.rs` lance un [`CpuFreq`] via
//! [`crate::launch`]. Le SDK `waystep_dockapp` appelle [`DockApp::tick`]
//! toutes les deux secondes : on relit alors les fichiers de `/sys` exposés
//! par le pilote cpufreq du noyau Linux (un dossier par cœur, valeurs en
//! kHz). Les lectures passent par [`Sys`] (module `sources`), dont la
//! racine peut pointer vers une arborescence factice dans les tests.
//!
//! Les fonctions de mise en forme (`format_freq`, `split_freq`) et
//! d'analyse (`parse_freq`) sont pures, donc testables sans `/sys`.
//!
//! ## Notions Rust rencontrées
//!
//! - `#[derive(...)]` : macro d'attribut qui génère automatiquement des
//!   implémentations de traits (copie, comparaison `==`, affichage de débogage).
//! - `Option<T>` : valeur présente (`Some`) ou absente (`None`) ; ici
//!   l'absence signifie « pas de capteur cpufreq sur cette machine ».
//! - `&'static str` : chaîne littérale inscrite dans le binaire, valable
//!   pendant toute l'exécution ; on peut donc la renvoyer sans copie.
//! - `let … else` : déstructure une valeur ou sort immédiatement de la
//!   fonction si le motif ne correspond pas.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::Sys;

/// Fréquences d'un système, en kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Freqs {
    pub cur: u64,
    pub min: u64,
    pub max: u64,
}

/// « 2.45 GHz » au-delà d'un gigahertz, « 812 MHz » en dessous.
///
/// `format!` est une macro (le `!` l'indique) : elle construit une `String`
/// à partir d'un gabarit vérifié à la compilation ; `{:.2}` fixe deux
/// décimales.
pub fn format_freq(khz: u64) -> String {
    if khz >= 1_000_000 {
        format!("{:.2} GHz", khz as f64 / 1_000_000.0)
    } else {
        format!("{} MHz", khz / 1000)
    }
}

/// (« 3.65 », « GHz ») ou (« 812 », « MHz »).
///
/// Variante de [`format_freq`] qui sépare valeur et unité, pour les afficher
/// sur deux lignes de tailles différentes. L'unité est un littéral, d'où le
/// type `&'static str` plutôt qu'une `String` allouée.
pub fn split_freq(khz: u64) -> (String, &'static str) {
    if khz >= 1_000_000 {
        (format!("{:.2}", khz as f64 / 1_000_000.0), "GHz")
    } else {
        (format!("{}", khz / 1000), "MHz")
    }
}

/// Fréquences d'après un contenu `scaling_*_freq` (kHz).
///
/// Renvoie `None` si le texte n'est pas un entier. `.ok()` convertit le
/// `Result` de `parse` (succès ou erreur détaillée) en `Option`, car l'erreur
/// elle-même ne sert à rien ici.
pub fn parse_freq(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// Affiche la fréquence du processeur.
///
/// `freqs` vaut `None` tant qu'aucune mesure n'a réussi, ou si la machine
/// n'expose pas cpufreq (machine virtuelle, par exemple) ; la tuile affiche
/// alors « pas de sonde ».
pub struct CpuFreq {
    text: TextRenderer,
    sys: Sys,
    freqs: Option<Freqs>,
}

impl CpuFreq {
    /// Dock-app réelle, qui lit `/sys` à partir de la racine `sys`. Aucune
    /// mesure n'est faite ici : la première arrive au premier `tick`.
    pub fn new(sys: Sys) -> Self {
        CpuFreq {
            text: TextRenderer::new(),
            sys,
            freqs: None,
        }
    }

    /// État figé (galerie, tests) : pas de lecture de `/sys`.
    pub fn preset(freqs: Freqs) -> Self {
        CpuFreq {
            text: TextRenderer::new(),
            sys: Sys::default(),
            freqs: Some(freqs),
        }
    }

    /// Relève les fréquences ; renvoie `true` si l'affichage change.
    ///
    /// Appelée par `tick` toutes les deux secondes et à chaque clic.
    /// Agrège tous les cœurs : `cur` est la fréquence actuelle la plus
    /// élevée, `min` la plus basse des fréquences actuelles, `max` la plus
    /// haute des fréquences maximales autorisées (`scaling_max_freq`, à
    /// défaut la fréquence actuelle du cœur).
    pub fn sample(&mut self) -> bool {
        // Étape 1 : liste des cœurs. On garde les entrées `cpu0`, `cpu1`…
        // en écartant les autres dossiers du même endroit (`cpufreq`,
        // `cpuidle`) : le quatrième caractère doit être un chiffre. La
        // chaîne d'itérateurs `into_iter().filter(…).collect()` est évaluée
        // paresseusement et produit un `Vec` en une passe.
        let base = "sys/devices/system/cpu";
        let cores: Vec<String> = self
            .sys
            .list(base)
            .into_iter()
            .filter(|n| {
                n.starts_with("cpu") && n.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit())
            })
            .collect();
        // Étape 2 : lecture de chaque cœur. Un cœur sans fichier lisible
        // est ignoré. `as_deref()` transforme l'`Option<String>` en
        // `Option<&str>` (emprunt du contenu, sans copie) pour la passer à
        // `parse_freq`, et `and_then` enchaîne une étape qui peut elle-même
        // échouer.
        let mut freqs = None;
        if !cores.is_empty() {
            let mut cur = 0u64;
            let mut min = u64::MAX;
            let mut max = 0u64;
            for core in &cores {
                let cpufreq = format!("{base}/{core}/cpufreq");
                if let Some(f) = self
                    .sys
                    .read(&format!("{cpufreq}/scaling_cur_freq"))
                    .as_deref()
                    .and_then(parse_freq)
                {
                    cur = cur.max(f);
                    min = min.min(f);
                    max = max.max(
                        self.sys
                            .read(&format!("{cpufreq}/scaling_max_freq"))
                            .as_deref()
                            .and_then(parse_freq)
                            .unwrap_or(f),
                    );
                }
            }
            // Étape 3 : on ne publie une mesure que si au moins un cœur a
            // répondu ; `u64::MAX` (valeur de départ du minimum) ne doit pas
            // fuir vers l'affichage.
            if cur > 0 {
                freqs = Some(Freqs {
                    cur,
                    min: if min == u64::MAX { 0 } else { min },
                    max,
                });
            }
        }
        // Étape 4 : on compare à la mesure précédente pour éviter un
        // redessin inutile quand rien n'a changé.
        let changed = freqs != self.freqs;
        self.freqs = freqs;
        changed
    }

    /// Dessine la tuile pour `freqs`. Séparée de `draw` pour que les tests
    /// puissent dessiner un état donné sans passer par `self.freqs`.
    ///
    /// Mise en page de haut en bas : valeur en grand, unité, barre de
    /// remplissage (fréquence actuelle rapportée au maximum, colorée
    /// vert/ambre/rouge), puis plage min–max en GHz.
    fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, freqs: Option<Freqs>) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Sans mesure, message « pas de sonde » dans la langue de
        // l'environnement, et rien d'autre.
        let Some(f) = freqs else {
            g.text(
                crate::i18n::Lang::from_env().no_sensor(),
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                32.0,
                Align::Center,
            );
            return;
        };
        // Valeur et unité séparées : « 3.65 GHz » ne tient pas en grand.
        let (value, unit) = split_freq(f.cur);
        g.text(
            &value,
            12.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            19.0,
            Align::Center,
        );
        g.text(
            unit,
            6.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            29.0,
            Align::Center,
        );
        // Remplissage de la barre ; un maximum nul (fichier absent) donne
        // une barre vide plutôt qu'une division par zéro.
        let fraction = if f.max > 0 {
            (f.cur as f32 / f.max as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        g.bar(INNER.x, 35.0, INNER.w, 5.0, fraction, level_color(fraction));
        g.text(
            &format!(
                "{:.1} – {:.1}",
                f.min as f64 / 1_000_000.0,
                f.max as f64 / 1_000_000.0
            ),
            6.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            50.0,
            Align::Center,
        );
    }
}

/// `Default` est le trait des valeurs « par défaut » : ici une dock-app qui
/// lit le vrai `/sys`.
impl Default for CpuFreq {
    fn default() -> Self {
        Self::new(Sys::default())
    }
}

/// Contrat avec le SDK : relevé toutes les deux secondes (`tick` ne demande
/// un redessin que si la mesure change), relevé immédiat et redessin au clic.
impl DockApp for CpuFreq {
    fn app_id(&self) -> String {
        "waystep-cpufreq".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // Copie de `self.freqs` avant l'appel : `draw_at` emprunte déjà
        // `self` en mutable, Rust interdit donc d'y passer en même temps un
        // emprunt d'un de ses champs. `Freqs` étant `Copy`, la copie est gratuite.
        let freqs = self.freqs;
        self.draw_at(canvas, scale, freqs);
    }
}

/// Tests : mise en forme, lecture d'une arborescence `/sys` factice, absence
/// de capteur et dessin aux différents scales.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, rgb, SCALES};
    use waystep_dockapp::Rgba;

    #[test]
    fn frequencies_are_formatted() {
        assert_eq!(format_freq(812_500), "812 MHz");
        assert_eq!(format_freq(2_450_000), "2.45 GHz");
        assert_eq!(format_freq(0), "0 MHz");
        assert_eq!(parse_freq("3_700_000\n"), None);
        assert_eq!(parse_freq("3700000\n"), Some(3_700_000));
    }

    /// Deux cœurs, dont un sans fichier `scaling_max_freq`, plus un dossier
    /// `cpuidle` qui ne doit pas être pris pour un cœur. Un second relevé
    /// identique doit renvoyer `false` (pas de redessin).
    #[test]
    fn sysfs_frequencies_are_sampled() {
        let sys = fixture(
            "cpufreq",
            &[
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
                    "3650000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_min_freq",
                    "2200000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
                    "4600000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu1/cpufreq/scaling_cur_freq",
                    "2200000\n",
                ),
                ("sys/devices/system/cpu/cpuidle/state0/time", "5\n"),
            ],
        );
        let mut app = CpuFreq::new(sys);
        assert!(app.sample());
        assert_eq!(
            app.freqs,
            Some(Freqs {
                cur: 3_650_000,
                min: 2_200_000,
                max: 4_600_000
            })
        );
        assert!(!app.sample());
    }

    /// Une machine sans dossier `cpu*/cpufreq` n'a pas de mesure, et le
    /// relevé ne réclame pas de redessin.
    #[test]
    fn without_cpufreq_there_is_no_sensor() {
        let sys = fixture("cpufreq-vide", &[("proc/stat", "cpu 1 0 0 1\n")]);
        let mut app = CpuFreq::new(sys);
        assert!(!app.sample());
        assert_eq!(app.freqs, None);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = CpuFreq::preset(Freqs {
                cur: 3_650_000,
                min: 2_200_000,
                max: 4_600_000,
            });
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw(&mut p, scale);
        }
    }

    /// À fréquence maximale, la barre est pleine et prend la couleur
    /// d'alerte du niveau 100 %.
    #[test]
    fn bar_tracks_the_current_frequency() {
        let mut app = CpuFreq::preset(Freqs {
            cur: 4_600_000,
            min: 2_200_000,
            max: 4_600_000,
        });
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        app.draw(&mut p, 1.0);
        assert_eq!(rgb(&p, 8, 37), rgb_of(level_color(1.0)));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
