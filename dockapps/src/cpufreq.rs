// SPDX-License-Identifier: GPL-3.0-or-later
//! CPU frequency, after wmcpufreq: highest current frequency and min–max
//! range, read from `/sys/devices/system/cpu/*/cpufreq`.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-cpufreq.rs` launches a [`CpuFreq`] through
//! [`crate::launch`]. The `waystep_dockapp` SDK calls [`DockApp::tick`]
//! every two seconds: we then re-read the `/sys` files exposed by the Linux
//! kernel's cpufreq driver (one directory per core, values in kHz). Reads go
//! through [`Sys`] (module `sources`), whose root can point to a fake tree
//! in the tests.
//!
//! The formatting functions (`format_freq`, `split_freq`) and the parser
//! (`parse_freq`) are pure, so they can be tested without `/sys`.
//!
//! ## Rust notions met here
//!
//! - `#[derive(...)]`: an attribute macro that automatically generates trait
//!   implementations (copying, `==` comparison, debug printing).
//! - `Option<T>`: a value that is present (`Some`) or absent (`None`); here
//!   absence means "no cpufreq sensor on this machine".
//! - `&'static str`: a string literal stored in the binary, valid for the
//!   whole run; it can therefore be returned without copying.
//! - `let … else`: destructures a value, or leaves the function right away
//!   if the pattern does not match.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::Sys;

/// Frequencies of a system, in kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Freqs {
    pub cur: u64,
    pub min: u64,
    pub max: u64,
}

/// "2.45 GHz" from one gigahertz up, "812 MHz" below.
///
/// `format!` is a macro (the `!` says so): it builds a `String` from a
/// template checked at compile time; `{:.2}` sets two decimal places.
pub fn format_freq(khz: u64) -> String {
    if khz >= 1_000_000 {
        format!("{:.2} GHz", khz as f64 / 1_000_000.0)
    } else {
        format!("{} MHz", khz / 1000)
    }
}

/// ("3.65", "GHz") or ("812", "MHz").
///
/// Variant of [`format_freq`] that splits value and unit, to display them
/// on two lines of different sizes. The unit is a literal, hence the
/// `&'static str` type rather than an allocated `String`.
pub fn split_freq(khz: u64) -> (String, &'static str) {
    if khz >= 1_000_000 {
        (format!("{:.2}", khz as f64 / 1_000_000.0), "GHz")
    } else {
        (format!("{}", khz / 1000), "MHz")
    }
}

/// Frequency from the contents of a `scaling_*_freq` file (kHz).
///
/// Returns `None` if the text is not an integer. `.ok()` turns the `Result`
/// of `parse` (success or detailed error) into an `Option`, since the error
/// itself is of no use here.
pub fn parse_freq(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// Shows the CPU frequency.
///
/// `freqs` is `None` as long as no measurement has succeeded, or if the
/// machine does not expose cpufreq (a virtual machine, for example); the
/// tile then shows "no sensor".
pub struct CpuFreq {
    text: TextRenderer,
    sys: Sys,
    freqs: Option<Freqs>,
}

impl CpuFreq {
    /// Real dock-app, reading `/sys` from the root `sys`. No measurement is
    /// taken here: the first one comes with the first `tick`.
    pub fn new(sys: Sys) -> Self {
        CpuFreq {
            text: TextRenderer::new(),
            sys,
            freqs: None,
        }
    }

    /// Frozen state (gallery, tests): no reading of `/sys`.
    pub fn preset(freqs: Freqs) -> Self {
        CpuFreq {
            text: TextRenderer::new(),
            sys: Sys::default(),
            freqs: Some(freqs),
        }
    }

    /// Samples the frequencies; returns `true` if the display changes.
    ///
    /// Called by `tick` every two seconds and on each click. Aggregates all
    /// cores: `cur` is the highest current frequency, `min` the lowest of
    /// the current frequencies, `max` the highest of the allowed maximum
    /// frequencies (`scaling_max_freq`, or failing that the core's current
    /// frequency).
    pub fn sample(&mut self) -> bool {
        // Step 1: list the cores. We keep the `cpu0`, `cpu1`… entries and
        // drop the other directories in the same place (`cpufreq`,
        // `cpuidle`): the fourth character must be a digit. The iterator
        // chain `into_iter().filter(…).collect()` is evaluated lazily and
        // produces a `Vec` in a single pass.
        let base = "sys/devices/system/cpu";
        let cores: Vec<String> = self
            .sys
            .list(base)
            .into_iter()
            .filter(|n| {
                n.starts_with("cpu") && n.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit())
            })
            .collect();
        // Step 2: read each core. A core without a readable file is
        // skipped. `as_deref()` turns the `Option<String>` into an
        // `Option<&str>` (borrowing the contents, no copy) to pass it to
        // `parse_freq`, and `and_then` chains a step that can itself fail.
        let mut freqs = None;
        if !cores.is_empty() {
            let mut cur = 0u64;
            let mut min = u64::MAX;
            let mut max = 0u64;
            for core in &cores {
                let cpufreq = format!("{base}/{core}/cpufreq");
                if let Some(f) = self
                    .sys
                    .read(&format!("{cpufreq}/scaling_cur_freq"))
                    .as_deref()
                    .and_then(parse_freq)
                {
                    cur = cur.max(f);
                    min = min.min(f);
                    max = max.max(
                        self.sys
                            .read(&format!("{cpufreq}/scaling_max_freq"))
                            .as_deref()
                            .and_then(parse_freq)
                            .unwrap_or(f),
                    );
                }
            }
            // Step 3: publish a measurement only if at least one core
            // answered; `u64::MAX` (the starting value of the minimum) must
            // not leak into the display.
            if cur > 0 {
                freqs = Some(Freqs {
                    cur,
                    min: if min == u64::MAX { 0 } else { min },
                    max,
                });
            }
        }
        // Step 4: compare with the previous measurement to avoid a useless
        // redraw when nothing changed.
        let changed = freqs != self.freqs;
        self.freqs = freqs;
        changed
    }

    /// Draws the tile for `freqs`. Kept apart from `draw` so that the tests
    /// can draw a given state without going through `self.freqs`.
    ///
    /// Layout from top to bottom: large value, unit, fill bar (current
    /// frequency relative to the maximum, coloured green/amber/red), then
    /// the min–max range in GHz.
    fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, freqs: Option<Freqs>) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Without a measurement, a "no sensor" message in the environment's
        // language, and nothing else.
        let Some(f) = freqs else {
            g.text(
                crate::i18n::Lang::from_env().no_sensor(),
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                32.0,
                Align::Center,
            );
            return;
        };
        // Value and unit apart: "3.65 GHz" does not fit in large type.
        let (value, unit) = split_freq(f.cur);
        g.text(
            &value,
            12.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            19.0,
            Align::Center,
        );
        g.text(
            unit,
            6.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            29.0,
            Align::Center,
        );
        // Bar fill; a zero maximum (missing file) gives an empty bar rather
        // than a division by zero.
        let fraction = if f.max > 0 {
            (f.cur as f32 / f.max as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        g.bar(INNER.x, 35.0, INNER.w, 5.0, fraction, level_color(fraction));
        g.text(
            &format!(
                "{:.1} – {:.1}",
                f.min as f64 / 1_000_000.0,
                f.max as f64 / 1_000_000.0
            ),
            6.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            50.0,
            Align::Center,
        );
    }
}

