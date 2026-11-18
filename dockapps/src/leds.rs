// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard lock LEDs, shared engine of `waystep-cnslock`.
//!
//! # The original
//!
//! `cnslock` (https://www.dockapps.net/cnslock, in the Window Maker
//! dockapps collection) shows the state of the three "lock" keys — Caps
//! Lock, Num Lock and Scroll Lock — as three small lamps, like the LEDs
//! printed on the top-right corner of most keyboards. Its author wrote
//! it for a wireless keyboard that has *no* LEDs at all: his only way to
//! know whether Caps Lock was on was to type a letter and look at the
//! screen. This port has the same goal, plus one extension cnslock never
//! had: clicking on a lamp asks the kernel to switch that lock on or
//! off.
//!
//! # How the original knew the state, and why we cannot copy that
//!
//! cnslock ran on X11 and polled `XkbGetIndicatorState` (it could also
//! have asked X to push each change with `XkbSelectEvents`): the X
//! *server* knows the keyboards, so any X client can ask it. On Wayland
//! there is no such server to ask: a client only receives the keys its
//! compositor forwards, and lock keys are consumed by the compositor
//! (they toggle its own notion of the state) instead of being forwarded
//! as plain key presses. A dockapp therefore cannot observe the locks
//! from its Wayland connection — the way below the compositor is the
//! kernel itself.
//!
//! # How this port works: evdev
//!
//! The kernel exposes each input device under `/dev/input/eventN` as a
//! file whose reads return a stream of fixed-size records ("events"):
//! *key 30 pressed*, *LED 1 set*, and so on (the protocol is called
//! *evdev*). Lock keys are recorded as `EV_LED` events; the kernel turns
//! on the hardware LED *and* appends the event to every reader's stream.
//! So the reader sees the change **the instant it happens** — the
//! Wayland equivalent of `XkbSelectEvents`, with no periodic polling of
//! the keyboard state: a thread blocked on `read()`, woken by the kernel
//! only when something changed.
//!
//! Several keyboards may exist (including "virtual" ones created by
//! daemons), and devices appear or disappear while we run (a Bluetooth
//! keyboard, say). The monitor re-lists `/dev/input/event*` every few
//! seconds — reading one small directory is cheap and is not polling the
//! keyboards themselves — and starts one reader thread per new device.
//!
//! # Changing the state
//!
//! evdev offers no way to *switch* a LED (a reader is a reader; the
//! state belongs to whoever drives the keyboard). The lever we have is
//! `/sys/class/leds/`: every Linux LED is a directory there, named after
//! the device and its function — a keyboard shows names like
//! `input5::numlock` — and writing `1` or `0` into its `brightness` file
//! asks the kernel to drive the real lamp. This usually needs
//! privileges (many distributions only let root write), and the
//! compositor's notion of the lock is *not* updated by a LED write, so a
//! click is a best effort: the lamp in the tile follows the write
//! optimistically, and the next real key event corrects it. When the
//! write is refused (no permission, no matching directory), the click
//! simply does nothing — the original cnslock was read-only, every other
//! behaviour keeps working.
//!
//! # How this module is organised (the `netmon`/`mounts` pattern)
//!
//! - A **monitor thread** owns everything slow or blocking: the initial
//!   state read, the device scan, one **reader thread** per keyboard,
//!   and the `/sys/class/leds` writes. Threads talk through an
//!   `std::sync::mpsc` channel: state snapshots flow out, toggle
//!   requests flow in. The dockapp never blocks: `tick()` calls
//!   `try_recv()`, which returns immediately.
//! - **Pure helper functions** (`led_event`, `led_dirs`,
//!   `initial_state`, `write_led`) carry all the parsing and take a
//!   [`Sys`] (a root the tests can point at a fake directory), so they
//!   are unit-tested offline, with no keyboard and no kernel.
//!
//! # Notions Rust met en jeu (explained for a newcomer)
//!
//! - `Arc<Mutex<T>>`: a value shared across threads; `Arc` keeps it
//!   alive as long as any thread holds a handle, the `Mutex` makes sure
//!   only one thread at a time looks at or modifies it.
//! - `Arc<AtomicUsize>`: a single integer shared without a lock
//!   (`fetch_add`, `load`).
//! - `recv_timeout`: a channel read that gives up after a delay — how
//!   the monitor alternates "serve click requests" and "rescan devices"
//!   without a busy loop.
//! - `chunks_exact(24)`: cuts a byte buffer into 24-byte slices; one
//!   `read()` may return several evdev events at once.
//! - `from_le_bytes`: builds an integer from little-endian bytes, the
//!   byte order of the numeric fields in evdev records.
//!
//! # Known limits
//!
//! - The evdev record size assumed here is 24 bytes, that of 64-bit
//!   Linux (`timeval` = 16 bytes there); on 32-bit kernels records are
//!   16 bytes and would need a separate layout. Every machine this
//!   project ships on is 64-bit.
//! - Lock state is the *kernel's* view. A compositor that tracks lock
//!   keys itself drives the kernel LEDs with the very events we listen
//!   to, so the tile shows what makes the physical LED shine — which is
//!   the point —, but it can briefly disagree with the compositor's
//!   notion after a click (see "Changing the state").

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::i18n::Lang;
use crate::sources::Sys;

