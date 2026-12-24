// SPDX-License-Identifier: GPL-3.0-or-later
//! Wayland test client for Waystep. It opens a window or a layer-shell
//! surface filled with a solid color and writes every event it receives to
//! standard output, one line per event, for end-to-end tests.
//!
//! ```text
//! waystep-testclient window [--title T] [--app-id ID] [--color RRGGBB] [--size WxH]
//!                           [--maximize] [--fullscreen] [--popup]
//! waystep-testclient layer  [--layer background|bottom|top|overlay]
//!                           [--anchor top,bottom,left,right] [--size WxH]
//!                           [--exclusive N] [--keyboard none|exclusive|ondemand]
//!                           [--color RRGGBB]
//! waystep-testclient lock   [--color RRGGBB]
//! ```
//!
//! `lock` locks the session (ext-session-lock) with a solid surface on the
//! first output; the `u` key unlocks and exits.
//!
//! `--popup`: a left click in the window opens a 120×80 menu (popup with a
//! grab) at the clicked point; a click inside the menu writes `popup-click`.
//!
//! ## Place in the project
//!
//! This program is not shipped. The scripts `scripts/features.sh` and
//! `scripts/smoke.sh` launch it (the `client` function of `scripts/lib.sh`)
//! against a nested Waystep, then read its log: each line
//! (`configure 300 200 maximized=false …`, `keyboard-enter main`,
//! `popup-done`, etc.) is evidence of what the compositor sent. The
//! `globals` and `sandbox` subcommands live in `sandbox.rs`.
//!
//! ## How a Wayland client is built
//!
//! Wayland is a protocol between a **compositor** (the server: it draws the
//! screen and receives keyboard and mouse input) and **clients** (the
//! applications). They talk over a Unix socket whose name is in
//! `WAYLAND_DISPLAY`. Everything is an **object**: the client creates
//! objects (surface, window, buffer…) by sending **requests**, and the
//! compositor answers with **events** addressed to those objects.
//!
//! The sequence, which `main` follows in order:
//!
//! 1. **Connection** (`Connection::connect_to_env`) to the socket.
//! 2. **Registry** (`registry_queue_init`): the compositor advertises its
//!    **globals**, i.e. the interfaces it offers (`wl_compositor`,
//!    `wl_shm`, `xdg_wm_base`, `zwlr_layer_shell_v1`…). The client **binds**
//!    the ones it needs; a missing global means the compositor does not
//!    support that protocol.
//! 3. **Surface** (`wl_surface`): a rectangle of pixels with no role. It is
//!    then given a **role**: window (`xdg_toplevel`, xdg-shell protocol),
//!    desktop surface (layer-shell: panel, wallpaper, launcher) or lock
//!    surface (ext-session-lock).
//! 4. **Configure / commit**: after the first `commit` (which applies the
//!    pending state), the compositor sends a `configure` that dictates the
//!    size and the states (maximized, activated…). The client answers by
//!    drawing a **buffer** at that size, attaching it to the surface and
//!    committing again. Nothing is shown before this cycle completes.
//! 5. **Shared buffers** (`wl_shm`): the client writes its pixels into
//!    memory shared with the compositor (`SlotPool`), with no copy.
//! 6. **Seat** (`wl_seat`): the group of input devices of one user. It
//!    advertises its **capabilities** (keyboard, pointer); the client then
//!    creates a `wl_keyboard` and a `wl_pointer` to receive their events.
//!    Every input event carries a **serial**, a number the client must send
//!    back to prove that a request (opening a menu with a grab, for
//!    example) really answers a recent user action.
//! 7. **Event loop**: read the socket, dispatch each event to the object it
//!    targets, and start over.
//!
//! The `wayland-client` crate provides the raw objects (**proxies**, such as
//! `WlSurface`) and the `Dispatch` trait: for each object type, the client
//! must say what to do with its events. `smithay-client-toolkit` (SCTK)
//! adds ready-made helpers on top (window, popup, layer, lock, seat,
//! outputs, shared memory): it implements `Dispatch` for us and calls
//! higher-level methods, grouped into `…Handler` traits
//! (`WindowHandler::configure`, `KeyboardHandler::press_key`…).
//! The program keeps all its state in a single `App` struct and implements
//! these traits for it (end of the file). SCTK also answers the
//! `configure` by itself (`ack_configure`) before calling our methods.
//!
//! The event loop is **calloop**'s: a loop that watches sources (here the
//! Wayland socket, through `WaylandSource`) and runs their handler when they
//! are ready, with a maximum timeout so it regains control regularly.
//!
//! ## Rust notions met here
//!
//! `use` and module paths, `#[derive]`, `Option`/`Result` and `?`,
//! `match` and patterns (`if let`, `let … else`), a closure that captures a
//! variable by mutable borrow, enums carrying data, traits implemented for
//! `App` (`impl Trait for App`), `&`/`&mut` borrows, iterator chains,
//! macros (`format!`, `writeln!`, `matches!` and SCTK's delegation macros).