/// `Default` is the trait for "default" values: here a dock-app that reads
/// the real `/sys`.
impl Default for CpuFreq {
    fn default() -> Self {
        Self::new(Sys::default())
    }
}

/// Contract with the SDK: sample every two seconds (`tick` only asks for a
/// redraw when the measurement changes), immediate sample and redraw on
/// click.
impl DockApp for CpuFreq {
    fn app_id(&self) -> String {
        "waystep-cpufreq".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // Copy `self.freqs` before the call: `draw_at` already borrows
        // `self` mutably, so Rust forbids passing a borrow of one of its
        // fields at the same time. `Freqs` being `Copy`, the copy is free.
        let freqs = self.freqs;
        self.draw_at(canvas, scale, freqs);
    }
}

/// Tests: formatting, reading a fake `/sys` tree, missing sensor and
/// drawing at the various scales.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, rgb, SCALES};
    use waystep_dockapp::Rgba;

    #[test]
    fn frequencies_are_formatted() {
        assert_eq!(format_freq(812_500), "812 MHz");
        assert_eq!(format_freq(2_450_000), "2.45 GHz");
        assert_eq!(format_freq(0), "0 MHz");
        assert_eq!(parse_freq("3_700_000\n"), None);
        assert_eq!(parse_freq("3700000\n"), Some(3_700_000));
    }

    /// Two cores, one without a `scaling_max_freq` file, plus a `cpuidle`
    /// directory that must not be mistaken for a core. A second identical
    /// sample must return `false` (no redraw).
    #[test]
    fn sysfs_frequencies_are_sampled() {
        let sys = fixture(
            "cpufreq",
            &[
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
                    "3650000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_min_freq",
                    "2200000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
                    "4600000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu1/cpufreq/scaling_cur_freq",
                    "2200000\n",
                ),
                ("sys/devices/system/cpu/cpuidle/state0/time", "5\n"),
            ],
        );
        let mut app = CpuFreq::new(sys);
        assert!(app.sample());
        assert_eq!(
            app.freqs,
            Some(Freqs {
                cur: 3_650_000,
                min: 2_200_000,
                max: 4_600_000
            })
        );
        assert!(!app.sample());
    }

    /// A machine without a `cpu*/cpufreq` directory has no measurement, and
    /// sampling does not ask for a redraw.
    #[test]
    fn without_cpufreq_there_is_no_sensor() {
        let sys = fixture("cpufreq-empty", &[("proc/stat", "cpu 1 0 0 1\n")]);
        let mut app = CpuFreq::new(sys);
        assert!(!app.sample());
        assert_eq!(app.freqs, None);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = CpuFreq::preset(Freqs {
                cur: 3_650_000,
                min: 2_200_000,
                max: 4_600_000,
            });
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw(&mut p, scale);
        }
    }

    /// At maximum frequency, the bar is full and takes the alert colour of
    /// the 100 % level.
    #[test]
    fn bar_tracks_the_current_frequency() {
        let mut app = CpuFreq::preset(Freqs {
            cur: 4_600_000,
            min: 2_200_000,
            max: 4_600_000,
        });
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        app.draw(&mut p, 1.0);
        assert_eq!(rgb(&p, 8, 37), rgb_of(level_color(1.0)));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
