// SPDX-License-Identifier: GPL-3.0-or-later
//! Local command channel and live configuration reload.
//!
//! A Unix socket `$XDG_RUNTIME_DIR/waystep-<display>.sock` (exported in
//! `WAYSTEP_SOCKET`) accepts one command per line:
//! `reload`, `config-path`, `version`. The reply fits on one line:
//! `ok …` or `erreur …`. From the command line: `waystep msg reload`.
//!
//! # Place in the whole
//!
//! This file has two sides:
//!
//! - **server**, inside the compositor: [`listen`] (called by `main.rs` at
//!   startup) opens the socket and registers it in the event loop; each
//!   connection is read without blocking, then `serve` runs the command;
//! - **client**: [`send`], used by `waystep msg …` and by
//!   `waystep import-wmaker`, connects to the running instance and returns
//!   its reply. The preferences application (`waystep-prefs`) speaks the
//!   same protocol with its own client (`session.rs`).
//!
//! It also holds the configuration reload ([`Waystep::reload_config`]) and
//! the theme change ([`Waystep::set_theme`]), which touch many caches of
//! other modules (dock, menus, window frames…).
//!
//! # Protocol
//!
//! Plain text, one request per connection: the client writes one line
//! terminated by `\n`, the compositor answers with one line starting with
//! `ok` or `erreur`, then closes. The commands are a closed list of
//! keywords; nothing beyond that is interpreted or executed.
//!
//! # Security safeguards
//!
//! - **Local access, owner only**: the socket lives in `XDG_RUNTIME_DIR`
//!   (the session's private directory) and its permissions are forced to
//!   `0600` after it is created.
//! - **No arbitrary execution**: only three fixed commands exist; any other
//!   text gets `error unknown command`.
//! - **The loop never blocks**: the compositor is single-threaded. A slow or
//!   malicious client must not freeze the screen; sockets are therefore
//!   non-blocking and read bit by bit as the loop wakes up.
//! - **Timeout**: a peer that has not sent its line within
//!   [`COMMAND_TIMEOUT`] is dropped (a timer removes its source even if it
//!   stays silent).
//! - **Bounded size**: beyond [`COMMAND_MAX`] bytes without a line end, the
//!   connection is dropped (no unbounded memory growth).
//! - **Valid text**: a command that is not UTF-8 is rejected.
//!
//! # Notions met here
//!
//! - **Unix socket**: a local communication channel between processes,
//!   represented by a special file.
//! - **calloop `Generic` source**: watches a file descriptor and calls a
//!   closure when it is readable; the closure returns
//!   `PostAction::Continue` (keep the source) or `Remove` (remove it).
//! - Rust: `Result<T, E>` and `?` to propagate errors, `while let`, `unsafe`
//!   justified by a `SAFETY` comment, `move` closures, the `env!` macro
//!   (value read at compile time), `#[cfg(test)]` tests.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use smithay::{
    input::keyboard::XkbConfig,
    output::Scale,
    reexports::calloop::{generic::Generic, EventLoop, Interest, Mode as CMode, PostAction},
    utils::SERIAL_COUNTER,
};
use waystep_config::Config;

use crate::{workspace::Workspace, CalloopData, Waystep};

/// Path of the command socket for a given Wayland display
/// (`wayland-1` → `$XDG_RUNTIME_DIR/waystep-wayland-1.sock`).
///
/// `None` if `XDG_RUNTIME_DIR` is not set: no socket is created rather than
/// putting one in a less protected directory.
pub fn socket_path(display: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&dir).join(format!("waystep-{display}.sock")))
}

// --- Event stream ------------------------------------------------------------

