// SPDX-License-Identifier: GPL-3.0-or-later
//! World clocks, inspired by wmtz: up to four time zones, one per row.
//!
//! A zone is given as `--zone "Label=Area/City"` (a tzdata zone, daylight
//! saving time included), `--zone Area/City` (the label is then the city),
//! or `--zone "Label=9"` (a fixed offset in hours, which may be
//! fractional). Without `--zone`, the rows are UTC, New York, Tokyo and the
//! local time zone; `--city` replaces only that fourth row.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-tz.rs` passes its command-line arguments to
//! [`zones_from_args`] and calls [`crate::launch`] with a [`Tz`]. The
//! `waystep_dockapp` SDK handles the Wayland side, calls [`DockApp::tick`]
//! every 30 seconds and redraws only when `tick` returns `true`.
//!
//! The zones are read from the tzdata files of the system
//! (`/usr/share/zoneinfo`) by the `tz-rs` crate: the offset of each zone is
//! looked up for the current instant, so summer time comes and goes on its
//! own.
//!
//! ## Rust notions met here
//!
//! - `?` on `Option`: returns `None` early from the function when a step
//!   fails (`split_once`, `parse(...).ok()`).
//! - An `enum` whose variants carry data ([`Rule`]): a fixed offset or a
//!   whole time zone, handled by one `match`.
//! - Iterator chains (`iter().take(4).map(...).collect()`), evaluated
//!   lazily and gathered into a collection at the end.
//! - `as_deref()`: views an `Option<String>` as an `Option<&str>`, so it
//!   can be compared with a borrowed string without copying.

use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Rows shown at most.
const ROWS_MAX: usize = 4;

/// How a zone's offset from UTC is found.
#[derive(Debug, Clone)]
pub enum Rule {
    /// Always the same offset, in seconds.
    Fixed(i64),
    /// A tzdata zone (or a POSIX TZ string): the offset depends on the
    /// date, summer time included.
    Zone(tz::TimeZone),
}

/// A row of the clock: its label and its rule.
#[derive(Debug, Clone)]
pub struct Zone {
    pub label: String,
    pub rule: Rule,
}

impl Zone {
    /// Offset from UTC at `at`, in seconds (0 if the zone has no rule for
    /// that instant).
    pub fn offset_at(&self, at: DateTime<Utc>) -> i64 {
        match &self.rule {
            Rule::Fixed(secs) => *secs,
            Rule::Zone(zone) => zone
                .find_local_time_type(at.timestamp())
                .map_or(0, |t| t.ut_offset() as i64),
        }
    }

    /// Wall-clock time of the zone at `at`.
    pub fn local(&self, at: DateTime<Utc>) -> NaiveDateTime {
        shifted(at.naive_utc(), self.offset_at(at))
    }
}

