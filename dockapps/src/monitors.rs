// SPDX-License-Identifier: GPL-3.0-or-later
//! System monitors: CPU, memory, load, disks, network, battery,
//! temperature. Vector-drawn Rust rewrites of the classic Window Maker
//! dock-apps (wmcpuload, wmmemload, wmmon, wmfsm, wmnet, wmbattery,
//! wmgtemp).
//!
//! # Place in the whole
//!
//! Every monitor follows the same pattern, which is worth spotting once:
//!
//! 1. a structure that keeps the state (last sample, history for the
//!    graph, display choice) and a `TextRenderer` for text;
//! 2. a `sample` (or `update`) method that re-reads `/proc` or `/sys` through
//!    the `sources` module and updates the state;
//! 3. an implementation of the `DockApp` trait (defined in the
//!    `waystep-dockapp` SDK): `interval` sets the sampling period, `tick` calls
//!    `sample` and says whether a redraw is needed, `on_click` switches view,
//!    `draw` draws the tile with a `Painter`.
//!
//! The SDK calls these methods from its event loop (calloop): a timer fires
//! `tick` every `interval`, the compositor forwards the clicks, and `draw` is
//! called when the tile must be redrawn. The dock-app never has to manage
//! time or the Wayland connection itself.
//!
//! Drawing coordinates are in *points* (pt) on a tile 64 pt on a side; the
//! `Painter` converts them to pixels according to the *scale* of the output
//! (1×, 1.5×, 2×…), which keeps the drawing sharp on a HiDPI screen.
//!
//! The binaries `waystep-cpu`, `waystep-mem`, `waystep-load`, `waystep-disk`,
//! `waystep-net`, `waystep-battery` and `waystep-temp` each build one of
//! these types.
//!
//! # Rust notions met here
//!
//! - `impl DockApp for Cpu`: a trait is a contract (close to an
//!   interface); the SDK only knows `DockApp` and can therefore run any of
//!   these structures. Methods that are not overridden (`on_click` for
//!   `Memory`, for example) keep their default behavior.
//! - `&self` / `&mut self`: a method that reads the state borrows it
//!   immutably, a method that modifies it (`tick`, `draw`) borrows it
//!   mutably. Rust forbids holding a mutable borrow and any other borrow of
//!   the same data at the same time, which removes a whole class of bugs.
//! - `let Some(x) = … else { return; }`: early exit when a piece of data is
//!   missing (no sensor, unreadable file); the rest of the code works on a
//!   safe value.
//! - Struct update syntax `Area { h: 27.0, ..GRAPH }`: a copy of `GRAPH`
//!   where only some fields change.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Area, History, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::{
    i18n::Lang,
    sources::{self, Battery, BatteryStatus, CpuTimes, Iface, Mem, Sys, Temp},
};

/// Header row: vertical center, then the graph area below it.
///
/// These two constants define the layout shared by the monitors that have a
/// graph: a label and a value at the top, a history below, across the whole
/// usable width of the screen (`INNER`).
/// The graph is 50 pt wide, i.e. 50 samples at one 1 pt column each.
const HEADER_Y: f32 = 12.5;
const GRAPH: Area = Area {
    x: INNER.x,
    y: 20.0,
    w: INNER.w,
    h: 37.0,
};

/// Common header: discreet label on the left, bold value on the right.
///
/// `g: &mut Painter`: the function borrows the painter mutably for the
/// duration of the call; the caller gets it back afterwards. The value's
/// color acts as an alert (green, amber, red depending on the level).
pub(crate) fn header(g: &mut Painter, label: &str, value: &str, value_color: Rgba) {
    g.text(
        label,
        7.5,
        false,
        color::DIM,
        INNER.x,
        26.0,
        HEADER_Y,
        Align::Left,
    );
    g.text(
        value,
        11.0,
        true,
        value_color,
        INNER.x + 16.0,
        INNER.w - 16.0,
        HEADER_Y,
        Align::Right,
    );
}

/// Discreet centered label, at the largest size that fits the width.
fn note(g: &mut Painter, text: &str, center_y: f32) {
    let size = g.fitting_size(text, &[7.5, 6.5, 5.5], false, INNER.w);
    g.text(
        text,
        size,
        false,
        color::DIM,
        INNER.x,
        INNER.w,
        center_y,
        Align::Center,
    );
}

/// Fraction (0 to 1) formatted as a whole percentage, clamped to 0–100 %.
fn percent(fraction: f32) -> String {
    format!("{:.0}%", (fraction * 100.0).clamp(0.0, 100.0))
}

// --- CPU (wmcpuload, wmcore) -------------------------------------------------

/// CPU usage: history, or one gauge per core after a click.
///
/// `prev` keeps the counters of the previous sample (total and per core):
/// usage is a difference between two samples, so two are needed before
/// there is a value. `None` at the very first sample.
pub struct Cpu {
    text: TextRenderer,
    sys: Sys,
    prev: Option<(CpuTimes, Vec<CpuTimes>)>,
    usage: f32,
    cores: Vec<f32>,
    history: History,
    per_core: bool,
}

