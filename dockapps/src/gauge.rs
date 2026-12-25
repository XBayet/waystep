// SPDX-License-Identifier: GPL-3.0-or-later
//! Generic gauge, after wmGauge: a value read from a file (load average by
//! default), between a minimum and a maximum, shown as a coloured arc with
//! a needle, its label above and its value below.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-gauge.rs` parses the command line (file,
//! min, max) and calls [`crate::launch`] with a [`Gauge`]. File access goes
//! through [`crate::sources::Sys`], which resolves paths against a
//! configurable root (`/` in real life, a temporary directory in the tests),
//! so the gauge can be tested with fake `/proc` files.
//!
//! The `waystep_dockapp` SDK calls [`DockApp::tick`] every
//! [`DockApp::interval`] (two seconds); `tick` re-reads the file and
//! returns whether the value changed, and the SDK redraws only then.
//!
//! ## Rust notions met here
//!
//! - The `?` operator on an `Option`: inside a function returning
//!   `Option`, `x?` returns `None` early if `x` is `None`, otherwise
//!   unwraps it. `.ok()` converts a `Result` into an `Option`.
//! - Nested `if let`: run a block only when a value is present.
//! - `unwrap_or_else(|| …)`: a fallback computed by a closure, only when
//!   needed.
//! - Closures capturing constants (`polar`).

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::Sys;

/// Centre and radius of the arc, in pt. The centre sits low on the tile
/// because only the upper half circle is drawn.
const CX: f32 = 32.0;
const CY: f32 = 42.0;
const R: f32 = 21.0;

/// First floating-point number of a text (e.g. the 1-minute load average,
/// the first field of `/proc/loadavg`).
pub fn parse_value(text: &str) -> Option<f64> {
    text.split_ascii_whitespace().next()?.parse().ok()
}

/// Share of the value between `min` and `max`, clamped to 0..=1. Returns 0
/// when the bounds are empty or inverted, instead of dividing by zero.
pub fn fraction(value: f64, min: f64, max: f64) -> f32 {
    if max <= min {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0) as f32
}

/// The value as written under the needle: two decimals below 10 (a load
/// average), one below 100, none above.
pub fn format_value(v: f64) -> String {
    let a = v.abs();
    if a < 10.0 {
        format!("{v:.2}")
    } else if a < 100.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    }
}

/// Default label for `file`: "LOAD" for the load average, otherwise the
/// file name in capitals, at most 8 characters (what fits above the arc).
pub fn default_label(file: &str) -> String {
    if file.trim_start_matches('/') == "proc/loadavg" {
        return "LOAD".into();
    }
    let name = file.rsplit('/').next().unwrap_or(file);
    name.to_uppercase().chars().take(8).collect()
}

/// Tip of the needle for a given share: 0 = left (angle π), 1 = right
/// (angle 0), 0.5 = top. Screen y grows downwards, hence `CY - …`.
pub fn needle(fraction: f32) -> (f32, f32) {
    let a = std::f32::consts::PI * (1.0 - fraction.clamp(0.0, 1.0));
    (CX + R * a.cos(), CY - R * a.sin())
}

/// Generic gauge.
pub struct Gauge {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Access to the system files, relative to a root.
    sys: Sys,
    /// File relative to the system root (`proc/loadavg` by default).
    file: String,
    /// Value shown at the left end of the arc.
    min: f64,
    /// Value shown at the right end of the arc.
    max: f64,
    /// Last value read.
    value: f64,
    /// What is measured, written above the arc.
    label: String,
}

impl Gauge {
    /// Gauge on `file` (or the load average when `None`), labelled
    /// `label` (otherwise [`default_label`]), with a first reading done
    /// immediately so the first frame is not empty.
    pub fn new(sys: Sys, file: Option<String>, label: Option<String>, min: f64, max: f64) -> Self {
        let file = file.unwrap_or_else(|| "proc/loadavg".into());
        let label = label.unwrap_or_else(|| default_label(&file));
        let mut app = Gauge {
            text: TextRenderer::new(),
            sys,
            file,
            min,
            max,
            value: min,
            label,
        };
        app.sample();
        app
    }

    /// Reads the value from the file. On any failure (missing file,
    /// unparsable text) the previous value is kept.
    pub fn sample(&mut self) {
        if let Some(t) = self.sys.read(&self.file) {
            if let Some(v) = parse_value(&t) {
                self.value = v;
            }
        }
    }

