// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard lock LEDs, shared engine of `waystep-cnslock`.
//!
//! # The original
//!
//! `cnslock` (https://www.dockapps.net/cnslock, in the Window Maker
//! dockapps collection) shows the state of the three "lock" keys — Caps
//! Lock, Num Lock and Scroll Lock — as three small lamps, like the LEDs
//! printed on the top-right corner of most keyboards. Its author wrote
//! it for a wireless keyboard that has *no* LEDs at all. This port has
//! the same goal, plus one extension cnslock never had: clicking on a
//! lamp switches that lock.
//!
//! # Where the state comes from: the compositor
//!
//! cnslock asked the X server (`XkbGetIndicatorState`). On Wayland, the
//! one who knows the locks is the compositor: it interprets the keys
//! with its XKB keymap and drives the keyboards' lamps. A Wayland client
//! only learns the modifiers while it has the keyboard focus — never the
//! case for a dock-app — and reading the kernel devices
//! (`/dev/input/event*`) would need the `input` group, i.e. the right to
//! read every keystroke of the session: far too much for three lamps.
//!
//! So the dock-app asks Waystep, on its command socket
//! (`$WAYSTEP_SOCKET`, see `ipc.rs` in the compositor):
//!
//! - it subscribes to the event stream (`events`); the compositor sends
//!   the current state at once, then a line at every change:
//!   `event locks num=1 caps=0 scroll=0` — no polling;
//! - a click sends `toggle-lock caps` on a second, short connection: the
//!   compositor presses and releases the lock key as if typed, so its
//!   keymap, the focused application and the physical lamps all agree.
//!
//! No privilege is needed, and the state is exactly the compositor's.
//!
//! # How this module is organised
//!
//! - A **monitor thread** owns the subscription: it connects, reads the
//!   lines (a blocking read, woken only by the compositor), and pushes
//!   [`Snapshot`]s through an `mpsc` channel. If Waystep is not reachable
//!   (not running yet, restarted), it retries every two seconds.
//! - A click spawns a short-lived thread for the `toggle-lock` command,
//!   so the dock-app never blocks on the socket.
//! - The parsing ([`parse_locks`]) and the socket dialogue are tested
//!   offline against a fake socket.
//!
//! # Rust notions met here (explained for a newcomer)
//!
//! - `mpsc::channel`: a queue between threads; `try_recv` reads it
//!   without waiting, which keeps `tick()` instant.
//! - `BufReader::lines`: splits a byte stream into text lines; on a
//!   socket each `next()` blocks until a whole line has arrived.
//! - `split_whitespace` + `split_once('=')`: a tiny `key=value` parser.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::i18n::Lang;

/// Delay before trying to reach the compositor again.
const RETRY: Duration = Duration::from_secs(2);

// --- Pure model -------------------------------------------------------------

/// One of the three lock LEDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Led {
    Num,
    Caps,
    Scroll,
}

impl Led {
    /// Name used on the socket (`toggle-lock caps`, `caps=1`).
    pub fn name(self) -> &'static str {
        match self {
            Led::Num => "num",
            Led::Caps => "caps",
            Led::Scroll => "scroll",
        }
    }

    /// The three of them, in display order.
    pub fn all() -> [Led; 3] {
        [Led::Num, Led::Caps, Led::Scroll]
    }
}

/// State of the three LEDs at one instant.
///
/// Three `bool` fields rather than a bitmask: clearer to read, and it
/// costs nothing (the whole structure is a few bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LedSet {
    pub num: bool,
    pub caps: bool,
    pub scroll: bool,
}

impl LedSet {
    /// Reads the field matching `led`. A struct has no dynamic index, so
    /// a `match` selects the field.
    pub fn get(self, led: Led) -> bool {
        match led {
            Led::Num => self.num,
            Led::Caps => self.caps,
            Led::Scroll => self.scroll,
        }
    }

    /// Returns a copy with `led` set to `on`. `self` is untouched:
    /// structs are copied by value, the caller decides which copy wins.
    pub fn with(mut self, led: Led, on: bool) -> Self {
        match led {
            Led::Num => self.num = on,
            Led::Caps => self.caps = on,
            Led::Scroll => self.scroll = on,
        }
        self
    }
}

