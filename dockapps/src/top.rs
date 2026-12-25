// SPDX-License-Identifier: GPL-3.0-or-later
//! Process top, after wmtop: the three most demanding processes, by CPU or
//! by memory, from `/proc`. A click toggles the sort order.
//!
//! # Place in the whole
//!
//! Launched by the `waystep-top` binary. The module reads the
//! `/proc/<pid>/stat` files itself (one directory per process, named after
//! its numeric identifier, the PID), and relies on `sources` for `/proc/stat`
//! and `/proc/meminfo`. As with CPU usage in `monitors`, a process's CPU
//! share is a difference of counters between two samples: the first sample
//! therefore only shows 0 %.
//!
//! # Rust notions met here
//!
//! - `HashMap<i32, (u64, u64)>`: an associative table PID → counters, to
//!   find the previous sample of each process.
//! - Tuples `(String, u64, u64)`: group several return values without
//!   declaring a structure.
//! - String slicing by byte index (`text[a..b]`) and its safe variant
//!   `get(a..)`, which returns `None` instead of panicking.
//! - `sort_by` with a comparator, and `truncate` to keep only the first
//!   three.

use std::collections::HashMap;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::{self, Sys};

/// Page size for `rss` (pages → kB).
///
/// Fixed value of 4 KiB, that of x86-64 PCs; it is not read from the
/// system.
const PAGE_SIZE: u64 = 4096;

/// Parses `/proc/<pid>/stat`: (command, user ticks, system ticks).
/// The command may contain spaces and parentheses: it lies between the first
/// `(` and the last `)`.
///
/// The file is one line of space-separated fields; the second one is the
/// command name in parentheses. Since that name is chosen by the program,
/// it may contain `) `: one cannot naively split on spaces, hence the search
/// for the *last* `)`. The following fields are then numbered starting from
/// the state (field 3 in the `proc(5)` documentation). `utime` and `stime`
/// are the times the process spent in user mode and in kernel mode, in
/// ticks. Resident memory (`rss`) is not returned here: `Top::sample` reads
/// it directly.
///
/// `None` if the text is truncated or malformed.
pub fn parse_proc_stat(text: &str) -> Option<(String, u64, u64)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = text[open + 1..close].to_owned();
    let fields: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // After the state (field 3), utime = 14, stime = 15: indexes 11 and 12 here.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some((comm, utime, stime))
}

/// Number of cores according to `/proc/stat` (`cpuN` lines).
///
/// The `cpu` line without a digit (the total) is excluded. At least 1, so
/// there is never a division by zero. `is_some_and` checks both that a
/// fourth byte exists and that it is a digit.
pub fn core_count(text: &str) -> usize {
    text.lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit()))
        .count()
        .max(1)
}

/// A displayed process.
///
/// `cpu` is a percentage of one core (0 to 100 per core, hence more than 100
/// for a multithreaded program); `mem` is a fraction (0 to 1) of total
/// memory. The display multiplies `mem` by 100.
#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub name: String,
    pub cpu: f32,
    pub mem: f32,
}

/// Process top; a click toggles the sort CPU ↔ memory.
///
/// The `prev*` fields keep the previous sample: counters per PID, machine
/// tick total and number of cores. `all` holds every process of the last
/// sample, so a click can sort them again at once; `rows` holds the three
/// displayed rows.
/// `by_cpu` and `rows` are public (`pub`): code outside the module can read
/// them or set the sort order; the other fields stay private.
pub struct Top {
    text: TextRenderer,
    sys: Sys,
    prev: HashMap<i32, (u64, u64)>,
    prev_total: u64,
    prev_cores: usize,
    pub by_cpu: bool,
    pub rows: Vec<Proc>,
    all: Vec<Proc>,
}

impl Top {
    /// Creates the monitor without sampling: the list stays empty ("…"
    /// displayed) until the first `tick`.
    pub fn new(sys: Sys) -> Self {
        Top {
            text: TextRenderer::new(),
            sys,
            prev: HashMap::new(),
            prev_total: 0,
            prev_cores: 1,
            by_cpu: true,
            rows: Vec::new(),
            all: Vec::new(),
        }
    }