/// Subscribers of the event stream: `(id, stream)` pairs to which the
/// compositor writes `event <name>` lines as things happen (application
/// started, workspace changed…). A static registry rather than a field of
/// `Waystep`: events are emitted from many places that do not have the
/// state at hand (`spawn`, the workspace switch…), and a `Mutex` makes
/// that safe from any thread.
///
/// A `static` with a constructor that runs at compile time: `Mutex::new`
/// and `Vec::new` are `const` functions, so no lazy initialization crate
/// is needed.
static EVENT_SINKS: Mutex<Vec<(u64, UnixStream)>> = Mutex::new(Vec::new());
/// Id of the next subscriber (1, 2, 3…): the key used to remove the right
/// entry when a subscriber leaves.
static NEXT_SINK_ID: AtomicU64 = AtomicU64::new(1);
/// Maximum number of simultaneous subscribers: a runaway program must not
/// pile up connections (`events` connections are never closed by a
/// timeout, unlike commands).
const EVENT_SINKS_MAX: usize = 16;

/// Registers an event subscriber and returns its id; `None` if there are
/// already too many. The stream must be non-blocking (it is: the
/// connection was set so on arrival), so that broadcasting never blocks
/// the compositor even if a subscriber stops reading.
fn add_event_sink(stream: UnixStream) -> Option<u64> {
    let mut sinks = EVENT_SINKS.lock().unwrap_or_else(|p| p.into_inner());
    if sinks.len() >= EVENT_SINKS_MAX {
        return None;
    }
    let id = NEXT_SINK_ID.fetch_add(1, Ordering::Relaxed);
    sinks.push((id, stream));
    Some(id)
}

/// Removes subscriber `id` (peer gone, or misbehaving).
fn remove_event_sink(id: u64) {
    EVENT_SINKS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .retain(|(i, _)| *i != id);
}

/// Broadcasts an event to the subscribers: each one receives a line
/// `event <name>`.
///
/// Called from anywhere in the compositor (`ipc::emit("workspace-change")`),
/// it needs neither the state nor the event loop. A write that fails means
/// the subscriber is gone (or its socket buffer is full because it stopped
/// reading): it is dropped on the way — `retain` keeps only the entries
/// whose write succeeded.
pub fn emit(event: &str) {
    let mut sinks = EVENT_SINKS.lock().unwrap_or_else(|p| p.into_inner());
    // `retain_mut` (not `retain`): writing to the stream needs a mutable
    // borrow, and the entries whose write fails are dropped on the way.
    sinks.retain_mut(|(_, s)| writeln!(s, "event {event}").is_ok());
}

/// The `locks` event: `locks num=1 caps=0 scroll=0` (an LED the keymap
/// does not have counts as off).
pub fn locks_event(leds: smithay::input::keyboard::LedState) -> String {
    let bit = |on: Option<bool>| u8::from(on == Some(true));
    format!(
        "locks num={} caps={} scroll={}",
        bit(leds.num),
        bit(leds.caps),
        bit(leds.scroll)
    )
}

/// Evdev code of a lock key named in `toggle-lock` (`num`, `caps`,
/// `scroll`).
fn lock_key(name: &str) -> Option<u32> {
    match name {
        "num" => Some(69),    // KEY_NUMLOCK
        "caps" => Some(58),   // KEY_CAPSLOCK
        "scroll" => Some(70), // KEY_SCROLLLOCK
        _ => None,
    }
}

