// SPDX-License-Identifier: GPL-3.0-or-later
//! Clock (digital or analogue) and calendar, after wmclock, wmtime, hvclock
//! and wmcalendar.
//!
//! ## Place in the whole
//!
//! This file groups two time-related dock-apps, each launched by its own
//! binary through [`crate::launch`]: [`Clock`] (`src/bin/waystep-clock.rs`)
//! and [`Date`] (`src/bin/waystep-date.rs`). Both receive the language
//! ([`Lang`]) at construction, for the names of days and months.
//!
//! The `waystep_dockapp` SDK calls `tick` at a regular interval; each
//! dock-app decides there whether a redraw is useful (new minute, new day),
//! which avoids redrawing an identical tile. As with the other dock-apps,
//! `draw_at` takes the instant as a parameter so that the tests can draw a
//! fixed date.
//!
//! ## Rust notions met here
//!
//! - Two types and their `impl DockApp` in the same module, separated by
//!   section comments.
//! - Closures (`polar`, `hand`) that capture local variables (the centre of
//!   the dial); `hand` receives the `Painter` as `&mut` at each call instead
//!   of capturing it, so that it stays usable elsewhere.
//! - An iterator transformed then collected (`(1..=n).map(…).collect()`) to
//!   build a `Vec`.
//! - Tuples `(u32, u32, u32)` as values comparable with `==` / `!=`.

use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Current instant, in local time (with no time zone attached).
fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

// --- Clock -----------------------------------------------------------------------

/// Time and date; a click switches between the digital display and the hands.
///
/// `analog` is public so that the binary and the tests can choose the
/// display; `shown_minute` remembers (day of the year, hour, minute) of the
/// last draw, so that `tick` knows whether the digital display has changed.
pub struct Clock {
    text: TextRenderer,
    lang: Lang,
    pub analog: bool,
    /// Minute shown at the last draw (the digital display only changes once
    /// a minute).
    shown_minute: Option<(u32, u32, u32)>,
}

/// Font sizes (pt) of the time and the date in the digital display.
const TIME_PT: f32 = 15.0;
const DATE_PT: f32 = 7.5;

impl Clock {
    /// Creates the clock; `analog` picks the initial display.
    pub fn new(analog: bool, lang: Lang) -> Self {
        Clock {
            text: TextRenderer::new(),
            lang,
            analog,
            shown_minute: None,
        }
    }

    /// Texts of the time and the date.
    ///
    /// Time on two digits (`{:02}` pads with a zero), abbreviated date in
    /// the form "JEU 5 NOV" in the clock's language.
    pub fn labels(&self, t: NaiveDateTime) -> (String, String) {
        (
            format!("{:02}:{:02}", t.hour(), t.minute()),
            format!(
                "{} {} {}",
                self.lang
                    .weekday_short(t.weekday().num_days_from_monday() as usize),
                t.day(),
                self.lang.month_short(t.month0() as usize)
            ),
        )
    }

    /// Draws the clock for instant `t`: text in the digital display, dial
    /// and hands otherwise. Remembers the drawn minute for `tick`.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        self.shown_minute = Some((t.ordinal(), t.hour(), t.minute()));
        let (time, date) = self.labels(t);
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        if !self.analog {
            g.text(
                &time,
                TIME_PT,
                true,
                color::INK,
                INNER.x,
                INNER.w,
                24.0,
                Align::Center,
            );
            g.text(
                &date,
                DATE_PT,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                44.0,
                Align::Center,
            );
            return;
        }