// --- Socket protocol, unit-tested below -------------------------------------

/// The lock state carried by one line of the event stream, if it is a
/// `locks` event: `event locks num=1 caps=0 scroll=0`. Keys may come in
/// any order; a missing key counts as off; any other line (other events,
/// the `ok …` acknowledgement) gives `None`.
pub fn parse_locks(line: &str) -> Option<LedSet> {
    let rest = line.trim().strip_prefix("event locks")?;
    let mut set = LedSet::default();
    for pair in rest.split_whitespace() {
        let (key, value) = pair.split_once('=')?;
        let on = value == "1";
        if let Some(led) = Led::all().into_iter().find(|l| l.name() == key) {
            set = set.with(led, on);
        }
    }
    Some(set)
}

/// Socket of the running compositor: `WAYSTEP_SOCKET` (set by Waystep
/// in its clients' environment), otherwise derived from
/// `WAYLAND_DISPLAY` as the compositor does.
pub fn find_socket() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WAYSTEP_SOCKET") {
        return Some(PathBuf::from(p));
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    Some(Path::new(&dir).join(format!("waystep-{display}.sock")))
}

/// Sends one command (`toggle-lock caps`) and waits for its one-line
/// reply. `true` when the compositor answered `ok`.
pub fn send_command(socket: &Path, command: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if writeln!(stream, "{command}").is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = BufReader::new(stream).read_line(&mut reply);
    reply.starts_with("ok")
}

/// One subscription: connects, sends `events`, then forwards every
/// `locks` event as a snapshot until the connection ends. Returns when
/// the compositor is gone (or was never there).
fn follow(socket: &Path, snapshots: &Sender<Snapshot>) {
    let Ok(stream) = UnixStream::connect(socket) else {
        return;
    };
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    if writeln!(writer, "events").is_err() {
        return;
    }
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(leds) = parse_locks(&line) {
            let snap = Snapshot {
                leds,
                connected: true,
            };
            if snapshots.send(snap).is_err() {
                return; // the dock-app is gone
            }
        }
    }
}

// --- The dockapp itself ------------------------------------------------------

/// One click region, and the drawing area of one lamp.
///
/// Fields in points (pt), the unit of the whole SDK: the physical size
/// is `pt * scale`, the painter handles the conversion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lamp {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Lamp {
    /// Is the point `(x, y)` inside? Plain comparisons — no fancy
    /// geometry, a lamp is a rectangle.
    pub fn hit(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// The disc argument for a round lamp (the centre of the top square
    /// part) — used by the two round LEDs.
    pub fn disc_center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.w / 2.0 + 1.0)
    }
}

/// The three lamps, in display order. Same organisation as cnslock's
/// screenshot: the Caps and Num round lamps side by side on top, the
/// Scroll wide lamp below them. Public and `const` so both `draw` and
/// `on_click` share the very same rectangles — what you click is what
/// you see.
pub fn lamps() -> [(Led, Lamp); 3] {
    [
        (
            Led::Num,
            Lamp {
                x: 28.0,
                y: 12.0,
                w: 18.0,
                h: 20.0,
            },
        ),
        (
            Led::Caps,
            Lamp {
                x: 8.0,
                y: 12.0,
                w: 18.0,
                h: 20.0,
            },
        ),
        (
            Led::Scroll,
            Lamp {
                x: 8.0,
                y: 36.0,
                w: 38.0,
                h: 12.0,
            },
        ),
    ]
}

/// Which lamp a click landed on (`None` = between the lamps).
pub fn lamp_at(x: f32, y: f32) -> Option<Led> {
    lamps()
        .into_iter()
        .find(|(_, l)| l.hit(x, y))
        .map(|(led, _)| led)
}