// `use` imports names from other modules or crates so they can be written
// without their full path; braces group several names sharing a path.
// `std::io::Write` is a trait: its methods (including `flush`, and the one
// `writeln!` uses) can only be called if the trait is imported.
use std::{io::Write, time::Duration};

// SCTK's building blocks: one "state" per bound global (`CompositorState`,
// `SeatState`, `OutputState`, `Shm`…) and the matching `…Handler` trait,
// which `App` implements below to receive events.
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{calloop::EventLoop, calloop_wayland_source::WaylandSource},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
        SessionLockSurfaceConfigure,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgPositioner, XdgShell, XdgSurface,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
// The raw Wayland objects (proxies generated from the protocol XML files):
// `wl_surface::WlSurface`, `wl_seat::WlSeat`, etc.
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

/// Writes one event line and flushes it immediately (the test reads live).
///
/// `&str` is a borrowed string: the function reads the text without taking
/// ownership of it. `lock()` reserves standard output for the duration of
/// the write. `let _ =` deliberately ignores the returned `Result`: a write
/// failure (log closed) must not stop the client. The `flush` is essential:
/// the scripts wait for the line to appear in the file while the client is
/// still running.
fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// Command-line options, once parsed.
///
/// `#[derive(Debug)]` is an attribute asking the compiler to write the
/// implementation of the `Debug` trait (`{:?}` formatting) itself. The
/// `Option<…>` fields are `None` when the option was not given: a default
/// is then applied when the surface is created.
#[derive(Debug)]
struct Args {
    /// `layer` subcommand: layer-shell surface instead of a window.
    layer_mode: bool,
    /// `lock` subcommand: session lock.
    lock_mode: bool,
    title: String,
    /// Application identifier announced to the compositor (`--app-id`).
    app_id: String,
    /// Fill color, 0xRRGGBB.
    color: u32,
    /// Requested size (width, height); the compositor may impose another one.
    size: (u32, u32),
    maximize: bool,
    fullscreen: bool,
    /// Open a menu (popup) on left click.
    popup: bool,
    layer: Option<Layer>,
    /// Edges the layer-shell surface is anchored to (a set of bits).
    anchor: Anchor,
    /// Exclusive zone: a margin that windows must not cover.
    exclusive: i32,
    keyboard: Option<KeyboardInteractivity>,
}

