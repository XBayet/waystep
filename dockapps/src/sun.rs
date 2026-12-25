// SPDX-License-Identifier: GPL-3.0-or-later
//! Sun: sunrise and sunset, after wmsun. Simplified astronomical computation
//! (equation of time + declination, refraction of -0.833°), position on a
//! day arc. Default location: the reference city of the local time zone
//! (from tzdata), or Paris if it is unknown.
//!
//! ## The computation, in simple terms
//!
//! The Sun rises and sets symmetrically around its highest point in the
//! sky, solar noon (or "transit"). The computation therefore looks for two
//! things: the time of that solar noon, then half the length of the day,
//! which is subtracted and added.
//!
//! 1. **Solar noon.** At longitude 0, it falls around 12:00 UTC; each degree
//!    of longitude eastwards brings it 4 minutes earlier. It also drifts by
//!    up to a quarter of an hour over the year: this is the equation of
//!    time. It comes from two effects: the Earth moves faster on its orbit
//!    when it is close to the Sun (the orbit is an ellipse), and its axis is
//!    tilted. To evaluate it, we place the Earth on its orbit on that day
//!    (mean anomaly, then the ellipse correction called the "equation of the
//!    centre", then the Sun's longitude in the sky).
//! 2. **Height of the Sun over the seasons.** From the Sun's longitude we
//!    get its declination: its height above or below the celestial equator,
//!    between about -23.4° (northern winter) and +23.4° (northern summer),
//!    because of the tilt of the Earth's axis.
//! 3. **Half the length of the day.** Knowing the latitude of the place and
//!    the declination, we compute by what angle the Earth must turn between
//!    solar noon and the moment the Sun goes below the horizon (the "hour
//!    angle"). The horizon used is 0.833° below the geometric horizon: the
//!    atmosphere bends light (refraction) and sunrise is counted when the
//!    upper edge of the disc appears, not its centre. If no angle fits, the
//!    Sun does not set or does not rise that day (polar day or night).
//!
//! The whole thing follows the simplified method of NOAA (the US National
//! Oceanic and Atmospheric Administration), accurate to a minute or two.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-sun.rs` reads the location with
//! [`place_from_args`], then launches a [`SunApp`] through
//! [`crate::launch`]. The computation ([`rise_set`]) is a pure function,
//! tested on known dates; the drawing takes the instant as a parameter
//! (`draw_at`).
//!
//! ## Rust notions met here
//!
//! - Closures (`|p| …`) stored in local variables and called several times;
//!   one of them takes the `Painter` as a `&mut` parameter instead of
//!   capturing it, so that it stays usable between two calls.
//! - `rem_euclid`: a division remainder that is always positive (unlike
//!   `%`), handy to bring an angle back between 0 and 360°.
//! - Ranges `a..=b` and their `contains` method.

use std::time::Duration;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Geographic position (degrees; north and east positive).
///
/// Without `--lat` and `--lon`, [`Place::local`] is used; `Default` (Paris)
/// is the last resort.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
}

impl Default for Place {
    fn default() -> Self {
        Place {
            lat: 48.8566,
            lon: 2.3522,
        }
    }
}

impl Place {
    /// The place of the local time zone (its reference city in tzdata,
    /// such as Nouméa for Pacific/Noumea), Paris if it is unknown: sunrise
    /// and sunset are shown in local time, so they must be computed where
    /// that time is kept.
    pub fn local() -> Self {
        crate::globe::local_zone_coords().map_or_else(Place::default, |(lat, lon)| Place {
            lat: lat as f64,
            lon: lon as f64,
        })
    }
}

