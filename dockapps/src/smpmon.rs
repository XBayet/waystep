// SPDX-License-Identifier: GPL-3.0-or-later
//! Multiprocessor monitor, after wmSMPmon: one vertical gauge per core,
//! memory and swap at the bottom.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-smpmon.rs` calls [`crate::launch`] with an
//! [`SmpMon`]. Raw measurements come from [`crate::sources`], which parses
//! the Linux kernel files `/proc/stat` (CPU time counters) and
//! `/proc/meminfo` (memory); file access goes through [`Sys`], so the tests
//! can provide fake files. The `waystep_dockapp` SDK calls
//! [`DockApp::tick`] every 500 ms, then redraws.
//!
//! `/proc/stat` gives cumulative counters (time spent busy or idle since
//! boot), so a usage percentage is only meaningful as the difference
//! between two readings: the previous one is kept in `prev`.
//!
//! ## Rust notions met here
//!
//! - `let … else { return; }` (let-else): destructure a value or leave the
//!   function when it does not match, without nesting.
//! - Pattern with a literal shape: `let (Some(all), cores) = … else` checks
//!   the first element of the tuple and binds both at once.
//! - `match &self.prev`: matching on a borrow, so the stored value is not
//!   moved out of `self`.
//! - Iterator chain `iter().enumerate().map(...).collect()` building a
//!   `Vec`; `map_or` gives a default when an `Option` is `None`.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::{self, CpuTimes, Sys};

/// Most core gauges side by side: beyond, cores are shown in groups.
const GAUGES_MAX: usize = 16;
/// Height of the core gauges, from the top of the usable area.
const CORE_H: f32 = 38.0;
/// Height of the memory and swap gauges at the bottom.
const MEM_H: f32 = 5.0;

/// Width of a core gauge and distance to the next one, in pt: roomy up to
/// eight gauges, narrow up to sixteen.
fn gauge_geometry(n: usize) -> (f32, f32) {
    if n <= 8 {
        (4.0, 6.0)
    } else {
        (2.0, 3.0)
    }
}

/// The values to draw for `cores`: one per core up to [`GAUGES_MAX`],
/// otherwise the average of consecutive groups (two cores per gauge for
/// 32, and so on), so every core counts.
pub fn gauges(cores: &[f32]) -> Vec<f32> {
    if cores.len() <= GAUGES_MAX {
        return cores.to_vec();
    }
    let group = cores.len().div_ceil(GAUGES_MAX);
    cores
        .chunks(group)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect()
}

/// Multiprocessor monitor.
pub struct SmpMon {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Access to the system files, relative to a root.
    sys: Sys,
    /// Previous `/proc/stat` reading: the global counters and one entry per
    /// core. `None` before the first reading.
    prev: Option<(CpuTimes, Vec<CpuTimes>)>,
    /// Activity of each core (0 to 1).
    cores: Vec<f32>,
    /// Share of memory in use (0 to 1).
    mem: f32,
    /// Share of swap in use (0 to 1).
    swap: f32,
}

impl SmpMon {
    /// Monitor reading from `sys`, with a first sample taken at once (all
    /// cores at 0 until the second sample gives a difference).
    pub fn new(sys: Sys) -> Self {
        let mut app = SmpMon {
            text: TextRenderer::new(),
            sys,
            prev: None,
            cores: Vec::new(),
            mem: 0.0,
            swap: 0.0,
        };
        app.sample();
        app
    }

    /// Samples core activity (delta since the previous reading), memory
    /// and swap. A missing or unreadable file leaves the old values.
    pub fn sample(&mut self) {
        // Memory and swap: instantaneous values, no history needed.
        if let Some(t) = self.sys.read("proc/meminfo") {
            if let Some(mem) = sources::parse_meminfo(&t) {
                self.mem = mem.used_fraction();
                self.swap = mem.swap_fraction().unwrap_or(0.0);
            }
        }
        // Cores: read the counters, then compare each core with the same
        // core in the previous reading (`get(i)` returns `None` if a core
        // appeared since, which then counts as idle).
        let Some(t) = self.sys.read("proc/stat") else {
            return;
        };
        let (Some(all), cores) = sources::parse_stat(&t) else {
            return;
        };
        match &self.prev {
            Some((_prev_all, prev_cores)) => {
                self.cores = cores
                    .iter()
                    .enumerate()
                    .map(|(i, now)| {
                        prev_cores
                            .get(i)
                            .map_or(0.0, |p| sources::cpu_usage(*p, *now))
                    })
                    .collect();
            }
            None => self.cores = vec![0.0; cores.len()],
        }
        self.prev = Some((all, cores));
    }

    /// Draws the given values (tests, gallery), in logical points scaled by
    /// `scale`.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, cores: &[f32], mem: f32, swap: f32) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Core gauges, centred, coloured by load: every core, grouped
        // beyond sixteen.
        let values = gauges(cores);
        let n = values.len();
        let (bar_w, step) = gauge_geometry(n);
        let total = n as f32 * bar_w + n.saturating_sub(1) as f32 * (step - bar_w);
        let x0 = INNER.x + (INNER.w - total) / 2.0;
        for (i, &usage) in values.iter().enumerate() {
            g.vbar(
                x0 + i as f32 * step,
                INNER.y + 1.0,
                bar_w,
                CORE_H,
                usage,
                level_color(usage),
            );
        }
        // Memory and swap at the bottom: labelled bars filled from the
        // left, like the gauges of waystep-mem.
        let y = INNER.y + INNER.h - 2.0 * MEM_H - 2.0;
        let (label_w, x) = (13.0, INNER.x + 14.0);
        let w = INNER.x + INNER.w - x - 1.0;
        for (row, (label, value, ink)) in [("MEM", mem, color::INK), ("SWP", swap, color::DIM)]
            .into_iter()
            .enumerate()
        {
            let y = y + row as f32 * (MEM_H + 2.0);
            g.text(
                label,
                5.0,
                true,
                ink,
                INNER.x,
                label_w,
                y + MEM_H / 2.0,
                Align::Left,
            );
            g.bar(x, y, w, MEM_H, value, ink);
        }
    }
}

