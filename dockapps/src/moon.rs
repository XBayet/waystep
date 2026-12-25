// SPDX-License-Identifier: GPL-3.0-or-later
//! Phase of the Moon, after wmMoonClock. The computation is astronomical
//! (mean synodic cycle since the reference new moon of 6 January 2000); a
//! click switches between the illumination and the age of the lunation.
//!
//! ## The computation, in simple terms
//!
//! The Moon goes back to the same phase at an almost regular interval: the
//! synodic month, about 29.53 days (from new moon to new moon). So it is
//! enough to know one precisely dated new moon and count the time elapsed
//! since: the remainder of the division by the cycle length gives the "age"
//! of the Moon in the current lunation (0 = new moon, about 14.8 = full
//! moon).
//!
//! To count days without worrying about months and leap years, we go
//! through the Julian day: a continuous day counter (with decimals for the
//! time of day) used by astronomers.
//!
//! The lit part of the disc follows from the position in the cycle: none at
//! the start, all of it at mid-cycle, none again at the end, along a cosine
//! curve. This is an average: since the real orbit is not a perfect circle,
//! true phases can drift a few hours from this calendar, which stays
//! invisible on a 64 pt tile.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-moon.rs` launches a [`MoonApp`] through
//! [`crate::launch`]. [`phase`] is a pure function (tested on dates of known
//! phases); `draw_moon`, called by `draw_at` and by the tests, is
//! `pub(crate)`: visible within the crate, outside the public interface.
//!
//! ## Rust notions met here
//!
//! - `const` constants with `_` separators in numbers (readability only).
//! - `pub(crate)` visibility: accessible throughout this crate, invisible
//!   outside it.
//! - Several `impl MoonApp` blocks: Rust lets a type's methods be spread
//!   over several blocks, here on either side of the `impl DockApp`.

use std::time::Duration;

use chrono::NaiveDateTime;
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba,
};

/// Mean length of the lunar cycle, in days.
const SYNODIC: f64 = 29.530_588_853;
/// Julian day of the reference new moon: 6 January 2000, 18:14 UTC.
const NEW_MOON_JD: f64 = 2_451_550.1;

/// Julian day of an instant given in UTC.
///
/// The Julian day counts the days since 1 January 4713 BC at noon. We start
/// from the number of seconds since the Unix epoch (1 January 1970, 00:00
/// UTC), converted to days, and add the Julian day of that epoch.
fn julian_day(t: NaiveDateTime) -> f64 {
    t.and_utc().timestamp() as f64 / 86_400.0 + 2_440_587.5
}

/// Lunar phase: age (days), fraction of the cycle and illuminated fraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phase {
    pub age: f64,
    pub fraction: f64,
    pub illuminated: f64,
}

/// Computes the phase at instant `t`.
///
/// Steps: time elapsed since the reference new moon, reduced to a single
/// cycle (the remainder `%` can be negative for a date before 2000, hence
/// the correction); position in the cycle between 0 and 1; lit part along
/// the cosine curve described at the top of the file.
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

/// Colours of the sky and of the lunar surface.
const SKY: Rgba = Rgba::rgb(10, 12, 22);
const LIGHT: Rgba = Rgba::rgb(222, 222, 210);
const CRATER: Rgba = Rgba::rgb(150, 150, 140);