        // Dial: twelve tick marks, the quarters more pronounced. `polar`
        // converts a fraction of a turn (0 = noon, clockwise) and a radius
        // into coordinates: sine for x, negated cosine for y, because the
        // screen's y axis points down.
        let (cx, cy, r) = (32.0_f32, 32.0_f32, 24.0_f32);
        let polar = |turns: f32, radius: f32| {
            let a = turns * std::f32::consts::TAU;
            (cx + radius * a.sin(), cy - radius * a.cos())
        };
        for h in 0..12 {
            let quarter = h % 3 == 0;
            let (x0, y0) = polar(h as f32 / 12.0, if quarter { r - 4.0 } else { r - 2.0 });
            let (x1, y1) = polar(h as f32 / 12.0, r);
            let c = if quarter { color::DIM } else { MINOR_TICK };
            g.line(x0, y0, x1, y1, if quarter { 1.6 } else { 1.0 }, c);
        }
        // Hands: each hand moves continuously, the minute hand with the
        // seconds, the hour hand with the minutes.
        let seconds = t.second() as f32;
        let minutes = t.minute() as f32 + seconds / 60.0;
        let hours = (t.hour() % 12) as f32 + minutes / 60.0;
        let hand = |g: &mut Painter, turns: f32, length: f32, width: f32, c: Rgba| {
            let (x, y) = polar(turns, length);
            g.line(cx, cy, x, y, width, c);
        };
        hand(&mut g, hours / 12.0, 12.5, 2.6, color::DIM);
        hand(&mut g, minutes / 60.0, 19.0, 1.8, color::INK);
        hand(&mut g, seconds / 60.0, 21.0, 0.8, color::RED);
        g.disc(cx, cy, 1.8, color::RED);
    }
}

/// Contract with the SDK: `tick` every second, but redraw only at each new
/// minute in digital mode; the hands, on the other hand, move every second.
/// A click switches the display.
impl DockApp for Clock {
    fn app_id(&self) -> String {
        "waystep-clock".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        let t = now();
        self.analog || self.shown_minute != Some((t.ordinal(), t.hour(), t.minute()))
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.analog = !self.analog;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, now());
    }
}

// --- Calendar -------------------------------------------------------------------------

/// Tear-off calendar page; a click shows the month grid.
///
/// `month_view` chooses between the day page and the month grid; `shown`
/// remembers the drawn day, to redraw when the day changes.
pub struct Date {
    text: TextRenderer,
    lang: Lang,
    pub month_view: bool,
    shown: Option<NaiveDate>,
}

/// Sizes tried for the variable-length labels (day, month).
const LABEL_SIZES: [f32; 3] = [7.5, 6.5, 5.5];

/// Month grid: the whole width of the screen, seven columns, six rows.
const GRID_LEFT: f32 = 5.0;
const GRID_COL: f32 = 54.0 / 7.0;
const GRID_TOP: f32 = 19.5;
const GRID_ROW: f32 = 6.5;
const GRID_PT: f32 = 5.0;
/// Minor tick marks of the dial.
const MINOR_TICK: Rgba = Rgba::rgb(110, 118, 130);

const HEADER_RED: Rgba = Rgba::rgb(196, 58, 48);
const WHITE: Rgba = Rgba::rgb(255, 255, 255);