/// Parses `std::env::args()`: subcommand, then `--name value` options.
///
/// Returns `Result<Args, String>`: `Ok(args)` on success, `Err(message)`
/// otherwise; `main` prints the message and exits with code 2. The `?`
/// operator placed after an expression producing a `Result` returns the
/// error to the caller immediately, which avoids nesting the checks.
fn parse_args() -> Result<Args, String> {
    // Step 1: default values. `skip(1)` skips the program name; `it` is an
    // iterator that will be consumed one argument at a time.
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        title: "waystep-testclient".into(),
        app_id: "waystep-testclient".into(),
        color: 0x3a7d44,
        size: (300, 200),
        layer_mode: false,
        lock_mode: false,
        maximize: false,
        fullscreen: false,
        popup: false,
        layer: None,
        anchor: Anchor::empty(),
        exclusive: 0,
        keyboard: None,
    };
    // Step 2: the subcommand. `match` compares the value against each
    // pattern in order; `_` catches everything else. `as_deref()` turns an
    // `Option<String>` into an `Option<&str>` to compare it with literals.
    match it.next().as_deref() {
        Some("window") => {}
        Some("layer") => a.layer_mode = true,
        Some("lock") => a.lock_mode = true,
        _ => return Err("usage: waystep-testclient window|layer|lock [options]".into()),
    }
    // Step 3: the options. `while let` loops as long as the pattern
    // `Some(opt)` matches, that is, as long as arguments remain.
    while let Some(opt) = it.next() {
        // Closure (anonymous function `|| …`) that reads the next argument as
        // the option's value. It captures `it` by mutable borrow (it advances
        // the iterator), hence the `let mut`. `ok_or` turns a `None` (missing
        // value) into an explicit error.
        let mut value = || it.next().ok_or(format!("{opt} expects a value"));
        match opt.as_str() {
            "--title" => a.title = value()?,
            "--app-id" => a.app_id = value()?,
            "--color" => a.color = u32::from_str_radix(&value()?, 16).map_err(|e| e.to_string())?,
            "--size" => {
                let v = value()?;
                let (w, h) = v.split_once('x').ok_or("--size LxH")?;
                a.size = (
                    w.parse().map_err(|_| "--size LxH")?,
                    h.parse().map_err(|_| "--size LxH")?,
                );
            }
            "--maximize" => a.maximize = true,
            "--fullscreen" => a.fullscreen = true,
            "--popup" => a.popup = true,
            "--layer" => {
                a.layer = Some(match value()?.as_str() {
                    "background" => Layer::Background,
                    "bottom" => Layer::Bottom,
                    "top" => Layer::Top,
                    "overlay" => Layer::Overlay,
                    other => return Err(format!("unknown layer: {other}")),
                })
            }
            // Edges accumulate: `|=` adds each bit to the set.
            "--anchor" => {
                for side in value()?.split(',') {
                    a.anchor |= match side {
                        "top" => Anchor::TOP,
                        "bottom" => Anchor::BOTTOM,
                        "left" => Anchor::LEFT,
                        "right" => Anchor::RIGHT,
                        other => return Err(format!("unknown edge: {other}")),
                    };
                }
            }
            "--exclusive" => a.exclusive = value()?.parse().map_err(|_| "--exclusive N")?,
            "--keyboard" => {
                a.keyboard = Some(match value()?.as_str() {
                    "none" => KeyboardInteractivity::None,
                    "exclusive" => KeyboardInteractivity::Exclusive,
                    "ondemand" => KeyboardInteractivity::OnDemand,
                    other => return Err(format!("unknown keyboard mode: {other}")),
                })
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(a)
}

/// The client's main surface, depending on the subcommand.
///
/// A Rust `enum` is a sum type: a value is exactly one of the variants, and
/// each variant carries its own data. The compiler then forces every
/// `match` to handle all the variants.
enum Main {
    /// Ordinary window (`xdg_toplevel` role).
    Window(Window),
    /// Layer-shell surface (panel, wallpaper, launcher).
    Layer(LayerSurface),
    /// Session lock. The lock surface only exists after the `locked` event:
    /// hence the `Option`, `None` until then.
    Lock {
        lock: SessionLock,
        surface: wl_surface::WlSurface,
        lock_surface: Option<SessionLockSurface>,
    },
}

impl Main {
    /// The underlying `wl_surface`, used to tell which surface a keyboard or
    /// pointer event is addressed to (main surface or popup).
    ///
    /// `&self` borrows the value for reading; the returned reference lives
    /// as long as that borrow. `..` in a pattern ignores the other fields.
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Main::Window(w) => w.wl_surface(),
            Main::Layer(l) => l.wl_surface(),
            Main::Lock { surface, .. } => surface,
        }
    }
}

