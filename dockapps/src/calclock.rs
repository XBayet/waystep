// SPDX-License-Identifier: GPL-3.0-or-later
//! Horloge-calendrier, d'après wmCalClock : grand cadran analogique bordé,
//! date lisible en dessous.

use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// Horloge-calendrier.
pub struct CalClock {
    text: TextRenderer,
    lang: Lang,
}

impl CalClock {
    pub fn new(lang: Lang) -> Self {
        CalClock {
            text: TextRenderer::new(),
            lang,
        }
    }

    /// Date affichée sous le cadran.
    pub fn date_label(&self, t: NaiveDateTime) -> String {
        format!(
            "{} {} {}",
            self.lang
                .weekday_short(t.weekday().num_days_from_monday() as usize),
            t.day(),
            self.lang.month_short(t.month0() as usize)
        )
    }

    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let date = self.date_label(t);
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.text(
            &date,
            7.0,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            52.0,
            Align::Center,
        );

        // Cadran bordé, posé dans la moitié haute.
        let (cx, cy, r) = (32.0_f32, 26.0_f32, 19.0_f32);
        g.disc(cx, cy, r, color::TRACK);
        g.disc(cx, cy, r - 1.5, color::SCREEN);
        let polar = |turns: f32, radius: f32| {
            let a = turns * std::f32::consts::TAU;
            (cx + radius * a.sin(), cy - radius * a.cos())
        };
        for h in 0..12 {
            let quarter = h % 3 == 0;
            let (x0, y0) = polar(h as f32 / 12.0, if quarter { r - 4.5 } else { r - 2.5 });
            let (x1, y1) = polar(h as f32 / 12.0, r - 2.0);
            let c = if quarter { color::DIM } else { color::TRACK };
            g.line(x0, y0, x1, y1, if quarter { 1.6 } else { 1.0 }, c);
        }
        let seconds = t.second() as f32;
        let minutes = t.minute() as f32 + seconds / 60.0;
        let hours = (t.hour() % 12) as f32 + minutes / 60.0;
        let hand = |g: &mut Painter, turns: f32, length: f32, width: f32, c: Rgba| {
            let (x, y) = polar(turns, length);
            g.line(cx, cy, x, y, width, c);
        };
        hand(&mut g, hours / 12.0, 9.5, 2.4, color::DIM);
        hand(&mut g, minutes / 60.0, 15.0, 1.8, color::INK);
        hand(&mut g, seconds / 60.0, 16.0, 0.8, color::RED);
        g.disc(cx, cy, 1.8, color::INK);
    }
}

impl DockApp for CalClock {
    fn app_id(&self) -> String {
        "waystep-calclock".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let t = now();
        self.draw_at(canvas, scale, t);
    }
}

/// Jour de l'année et déclinaison du Soleil, partagés avec le globe.
pub fn day_of_year(t: NaiveDate) -> u32 {
    t.ordinal()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::SCALES;

    #[test]
    fn the_date_label_is_readable() {
        let app = CalClock::new(Lang::Fr);
        let t = NaiveDate::from_ymd_opt(2025, 6, 15)
            .unwrap()
            .and_hms_opt(10, 30, 0)
            .unwrap();
        assert_eq!(app.date_label(t), "DIM 15 JUN");
    }

    #[test]
    fn the_ordinal_is_the_day_of_year() {
        assert_eq!(day_of_year(NaiveDate::from_ymd_opt(2025, 1, 1).unwrap()), 1);
        assert_eq!(
            day_of_year(NaiveDate::from_ymd_opt(2024, 12, 31).unwrap()),
            366
        );
    }

    #[test]
    fn draws_at_every_scale() {
        let mut app = CalClock::new(Lang::Fr);
        let t = NaiveDate::from_ymd_opt(2025, 6, 15)
            .unwrap()
            .and_hms_opt(10, 30, 0)
            .unwrap();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, t);
            assert_eq!(p.width(), px);
        }
    }
}