/// Sunrise and sunset of a day (UTC time), `None` at polar latitudes.
///
/// `date` is the calendar day being computed; `None` signals a day without
/// sunrise or sunset. The steps follow those described at the top of the
/// file; all angles are in radians once multiplied by `RAD`.
pub fn rise_set(date: NaiveDate, place: Place) -> Option<(NaiveTime, NaiveTime)> {
    const RAD: f64 = std::f64::consts::PI / 180.0;
    // Julian day of local noon, then the equation of time (simplified NOAA).
    let n = date.num_days_from_ce() as f64 - 730_120.0;
    let j_star = n + 0.0008 - place.lon / 360.0;
    // Position of the Earth on its orbit: mean anomaly `m` (where it would
    // be on a circular orbit), then the ellipse correction `c`, then the
    // Sun's longitude in the sky `lambda`.
    let m = (357.5291 + 0.985_600_28 * j_star).rem_euclid(360.0) * RAD;
    let c = 1.9148 * m.sin() + 0.020 * (2.0 * m).sin() + 0.0003 * (3.0 * m).sin();
    let lambda = (m / RAD + c + 180.0 + 102.9372).rem_euclid(360.0) * RAD;
    // Solar noon as a Julian day: mean noon corrected by the equation of
    // time. Then the Sun's declination, from the tilt of the axis (23.44°).
    let j_transit = 2_451_545.0 + j_star + 0.0053 * m.sin() - 0.0069 * (2.0 * lambda).sin();
    let decl = (lambda.sin() * 23.4397_f64.to_radians().sin()).asin();
    // Hour angle of sunset, as a cosine: outside [-1, 1], the Sun stays
    // above (or below) the horizon all day.
    let omega = ((-0.833_f64).to_radians().sin() - place.lat.to_radians().sin() * decl.sin())
        / (place.lat.to_radians().cos() * decl.cos());
    if !(-1.0..=1.0).contains(&omega) {
        return None;
    }
    // Hour angle converted to a fraction of a day (360° = 1 day),
    // subtracted from and added to solar noon.
    let omega = omega.acos() / RAD / 360.0;
    Some((jd_time(j_transit - omega), jd_time(j_transit + omega)))
}

/// Sunrise and sunset in local time (seconds since midnight), from a UTC
/// offset in seconds — display and comparison with "now" happen in the
/// machine's time zone, otherwise in Nouméa the tile would stay in night
/// mode.
pub fn local_rise_set_secs(
    date: NaiveDate,
    place: Place,
    utc_offset_secs: i64,
) -> Option<(i64, i64)> {
    let (rise, set) = rise_set(date, place)?;
    Some((
        (rise.num_seconds_from_midnight() as i64 + utc_offset_secs).rem_euclid(86_400),
        (set.num_seconds_from_midnight() as i64 + utc_offset_secs).rem_euclid(86_400),
    ))
}

/// True if the Sun is up at `now` (seconds since midnight, local time), the
/// day running from `r` (sunrise) to `s` (sunset).
///
/// Degenerate case: if `r > s` — system time offset inconsistent with the
/// configured longitude, or midnight sun — the day interval crosses
/// midnight: the Sun is up from `r` until `s` (past midnight), so day =
/// outside the night interval.
fn is_day(now: f64, r: f64, s: f64) -> bool {
    if r <= s {
        (r..=s).contains(&now)
    } else {
        now >= r || now <= s
    }
}

/// UTC time (fractional part) of a Julian day.
///
/// Julian days start at noon, hence the half-day shift before keeping the
/// decimal part. `unwrap_or` gives midnight rather than a panic if the
/// conversion failed.
fn jd_time(jd: f64) -> NaiveTime {
    let frac = (jd + 0.5).rem_euclid(1.0);
    let secs = (frac * 86_400.0).round() as u32;
    NaiveTime::from_num_seconds_from_midnight_opt(secs % 86_400, 0).unwrap_or(NaiveTime::MIN)
}

/// Colours of the day and night sky.
const SKY: Rgba = Rgba::rgb(52, 74, 110);
const NIGHT: Rgba = Rgba::rgb(14, 16, 28);
const SUN: Rgba = Rgba::rgb(255, 200, 80);
const HORIZON: Rgba = Rgba::rgb(120, 130, 120);

/// Sunrise/sunset of the day and position of the sun on its arc.
///
/// The location is fixed at launch; everything else is recomputed at each
/// draw.
pub struct SunApp {
    text: TextRenderer,
    place: Place,
}

impl SunApp {
    /// Creates the dock-app for the location `place`.
    pub fn new(place: Place) -> Self {
        SunApp {
            text: TextRenderer::new(),
            place,
        }
    }

    /// Draws at a given instant (tests, gallery).
    ///
    /// Layout: sky background (day or night), arc of the Sun's course,
    /// horizon line, Sun disc placed on the arc in proportion to the time
    /// elapsed between sunrise and sunset, sunrise and sunset times at the
    /// bottom. The times from [`rise_set`] are in UTC, whereas `t` comes
    /// from the local clock in [`DockApp::draw`]; they are converted to
    /// local time through [`local_rise_set_secs`].
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let rise_set = rise_set(t.date(), self.place);
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let now = t.time().num_seconds_from_midnight() as f64;