/// The whole client state. SCTK passes `&mut App` to every `…Handler`
/// method, which gives write access to the state without a global variable.
struct App {
    /// Tracks the globals advertised by the compositor (registry).
    registry: RegistryState,
    /// Seats and their capabilities (keyboard, pointer).
    seat: SeatState,
    /// Advertised outputs (screens); the lock uses the first one.
    outputs: OutputState,
    /// The `wl_shm` global (shared memory).
    shm: Shm,
    /// Shared-memory pool from which pixel buffers are carved.
    pool: SlotPool,
    /// The `wl_compositor` global, which creates surfaces.
    compositor: CompositorState,
    /// xdg-shell, for windows and popups; absent in `lock` mode, and in
    /// `layer` mode if the compositor does not offer it.
    xdg: Option<XdgShell>,
    main: Main,
    /// Current size of the main surface.
    size: (u32, u32),
    color: u32,
    /// A first `configure` has been received.
    configured: bool,
    /// `--popup` option: a left click opens a menu.
    want_popup: bool,
    /// The open menu and its size, if any.
    popup: Option<(Popup, (u32, u32))>,
    /// The seat, needed for the popup grab.
    wl_seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Exit request: the loop in `main` stops on its next iteration.
    exit: bool,
}

impl App {
    /// Fills `surface` with a solid color at size `(w, h)` and commits it.
    ///
    /// This is the client's answer to every `configure`: reserve a buffer in
    /// shared memory, write the pixels into it, report the changed area
    /// (`damage_buffer`), attach the buffer and apply (`commit`). The
    /// compositor only shows the surface after this commit. `&mut self` is
    /// needed because the `pool` is modified.
    fn paint(&mut self, surface: &wl_surface::WlSurface, (w, h): (u32, u32), color: u32) {
        // A zero size (the compositor lets the client choose) would give an
        // empty buffer, which is rejected: keep at least 1×1.
        let (w, h) = (w.max(1), h.max(1));
        // `let … else`: if the `Ok(…)` pattern does not match, the `else`
        // block runs, and it must leave the function. The ARGB8888 format
        // takes 4 bytes per pixel, hence the row stride `w * 4`.
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            emit("error buffer");
            return;
        };
        // Opaque pixel (alpha 0xff) in little-endian, the byte order `wl_shm`
        // expects; copied into every 4-byte group of the buffer.
        let px = (0xff00_0000 | color).to_le_bytes();
        for chunk in canvas.chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
        surface.damage_buffer(0, 0, w as i32, h as i32);
        if buffer.attach_to(surface).is_ok() {
            surface.commit();
        }
    }

    /// Opens a 120×80 menu (xdg popup) at the clicked point `at`, with a grab.
    ///
    /// A popup is a surface attached to a parent and placed by a
    /// **positioner** (anchor rectangle, anchor corner, direction). The
    /// **grab** asks the compositor to route keyboard and pointer to the
    /// menu and to close it (`popup_done`) on a click elsewhere; it requires
    /// the `serial` of the click that triggered the opening. This is the
    /// behavior tested by the "Menus" sections of `features.sh`.
    fn open_popup(&mut self, qh: &QueueHandle<Self>, at: (f64, f64), serial: u32) {
        // Without xdg-shell or a seat, no menu is possible: give up.
        let (Some(xdg), Some(seat)) = (&self.xdg, &self.wl_seat) else {
            return;
        };
        // Positioner: anchored on a 1×1 rectangle at the clicked point, the
        // menu extends down and to the right.
        let Ok(positioner) = XdgPositioner::new(xdg) else {
            return;
        };
        let size = (120, 80);
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(at.0 as i32, at.1 as i32, 1, 1);
        positioner.set_anchor(
            smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::Anchor::TopLeft,
        );
        positioner.set_gravity(
            smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::Gravity::BottomRight,
        );
        // The grab must come before the popup's first commit (SCTK's
        // Popup::new commits right away, so the surface is built by hand).
        let surface = self.compositor.create_surface(qh);
        // Parent: the window, or the layer-shell surface (attached below).
        let parent = match &self.main {
            Main::Window(window) => Some(window.xdg_surface()),
            Main::Layer(_) | Main::Lock { .. } => None,
        };
        let Ok(popup) = Popup::from_surface(parent, &positioner, qh, surface, xdg) else {
            emit("error popup");
            return;
        };
        // A layer-shell surface is not an xdg surface: the layer-shell
        // protocol has its own request to adopt the popup.
        if let Main::Layer(layer) = &self.main {
            layer.get_popup(popup.xdg_popup());
        }
        // Grab, then first commit; the compositor will answer with a
        // `configure` (see `PopupHandler::configure`) that makes it draw.
        popup.xdg_popup().grab(seat, serial);
        popup.wl_surface().commit();
        self.popup = Some((popup, size));
        emit("popup-opened");
    }
}

