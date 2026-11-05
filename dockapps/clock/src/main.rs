// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-clock` : horloge du dock. Heure et date en vectoriel, nettes à tout scale.

use std::time::Duration;

use chrono::{Datelike, Local, Timelike};
use waystep_dockapp::{
    tiny_skia::{Color, Paint, Pixmap, Rect, Transform},
    DockApp,
};
use waystep_render::{theme::Rgba, TextRenderer};

const JOURS: [&str; 7] = ["LUN", "MAR", "MER", "JEU", "VEN", "SAM", "DIM"];
const MOIS: [&str; 12] = [
    "JAN", "FÉV", "MAR", "AVR", "MAI", "JUN", "JUL", "AOÛ", "SEP", "OCT", "NOV", "DÉC",
];

struct Clock {
    text: TextRenderer,
}

/// Écran en creux, en pt dans la tuile de 64 pt.
const SCREEN: (f32, f32, f32, f32) = (4.0, 8.0, 56.0, 48.0);
/// Tailles de police (pt) de l'heure et de la date.
const TIME_PT: f32 = 15.0;
const DATE_PT: f32 = 8.0;
/// Marge intérieure (pt) de chaque côté du texte.
const PAD: f32 = 2.0;

fn fill(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: (u8, u8, u8)) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c.0, c.1, c.2, 255));
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// Texte de l'heure et de la date pour un instant donné.
fn labels(now: chrono::DateTime<Local>) -> (String, String) {
    let time = format!("{:02}:{:02}", now.hour(), now.minute());
    let date = format!(
        "{} {} {}",
        JOURS[now.weekday().num_days_from_monday() as usize],
        now.day(),
        MOIS[now.month0() as usize]
    );
    (time, date)
}

impl DockApp for Clock {
    fn app_id(&self) -> String {
        "waystep-clock".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let s = scale as f32;
        let t = s.round().max(1.0);
        // Écran en creux : sombre en haut et à gauche, clair en bas et à droite.
        let (x, y, w, h) = (SCREEN.0 * s, SCREEN.1 * s, SCREEN.2 * s, SCREEN.3 * s);
        fill(canvas, x, y, w, h, (24, 28, 34));
        fill(canvas, x, y, w, t, (60, 60, 60));
        fill(canvas, x, y, t, h, (60, 60, 60));
        fill(canvas, x, y + h - t, w, t, (235, 235, 235));
        fill(canvas, x + w - t, y, t, h, (235, 235, 235));

        let (time, date) = labels(Local::now());
        let ink = Rgba::rgb(130, 220, 255);
        let (tx, tw) = (x + PAD * s, w - 2.0 * PAD * s);
        self.text
            .draw_centered(canvas, &time, TIME_PT * s, true, ink, tx, tw, y + 18.0 * s);
        self.text.draw_centered(
            canvas,
            &date,
            DATE_PT * s,
            false,
            Rgba::rgb(210, 210, 210),
            tx,
            tw,
            y + 36.0 * s,
        );
    }
}

fn main() {
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        println!(
            "waystep-clock : horloge du dock de Waystep (lancée par `dockapp \"waystep-clock\"`)."
        );
        return;
    }
    let clock = Clock {
        text: TextRenderer::new(),
    };
    if let Err(err) = waystep_dockapp::run(clock) {
        eprintln!("waystep-clock : {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn french_labels() {
        let d = Local.with_ymd_and_hms(2026, 11, 5, 9, 7, 0).unwrap();
        assert_eq!(labels(d), ("09:07".to_owned(), "JEU 5 NOV".to_owned()));
    }

    #[test]
    fn longest_labels_fit_without_truncation() {
        let mut text = TextRenderer::new();
        let width = SCREEN.2 - 2.0 * PAD;
        for scale in [1.0_f32, 1.5, 2.0] {
            let w = width * scale;
            assert_eq!(text.fit("23:59", TIME_PT * scale, true, w), "23:59");
            for date in ["MER 25 NOV", "SAM 30 AOÛ", "DIM 28 FÉV"] {
                assert_eq!(
                    text.fit(date, DATE_PT * scale, false, w),
                    date,
                    "scale {scale}"
                );
            }
        }
    }

    #[test]
    fn draws_at_any_scale() {
        let mut c = Clock {
            text: TextRenderer::new(),
        };
        for scale in [1.0, 1.5, 2.0] {
            let px = (64.0 * scale) as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            c.draw(&mut p, scale);
            // Le centre de l'écran n'est pas transparent.
            assert!(p.pixel(px / 2, px / 2).unwrap().alpha() > 0);
        }
    }
}