/// Number of days in the month of `date`.
///
/// Take the first day of the next month (in December, that of January of
/// the next year) and step back one day. `from_ymd_opt` and `pred_opt`
/// return `Option`s because a date can be invalid; `and_then` chains them,
/// and `map_or` gives 30 if one of them failed.
pub fn days_in_month(date: NaiveDate) -> u32 {
    let (y, m) = (date.year(), date.month());
    let next = if m == 12 {
        NaiveDate::from_ymd_opt(y + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(y, m + 1, 1)
    };
    next.and_then(|n| n.pred_opt()).map_or(30, |d| d.day())
}

/// Month grid: for each day, (row, column), Monday in column 0.
///
/// Day 1 is shifted by the number of days between Monday and its weekday;
/// each cell is then numbered continuously, row (`cell / 7`) and column
/// (`cell % 7`). A month can spread over 4 to 6 rows.
pub fn month_grid(date: NaiveDate) -> Vec<(u32, u32, u32)> {
    let first = date.with_day(1).unwrap_or(date);
    let offset = first.weekday().num_days_from_monday();
    (1..=days_in_month(date))
        .map(|day| {
            let cell = offset + day - 1;
            (day, cell / 7, cell % 7)
        })
        .collect()
}

impl Date {
    /// Creates the calendar in day-page view.
    pub fn new(lang: Lang) -> Self {
        Date {
            text: TextRenderer::new(),
            lang,
            month_view: false,
            shown: None,
        }
    }

    /// Draws the calendar for the day `today`, as a day page or as a month
    /// grid depending on `month_view`.
    ///
    /// The language is copied (`let lang = self.lang`) before creating the
    /// `Painter`: the painter borrows `self.text` mutably, and Rust then no
    /// longer allows access to `self` in the meantime. `Lang` being `Copy`,
    /// the copy is free.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, today: NaiveDate) {
        self.shown = Some(today);
        let lang = self.lang;
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let month0 = today.month0() as usize;

        if !self.month_view {
            // Day page: red banner with the weekday, day of the month, month.
            g.rect(INNER.x - 2.0, 5.0, INNER.w + 4.0, 12.0, HEADER_RED);
            let weekday = lang.weekday_long(today.weekday().num_days_from_monday() as usize);
            let size = g.fitting_size(weekday, &LABEL_SIZES, true, INNER.w);
            g.text(
                weekday,
                size,
                true,
                WHITE,
                INNER.x,
                INNER.w,
                11.0,
                Align::Center,
            );
            g.text(
                &today.day().to_string(),
                23.0,
                true,
                WHITE,
                INNER.x,
                INNER.w,
                33.0,
                Align::Center,
            );
            let month = lang.month_long(month0);
            let size = g.fitting_size(month, &LABEL_SIZES, false, INNER.w);
            g.text(
                month,
                size,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                52.0,
                Align::Center,
            );
            return;
        }

        // Month grid: header, weekday initials, then up to 6 weeks.
        let title = format!("{} {}", lang.month_short(month0), today.year());
        g.text(
            &title,
            6.5,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            9.0,
            Align::Center,
        );
        let (left, col_w) = (GRID_LEFT, GRID_COL);
        for (col, initial) in lang.weekday_initials().iter().enumerate() {
            let c = if col >= 5 { color::AMBER } else { color::DIM };
            g.text(
                initial,
                GRID_PT,
                false,
                c,
                left + col as f32 * col_w,
                col_w,
                16.0,
                Align::Center,
            );
        }
        // Days of the month: today on a red background, weekend in amber.
        let (top, row_h) = (GRID_TOP, GRID_ROW);
        for (day, row, col) in month_grid(today) {
            let (x, y) = (left + col as f32 * col_w, top + row as f32 * row_h);
            let is_today = day == today.day();
            if is_today {
                g.rect(x, y, col_w, row_h, HEADER_RED);
            }
            let c = if is_today {
                WHITE
            } else if col >= 5 {
                color::AMBER
            } else {
                color::DIM
            };
            g.text(
                &day.to_string(),
                GRID_PT,
                is_today,
                c,
                x,
                col_w,
                y + row_h / 2.0,
                Align::Center,
            );
        }
    }
}

/// Contract with the SDK: check every twenty seconds, redraw only when the
/// day changes. A click switches the view.
impl DockApp for Date {
    fn app_id(&self) -> String {
        "waystep-date".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(20))
    }

    fn tick(&mut self) -> bool {
        self.shown != Some(now().date())
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.month_view = !self.month_view;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, now().date());
    }
}