/// `globals` and `sandbox` subcommands (file `sandbox.rs`). `mod` declares a
/// child module; its items marked `pub` are visible here.
mod sandbox;

/// Entry point: connection, choice of the surface role, then the event loop
/// until close, an error or a protocol error.
fn main() {
    // Step 1: diagnostic subcommands, with no window (see sandbox.rs).
    match std::env::args().nth(1).as_deref() {
        Some("globals") => return sandbox::print_globals(),
        Some("sandbox") => return sandbox::run_sandboxed(),
        _ => {}
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // Step 2: connect to the compositor (socket `WAYLAND_DISPLAY`) and read
    // the registry. `registry_queue_init` does a full roundtrip: when it
    // returns, `globals` holds every advertised global. The event queue
    // `queue` will receive what follows; `qh` (its "handle") is passed to
    // every object creation to say which queue its events will arrive in.
    // `expect` stops the program with this message if the `Result` is an
    // error: acceptable for a test tool.
    let conn = Connection::connect_to_env().expect("Wayland connection");
    let (globals, queue) = registry_queue_init(&conn).expect("registry");
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let surface = compositor.create_surface(&qh);

    // Step 3: give the surface a role. An `if` is an expression in Rust:
    // each branch produces the pair (main surface, optional xdg-shell). A
    // missing global (`error no-…`, exit code 3) lets the script tell
    // "not supported" apart from a crash.
    let (main, xdg) = if args.lock_mode {
        // Lock: the request is sent right away; the lock surface will be
        // created when `locked` arrives.
        let state = SessionLockState::new(&globals, &qh);
        let Ok(lock) = state.lock(&qh) else {
            emit("error no-session-lock");
            std::process::exit(3);
        };
        (
            Main::Lock {
                lock,
                surface,
                lock_surface: None,
            },
            None,
        )
    } else if args.layer_mode {
        // Layer-shell: layer, anchor edges, size (0 = "stretch between the
        // anchored edges"), exclusive zone and keyboard access, then a first
        // commit without a buffer to get the `configure`.
        let Ok(layer_shell) = LayerShell::bind(&globals, &qh) else {
            emit("error no-layer-shell");
            std::process::exit(3);
        };
        let layer = layer_shell.create_layer_surface(
            &qh,
            surface,
            args.layer.unwrap_or(Layer::Top),
            Some(args.title.clone()),
            None,
        );
        layer.set_anchor(args.anchor);
        layer.set_size(args.size.0, args.size.1);
        layer.set_exclusive_zone(args.exclusive);
        layer.set_keyboard_interactivity(args.keyboard.unwrap_or(KeyboardInteractivity::None));
        layer.commit();
        // xdg-shell is still useful for a panel's menus (`--popup`).
        let xdg = XdgShell::bind(&globals, &qh).ok();
        (Main::Layer(layer), xdg)
    } else {
        // Window: title, app_id (application identifier, which Waystep uses
        // for appicons and the dock), server-side decorations requested,
        // initial states, then a first commit without a buffer.
        let xdg = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
        let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
        window.set_title(args.title.clone());
        window.set_app_id(args.app_id.clone());
        if args.maximize {
            window.set_maximized();
        }
        if args.fullscreen {
            window.set_fullscreen(None);
        }
        window.commit();
        (Main::Window(window), Some(xdg))
    };

    // Step 4: the full state. The `…State::new` calls bind the seat and
    // output globals and start tracking their announcements. `shm` is moved
    // into `App` after being used to create the pool: in Rust a value has
    // a single owner, and the field order in the literal makes this work.
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        pool: SlotPool::new(256 * 256 * 4, &shm).expect("pool"),
        shm,
        compositor,
        xdg,
        main,
        size: args.size,
        color: args.color,
        configured: false,
        want_popup: args.popup,
        popup: None,
        wl_seat: None,
        keyboard: None,
        pointer: None,
        exit: false,
    };
    // Step 5: calloop loop. `WaylandSource` plugs the connection into the
    // loop: when the socket is readable, events are read and dispatched to
    // `App`'s `…Handler` methods. `conn` is moved into the source; a copy is
    // kept (cloning a connection shares the same underlying connection) to
    // query protocol errors.
    let mut event_loop: EventLoop<App> = EventLoop::try_new().expect("event loop");
    let watch = conn.clone();
    WaylandSource::new(conn, queue)
        .insert(event_loop.handle())
        .expect("source Wayland");
    // Each iteration waits at most 100 ms. A protocol error (the compositor
    // killed the connection, for example through "Kill application") is
    // written to the log, where `features.sh` expects it in the form
    // `protocol-error`.
    while !app.exit {
        if let Err(err) = event_loop.dispatch(Duration::from_millis(100), &mut app) {
            emit(&format!("error {err}"));
            break;
        }
        if let Some(err) = watch.protocol_error() {
            emit(&format!(
                "protocol-error {} {}",
                err.object_interface, err.message
            ));
            break;
        }
    }
    emit("exit");
}

