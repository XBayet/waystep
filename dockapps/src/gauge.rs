// SPDX-License-Identifier: GPL-3.0-or-later
//! Jauge générique, d'après wmGauge : une valeur lue dans un fichier (charge
//! moyenne par défaut), entre un minimum et un maximum, affichée en arc
//! coloré avec aiguille.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter},
    DockApp, TextRenderer,
};

use crate::sources::Sys;

/// Centre et rayon de l'arc, en pt.
const CX: f32 = 32.0;
const CY: f32 = 42.0;
const R: f32 = 21.0;

/// Premier nombre flottant d'un texte.
pub fn parse_value(text: &str) -> Option<f64> {
    text.split_ascii_whitespace().next()?.parse().ok()
}

/// Part de la valeur entre `min` et `max`, bornée à 0..=1.
pub fn fraction(value: f64, min: f64, max: f64) -> f32 {
    if max <= min {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0) as f32
}

/// Extrémité de l'aiguille pour une part donnée : 0 = à gauche (π), 1 = à
/// droite (0), 0,5 = en haut.
pub fn needle(fraction: f32) -> (f32, f32) {
    let a = std::f32::consts::PI * (1.0 - fraction.clamp(0.0, 1.0));
    (CX + R * a.cos(), CY - R * a.sin())
}

/// Jauge générique.
pub struct Gauge {
    text: TextRenderer,
    sys: Sys,
    /// Fichier relatif à la racine système (`proc/loadavg` par défaut).
    file: String,
    min: f64,
    max: f64,
    value: f64,
}

impl Gauge {
    pub fn new(sys: Sys, file: Option<String>, min: f64, max: f64) -> Self {
        let mut app = Gauge {
            text: TextRenderer::new(),
            sys,
            file: file.unwrap_or_else(|| "proc/loadavg".into()),
            min,
            max,
            value: min,
        };
        app.sample();
        app
    }

    /// Relève la valeur dans le fichier.
    pub fn sample(&mut self) {
        if let Some(t) = self.sys.read(&self.file) {
            if let Some(v) = parse_value(&t) {
                self.value = v;
            }
        }
    }

    /// Part courante, bornée.
    pub fn fraction(&self) -> f32 {
        fraction(self.value, self.min, self.max)
    }

    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, fraction: f32) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let polar = |turns: f32, radius: f32| {
            let a = std::f32::consts::PI * (1.0 - turns);
            (CX + radius * a.cos(), CY - radius * a.sin())
        };
        // Arc complet en creux, puis portion colorée selon le niveau.
        for i in 0..40 {
            let (x0, y0) = polar(i as f32 / 40.0, R);
            let (x1, y1) = polar((i + 1) as f32 / 40.0, R);
            g.line(x0, y0, x1, y1, 2.5, color::TRACK);
        }
        let filled = (fraction.clamp(0.0, 1.0) * 40.0).ceil() as i32;
        let c = level_color(fraction);
        for i in 0..filled.max(0) {
            let (x0, y0) = polar(i as f32 / 40.0, R);
            let (x1, y1) = polar((i + 1) as f32 / 40.0, R);
            g.line(x0, y0, x1, y1, 2.5, c);
        }
        // Graduations aux quarts.
        for q in 0..=4u32 {
            let (x0, y0) = polar(q as f32 / 4.0, R - 4.0);
            let (x1, y1) = polar(q as f32 / 4.0, R);
            g.line(x0, y0, x1, y1, 1.2, color::DIM);
        }
        // Aiguille et moyeu.
        let (x, y) = polar(fraction, R - 5.0);
        g.line(CX, CY, x, y, 2.0, color::INK);
        g.disc(CX, CY, 2.5, color::INK);
    }
}

impl DockApp for Gauge {
    fn app_id(&self) -> String {
        "waystep-gauge".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        let before = self.value;
        self.sample();
        self.value != before
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let f = self.fraction();
        self.draw_at(canvas, scale, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, render, SCALES};

    #[test]
    fn values_are_parsed_and_bounded() {
        assert_eq!(parse_value("0.40 0.90 0.70 2/345 1\n"), Some(0.40));
        assert_eq!(parse_value("  12.5\n"), Some(12.5));
        assert_eq!(parse_value("abc"), None);
        assert_eq!(parse_value(""), None);
        assert_eq!(fraction(0.40, 0.0, 4.0), 0.1);
        assert_eq!(fraction(-5.0, 0.0, 4.0), 0.0);
        assert_eq!(fraction(9.0, 0.0, 4.0), 1.0);
        assert_eq!(fraction(1.0, 1.0, 1.0), 0.0, "bornes inversées");
    }

    #[test]
    fn the_needle_sweeps_left_to_right() {
        let (xl, _) = needle(0.0);
        let (xm, ym) = needle(0.5);
        let (xr, _) = needle(1.0);
        assert!((xl - (CX - R)).abs() < 0.01, "0 à gauche");
        assert!(
            (xm - CX).abs() < 0.01 && (ym - (CY - R)).abs() < 0.01,
            "0,5 en haut"
        );
        assert!((xr - (CX + R)).abs() < 0.01, "1 à droite");
    }

    #[test]
    fn the_value_is_read_from_the_file() {
        let sys = fixture("gauge", &[("proc/loadavg", "2.00 0.90 0.70 2/345 1\n")]);
        let app = Gauge::new(sys, None, 0.0, 4.0);
        assert!((app.fraction() - 0.5).abs() < 0.001);
    }

    #[test]
    fn draws_at_every_scale() {
        let sys = fixture("gauge", &[("proc/loadavg", "1.00 0.90 0.70 2/345 1\n")]);
        let mut app = Gauge::new(sys, None, 0.0, 4.0);
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
