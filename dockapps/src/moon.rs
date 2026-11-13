// SPDX-License-Identifier: GPL-3.0-or-later
//! Phase de la Lune, d'après wmMoonClock. Le calcul est astronomique (cycle
//! synodique moyen depuis la nouvelle lune de référence du 6 janvier 2000) ;
//! un clic bascule entre l'éclairement et l'âge de la lunaison.

use std::time::Duration;

use chrono::NaiveDateTime;
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba,
};

/// Durée moyenne du cycle lunaire, en jours.
const SYNODIC: f64 = 29.530_588_853;
/// Jour julien de la nouvelle lune de référence : 6 janvier 2000, 18 h 14 UTC.
const NEW_MOON_JD: f64 = 2_451_550.1;

/// Jour julien d'un instant (heure locale traitée comme UTC, suffisant pour
/// une phase à la demi-journée près).
fn julian_day(t: NaiveDateTime) -> f64 {
    t.and_utc().timestamp() as f64 / 86_400.0 + 2_440_587.5
}

/// Phase lunaire : âge (jours), fraction du cycle et fraction éclairée.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phase {
    pub age: f64,
    pub fraction: f64,
    pub illuminated: f64,
}

pub fn phase(t: NaiveDateTime) -> Phase {
    let mut age = (julian_day(t) - NEW_MOON_JD) % SYNODIC;
    if age < 0.0 {
        age += SYNODIC;
    }
    let fraction = age / SYNODIC;
    let illuminated = (1.0 - (2.0 * std::f64::consts::PI * fraction).cos()) / 2.0;
    Phase {
        age,
        fraction,
        illuminated,
    }
}

/// Couleurs du ciel et de la surface lunaire.
const SKY: Rgba = Rgba::rgb(10, 12, 22);
const LIGHT: Rgba = Rgba::rgb(222, 222, 210);
const CRATER: Rgba = Rgba::rgb(150, 150, 140);

/// Affiche la phase de la Lune ; un clic bascule l'information affichée.
pub struct MoonApp {
    text: waystep_dockapp::TextRenderer,
    shown_illumination: bool,
}

impl MoonApp {
    pub fn new() -> Self {
        MoonApp {
            text: waystep_dockapp::TextRenderer::new(),
            shown_illumination: true,
        }
    }

    /// Dessine la lune de la phase donnée dans une zone déjà écran.
    pub(crate) fn draw_moon(g: &mut Painter, phase: Phase) {
        let (cx, cy, r) = (32.0, 24.0, 17.0);
        g.disc(cx, cy, r, SKY);
        // Face éclairée : demi-disque côté éclairé, borné par la ligne de
        // terminaison (demi-ellipse de demi-largeur r·cos(2π·fraction),
        // négative en phase gibbeuse).
        let lit_right = phase.fraction < 0.5;
        let side = if lit_right { 1.0 } else { -1.0 };
        let k = (2.0 * std::f64::consts::PI * phase.fraction).cos() as f32;
        let mut points: Vec<(f32, f32)> = Vec::with_capacity(34);
        for i in 0..=16 {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 16.0;
            let (sy, cyr) = (a.sin(), a.cos());
            points.push((cx + side * r * cyr, cy + r * sy));
        }
        for i in 0..=16 {
            let a = std::f32::consts::FRAC_PI_2 - std::f32::consts::PI * i as f32 / 16.0;
            let (sy, cyr) = (a.sin(), a.cos());
            points.push((cx + side * k * r * cyr, cy + r * sy));
        }
        g.polygon(&points, LIGHT);
        // Cratères, discrets sur la partie éclairée.
        for (dx, dy, cr) in [
            (-5.0, -4.0, 3.2),
            (4.0, 2.0, 2.4),
            (-2.0, 7.0, 1.8),
            (7.0, -6.0, 1.4),
        ] {
            g.disc(cx + dx, cy + dy, cr, CRATER);
        }
    }
}

impl Default for MoonApp {
    fn default() -> Self {
        Self::new()
    }
}

impl DockApp for MoonApp {
    fn app_id(&self) -> String {
        "waystep-moon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(3600))
    }