// --- evdev constants (from Linux's `input-event-codes.h`) -------------------

/// Size in bytes of one evdev record on 64-bit Linux: 16 bytes of
/// `timeval` (seconds + microseconds, 64-bit each) + 2 + 2 + 4 of payload.
const EVENT_SIZE: usize = 24;

/// Event type announcing that a keyboard LED changed.
const EV_LED: u16 = 0x11;

/// evdev codes of the three LEDs (the same order as cnslock's XKB bit
/// mask: caps = 1, num = 2, scroll = 4).
pub const LED_NUML: u16 = 0;
pub const LED_CAPSL: u16 = 1;
pub const LED_SCROLLL: u16 = 2;

/// Directory the kernel feeds with evdev events.
const INPUT_DIR: &str = "/dev/input";
/// Prefix of every evdev device file (`event3`, `event17`…).
const EVENT_PREFIX: &str = "event";

/// How often the monitor re-lists the devices (seconds). Long on
/// purpose: evdev events reach us instantly through the reader threads,
/// the scan only catches *new* keyboards.
const RESCAN: Duration = Duration::from_secs(5);

// --- Pure model -------------------------------------------------------------

/// One of the three lock LEDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Led {
    Num,
    Caps,
    Scroll,
}

impl Led {
    /// Which LED an evdev code refers to (`None` for the others —
    /// `LED_COMPOSE`, proprietary LEDs…).
    pub fn from_evdev_code(code: u16) -> Option<Led> {
        match code {
            LED_NUML => Some(Led::Num),
            LED_CAPSL => Some(Led::Caps),
            LED_SCROLLL => Some(Led::Scroll),
            _ => None,
        }
    }

    /// The function-name tail of the matching `/sys/class/leds` entries
    /// (`input5::numlock` ends with `::numlock`).
    fn sys_suffix(self) -> &'static str {
        match self {
            Led::Num => "numlock",
            Led::Caps => "capslock",
            Led::Scroll => "scrolllock",
        }
    }

    /// Short name, used by the tests and the summaries.
    pub fn name(self) -> &'static str {
        match self {
            Led::Num => "num",
            Led::Caps => "caps",
            Led::Scroll => "scroll",
        }
    }

    /// The three of them, in display order (num, caps, scroll — same
    /// order as on a keyboard: 1, A, then the scroll bar).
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

// --- Pure helpers, unit-tested below ----------------------------------------