impl Cpu {
    /// Creates the monitor and takes a first sample, which only serves as a
    /// reference (usage at 0 until the next `tick`).
    pub fn new(sys: Sys) -> Self {
        let mut cpu = Cpu {
            text: TextRenderer::new(),
            sys,
            prev: None,
            usage: 0.0,
            cores: Vec::new(),
            history: History::new(GRAPH.w as usize),
            per_core: false,
        };
        cpu.sample();
        cpu
    }

    /// Re-reads `/proc/stat` and computes usage since the previous sample,
    /// in total and per core.
    ///
    /// If reading fails, the previous state is kept as is. A core that
    /// appeared since the last sample (absent from `prev_cores`) counts as 0.
    pub fn sample(&mut self) {
        let Some(text) = self.sys.read("proc/stat") else {
            return;
        };
        let (Some(all), cores) = sources::parse_stat(&text) else {
            return;
        };
        // With a previous sample: compute the rates and feed the graph.
        // Without: only size the list of cores. `&self.prev` borrows the
        // content without moving it, since it is replaced right after;
        // `*prev_all` copies the borrowed value (`CpuTimes` is
        // `Copy`).
        if let Some((prev_all, prev_cores)) = &self.prev {
            self.usage = sources::cpu_usage(*prev_all, all);
            self.cores = cores
                .iter()
                .enumerate()
                .map(|(i, now)| {
                    prev_cores
                        .get(i)
                        .map_or(0.0, |p| sources::cpu_usage(*p, *now))
                })
                .collect();
            self.history.push(self.usage);
        } else {
            self.cores = vec![0.0; cores.len()];
        }
        self.prev = Some((all, cores));
    }
}

/// Sampled every second; a click toggles between the history graph and
/// the per-core gauges.
impl DockApp for Cpu {
    fn app_id(&self) -> String {
        "waystep-cpu".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.per_core = !self.per_core;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        header(&mut g, "CPU", &percent(self.usage), level_color(self.usage));
        if !self.per_core || self.cores.is_empty() {
            g.graph(GRAPH, self.history.iter(), color::INK, true);
            return;
        }
        // One vertical gauge per core; beyond 50 cores, a one-point column
        // each for the first 50.
        let n = self.cores.len().min(GRAPH.w as usize);
        let slot = (GRAPH.w / n as f32).floor().max(1.0);
        let gap = if slot >= 3.0 { 1.0 } else { 0.0 };
        let left = GRAPH.x + ((GRAPH.w - slot * n as f32 + gap) / 2.0).floor();
        for (i, usage) in self.cores.iter().take(n).enumerate() {
            g.vbar(
                left + i as f32 * slot,
                GRAPH.y,
                slot - gap,
                GRAPH.h,
                *usage,
                level_color(*usage),
            );
        }
    }
}

// --- Memory (wmmemload) ------------------------------------------------------

/// Memory and swap: two "label, percentage, gauge" rows.
///
/// No history here: only the last sample matters. `mem` is `None` if
/// `/proc/meminfo` is unreadable; the tile then shows "—".
pub struct Memory {
    text: TextRenderer,
    sys: Sys,
    mem: Option<Mem>,
}

impl Memory {
    /// Creates the monitor and takes a first sample.
    pub fn new(sys: Sys) -> Self {
        let mut m = Memory {
            text: TextRenderer::new(),
            sys,
            mem: None,
        };
        m.sample();
        m
    }

    /// Samples memory; returns true if the display changes.
    ///
    /// The *displayed texts* (rounded percentages) are compared, not the raw
    /// values: memory moves by a few KiB all the time, and redrawing for an
    /// invisible difference would waste CPU. The `shown` closure computes
    /// what would be displayed for a given sample.
    pub fn sample(&mut self) -> bool {
        let mem = self
            .sys
            .read("proc/meminfo")
            .and_then(|t| sources::parse_meminfo(&t));
        let shown = |m: &Option<Mem>| {
            m.map(|m| (percent(m.used_fraction()), m.swap_fraction().map(percent)))
        };
        let changed = shown(&mem) != shown(&self.mem);
        self.mem = mem;
        changed
    }
}