    fn tick(&mut self) -> bool {
        // La phase ne change visiblement qu'au bout d'heures ; le redessin
        // horaire suffit.
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.shown_illumination = !self.shown_illumination;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let now = chrono::Local::now().naive_local();
        self.draw_at(canvas, scale, now);
    }
}

impl MoonApp {
    /// Dessin à un instant donné (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let phase = phase(t);
        let unit = self.text_day_unit();
        let label = if self.shown_illumination {
            format!("{} %", (phase.illuminated * 100.0).round() as u32)
        } else {
            format!("{:.1} {unit}", phase.age)
        };
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        Self::draw_moon(&mut g, phase);
        g.text(
            &label,
            9.0,
            true,
            color::DIM,
            INNER.x,
            INNER.w,
            53.0,
            waystep_dockapp::Align::Center,
        );
    }

    /// Abréviation du jour pour l'âge lunaire (« j », « d »).
    fn text_day_unit(&self) -> &'static str {
        crate::i18n::Lang::from_env().days_short()
    }
}

/// Instant de test : la pleine lune du 15 novembre 2024, 21 h 28 UTC.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};
    use chrono::NaiveDate;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
    }

    #[test]
    fn known_phases() {
        // Nouvelle lune : 1er novembre 2024, 12 h 47 UTC.
        let p = phase(at(2024, 11, 1, 12, 47));
        assert!(p.illuminated < 0.03, "{:?}", p);
        // Pleine lune : 15 novembre 2024, 21 h 28 UTC.
        let p = phase(at(2024, 11, 15, 21, 28));
        assert!(p.illuminated > 0.97, "{:?}", p);
        // Premier quartier : 9 novembre 2024, 5 h 56 UTC.
        let p = phase(at(2024, 11, 9, 5, 56));
        assert!((p.illuminated - 0.5).abs() < 0.06, "{:?}", p);
        assert!((p.fraction - 0.25).abs() < 0.03, "{:?}", p);
    }

    #[test]
    fn phase_is_periodic_and_bounded() {
        let a = phase(at(2026, 11, 5, 12, 0));
        let b = phase(at(2026, 12, 5, 12, 0));
        assert!(b.age < a.age + SYNODIC && b.age > a.age - SYNODIC);
        assert!((0.0..=1.0).contains(&a.fraction));
        assert!((0.0..=1.0).contains(&a.illuminated));
    }

    fn moon_pixmap(fraction: f64, scale: f64) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        let mut p = Pixmap::new(px, px).unwrap();
        let mut text = waystep_dockapp::TextRenderer::new();
        let mut g = Painter::new(&mut p, scale, &mut text);
        g.screen();
        MoonApp::draw_moon(
            &mut g,
            Phase {
                age: fraction * SYNODIC,
                fraction,
                illuminated: (1.0 - (2.0 * std::f64::consts::PI * fraction).cos()) / 2.0,
            },
        );
        p
    }

    #[test]
    fn full_moon_is_lit_and_new_moon_is_dark() {
        for scale in SCALES {
            let s = scale as f32;
            let full = moon_pixmap(0.5, scale);
            assert_eq!(
                rgb(&full, (32.0 * s) as u32, (24.0 * s) as u32),
                rgb_of(LIGHT),
                "pleine lune, scale {scale}"
            );
            let new = moon_pixmap(0.0, scale);
            assert_eq!(
                rgb(&new, (32.0 * s) as u32, (24.0 * s) as u32),
                rgb_of(SKY),
                "nouvelle lune, scale {scale}"
            );
            // Premier quartier : moitié droite éclairée, moitié gauche sombre.
            let quarter = moon_pixmap(0.25, scale);
            assert_eq!(
                rgb(&quarter, (44.0 * s) as u32, (24.0 * s) as u32),
                rgb_of(LIGHT)
            );
            assert_eq!(
                rgb(&quarter, (20.0 * s) as u32, (24.0 * s) as u32),
                rgb_of(SKY)
            );
        }
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }

    #[test]
    fn click_toggles_the_label() {
        let mut app = MoonApp::new();
        assert!(app.shown_illumination);
        assert!(app.on_click(0.0, 0.0, 0x110));
        assert!(!app.shown_illumination);
    }
}
