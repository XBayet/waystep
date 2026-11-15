// SPDX-License-Identifier: GPL-3.0-or-later
//! Globe terrestre, d'après wmglobe : disque bleu stylisé, continents en
//! aplats, et frontière jour/nuit qui tourne avec l'heure et bascule avec
//! les saisons (déclinaison du Soleil).

use std::time::Duration;

use chrono::{Datelike, NaiveDateTime, Timelike};
use waystep_dockapp::{tiny_skia::Pixmap, widgets::Painter, DockApp, Rgba, TextRenderer};

/// Océan, terres et nuit (la palette commune n'a pas de bleu ni de vert de terre).
const OCEAN: Rgba = Rgba::rgb(40, 90, 180);
const LAND: Rgba = Rgba::rgb(70, 150, 80);
const NIGHT: Rgba = Rgba::rgb(8, 14, 40);

/// Centre et rayon du globe, en pt.
const CX: f32 = 32.0;
const CY: f32 = 32.0;
const R: f32 = 23.0;

/// Déclinaison du Soleil en degrés, d'après le jour de l'année (approximation
/// sinusoidale, ±23,44° aux solstices).
pub fn declination(day: u32) -> f32 {
    23.44 * (std::f32::consts::TAU * (day as f32 - 81.0) / 365.0).sin()
}

/// Angle (en tours, 0 = méridien face à nous) du point subsolaire : midi
/// UTC au méridien 0, la nuit tourne avec l'heure.
pub fn subsolar_turns(t: NaiveDateTime) -> f32 {
    let hours = t.hour() as f32 + t.minute() as f32 / 60.0 + t.second() as f32 / 3600.0;
    (hours / 24.0 + 0.5).fract()
}

/// Globe animé.
pub struct Globe {
    text: TextRenderer,
}

impl Globe {
    pub fn new() -> Self {
        Globe {
            text: TextRenderer::new(),
        }
    }

    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.disc(CX, CY, R, OCEAN);

        // Continents stylisés (aplats fixes sur le disque).
        g.polygon(
            &[
                (20.0, 14.0),
                (28.0, 12.0),
                (33.0, 18.0),
                (29.0, 24.0),
                (21.0, 22.0),
            ],
            LAND,
        );
        g.polygon(
            &[
                (38.0, 22.0),
                (46.0, 24.0),
                (47.0, 33.0),
                (41.0, 36.0),
                (37.0, 29.0),
            ],
            LAND,
        );
        g.polygon(
            &[(24.0, 38.0), (31.0, 36.0), (34.0, 44.0), (27.0, 47.0)],
            LAND,
        );

        // Nuit : demi-disque opposé au point subsolaire (Soleil à droite
        // quand le point subsolaire nous fait face), terminateur incliné
        // selon la déclinaison saisonnière.
        let phi = subsolar_turns(t) * std::f32::consts::TAU;
        let tilt = declination(t.ordinal()).to_radians() * 0.35;
        let mut poly = Vec::new();
        for i in 0..=24 {
            let a =
                phi + std::f32::consts::FRAC_PI_2 + tilt + (i as f32 / 24.0) * std::f32::consts::PI;
            poly.push((CX + R * a.cos(), CY + R * a.sin()));
        }
        g.polygon(&poly, NIGHT);
    }
}

impl Default for Globe {
    fn default() -> Self {
        Self::new()
    }
}

impl DockApp for Globe {
    fn app_id(&self) -> String {
        "waystep-globe".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let t = chrono::Local::now().naive_local();
        self.draw_at(canvas, scale, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};
    use chrono::NaiveDate;

    fn moment(day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2025, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .checked_add_days(chrono::Days::new((day - 1) as u64))
            .unwrap()
            .with_hour(hour)
            .unwrap()
    }

    #[test]
    fn the_declination_follows_the_seasons() {
        assert!(declination(81).abs() < 0.5, "équinoxes : 0°");
        assert!(declination(172) > 23.0, "solstice de juin : +23,44°");
        assert!(declination(355) < -23.0, "solstice de décembre : −23,44°");
    }

    #[test]
    fn the_subsolar_point_moves_with_the_hour() {
        assert!(
            (subsolar_turns(moment(100, 12)) - 0.0).abs() < 0.01,
            "midi UTC face à nous"
        );
        assert!(
            (subsolar_turns(moment(100, 0)) - 0.5).abs() < 0.01,
            "minuit UTC à l'opposé"
        );
        assert!((subsolar_turns(moment(100, 18)) - 0.25).abs() < 0.01);
    }

    #[test]
    fn the_night_side_moves_with_the_time() {
        let mut app = Globe::new();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut noon = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut noon, scale, moment(100, 12));
            let mut midnight = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut midnight, scale, moment(100, 0));
            let s = scale as f32;
            // Bord droit du disque : éclairé à midi UTC, dans la nuit à minuit.
            let day = rgb(&noon, (52.0 * s) as u32, (32.0 * s) as u32);
            let night = rgb(&midnight, (52.0 * s) as u32, (32.0 * s) as u32);
            assert!(day.2 > night.2, "bleu diurne {day:?} vs nocturne {night:?}");
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let mut app = Globe::new();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, moment(100, 12));
            assert_eq!(p.width(), px);
        }
    }
}