/// Sampled every 2 s, redrawn only if a percentage changes. No
/// `on_click`: the trait's default behavior (ignore) applies.
impl DockApp for Memory {
    fn app_id(&self) -> String {
        "waystep-mem".into()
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
        // One row = label, value, gauge. Written as a local closure so the
        // code is not repeated for MEM and SWAP. The `Painter` is passed as a
        // parameter rather than captured: a closure that captured it mutably
        // would keep it borrowed until its last use. Without swap, the row
        // shows "—" and an empty gauge.
        let row = |g: &mut Painter, y: f32, label: &str, fraction: Option<f32>| {
            let value = fraction.map_or("—".to_owned(), percent);
            g.text(label, 7.5, false, color::DIM, INNER.x, 28.0, y, Align::Left);
            g.text(
                &value,
                10.0,
                true,
                color::INK,
                INNER.x + 20.0,
                INNER.w - 20.0,
                y,
                Align::Right,
            );
            let f = fraction.unwrap_or(0.0);
            g.bar(INNER.x, y + 7.5, INNER.w, 6.0, f, level_color(f));
        };
        let used = self.mem.map(|m| m.used_fraction());
        let swap = self.mem.and_then(|m| m.swap_fraction());
        row(&mut g, 13.0, "MEM", used);
        row(&mut g, 38.0, "SWAP", swap);
    }
}

// --- Load average (wmmon) ----------------------------------------------------

/// Load average: 1-minute value in the header, its history as a graph,
/// and the 5- and 15-minute averages at the bottom.
///
/// The history stores the raw load (not a fraction); it is only brought
/// back to 0–1 when drawing, which allows the scale to change if a peak
/// exceeds the number of CPUs.
pub struct Load {
    text: TextRenderer,
    sys: Sys,
    load: Option<[f32; 3]>,
    /// Number of CPUs: a load equal to this number fills the graph.
    cpus: usize,
    history: History,
}

impl Load {
    /// Counts the CPUs once and for all, from the number of `cpuN` lines in
    /// `/proc/stat` (at least 1, so there is never a division by zero),
    /// then takes a first sample.
    pub fn new(sys: Sys) -> Self {
        let cpus = sys
            .read("proc/stat")
            .map(|t| sources::parse_stat(&t).1.len())
            .unwrap_or(0)
            .max(1);
        let mut l = Load {
            text: TextRenderer::new(),
            sys,
            load: None,
            cpus,
            history: History::new(GRAPH.w as usize),
        };
        l.sample();
        l
    }

    /// Re-reads `/proc/loadavg` and adds the 1-minute load to the history.
    pub fn sample(&mut self) {
        self.load = self
            .sys
            .read("proc/loadavg")
            .and_then(|t| sources::parse_loadavg(&t));
        if let Some(l) = self.load {
            self.history.push(l[0]);
        }
    }
}

/// Sampled every 5 s: the kernel only recomputes the load average about
/// every 5 s anyway.
impl DockApp for Load {
    fn app_id(&self) -> String {
        "waystep-load".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(5))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some([one, five, fifteen]) = self.load else {
            header(&mut g, "LOAD", "—", color::INK);
            return;
        };
        // The alert color depends on the load *per CPU*: 2.0 is saturation
        // on 2 cores, but not much on 16.
        let saturation = one / self.cpus as f32;
        header(
            &mut g,
            "LOAD",
            &format!("{one:.2}"),
            level_color(saturation),
        );
        // Graph scale: the number of CPUs fills the height, unless a recent
        // peak exceeds it.
        let top = (self.cpus as f32).max(self.history.max());
        let area = Area { h: 27.0, ..GRAPH };
        g.graph(area, self.history.iter().map(|v| v / top), color::INK, true);
        g.text(
            &format!("{five:.2}  {fifteen:.2}"),
            7.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            52.5,
            Align::Center,
        );
    }
}

// --- Disks (wmfsm) -----------------------------------------------------------

/// Usage of one mount point at a time; a click moves to the next one.
///
/// `current` is the index of the displayed mount point in `mounts`.
pub struct Disk {
    text: TextRenderer,
    lang: Lang,
    mounts: Vec<PathBuf>,
    current: usize,
    usage: Option<sources::DiskUsage>,
}

impl Disk {
    /// `mounts`: mount points to display (click to move to the next).
    /// Empty list: every mounted disk partition ([`disk_mounts`]).
    pub fn new(mounts: Vec<PathBuf>, lang: Lang) -> Self {
        let mounts = if mounts.is_empty() {
            default_mounts()
        } else {
            mounts
        };
        let mut d = Disk {
            text: TextRenderer::new(),
            lang,
            mounts,
            current: 0,
            usage: None,
        };
        d.sample();
        d
    }

    /// Samples the usage of the current mount point; true if it changed
    /// (down to the byte, which is rare every 10 s on a quiet
    /// disk).
    pub fn sample(&mut self) -> bool {
        let usage = self
            .mounts
            .get(self.current)
            .and_then(|m| sources::disk_usage(m));
        let changed = usage != self.usage;
        self.usage = usage;
        changed
    }
}

/// Default mount points: every mounted disk partition ([`disk_mounts`]
/// on the real root).
fn default_mounts() -> Vec<PathBuf> {
    disk_mounts(&Sys::default())
}

