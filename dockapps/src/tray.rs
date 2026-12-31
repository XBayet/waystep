// SPDX-License-Identifier: GPL-3.0-or-later
//! System-tray host, shared by the three tray dock-apps (`waystep-docker`,
//! `waystep-wmsystemtray` and `waystep-wmsystray`).
//!
//! # What is a "tray"?
//!
//! The original Window Maker dockapps called `docker`, `wmsystemtray` and
//! `wmsystray` were *containers*: they showed small icons published by other
//! running programs (chat clients, volume controls, network applets…). On
//! X11 those programs talked to each other through an old protocol called
//! XEmbed: the container literally swallowed the child windows of the other
//! programs. That trick cannot work in a native Wayland dockapp, so we use
//! the modern replacement: **StatusNotifierItem** (SNI for short), the
//! protocol invented by KDE and now spoken by almost every Linux desktop.
//!
//! # How SNI works, in three sentences
//!
//! 1. Every program with a tray icon publishes a small DBus object called a
//!    *StatusNotifierItem*, with properties such as `Title`, `Status` and
//!    `IconPixmap` (the icon pixels), plus signals like `NewIcon` that fire
//!    when something changes.
//! 2. Exactly one program on the session acts as the *host* (also called the
//!    *watcher*): it owns the well-known DBus name
//!    `org.kde.StatusNotifierWatcher` and answers `RegisterStatusNotifierItem`
//!    calls from the icon publishers.
//! 3. The host draws the icons wherever it wants — here, inside our dockapp
//!    tile.
//!
//! # How this module is organised
//!
//! - A **background thread** owns the DBus connection, plays the watcher
//!   role, and spawns one thread per tray item to track its properties and
//!   signals. This follows the same pattern as `netmon` and `mounts`: slow
//!   work never runs on the drawing thread, results travel through an
//!   `std::sync::mpsc` channel, and the dockapp only *polls* the channel in
//!   `tick()`.
//! - **Pure helper functions** (`parse_icon_pixmap`, `parse_status`,
//!   `split_service`, the layout functions, `draw_icon`) do all the fiddly
//!   work without any DBus involved, so they can be unit-tested offline.
//!
//! # Rust notions met here (explained for a newcomer)
//!
//! - `std::sync::mpsc`: a *channel*, a one-way pipe between two threads.
//!   `Sender` pushes values, `Receiver` pulls them with `try_recv()` (never
//!   blocks) or `recv()` (blocks until one arrives).
//! - `Arc<Mutex<T>>`: a value shared by several threads (`Arc` = atomic
//!   reference counting, so the last thread to let go frees it) with a lock
//!   (`Mutex`) so only one thread at a time can look at or modify it.
//! - `zbus`: a pure-Rust DBus library. Its `blocking` API blocks the calling
//!   thread until DBus answers — which is exactly what we want inside
//!   background threads, and never on the drawing thread.
//! - `zvariant`: the DBus data model. A `Value` is a tagged union that can
//!   hold any DBus type (integers, strings, arrays, structures…); we match
//!   on its variants to decode icon pixmaps by hand.
//!
//! # Known limitation (inherent to SNI)
//!
//! Only one process on the session can own the watcher name. If you launch
//! two tray dockapps at once, the second one detects the situation and
//! switches to a read-only "client mode": it polls the first dockapp's
//! watcher every few seconds and shows the same icons, without registering
//! new items itself.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use waystep_dockapp::tiny_skia::{Pixmap, PremultipliedColorU8};
use waystep_dockapp::widgets::{color, Area, Painter, INNER};
use waystep_dockapp::{Align, TextRenderer};
// The `blocking` API of zbus blocks the calling thread until DBus answers —
// exactly what we want inside background threads (never on the drawing one).
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

use crate::i18n::Lang;

/// Well-known DBus name of the tray host. Every SNI implementation agrees on
/// this name; owning it is what makes us "the" tray of the session.
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";

/// Object path where we serve the watcher interface.
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// DBus interface implemented by tray items (the programs with icons).
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";

/// Paths an item may use. The spec says the item sends its own path in the
/// `RegisterStatusNotifierItem` call, but some programs send only their bus
/// name and park the item at one of these conventional paths.
const FALLBACK_ITEM_PATHS: [&str; 3] = [
    "/StatusNotifierItem",
    "/org/kde/StatusNotifierItem",
    "/org/freedesktop/StatusNotifierItem",
];

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

/// An icon bitmap as sent over DBus, before any scaling.
///
/// SNI pixmaps are raw **ARGB8888**: 4 bytes per pixel, in "network" order,
/// i.e. alpha first, then red, green, blue. This is *not* the RGBA order used
/// by `tiny-skia`, hence the dedicated type and the byte swapping in
/// [`draw_icon`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconPix {
    /// Width in pixels (already multiplied by the source's device ratio).
    pub w: i32,
    /// Height in pixels.
    pub h: i32,
    /// `w * h * 4` bytes of ARGB8888 data.
    pub argb: Vec<u8>,
}

/// State of a tray item, as advertised by its `Status` property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayStatus {
    /// Normal icon, always shown.
    Active,
    /// The program asked to be hidden (e.g. a dormant backend). Standard SNI
    /// behaviour is to keep passive items out of sight, so we do too.
    Passive,
    /// The program wants attention (new message, error…). The tray apps draw
    /// these with a colored frame.
    NeedsAttention,
}

/// One tray icon, the way the dockapps want to see it: everything already
/// decoded, ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayIcon {
    /// Identity of the item: `busname/objectpath`, unique on the session.
    /// Used as a key to merge updates and to detect departures.
    pub id: String,
    /// Human-readable name (`Title` property, falling back to `Id`).
    pub title: String,
    /// Active / Passive / NeedsAttention.
    pub status: TrayStatus,
    /// Tooltip text (`ToolTip` property, description or title part).
    pub tooltip: Option<String>,
    /// Decoded icon bitmap, `None` until an `IconPixmap` arrives.
    pub icon: Option<IconPix>,
}

