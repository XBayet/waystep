// SPDX-License-Identifier: GPL-3.0-or-later
//! Wi-Fi signal, after wmWave: link quality read from
//! `/proc/net/wireless`, shown with the interface name and a percentage, a
//! history graph and a gauge; a click switches to the next interface.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-wave.rs` calls [`crate::launch`] with a
//! [`Wave`], optionally naming an interface. File access goes through
//! [`crate::sources::Sys`] (a configurable root, so tests can supply a fake
//! `/proc`). The `waystep_dockapp` SDK calls [`DockApp::tick`] every second
//! and redraws; the graph and the bar are SDK widgets (`History`,
//! `Painter::graph`, `Painter::vbar`).
//!
//! `/proc/net/wireless` is a kernel text file with two header lines, then
//! one line per wireless interface: name, status, link quality, signal
//! level, noise…
//!
//! ## Rust notions met here
//!
//! - let-else (`let Some(x) = … else { continue; }`) to skip lines that do
//!   not match.
//! - `parse::<f32>()`: the "turbofish" syntax names the target type of a
//!   generic function explicitly.
//! - `Iterator::nth`, `find`, `position`: searching in iterators.
//! - `const` values of a struct type (`Area { … }`), evaluated at compile
//!   time.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Area, History, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

use crate::sources::Sys;

/// Maximum quality in `/proc/net/wireless` (the classic /70 scale).
const LINK_MAX: f32 = 70.0;

/// Area of the history graph, under the name and the percentage.
const GRAPH: Area = Area {
    x: INNER.x,
    y: 19.0,
    w: INNER.w,
    h: 25.0,
};

/// Horizontal gauge of the current value, at the bottom.
const BAR: Area = Area {
    x: INNER.x,
    y: 49.0,
    w: INNER.w,
    h: 5.0,
};

/// Colour of a signal quality: the reverse of a load, a high value is
/// good — green from 60 %, amber from 35 %, red below.
pub fn signal_color(quality: f32) -> Rgba {
    if quality >= 0.6 {
        color::GREEN
    } else if quality >= 0.35 {
        color::AMBER
    } else {
        color::RED
    }
}

/// Quality of each interface, taken from `/proc/net/wireless`:
/// `(name, quality 0 to 1)`. The quality field reads "62." or "62/70".
pub fn parse_wireless(text: &str) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    // Skip the two header lines; each data line is "name: fields…".
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let mut fields = rest.split_ascii_whitespace();
        // Status, then link quality. "a/b" is normalised by its own
        // maximum, a bare "62." by the classic 70.
        let quality = match fields.nth(1) {
            Some(link) => {
                let v = if let Some((cur, max)) = link.split_once('/') {
                    let max = max.trim_end_matches('.').parse::<f32>().unwrap_or(LINK_MAX);
                    cur.parse::<f32>().unwrap_or(0.0) / max.max(1.0)
                } else {
                    link.trim_end_matches('.').parse::<f32>().unwrap_or(0.0) / LINK_MAX
                };
                v.clamp(0.0, 1.0)
            }
            None => 0.0,
        };
        out.push((name, quality));
    }
    out
}

/// Wi-Fi signal.
pub struct Wave {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Access to the system files, relative to a root.
    sys: Sys,
    /// Interface shown (the first one found by default).
    iface: Option<String>,
    /// All wireless interfaces seen at the last sample, for cycling.
    ifaces: Vec<String>,
    /// Name of the interface whose quality is shown, `None` before one is
    /// found.
    shown: Option<String>,
    /// Current quality, 0 to 1.
    quality: f32,
    /// Recent qualities, one per graph column (one per point of width).
    history: History,
}

impl Wave {
    /// Monitor reading from `sys`, on `iface` or the first interface, with
    /// a first sample taken at once.
    pub fn new(sys: Sys, iface: Option<String>) -> Self {
        let mut app = Wave {
            text: TextRenderer::new(),
            sys,
            iface,
            ifaces: Vec::new(),
            shown: None,
            quality: 0.0,
            history: History::new(GRAPH.w as usize),
        };
        app.sample();
        app
    }

