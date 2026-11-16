// SPDX-License-Identifier: GPL-3.0-or-later
//! World clocks, inspired by wmtz: several fixed-offset time zones. A
//! `--zone "Tokyo=9"` argument adds a zone (offset in hours, which may be
//! fractional); without arguments, three default zones are used.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-tz.rs` passes its command-line arguments to
//! [`zones_from_args`] and calls [`crate::launch`] with a [`Tz`]. The
//! `waystep_dockapp` SDK handles the Wayland side, calls [`DockApp::tick`]
//! every 30 seconds and redraws only when `tick` returns `true`.
//!
//! Offsets are fixed: there is no time-zone database, so daylight saving
//! time is not followed (New York is always UTC−5). That keeps the app
//! free of a tz dependency, at the cost of being wrong half of the year for
//! zones with DST.
//!
//! ## Rust notions met here
//!
//! - `?` on `Option`: returns `None` early from the function when a step
//!   fails (`split_once`, `parse(...).ok()`).
//! - `bool::then(|| …)`: turns a condition into `Some(value)` or `None`.
//! - Iterator chains (`iter().take(4).map(...).collect()`), evaluated
//!   lazily and gathered into a collection at the end.
//! - `as_deref()`: views an `Option<String>` as an `Option<&str>`, so it
//!   can be compared with a borrowed string without copying.

use std::time::Duration;

use chrono::{NaiveDateTime, TimeDelta};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Default zones: UTC, New York (winter time), Tokyo.
pub fn default_zones() -> Vec<(String, f64)> {
    vec![
        ("UTC".into(), 0.0),
        ("New York".into(), -5.0),
        ("Tokyo".into(), 9.0),
    ]
}

/// “Tokyo=9”, “Kolkata=5.5”: name and offset in hours. Rejects an empty
/// name, a missing or unparsable offset, and offsets beyond ±14 h (the
/// widest real ones).
pub fn parse_zone(s: &str) -> Option<(String, f64)> {
    let (name, offset) = s.split_once('=')?;
    let offset: f64 = offset.trim().parse().ok()?;
    let name = name.trim();
    (!name.is_empty() && offset.abs() <= 14.0).then(|| (name.to_owned(), offset))
}

/// Get zones from the (repeatable) `--zone` arguments, or use the defaults.
pub fn zones_from_args(args: &[String]) -> Vec<(String, f64)> {
    // Each `--zone` takes the next argument as its value; invalid values
    // are skipped silently.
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

/// Local time in a zone: UTC + offset. The offset is rounded to the
/// second, so fractional zones such as +5.5 h or +5.75 h work.
pub fn shifted(now: NaiveDateTime, offset_hours: f64) -> NaiveDateTime {
    now + TimeDelta::seconds((offset_hours * 3600.0).round() as i64)
}

/// Time color.
const INK: Rgba = Rgba::rgb(130, 220, 255);

/// Displays the time in up to four time zones.
pub struct Tz {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Zones as (label, offset in hours); only the first four are shown.
    zones: Vec<(String, f64)>,
    /// Times shown at the last tick, joined in one string, to detect
    /// a change of minute.
    shown: Option<String>,
}

impl Tz {
    /// Clock for the given zones.
    pub fn new(zones: Vec<(String, f64)>) -> Self {
        Tz {
            text: TextRenderer::new(),
            zones,
            shown: None,
        }
    }

    /// Draw at a given instant (for tests and the gallery).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, now: NaiveDateTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // The 50 pt of usable height is shared evenly between the rows;
        // each row has the name on the left and the time on the right.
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

// Unit tests, compiled only by `cargo test`.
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