impl TrayIcon {
    /// Items the tray should actually draw: everything except `Passive`.
    pub fn visible(&self) -> bool {
        self.status != TrayStatus::Passive
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested offline, no DBus involved)
// ---------------------------------------------------------------------------

/// Splits a `RegisterStatusNotifierItem` argument into `(bus name, path)`.
///
/// The argument is either a bare bus name (`org.example.Applet`) — in which
/// case the item sits at the conventional `/StatusNotifierItem` path — or an
/// explicit `busname/objectpath` pair (`org.example.Applet/org/example/Path`).
/// We split at the **first** slash because bus names never contain slashes
/// while object paths always start with one.
pub fn split_service(service: &str) -> (String, String) {
    match service.split_once('/') {
        Some((bus, path)) => (bus.to_owned(), format!("/{path}")),
        None => (service.to_owned(), "/StatusNotifierItem".to_owned()),
    }
}

/// Like [`split_service`], for the argument of a registration sent by
/// `sender` (its unique bus name, `:1.42`). libappindicator, Ayatana and
/// Qt often pass the object path alone (`/org/ayatana/NotificationItem/x`):
/// the item then lives on the sender's connection, as KDE's watcher does it.
pub fn resolve_service(service: &str, sender: Option<&str>) -> (String, String) {
    match (service.starts_with('/'), sender) {
        (true, Some(sender)) => (sender.to_owned(), service.to_owned()),
        _ => split_service(service),
    }
}

/// Decodes the `Status` property string into a [`TrayStatus`].
///
/// Anything unknown is treated as `Active`: showing a normal icon is the
/// least surprising behaviour when a program deviates from the spec.
pub fn parse_status(status: &str) -> TrayStatus {
    match status {
        "Passive" => TrayStatus::Passive,
        "NeedsAttention" => TrayStatus::NeedsAttention,
        _ => TrayStatus::Active,
    }
}

/// Decodes the `Id` property, which the spec types as an integer but which
/// several real programs send as a string. We accept both and return the
/// textual form.
pub fn parse_id(value: &OwnedValue) -> String {
    match &**value {
        Value::Str(s) => s.as_str().to_owned(),
        Value::I32(i) => i.to_string(),
        Value::U32(i) => i.to_string(),
        _ => String::new(),
    }
}

/// Decodes the `ToolTip` property, a DBus structure
/// `(icon_name, icon_pixmaps, title, description)`.
///
/// We only keep the text: the tray icons here are square and small, too small
/// for a second image. The description is preferred, falling back to the
/// title; empty strings count as absent.
pub fn parse_tooltip(value: &Value<'_>) -> Option<String> {
    let Value::Structure(s) = value else {
        return None;
    };
    let f = s.fields();
    if f.len() < 4 {
        return None;
    }
    let text = |i: usize| match &f[i] {
        Value::Str(s) if !s.is_empty() => Some(s.as_str().to_owned()),
        _ => None,
    };
    text(3).or_else(|| text(2))
}

/// Decodes the `IconPixmap` property, of DBus type `a(iiay)`: an array of
/// `(width, height, ARGB bytes)` triples. Programs may offer several sizes;
/// we keep the **largest** one, because shrinking loses less detail than
/// enlarging.
///
/// Parsing is done by hand (matching on `Value` variants) instead of asking
/// zbus to deserialize into `Vec<(i32, i32, Vec<u8>)>`: hand parsing is
/// tolerant to odd programs that send the wrong integer types, and it is easy
/// to unit-test with hand-built values.
pub fn parse_icon_pixmap(value: &Value<'_>) -> Option<IconPix> {
    let Value::Array(arr) = value else {
        return None;
    };
    let mut best: Option<IconPix> = None;
    for elem in arr.inner() {
        let Value::Structure(s) = elem else {
            continue;
        };
        let f = s.fields();
        if f.len() < 3 {
            continue;
        }
        // Width and height: accept i32 (the spec) and u32.
        let (Some(w), Some(h)) = (as_i32(&f[0]), as_i32(&f[1])) else {
            continue;
        };
        // Pixel bytes: an array of u8. Any non-u8 element makes the entry
        // unusable, so we bail out of this one.
        let Value::Array(bytes) = &f[2] else {
            continue;
        };
        let mut argb = Vec::with_capacity(bytes.inner().len());
        let mut ok = true;
        for b in bytes.inner() {
            match b {
                Value::U8(b) => argb.push(*b),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        // A pixmap shorter than its declared size would panic later during
        // blitting; refuse it here instead.
        if w <= 0 || h <= 0 || argb.len() < w as usize * h as usize * 4 {
            continue;
        }
        let cand = IconPix { w, h, argb };
        if best.as_ref().is_none_or(|b| cand.w * cand.h > b.w * b.h) {
            best = Some(cand);
        }
    }
    best
}

/// Reads a DBus value as an `i32`, accepting the unsigned variant too.
fn as_i32(v: &Value<'_>) -> Option<i32> {
    match v {
        Value::I32(i) => Some(*i),
        Value::U32(i) => i32::try_from(*i).ok(),
        _ => None,
    }
}

/// Blits an icon onto the tile canvas with **nearest-neighbour** scaling.
///
/// Parameters `x`, `y` and `size` are in *logical* points, like every drawing
/// coordinate in this crate; they are multiplied by `scale` here to land on
/// real pixels. Nearest neighbour (pick the closest source pixel instead of
/// averaging) keeps tiny icons crisp, which matters more at tray size than
/// smooth gradients would.
///
/// Fully transparent source pixels are skipped, so the cell background drawn
/// by the dockapp stays visible around the icon's rounded corners.
pub fn draw_icon(canvas: &mut Pixmap, scale: f64, icon: &IconPix, x: f32, y: f32, size: f32) {
    let s = scale as f32;
    let x0 = (x * s).round() as i32;
    let y0 = (y * s).round() as i32;
    let w = (size * s).round().max(1.0) as i32;
    let h = w; // cells are square, so is the icon
    let cw = canvas.width() as i32;
    let ch = canvas.height() as i32;
    let iw = icon.w.max(1) as usize;
    let ih = icon.h.max(1) as usize;
    let pixels = canvas.pixels_mut();
    for dy in 0..h {
        let py = y0 + dy;
        if py < 0 || py >= ch {
            continue;
        }
        // Which source row feeds this destination row? Classic
        // nearest-neighbour mapping: scale, then clamp into range.
        let sy = ((dy as usize) * ih / h as usize).min(ih - 1);
        for dx in 0..w {
            let px = x0 + dx;
            if px < 0 || px >= cw {
                continue;
            }
            let sx = ((dx as usize) * iw / w as usize).min(iw - 1);
            let Some(b) = icon.argb.get((sy * iw + sx) * 4..(sy * iw + sx) * 4 + 4) else {
                continue;
            };
            // ARGB in network order: alpha byte first. Premultiply the RGB
            // channels by alpha, because `tiny-skia` stores colors
            // premultiplied (each channel already scaled by the opacity).
            let (a, r, g, bl) = (b[0], b[1], b[2], b[3]);
            if a == 0 {
                continue; // keep the cell background
            }
            let premul = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
            if let Some(c) = PremultipliedColorU8::from_rgba(premul(r), premul(g), premul(bl), a) {
                pixels[py as usize * cw as usize + px as usize] = c;
            }
        }
    }
}

/// One square cell of the tray layout, in logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Edge length (cells are square).
    pub size: f32,
}

/// Lays out `count` square cells in a single horizontal row, centred in
/// `area`. `max_cell` caps the cell size so a sparse tray does not grow
/// giant icons (used by `wmsystray`, which prefers small icons that all fit).
pub fn row_layout(count: usize, area: Area, max_cell: f32) -> Vec<Cell> {
    if count == 0 {
        return Vec::new();
    }
    let n = count as f32;
    let size = (area.w / n).min(area.h).min(max_cell);
    let total = size * n;
    let x0 = area.x + (area.w - total) / 2.0;
    let y0 = area.y + (area.h - size) / 2.0;
    (0..count)
        .map(|i| Cell {
            x: x0 + i as f32 * size,
            y: y0,
            size,
        })
        .collect()
}

/// Lays out `count` cells in a grid of `columns` columns, filled row by row
/// and centred in `area` (used by `wmsystemtray`, whose original shows a
/// vertical stack).
pub fn grid_layout(count: usize, columns: usize, area: Area, max_cell: f32) -> Vec<Cell> {
    if count == 0 {
        return Vec::new();
    }
    let cols = columns.max(1) as f32;
    let rows = ((count as f32) / cols).ceil().max(1.0);
    let size = (area.w / cols).min(area.h / rows).min(max_cell);
    let x0 = area.x + (area.w - size * cols) / 2.0;
    let y0 = area.y + (area.h - size * rows) / 2.0;
    (0..count)
        .map(|i| Cell {
            x: x0 + (i % columns.max(1)) as f32 * size,
            y: y0 + (i / columns.max(1)) as f32 * size,
            size,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Shared state between the DBus threads and the drawing thread
// ---------------------------------------------------------------------------

/// What the DBus threads mutate and what they push to the dockapp.
struct Shared {
    /// Current items, in registration order. `TrayIcon` is the decoded,
    /// drawable form.
    items: Vec<TrayIcon>,
    /// Where snapshots are pushed. Sending a *full copy* of the list (rather
    /// than per-item diffs) keeps the drawing thread dumb: it just replaces
    /// its whole state with the newest snapshot.
    tx: Sender<Vec<TrayIcon>>,
}

impl Shared {
    /// Pushes a copy of the current list to the dockapp.
    ///
    /// `let _ =` ignores a send error: it only happens when the dockapp has
    /// exited, in which case nobody is listening and that is fine.
    fn push_snapshot(&self) {
        let _ = self.tx.send(self.items.clone());
    }
}

// ---------------------------------------------------------------------------
// The watcher (host) side, on the DBus thread
// ---------------------------------------------------------------------------

/// The `org.kde.StatusNotifierWatcher` interface, served by zbus.
///
/// The specification was drafted at freedesktop.org, but every program
/// (KDE, Qt, libappindicator and Ayatana, Electron) calls the interface by
/// its KDE name, the same as the bus name: serving it under the
/// freedesktop name made every registration fail.
///
/// zbus turns the snake_case Rust method names into the PascalCase DBus
/// names automatically (`registered_status_notifier_items` becomes the
/// `RegisteredStatusNotifierItems` property), so the names below match the
/// SNI specification exactly.
struct Watcher {
    /// Connection shared with the per-item threads we spawn.
    conn: Connection,
    /// State shared with those threads.
    shared: Arc<Mutex<Shared>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    /// Names of all registered items, `busname/objectpath`.
    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.shared
            .lock()
            .unwrap()
            .items
            .iter()
            .map(|i| i.id.clone())
            .collect()
    }

    /// Whether a host (us) is present. Always true: items check this before
    /// bothering to register.
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    /// Protocol version we speak.
    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        1
    }

    /// A program announces its tray icon. We reserve a slot immediately
    /// (so the icon appears even if reading its properties takes a while),
    /// then spawn a thread to track the item.
    fn register_status_notifier_item(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        service: String,
    ) {
        let sender = header.sender().map(|s| s.to_string());
        let (bus, path) = resolve_service(&service, sender.as_deref());
        if bus.is_empty() {
            return;
        }
        let id = format!("{bus}{path}");
        {
            let mut st = self.shared.lock().unwrap();
            // Already registered: nothing to do (programs sometimes
            // re-register when they restart their icon).
            if st.items.iter().any(|i| i.id == id) {
                return;
            }
            st.items.push(TrayIcon {
                id: id.clone(),
                title: String::new(),
                status: TrayStatus::Active,
                tooltip: None,
                icon: None,
            });
            st.push_snapshot();
        }
        let conn = self.conn.clone();
        let shared = self.shared.clone();
        // One thread per item: reading properties and waiting for signals
        // are blocking DBus calls, and one slow item (a program that stopped
        // answering) must not freeze the others.
        thread::spawn(move || watch_item(conn, shared, bus, path, id));
    }
}

/// Thread body for one tray item: reads its properties, then loops on its
/// change signals, refreshing the shared state after each one.
fn watch_item(conn: Connection, shared: Arc<Mutex<Shared>>, bus: String, path: String, id: String) {
    // Try the announced path first, then the conventional ones.
    let mut paths = vec![path];
    for p in FALLBACK_ITEM_PATHS {
        let p = p.to_owned();
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    let mut proxy = None;
    for p in paths {
        // `new_owned` takes ownership of the strings: the proxy can then
        // outlive this loop iteration (plain `new` would borrow them).
        let Ok(pr) =
            zbus::blocking::Proxy::new_owned(conn.clone(), bus.clone(), p.clone(), ITEM_INTERFACE)
        else {
            continue;
        };
        // A real item always has an `Id` property; use it as the probe that
        // tells us we found the right object path.
        if pr.get_property::<OwnedValue>("Id").is_ok() {
            proxy = Some(pr);
            break;
        }
    }
    let Some(proxy) = proxy else {
        // The item never became readable (the program exited right after
        // registering, or is broken): drop the placeholder slot.
        let mut st = shared.lock().unwrap();
        st.items.retain(|i| i.id != id);
        st.push_snapshot();
        return;
    };
    // Subscribe to the item's signals *before* the first read: a change
    // happening between the read and the subscription would otherwise be
    // missed. `receive_all_signals` yields every signal the proxy matches
    // (NewIcon, NewToolTip, NewStatus…); `next()` blocks until one arrives.
    let mut signals = proxy.receive_all_signals().ok();
    loop {
        let icon = read_item(&proxy, &id);
        {
            let mut st = shared.lock().unwrap();
            match st.items.iter_mut().find(|i| i.id == id) {
                Some(slot) => *slot = icon,
                // The item was removed (program exited) while we worked.
                None => return,
            }
            st.push_snapshot();
        }
        match signals.as_mut() {
            // Blocks until the next signal, or `None` when the connection
            // dies (then this thread simply ends).
            Some(sigs) => {
                if sigs.next().is_none() {
                    return;
                }
            }
            // No signal subscription: fall back to polling.
            None => thread::sleep(Duration::from_secs(3)),
        }
    }
}

/// Reads every property we care about from one item object.
fn read_item(proxy: &zbus::blocking::Proxy<'_>, id: &str) -> TrayIcon {
    let mut icon = TrayIcon {
        id: id.to_owned(),
        title: String::new(),
        status: TrayStatus::Active,
        tooltip: None,
        icon: None,
    };
    // `Id` is typed as an integer by the spec but often sent as a string;
    // `Title` is the nicer human-readable name when present.
    if let Ok(v) = proxy.get_property::<OwnedValue>("Id") {
        icon.title = parse_id(&v);
    }
    if let Ok(v) = proxy.get_property::<OwnedValue>("Title") {
        if let Value::Str(s) = &*v {
            if !s.is_empty() {
                icon.title = s.as_str().to_owned();
            }
        }
    }
    if let Ok(v) = proxy.get_property::<OwnedValue>("Status") {
        if let Value::Str(s) = &*v {
            icon.status = parse_status(s.as_str());
        }
    }
    if let Ok(v) = proxy.get_property::<OwnedValue>("ToolTip") {
        icon.tooltip = parse_tooltip(&v);
    }
    if let Ok(v) = proxy.get_property::<OwnedValue>("IconPixmap") {
        icon.icon = parse_icon_pixmap(&v);
    }
    // Most GTK and Ayatana applets (nm-applet, blueman…) send no pixels,
    // only the name of an icon of the theme, sometimes with a folder of
    // their own (`IconThemePath`).
    if icon.icon.is_none() {
        let text = |name: &str| match proxy.get_property::<OwnedValue>(name).as_deref() {
            Ok(Value::Str(s)) => s.as_str().to_owned(),
            _ => String::new(),
        };
        let name = text("IconName");
        if !name.is_empty() {
            icon.icon = icon_from_name(&name, &text("IconThemePath"), NAMED_ICON_PX);
        }
    }
    icon
}

/// Size at which named icons are loaded, in pixels: the cells are at most
/// about 30 points, drawn at scale 2 on a HiDPI screen.
const NAMED_ICON_PX: u32 = 64;

/// Loads the icon `name` of the theme, looked up first in `theme_path` (a
/// folder given by the item, empty if none), then in the icon themes.
pub fn icon_from_name(name: &str, theme_path: &str, size_px: u32) -> Option<IconPix> {
    use std::sync::OnceLock;
    static FINDER: OnceLock<waystep_render::icon::IconFinder> = OnceLock::new();
    let finder = FINDER.get_or_init(waystep_render::icon::IconFinder::default);
    let own = (!theme_path.is_empty() && !name.contains('/'))
        .then(|| {
            ["svg", "png", "xpm"]
                .iter()
                .map(|ext| std::path::Path::new(theme_path).join(format!("{name}.{ext}")))
                .find(|p| p.is_file())
        })
        .flatten();
    let pixmap = match own {
        Some(path) => finder.load(&path.to_string_lossy(), size_px),
        None => finder.load(name, size_px),
    }?;
    Some(pixmap_to_argb(&pixmap))
}

/// Converts a `tiny-skia` pixmap (premultiplied RGBA) into the SNI pixel
/// layout of [`IconPix`] (ARGB in network order, not premultiplied).
pub fn pixmap_to_argb(p: &Pixmap) -> IconPix {
    let mut argb = Vec::with_capacity(p.pixels().len() * 4);
    for px in p.pixels() {
        let c = px.demultiply();
        argb.extend_from_slice(&[c.alpha(), c.red(), c.green(), c.blue()]);
    }
    IconPix {
        w: p.width() as i32,
        h: p.height() as i32,
        argb,
    }
}

/// Thread body: watches `NameOwnerChanged` on the DBus bus itself and drops
/// items whose owning program disappeared.
///
/// `NameOwnerChanged(name, old_owner, new_owner)` fires whenever a bus name
/// appears or vanishes; `new_owner` empty means the name is gone, i.e. the
/// program exited (or dropped that name).
fn monitor_removed(conn: Connection, shared: Arc<Mutex<Shared>>) {
    let Ok(proxy) = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return;
    };
    let Ok(signals) = proxy.receive_signal("NameOwnerChanged") else {
        return;
    };
    for msg in signals {
        // Body: three strings (name, old owner, new owner).
        let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else {
            continue;
        };
        if !new.is_empty() {
            continue; // a name appeared or changed owner: not a removal
        }
        let mut st = shared.lock().unwrap();
        let before = st.items.len();
        // The bus part of an item id is everything before the first slash.
        st.items
            .retain(|i| i.id.split('/').next() != Some(name.as_str()));
        if st.items.len() != before {
            st.push_snapshot();
        }
    }
}

/// Spawns the background thread that plays the tray-host role and returns
/// the channel on which it will push snapshots.
///
/// If another tray host already owns the watcher name (you launched two tray
/// dockapps), this thread switches to read-only *client mode*: it polls the
/// existing watcher and mirrors its items, without registering anything.
pub fn spawn_tray() -> Receiver<Vec<TrayIcon>> {
    let (tx, rx) = mpsc::channel();
    start_xembed_bridge();
    thread::Builder::new()
        .name("tray-watcher".into())
        .spawn(move || {
            let Ok(conn) = Connection::session() else {
                // No session bus at all: the channel sender is dropped here,
                // so the dockapp sees an end-of-stream and shows an empty
                // tray instead of hanging.
                return;
            };
            // Claim the watcher name. Failing means someone else already is
            // the watcher — fall back to client mode below.
            if conn.request_name(WATCHER_NAME).is_ok() {
                let shared = Arc::new(Mutex::new(Shared {
                    items: Vec::new(),
                    tx: tx.clone(),
                }));
                let iface = Watcher {
                    conn: conn.clone(),
                    shared: shared.clone(),
                };
                // Register our interface on the object server. From now on
                // zbus answers `RegisterStatusNotifierItem` calls on this
                // thread's behalf (the object server runs its own dispatch).
                if conn.object_server().at(WATCHER_PATH, iface).is_err() {
                    return;
                }
                let mon_shared = shared.clone();
                let mon_conn = conn.clone();
                thread::spawn(move || monitor_removed(mon_conn, mon_shared));
                // Park forever: the watcher interface and the monitor thread
                // do the work; this thread just must not exit, or the whole
                // connection would be dropped.
                loop {
                    thread::park();
                }
            } else {
                client_mode(conn, tx);
            }
        })
        .expect("spawning the tray thread");
    rx
}

/// Read-only fallback when another process already owns the watcher name:
/// poll its item list and mirror the icons, so several tray dockapps can
/// coexist on one session.
fn client_mode(conn: Connection, tx: Sender<Vec<TrayIcon>>) {
    let Ok(watcher) =
        zbus::blocking::Proxy::new_owned(conn.clone(), WATCHER_NAME, WATCHER_PATH, WATCHER_NAME)
    else {
        return;
    };
    loop {
        thread::sleep(Duration::from_secs(3));
        let Ok(ids) = watcher.get_property::<Vec<String>>("RegisteredStatusNotifierItems") else {
            continue;
        };
        let icons = ids
            .iter()
            .filter_map(|id| {
                let (bus, path) = split_service(id);
                let pr = zbus::blocking::Proxy::new_owned(conn.clone(), bus, path, ITEM_INTERFACE);
                Some(read_item(&pr.ok()?, id))
            })
            .collect::<Vec<_>>();
        let _ = tx.send(icons);
    }
}

// ---------------------------------------------------------------------------
// Tile drawing, shared by the three tray dockapps
// ---------------------------------------------------------------------------

/// Draws a whole tray tile: the sunken screen, one cell per visible icon,
/// the icons themselves, and a centered label when the tray is empty.
///
/// The layout (which cells where) is decided by the caller with [`row_layout`]
/// or [`grid_layout`], which is what makes the three dockapps look different
/// while sharing all the rest.
///
/// Drawing happens in two passes on purpose: the `Painter` borrows the canvas
/// (and the text renderer) to draw the cells, so it must be dropped before we
/// write icon pixels directly into the same canvas.
pub fn draw_tray(
    canvas: &mut Pixmap,
    scale: f64,
    text: &mut TextRenderer,
    icons: &[TrayIcon],
    cells: &[Cell],
    empty_label: &str,
) {
    // Passive items are hidden: the cells were laid out for the *visible*
    // count, so filter here too to keep cells and icons aligned.
    let visible: Vec<&TrayIcon> = icons.iter().filter(|i| i.visible()).collect();
    // The painter work happens in an inner block: the borrow of `canvas` (and
    // of `text`) ends with the block, before we write icon pixels directly.
    {
        let mut g = Painter::new(canvas, scale, text);
        g.screen();
        for (cell, icon) in cells.iter().zip(&visible) {
            // Recessed cell background, like the other dockapps' gauges.
            g.rect(cell.x, cell.y, cell.size, cell.size, color::TRACK);
            if icon.status == TrayStatus::NeedsAttention {
                // "Needs attention" items get a colored frame, the way the
                // original trays flashed or tinted urgent icons.
                g.rect(cell.x, cell.y, cell.size, 1.0, color::AMBER);
                g.rect(
                    cell.x,
                    cell.y + cell.size - 1.0,
                    cell.size,
                    1.0,
                    color::AMBER,
                );
            }
        }
        if visible.is_empty() {
            g.text(
                empty_label,
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                INNER.y + INNER.h / 2.0,
                Align::Center,
            );
        }
    }
    // Painter gone: stamp the icons straight into the canvas.
    for (cell, icon) in cells.iter().zip(&visible) {
        if let Some(pix) = &icon.icon {
            // One point of padding on each side, inside the cell frame.
            draw_icon(
                canvas,
                scale,
                pix,
                cell.x + 1.0,
                cell.y + 1.0,
                cell.size - 2.0,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The part the dockapps use on the drawing thread
// ---------------------------------------------------------------------------

/// Drawing-thread half of the tray: holds the latest snapshot and the channel
/// to receive newer ones. Mirrors the `rx`/`collect()` pattern of `netmon`
/// and `mounts`.
pub struct TrayHost {
    /// Snapshots pushed by the background thread; `None` in preset mode
    /// (tests, gallery) where no thread is running.
    rx: Option<Receiver<Vec<TrayIcon>>>,
    /// Latest snapshot.
    icons: Vec<TrayIcon>,
    /// Language for the empty-tray label.
    lang: Lang,
}

impl TrayHost {
    /// Real mode: spawns the DBus background thread.
    pub fn new(lang: Lang) -> Self {
        TrayHost {
            rx: Some(spawn_tray()),
            icons: Vec::new(),
            lang,
        }
    }

    /// Preset mode: fixed icons, no background thread (tests, gallery).
    pub fn preset(icons: Vec<TrayIcon>, lang: Lang) -> Self {
        TrayHost {
            rx: None,
            icons,
            lang,
        }
    }

    /// Drains the channel and returns whether the display changed.
    pub fn collect(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.rx {
            // Keep only the newest snapshot: `try_recv` in a loop, each one
            // replacing the previous.
            while let Ok(snapshot) = rx.try_recv() {
                if snapshot != self.icons {
                    self.icons = snapshot;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Latest known items (including passive ones; filter when drawing).
    pub fn icons(&self) -> &[TrayIcon] {
        &self.icons
    }

    /// Label shown when no icon is registered.
    pub fn empty_label(&self) -> &'static str {
        self.lang.no_tray()
    }

    /// A click at `(x, y)` (logical points) on a tile laid out in `cells`:
    /// the left button asks the item under the pointer to show itself
    /// (`Activate`, usually its main window). The call runs on a short
    /// thread, so a program that does not answer never blocks the tile.
    /// Items without `Activate` (Ayatana applets such as nm-applet, which
    /// only offer a menu) ignore it. Returns the id of the item clicked.
    pub fn click(&self, cells: &[Cell], x: f64, y: f64, button: u32) -> Option<String> {
        const BTN_LEFT: u32 = 0x110;
        if button != BTN_LEFT {
            return None;
        }
        let id = icon_at(&self.icons, cells, x as f32, y as f32)?.id.clone();
        // Preset mode (tests, gallery): no bus to talk to.
        if self.rx.is_some() {
            let target = id.clone();
            thread::spawn(move || activate(&target));
        }
        Some(id)
    }
}

/// The visible item drawn in the cell under `(x, y)`, cells and visible
/// items being matched in order as in [`draw_tray`].
pub fn icon_at<'a>(icons: &'a [TrayIcon], cells: &[Cell], x: f32, y: f32) -> Option<&'a TrayIcon> {
    cells
        .iter()
        .zip(icons.iter().filter(|i| i.visible()))
        .find(|(c, _)| x >= c.x && x < c.x + c.size && y >= c.y && y < c.y + c.size)
        .map(|(_, icon)| icon)
}

/// Calls `Activate(0, 0)` on the item `id` (`busname/objectpath`). The
/// position is the pointer's on screen, which a Wayland client does not
/// know; programs use it at most to place a popup.
fn activate(id: &str) {
    let (bus, path) = split_service(id);
    let Ok(conn) = Connection::session() else {
        return;
    };
    let result = conn.call_method(
        Some(bus.as_str()),
        path.as_str(),
        Some(ITEM_INTERFACE),
        "Activate",
        &(0i32, 0i32),
    );
    if let Err(err) = result {
        eprintln!("tray: Activate on {id} failed: {err}");
    }
}

// ---------------------------------------------------------------------------
// Tests (offline: they build DBus values by hand, no bus needed)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// X11 tray icons (XEmbed), through a bridge
// ---------------------------------------------------------------------------

/// Program that plays the X11 system tray (`_NET_SYSTEM_TRAY_S0`, the
/// XEmbed protocol) and republishes each icon as a StatusNotifierItem: KDE's
/// `xembedsniproxy` (package plasma-workspace). Without it, a program that
/// only knows the X11 tray — Wine and Proton games above all — finds no
/// tray and shows its icon in a window of its own.
const XEMBED_BRIDGE: &str = "xembedsniproxy";

/// Delay before looking for the bridge: the session's own `autostart`
/// programs start at the same time as the dock-apps, and one of them may
/// be the bridge. The `--preview` mode exits well before.
const XEMBED_BRIDGE_DELAY: Duration = Duration::from_secs(3);

/// Starts [`XEMBED_BRIDGE`] in the background, once, if the session has an
/// X server (`DISPLAY`), the bridge is installed and no copy of it runs
/// for this user yet. Several tray dock-apps, or a bridge started by the
/// configuration, thus never start a second one. The bridge outlives the
/// dock-app: other trays may still show its icons.
fn start_xembed_bridge() {
    let spawned = thread::Builder::new()
        .name("xembed-bridge".into())
        .spawn(|| {
            thread::sleep(XEMBED_BRIDGE_DELAY);
            if std::env::var_os("DISPLAY").is_none() {
                return;
            }
            let Some(uid) = own_uid() else {
                return;
            };
            if process_running(std::path::Path::new("/proc"), XEMBED_BRIDGE, uid) {
                return;
            }
            // Not installed: nothing to do, the tray still shows the
            // StatusNotifierItem icons.
            if let Ok(mut child) = std::process::Command::new(XEMBED_BRIDGE)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                // Reaped when it ends, so that no zombie is left behind.
                let _ = child.wait();
            }
        });
    drop(spawned);
}

/// User id of this process (owner of `/proc/self`).
fn own_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// Whether a process named `name` (its `comm`, the name the kernel keeps,
/// cut to 15 bytes) runs for the user `uid`, according to the process
/// folder `proc` (`/proc`, or a fake one in the tests).
fn process_running(proc: &std::path::Path, name: &str, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let comm: String = name.chars().take(15).collect();
    let Ok(entries) = std::fs::read_dir(proc) else {
        return false;
    };
    entries.flatten().any(|e| {
        let pid = e.file_name();
        pid.to_str()
            .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit()))
            && e.metadata().is_ok_and(|m| m.uid() == uid)
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == comm)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bridge is found by its process name, for this user only; other
    /// names, non-numeric folders and other users' processes do not count.
    #[test]
    fn finds_the_bridge_process() {
        let root = std::env::temp_dir().join(format!("waystep-proc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let comm = |dir: &str, name: &str| {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("comm"), format!("{name}\n")).unwrap();
        };
        comm("12", "foot");
        comm("self", XEMBED_BRIDGE);
        let uid = own_uid().unwrap();
        assert!(!process_running(&root, XEMBED_BRIDGE, uid));
        comm("345", XEMBED_BRIDGE);
        assert!(process_running(&root, XEMBED_BRIDGE, uid));
        assert!(!process_running(&root, XEMBED_BRIDGE, uid + 1));
        // The kernel cuts names to 15 bytes.
        comm("678", "a-very-long-pro");
        assert!(process_running(&root, "a-very-long-program", uid));
        assert!(!process_running(&root.join("missing"), XEMBED_BRIDGE, uid));
        let _ = std::fs::remove_dir_all(&root);
    }
    use crate::testutil::{rgb, SCALES};
    use zbus::zvariant::{Array, Signature, StructureBuilder};

    /// Builds a DBus value of type `a(iiay)` from plain Rust data.
    fn pixmap_value(entries: &[(i32, i32, Vec<u8>)]) -> Value<'static> {
        let sig = Signature::try_from("iiay").unwrap();
        let mut arr = Array::new(&sig);
        for (w, h, bytes) in entries {
            let s = StructureBuilder::new()
                .append_field(Value::I32(*w))
                .append_field(Value::I32(*h))
                .append_field(Value::Array(byte_array(bytes)))
                .build()
                .unwrap();
            arr.append(Value::Structure(s)).unwrap();
        }
        Value::Array(arr)
    }

    /// Builds a DBus value of type `ay` (array of bytes).
    fn byte_array(bytes: &[u8]) -> Array<'static> {
        let sig = Signature::try_from("y").unwrap();
        let mut arr = Array::new(&sig);
        for b in bytes {
            arr.append(Value::U8(*b)).unwrap();
        }
        arr
    }

    #[test]
    fn services_are_split_into_bus_and_path() {
        assert_eq!(
            split_service("org.example.Applet"),
            ("org.example.Applet".into(), "/StatusNotifierItem".into())
        );
        assert_eq!(
            split_service("org.example.Applet/org/example/Path"),
            ("org.example.Applet".into(), "/org/example/Path".into())
        );
    }

    #[test]
    fn named_icons_are_loaded_from_the_item_folder() {
        let dir = std::env::temp_dir().join(format!("waystep-trayicon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("waystep-test-net.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#ff0000"/></svg>"##,
        )
        .unwrap();
        let icon = icon_from_name("waystep-test-net", dir.to_str().unwrap(), 8).unwrap();
        assert_eq!((icon.w, icon.h), (8, 8));
        assert_eq!(&icon.argb[..4], &[255, 255, 0, 0], "opaque red, ARGB");
        assert!(icon_from_name("waystep-no-such-icon", dir.to_str().unwrap(), 8).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn premultiplied_pixels_become_straight_argb() {
        let mut p = Pixmap::new(1, 1).unwrap();
        p.pixels_mut()[0] = PremultipliedColorU8::from_rgba(64, 0, 0, 128).unwrap();
        let icon = pixmap_to_argb(&p);
        assert_eq!(icon.argb[0], 128);
        assert!((126..=128).contains(&icon.argb[1]), "{}", icon.argb[1]);
    }

    #[test]
    fn a_left_click_finds_the_item_under_the_pointer() {
        let item = |id: &str, status| TrayIcon {
            id: id.into(),
            title: String::new(),
            status,
            tooltip: None,
            icon: None,
        };
        // The passive item takes no cell: "b" is drawn in the second one.
        let icons = vec![
            item("a", TrayStatus::Active),
            item("hidden", TrayStatus::Passive),
            item("b", TrayStatus::NeedsAttention),
        ];
        let cells = [
            Cell {
                x: 10.0,
                y: 20.0,
                size: 18.0,
            },
            Cell {
                x: 30.0,
                y: 20.0,
                size: 18.0,
            },
        ];
        let host = TrayHost::preset(icons, Lang::Fr);
        assert_eq!(host.click(&cells, 12.0, 25.0, 0x110).as_deref(), Some("a"));
        assert_eq!(host.click(&cells, 47.5, 37.0, 0x110).as_deref(), Some("b"));
        assert_eq!(host.click(&cells, 29.0, 25.0, 0x110), None, "between cells");
        assert_eq!(host.click(&cells, 12.0, 25.0, 0x111), None, "right button");
    }

    #[test]
    fn a_bare_object_path_lives_on_the_sender() {
        // libappindicator / Ayatana (nm-applet --indicator) register this way.
        assert_eq!(
            resolve_service("/org/ayatana/NotificationItem/nm_applet", Some(":1.115")),
            (
                ":1.115".into(),
                "/org/ayatana/NotificationItem/nm_applet".into()
            )
        );
        assert_eq!(
            resolve_service("org.example.Applet", Some(":1.7")),
            ("org.example.Applet".into(), "/StatusNotifierItem".into())
        );
        // No sender known: the path cannot be resolved, the bus stays empty
        // and the registration is ignored.
        assert_eq!(resolve_service("/StatusNotifierItem", None).0, "");
    }

    #[test]
    fn statuses_are_parsed() {
        assert_eq!(parse_status("Active"), TrayStatus::Active);
        assert_eq!(parse_status("Passive"), TrayStatus::Passive);
        assert_eq!(parse_status("NeedsAttention"), TrayStatus::NeedsAttention);
        assert_eq!(parse_status("whatever"), TrayStatus::Active);
    }

    #[test]
    fn ids_accept_integers_and_strings() {
        let s: OwnedValue = Value::from("my-icon").try_to_owned().unwrap();
        assert_eq!(parse_id(&s), "my-icon");
        let i: OwnedValue = Value::from(42_i32).try_to_owned().unwrap();
        assert_eq!(parse_id(&i), "42");
    }

    #[test]
    fn pixmaps_are_decoded_and_the_largest_wins() {
        // Two entries: a 1×1 (ignored) and a 2×1 (kept) pixmap.
        let v = pixmap_value(&[
            (1, 1, vec![255, 0, 0, 0]),
            (2, 1, vec![255, 255, 0, 0, 0, 0, 255, 0]),
        ]);
        let pix = parse_icon_pixmap(&v).expect("a pixmap should decode");
        assert_eq!((pix.w, pix.h), (2, 1));
        assert_eq!(pix.argb, vec![255, 255, 0, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn pixmaps_reject_garbage() {
        // Not an array at all.
        assert_eq!(parse_icon_pixmap(&Value::from("hello")), None);
        // Declared size larger than the byte buffer: refused rather than
        // read out of bounds later.
        let v = pixmap_value(&[(4, 4, vec![0; 5])]);
        assert_eq!(parse_icon_pixmap(&v), None);
        // Negative dimensions.
        let v = pixmap_value(&[(-1, 4, vec![0; 16])]);
        assert_eq!(parse_icon_pixmap(&v), None);
    }

    #[test]
    fn tooltips_keep_the_text_parts() {
        // `&'static str` so the built `Structure` owns no borrowed data.
        let tooltip = |description: &'static str| {
            StructureBuilder::new()
                .append_field(Value::from("icon-name"))
                .append_field(Value::Array(Array::new(
                    &Signature::try_from("iiay").unwrap(),
                )))
                .append_field(Value::from("Title"))
                .append_field(Value::from(description))
                .build()
                .unwrap()
        };
        let v = Value::Structure(tooltip("A description"));
        assert_eq!(parse_tooltip(&v), Some("A description".into()));
        // Empty description: fall back to the title.
        let v = Value::Structure(tooltip(""));
        assert_eq!(parse_tooltip(&v), Some("Title".into()));
    }

    #[test]
    fn passive_icons_are_hidden() {
        let icon = |status| TrayIcon {
            id: "x".into(),
            title: String::new(),
            status,
            tooltip: None,
            icon: None,
        };
        assert!(icon(TrayStatus::Active).visible());
        assert!(icon(TrayStatus::NeedsAttention).visible());
        assert!(!icon(TrayStatus::Passive).visible());
    }

    #[test]
    fn rows_are_laid_out_horizontally() {
        let cells = row_layout(3, INNER, 24.0);
        assert_eq!(cells.len(), 3);
        // All cells same size, left to right, inside the area.
        for pair in cells.windows(2) {
            assert_eq!(pair[0].size, pair[1].size);
            assert!(pair[0].x < pair[1].x);
        }
        for c in &cells {
            assert!(c.x >= INNER.x && c.x + c.size <= INNER.x + INNER.w + 0.01);
            assert!(c.y >= INNER.y && c.y + c.size <= INNER.y + INNER.h + 0.01);
        }
        // The cap limits giant icons when only one is present.
        let one = row_layout(1, INNER, 16.0);
        assert_eq!(one[0].size, 16.0);
    }

    #[test]
    fn grids_fill_row_by_row() {
        let cells = grid_layout(5, 2, INNER, 24.0);
        assert_eq!(cells.len(), 5);
        // Two per row: cells 0 and 1 share a y, cell 2 starts the next row.
        assert_eq!(cells[0].y, cells[1].y);
        assert!(cells[2].y > cells[0].y);
        for c in &cells {
            assert!(c.x >= INNER.x && c.x + c.size <= INNER.x + INNER.w + 0.01);
            assert!(c.y >= INNER.y && c.y + c.size <= INNER.y + INNER.h + 0.01);
        }
    }

    #[test]
    fn icons_are_blitted_with_nearest_neighbour() {
        // A 2×2 icon: opaque red, transparent, opaque green, opaque blue
        // (ARGB order: alpha byte first).
        let icon = IconPix {
            w: 2,
            h: 2,
            argb: vec![
                255, 255, 0, 0, // red
                0, 0, 0, 0, // transparent
                255, 0, 255, 0, // green
                255, 0, 0, 255, // blue
            ],
        };
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut canvas = Pixmap::new(px, px).unwrap();
            // Blit at logical (10, 10), size 4 pt.
            draw_icon(&mut canvas, scale, &icon, 10.0, 10.0, 4.0);
            let s = scale as f32;
            let x = (10.0 * s).round() as u32;
            let y = (10.0 * s).round() as u32;
            let cell = (4.0 * s).round() as u32;
            // Top-left quadrant: opaque red.
            assert_eq!(rgb(&canvas, x, y), (255, 0, 0));
            // Top-right quadrant: transparent — canvas untouched (0, 0, 0)
            // with alpha 0, which rgb() reports as (0, 0, 0).
            assert_eq!(rgb(&canvas, x + cell - 1, y), (0, 0, 0));
            // Bottom-left quadrant: opaque green.
            assert_eq!(rgb(&canvas, x, y + cell - 1), (0, 255, 0));
            // Bottom-right quadrant: opaque blue.
            assert_eq!(rgb(&canvas, x + cell - 1, y + cell - 1), (0, 0, 255));
        }
    }

    #[test]
    fn blitting_stays_inside_the_canvas() {
        // An icon much larger than the requested cell, blitted partly off
        // the canvas edge: must not panic.
        // A flat 64×64 icon, every pixel the same opaque color
        // (ARGB: alpha 255, then 10, 20, 30).
        let icon = IconPix {
            w: 64,
            h: 64,
            argb: [255u8, 10, 20, 30].repeat(64 * 64),
        };
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut canvas = Pixmap::new(px, px).unwrap();
            draw_icon(&mut canvas, scale, &icon, 60.0, 60.0, 16.0);
            // Some pixel inside the visible part got painted.
            assert_eq!(rgb(&canvas, px - 1, px - 1), (10, 20, 30));
        }
    }

    #[test]
    fn the_host_collects_snapshots() {
        // Preset mode: collect() reports no change and keeps the icons.
        let icons = vec![TrayIcon {
            id: "a/b".into(),
            title: "Test".into(),
            status: TrayStatus::Active,
            tooltip: None,
            icon: None,
        }];
        let mut host = TrayHost::preset(icons.clone(), Lang::En);
        assert!(!host.collect());
        assert_eq!(host.icons(), icons);
        assert_eq!(host.empty_label(), "no icon");
    }
}