/// Opens the command socket and adds it to the event loop.
///
/// Failure is not fatal: Waystep works without a command channel, it is
/// merely logged.
pub fn listen(event_loop: &mut EventLoop<'static, CalloopData>, state: &mut Waystep) {
    // Step 1: socket path, derived from the Wayland display name so that
    // several instances (TTY and nested) do not step on each other.
    let display = state.socket_name.to_string_lossy().into_owned();
    let Some(path) = socket_path(&display) else {
        return;
    };
    // A socket left behind by a previous session that crashed.
    let _ = std::fs::remove_file(&path);
    // Step 2: access rights.
    //
    // The umask is tightened around the `bind`, so that the socket is
    // owner-only *from birth*: between the bind and the `chmod` below
    // there would otherwise be a window where the permissions depend on
    // the umask and another process of the same session could connect.
    // `umask` is process-global: a file another thread created in the
    // meantime (in TTY mode, the `dbus-update-activation-environment`
    // helper is already running) would only get stricter permissions.
    // The `PermissionsExt` trait adds `from_mode` to permissions: this is
    // how Rust exposes Unix-specific functions.
    let old_umask = unsafe { libc::umask(0o077) };
    let listener = UnixListener::bind(&path);
    unsafe { libc::umask(old_umask) };
    let listener = match listener {
        Ok(l) => l,
        Err(err) => {
            tracing::warn!(%err, path = %path.display(), "command channel unavailable");
            return;
        }
    };
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    // Step 3: non-blocking listening, publication of the path for programs
    // launched from the session, and remembering it to delete the socket on
    // exit (see `main.rs`).
    let _ = listener.set_nonblocking(true);
    std::env::set_var("WAYSTEP_SOCKET", &path);
    state.ipc_path = Some(path.clone());
    // Step 4: registration in the loop. On each wake-up, every pending
    // connection is accepted (`while let` stops at the first `Err`, here
    // "nothing more pending") and each one is handed to
    // `watch_connection`.
    let inserted = event_loop.handle().insert_source(
        Generic::new(listener, Interest::READ, CMode::Level),
        |_, listener, state| {
            while let Ok((stream, _)) = listener.accept() {
                state.watch_connection(stream);
            }
            Ok(PostAction::Continue)
        },
    );
    if let Err(err) = inserted {
        tracing::warn!(%err, "command channel");
    } else {
        tracing::info!(path = %path.display(), "command channel");
    }
}