/// Mount points watched without arguments: `/` first, then every other
/// mounted disk partition of `/proc/mounts` (`/boot`, `/home`, a Windows
/// partition…), in table order. Only devices under `/dev/` are kept: a
/// network share could block the tile when its server is gone. A device
/// mounted at several places (bind mounts, btrfs subvolumes) is listed
/// once, at its first mount point, since they all show the same usage.
pub fn disk_mounts(sys: &Sys) -> Vec<PathBuf> {
    let mut mounts = vec![PathBuf::from("/")];
    let Some(table) = sys.read("proc/mounts") else {
        return mounts;
    };
    let volumes = crate::mounts::parse_mounts(&table);
    let mut devices: Vec<&str> = volumes
        .iter()
        .filter(|v| v.target == "/")
        .map(|v| v.device.as_str())
        .collect();
    for v in &volumes {
        if !v.device.starts_with("/dev/") || devices.contains(&v.device.as_str()) {
            continue;
        }
        devices.push(&v.device);
        mounts.push(PathBuf::from(&v.target));
    }
    mounts
}

/// Sampled every 10 s; the click does nothing if there is only one mount
/// point (returns `false`: no redraw).
impl DockApp for Disk {
    fn app_id(&self) -> String {
        "waystep-disk".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        if self.mounts.len() < 2 {
            return false;
        }
        self.current = (self.current + 1) % self.mounts.len();
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Mount point name at the top, percentage and gauge in the middle,
        // free space at the bottom. Without a sample (nonexistent path), only
        // "—" replaces the percentage.
        let name = self
            .mounts
            .get(self.current)
            .map(|m| m.display().to_string())
            .unwrap_or_default();
        note(&mut g, &name, 12.5);
        let Some(usage) = self.usage else {
            g.text(
                "—",
                14.0,
                true,
                color::INK,
                INNER.x,
                INNER.w,
                27.0,
                Align::Center,
            );
            return;
        };
        let f = usage.used_fraction();
        g.text(
            &percent(f),
            14.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            27.0,
            Align::Center,
        );
        g.bar(INNER.x, 37.0, INNER.w, 6.0, f, level_color(f));
        let free = format!(
            "{} {}",
            sources::human(usage.available as f64),
            self.lang.free()
        );
        note(&mut g, &free, 51.0);
    }
}

// --- Network (wmnet, wmnd) ---------------------------------------------------

/// Throughput of a network interface: receive, transmit and history of the
/// total.
///
/// `prev` is both the previous sample (to compute the rate) and the
/// displayed interface; `None` means that no interface was found.
/// `names` lists the available interfaces (excluding `lo`) for moving to the
/// next one on click.
///
/// Unlike the other monitors, `Net` does not implement `DockApp`
/// itself: [`NetApp`] wraps it and measures the elapsed time.
/// `Net` thus remains testable with durations chosen by the test.
pub struct Net {
    text: TextRenderer,
    sys: Sys,
    lang: Lang,
    /// Interface forced (argument or click); otherwise the most active one.
    wanted: Option<String>,
    prev: Option<Iface>,
    /// Rates in bytes per second.
    rx_rate: f64,
    tx_rate: f64,
    history: History,
    names: Vec<String>,
}

impl Net {
    /// `wanted`: interface requested on the command line, or `None` to
    /// follow the most active one. The first sample only serves as a
    /// reference (rates at 0).
    pub fn new(sys: Sys, wanted: Option<String>, lang: Lang) -> Self {
        let mut n = Net {
            text: TextRenderer::new(),
            sys,
            lang,
            wanted,
            prev: None,
            rx_rate: 0.0,
            tx_rate: 0.0,
            history: History::new(INNER.w as usize),
            names: Vec::new(),
        };
        n.update(0.0);
        n
    }

    /// Samples the counters; `elapsed`: seconds since the previous sample.
    ///
    /// The rate is only computed if the previous sample is about the same
    /// interface and time has passed; otherwise (first sample, interface
    /// change, zero `elapsed`) it is reset to 0 and nothing is added to the
    /// history. A requested interface that disappeared gives
    /// `prev = None`, hence the "no network" display.
    pub fn update(&mut self, elapsed: f64) {
        let ifaces = self
            .sys
            .read("proc/net/dev")
            .map(|t| sources::parse_net_dev(&t))
            .unwrap_or_default();
        self.names = ifaces
            .iter()
            .filter(|i| i.name != "lo")
            .map(|i| i.name.clone())
            .collect();
        // Choose the interface: the requested one if it exists, otherwise the
        // most active one. `.cloned()` copies the found `Iface`, because
        // `ifaces` (which it is borrowed from) goes away at the end of the
        // function while it is kept in `self.prev`.
        let now = match &self.wanted {
            Some(name) => ifaces.iter().find(|i| &i.name == name),
            None => sources::busiest_iface(&ifaces),
        }
        .cloned();
        // `match` on a pair: both `Option`s are handled at once. The
        // `if …` guard after the pattern adds a condition; `_` covers all
        // the other cases.
        match (&self.prev, &now) {
            (Some(prev), Some(now)) if prev.name == now.name && elapsed > 0.0 => {
                // A counter going backwards (interface reset) gives 0, not a spike.
                self.rx_rate = now.rx.saturating_sub(prev.rx) as f64 / elapsed;
                self.tx_rate = now.tx.saturating_sub(prev.tx) as f64 / elapsed;
                self.history.push((self.rx_rate + self.tx_rate) as f32);
            }
            _ => {
                self.rx_rate = 0.0;
                self.tx_rate = 0.0;
            }
        }
        self.prev = now;
    }
}