/// Shows the phase of the Moon; a click switches the information shown.
///
/// `shown_illumination` picks the label under the Moon: illuminated
/// percentage (`true`, initial value) or age in days.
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

    /// Draws the moon of the given phase in an area already painted as a
    /// screen.
    ///
    /// Principle: start from a disc of dark sky, then paint the lit part as
    /// a single polygon. It first follows the edge of the disc over one half
    /// (right while waxing, left while waning, as seen from the northern
    /// hemisphere), then comes back along the terminator, the day/night
    /// boundary. Seen from Earth, that boundary is a half-ellipse whose
    /// width varies with the phase: merged with the edge at new moon
    /// (nothing lit), straight at the quarter (half lit), then bulging the
    /// other way until it meets the opposite edge at full moon. `Painter` is
    /// passed by `&mut`: the function draws without taking ownership of it.
    pub(crate) fn draw_moon(g: &mut Painter, phase: Phase) {
        let (cx, cy, r) = (32.0, 24.0, 17.0);
        g.disc(cx, cy, r, SKY);
        // Lit face: half-disc on the lit side, bounded by the terminator
        // (half-ellipse of half-width r·cos(2π·fraction), negative in the
        // gibbous phase).
        let lit_right = phase.fraction < 0.5;
        let side = if lit_right { 1.0 } else { -1.0 };
        let k = (2.0 * std::f64::consts::PI * phase.fraction).cos() as f32;
        // Step 1: half-circle of the lit edge, top to bottom, in 17 points.
        let mut points: Vec<(f32, f32)> = Vec::with_capacity(34);
        for i in 0..=16 {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 16.0;
            let (sy, cyr) = (a.sin(), a.cos());
            points.push((cx + side * r * cyr, cy + r * sy));
        }
        // Step 2: back from bottom to top along the terminator; it is the
        // same half-circle squashed horizontally by `k`.
        for i in 0..=16 {
            let a = std::f32::consts::FRAC_PI_2 - std::f32::consts::PI * i as f32 / 16.0;
            let (sy, cyr) = (a.sin(), a.cos());
            points.push((cx + side * k * r * cyr, cy + r * sy));
        }
        g.polygon(&points, LIGHT);
        // Craters, subtle on the lit part.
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

/// Default value (`Default` trait): same as [`MoonApp::new`].
impl Default for MoonApp {
    fn default() -> Self {
        Self::new()
    }
}

/// Contract with the SDK: hourly redraw (`tick` always returns `true`),
/// label toggle on click. The instant is read at each draw.
impl DockApp for MoonApp {
    fn app_id(&self) -> String {
        "waystep-moon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(3600))
    }

    fn tick(&mut self) -> bool {
        // The phase only changes visibly after hours; an hourly redraw is
        // enough.
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.shown_illumination = !self.shown_illumination;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // UTC: local time read as UTC would shift the phase by the offset
        // (11 hours in Nouméa, a third of a day).
        let now = chrono::Utc::now().naive_utc();
        self.draw_at(canvas, scale, now);
    }
}

impl MoonApp {
    /// Draws at a given instant (tests, gallery).
    ///
    /// The label is prepared before creating the `Painter`, because the
    /// painter borrows `self.text` mutably until the end of the function:
    /// `text_day_unit` (which borrows `self`) could no longer be called
    /// afterwards.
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

    /// Abbreviation of "day" for the lunar age ("j", "d").
    fn text_day_unit(&self) -> &'static str {
        crate::i18n::Lang::from_env().days_short()
    }
}

/// Tests: phases computed at dates of known phases, bounds and periodicity,
/// colours drawn for the notable phases, label toggle.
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

    /// The reference dates (November 2024) are real phases; the tolerances
    /// absorb the gap between the mean cycle and the true cycle.
    #[test]
    fn known_phases() {
        // New moon: 1 November 2024, 12:47 UTC.
        let p = phase(at(2024, 11, 1, 12, 47));
        assert!(p.illuminated < 0.03, "{:?}", p);
        // Full moon: 15 November 2024, 21:28 UTC.
        let p = phase(at(2024, 11, 15, 21, 28));
        assert!(p.illuminated > 0.97, "{:?}", p);
        // First quarter: 9 November 2024, 05:56 UTC.
        let p = phase(at(2024, 11, 9, 5, 56));
        assert!((p.illuminated - 0.5).abs() < 0.06, "{:?}", p);
        assert!((p.fraction - 0.25).abs() < 0.03, "{:?}", p);
    }

    /// Ensures that the age stays within a single cycle and that the
    /// fractions stay between 0 and 1.
    #[test]
    fn phase_is_periodic_and_bounded() {
        let a = phase(at(2026, 11, 5, 12, 0));
        let b = phase(at(2026, 12, 5, 12, 0));
        assert!(b.age < a.age + SYNODIC && b.age > a.age - SYNODIC);
        assert!((0.0..=1.0).contains(&a.fraction));
        assert!((0.0..=1.0).contains(&a.illuminated));
    }

    /// Draws only the Moon for a phase given by its position in the cycle,
    /// without going through a date.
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

    /// Checks the centre of the disc at full and new moon, and both halves
    /// at the first quarter, at the three scales.
    #[test]
    fn full_moon_is_lit_and_new_moon_is_dark() {
        for scale in SCALES {
            let s = scale as f32;
            let full = moon_pixmap(0.5, scale);
            assert_eq!(
                rgb(&full, (32.0 * s) as u32, (24.0 * s) as u32),
                rgb_of(LIGHT),
                "full moon, scale {scale}"
            );
            let new = moon_pixmap(0.0, scale);
            assert_eq!(
                rgb(&new, (32.0 * s) as u32, (24.0 * s) as u32),
                rgb_of(SKY),
                "new moon, scale {scale}"
            );
            // First quarter: right half lit, left half dark.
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