/// Client: sends a command to the running instance and returns the reply.
///
/// Runs in a separate process (`waystep msg …`), not in the compositor: it
/// may therefore block, with a 10 s read timeout. The socket is found
/// through `WAYSTEP_SOCKET`, otherwise derived from `WAYLAND_DISPLAY`.
/// Errors are returned as readable text; each `?` stops the function at the
/// first error.
pub fn send(command: &str) -> Result<String, String> {
    let path = std::env::var_os("WAYSTEP_SOCKET")
        .map(PathBuf::from)
        .or_else(|| {
            let display = std::env::var("WAYLAND_DISPLAY").ok()?;
            socket_path(&display)
        })
        .ok_or("WAYSTEP_SOCKET and WAYLAND_DISPLAY missing: is Waystep running?")?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("cannot connect to {}: {e}", path.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    // One line sent, one line read: that is the whole protocol.
    writeln!(stream, "{command}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    Ok(reply.trim_end().to_owned())
}

impl Waystep {
    /// New connection: watched without blocking the loop; the command is
    /// read as the loop wakes up, and the peer is dropped if it lingers.
    ///
    /// Two sources are registered: the stream reader (removed as soon as the
    /// command is served or on error) and a [`COMMAND_TIMEOUT`] timer that
    /// removes the former if the peer says nothing. Removing the source
    /// closes the stream, since the source owns it.
    fn watch_connection(&mut self, stream: UnixStream) {
        if stream.set_nonblocking(true).is_err() {
            return;
        }
        let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
        // Buffer specific to this connection, moved (`move`) into the
        // closure: it accumulates the chunks received from one wake-up to
        // the next.
        let mut buf = Vec::new();
        // Event subscription: `false` until the peer sends `events`. A
        // subscriber stays connected (no deadline, no removal after the
        // first command); `subscribed` is shared with the timer below,
        // which must then leave the connection alone.
        let mut subscriber = false;
        let mut sink_id: Option<u64> = None;
        let subscribed = Arc::new(AtomicBool::new(false));
        // A second handle for the timer closure: an `Arc` is cloned, both
        // then point to the same flag.
        let subscribed_for_timer = subscribed.clone();
        let inserted = self.loop_handle.insert_source(
            Generic::new(stream, Interest::READ, CMode::Level),
            move |_, stream, state| {
                // SAFETY: the stream is not closed here, only read.
                let stream = unsafe { stream.get_mut() };
                // Safeguard against a peer that trickles bytes in: once the
                // deadline has passed, give up even if it is still active.
                // An event subscriber is exempt: it stays connected.
                if !subscriber && std::time::Instant::now() > deadline {
                    return Ok(PostAction::Remove);
                }
                match read_available(stream, &mut buf) {
                    Ok(None) => Ok(PostAction::Continue),
                    // First line `events`, before any subscription: the
                    // peer becomes an event subscriber. A clone of the
                    // stream joins the registry (the source keeps the
                    // original); its id lets us remove it later.
                    Ok(Some(line)) if !subscriber && line.trim() == "events" => {
                        match stream.try_clone().ok().and_then(add_event_sink) {
                            Some(id) => {
                                sink_id = Some(id);
                                subscriber = true;
                                subscribed.store(true, Ordering::Relaxed);
                                let _ = writeln!(stream, "ok events");
                                // The current lock state at once: a new
                                // subscriber must not wait for a change.
                                if let Some(k) = state.seat.get_keyboard() {
                                    let _ =
                                        writeln!(stream, "event {}", locks_event(k.led_state()));
                                }
                                Ok(PostAction::Continue)
                            }
                            None => {
                                let _ = writeln!(stream, "error too many subscribers");
                                Ok(PostAction::Remove)
                            }
                        }
                    }
                    Ok(Some(line)) => {
                        // A subscriber that sends anything else (or just
                        // closes: empty line) is unsubscribed.
                        if subscriber || line.is_empty() {
                            if let Some(id) = sink_id {
                                remove_event_sink(id);
                            }
                            return Ok(PostAction::Remove);
                        }
                        state.serve(stream, &line);
                        crate::udev::wake(state);
                        Ok(PostAction::Remove)
                    }
                    Err(()) => {
                        if let Some(id) = sink_id {
                            remove_event_sink(id);
                        }
                        Ok(PostAction::Remove)
                    }
                }
            },
        );
        match inserted {
            // Silent peer: the source is removed at the deadline.
            // If it already was (command served), this removal has no
            // effect; a subscriber is spared (the flag was raised).
            Ok(token) => {
                let handle = self.loop_handle.clone();
                let _ = self.loop_handle.insert_source(
                    smithay::reexports::calloop::timer::Timer::from_duration(COMMAND_TIMEOUT),
                    move |_, _, _| {
                        if !subscribed_for_timer.load(Ordering::Relaxed) {
                            handle.remove(token);
                        }
                        smithay::reexports::calloop::timer::TimeoutAction::Drop
                    },
                );
            }
            Err(err) => tracing::warn!(%err, "command channel connection"),
        }
    }

    /// Runs a received command and writes the one-line reply.
    ///
    /// The command list is closed: a `match` on string literals, everything
    /// else falls into `other` and gets an error. A failure to write the
    /// reply (peer gone) is ignored.
    fn serve(&mut self, stream: &mut UnixStream, line: &str) {
        let reply = match line.trim() {
            "reload" => match self.reload_config() {
                Ok(()) => "ok configuration reloaded".to_owned(),
                Err(e) => format!("error {e}"),
            },
            "config-path" => match self.config_path() {
                Some(p) => format!("ok {}", p.display()),
                None => "error no configuration path".to_owned(),
            },
            // `env!` reads the package version at compile time.
            "version" => format!("ok {}", env!("CARGO_PKG_VERSION")),
            // `set-backdrop [N] path|off`: wallpaper of all the
            // workspaces (no N) or of workspace N (written from 1);
            // `off` withdraws it.
            cmd if cmd.starts_with("set-backdrop ") => {
                self.set_backdrop_ipc(&cmd["set-backdrop ".len()..])
            }
            // `toggle-lock caps`: the lock key is pressed and released as
            // if typed, so the keymap, the focused client and the lamps
            // all see an ordinary Caps Lock press.
            cmd if cmd.starts_with("toggle-lock ") => {
                match lock_key(cmd["toggle-lock ".len()..].trim()) {
                    Some(code) => {
                        self.press_lock_key(code);
                        "ok".to_owned()
                    }
                    None => "error unknown lock (num, caps, scroll)".to_owned(),
                }
            }
            // `dock-image FILE`: the dock tiles as a PNG file, one column
            // in dock order, written at the next frame (the dock-app
            // thumbnails of waystep-prefs). An absolute path
            // only: the compositor's working directory means nothing to
            // the caller.
            cmd if cmd.starts_with("dock-image ") => {
                let path = PathBuf::from(cmd["dock-image ".len()..].trim());
                if path.is_absolute() {
                    self.dock_images.push(path);
                    self.full_redraw = self.full_redraw.max(1);
                    "ok".to_owned()
                } else {
                    "error an absolute path is needed".to_owned()
                }
            }
            other => format!("error unknown command \"{other}\""),
        };
        let _ = writeln!(stream, "{reply}");
    }

    /// Presses and releases one key (evdev `code`) through the seat's
    /// keyboard, as a physical key would.
    fn press_lock_key(&mut self, code: u32) {
        use smithay::backend::input::KeyState;
        use smithay::input::keyboard::FilterResult;
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        // xkb keycodes are the evdev codes shifted by 8.
        let keycode = smithay::input::keyboard::Keycode::new(code + 8);
        let time = smithay::utils::Clock::<smithay::utils::Monotonic>::new()
            .now()
            .as_millis();
        for key_state in [KeyState::Pressed, KeyState::Released] {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            keyboard.input::<(), _>(self, keycode, key_state, serial, time, |_, _, _| {
                FilterResult::Forward
            });
        }
    }

    /// Configuration file in use (the one given with `--config`, otherwise
    /// the user file).
    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_file.clone().or_else(Config::user_path)
    }

    /// Switches theme on the spot: everything drawn with it is redrawn (dock,
    /// dock-apps, appicons, rows, frames of every window, including those on
    /// other workspaces, miniaturized or hidden).
    ///
    /// Principle: each element keeps a precomputed image (`cache`) of its
    /// look; clearing it (`None`, `clear()`) forces it to be recomputed with
    /// the new theme at the next render. Called by the configuration reload
    /// and from `menu.rs`.
    pub fn set_theme(&mut self, theme: waystep_render::Theme) {
        self.theme = theme;
        // Step 1: caches of the dock tiles and elements, of the window
        // switcher and of the tooltip balloon.
        for tile in &mut self.dock {
            tile.cache = None;
        }
        self.empty_tile = None;
        for m in &mut self.miniaturized {
            m.cache = None;
        }
        for a in &mut self.app_icons {
            a.cache = None;
        }
        // Persistent desktop icons draw the same tile as the appicons, on
        // the same cached pixmap: the new theme changes it too.
        for ws in &mut self.workspaces {
            for d in &mut ws.icons {
                d.cache = None;
            }
        }
        self.row_cache.clear();
        if let Some(s) = self.switcher.as_mut() {
            s.cache = None;
        }
        if let Some(b) = self.hover.balloon.as_mut() {
            b.cache = None;
        }
        // Step 2: frames of every window, wherever it is. The `chain`
        // iterators put the four lists end to end without copying them.
        let windows = self
            .space
            .elements()
            .chain(
                self.workspaces
                    .iter()
                    .flat_map(|ws| ws.windows.iter().map(|(w, _)| w)),
            )
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .chain(self.hidden.iter().map(|h| &h.window));
        for window in windows {
            let mut data = crate::shell::window_data(window).borrow_mut();
            data.title_cache.clear();
            data.resize_cache.clear();
        }
        // Step 3: menus and the desktop (a Window Maker theme may bring
        // its own background, `WorkspaceBack`), then wake up rendering.
        for m in &mut self.menus {
            m.cache = None;
        }
        self.invalidate_backdrops();
        crate::udev::wake(self);
    }

    /// Throws away the decoded wallpapers: the next render re-reads and
    /// re-scales them from the (possibly new) configuration. Called by the
    /// configuration reload and by the `set-backdrop` command.
    pub fn invalidate_backdrops(&mut self) {
        self.backdrops.clear();
    }

    /// `set-backdrop [N] path|off`: applies a wallpaper right away and
    /// keeps it in the configuration file.
    ///
    /// Without `N`, the image becomes the wallpaper of every workspace
    /// that has none of its own; with `N` (written from 1), only that
    /// workspace's. `off` instead of the path withdraws the entry of that
    /// scope. Same three steps as for the application attributes: the
    /// running configuration first (what the next frame shows), then the
    /// caches, then the file (a `ConfigEditor` edit that only touches the
    /// `backdrop` node concerned).
    fn set_backdrop_ipc(&mut self, rest: &str) -> String {
        // Parse `[N] path|off`. The optional number is the first token
        // when it parses as one; the rest of the line is the path, spaces
        // included (a wallpaper may well live in "Mes images").
        let rest = rest.trim();
        let (workspace, rest) = match rest.split_once(' ') {
            Some((before, after)) => match before.parse::<usize>() {
                Ok(n) if (1..=64).contains(&n) => (Some(n - 1), after.trim()),
                Ok(_) => return "error workspace number between 1 and 64".to_owned(),
                Err(_) => (None, rest),
            },
            None => (None, rest),
        };
        let remove = rest == "off";
        if rest.is_empty() {
            return "error image path expected".to_owned();
        }
        if !remove && !std::path::Path::new(rest).is_file() {
            return format!("error file not found {rest}");
        }
        // Running configuration: a second setting of the same scope
        // replaces the first (same rule as the parsing).
        self.config.backdrops.retain(|b| b.workspace != workspace);
        if !remove {
            self.config.backdrops.push(waystep_config::Backdrop {
                workspace,
                path: rest.to_owned(),
            });
        }
        // New image (or none): the caches no longer correspond.
        self.invalidate_backdrops();
        // Persistent configuration, best effort: a failure to write is
        // logged, the running setting stays (same as `store_attributes`).
        if let Some(path) = self.config_path() {
            let saved = waystep_config::ConfigEditor::open(&path).and_then(|mut e| {
                e.set_backdrop(workspace, if remove { None } else { Some(rest) })?;
                e.save()
            });
            if let Err(err) = saved {
                tracing::warn!(%err, "backdrop not kept in the configuration");
            }
        }
        "ok".to_owned()
    }

    /// Reads the configuration again and applies what can be applied without
    /// a restart. On error, the old configuration is kept.
    ///
    /// Called by the `reload` command. Only reading the file and setting up
    /// the keyboard can fail, and both happen before any other change. What
    /// requires a restart (new dock-apps, for example) takes effect at the
    /// next session.
    pub fn reload_config(&mut self) -> Result<(), String> {
        // Step 1: reading. Missing file → default configuration; invalid
        // file → error returned to the client, nothing is changed.
        let config = match self.config_path() {
            Some(p) if p.exists() => Config::load_from(&p),
            _ => Ok(Config::default()),
        }
        .map_err(|e| e.to_string())?;

        // Keyboard: layout and repeat.
        // Only if the section changed, so as not to reset the keyboard state
        // (lock keys) on every reload.
        if config.keyboard != self.config.keyboard {
            if let Some(keyboard) = self.seat.get_keyboard() {
                let kb = &config.keyboard;
                let xkb = XkbConfig {
                    rules: "",
                    model: "",
                    layout: &kb.layout,
                    variant: &kb.variant,
                    options: kb.options.clone(),
                };
                keyboard
                    .set_xkb_config(self, xkb)
                    .map_err(|e| format!("keyboard layout refused: {e:?}"))?;
                keyboard.change_repeat_info(kb.repeat_rate, kb.repeat_delay);
            }
        }
        // Keyboard shortcuts recompiled from the new configuration.
        self.binds = crate::binds::compile(&config.binds);

        // Dock: launchers from state.kdl (which takes precedence), otherwise
        // from the configuration; dock-apps added there start now, removed
        // ones stop (`sync_dockapps`). A state.kdl that cannot be read (a
        // hand edit gone wrong) leaves the dock as it is, with a warning:
        // falling back to the configuration's dock would stop the running
        // dock-apps for a typo.
        let state = match self.state_path.as_deref().map(waystep_config::State::load) {
            None => Some(waystep_config::State::default()),
            Some(Ok(state)) => Some(state),
            Some(Err(err)) => {
                tracing::warn!(%err, "unreadable state.kdl: dock left as it is");
                None
            }
        };
        if let Some(state) = state {
            let launchers = state.launchers(&config).to_vec();
            if launchers != self.launchers() {
                self.dock = Waystep::build_dock(&launchers);
            }
            self.sync_dockapps(state.dockapps(&config).to_vec());
        }
        // New icon theme: new icon lookup and tiles to redraw.
        if config.icon_theme != self.config.icon_theme {
            self.icons = waystep_render::icon::IconFinder::new(config.icon_theme.as_deref());
            self.menu_icons.clear();
            for tile in &mut self.dock {
                tile.cache = None;
            }
        }
        // Wallpapers: whatever changed in the file, re-decode them at the
        // next render (cheap check, saving the diff logic).
        if config.backdrops != self.config.backdrops {
            self.invalidate_backdrops();
        }

        // Workspaces: names and count.
        self.apply_workspace_names(&config.workspaces);

        // Configured screens.
        // For each present output that has an `output "<name>"` block: mode
        // (only if the resolution changes; the default refresh rate is the
        // current one), rotation, scale, position.
        let outputs: Vec<_> = self.space.outputs().cloned().collect();
        for output in outputs {
            let Some(conf) = config.output(&output.name()).cloned() else {
                continue;
            };
            if let Some(m) = conf.mode {
                let refresh = output.current_mode().map_or(60_000, |c| c.refresh);
                let mode = smithay::output::Mode {
                    size: (m.width, m.height).into(),
                    refresh: if m.refresh_mhz > 0 {
                        m.refresh_mhz
                    } else {
                        refresh
                    },
                };
                let same_size = output.current_mode().is_some_and(|c| c.size == mode.size);
                if !same_size && !self.set_output_mode(&output, mode, false) {
                    tracing::warn!(output = output.name(), ?m, "configured mode refused");
                }
            }
            if let Some(t) = conf.transform {
                crate::outputs::set_user_transform(&output, crate::outputs::from_config(t));
            }
            if let Some(s) = conf.scale {
                output.change_current_state(None, None, Some(Scale::Fractional(s)), None);
            }
            if let Some((x, y)) = conf.position {
                output.change_current_state(None, None, None, Some((x, y).into()));
                self.space.map_output(&output, (x, y));
            }
        }

        // Theme: the built-in one, dressed with the Window Maker layer
        // (`wm-theme`) when the configuration sets one. Recomputed when
        // either changes: changing the built-in theme while a WM layer is
        // loaded must NOT drop it (it is a layer over the built-in
        // theme), and adding or removing `wm-theme` applies at once.
        if config.theme != self.config.theme || config.wm_theme != self.config.wm_theme {
            let name = config.theme.clone();
            let wm = config.wm_theme.clone();
            self.set_theme(crate::state::theme_from_config(&name, wm.as_deref()));
        }

        // Final step: the new configuration replaces the old one, the
        // language is applied, open menus are closed (their content may have
        // changed), two full frames are requested from the nested backend
        // and the display tools are notified.
        let language_changed = config.language != self.config.language;
        self.config = config;
        crate::i18n::apply(&self.config);
        if language_changed {
            // Drawn texts (Clip, menus) must be redone in the new language.
            for tile in &mut self.dock {
                tile.cache = None;
            }
        }
        self.close_menus();
        self.full_redraw = self.full_redraw.max(2);
        self.output_management_refresh();
        tracing::info!("configuration reloaded");
        Ok(())
    }

    /// Renames the workspaces; adds or removes some (the windows of a removed
    /// workspace move to the last remaining one).
    ///
    /// An empty list is equivalent to a single workspace named "1". If the
    /// current workspace disappears, we first switch to the last remaining
    /// one; the moved windows are then shown directly (they join the visible
    /// space) instead of being stored away.
    pub(crate) fn apply_workspace_names(&mut self, names: &[String]) {
        let names: Vec<String> = if names.is_empty() {
            vec!["1".into()]
        } else {
            names.to_vec()
        };
        // Step 1: add the missing workspaces (named in step 3).
        while self.workspaces.len() < names.len() {
            self.workspaces.push(Workspace::new(String::new()));
        }
        // Step 2: remove the extra workspaces. `drain(a..)` removes and
        // returns the elements from index `a` onwards.
        if self.workspaces.len() > names.len() {
            let last = names.len() - 1;
            if self.current_workspace > last {
                self.switch_workspace(last);
            }
            let removed: Vec<Workspace> = self.workspaces.drain(names.len()..).collect();
            for mut ws in removed {
                // Its desktop icons are kept on the last remaining
                // workspace (persistent launchers are never lost).
                self.workspaces[last].icons.append(&mut ws.icons);
                if last == self.current_workspace {
                    for (w, loc) in ws.windows {
                        self.space.map_element(w, loc, false);
                    }
                } else {
                    self.workspaces[last].windows.extend(ws.windows);
                }
            }
            let top = self.space.elements().next_back().cloned();
            if self.focused_window().is_none() {
                self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
            }
        }
        // Step 3: names. `zip` walks both lists in parallel; the names are
        // moved (not copied) into the workspaces.
        for (ws, name) in self.workspaces.iter_mut().zip(names) {
            ws.name = name;
        }
        // The Clip shows the workspace name: its tile must be redrawn.
        for tile in &mut self.dock {
            if tile.clip {
                tile.cache = None;
            }
        }
    }
}

/// Time given to a peer to send its command.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum size of a command.
const COMMAND_MAX: usize = 4096;

/// Appends to `buf` whatever can be read without waiting. Returns the
/// command as soon as a line is complete (or the connection is closed),
/// `Err` if the peer must be dropped (error, too long).
///
/// Three outcomes: `Ok(None)` = incomplete line, call again at the next
/// wake-up; `Ok(Some(line))` = command ready (without the `\n`, and without
/// what follows); `Err(())` = give up (read error, more than
/// [`COMMAND_MAX`] bytes, or text that is not UTF-8).
fn read_available(stream: &mut UnixStream, buf: &mut Vec<u8>) -> Result<Option<String>, ()> {
    use std::io::Read;
    let mut chunk = [0u8; 512];
    // Read in 512-byte chunks until the socket has nothing left
    // (`WouldBlock`), a line end arrives or the peer closes (`Ok(0)`).
    // `Interrupted` (signal received): simply try again.
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > COMMAND_MAX {
                    return Err(());
                }
                if buf.contains(&b'\n') {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(()),
        }
    }
    // Command = everything up to the first `\n` (or the whole buffer if the
    // peer closed without a line end), converted to UTF-8 text.
    let end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
    String::from_utf8(buf[..end].to_vec())
        .map(Some)
        .map_err(|_| ())
}

/// Tests of the command reader, on a pair of connected sockets
/// (`UnixStream::pair`), without a compositor.
#[cfg(test)]
mod tests {
    use super::*;

    /// Ensures that a command received in two chunks is reassembled, that
    /// what follows the line end is ignored, and that a command that is too
    /// long makes the connection be dropped.
    #[test]
    fn partial_then_complete_command() {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        b.set_nonblocking(true).unwrap();
        let mut buf = Vec::new();
        a.write_all(b"rel").unwrap();
        assert_eq!(read_available(&mut b, &mut buf), Ok(None));
        a.write_all(b"oad\nreste").unwrap();
        assert_eq!(read_available(&mut b, &mut buf), Ok(Some("reload".into())));
        let mut buf = Vec::new();
        a.write_all(&vec![b'x'; COMMAND_MAX + 1]).unwrap();
        assert_eq!(read_available(&mut b, &mut buf), Err(()));
    }
}