    /// Walks every process, computes its CPU share since the previous
    /// sample and its memory share, then keeps the first three according
    /// to the current sort order. Returns true if the displayed rows
    /// changed.
    ///
    /// A process that appeared since the previous sample counts as 0 %
    /// CPU; a process that disappeared between listing the directory and
    /// reading its file is simply ignored.
    pub fn sample(&mut self) -> bool {
        // Step 1: machine-wide quantities. Tick total (for the elapsed
        // time), number of cores, total memory (1 KiB by default so there is
        // no division by zero if `/proc/meminfo` is unreadable).
        let (total, cores) = match self.sys.read("proc/stat") {
            Some(stat) => {
                let (total, per_core) = sources::parse_stat(&stat);
                (
                    total.map_or(0, |t| t.total),
                    core_count(&stat).max(per_core.len()).max(1),
                )
            }
            None => (0, 1),
        };
        let mem_total_kb: f64 = self
            .sys
            .read("proc/meminfo")
            .as_deref()
            .and_then(sources::parse_meminfo)
            .map(|m| m.total as f64)
            .unwrap_or(1.0);

        // Step 2: one sample per process. Only the entries of `/proc` whose
        // name is a number are processes; the others (`stat`, `meminfo`,
        // `self`…) are dropped by the failing `parse`.
        // `rss` is field 24 in the documentation, i.e. index 21 after the
        // closing parenthesis; it is expressed in pages.
        let mut now: HashMap<i32, (u64, u64)> = HashMap::new();
        let mut infos: Vec<(i32, String, u64, u64, f64)> = Vec::new();
        for entry in self.sys.list("proc") {
            let Ok(pid) = entry.parse::<i32>() else {
                continue;
            };
            let Some(stat) = self.sys.read(&format!("proc/{pid}/stat")) else {
                continue;
            };
            let Some((name, utime, stime)) = parse_proc_stat(&stat) else {
                continue;
            };
            now.insert(pid, (utime, stime));
            let rss_kb: f64 = stat
                .rsplit(')')
                .next()
                .and_then(|rest| rest.split_whitespace().nth(21))
                .and_then(|pages| pages.parse::<u64>().ok())
                .map_or(0.0, |pages| (pages * PAGE_SIZE / 1024) as f64);
            infos.push((pid, name, utime, stime, rss_kb));
        }

        // Step 3: convert to percentages.
        // Ticks consumed since the previous sample, brought back to one core
        // (like `top`): a fully busy core shows 100 %.
        let dt_per_core = if self.prev_total > 0 {
            total.saturating_sub(self.prev_total) as f64 / self.prev_cores.max(cores) as f64
        } else {
            0.0
        };
        let procs: Vec<Proc> = infos
            .into_iter()
            .map(|(pid, name, utime, stime, rss_kb)| {
                let cpu = match self.prev.get(&pid) {
                    Some(&(pu, ps)) if dt_per_core > 0.0 => {
                        let ticks = utime.saturating_sub(pu) + stime.saturating_sub(ps);
                        (ticks as f64 / dt_per_core * 100.0) as f32
                    }
                    _ => 0.0,
                };
                Proc {
                    name,
                    cpu,
                    mem: (rss_kb / mem_total_kb) as f32,
                }
            })
            .collect();
        // Step 4: the current sample becomes the reference, then sort in
        // decreasing order by the chosen criterion (see `rank`).
        // `self.prev = now` *moves* the table: `now` can no longer be used
        // afterwards, with no copy at all.
        self.prev_total = total;
        self.prev_cores = cores;
        self.prev = now;
        self.all = procs;
        self.rank()
    }

    /// Sorts the processes of the last sample in decreasing order by the
    /// chosen criterion and keeps the first three as the displayed rows;
    /// true if they changed.
    fn rank(&mut self) -> bool {
        let by_cpu = self.by_cpu;
        let key = |p: &Proc| if by_cpu { p.cpu } else { p.mem };
        self.all.sort_by(|a, b| key(b).total_cmp(&key(a)));
        let rows: Vec<Proc> = self.all.iter().take(3).cloned().collect();
        let changed = rows != self.rows;
        self.rows = rows;
        changed
    }
}

/// Sampled every 3 s: walking the whole of `/proc` costs more than the
/// other samples.
impl DockApp for Top {
    fn app_id(&self) -> String {
        "waystep-top".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(3))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    // The click changes the criterion and sorts the last sample again at
    // once: the title and the list change together.
    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.by_cpu = !self.by_cpu;
        self.rank();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.text(
            "TOP",
            7.5,
            true,
            color::DIM,
            INNER.x,
            20.0,
            11.0,
            Align::Left,
        );
        g.text(
            if self.by_cpu { "CPU" } else { "MEM" },
            7.5,
            true,
            color::INK,
            INNER.x + 20.0,
            INNER.w - 20.0,
            11.0,
            Align::Right,
        );
        // One row per process: name on the left (truncated if too long),
        // colored percentage on the right. Empty list: "…" in the center.
        for (i, p) in self.rows.iter().enumerate() {
            let y = 22.0 + 13.0 * i as f32;
            let pct = if self.by_cpu { p.cpu } else { p.mem * 100.0 };
            g.text(
                &p.name,
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w - 28.0,
                y,
                Align::Left,
            );
            g.text(
                &format!("{:.0}%", pct),
                7.0,
                true,
                level_color(pct / 100.0),
                INNER.x + INNER.w - 27.0,
                27.0,
                y,
                Align::Right,
            );
        }
        if self.rows.is_empty() {
            g.text(
                "…",
                10.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                34.0,
                Align::Center,
            );
        }
    }
}

