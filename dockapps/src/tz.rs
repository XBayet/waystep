// SPDX-License-Identifier: GPL-3.0-or-later
//! Heures du monde, d'après wmtz : plusieurs fuseaux à décalage fixe. Un
//! `--zone "Tokyo=9"` ajoute un fuseau (décalage en heures, fractionnaire
//! possible) ; sans argument, trois fuseaux par défaut.

use std::time::Duration;

use chrono::{NaiveDateTime, TimeDelta};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Fuseaux par défaut : UTC, New York (heure d'hiver), Tokyo.
pub fn default_zones() -> Vec<(String, f64)> {
    vec![
        ("UTC".into(), 0.0),
        ("New York".into(), -5.0),
        ("Tokyo".into(), 9.0),
    ]
}

/// « Tokyo=9 », « Kolkata=5.5 » : nom et décalage en heures.
pub fn parse_zone(s: &str) -> Option<(String, f64)> {
    let (name, offset) = s.split_once('=')?;
    let offset: f64 = offset.trim().parse().ok()?;
    let name = name.trim();
    (!name.is_empty() && offset.abs() <= 14.0).then(|| (name.to_owned(), offset))
}

/// Fuseaux d'après les arguments (`--zone`, cumulable), sinon les défauts.
pub fn zones_from_args(args: &[String]) -> Vec<(String, f64)> {
    let mut zones = Vec::new();
    for (i, a) in args.iter().enumerate() {
        if a != "--zone" {
            continue;
        }
        if let Some(z) = args.get(i + 1).and_then(|z| parse_zone(z)) {
            zones.push(z);
        }
    }
    if zones.is_empty() {
        default_zones()
    } else {
        zones
    }
}

/// Instant local d'un fuseau : UTC + décalage.
pub fn shifted(now: NaiveDateTime, offset_hours: f64) -> NaiveDateTime {
    now + TimeDelta::seconds((offset_hours * 3600.0).round() as i64)
}

/// Couleur des heures.
const INK: Rgba = Rgba::rgb(130, 220, 255);

/// Affiche l'heure de plusieurs fuseaux, quatre au plus.
pub struct Tz {
    text: TextRenderer,
    zones: Vec<(String, f64)>,
    shown: Option<String>,
}

impl Tz {
    pub fn new(zones: Vec<(String, f64)>) -> Self {
        Tz {
            text: TextRenderer::new(),
            zones,
            shown: None,
        }
    }

    /// Dessin à un instant donné (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, now: NaiveDateTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let rows = self.zones.len().clamp(1, 4);
        let step = 50.0 / rows as f32;
        for (i, (name, offset)) in self.zones.iter().take(4).enumerate() {
            let local = shifted(now, *offset);
            let y = 9.0 + step * i as f32 + step / 2.0;
            g.text(name, 6.5, false, color::DIM, INNER.x, 24.0, y, Align::Left);
            g.text(
                &local.format("%H:%M").to_string(),
                9.0,
                true,
                INK,
                INNER.x + 24.0,
                INNER.w - 24.0,
                y,
                Align::Right,
            );
        }
    }
}

impl DockApp for Tz {
    fn app_id(&self) -> String {
        "waystep-tz".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(30))
    }

    fn tick(&mut self) -> bool {
        let now = chrono::Local::now().naive_local();
        let shown = self
            .zones
            .iter()
            .take(4)
            .map(|(_, o)| shifted(now, *o).format("%H:%M").to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let changed = self.shown.as_deref() != Some(shown.as_str());
        self.shown = Some(shown);
        changed
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let now = chrono::Local::now().naive_local();
        self.draw_at(canvas, scale, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::SCALES;
    use chrono::NaiveDate;

    #[test]
    fn zones_are_parsed() {
        assert_eq!(parse_zone("Tokyo=9"), Some(("Tokyo".into(), 9.0)));
        assert_eq!(parse_zone("Kolkata = 5.5"), Some(("Kolkata".into(), 5.5)));
        assert_eq!(parse_zone("=3"), None);
        assert_eq!(parse_zone("Tokyo="), None);
        assert_eq!(parse_zone("Tokyo=15"), None);
    }

    #[test]
    fn arguments_replace_the_defaults() {
        assert_eq!(zones_from_args(&[]), default_zones());
        let zones = zones_from_args(&[
            "--zone".into(),
            "Paris=1".into(),
            "--zone".into(),
            "Sydney=11".into(),
        ]);
        assert_eq!(zones, vec![("Paris".into(), 1.0), ("Sydney".into(), 11.0)]);
        assert_eq!(
            zones_from_args(&["--zone".into(), "bogus".into()]),
            default_zones()
        );
    }

    #[test]
    fn offsets_wrap_around_midnight() {
        let now = NaiveDate::from_ymd_opt(2026, 11, 13)
            .unwrap()
            .and_hms_opt(23, 0, 0)
            .unwrap();
        assert_eq!(shifted(now, 9.0).format("%H:%M").to_string(), "08:00");
        assert_eq!(shifted(now, -5.0).format("%H:%M").to_string(), "18:00");
        assert_eq!(shifted(now, 0.0), now);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = Tz::new(default_zones());
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw_at(
                &mut p,
                scale,
                NaiveDate::from_ymd_opt(2026, 11, 13)
                    .unwrap()
                    .and_hms_opt(10, 8, 37)
                    .unwrap(),
            );
        }
    }
}