/// The dockapp: three lamps, updated from the monitor thread.
///
/// Two flavours, like the other dock-apps: `new` follows the running
/// compositor, `preset` holds a fixed state (gallery, tests).
pub struct CnsLock {
    /// Text renderer — needed by every painter.
    text: TextRenderer,
    /// Snapshots from the monitor thread. `None` in preset mode.
    monitor: Option<Receiver<Snapshot>>,
    /// Socket used for the clicks (`None`: no compositor to ask).
    socket: Option<PathBuf>,
    /// Last known state.
    state: LedSet,
    /// Whether the compositor answers (false → "no Waystep" label).
    connected: bool,
    /// Language of the labels.
    lang: Lang,
}

impl CnsLock {
    /// The real dockapp: follows the compositor found in the
    /// environment.
    pub fn new(lang: Lang) -> CnsLock {
        let socket = find_socket();
        CnsLock {
            text: TextRenderer::new(),
            monitor: socket.clone().map(spawn_monitor),
            socket,
            state: LedSet::default(),
            connected: false,
            lang,
        }
    }

    /// Fixed state, no background thread: for the gallery and the tests.
    pub fn preset(state: LedSet, lang: Lang) -> CnsLock {
        CnsLock {
            text: TextRenderer::new(),
            monitor: None,
            socket: None,
            state,
            connected: true,
            lang,
        }
    }

    /// Same without a compositor, to preview the "no Waystep" label.
    pub fn disconnected(lang: Lang) -> CnsLock {
        CnsLock {
            text: TextRenderer::new(),
            monitor: None,
            socket: None,
            state: LedSet::default(),
            connected: false,
            lang,
        }
    }

    /// One lamp, on or off. Lit like the other dock-apps' "good" light
    /// (green); off, a recessed dark track. A round lamp for the two
    /// keys, a wide rectangle for the scroll bar — echoing the original
    /// cnslock screenshot without tracing its XPM pixel by pixel.
    fn draw_lamp(p: &mut Painter, led: Led, lamp: Lamp, on: bool) {
        if led == Led::Scroll {
            // Wide horizontal lamp, like cnslock's bottom bar.
            p.rect(
                lamp.x,
                lamp.y,
                lamp.w,
                lamp.h,
                if on { color::GREEN } else { color::TRACK },
            );
            p.text(
                "SCRL",
                6.0,
                true,
                if on { color::SCREEN } else { color::DIM },
                lamp.x + 2.0,
                lamp.w - 4.0,
                lamp.y + lamp.h / 2.0,
                Align::Center,
            );
            return;
        }
        let (cx, cy) = lamp.disc_center();
        let r = lamp.w / 2.0 - 3.0;
        p.disc(cx, cy, r, if on { color::GREEN } else { color::TRACK });
        let label = match led {
            Led::Num => "1",
            Led::Caps => "A",
            _ => "",
        };
        p.text(
            label,
            7.0,
            true,
            if on { color::SCREEN } else { color::DIM },
            lamp.x + 2.0,
            lamp.w - 4.0,
            cy,
            Align::Center,
        );
    }
}

impl DockApp for CnsLock {
    fn app_id(&self) -> String {
        "waystep-cnslock".into()
    }

    fn interval(&self) -> Option<std::time::Duration> {
        // How often the snapshot channel is drained. The events
        // themselves are pushed by the compositor; 100 ms is only the
        // drawing latency after a change, cheap because `tick` returns
        // false when nothing changed.
        Some(std::time::Duration::from_millis(100))
    }

    /// Drains the snapshot channel; `true` only when something changed,
    /// so an idle tile is never redrawn.
    fn tick(&mut self) -> bool {
        let Some(rx) = &self.monitor else {
            return false; // preset: fixed state
        };
        let mut changed = false;
        while let Ok(snap) = rx.try_recv() {
            changed |= snap.leds != self.state || snap.connected != self.connected;
            self.state = snap.leds;
            self.connected = snap.connected;
        }
        changed
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut p = Painter::new(canvas, scale, &mut self.text);
        p.screen();
        if !self.connected {
            p.text(
                self.lang.no_waystep(),
                7.0,
                false,
                color::DIM,
                INNER.x + 1.0,
                INNER.w - 2.0,
                INNER.y + INNER.h / 2.0,
                Align::Center,
            );
            return;
        }
        for (led, lamp) in lamps() {
            Self::draw_lamp(&mut p, led, lamp, self.state.get(led));
        }
    }

