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
    DockApp, TextRenderer,
};

use crate::sources::{self, CpuTimes, Sys};

/// Gauges: width and step, in pt.
const BAR_W: f32 = 4.0;
/// Horizontal distance from one core gauge to the next, in pt.
const STEP: f32 = 6.0;
/// Height of the core gauges, from the top of the usable area.
const CORE_H: f32 = 38.0;
/// Height of the memory and swap gauges at the bottom.
const MEM_H: f32 = 5.0;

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
        // Core gauges, centred, one per core (eight at most), coloured by
        // load.
        let n = cores.len().min(8);
        let total = n as f32 * BAR_W + n.saturating_sub(1) as f32 * (STEP - BAR_W);
        let x0 = INNER.x + (INNER.w - total) / 2.0;
        for (i, &usage) in cores.iter().take(8).enumerate() {
            g.vbar(
                x0 + i as f32 * STEP,
                INNER.y + 1.0,
                BAR_W,
                CORE_H,
                usage,
                level_color(usage),
            );
        }
        // Memory and swap at the bottom, as two horizontal-width bars.
        let y = INNER.y + INNER.h - 2.0 * MEM_H - 2.0;
        g.vbar(INNER.x + 8.0, y, INNER.w - 16.0, MEM_H, mem, color::INK);
        g.vbar(
            INNER.x + 8.0,
            y + MEM_H + 2.0,
            INNER.w - 16.0,
            MEM_H,
            swap,
            color::DIM,
        );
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
    fn cores_are_sampled_from_the_delta() {
        let sys = fixture(
            "smpmon0",
            &[("proc/stat", STAT0), ("proc/meminfo", MEMINFO)],
        );
        let mut app = SmpMon::new(sys);
        assert!(app.cores.iter().all(|&c| c == 0.0), "premier relevé");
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
                "barre mémoire, scale {scale}"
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
