// SPDX-License-Identifier: GPL-3.0-or-later
//! Host monitoring, after wmnetmon: one row per host, its name beside a
//! light, green when the host is reachable, red otherwise — reachability
//! is tested by opening a TCP connection; a click runs the check again.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-netmon.rs` passes its arguments to
//! [`hosts_from_args`] and calls [`crate::launch`] with a [`NetMon`]. The
//! `waystep_dockapp` SDK calls [`DockApp::tick`] every five seconds, from
//! its single event loop: anything slow there would freeze the tile and
//! its clicks.
//!
//! That is why each probe runs in its own background thread and sends its
//! result over a channel; `tick` only collects what has arrived so far,
//! without ever waiting.
//!
//! ## Rust notions met here
//!
//! - Threads (`thread::spawn`) and `move` closures: the closure takes
//!   ownership of the variables it uses (`host`, `tx`), since the thread
//!   may outlive the function that started it.
//! - Channels (`mpsc`: multiple producers, single consumer): each thread
//!   holds a clone of the sender `tx`, the app keeps the receiver `rx`;
//!   `try_recv` returns immediately when nothing is waiting.
//! - `while let`: loop as long as a pattern matches.
//! - `get_mut` and `*st = s`: write through a mutable borrow of a vector
//!   element, with a bounds check that returns `None` instead of panicking.
//! - `Result` handled with `match` and `.ok()`.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Connection timeout.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Hosts monitored by default (public DNS resolvers, port 53).
const DEFAULT_HOSTS: [&str; 2] = ["1.1.1.1:53", "8.8.8.8:53"];

/// Adds the default port 53 (as announced by `--help`) to a host that has
/// none — otherwise `to_socket_addrs` would fail and the host would stay
/// red.
pub fn with_default_port(host: &str) -> String {
    if host.contains(':') {
        host.to_owned()
    } else {
        format!("{host}:53")
    }
}

/// Parses the `--host H[:P]` arguments (port 53 by default), or falls back
/// to the default hosts. At most six are kept, the number of lights on the
/// tile.
pub fn hosts_from_args(args: &[String]) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--host" {
            if let Some(h) = it.next() {
                hosts.push(with_default_port(h));
            }
        }
    }
    if hosts.is_empty() {
        hosts = DEFAULT_HOSTS.iter().map(|h| h.to_string()).collect();
    }
    hosts.truncate(6);
    hosts
}

/// Name shown for a host: without the default port 53, and without the
/// brackets of an IPv6 address ("[::1]:22" → "::1:22").
pub fn host_label(host: &str) -> String {
    let host = host.strip_suffix(":53").unwrap_or(host);
    host.replace(['[', ']'], "")
}

/// State of a host: never checked, reachable or unreachable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// No result yet (start-up).
    Unknown,
    /// A TCP connection succeeded.
    Up,
    /// Name resolution or every connection attempt failed.
    Down,
}

impl State {
    /// Colour of the light.
    pub fn color(self) -> Rgba {
        match self {
            State::Unknown => color::DIM,
            State::Up => color::GREEN,
            State::Down => color::RED,
        }
    }
}

/// Tries a TCP connection, with a timeout. This blocks (DNS resolution,
/// then up to `TIMEOUT` per address), so it is only called from background
/// threads.
pub fn probe(host: &str) -> State {
    // Resolve the name into one or more addresses (IPv4 and/or IPv6), then
    // try them in turn until one accepts the connection. The connection is
    // dropped (closed) right away: only its success matters.
    let mut addrs = match host.to_socket_addrs() {
        Ok(a) => a,
        Err(_) => return State::Down,
    };
    match addrs.find_map(|a| TcpStream::connect_timeout(&a, TIMEOUT).ok()) {
        Some(_) => State::Up,
        None => State::Down,
    }
}

/// Availability lights.
pub struct NetMon {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Hosts as "name:port", at most six.
    hosts: Vec<String>,
    /// Last known state of each host, same order as `hosts`.
    states: Vec<State>,
    /// Results of the check cycle in progress (background threads).
    rx: Option<Receiver<(usize, State)>>,
    /// Results still expected from the current cycle.
    pending: usize,
}

impl NetMon {
    /// Monitor for the given hosts, all `Unknown` until the first check.
    pub fn new(hosts: Vec<String>) -> Self {
        let n = hosts.len();
        NetMon {
            text: TextRenderer::new(),
            hosts,
            states: vec![State::Unknown; n],
            rx: None,
            pending: 0,
        }
    }

    /// Test or embedded version: states supplied directly, no hosts
    /// probed.
    pub fn preset(states: Vec<State>) -> Self {
        NetMon {
            text: TextRenderer::new(),
            hosts: Vec::new(),
            states,
            rx: None,
            pending: 0,
        }
    }