    /// Left click on a lamp: the compositor switches that lock. The tile
    /// is not changed here: the `locks` event that follows redraws it
    /// with the real state.
    fn on_click(&mut self, x: f64, y: f64, button: u32) -> bool {
        if button != 0x110 || !self.connected {
            return false; // 0x110: the left button
        }
        let (Some(led), Some(socket)) = (lamp_at(x as f32, y as f32), self.socket.clone()) else {
            return false;
        };
        thread::spawn(move || send_command(&socket, &format!("toggle-lock {}", led.name())));
        false
    }
}

// --- Background monitor -----------------------------------------------------

/// What the monitor thread pushes to the dock-app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// State of the three LEDs.
    pub leds: LedSet,
    /// Whether the compositor is reachable.
    pub connected: bool,
}

/// Starts the monitor thread: follow the compositor, and when the
/// connection ends, report it and try again a little later.
fn spawn_monitor(socket: PathBuf) -> Receiver<Snapshot> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || loop {
        follow(&socket, &tx);
        let lost = Snapshot {
            leds: LedSet::default(),
            connected: false,
        };
        if tx.send(lost).is_err() {
            return; // the dock-app is gone
        }
        thread::sleep(RETRY);
    });
    rx
}

// --- Tests -------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn locks_lines_are_parsed() {
        assert_eq!(
            parse_locks("event locks num=1 caps=0 scroll=1"),
            Some(LedSet {
                num: true,
                caps: false,
                scroll: true
            })
        );
        // Any order; a missing key is off.
        assert_eq!(
            parse_locks("event locks caps=1"),
            Some(LedSet {
                caps: true,
                ..LedSet::default()
            })
        );
        assert_eq!(parse_locks("event workspace-change"), None);
        assert_eq!(parse_locks("ok events"), None);
        assert_eq!(parse_locks("event locks garbage"), None);
    }

    #[test]
    fn ledset_with_and_get_agree() {
        let set = LedSet::default().with(Led::Caps, true);
        assert!(set.caps && !set.num && set.get(Led::Caps));
        assert!(set.with(Led::Scroll, true).scroll);
        assert!(!set.scroll);
    }

    #[test]
    fn lamps_are_hit_where_drawn() {
        for (led, lamp) in lamps() {
            assert_eq!(lamp_at(lamp.x + 1.0, lamp.y + 1.0), Some(led));
        }
        assert_eq!(lamp_at(1.0, 1.0), None);
    }

    /// Against a fake compositor: the subscription sends `events` and
    /// forwards the `locks` lines; a command waits for `ok`.
    #[test]
    fn socket_dialogue() {
        let dir = std::env::temp_dir().join(format!("waystep-cnslock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            // 1. Subscriber.
            let (s, _) = listener.accept().unwrap();
            let mut first = String::new();
            BufReader::new(s.try_clone().unwrap())
                .read_line(&mut first)
                .unwrap();
            let mut w = s;
            writeln!(w, "ok events").unwrap();
            writeln!(w, "event locks num=0 caps=1 scroll=0").unwrap();
            writeln!(w, "event iconify").unwrap();
            drop(w);
            // 2. Command.
            let (s, _) = listener.accept().unwrap();
            let mut cmd = String::new();
            BufReader::new(s.try_clone().unwrap())
                .read_line(&mut cmd)
                .unwrap();
            let mut w = s;
            writeln!(w, "ok").unwrap();
            (first, cmd)
        });
        let (tx, rx) = mpsc::channel();
        follow(&path, &tx);
        let snaps: Vec<Snapshot> = rx.try_iter().collect();
        assert_eq!(
            snaps,
            vec![Snapshot {
                leds: LedSet {
                    caps: true,
                    ..LedSet::default()
                },
                connected: true
            }]
        );
        assert!(send_command(&path, "toggle-lock caps"));
        let (first, cmd) = server.join().unwrap();
        assert_eq!(first.trim(), "events");
        assert_eq!(cmd.trim(), "toggle-lock caps");
        std::fs::remove_dir_all(&dir).ok();
    }
}