/// Text sizes tried for the network rates, largest first.
const RATE_SIZES: [f32; 4] = [9.5, 8.0, 7.0, 6.0];

/// Network dock-app with its sampling clock.
///
/// `Instant` is a monotonic clock (it does not go back if the system time
/// changes): the real time between two `tick`s is measured instead of
/// assuming exactly 1 s, because the timer can fall behind.
pub struct NetApp {
    pub net: Net,
    last: Instant,
}

impl NetApp {
    /// Wraps `net` and starts the clock now.
    pub fn new(net: Net) -> Self {
        NetApp {
            net,
            last: Instant::now(),
        }
    }
}

impl DockApp for NetApp {
    fn app_id(&self) -> String {
        "waystep-net".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        let now = Instant::now();
        self.net.update(now.duration_since(self.last).as_secs_f64());
        self.last = now;
        true
    }

    // Click: move to the next interface in `names` (wrapping around), make
    // it the requested interface, then start over (history cleared, first
    // reference sample), since the rates of the old interface no longer
    // make sense.
    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        let net = &mut self.net;
        if net.names.len() < 2 {
            return false;
        }
        let current = net.prev.as_ref().map(|i| i.name.as_str());
        let next = net
            .names
            .iter()
            .position(|n| Some(n.as_str()) == current)
            .map_or(0, |i| (i + 1) % net.names.len());
        net.wanted = Some(net.names[next].clone());
        net.prev = None;
        net.history = History::new(INNER.w as usize);
        net.update(0.0);
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.net.draw(canvas, scale);
    }
}

impl Net {
    /// Draws the network tile: interface name, download and upload rates
    /// with their arrows, then a graph of the total rate.
    ///
    /// Public method of `Net` (not of `NetApp`): the gallery
    /// (`examples/gallery.rs`) can thus draw a hand-fed `Net`, without going
    /// through the clock of `NetApp`.
    pub fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(iface) = &self.prev else {
            note(&mut g, self.lang.no_network(), 32.0);
            return;
        };
        note(&mut g, &iface.name, 11.5);
        // Receive (down arrow) then transmit (up arrow).
        let x = INNER.x + 1.0;
        g.polygon(&[(x, 20.0), (x + 6.0, 20.0), (x + 3.0, 25.0)], color::INK);
        // In bits per second, the unit of network speeds; the size shrinks
        // for the longest values ("940 Mb/s").
        let (rx, tx) = (
            sources::bit_rate(self.rx_rate),
            sources::bit_rate(self.tx_rate),
        );
        let w = INNER.w - 9.0;
        let size = |g: &mut Painter, s: &str| g.fitting_size(s, &RATE_SIZES, true, w);
        let rx_size = size(&mut g, &rx);
        let tx_size = size(&mut g, &tx);
        g.text(
            &rx,
            rx_size,
            true,
            color::INK,
            x + 8.0,
            INNER.w - 9.0,
            22.5,
            Align::Right,
        );
        g.polygon(&[(x, 36.0), (x + 6.0, 36.0), (x + 3.0, 31.0)], color::AMBER);
        g.text(
            &tx,
            tx_size,
            true,
            color::AMBER,
            x + 8.0,
            INNER.w - 9.0,
            33.5,
            Align::Right,
        );
        // Total rate, scaled to the recent peak (at least 1 KiB/s).
        let top = self.history.max().max(1024.0);
        let area = Area {
            y: 41.0,
            h: 16.0,
            ..GRAPH
        };
        g.graph(area, self.history.iter().map(|v| v / top), color::INK, true);
    }
}

// --- Battery (wmbattery) -----------------------------------------------------

/// Battery level and state, drawn as a cell that fills up.
///
/// `battery` is `None` on a machine without a battery (desktop): the
/// tile then shows "mains" (AC power).
pub struct BatteryApp {
    text: TextRenderer,
    sys: Sys,
    lang: Lang,
    battery: Option<Battery>,
}

impl BatteryApp {
    /// Creates the dock-app and reads the battery once.
    pub fn new(sys: Sys, lang: Lang) -> Self {
        let mut b = BatteryApp {
            text: TextRenderer::new(),
            sys,
            lang,
            battery: None,
        };
        b.sample();
        b
    }

    /// Re-reads the battery; true if the percentage or the state changed.
    pub fn sample(&mut self) -> bool {
        let battery = sources::read_battery(&self.sys);
        let changed = battery != self.battery;
        self.battery = battery;
        changed
    }
}