/// The LED event carried by one evdev record, if any.
///
/// `buf` holds one complete record (`EVENT_SIZE` bytes):
///
/// ```text
/// offset  size  field
/// 0       16    timeval (seconds + microseconds) — ignored here
/// 16      2     type  (EV_LED = 0x11 for us)
/// 18      2     code  (LED_NUML, LED_CAPSL, LED_SCROLLL, …)
/// 20      4     value (1 = on, 0 = off)
/// ```
///
/// `None` means "not interesting": a record too short (truncated read),
/// another event type, an unknown LED code, or a value that is neither 0
/// nor 1. Everything before offset 16 (the timestamps) is skipped: the
/// dockapp shows the *current* state, not when it changed.
pub fn led_event(buf: &[u8]) -> Option<(Led, bool)> {
    // `get(16..24)` returns `None` when the slice is shorter — no panic.
    let payload = buf.get(16..EVENT_SIZE)?;
    let r#type = u16::from_le_bytes([payload[0], payload[1]]);
    if r#type != EV_LED {
        return None;
    }
    let code = u16::from_le_bytes([payload[2], payload[3]]);
    let value = i32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let on = match value {
        1 => true,
        0 => false,
        _ => return None, // evdev reserved values: treated as noise
    };
    Led::from_evdev_code(code).map(|led| (led, on))
}

/// Full paths of every `/sys/class/leds` entry driving `led`.
///
/// `Sys::list` sorts its result, so the first entry is the same one in
/// the tests and in production whatever the number of keyboards.
pub fn led_dirs(sys: &Sys, led: Led) -> Vec<String> {
    let suffix = led.sys_suffix();
    sys.list("sys/class/leds")
        .into_iter()
        .filter(|name| name.rsplit("::").next() == Some(suffix))
        .map(|name| format!("sys/class/leds/{name}"))
        .collect()
}

/// Reads `/sys/class/leds/*/brightness` into an initial [`LedSet`].
///
/// evdev does not replay a device's current state when one starts
/// listening to it: the first event comes only at the next key press.
/// The `brightness` files *are* the current state, so the monitor reads
/// them once at startup and the reader threads refine from there.
pub fn initial_state(sys: &Sys) -> LedSet {
    let mut set = LedSet::default();
    for led in Led::all() {
        // On = at least one matching directory reports non-zero. Missing
        // or unreadable files (`Sys::read` gives `None`) mean "assume
        // off": `None == Some(true)` is false.
        set = set.with(
            led,
            led_dirs(sys, led)
                .iter()
                .any(|dir| sys.read(&format!("{dir}/brightness")) == Some("1".to_owned())),
        );
    }
    set
}

