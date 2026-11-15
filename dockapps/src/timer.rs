// SPDX-License-Identifier: GPL-3.0-or-later
//! Chronomètre et compte à rebours, d'après wmtimer. Sans argument, c'est un
//! chronomètre ; avec `--minutes` ou `--seconds`, un compte à rebours. Clic
//! gauche pour démarrer ou mettre en pause, clic droit pour remettre à zéro.
//!
//! ## Place dans l'ensemble
//!
//! Le binaire `src/bin/waystep-timer.rs` lit la durée avec
//! [`limit_from_args`] puis lance un [`Timer`] via [`crate::launch`].
//!
//! La mesure repose sur `std::time::Instant`, une horloge monotone : elle
//! ne recule jamais, même si l'heure du système est corrigée (NTP,
//! changement manuel). Le temps mesuré est la somme d'une durée accumulée
//! (`elapsed`, figée à chaque pause) et du temps écoulé depuis le dernier
//! démarrage (`base`). Le SDK appelle `tick` chaque seconde ; le redessin
//! n'a lieu que si la seconde affichée change.
//!
//! ## Notions Rust rencontrées
//!
//! - `let … else` pour sauter un argument qui n'est pas suivi d'un nombre.
//! - `bool::then_some` : transforme une condition en `Option`.
//! - Syntaxe de mise à jour de structure `..Timer::new()` : on précise
//!   quelques champs, les autres viennent d'une valeur existante.
//! - Opérations saturantes (`saturating_sub`) : une soustraction de durées
//!   qui s'arrête à zéro au lieu de paniquer.

use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Affichage « MM:SS », ou « H:MM:SS » au-delà d'une heure.
///
/// `{:02}` complète par un zéro à gauche sur deux chiffres.
pub fn label(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Limite de compte à rebours d'après les arguments (`--minutes`, `--seconds`).
///
/// Les deux options s'additionnent (`--minutes 1 --seconds 30` donne
/// 90 s). Renvoie `None` si aucune option valide n'est trouvée : le
/// binaire lance alors un chronomètre.
pub fn limit_from_args(args: &[String]) -> Option<Duration> {
    let mut limit = Duration::ZERO;
    let mut found = false;
    for (i, a) in args.iter().enumerate() {
        let Some(n) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        if a == "--minutes" {
            limit += Duration::from_secs(n * 60);
            found = true;
        } else if a == "--seconds" {
            limit += Duration::from_secs(n);
            found = true;
        }
    }
    found.then_some(limit)
}

/// Couleurs de l'affichage.
const INK_RUNNING: Rgba = Rgba::rgb(130, 220, 255);
const FINISHED: Rgba = Rgba::rgb(255, 110, 100);

/// Chronomètre ou compte à rebours.
///
/// Champs : `limit` est la durée du compte à rebours (`None` pour le
/// chronomètre) ; `running` indique si la mesure avance ; `base` est
/// l'instant du dernier démarrage, `None` à l'arrêt ; `elapsed` cumule les
/// courses précédentes ; `shown` retient la seconde affichée au dernier
/// `tick`, pour ne redessiner qu'au changement.
pub struct Timer {
    text: TextRenderer,
    pub mode: Mode,
    limit: Option<Duration>,
    running: bool,
    base: Option<Instant>,
    elapsed: Duration,
    shown: Option<u64>,
}

/// Mode de mesure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Chrono,
    Countdown,
}

impl Timer {
    /// Chronomètre arrêté à zéro.
    pub fn new() -> Self {
        Timer {
            text: TextRenderer::new(),
            mode: Mode::Chrono,
            limit: None,
            running: false,
            base: None,
            elapsed: Duration::ZERO,
            shown: None,
        }
    }