/// Label of a tzdata zone: its last part, underscores as spaces
/// ("America/New_York" → "New York").
pub(crate) fn city_label(zone: &str) -> String {
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

/// A rule from its text: a number of hours (at most ±14, the widest real
/// offsets), otherwise a tzdata zone name or POSIX TZ string.
fn parse_rule(rule: &str) -> Option<Rule> {
    let rule = rule.trim();
    if let Ok(hours) = rule.parse::<f64>() {
        return (hours.abs() <= 14.0).then(|| Rule::Fixed((hours * 3600.0).round() as i64));
    }
    if rule.eq_ignore_ascii_case("UTC") {
        return Some(Rule::Fixed(0));
    }
    tz::TimeZone::from_posix_tz(rule).ok().map(Rule::Zone)
}

/// "Tokyo=Asia/Tokyo", "Kolkata=5.5", "Europe/Paris": label and rule.
/// Rejects an empty label, an unknown zone and offsets beyond ±14 h.
pub fn parse_zone(s: &str) -> Option<Zone> {
    let (label, rule) = match s.split_once('=') {
        Some((label, rule)) => (label.trim().to_owned(), rule),
        None => (city_label(s.trim()), s),
    };
    if label.is_empty() {
        return None;
    }
    Some(Zone {
        label,
        rule: parse_rule(rule)?,
    })
}

/// The local time zone as a row, labelled with its city ("Noumea" for
/// Pacific/Noumea); `None` if it is unknown.
fn local_zone() -> Option<Zone> {
    parse_zone(&crate::globe::local_zone()?)
}

/// Default rows: UTC, New York, Tokyo, then the local time zone.
pub fn default_zones() -> Vec<Zone> {
    let mut zones: Vec<Zone> = ["UTC=UTC", "New York=America/New_York", "Tokyo=Asia/Tokyo"]
        .iter()
        .filter_map(|z| parse_zone(z))
        .collect();
    zones.extend(local_zone());
    zones
}

/// Rows from the arguments: the (repeatable) `--zone` options replace the
/// default rows; `--city` replaces only the fourth one. Invalid values are
/// skipped.
pub fn zones_from_args(args: &[String]) -> Vec<Zone> {
    zones_with(args, default_zones)
}

/// [`zones_from_args`] with the default rows supplied (tests).
fn zones_with(args: &[String], defaults: impl FnOnce() -> Vec<Zone>) -> Vec<Zone> {
    let value_of = |key: &str| -> Vec<Zone> {
        args.iter()
            .enumerate()
            .filter(|(_, a)| *a == key)
            .filter_map(|(i, _)| args.get(i + 1).and_then(|z| parse_zone(z)))
            .collect()
    };
    let mut zones = value_of("--zone");
    if zones.is_empty() {
        zones = defaults();
    }
    if let Some(city) = value_of("--city").pop() {
        zones.truncate(ROWS_MAX - 1);
        zones.push(city);
    }
    zones.truncate(ROWS_MAX);
    zones
}

/// Wall-clock time from a UTC time and an offset in seconds.
pub fn shifted(now: NaiveDateTime, offset_secs: i64) -> NaiveDateTime {
    now + TimeDelta::seconds(offset_secs)
}

/// Time color.
const INK: Rgba = Rgba::rgb(130, 220, 255);

/// Displays the time in up to four time zones.
pub struct Tz {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Rows, at most four.
    zones: Vec<Zone>,
    /// Times shown at the last tick, joined in one string, to detect
    /// a change of minute.
    shown: Option<String>,
}

impl Tz {
    /// Clock for the given zones.
    pub fn new(zones: Vec<Zone>) -> Self {
        Tz {
            text: TextRenderer::new(),
            zones,
            shown: None,
        }
    }

    /// Draw at a given instant (for tests and the gallery).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, now: DateTime<Utc>) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // The 50 pt of usable height is shared evenly between the rows;
        // each row has the name on the left and the time on the right.
        let rows = self.zones.len().clamp(1, ROWS_MAX);
        let step = 50.0 / rows as f32;
        for (i, zone) in self.zones.iter().take(ROWS_MAX).enumerate() {
            let local = zone.local(now);
            let y = 9.0 + step * i as f32 + step / 2.0;
            // Long names ("New York") are written smaller rather than cut.
            let size = g.fitting_size(&zone.label, &[6.5, 6.0, 5.5, 5.0], false, 26.0);
            g.text(
                &zone.label,
                size,
                false,
                color::DIM,
                INNER.x,
                26.0,
                y,
                Align::Left,
            );
            g.text(
                &local.format("%H:%M").to_string(),
                9.0,
                true,
                INK,
                INNER.x + 26.0,
                INNER.w - 26.0,
                y,
                Align::Right,
            );
        }
    }
}