        // Step 1: geometry. `arc_y` gives the height of the arc for a
        // position `p` between 0 (sunrise) and 1 (sunset), along a half sine.
        let (x0, x1) = (INNER.x + 2.0, INNER.x + INNER.w - 2.0);
        // Arc between the horizon and the top of the screen; times below.
        let horizon = 43.0;
        let top = 13.0;
        let arc_y = |p: f32| horizon - (horizon - top) * (std::f32::consts::PI * p).sin();
        // Theoretical arc of the day (sunrise on the left, sunset on the right).
        let arc = |g: &mut Painter, c: Rgba| {
            let n = 12;
            for i in 0..n {
                let a = i as f32 / n as f32;
                let b = (i + 1) as f32 / n as f32;
                g.line(
                    x0 + (x1 - x0) * a,
                    arc_y(a),
                    x0 + (x1 - x0) * b,
                    arc_y(b),
                    1.0,
                    c,
                );
            }
        };

        // Step 2: draw depending on whether there is a sunrise and a sunset
        // that day.
        match rise_set {
            Some(_) => {
                let offset = chrono::Local::now().offset().local_minus_utc() as i64;
                let (lr, ls) = local_rise_set_secs(t.date(), self.place, offset).unwrap_or((0, 0));
                let (r, s) = (lr as f64, ls as f64);
                // Day: the Sun is up at this time.
                let day = is_day(now, r, s);
                g.rect(
                    INNER.x,
                    INNER.y,
                    INNER.w,
                    INNER.h,
                    if day { SKY } else { NIGHT },
                );
                arc(&mut g, if day { HORIZON } else { color::TRACK });
                // Horizon line.
                g.line(INNER.x, horizon, INNER.x + INNER.w, horizon, 1.0, HORIZON);
                // Sun on its arc (below the horizon at night, in the dip).
                // Position on the arc: starts at sunrise, ends at sunset.
                // `rem_euclid` handles a day straddling midnight (see
                // [`is_day`]); `max(1.0)` avoids a division by zero.
                let p = if day {
                    let elapsed = (now - r).rem_euclid(86_400.0);
                    let length = (s - r).rem_euclid(86_400.0).max(1.0);
                    (elapsed / length).clamp(0.0, 1.0)
                } else {
                    -0.35
                };
                let sun_y = arc_y(p as f32) - 3.0;
                g.disc(
                    x0 + (x1 - x0) * p as f32,
                    sun_y,
                    5.0,
                    if day { SUN } else { color::DIM },
                );
                // Sunrise and sunset times.
                let labels = if day { color::INK } else { color::DIM };
                let hhmm = |secs: f64| {
                    format!(
                        "{:02}:{:02}",
                        (secs / 3600.0) as u32,
                        ((secs % 3600.0) / 60.0) as u32
                    )
                };
                g.text(
                    &format!("↑{}", hhmm(r)),
                    6.0,
                    true,
                    labels,
                    INNER.x,
                    INNER.w,
                    51.0,
                    waystep_dockapp::Align::Left,
                );
                g.text(
                    &format!("↓{}", hhmm(s)),
                    6.0,
                    true,
                    labels,
                    INNER.x,
                    INNER.w,
                    51.0,
                    waystep_dockapp::Align::Right,
                );
            }
            None => {
                // Polar night or day: no arc, just a sun symbol.
                g.rect(INNER.x, INNER.y, INNER.w, INNER.h, NIGHT);
                g.text(
                    "☀",
                    16.0,
                    false,
                    SUN,
                    INNER.x,
                    INNER.w,
                    30.0,
                    waystep_dockapp::Align::Center,
                );
            }
        }
    }
}

/// Contract with the SDK: redraw every minute, so that the Sun moves along
/// its arc. No reaction to clicks (the trait's default behaviour).
impl DockApp for SunApp {
    fn app_id(&self) -> String {
        "waystep-sun".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let now = chrono::Local::now().naive_local();
        self.draw_at(canvas, scale, now);
    }
}

/// Location from the arguments `--lat <v> --lon <v>`.
///
/// `value` is a closure that captures `args`: it looks for the option,
/// takes the next argument and tries to read it as a number. A missing or
/// unreadable value takes the one of `fallback` (normally
/// [`Place::local`]); the bounds avoid the exact poles, where the
/// computation no longer makes sense.
pub fn place_from_args(args: &[String], fallback: Place) -> Place {
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse::<f64>().ok())
    };
    Place {
        lat: value("--lat").unwrap_or(fallback.lat).clamp(-89.9, 89.9),
        lon: value("--lon").unwrap_or(fallback.lon).clamp(-180.0, 180.0),
    }
}

