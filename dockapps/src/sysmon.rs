// SPDX-License-Identifier: GPL-3.0-or-later
//! System monitor, after wmsysmon: uptime, memory, swap, interrupts per
//! second and load average — all from `/proc`.
//!
//! # Place in the whole
//!
//! Launched by the `waystep-sysmon` binary. Unlike the monitors of
//! `monitors.rs`, which show a single quantity with a graph, this one
//! groups five values on a single tile, as "label, value" rows.
//! It reuses the parsers of `sources` (memory, load) and adds here the two
//! that are specific to it: `/proc/uptime` and the `intr` line of
//! `/proc/stat`.
//!
//! An *interrupt* is a hardware signal (keyboard, network card, clock…)
//! that forces the CPU to handle an event; their frequency gives an idea
//! of the hardware activity.
//!
//! # Rust notions met here
//!
//! - `Option` and the `?` operator in the small parsers: each step that can
//!   fail returns `None` to the caller.
//! - `as_deref()` then `and_then(function)`: a named function
//!   (`parse_uptime`) is passed where a closure is expected.
//! - Associated function without `self` (`Self::row`): the equivalent of a
//!   static method, placed in `impl SysMon` to group it with the type that
//!   uses it.

use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::{
    i18n::Lang,
    sources::{self, Mem, Sys},
};

/// Parses `/proc/uptime`: seconds since boot.
///
/// The file holds two numbers (time elapsed since boot, then the cumulative
/// idle time of the CPUs); only the first one is useful.
pub fn parse_uptime(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse::<f64>().ok()
}

/// Cumulative number of interrupts in `/proc/stat` (line `intr NNN …`).
///
/// The first number of the line is the total; the following ones detail
/// each interrupt source and are ignored.
pub fn parse_intr(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("intr "))?;
    line.split_whitespace().nth(1)?.parse::<u64>().ok()
}