/// Asks the kernel to drive `led` (best effort, see the module header).
///
/// Writes `1` or `0` into every matching `brightness` file and answers
/// `true` if at least one write went through. `1` rather than `255`: it
/// what every `max_brightness` of an input LED accepts.
pub fn write_led(sys: &Sys, led: Led, on: bool) -> bool {
    let value = if on { "1" } else { "0" };
    let mut written = false;
    for dir in led_dirs(sys, led) {
        // An error just skips the file (no permission, missing entry).
        if std::fs::write(sys.path(&format!("{dir}/brightness")), value).is_ok() {
            written = true;
        }
    }
    written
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
/// It exists in two flavours, like the other dock-apps: `new` starts
/// the background monitor on the real file system, `preset` holds a
/// fixed state (gallery, tests).
pub struct CnsLock {
    /// Text renderer — needed by every painter, even when no text is
    /// drawn (a painter cannot exist without one).
    text: TextRenderer,
    /// Background monitor. `None` in preset mode: nothing to drain.
    monitor: Option<Monitor>,
    /// Last known state (updated by `tick`, written optimistically by a
    /// click).
    state: LedSet,
    /// Devices the monitor saw (0 → "no keyboard" label).
    keyboards: usize,
    /// Language of the labels.
    lang: Lang,
}

impl CnsLock {
    /// The real dockapp: starts the monitor thread on the real file
    /// system. The state starts empty; the first snapshot (sent at once
    /// by the monitor, with what the `brightness` files say) fills it at
    /// the first tick.
    pub fn new(lang: Lang) -> CnsLock {
        CnsLock {
            text: TextRenderer::new(),
            monitor: Some(Monitor::spawn(Sys::default())),
            state: LedSet::default(),
            keyboards: 0,
            lang,
        }
    }

    /// Fixed state, no background thread: for the gallery (which shows
    /// the tile on invented data) and the tests.
    pub fn preset(state: LedSet, lang: Lang) -> CnsLock {
        CnsLock {
            text: TextRenderer::new(),
            monitor: None,
            state,
            keyboards: 1,
            lang,
        }
    }

    /// Same without any keyboard, to preview the "no keyboard" label
    /// (the gallery shows it next to the lit tile).
    pub fn no_keyboard(lang: Lang) -> CnsLock {
        CnsLock {
            text: TextRenderer::new(),
            monitor: None,
            state: LedSet::default(),
            keyboards: 0,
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
        // How often the snapshots channel is drained. The LED events
        // themselves are instant (the kernel wakes the reader thread);
        // 200 ms is only the drawing latency after a change, cheap
        // because `tick` returns false when nothing changed.
        Some(std::time::Duration::from_millis(200))
    }

    /// Drains the snapshots channel; answers `true` only when something
    /// actually changed, so an idle tile is never redrawn.
    fn tick(&mut self) -> bool {
        let Some(m) = &self.monitor else {
            return false; // preset: fixed state
        };
        let mut changed = false;
        while let Some(snap) = m.latest() {
            changed = changed || snap.leds != self.state || snap.keyboards != self.keyboards;
            self.state = snap.leds;
            self.keyboards = snap.keyboards;
        }
        changed
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut p = Painter::new(canvas, scale, &mut self.text);
        p.screen();
        if self.keyboards == 0 {
            // No evdev device readable: say so, in the locale language.
            p.text(
                self.lang.no_keyboard(),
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

    /// Left click on a lamp: ask the kernel to switch it. The dockapp is
    /// read-only where the write will be refused (needs privileges on
    /// `/sys/class/leds`), and the click is simply ignored there.
    fn on_click(&mut self, x: f64, y: f64, button: u32) -> bool {
        if button != 0x110 {
            return false; // the Wayland left button
        }
        let Some(led) = lamp_at(x as f32, y as f32) else {
            return false;
        };
        let on = !self.state.get(led);
        if let Some(m) = &self.monitor {
            m.request(Request::Set(led, on));
        }
        // Optimistic local change: the next snapshot (or key event)
        // tells the truth afterwards.
        self.state = self.state.with(led, on);
        true
    }
}

// --- Background monitor -----------------------------------------------------

/// Everything a dockapp needs, pushed by the monitor thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// State of the three LEDs.
    pub leds: LedSet,
    /// How many evdev devices were found (0 → the tile shows the "no
    /// keyboard" label).
    pub keyboards: usize,
}

/// A request from the dockapp to the monitor: switch one LED.
#[derive(Debug, Clone, Copy)]
pub enum Request {
    Set(Led, bool),
}

/// The handle the dockapp keeps: state snapshots come in, toggle
/// requests go out.
///
/// Threads: `spawn` starts the monitor thread, `request` posts a toggle,
/// `latest` drains the newest snapshot. None of them blocks.
pub struct Monitor {
    snapshots: Receiver<Snapshot>,
    requests: Sender<Request>,
}

impl Monitor {
    /// Starts the monitor thread on the file system `sys` points at —
    /// `/` in production, a fake tree in tests.
    pub fn spawn(sys: Sys) -> Monitor {
        let (tx_snap, rx_snap) = mpsc::channel();
        let (tx_req, rx_req) = mpsc::channel();
        // `move` gives the closure ownership of everything it mentions;
        // the thread runs until `monitor_loop` returns.
        thread::spawn(move || monitor_loop(sys, rx_req, tx_snap));
        Monitor {
            snapshots: rx_snap,
            requests: tx_req,
        }
    }

    /// Posts a toggle request. `send` fails only if the monitor thread
    /// is gone (cannot happen while the program runs); the error is
    /// dropped on purpose.
    pub fn request(&self, req: Request) {
        let _ = self.requests.send(req);
    }

    /// The latest snapshot, if one arrived since the last visit.
    pub fn latest(&self) -> Option<Snapshot> {
        self.snapshots.try_recv().ok()
    }
}

/// The monitor thread's life: serve requests, rescan devices, push
/// snapshots.
///
/// The LED *events* are read by the per-device threads; this loop only
/// handles clicks (cheap `/sys` writes) and the periodic rescan (one
/// directory read). `recv_timeout(RESCAN)` is what lets both fit in one
/// loop with no busy wait: the thread most often sleeps *inside* the
/// call, and each timeout is the signal to rescan.
fn monitor_loop(sys: Sys, requests: Receiver<Request>, snapshots: Sender<Snapshot>) {
    // Shared state: reader threads set bits, click requests write them,
    // the snapshots always report the latest whole set. `Arc<Mutex<…>>`
    // lets the reader threads and this loop agree on one single value.
    let state = Arc::new(Mutex::new(initial_state(&sys)));
    let keyboards = Arc::new(AtomicUsize::new(0));

    let send = |state: &Arc<Mutex<LedSet>>| {
        let snap = Snapshot {
            leds: *state.lock().unwrap_or_else(|p| p.into_inner()),
            keyboards: keyboards.load(Ordering::Relaxed),
        };
        let _ = snapshots.send(snap);
    };

    // Devices a reader was started for — including one whose `open`
    // failed: it is remembered anyway, so that a broken device never
    // causes a respawn loop.
    let mut spawned: Vec<PathBuf> = Vec::new();
    // First answer: the state read from /sys, before any event — the
    // dockapp shows something sensible from the very first frame,
    // instead of waiting for the user to touch a lock key.
    let found = scan_devices(&mut spawned, &state, &keyboards, &snapshots);
    keyboards.store(found, Ordering::Relaxed);
    send(&state);

    loop {
        match requests.recv_timeout(RESCAN) {
            Ok(Request::Set(led, on)) => {
                if write_led(&sys, led, on) {
                    // Optimistic: the lamp follows the write; the next
                    // real EV_LED event (a key press) corrects it if the
                    // kernel disagrees.
                    {
                        let mut set = state.lock().unwrap_or_else(|p| p.into_inner());
                        *set = set.with(led, on);
                    }
                    send(&state);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                // No click for five seconds: rescan, then go back to
                // waiting (another RESCAN starts from now).
                let found = scan_devices(&mut spawned, &state, &keyboards, &snapshots);
                if found != keyboards.swap(found, Ordering::Relaxed) {
                    send(&state);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break, // app closed
        }
    }
}

/// Lists `/dev/input/event*` (NOT through `Sys`: `/dev` holds real
/// device files, the test tree only fakes `/sys` and `/proc`) and starts
/// a reader thread for every device not seen before — including one
/// whose `open` failed: it is remembered anyway so that a broken device
/// never causes a respawn loop.
///
/// Answers the number of evdev devices found.
fn scan_devices(
    spawned: &mut Vec<PathBuf>,
    state: &Arc<Mutex<LedSet>>,
    keyboards: &Arc<AtomicUsize>,
    snapshots: &Sender<Snapshot>,
) -> usize {
    // Listing one directory is a handful of syscalls, whatever the
    // number of devices plugged in.
    let mut found = 0usize;
    if let Ok(entries) = std::fs::read_dir(INPUT_DIR) {
        for entry in entries.flatten() {
            let path = entry.path();
            // Device files are named exactly `eventN` — skip the mice,
            // the `by-path` links and everything else living there.
            if !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(EVENT_PREFIX))
            {
                continue;
            }
            found += 1;
            if spawned.contains(&path) {
                continue; // a reader already runs (or already failed)
            }
            spawned.push(path.clone());
            let state = Arc::clone(state);
            let keyboards = Arc::clone(keyboards);
            let tx = snapshots.clone();
            thread::spawn(move || read_device(path, state, keyboards, tx));
        }
    }
    keyboards.store(found, Ordering::Relaxed);
    found
}

/// Reader thread of one evdev device.
///
/// Blocks on `read()`: the kernel wakes the thread at every event — the
/// substitute for cnslock's `XkbSelectEvents`. Ends when the device
/// disappears (the read yields 0 bytes or an error). Every relevant
/// event updates the shared `LedSet` and pushes a snapshot, but only
/// when the state actually changed (no pointless redraw).
fn read_device(
    path: PathBuf,
    state: Arc<Mutex<LedSet>>,
    keyboards: Arc<AtomicUsize>,
    snapshots: Sender<Snapshot>,
) {
    // One read returns at least one event, often a burst of them; 512
    // bytes hold 21 records.
    let mut file = match File::open(&path) {
        Ok(f) => f,
        Err(_) => return, // no permission: this device stays invisible
    };
    let mut buf = [0u8; 512];
    loop {
        match file.read(&mut buf) {
            Ok(0) | Err(_) => break, // device unplugged (or kernel error)
            Ok(n) => {
                let changed = {
                    let mut set = state.lock().unwrap_or_else(|p| p.into_inner());
                    let mut changed = false;
                    for chunk in buf[..n].chunks_exact(EVENT_SIZE) {
                        if let Some((led, on)) = led_event(chunk) {
                            if set.get(led) != on {
                                *set = set.with(led, on);
                                changed = true;
                            }
                        }
                    }
                    changed
                };
                if changed {
                    let snap = Snapshot {
                        leds: *state.lock().unwrap_or_else(|p| p.into_inner()),
                        keyboards: keyboards.load(Ordering::Relaxed),
                    };
                    let _ = snapshots.send(snap);
                }
            }
        }
    }
}

// --- Tests -------------------------------------------------------------------

// All of them run offline: they parse hand-built byte records and read a
// fake `/sys` tree (see `testutil::fixture` in `lib.rs`). The threaded
// monitor (`monitor_loop`, `scan_devices`, `read_device`) touches real
// device files and kernel state, which a test cannot fake whole — those
// functions are written to be read line by line (see the module header),
// compiled by the CI, and exercised for real by the user's keyboard.
#[cfg(test)]
mod tests {
    use crate::testutil::fixture;

    use super::*;

    /// An evdev LED record: type and code as 2-byte little-endian
    /// integers, then the value as a 4-byte one (offsets 16/18/20 of a
    /// 24-byte record).
    fn record(r#type: u16, code: u16, value: i32) -> [u8; 24] {
        let mut buf = [0u8; 24];
        buf[16..18].copy_from_slice(&r#type.to_le_bytes());
        buf[18..20].copy_from_slice(&code.to_le_bytes());
        buf[20..24].copy_from_slice(&value.to_le_bytes());
        buf
    }

    #[test]
    fn led_event_decodes_num_caps_scroll() {
        assert_eq!(
            led_event(&record(EV_LED, LED_CAPSL, 1)),
            Some((Led::Caps, true))
        );
        assert_eq!(
            led_event(&record(EV_LED, LED_NUML, 0)),
            Some((Led::Num, false))
        );
        assert_eq!(
            led_event(&record(EV_LED, LED_SCROLLL, 1)),
            Some((Led::Scroll, true))
        );
    }

    #[test]
    fn led_event_ignores_other_events() {
        // EV_KEY (0x01): a key press, not a LED.
        assert_eq!(led_event(&record(0x01, 30, 1)), None);
        // A LED code we do not track (LED_COMPOSE = 3).
        assert_eq!(led_event(&record(EV_LED, 3, 1)), None);
        // A reserved value (2 = toggle in some drivers): noise for us.
        assert_eq!(led_event(&record(EV_LED, LED_CAPSL, 2)), None);
        // An unknown event type.
        assert_eq!(led_event(&record(0x42, LED_CAPSL, 1)), None);
        // Interrupted record in the middle of a read.
        let cut = record(EV_LED, LED_CAPSL, 1);
        assert_eq!(led_event(&cut[..14]), None);
        // Empty stream: not even a whole record.
        let empty: [u8; 0] = [];
        assert_eq!(led_event(&empty), None);
    }

    #[test]
    fn initial_state_reads_sys_brightness() {
        let sys = fixture(
            "leds-initial",
            &[
                // A keyboard: numlock off, capslock on.
                ("sys/class/leds/input5::numlock/brightness", "0\n"),
                ("sys/class/leds/input5::capslock/brightness", "1\n"),
                // A second keyboard with its numlock on.
                ("sys/class/leds/input9::numlock/brightness", "1\n"),
                // An LED we do not track (compose): ignored.
                ("sys/class/leds/input5::compose/brightness", "1\n"),
            ],
        );
        let set = initial_state(&sys);
        // Any of the two numlock LEDs on -> on.
        assert!(set.num);
        assert!(set.caps);
        assert!(!set.scroll);
        // And the directories are listed with their full relative path.
        assert_eq!(
            led_dirs(&sys, Led::Num),
            vec![
                "sys/class/leds/input5::numlock".to_owned(),
                "sys/class/leds/input9::numlock".to_owned(),
            ]
        );
        assert!(led_dirs(&sys, Led::Scroll).is_empty());
    }

    #[test]
    fn write_led_writes_every_matching_brightness() {
        let sys = fixture(
            "leds-write",
            &[
                ("sys/class/leds/input5::numlock/brightness", "0\n"),
                ("sys/class/leds/input9::numlock/brightness", "0\n"),
                ("sys/class/leds/input5::capslock/brightness", "0\n"),
            ],
        );
        // Two keyboards: both numlock files are written.
        assert!(write_led(&sys, Led::Num, true));
        assert_eq!(
            sys.read("sys/class/leds/input5::numlock/brightness"),
            Some("1".to_owned())
        );
        assert_eq!(
            sys.read("sys/class/leds/input9::numlock/brightness"),
            Some("1".to_owned())
        );
        // Untouched LED.
        assert_eq!(
            sys.read("sys/class/leds/input5::capslock/brightness"),
            Some("0".to_owned())
        );
        // No matching directory: refused.
        assert!(!write_led(&sys, Led::Scroll, true));
        // And switching back off.
        write_led(&sys, Led::Num, false);
        assert_eq!(
            sys.read("sys/class/leds/input5::numlock/brightness"),
            Some("0".to_owned())
        );
    }

    #[test]
    fn ledset_with_and_get_agree() {
        let set = LedSet::default().with(Led::Caps, true);
        assert!(set.caps);
        assert!(!set.num);
        assert!(set.get(Led::Caps));
        assert!(set.with(Led::Scroll, true).scroll);
        // `with` copies: the original stays untouched.
        assert!(!set.scroll);
    }

    #[test]
    fn leds_cover_exactly_the_three_locks() {
        // The dispatch table is total: the three codes map to the three
        // LEDs, anything else is unknown.
        assert_eq!(Led::from_evdev_code(0), Some(Led::Num));
        assert_eq!(Led::from_evdev_code(1), Some(Led::Caps));
        assert_eq!(Led::from_evdev_code(2), Some(Led::Scroll));
        assert_eq!(Led::from_evdev_code(3), None);
    }
}