    /// Starts checking every host again, each in its own background
    /// thread: a slow call (DNS resolution, a lingering connection) never
    /// blocks the interface or the clicks. A cycle in progress is not
    /// started twice.
    pub fn check(&mut self) {
        if self.pending > 0 {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.pending = self.hosts.len();
        // One thread per host; each sends `(index, state)` back. Sending can
        // only fail if the receiver was dropped, which is harmless here,
        // hence `let _ =` to ignore the `Result`.
        for (i, host) in self.hosts.clone().into_iter().enumerate() {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ = tx.send((i, probe(&host)));
            });
        }
    }

    /// Collects the results that arrived since the last call, without
    /// waiting; closes the cycle once every host has answered.
    pub fn collect(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        while let Ok((i, s)) = rx.try_recv() {
            if let Some(st) = self.states.get_mut(i) {
                *st = s;
            }
            self.pending = self.pending.saturating_sub(1);
        }
        if self.pending == 0 {
            self.rx = None;
        }
    }

    /// Current states (tests, gallery).
    pub fn states(&self) -> &[State] {
        &self.states
    }

    /// One row per host, from the top: a light (a dark ring with the state
    /// colour inside) and the host's name. Rows are roomier with up to
    /// four hosts.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, states: &[State]) {
        let labels: Vec<String> = self.hosts.iter().map(|h| host_label(h)).collect();
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let n = states.len().min(6);
        let row = if n <= 4 { 12.0 } else { INNER.h / 6.0 };
        for (i, &s) in states.iter().take(6).enumerate() {
            let y = INNER.y + row * (i as f32 + 0.5) + 1.0;
            let x = INNER.x + 5.0;
            g.disc(x, y, 4.0, color::TRACK);
            g.disc(x, y, 2.8, s.color());
            if let Some(label) = labels.get(i) {
                let w = INNER.w - 12.0;
                let size = g.fitting_size(label, &[6.5, 6.0, 5.5], false, w);
                g.text(label, size, false, color::INK, x + 7.0, w, y, Align::Left);
            }
        }
    }
}

/// The SDK contract: identity, five-second period, polling, clicks,
/// drawing.
impl DockApp for NetMon {
    fn app_id(&self) -> String {
        "waystep-netmon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(5))
    }

    /// Starts a cycle if none is running, gathers the results received so
    /// far, and starts the next cycle as soon as the current one is done.
    fn tick(&mut self) -> bool {
        self.check();
        self.collect();
        if self.pending == 0 {
            self.check();
        }
        true
    }

    /// Left click (Linux `BTN_LEFT` = 0x110) checks again now (unless a
    /// cycle is still running).
    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        if button == 0x110 {
            self.collect();
            self.check();
            true
        } else {
            false
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let states = self.states.clone();
        self.draw_at(canvas, scale, &states);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{render, rgb, SCALES};

    #[test]
    fn each_light_has_its_name() {
        // Two hosts: two rows, each with a light on the left and a name
        // on its right; nothing on the third row.
        let mut app = NetMon::new(vec!["1.1.1.1:53".into(), "8.8.8.8:53".into()]);
        let states = vec![State::Up, State::Down];
        let mut p = Pixmap::new(64, 64).unwrap();
        app.draw_at(&mut p, 1.0, &states);
        let inked = |y: f32| {
            (INNER.x as u32 + 12..(INNER.x + INNER.w) as u32).any(|x| {
                // Anti-aliased small text: any clearly brighter pixel.
                (y as u32 - 2..y as u32 + 2).any(|y| p.pixel(x, y).unwrap().blue() > 100)
            })
        };
        let row = |i: f32| INNER.y + 12.0 * (i + 0.5) + 1.0;
        assert!(inked(row(0.0)) && inked(row(1.0)), "names written");
        assert!(!inked(row(2.0)), "no third row");
        assert_eq!(
            crate::testutil::rgb(&p, (INNER.x + 5.0) as u32, row(1.0) as u32),
            (color::RED.0, color::RED.1, color::RED.2)
        );
    }

    #[test]
    fn hosts_are_parsed_from_the_arguments() {
        let args: Vec<String> = ["--host", "localhost:22", "--host", "example.org"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            hosts_from_args(&args),
            vec!["localhost:22", "example.org:53"]
        );
        assert_eq!(hosts_from_args(&[]), vec!["1.1.1.1:53", "8.8.8.8:53"]);
        assert_eq!(with_default_port("example.org"), "example.org:53");
        assert_eq!(with_default_port("example.org:80"), "example.org:80");
        let many: Vec<String> = (0..9)
            .flat_map(|i| vec!["--host".to_string(), format!("h{i}:80")])
            .collect();
        assert_eq!(hosts_from_args(&many).len(), 6, "six lights at most");
    }

    #[test]
    fn lights_are_green_red_or_dim() {
        assert_eq!(host_label("1.1.1.1:53"), "1.1.1.1");
        assert_eq!(host_label("nas.local:445"), "nas.local:445");
        assert_eq!(host_label("[::1]:22"), "::1:22");
        assert_eq!(State::Up.color(), color::GREEN);
        assert_eq!(State::Down.color(), color::RED);
        assert_eq!(State::Unknown.color(), color::DIM);
    }

    #[test]
    fn checks_run_in_the_background() {
        // Port 1 of the local host: closed, immediate failure. The check
        // does not block the caller and the result arrives via collect().
        let mut app = NetMon::new(vec!["127.0.0.1:1".into()]);
        app.check();
        for _ in 0..500 {
            app.collect();
            if app.states()[0] != State::Unknown {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.states()[0], State::Down);
        assert_eq!(app.pending, 0);
    }

    #[test]
    fn states_show_as_colored_lights() {
        let mut app = NetMon::preset(vec![State::Up, State::Down, State::Unknown]);
        let states = app.states().to_vec();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, &states);
            let s = scale as f32;
            // One row per host: lights down the left side.
            let x = ((INNER.x + 5.0) * s) as u32;
            let up = rgb(&p, x, ((INNER.y + 7.0) * s) as u32);
            let down = rgb(&p, x, ((INNER.y + 19.0) * s) as u32);
            assert_eq!(
                up,
                (color::GREEN.0, color::GREEN.1, color::GREEN.2),
                "green light, scale {scale}"
            );
            assert_eq!(
                down,
                (color::RED.0, color::RED.1, color::RED.2),
                "red light, scale {scale}"
            );
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let mut app = NetMon::new(hosts_from_args(&[]));
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
