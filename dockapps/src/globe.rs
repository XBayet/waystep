// SPDX-License-Identifier: GPL-3.0-or-later
//! Earth globe, after wmglobe: a stylised blue disc, flat continents, and a
//! day/night boundary that turns with the hour and tilts with the seasons
//! (the Sun's declination).
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-globe.rs` calls [`crate::launch`] with a
//! [`Globe`]; the `waystep_dockapp` SDK talks to the Wayland compositor and
//! calls [`DockApp::draw`] once a minute.
//!
//! The astronomy is kept in two pure functions, [`declination`] and
//! [`subsolar_turns`], testable without drawing. [`Globe::draw_at`] receives
//! the time as a parameter so the tests can compare noon and midnight.
//!
//! The model is deliberately rough: the night side is a half-disc polygon
//! whose edge (the *terminator*, the line between day and night) is rotated
//! by the hour and slightly tilted by the season. This is a picture, not a
//! projection.
//!
//! ## Rust notions met here
//!
//! - `Vec::new()` + `push`: a growable array, filled point by point.
//! - Slices `&[(f32, f32)]`: a borrowed view on an array, so `polygon`
//!   accepts both literal arrays and `Vec`s.
//! - Inclusive ranges `0..=24` (25 values, both ends included).
//! - `Default` and `DockApp` trait implementations.

use std::time::Duration;

use chrono::{Datelike, NaiveDateTime, Timelike};
use waystep_dockapp::{tiny_skia::Pixmap, widgets::Painter, DockApp, Rgba, TextRenderer};

/// Ocean, land and night (the shared palette has neither a blue nor a land
/// green).
const OCEAN: Rgba = Rgba::rgb(40, 90, 180);
/// Land colour.
const LAND: Rgba = Rgba::rgb(70, 150, 80);
/// Colour of the night side, drawn opaque over the disc.
const NIGHT: Rgba = Rgba::rgb(8, 14, 40);

/// Centre and radius of the globe, in pt.
const CX: f32 = 32.0;
const CY: f32 = 32.0;
const R: f32 = 23.0;

/// Declination of the Sun in degrees (its latitude, so to speak), from the
/// day of the year: a sine approximation, ±23.44° at the solstices and 0
/// around the March equinox (day 81).
pub fn declination(day: u32) -> f32 {
    23.44 * (std::f32::consts::TAU * (day as f32 - 81.0) / 365.0).sin()
}

/// Angle (in turns, 0 = the meridian facing us) of the subsolar point, the
/// spot where the Sun is straight overhead: noon UTC on meridian 0, so the
/// night side turns with the hour. `fract` keeps the fractional part, which
/// wraps the value into 0..1.
pub fn subsolar_turns(t: NaiveDateTime) -> f32 {
    let hours = t.hour() as f32 + t.minute() as f32 / 60.0 + t.second() as f32 / 3600.0;
    (hours / 24.0 + 0.5).fract()
}

/// Animated globe. It holds no state besides the text rasterizer that
/// `Painter` requires: everything is recomputed from the time.
pub struct Globe {
    text: TextRenderer,
}

impl Globe {
    /// New globe.
    pub fn new() -> Self {
        Globe {
            text: TextRenderer::new(),
        }
    }

    /// Draws the globe at time `t`, in logical points (64 pt tile) scaled
    /// by `scale`. Layers are painted back to front: screen, ocean,
    /// continents, then the night over them.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.disc(CX, CY, R, OCEAN);

        // Stylised continents (fixed flat shapes on the disc).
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

        // Night: the half-disc opposite the subsolar point (Sun on the
        // right when the subsolar point faces us), with the terminator
        // tilted by the seasonal declination (damped by 0.35 to stay
        // readable). The half circle is approximated by 25 points.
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

/// Standard "initial value" trait, mirrors `new()`.
impl Default for Globe {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, refresh period (one minute is enough for
/// the night to move visibly) and drawing.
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

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};
    use chrono::NaiveDate;

    /// The given day of 2025 (1 = 1 January) at the given hour.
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
            // Right edge of the disc: lit at noon UTC, in the night at midnight.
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