/// The SDK contract: identity, 500 ms period, sampling, drawing.
impl DockApp for SmpMon {
    fn app_id(&self) -> String {
        "waystep-smpmon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(500))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // Copy the values first: `draw_at` borrows `self` mutably.
        let (cores, mem, swap) = (self.cores.clone(), self.mem, self.swap);
        self.draw_at(canvas, scale, &cores, mem, swap);
    }
}

// Unit tests, compiled only by `cargo test`. Two `/proc/stat` snapshots
// (STAT0 then STAT1) give known per-core deltas: 10 %, 20 %, 0 %, 30 %.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, render, rgb, SCALES};

    const STAT0: &str = "cpu  100 0 0 900 0 0 0 0 0 0\ncpu0 100 0 0 900 0 0 0 0 0 0\ncpu1 200 0 0 800 0 0 0 0 0 0\ncpu2 0 0 0 1000 0 0 0 0 0 0\ncpu3 300 0 0 700 0 0 0 0 0 0\n";
    const STAT1: &str = "cpu  200 0 0 1800 0 0 0 0 0 0\ncpu0 200 0 0 1800 0 0 0 0 0 0\ncpu1 400 0 0 1600 0 0 0 0 0 0\ncpu2 0 0 0 2000 0 0 0 0 0 0\ncpu3 600 0 0 1400 0 0 0 0 0 0\n";
    const MEMINFO: &str =
        "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\nSwapTotal: 8000000 kB\nSwapFree: 7040000 kB\n";

    #[test]
    fn every_core_has_a_gauge() {
        // Sixteen cores: sixteen narrow gauges side by side, all inside.
        let cores: Vec<f32> = (0..16).map(|i| if i == 15 { 1.0 } else { 0.0 }).collect();
        assert_eq!(gauges(&cores), cores);
        let mut app = SmpMon::new(fixture("smpmon16", &[]));
        let mut p = Pixmap::new(64, 64).unwrap();
        app.draw_at(&mut p, 1.0, &cores, 0.0, 0.0);
        // The last core, fully loaded, is drawn red near the right edge.
        let (bar_w, step) = gauge_geometry(16);
        let total = 16.0 * bar_w + 15.0 * (step - bar_w);
        let x = INNER.x + (INNER.w + total) / 2.0 - 1.0;
        let red = (color::RED.0, color::RED.1, color::RED.2);
        assert_eq!(rgb(&p, x as u32, (INNER.y + 20.0) as u32), red);
        // Thirty-two cores: two per gauge, averaged.
        let many: Vec<f32> = (0..32).map(|i| (i % 2) as f32).collect();
        assert_eq!(gauges(&many), vec![0.5; 16]);
    }

    #[test]
    fn memory_fills_from_the_left() {
        let mut app = SmpMon::new(fixture("smpmonmem", &[]));
        let mut p = Pixmap::new(64, 64).unwrap();
        app.draw_at(&mut p, 1.0, &[], 0.25, 0.0);
        let y = (INNER.y + INNER.h - 2.0 * MEM_H - 2.0 + MEM_H / 2.0) as u32;
        let ink = (color::INK.0, color::INK.1, color::INK.2);
        assert_eq!(rgb(&p, (INNER.x + 16.0) as u32, y), ink, "left part filled");
        assert_ne!(
            rgb(&p, (INNER.x + INNER.w - 3.0) as u32, y),
            ink,
            "right part empty"
        );
    }

    #[test]
    fn cores_are_sampled_from_the_delta() {
        let sys = fixture(
            "smpmon0",
            &[("proc/stat", STAT0), ("proc/meminfo", MEMINFO)],
        );
        let mut app = SmpMon::new(sys);
        assert!(app.cores.iter().all(|&c| c == 0.0), "first reading");
        app.sys = fixture(
            "smpmon1",
            &[("proc/stat", STAT1), ("proc/meminfo", MEMINFO)],
        );
        app.sample();
        assert_eq!(app.cores.len(), 4);
        assert!((app.cores[0] - 0.1).abs() < 0.01);
        assert!((app.cores[1] - 0.2).abs() < 0.01);
        assert!(app.cores[2].abs() < 0.01);
        assert!((app.cores[3] - 0.3).abs() < 0.01);
        assert!((app.mem - 0.631_25).abs() < 0.01);
        assert!((app.swap - 0.12).abs() < 0.01);
    }

    #[test]
    fn memory_and_swap_bars_are_drawn_at_the_bottom() {
        let sys = fixture("smpmon", &[("proc/stat", STAT1), ("proc/meminfo", MEMINFO)]);
        let mut app = SmpMon::new(sys);
        app.sample();
        let (cores, mem, swap) = (app.cores.clone(), app.mem, app.swap);
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, &cores, mem, swap);
            let s = scale as f32;
            let (x, y) = ((32.0 * s) as u32, (50.0 * s) as u32);
            assert_eq!(
                rgb(&p, x, y),
                (color::INK.0, color::INK.1, color::INK.2),
                "memory bar, scale {scale}"
            );
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let sys = fixture("smpmon", &[("proc/stat", STAT1), ("proc/meminfo", MEMINFO)]);
        let mut app = SmpMon::new(sys);
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