/// Tests: sunrise and sunset in Paris at the equinox and the solstice,
/// polar night, argument parsing.
#[cfg(test)]
mod tests {
    use super::*;

    fn paris() -> Place {
        Place::default()
    }

    #[test]
    fn equinox_at_paris() {
        // Equinox of 20 March 2026: sunrise ≈ 05:55 UTC, sunset ≈ 18:05 UTC.
        let (rise, set) = rise_set(NaiveDate::from_ymd_opt(2026, 3, 20).unwrap(), paris()).unwrap();
        let r = rise.num_seconds_from_midnight() as f64 / 3600.0;
        let s = set.num_seconds_from_midnight() as f64 / 3600.0;
        assert!((r - 5.9).abs() < 0.3, "sunrise {r} h");
        assert!((s - 18.1).abs() < 0.3, "sunset {s} h");
    }

    /// Normal day (sunrise < sunset) and day straddling midnight (`r > s`,
    /// time offset inconsistent with the longitude): in that case the night
    /// is the middle interval, not the day.
    #[test]
    fn is_day_handles_midnight_crossing() {
        // Sunrise 07:00, sunset 18:00: day in between, night around it.
        assert!(is_day(7.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        assert!(is_day(12.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        assert!(!is_day(3.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        assert!(!is_day(23.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        // Sunset 00:30, sunrise 23:00: day from 23:00 to 00:30 (via midnight).
        let r = 23.0 * 3600.0;
        let s = 0.5 * 3600.0;
        assert!(is_day(r, r, s), "at sunrise");
        assert!(is_day(0.0, r, s), "midnight");
        assert!(is_day(s, r, s), "at sunset");
        assert!(
            !is_day(12.0 * 3600.0, r, s),
            "broad daylight at night in the middle"
        );
    }

    /// In Nouméa (UTC+11), local morning falls in full daylight.
    #[test]
    fn noumea_is_in_daylight_at_local_morning() {
        // In Nouméa (UTC+11), sunrise is around 19:00 UTC: compared with
        // local time without conversion, the morning used to fall in "night".
        let noumea = Place {
            lat: -22.27,
            lon: 166.44,
        };
        let (rise, set) = local_rise_set_secs(
            NaiveDate::from_ymd_opt(2026, 3, 20).unwrap(),
            noumea,
            11 * 3600,
        )
        .unwrap();
        assert!(
            set > rise,
            "sunrise {rise} s before sunset {set} s in local time"
        );
        assert!((rise..=set).contains(&(10 * 3600)), "10 h local time: day");
        assert!(
            !(rise..=set).contains(&(23 * 3600)),
            "23 h local time: night"
        );
    }

    #[test]
    fn solstice_is_long_at_paris() {
        let (rise, set) = rise_set(NaiveDate::from_ymd_opt(2026, 6, 21).unwrap(), paris()).unwrap();
        let len = set.num_seconds_from_midnight() as f64 - rise.num_seconds_from_midnight() as f64;
        assert!(len > 15.5 * 3600.0 && len < 16.5 * 3600.0, "{len} s");
    }

    #[test]
    fn polar_night_has_no_sun() {
        let tromso = Place {
            lat: 69.65,
            lon: 18.96,
        };
        // Winter solstice in Tromsø: the noon sun stays below the horizon.
        assert_eq!(
            rise_set(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), tromso),
            None
        );
    }

    #[test]
    fn arguments_are_read() {
        let args: Vec<String> = ["--lat", "41.9", "--lon", "12.5"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            place_from_args(&args, Place::default()),
            Place {
                lat: 41.9,
                lon: 12.5
            }
        );
        // Without arguments: the fallback place, here Nouméa's.
        let noumea = Place {
            lat: -22.2667,
            lon: 166.45,
        };
        assert_eq!(place_from_args(&[], noumea), noumea);
        // One coordinate given: the other comes from the fallback.
        let lat_only: Vec<String> = vec!["--lat".into(), "10".into()];
        assert_eq!(
            place_from_args(&lat_only, noumea),
            Place {
                lat: 10.0,
                lon: 166.45
            }
        );
    }
}