/// Color of a battery level: the alert comes when it is low.
fn battery_color(percent: u8) -> Rgba {
    match percent {
        0..=10 => color::RED,
        11..=30 => color::AMBER,
        _ => color::GREEN,
    }
}

/// Sampled every 10 s, redrawn only on change. No
/// click.
impl DockApp for BatteryApp {
    fn app_id(&self) -> String {
        "waystep-battery".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Battery body and its terminal.
        let (x, y, w, h) = (13.0, 10.0, 34.0, 18.0);
        g.rect(x, y, w, h, color::DIM);
        g.rect(x + w, y + 5.0, 3.0, h - 10.0, color::DIM);
        g.rect(x + 1.5, y + 1.5, w - 3.0, h - 3.0, color::SCREEN);

        let Some(battery) = self.battery else {
            // Desktop machine: no battery, mains power.
            g.text(
                "—",
                13.0,
                true,
                color::DIM,
                INNER.x,
                INNER.w,
                39.0,
                Align::Center,
            );
            note(&mut g, self.lang.mains(), 52.0);
            return;
        };
        // Fill proportional to the level, in the alert color, then a
        // lightning bolt if the battery is charging, percentage and state as text.
        let c = battery_color(battery.percent);
        let inner = w - 6.0;
        g.rect(
            x + 3.0,
            y + 3.0,
            inner * battery.percent as f32 / 100.0,
            h - 6.0,
            c,
        );
        if battery.status == BatteryStatus::Charging {
            // Charging bolt drawn over the level.
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            g.polygon(
                &[
                    (cx + 2.5, cy - 7.5),
                    (cx - 4.5, cy + 1.0),
                    (cx - 0.5, cy + 1.0),
                    (cx - 2.5, cy + 7.5),
                    (cx + 4.5, cy - 1.0),
                    (cx + 0.5, cy - 1.0),
                ],
                Rgba::rgb(255, 255, 255),
            );
        }
        g.text(
            &format!("{}%", battery.percent),
            13.0,
            true,
            c,
            INNER.x,
            INNER.w,
            39.0,
            Align::Center,
        );
        let status = match battery.status {
            BatteryStatus::Charging => self.lang.charging(),
            BatteryStatus::Discharging => self.lang.discharging(),
            BatteryStatus::Full => self.lang.full(),
            BatteryStatus::Idle => self.lang.plugged(),
        };
        note(&mut g, status, 52.0);
    }
}

// --- Temperature (wmgtemp) ---------------------------------------------------

/// Temperature of the main sensor (see `sources::main_temp`), with its
/// history and the chip name.
pub struct Temperature {
    text: TextRenderer,
    sys: Sys,
    lang: Lang,
    temp: Option<Temp>,
    history: History,
}

/// Graph range, in °C.
const TEMP_MIN: f32 = 30.0;
const TEMP_MAX: f32 = 100.0;

impl Temperature {
    /// Creates the dock-app and takes a first sample.
    pub fn new(sys: Sys, lang: Lang) -> Self {
        let mut t = Temperature {
            text: TextRenderer::new(),
            sys,
            lang,
            temp: None,
            history: History::new(GRAPH.w as usize),
        };
        t.sample();
        t
    }

    /// Re-reads all sensors and keeps the main one. The history stores the
    /// position within the 30–100 °C range (0 to 1); an out-of-range value
    /// is clamped by `History` (below 0) and by the graph
    /// (above 1).
    pub fn sample(&mut self) {
        let temps = sources::read_temps(&self.sys);
        self.temp = sources::main_temp(&temps).cloned();
        if let Some(t) = &self.temp {
            self.history
                .push((t.celsius - TEMP_MIN) / (TEMP_MAX - TEMP_MIN));
        }
    }
}

/// Alert color of a temperature: amber from 70 °C, red from 85 °C.
fn temp_color(celsius: f32) -> Rgba {
    if celsius >= 85.0 {
        color::RED
    } else if celsius >= 70.0 {
        color::AMBER
    } else {
        color::GREEN
    }
}

/// Sampled every 2 s; no click.
impl DockApp for Temperature {
    fn app_id(&self) -> String {
        "waystep-temp".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(temp) = &self.temp else {
            header(&mut g, "TEMP", "—", color::DIM);
            note(&mut g, self.lang.no_sensor(), 36.0);
            return;
        };
        let c = temp_color(temp.celsius);
        header(&mut g, "TEMP", &format!("{:.0}°", temp.celsius), c);
        let area = Area { h: 27.0, ..GRAPH };
        g.graph(area, self.history.iter(), c, true);
        note(&mut g, &temp.chip, 52.5);
    }
}