/// "2 j 03:24": days, hours, minutes.
///
/// Days are only shown if there is at least one. The abbreviation of "day"
/// depends on the language, re-read here from the environment (`SysMon` does
/// not receive the language chosen by `launch`).
pub fn uptime_label(seconds: f64) -> String {
    let total = seconds.floor().max(0.0) as u64;
    let days = total / 86_400;
    let (h, m) = ((total % 86_400) / 3600, (total % 3600) / 60);
    if days > 0 {
        format!("{days} {} {h:02}:{m:02}", Lang::from_env().days_short())
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// System supervision screen.
///
/// Each field is `None` as long as the value has not been read (or if the
/// file is unreadable); the tile then shows "—". `prev_intr` keeps the
/// last interrupt total and the instant of the sample, to derive a
/// per-second rate at the next sample.
pub struct SysMon {
    text: TextRenderer,
    sys: Sys,
    uptime: Option<f64>,
    mem: Option<Mem>,
    load: Option<[f32; 3]>,
    prev_intr: Option<(u64, Instant)>,
    intr_rate: Option<f32>,
}

impl SysMon {
    /// Creates the monitor without sampling: the values appear at the first
    /// `tick`.
    pub fn new(sys: Sys) -> Self {
        SysMon {
            text: TextRenderer::new(),
            sys,
            uptime: None,
            mem: None,
            load: None,
            prev_intr: None,
            intr_rate: None,
        }
    }

    /// Re-reads the four files and updates the values; always returns
    /// true (the uptime changes at every sample, a redraw is needed).
    ///
    /// For interrupts, the rate is only recomputed if more than 0.2 s have
    /// passed since the reference: too short an interval would give a very
    /// noisy value. The reference only moves forward at that
    /// moment.
    pub fn sample(&mut self) -> bool {
        self.uptime = self
            .sys
            .read("proc/uptime")
            .as_deref()
            .and_then(parse_uptime);
        self.mem = self
            .sys
            .read("proc/meminfo")
            .as_deref()
            .and_then(sources::parse_meminfo);
        self.load = self
            .sys
            .read("proc/loadavg")
            .as_deref()
            .and_then(sources::parse_loadavg);
        // Interrupts: at the first sample, only remember the reference;
        // afterwards, rate = difference / real elapsed time.
        if let Some(intr) = self.sys.read("proc/stat").as_deref().and_then(parse_intr) {
            let now = Instant::now();
            if let Some((prev, at)) = self.prev_intr {
                let dt = now.duration_since(at).as_secs_f64();
                if dt > 0.2 {
                    self.intr_rate = Some((intr.saturating_sub(prev) as f64 / dt) as f32);
                    self.prev_intr = Some((intr, now));
                }
            } else {
                self.prev_intr = Some((intr, now));
            }
        }
        true
    }

    /// One row of the tile: discreet label on the left, bold value on the
    /// right, both vertically centered on `y`.
    fn row(g: &mut Painter, label: &str, value: &str, y: f32, value_color: Rgba) {
        g.text(label, 6.5, false, color::DIM, INNER.x, 20.0, y, Align::Left);
        g.text(
            value,
            8.0,
            true,
            value_color,
            INNER.x + 20.0,
            INNER.w - 20.0,
            y,
            Align::Right,
        );
    }
}

/// Sampled every 2 s; no click.
impl DockApp for SysMon {
    fn app_id(&self) -> String {
        "waystep-sysmon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Uptime, at the top.
        let up = self.uptime.map(uptime_label).unwrap_or_else(|| "—".into());
        g.text(
            &up,
            8.5,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            11.0,
            Align::Center,
        );
        // Memory and swap: value and a thin gauge under each row. Without
        // swap, the SWP row shows a grey "—" and has no gauge.
        let mem = self.mem.as_ref();
        let mem_used = mem.map_or(0.0, |m| m.used_fraction());
        Self::row(
            &mut g,
            "MEM",
            &format!("{} %", (mem_used * 100.0).round() as u32),
            21.0,
            level_color(mem_used),
        );
        g.bar(INNER.x, 25.0, INNER.w, 3.0, mem_used, level_color(mem_used));
        let swap_used = mem.and_then(|m| m.swap_fraction());
        Self::row(
            &mut g,
            "SWP",
            &swap_used
                .map(|f| format!("{} %", (f * 100.0).round() as u32))
                .unwrap_or_else(|| "—".into()),
            32.0,
            swap_used.map_or(color::DIM, level_color),
        );
        if let Some(f) = swap_used {
            g.bar(INNER.x, 36.0, INNER.w, 3.0, f, level_color(f));
        }
        // Interrupts per second, then 1-minute load.
        Self::row(
            &mut g,
            "INT",
            &self
                .intr_rate
                .map(|r| format!("{:.0}/s", r))
                .unwrap_or_else(|| "—".into()),
            44.5,
            color::INK,
        );
        Self::row(
            &mut g,
            "LOAD",
            &self
                .load
                .map(|l| format!("{:.2}", l[0]))
                .unwrap_or_else(|| "—".into()),
            53.0,
            color::INK,
        );
    }
}

// Tests: parsers on typical texts, full sampling on a fake `/proc` tree,
// and drawing at each scale.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, rgb, SCALES};

    /// Monitor on a fake `/proc`, after a first sample.
    fn app() -> SysMon {
        let mut app = SysMon::new(fixture(
            "sysmon",
            &[
                ("proc/uptime", "189735.24 712304.55\n"),
                (
                    "proc/meminfo",
                    "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\nSwapTotal: 8000000 kB\nSwapFree: 7040000 kB\n",
                ),
                ("proc/loadavg", "0.40 0.90 0.70 2/345 1\n"),
                ("proc/stat", "cpu  1 1 1 1 1 1 1 1 0 0\nintr 123456789\n"),
            ],
        ));
        app.sample();
        app
    }

    #[test]
    fn uptime_is_parsed_and_formatted() {
        assert_eq!(parse_uptime("189735.24 712304.55"), Some(189735.24));
        assert_eq!(parse_uptime(""), None);
        assert_eq!(
            uptime_label(189_735.0),
            format!("2 {} 04:42", Lang::from_env().days_short())
        );
        assert_eq!(uptime_label(3_840.0), "01:04");
    }

    #[test]
    fn interrupts_are_parsed() {
        assert_eq!(
            parse_intr("cpu  1 1\nintr 123456789 blah\n"),
            Some(123_456_789)
        );
        assert_eq!(parse_intr("intr abc\n"), None);
        assert_eq!(parse_intr(""), None);
    }

    #[test]
    fn memory_and_load_are_sampled() {
        let app = app();
        let mem = app.mem.unwrap();
        assert!((mem.used_fraction() - 0.631_25).abs() < 0.01);
        assert_eq!(app.load, Some([0.40, 0.90, 0.70]));
        assert_eq!(app.intr_rate, None, "premier relevé : pas de taux");
    }

    // The reference instant is artificially moved back by 2 s to cross the
    // 0.2 s threshold without waiting; since the counter did not move, the
    // test mainly checks that a rate is produced.
    #[test]
    fn interrupt_rate_uses_the_elapsed_time() {
        let mut a = app();
        let (intr, _) = a.prev_intr.unwrap();
        a.prev_intr = Some((intr, Instant::now() - Duration::from_secs(2)));
        a.sample();
        assert!(a.intr_rate.unwrap() >= 0.0);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let mut a = app();
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            a.draw(&mut p, scale);
            // The uptime is written (light pixels at the top).
            let s = scale as f32;
            let lit = ((10.0 * s) as u32..(54.0 * s) as u32)
                .filter(|&x| rgb(&p, x, (12.0 * s) as u32).0 > 128)
                .count();
            assert!(lit > 0, "scale {scale}");
        }
    }
}