/// Tests: labels in two languages, room for the longest labels, direction
/// of the hands, redraw rhythm, month grids and calendar colours.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};
    use waystep_dockapp::widgets::INNER;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, s)
            .unwrap()
    }

    fn canvas(scale: f64) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        Pixmap::new(px, px).unwrap()
    }

    #[test]
    fn digital_labels_in_both_languages() {
        let t = at(2026, 11, 5, 9, 7, 0);
        assert_eq!(
            Clock::new(false, Lang::Fr).labels(t),
            ("09:07".to_owned(), "JEU 5 NOV".to_owned())
        );
        assert_eq!(Clock::new(false, Lang::En).labels(t).1, "THU 5 NOV");
    }

    /// Ensures that the longest labels (time, abbreviated date, full day
    /// and month names) fit in the screen width at every scale, if need be
    /// in one of the fallback sizes.
    #[test]
    fn longest_labels_fit_without_truncation() {
        let mut text = TextRenderer::new();
        for scale in SCALES {
            let w = INNER.w * scale as f32;
            assert_eq!(text.fit("23:59", TIME_PT * scale as f32, true, w), "23:59");
            for date in ["MER 25 NOV", "SAM 30 AOÛ", "WED 28 SEP"] {
                assert_eq!(
                    text.fit(date, DATE_PT * scale as f32, false, w),
                    date,
                    "{scale}"
                );
            }
            // Long labels: one of the planned sizes must fit.
            let fits_some = |text: &mut TextRenderer, s: &str, bold: bool| {
                LABEL_SIZES
                    .iter()
                    .any(|size| text.fit(s, size * scale as f32, bold, w) == s)
            };
            for long in ["MERCREDI", "VENDREDI", "WEDNESDAY"] {
                assert!(fits_some(&mut text, long, true), "{long} à {scale}");
            }
            for month in ["SEPTEMBRE", "DÉCEMBRE", "SEPTEMBER"] {
                assert!(fits_some(&mut text, month, false), "{month} à {scale}");
            }
        }
    }

    /// Checks the colour of pixels placed at the tip of each hand, and that
    /// nothing is drawn where no hand points.
    #[test]
    fn analog_hands_point_the_right_way() {
        let mut clock = Clock::new(true, Lang::Fr);
        let mut p = canvas(2.0);
        // 3:00:30: hour hand to the right, minute hand up, second hand down.
        clock.draw_at(&mut p, 2.0, at(2026, 11, 5, 3, 0, 30));
        let lit = |x: u32, y: u32| rgb(&p, x, y) != (24, 28, 34);
        assert!(lit(64 + 16, 64), "petite aiguille vers 3 h");
        assert!(lit(64, 64 - 30), "grande aiguille vers 12 h");
        assert!(lit(64, 64 + 36), "trotteuse vers 6 h");
        assert!(!lit(64 - 20, 64), "rien vers 9 h");
    }

    /// Ensures that `tick` does not ask for a redraw as long as the shown
    /// minute stays the same, and always does in hands mode.
    #[test]
    fn digital_clock_redraws_once_per_minute() {
        let mut clock = Clock::new(false, Lang::Fr);
        assert!(clock.tick(), "premier dessin");
        let mut p = canvas(1.0);
        clock.draw(&mut p, 1.0);
        // Right after a draw, the minute has not changed (unless we straddle
        // a minute change: a redraw is then tolerated).
        let t = now();
        if clock.shown_minute == Some((t.ordinal(), t.hour(), t.minute())) {
            assert!(!clock.tick());
        }
        clock.analog = true;
        assert!(clock.tick(), "les aiguilles bougent chaque seconde");
    }

    /// Month grids of 6 rows (November 2026) and of 4 rows (February 2027),
    /// and number of days, leap years included.
    #[test]
    fn month_grids() {
        // November 2026 starts on a Sunday: 6 rows.
        let nov = NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        let grid = month_grid(nov);
        assert_eq!(grid.len(), 30);
        assert_eq!(grid[0], (1, 0, 6));
        assert_eq!(grid[1], (2, 1, 0));
        assert_eq!(grid[29], (30, 5, 0));
        // February: 28 days, 29 in leap years.
        assert_eq!(
            days_in_month(NaiveDate::from_ymd_opt(2026, 2, 10).unwrap()),
            28
        );
        assert_eq!(
            days_in_month(NaiveDate::from_ymd_opt(2028, 2, 10).unwrap()),
            29
        );
        assert_eq!(
            days_in_month(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()),
            31
        );
        // February 2027 starts on a Monday: exactly 4 rows.
        let feb = month_grid(NaiveDate::from_ymd_opt(2027, 2, 1).unwrap());
        assert_eq!((feb[0], feb[27]), ((1, 0, 0), (28, 3, 6)));
    }

    #[test]
    fn date_views() {
        let mut date = Date::new(Lang::Fr);
        let day = NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        for scale in SCALES {
            let mut p = canvas(scale);
            date.draw_at(&mut p, scale, day);
            // Red banner of the weekday.
            let s = scale as f32;
            assert_eq!(rgb(&p, (8.0 * s) as u32, (7.0 * s) as u32), (196, 58, 48));
        }
        assert!(date.on_click(0.0, 0.0, 0x110));
        let mut p = canvas(2.0);
        date.draw_at(&mut p, 2.0, day);
        // 5 November 2026: row 1, column 3 (Thursday), highlighted in red.
        let (x, y) = (GRID_LEFT + 3.0 * GRID_COL + 0.6, GRID_TOP + GRID_ROW + 0.6);
        assert_eq!(rgb(&p, (x * 2.0) as u32, (y * 2.0) as u32), (196, 58, 48));
    }
}