/// Events of the xdg window (`xdg_toplevel`).
///
/// `impl WindowHandler for App`: `App` implements the trait (the interface)
/// that SCTK calls for a window. A trait declares methods; the type that
/// implements it provides their bodies. `_` parameters are received but
/// unused.
impl WindowHandler for App {
    /// The compositor asks the window to close (close button,
    /// `wlrctl … close`). We obey and exit.
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        emit("close");
        self.exit = true;
    }

    /// The compositor dictates size and states. We log a line
    /// `configure W H maximized=… fullscreen=… activated=… ssd=… tiled=…`
    /// (preceded by `bounds W H` when the compositor sends bounds), then
    /// redraw at the new size.
    ///
    /// `new_size` is `(None, None)` when the compositor lets the client
    /// choose: the current size is then kept. `tiled` sums up the tiled
    /// edges (snapped to screen edges) as 4 letters L, R, T, B or `-`.
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        c: WindowConfigure,
        _: u32,
    ) {
        if let (Some(w), Some(h)) = c.new_size {
            self.size = (w.get(), h.get());
        }
        // Largest size the compositor advises (`configure_bounds`), on its
        // own line so as not to change the `configure` line. The client does
        // not follow it: the scripts check what the compositor does with a
        // window that ignores it.
        if let Some((w, h)) = c.suggested_bounds {
            emit(&format!("bounds {w} {h}"));
        }
        // Iterator chain: for each (flag, letter) pair, `map` yields the
        // letter or `-`, and `collect` assembles the result into a `String`.
        // `|(f, l)| …` is a closure that destructures the pair; `*`
        // dereferences the values borrowed by `iter()`.
        use smithay_client_toolkit::reexports::csd_frame::WindowState as S;
        let tiled: String = [
            (S::TILED_LEFT, 'L'),
            (S::TILED_RIGHT, 'R'),
            (S::TILED_TOP, 'T'),
            (S::TILED_BOTTOM, 'B'),
        ]
        .iter()
        .map(|(f, l)| if c.state.contains(*f) { *l } else { '-' })
        .collect();
        // `ssd` (server-side decorations): true if Waystep draws the title
        // bar itself. `matches!` tests a pattern and returns a boolean.
        emit(&format!(
            "configure {} {} maximized={} fullscreen={} activated={} ssd={} tiled={}",
            self.size.0,
            self.size.1,
            c.is_maximized(),
            c.is_fullscreen(),
            c.is_activated(),
            matches!(
                c.decoration_mode,
                smithay_client_toolkit::shell::xdg::window::DecorationMode::Server
            ),
            tiled
        ));
        self.configured = true;
        // `paint` borrows `self` mutably: clone the surface first (a Wayland
        // proxy is cheap to clone, it is a reference to the same object) so
        // as not to hold a borrow of `window` at the same time.
        let surface = window.wl_surface().clone();
        self.paint(&surface, self.size, self.color);
    }
}