// Tests: each monitor is built on a fake `/proc`/`/sys` tree, the files are
// modified between two samples to simulate time passing, then the tile is
// drawn and the color of chosen pixels is read.
// This checks both the computation (rates, scales) and the layout, at
// several scales (`SCALES`). The expected colors are those of the SDK
// palette (`color::INK`, `TRACK`, `GREEN`…), written as RGB.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, render, rgb, SCALES};

    const STAT_A: &str = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\ncpu1 50 0 50 350 50 0 0 0 0 0\n";
    const STAT_B: &str = "cpu  200 0 150 800 150 0 0 0 0 0\ncpu0 150 0 100 350 50 0 0 0 0 0\ncpu1 50 0 50 450 100 0 0 0 0 0\n";

    #[test]
    fn cpu_samples_and_draws() {
        let sys = fixture("cpu", &[("proc/stat", STAT_A)]);
        let mut cpu = Cpu::new(sys.clone());
        assert_eq!(cpu.usage, 0.0);
        std::fs::write(sys.path("proc/stat"), STAT_B).unwrap();
        assert!(cpu.tick());
        assert_eq!(cpu.usage, 0.5);
        assert_eq!(cpu.cores, vec![1.0, 0.0]);
        for scale in SCALES {
            let p = render(&mut cpu, scale);
            let s = scale as f32;
            // Last column of the graph: 50 % → lower half lit.
            let x = ((GRAPH.x + GRAPH.w - 0.5) * s) as u32;
            assert_eq!(
                rgb(&p, x, ((GRAPH.y + GRAPH.h - 2.0) * s) as u32),
                (130, 220, 255)
            );
            assert_eq!(rgb(&p, x, ((GRAPH.y + 2.0) * s) as u32), (46, 54, 64));
        }
        // Click: one gauge per core; the first is full (red), the second empty.
        assert!(cpu.on_click(0.0, 0.0, 0x110));
        let p = render(&mut cpu, 2.0);
        assert_eq!(rgb(&p, (GRAPH.x as u32 + 6) * 2, 60), (255, 110, 100));
        assert_eq!(rgb(&p, (GRAPH.x as u32 + 36) * 2, 60), (46, 54, 64));
    }

    // Guarantees that `tick` only asks for a redraw if a displayed
    // percentage changes, not for a variation of a few KiB.
    #[test]
    fn memory_redraws_only_when_the_display_changes() {
        let info = "MemTotal: 16000000 kB\nMemAvailable: 4000000 kB\nSwapTotal: 8000000 kB\nSwapFree: 6000000 kB\n";
        let sys = fixture("mem", &[("proc/meminfo", info)]);
        let mut mem = Memory::new(sys.clone());
        assert!(!mem.tick(), "nothing changed");
        // Variation invisible at 1 % precision: no redraw.
        std::fs::write(sys.path("proc/meminfo"), info.replace("4000000", "4000100")).unwrap();
        assert!(!mem.tick());
        std::fs::write(sys.path("proc/meminfo"), info.replace("4000000", "8000000")).unwrap();
        assert!(mem.tick());
        let p = render(&mut mem, 2.0);
        // MEM gauge at 50 %: left half filled (green), right half empty.
        assert_eq!(rgb(&p, 40, 46), (120, 230, 140));
        assert_eq!(rgb(&p, 100, 46), (46, 54, 64));
    }

    #[test]
    fn load_scales_to_the_cpu_count() {
        let sys = fixture(
            "load",
            &[
                ("proc/stat", STAT_A),
                ("proc/loadavg", "1.00 0.50 0.25 1/100 1\n"),
            ],
        );
        let mut load = Load::new(sys);
        assert_eq!(load.cpus, 2);
        assert_eq!(load.load, Some([1.0, 0.5, 0.25]));
        let p = render(&mut load, 2.0);
        // Load 1 on 2 CPUs: the most recent column rises to half height.
        let x = ((GRAPH.x + GRAPH.w) * 2.0) as u32 - 1;
        assert_eq!(rgb(&p, x, ((GRAPH.y + 26.0) * 2.0) as u32), (130, 220, 255));
        assert_eq!(rgb(&p, x, ((GRAPH.y + 2.0) * 2.0) as u32), (46, 54, 64));
    }

    // Rate = elapsed bytes / seconds, and a counter reset to zero
    // (interface restarted) must not produce a gigantic rate.
    #[test]
    fn net_rates_and_counter_reset() {
        let dev = |rx: u64, tx: u64| {
            format!("header\nheader\n    lo: 9 1 0 0 0 0 0 0 9 1 0 0 0 0 0 0\n  eth0: {rx} 5 0 0 0 0 0 0 {tx} 3 0 0 0 0 0 0\n")
        };
        let sys = fixture("net", &[("proc/net/dev", &dev(1000, 500))]);
        let mut net = Net::new(sys.clone(), None, Lang::Fr);
        std::fs::write(sys.path("proc/net/dev"), dev(1000 + 4096, 500 + 1024)).unwrap();
        net.update(2.0);
        assert_eq!((net.rx_rate, net.tx_rate), (2048.0, 512.0));
        // Counters reset to zero: zero rate, no spike.
        std::fs::write(sys.path("proc/net/dev"), dev(10, 10)).unwrap();
        net.update(1.0);
        assert_eq!((net.rx_rate, net.tx_rate), (0.0, 0.0));
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            net.draw(&mut p, scale);
            // Corner of the screen, away from text and graph: LCD background.
            let at = (8.5 * scale) as u32;
            assert_eq!(rgb(&p, at, at), (24, 28, 34), "scale {scale}");
        }
    }

    #[test]
    fn battery_states() {
        let sys = fixture(
            "batapp",
            &[
                ("sys/class/power_supply/BAT0/type", "Battery\n"),
                ("sys/class/power_supply/BAT0/capacity", "8\n"),
                ("sys/class/power_supply/BAT0/status", "Discharging\n"),
            ],
        );
        let mut b = BatteryApp::new(sys.clone(), Lang::Fr);
        assert_eq!(b.battery.unwrap().percent, 8);
        assert_eq!(battery_color(8), color::RED);
        assert_eq!(battery_color(25), color::AMBER);
        assert_eq!(battery_color(80), color::GREEN);
        assert!(!b.tick());
        std::fs::write(sys.path("sys/class/power_supply/BAT0/capacity"), "80\n").unwrap();
        assert!(b.tick());
        let p = render(&mut b, 2.0);
        // Level at 80 %: green on the left of the body, screen at the right end.
        assert_eq!(rgb(&p, 40, 38), (120, 230, 140));
        assert_eq!(rgb(&p, 86, 38), (24, 28, 34));
        // Without a battery: no panic, "secteur" display.
        let mut none = BatteryApp::new(fixture("nobatapp", &[]), Lang::Fr);
        assert!(none.battery.is_none());
        render(&mut none, 1.0);
    }

    #[test]
    fn temperature_with_and_without_sensor() {
        let sys = fixture(
            "tempapp",
            &[
                ("sys/class/hwmon/hwmon0/name", "k10temp\n"),
                ("sys/class/hwmon/hwmon0/temp1_input", "65000\n"),
                ("sys/class/hwmon/hwmon0/temp1_label", "Tctl\n"),
            ],
        );
        let mut t = Temperature::new(sys, Lang::Fr);
        assert_eq!(t.temp.as_ref().unwrap().celsius, 65.0);
        assert_eq!(temp_color(65.0), color::GREEN);
        assert_eq!(temp_color(75.0), color::AMBER);
        assert_eq!(temp_color(90.0), color::RED);
        let p = render(&mut t, 2.0);
        // 65 °C on 30..100: the recent column is lit at half height.
        let x = ((GRAPH.x + GRAPH.w) * 2.0) as u32 - 1;
        assert_eq!(rgb(&p, x, ((GRAPH.y + 26.0) * 2.0) as u32), (120, 230, 140));
        let mut none = Temperature::new(fixture("notempapp", &[]), Lang::Fr);
        assert!(none.temp.is_none());
        render(&mut none, 1.0);
    }

    #[test]
    fn disk_watches_every_mounted_partition_by_default() {
        // `/` is not first in the table, `/boot` and an NTFS partition
        // (fuseblk) are separate disks, `/home` a btrfs subvolume of the
        // root device, the NFS share and the tmpfs are left out.
        let sys = fixture(
            "diskmounts",
            &[(
                "proc/mounts",
                concat!(
                    "/dev/sda1 /boot vfat rw 0 0\n",
                    "/dev/sda3 / btrfs rw 0 0\n",
                    "tmpfs /tmp tmpfs rw 0 0\n",
                    "/dev/sda3 /home btrfs rw 0 0\n",
                    "/dev/nvme0n1p3 /mnt/Windows10Games fuseblk rw 0 0\n",
                    "server:/export /mnt/nfs nfs4 rw 0 0\n",
                ),
            )],
        );
        let paths: Vec<PathBuf> = ["/", "/boot", "/mnt/Windows10Games"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(disk_mounts(&sys), paths);
        // No mount table: `/` alone.
        assert_eq!(
            disk_mounts(&fixture("nodiskmounts", &[])),
            [PathBuf::from("/")]
        );
    }

    #[test]
    fn disk_cycles_through_mounts() {
        let mut d = Disk::new(vec![PathBuf::from("/"), PathBuf::from("/tmp")], Lang::Fr);
        assert!(d.usage.is_some());
        assert!(d.on_click(0.0, 0.0, 0x110));
        assert_eq!(d.current, 1);
        assert!(d.on_click(0.0, 0.0, 0x110));
        assert_eq!(d.current, 0);
        // A single mount point: the click does nothing.
        let mut one = Disk::new(vec![PathBuf::from("/")], Lang::Fr);
        assert!(!one.on_click(0.0, 0.0, 0x110));
        // Nonexistent path: "—" display without panic.
        let mut missing = Disk::new(vec![PathBuf::from("/does/not/exist")], Lang::Fr);
        assert!(missing.usage.is_none());
        for scale in SCALES {
            render(&mut d, scale);
            render(&mut missing, scale);
        }
    }
}