/// The SDK contract: identity, 30-second period, change detection,
/// drawing.
impl DockApp for Tz {
    fn app_id(&self) -> String {
        "waystep-tz".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(30))
    }

    /// Recomputes the shown times and reports whether any changed, so the
    /// tile is redrawn once a minute rather than every 30 s.
    fn tick(&mut self) -> bool {
        let now = Utc::now();
        let shown = self
            .zones
            .iter()
            .take(ROWS_MAX)
            .map(|z| z.local(now).format("%H:%M").to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let changed = self.shown.as_deref() != Some(shown.as_str());
        self.shown = Some(shown);
        changed
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, Utc::now());
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::SCALES;
    use chrono::NaiveDate;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
            .and_utc()
    }

    fn labels(zones: &[Zone]) -> Vec<&str> {
        zones.iter().map(|z| z.label.as_str()).collect()
    }

    #[test]
    fn zones_are_parsed() {
        let tokyo = parse_zone("Tokyo=9").unwrap();
        assert_eq!(tokyo.label, "Tokyo");
        assert_eq!(tokyo.offset_at(utc(2026, 1, 1, 0, 0)), 9 * 3600);
        let kolkata = parse_zone("Kolkata = 5.5").unwrap();
        assert_eq!(kolkata.offset_at(utc(2026, 1, 1, 0, 0)), 19_800);
        assert!(parse_zone("=3").is_none());
        assert!(parse_zone("Tokyo=").is_none());
        assert!(parse_zone("Tokyo=15").is_none());
        assert!(parse_zone("Nowhere=Atlantis/Lost_City").is_none());
    }

    #[test]
    fn summer_time_is_followed() {
        // New York's rule as a POSIX TZ string (the same rule as tzdata's
        // America/New_York, without needing the files): UTC−5 in winter,
        // UTC−4 in summer.
        let ny = parse_zone("New York=EST5EDT,M3.2.0,M11.1.0").unwrap();
        let winter = utc(2026, 12, 25, 0, 12);
        let summer = utc(2026, 7, 14, 12, 0);
        assert_eq!(ny.local(winter).format("%H:%M").to_string(), "19:12");
        assert_eq!(ny.local(summer).format("%H:%M").to_string(), "08:00");
    }

    #[test]
    fn a_zone_name_gives_the_city_label() {
        assert_eq!(city_label("America/New_York"), "New York");
        assert_eq!(city_label("America/Argentina/Buenos_Aires"), "Buenos Aires");
        assert_eq!(city_label("UTC"), "UTC");
    }

    #[test]
    fn arguments_choose_the_rows() {
        let defaults = || {
            ["UTC=0", "A=1", "B=2", "Here=11"]
                .iter()
                .filter_map(|z| parse_zone(z))
                .collect::<Vec<_>>()
        };
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            labels(&zones_with(&[], defaults)),
            ["UTC", "A", "B", "Here"]
        );
        // --zone replaces the list.
        let zones = zones_with(
            &args(&["--zone", "Paris=1", "--zone", "Sydney=11"]),
            defaults,
        );
        assert_eq!(labels(&zones), ["Paris", "Sydney"]);
        // --city replaces only the fourth row.
        let zones = zones_with(&args(&["--city", "Lima=-5"]), defaults);
        assert_eq!(labels(&zones), ["UTC", "A", "B", "Lima"]);
        // Invalid values are skipped.
        assert_eq!(
            labels(&zones_with(&args(&["--zone", "bogus"]), defaults)).len(),
            4
        );
    }

    #[test]
    fn offsets_wrap_around_midnight() {
        let now = NaiveDate::from_ymd_opt(2026, 11, 13)
            .unwrap()
            .and_hms_opt(23, 0, 0)
            .unwrap();
        assert_eq!(shifted(now, 9 * 3600).format("%H:%M").to_string(), "08:00");
        assert_eq!(shifted(now, -5 * 3600).format("%H:%M").to_string(), "18:00");
        assert_eq!(shifted(now, 0), now);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = Tz::new(default_zones());
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, utc(2026, 11, 13, 10, 8));
        }
    }
}