/// Events of the menu (xdg popup) opened by `open_popup`.
impl PopupHandler for App {
    /// Position and size of the menu, chosen by the compositor from the
    /// positioner; the menu is painted red (0xd04040), a color the scripts
    /// look for in screenshots.
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        c: PopupConfigure,
    ) {
        emit(&format!(
            "popup-configure {} {} {} {}",
            c.position.0, c.position.1, c.width, c.height
        ));
        let surface = popup.wl_surface().clone();
        self.paint(&surface, (c.width as u32, c.height as u32), 0xd04040);
    }

    /// The compositor closed the menu (click elsewhere: end of the grab).
    /// We drop it, which destroys the object and allows opening a new one.
    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        emit("popup-done");
        self.popup = None;
    }
}

/// Events of the layer-shell surface.
impl LayerShellHandler for App {
    /// The compositor removed the surface (output gone, for example).
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        emit("layer-closed");
        self.exit = true;
    }

    /// Imposed size. A dimension of 0 means "client's choice": the one
    /// requested with `--size` is then kept. For a surface anchored to two
    /// opposite edges, the compositor gives the stretched dimension
    /// (`layer-configure 1280 30` for a top panel).
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let w = if c.new_size.0 == 0 {
            self.size.0
        } else {
            c.new_size.0
        };
        let h = if c.new_size.1 == 0 {
            self.size.1
        } else {
            c.new_size.1
        };
        self.size = (w, h);
        emit(&format!("layer-configure {w} {h}"));
        self.configured = true;
        let surface = layer.wl_surface().clone();
        self.paint(&surface, self.size, self.color);
    }
}

/// Events of the session lock (ext-session-lock).
///
/// The protocol flow: the client requests the lock; the compositor hides
/// everything and answers `locked`; the client then creates one lock
/// surface per output (here, only the first one); the compositor configures
/// it to the screen size. `unlock` (the `u` key) gives control back.
impl SessionLockHandler for App {
    /// Lock granted: create the lock surface on the first known output.
    fn locked(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: SessionLock) {
        emit("locked");
        let Some(output) = self.outputs.outputs().next() else {
            emit("error no-output");
            return;
        };
        // `&mut self.main`: mutable borrow of the variant to fill its
        // `lock_surface` field; `*lock_surface = …` writes through the
        // reference.
        if let Main::Lock {
            lock,
            surface,
            lock_surface,
        } = &mut self.main
        {
            *lock_surface = Some(lock.create_lock_surface(surface.clone(), &output, qh));
        }
    }

    /// The lock was refused or ended on the compositor side.
    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        emit("lock-finished");
        self.exit = true;
    }

    /// Size of the lock surface (that of the output), then draw.
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        c: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        emit(&format!("lock-configure {} {}", c.new_size.0, c.new_size.1));
        self.size = c.new_size;
        let wl = surface.wl_surface().clone();
        self.paint(&wl, self.size, self.color);
    }
}