    /// Compte à rebours de la durée donnée.
    pub fn countdown(limit: Duration) -> Self {
        Timer {
            mode: Mode::Countdown,
            limit: Some(limit),
            ..Timer::new()
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// Durée mesurée à cet instant (accumulée + course en cours).
    ///
    /// `map_or` traite le cas à l'arrêt (`base` vaut `None`, rien à ajouter)
    /// sans `if` explicite.
    pub fn measured(&self) -> Duration {
        self.elapsed + self.base.map_or(Duration::ZERO, |b| b.elapsed())
    }

    /// Temps restant d'un compte à rebours ; `None` en mode chronomètre.
    pub fn remaining(&self) -> Option<Duration> {
        self.limit.map(|l| l.saturating_sub(self.measured()))
    }

    /// Dessin à une mesure donnée (tests, galerie).
    ///
    /// Affiche le temps écoulé (chronomètre) ou restant (compte à rebours).
    /// Couleur : rouge quand le compte à rebours est terminé, vive en
    /// marche, atténuée en pause. En compte à rebours, une barre montre la
    /// part du temps déjà consommée.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, measured: Duration) {
        let limit = self.limit.unwrap_or(Duration::MAX);
        let finished = self.mode == Mode::Countdown && measured >= limit;
        let value = match self.mode {
            Mode::Countdown => limit.saturating_sub(measured),
            Mode::Chrono => measured,
        };
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let size = if value.as_secs() >= 3600 { 10.0 } else { 13.0 };
        let c = if finished {
            FINISHED
        } else if self.running {
            INK_RUNNING
        } else {
            color::DIM
        };
        g.text(
            &label(value),
            size,
            true,
            c,
            INNER.x,
            INNER.w,
            27.0,
            Align::Center,
        );
        if self.mode == Mode::Countdown {
            let fraction = (measured.as_secs_f64() / limit.as_secs_f64()).clamp(0.0, 1.0) as f32;
            g.bar(INNER.x, 42.0, INNER.w, 3.0, fraction, c);
        }
    }
}

impl Default for Timer {
    fn default() -> Self {
        Self::new()
    }
}

/// Contrat avec le SDK : `tick` chaque seconde (sans effet à l'arrêt), clic
/// pour piloter la mesure.
impl DockApp for Timer {
    fn app_id(&self) -> String {
        "waystep-timer".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        // À l'arrêt, rien ne bouge : pas de redessin.
        if !self.running {
            return false;
        }
        let measured = self.measured();
        // Compte à rebours atteint : on fige la mesure exactement sur la
        // limite et on s'arrête, avec un dernier redessin (affichage rouge).
        if self.mode == Mode::Countdown && measured >= self.limit.unwrap_or(Duration::ZERO) {
            self.elapsed = self.limit.unwrap_or(Duration::ZERO);
            self.base = None;
            self.running = false;
            return true;
        }
        // Sinon, redessin seulement quand la seconde affichée change.
        let s = measured.as_secs();
        let changed = self.shown != Some(s);
        self.shown = Some(s);
        changed
    }

    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        // Codes de boutons du noyau Linux : 0x110 (gauche) démarre ou met
        // en pause ; 0x112 (bouton du milieu dans evdev) remet à zéro. À la
        // pause, le temps couru est ajouté à `elapsed` et `base` est effacé.
        match button {
            0x110 => {
                if self.running {
                    self.elapsed = self.measured();
                    self.base = None;
                    self.running = false;
                } else {
                    self.running = true;
                    self.base = Some(Instant::now());
                }
                true
            }
            0x111 => {
                self.running = false;
                self.base = None;
                self.elapsed = Duration::ZERO;
                self.shown = None;
                true
            }
            _ => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let measured = self.measured();
        self.draw_at(canvas, scale, measured);
    }
}

/// Tests : mise en forme, lecture des arguments, cycle démarrage / pause /
/// remise à zéro, arrêt du compte à rebours et couleurs.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    #[test]
    fn labels() {
        assert_eq!(label(Duration::ZERO), "00:00");
        assert_eq!(label(Duration::from_secs(83)), "01:23");
        assert_eq!(label(Duration::from_secs(3_723)), "1:02:03");
    }

    #[test]
    fn limit_is_read_from_the_arguments() {
        assert_eq!(limit_from_args(&[]), None);
        assert_eq!(
            limit_from_args(&["--minutes".into(), "5".into()]),
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            limit_from_args(&[
                "--minutes".into(),
                "1".into(),
                "--seconds".into(),
                "30".into()
            ]),
            Some(Duration::from_secs(90))
        );
        assert_eq!(limit_from_args(&["--minutes".into(), "abc".into()]), None);
    }

    /// Le démarrage est antidaté de 5 s en modifiant `base` directement,
    /// pour tester sans attendre.
    #[test]
    fn clicks_start_pause_and_reset() {
        let mut t = Timer::new();
        assert_eq!(t.mode, Mode::Chrono);
        assert!(!t.running());
        t.on_click(0.0, 0.0, 0x110);
        assert!(t.running());
        t.base = Some(Instant::now() - Duration::from_secs(5));
        t.on_click(0.0, 0.0, 0x110);
        assert!(!t.running());
        assert_eq!(t.measured().as_secs(), 5);
        t.on_click(0.0, 0.0, 0x111);
        assert_eq!(t.measured(), Duration::ZERO, "remise à zéro au clic droit");
    }

    /// Garantit qu'un compte à rebours dépassé s'arrête pile sur la limite,
    /// et ne réclame plus de redessin ensuite.
    #[test]
    fn countdown_stops_at_the_limit() {
        let mut t = Timer::countdown(Duration::from_secs(90));
        assert_eq!(t.mode, Mode::Countdown);
        assert_eq!(t.remaining(), Some(Duration::from_secs(90)));
        t.running = true;
        t.base = Some(Instant::now() - Duration::from_secs(100));
        assert!(t.tick());
        assert!(!t.running());
        assert_eq!(t.measured(), Duration::from_secs(90));
        assert_eq!(t.remaining(), Some(Duration::ZERO));
        assert!(!t.tick());
    }

    #[test]
    fn paused_timer_does_not_tick() {
        let mut t = Timer::new();
        assert!(!t.tick());
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut t = Timer::countdown(Duration::from_secs(90));
            t.running = true;
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            t.draw_at(&mut p, scale, Duration::from_secs(45));
        }
    }

    /// La barre prend la couleur vive en marche, rouge une fois la limite
    /// dépassée.
    #[test]
    fn finished_countdown_is_red() {
        let mut running = Timer::countdown(Duration::from_secs(60));
        running.running = true;
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        running.draw_at(&mut p, 1.0, Duration::from_secs(30));
        assert_eq!(rgb(&p, 8, 43), rgb_of(INK_RUNNING));
        let mut finished = Timer::countdown(Duration::from_secs(60));
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        finished.draw_at(&mut p, 1.0, Duration::from_secs(61));
        assert_eq!(rgb(&p, 8, 43), rgb_of(FINISHED));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