    /// Samples the quality of the shown interface. If the file or the
    /// interface is missing, nothing changes.
    pub fn sample(&mut self) {
        let Some(text) = self.sys.read("proc/net/wireless") else {
            return;
        };
        let entries = parse_wireless(&text);
        self.ifaces = entries.iter().map(|(n, _)| n.clone()).collect();
        let entry = match &self.iface {
            Some(name) => entries.iter().find(|(n, _)| n == name),
            None => entries.first(),
        };
        if let Some((name, q)) = entry {
            self.shown = Some(name.clone());
            self.quality = *q;
            self.history.push(*q);
        }
    }

    /// Switches to the next interface (wrapping around) and samples it at
    /// once; returns `false` when there is nothing to switch to.
    pub fn next_iface(&mut self) -> bool {
        if self.ifaces.len() < 2 {
            return false;
        }
        let cur = self
            .iface
            .as_deref()
            .and_then(|n| self.ifaces.iter().position(|i| i == n))
            .unwrap_or(0);
        let next = (cur + 1) % self.ifaces.len();
        self.iface = Some(self.ifaces[next].clone());
        self.sample();
        true
    }

    /// Draws the interface name and the percentage, the history graph and
    /// the gauge for `quality`, coloured by signal level (tests, gallery).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, quality: f32) {
        let name = self.shown.clone().unwrap_or_else(|| "—".into());
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let c = signal_color(quality);
        let percent = format!("{}%", (quality * 100.0).round() as u32);
        crate::monitors::header(&mut g, &name, &percent, c);
        g.graph(GRAPH, self.history.iter(), c, true);
        g.bar(BAR.x, BAR.y, BAR.w, BAR.h, quality, c);
    }
}

/// The SDK contract: identity, one-second period, sampling, clicks,
/// drawing.
impl DockApp for Wave {
    fn app_id(&self) -> String {
        "waystep-wave".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    /// Left click (Linux `BTN_LEFT` = 0x110) cycles through interfaces.
    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        if button == 0x110 {
            self.next_iface()
        } else {
            false
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let q = self.quality;
        self.draw_at(canvas, scale, q);
    }
}

// Unit tests, compiled only by `cargo test`, on a sample
// `/proc/net/wireless` with both quality notations.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, render, SCALES};

    const WIRELESS: &str = "Inter-|   Receive  |  Transmit\n face |0000 0000 0000 0000 0000 0000\n wlan0: 0000   62.  -42.  -256.      0      0      0      0      0      0\n wlan1: 0000   35/70  -60.  -256.      0      0      0      0      0      0\n";

    #[test]
    fn qualities_are_parsed_and_normalized() {
        let entries = parse_wireless(WIRELESS);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "wlan0");
        assert!((entries[0].1 - 62.0 / 70.0).abs() < 0.01);
        assert!((entries[1].1 - 0.5).abs() < 0.01);
        assert!(parse_wireless("Inter-| x\n face |0000\n").is_empty());
    }

    #[test]
    fn a_strong_signal_is_green() {
        assert_eq!(signal_color(60.0 / 70.0), color::GREEN);
        assert_eq!(signal_color(0.5), color::AMBER);
        assert_eq!(signal_color(0.2), color::RED);
        // Drawn: the gauge of wlan0 (62/70) is green on its left part.
        let sys = fixture("wavecolor", &[("proc/net/wireless", WIRELESS)]);
        let mut app = Wave::new(sys, None);
        assert_eq!(app.shown.as_deref(), Some("wlan0"));
        let p = render(&mut app, 1.0);
        let green = (color::GREEN.0, color::GREEN.1, color::GREEN.2);
        let px = p.pixel(10, (BAR.y + 2.0) as u32).unwrap();
        assert_eq!((px.red(), px.green(), px.blue()), green);
    }

    #[test]
    fn click_cycles_through_interfaces() {
        let sys = fixture("wave", &[("proc/net/wireless", WIRELESS)]);
        let mut app = Wave::new(sys, None);
        assert!(
            (app.quality - 62.0 / 70.0).abs() < 0.01,
            "first interface by default"
        );
        assert!(app.next_iface());
        assert_eq!(app.iface.as_deref(), Some("wlan1"));
        assert!((app.quality - 0.5).abs() < 0.01);
        assert!(app.next_iface());
        assert_eq!(app.iface.as_deref(), Some("wlan0"));
    }

    #[test]
    fn draws_at_every_scale() {
        let sys = fixture("wave", &[("proc/net/wireless", WIRELESS)]);
        let mut app = Wave::new(sys, None);
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