// Tests: parsing `/proc/<pid>/stat` on a real line whose name contains a
// space, counting cores, then ranking over two successive samples of a fake
// `/proc` with two processes.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::fixture;

    const STAT_A: &str = "1234 (mon app) S 1 1 1 0 -1 4194560 1 0 0 0 120 40 0 0 20 0 1 0 5678 30000000 512 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n";

    #[test]
    fn proc_stat_is_parsed_even_with_spaces_and_parens() {
        let (name, utime, stime) = parse_proc_stat(STAT_A).unwrap();
        assert_eq!(name, "mon app");
        assert_eq!(utime, 120);
        assert_eq!(stime, 40);
        assert_eq!(parse_proc_stat("1234 (x) S"), None);
        assert_eq!(parse_proc_stat(""), None);
    }

    #[test]
    fn cores_are_counted() {
        let stat = "cpu  1 1 1 1 1 1 1 1\ncpu0 1 1 1 1 1 1 1 1\ncpu1 1 1 1 1 1 1 1 1\nintr 0\n";
        assert_eq!(core_count(stat), 2);
        assert_eq!(core_count(""), 1);
    }

    #[test]
    fn top_processes_are_ranked() {
        let sys = fixture(
            "top",
            &[
                ("proc/stat", "cpu  200 0 0 700 0 0 0 0 0 0\ncpu0 100 0 0 350 0 0 0 0 0 0\ncpu1 100 0 0 350 0 0 0 0 0 0\nintr 0\n"),
                ("proc/meminfo", "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\n"),
                ("proc/1234/stat", STAT_A),
                ("proc/1235/stat", "1235 (autre) S 1 1 1 0 -1 4194560 1 0 0 0 20 5 0 0 20 0 1 0 5678 12000000 205 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n"),
            ],
        );
        let mut t = Top::new(sys.clone());
        t.sample();
        assert_eq!(t.rows.len(), 2, "first reading: zero cpu, sorted by memory");
        assert_eq!(t.rows[0].name, "mon app");
        assert!(t.rows[0].mem > t.rows[1].mem);

        // Second sample: CPU time advanced for both processes.
        std::fs::write(
            sys.path("proc/stat"),
            "cpu  400 0 0 800 0 0 0 0 0 0\ncpu0 200 0 0 400 0 0 0 0 0 0\ncpu1 200 0 0 400 0 0 0 0 0 0\nintr 0\n",
        )
        .unwrap();
        std::fs::write(
            sys.path("proc/1234/stat"),
            "1234 (mon app) S 1 1 1 0 -1 4194560 1 0 0 0 220 60 0 0 20 0 1 0 5678 30000000 512 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            sys.path("proc/1235/stat"),
            "1235 (autre) S 1 1 1 0 -1 4194560 1 0 0 0 40 10 0 0 20 0 1 0 5678 12000000 205 18446744073709551615 1 1 0 0 0 0 4612 0 0 0 0 17 0 0 0 0 0 0\n",
        )
        .unwrap();
        assert!(t.sample());
        assert_eq!(t.rows[0].name, "mon app");
        assert!(t.rows[0].cpu > t.rows[1].cpu);

        // Sort by memory on click.
        assert!(t.on_click(0.0, 0.0, 0x110));
        assert!(!t.by_cpu);
        t.sample();
        assert_eq!(t.rows[0].name, "mon app");
    }

    #[test]
    fn a_click_sorts_again_at_once() {
        // "busy" leads by CPU, "big" by memory: the click swaps them
        // without waiting for the next sample.
        let mut t = Top::new(fixture("topclick", &[]));
        let proc = |name: &str, cpu, mem| Proc {
            name: name.into(),
            cpu,
            mem,
        };
        t.all = vec![proc("big", 1.0, 0.5), proc("busy", 90.0, 0.01)];
        t.rank();
        assert_eq!(t.rows[0].name, "busy");
        t.on_click(0.0, 0.0, 0x110);
        assert_eq!(t.rows[0].name, "big");
        t.on_click(0.0, 0.0, 0x110);
        assert_eq!(t.rows[0].name, "busy");
    }
}