/// Surface-specific events (scale, rotation, frame callback, entering and
/// leaving a screen). The trait requires them, but a solid-color client
/// does not need them: empty bodies.
impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

/// Outputs (screens). SCTK keeps the list up to date in `OutputState`; we
/// add nothing, but `output_state` must give it access to that field.
impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

/// Seat: we remember the `wl_seat` (for the menu grab) and create the
/// keyboard and the pointer as soon as the seat advertises those
/// capabilities.
impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.wl_seat = Some(seat);
    }
    /// New capability: only one keyboard and one pointer are created, even
    /// if the announcement repeats. `.ok()` turns the `Result` into an
    /// `Option` (error ignored: the test will notice the missing events).
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        self.wl_seat = Some(seat.clone());
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat.get_keyboard(qh, &seat, None).ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        _: Capability,
    ) {
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

/// Keyboard. The **keyboard focus** is the surface that receives keys; the
/// compositor announces it with `enter` and `leave`. We record whether it
/// is the main surface (`main`) or another one (the menu, `popup`): that is
/// what the tests check (menu, exclusive launcher, lock, Alt-Tab…).
impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        let which = if surface == self.main.wl_surface() {
            "main"
        } else {
            "popup"
        };
        emit(&format!("keyboard-enter {which}"));
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        let which = if surface == self.main.wl_surface() {
            "main"
        } else {
            "popup"
        };
        emit(&format!("keyboard-leave {which}"));
    }
    /// Key pressed: we write the text it produces (according to the keyboard
    /// layout, which allows testing AZERTY/QWERTY) or, failing that, the
    /// keysym name. In `lock` mode, `u` unlocks and exits.
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // `unwrap_or_else` takes a closure that is only called if `utf8` is
        // `None` (a key with no text, such as Escape).
        let key = event.utf8.unwrap_or_else(|| format!("{:?}", event.keysym));
        emit(&format!("key {key}"));
        if let Main::Lock { lock, .. } = &self.main {
            if key == "u" {
                lock.unlock();
                emit("unlocked");
                self.exit = true;
            }
        }
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

/// Pointer. Wayland groups pointer events into **frames** (`frame`); SCTK
/// delivers them together in `events`.
impl PointerHandler for App {
    /// Only button presses are logged: `popup-click` inside the menu,
    /// `click X Y BUTTON` (surface-local coordinates, button in hexadecimal)
    /// inside the main surface. A left click (Linux code `BTN_LEFT` = 0x110)
    /// opens the menu if `--popup` is on and no menu is already open; the
    /// press's `serial` is used for the grab.
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            // `let … else` with `continue`: keep only presses.
            let PointerEventKind::Press { button, serial, .. } = e.kind else {
                continue;
            };
            // `is_some_and`: true if the `Option` holds a menu whose surface
            // is the event's surface.
            let on_popup = self
                .popup
                .as_ref()
                .is_some_and(|(p, _)| p.wl_surface() == &e.surface);
            if on_popup {
                emit("popup-click");
            } else if &e.surface == self.main.wl_surface() {
                emit(&format!(
                    "click {} {} {button:x}",
                    e.position.0 as i32, e.position.1 as i32
                ));
                if self.want_popup && button == 0x110 && self.popup.is_none() {
                    self.open_popup(qh, e.position, serial);
                }
            }
        }
    }
}

/// Shared memory: SCTK needs access to the `wl_shm` global.
impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

/// Registry: gives SCTK access to the `RegistryState` and tells it which
/// states must learn about globals appearing or disappearing after startup
/// (hot-plugged outputs and seats).
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

// SCTK delegation macros: they write the `impl Dispatch<…> for App` blocks
// that `wayland-client` requires. `delegate_registry!` handles registry
// events; `delegate_dispatch2!` covers in one go all the other objects
// created by SCTK, forwarding each event to the data attached to the
// object, which then calls the `…Handler` methods above.
delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);