    /// Current share, clamped.
    pub fn fraction(&self) -> f32 {
        fraction(self.value, self.min, self.max)
    }

    /// Draws the gauge for a given share (tests, gallery), in logical
    /// points scaled by `scale`.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, fraction: f32) {
        let value = format_value(self.value);
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Label above the arc, value below its centre.
        g.text(
            &self.label,
            6.0,
            true,
            color::DIM,
            INNER.x,
            INNER.w,
            11.0,
            Align::Center,
        );
        g.text(
            &value,
            8.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            51.0,
            Align::Center,
        );
        let polar = |turns: f32, radius: f32| {
            let a = std::f32::consts::PI * (1.0 - turns);
            (CX + radius * a.cos(), CY - radius * a.sin())
        };
        // Full hollow arc, then the portion coloured by level (green to
        // red via `level_color`). Each arc is drawn as 40 short segments.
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
        // Ticks at each quarter.
        for q in 0..=4u32 {
            let (x0, y0) = polar(q as f32 / 4.0, R - 4.0);
            let (x1, y1) = polar(q as f32 / 4.0, R);
            g.line(x0, y0, x1, y1, 1.2, color::DIM);
        }
        // Needle and hub.
        let (x, y) = polar(fraction, R - 5.0);
        g.line(CX, CY, x, y, 2.0, color::INK);
        g.disc(CX, CY, 2.5, color::INK);
    }
}

/// The SDK contract: identity, sampling period, sampling and drawing.
impl DockApp for Gauge {
    fn app_id(&self) -> String {
        "waystep-gauge".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    /// Samples the file; asks for a redraw only when the value changed.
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

// Unit tests, compiled only by `cargo test`. `fixture` builds a fake
// system root holding the given files.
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
        assert_eq!(fraction(1.0, 1.0, 1.0), 0.0, "bounds swapped");
    }

    #[test]
    fn values_and_labels_are_written() {
        assert_eq!(format_value(0.02), "0.02");
        assert_eq!(format_value(42.25), "42.2");
        assert_eq!(format_value(1234.6), "1235");
        assert_eq!(default_label("proc/loadavg"), "LOAD");
        assert_eq!(default_label("/proc/loadavg"), "LOAD");
        assert_eq!(
            default_label("/sys/class/thermal/thermal_zone0/temp"),
            "TEMP"
        );
        assert_eq!(default_label("/home/me/very_long_name"), "VERY_LON");
        let sys = fixture("gaugelabel", &[("proc/loadavg", "0.02 0.9 0.7 2/345 1\n")]);
        let mut app = Gauge::new(sys, None, Some("CHARGE".into()), 0.0, 4.0);
        assert_eq!(app.label, "CHARGE");
        // Some ink is drawn above the arc (the label) and below its centre
        // (the value), where the gauge alone leaves the screen empty.
        let p = render(&mut app, 1.0);
        let inked = |y0: u32, y1: u32| {
            (y0..y1).any(|y| {
                (10..54).any(|x| {
                    let c = p.pixel(x, y).unwrap();
                    c.red() > 120 || c.green() > 120
                })
            })
        };
        assert!(inked(8, 14), "label");
        assert!(inked(47, 55), "value");
    }

    #[test]
    fn the_needle_sweeps_left_to_right() {
        let (xl, _) = needle(0.0);
        let (xm, ym) = needle(0.5);
        let (xr, _) = needle(1.0);
        assert!((xl - (CX - R)).abs() < 0.01, "0 on the left");
        assert!(
            (xm - CX).abs() < 0.01 && (ym - (CY - R)).abs() < 0.01,
            "0.5 at the top"
        );
        assert!((xr - (CX + R)).abs() < 0.01, "1 on the right");
    }

    #[test]
    fn the_value_is_read_from_the_file() {
        let sys = fixture("gauge", &[("proc/loadavg", "2.00 0.90 0.70 2/345 1\n")]);
        let app = Gauge::new(sys, None, None, 0.0, 4.0);
        assert!((app.fraction() - 0.5).abs() < 0.001);
    }

    #[test]
    fn draws_at_every_scale() {
        let sys = fixture("gauge", &[("proc/loadavg", "1.00 0.90 0.70 2/345 1\n")]);
        let mut app = Gauge::new(sys, None, None, 0.0, 4.0);
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
