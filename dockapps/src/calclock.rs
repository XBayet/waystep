// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar clock, after wmCalClock: a large analog dial with a rim, and a
//! readable date underneath.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-calclock.rs` calls [`crate::launch`] with a
//! [`CalClock`]; the `waystep_dockapp` SDK connects to the Wayland
//! compositor, owns the tile's surface and calls [`DockApp::draw`] every
//! [`DockApp::interval`] (here once per second, for the seconds hand).
//! Weekday and month names come from [`crate::i18n::Lang`].
//!
//! [`CalClock::draw_at`] takes the time as a parameter instead of reading
//! the clock, so the tests can draw a fixed moment.
//!
//! ## Rust notions met here
//!
//! - Closures (`|turns, radius| { … }`): anonymous functions that capture
//!   variables of the enclosing scope (`cx`, `cy` here).
//! - Typed float literals (`32.0_f32`) to pick `f32` instead of the default
//!   `f64`.
//! - `Option<Duration>` as the return of `interval`: `Some` asks for a
//!   periodic redraw, `None` would mean "only on demand".
//! - Implementing the SDK's `DockApp` trait.

use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Current local time, without a time zone attached ("naive" in chrono
/// terms), which is all a wall clock needs.
fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// Calendar clock.
pub struct CalClock {
    /// Text rasterizer, kept to load the fonts once.
    text: TextRenderer,
    /// Language of the weekday and month abbreviations.
    lang: Lang,
}

impl CalClock {
    /// Clock using the given language for the date.
    pub fn new(lang: Lang) -> Self {
        CalClock {
            text: TextRenderer::new(),
            lang,
        }
    }

    /// Date shown below the dial, e.g. "DIM 15 JUN". chrono counts weekdays
    /// from Monday and months from 0 (`month0`), which match the indices of
    /// the `Lang` tables.
    pub fn date_label(&self, t: NaiveDateTime) -> String {
        format!(
            "{} {} {}",
            self.lang
                .weekday_short(t.weekday().num_days_from_monday() as usize),
            t.day(),
            self.lang.month_short(t.month0() as usize)
        )
    }

    /// Draws the tile for time `t`, at the given scale (1.0, 2.0…).
    /// Coordinates are logical points on a 64 pt tile; `Painter` applies the
    /// scale.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        // The date is formatted before creating the `Painter`: the painter
        // mutably borrows `self.text`, and while that borrow lives we may
        // not call another method on `self`.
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

        // Dial with a rim, placed in the upper half.
        // `polar` converts a fraction of a turn (0 = 12 o'clock, clockwise)
        // and a radius into x/y; screen y grows downwards, hence `cy - …`.
        let (cx, cy, r) = (32.0_f32, 26.0_f32, 19.0_f32);
        g.disc(cx, cy, r, color::TRACK);
        g.disc(cx, cy, r - 1.5, color::SCREEN);
        let polar = |turns: f32, radius: f32| {
            let a = turns * std::f32::consts::TAU;
            (cx + radius * a.sin(), cy - radius * a.cos())
        };
        // Twelve hour ticks, longer and brighter at 12, 3, 6 and 9.
        for h in 0..12 {
            let quarter = h % 3 == 0;
            let (x0, y0) = polar(h as f32 / 12.0, if quarter { r - 4.5 } else { r - 2.5 });
            let (x1, y1) = polar(h as f32 / 12.0, r - 2.0);
            let c = if quarter { color::DIM } else { color::TRACK };
            g.line(x0, y0, x1, y1, if quarter { 1.6 } else { 1.0 }, c);
        }
        // Hands: each one includes the fraction of the smaller unit, so the
        // hour hand moves smoothly between hours instead of jumping.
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

/// The SDK contract: identity, refresh period and drawing.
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

/// Day of the year (1 to 366), shared with the globe for the Sun's
/// declination.
pub fn day_of_year(t: NaiveDate) -> u32 {
    t.ordinal()
}

// Unit tests, compiled only by `cargo test`.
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
