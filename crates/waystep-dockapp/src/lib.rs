// SPDX-License-Identifier: GPL-3.0-or-later
//! SDK for Waystep's native dock-apps.
//!
//! A dock-app implements [`DockApp`] then calls [`run`]. The SDK handles
//! the Wayland connection, the `waystep-dockapp-v1` protocol, the scale
//! (integer through `preferred_buffer_scale`, fractional through
//! `wp-fractional-scale-v1` + `wp-viewporter`) and the shared buffers. The
//! dock-app only draws into a [`tiny_skia::Pixmap`] at physical resolution.
//!
//! ```no_run
//! use std::time::Duration;
//! use waystep_dockapp::{tiny_skia::{Color, Pixmap}, DockApp};
//!
//! struct Gris;
//! impl DockApp for Gris {
//!     fn app_id(&self) -> String { "example-gray".into() }
//!     fn draw(&mut self, canvas: &mut Pixmap, _scale: f64) {
//!         canvas.fill(Color::from_rgba8(90, 90, 90, 255));
//!     }
//!     fn interval(&self) -> Option<Duration> { None }
//! }
//! fn main() { waystep_dockapp::run(Gris).unwrap(); }
//! ```
//!
//! Place in the whole: a dock-app is a separate program, a Wayland client
//! of the Waystep compositor (crate `waystep`). Through the in-house
//! `waystep-dockapp-v1` protocol (defined in
//! `protocols/waystep-dockapp-v1.xml` and compiled by `waystep-protocols`),
//! it asks for its surface to be shown in a dock tile. A *surface* is a
//! rectangular area whose content the client provides as a pixel buffer;
//! the compositor decides where to display it. The [`widgets`] module
//! provides ready-to-use drawing elements; text goes through
//! `waystep-render`, re-exported here.
//!
//! Life of a dock-app:
//! 1. connect, read the registry of globals, create the surface and
//!    request the dock-app role ([`run`]);
//! 2. the compositor sends `configure` (logical size of the tile); the
//!    client acknowledges it and marks the tile for redrawing;
//! 3. the calloop event loop waits for Wayland messages and timer
//!    deadlines; after each pass, if the tile is "dirty" (`dirty`), it is
//!    redrawn and sent;
//! 4. the `closed` event ends the loop.
//!
//! Notions met here:
//! - **Traits**: [`DockApp`] is a trait, a contract of methods that the
//!   application's type implements (`impl DockApp for MyApp`). Some methods
//!   have a default body and are optional.
//! - **Generics**: `State<A: DockApp>` is parameterized by the application
//!   type; the compiler produces a specialized version for each dock-app,
//!   with no dynamic call cost.
//! - **calloop event loop**: a library that waits on several sources at
//!   once (Wayland socket, timer) and calls, for each one, a closure with
//!   mutable access to the shared state.
//! - **SCTK** (smithay-client-toolkit): client-side helper that manages
//!   the common Wayland objects (seat, outputs, shared buffers) and calls
//!   the `*Handler` traits implemented further down.
//! - **Shared memory (`wl_shm`)**: the client writes its pixels into a
//!   memory area shared with the compositor, without copying through the
//!   socket.
//! - **Macros**: `macro_rules!` (a macro written in this file), SCTK's
//!   `delegate_*!`, `#[derive(thiserror::Error)]`.

use std::time::Duration;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::{registry_queue_init, GlobalList},
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, Proxy, QueueHandle,
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use waystep_protocols::client::dockapp::{
    waystep_dockapp_manager_v1::WaystepDockappManagerV1,
    waystep_dockapp_v1::{self, WaystepDockappV1},
};

/// Reusable drawing elements (gauges, graphs, text…).
pub mod widgets;

// Re-exports: a dock-app only needs to depend on this crate to draw
// (`tiny_skia`) and write text (`TextRenderer`), with the same versions as
// the SDK.
pub use tiny_skia;
use tiny_skia::Pixmap;
pub use waystep_render::{theme::Rgba, Align, TextRenderer};

/// Behaviour of a dock-app.
///
/// Only [`app_id`](DockApp::app_id) and [`draw`](DockApp::draw) are
/// required; the other methods have a default behaviour (no timer, no
/// reaction to clicks). All are called from the event loop of [`run`],
/// never in parallel.
pub trait DockApp {
    /// Stable identifier (e.g. `waystep-clock`).
    ///
    /// The compositor uses it to find the dock-app's position in the dock
    /// from one session to the next.
    fn app_id(&self) -> String;

    /// Draws the tile. `canvas` measures `logical size × scale` pixels
    /// (128×128 at 2× for a 64 pt tile); it is cleared (transparent) before
    /// each call.
    fn draw(&mut self, canvas: &mut Pixmap, scale: f64);

    /// Interval of the periodic call to [`DockApp::tick`]; `None` = the
    /// tile is only redrawn on events (click, scale change).
    ///
    /// Read only once, at startup.
    fn interval(&self) -> Option<Duration> {
        None
    }

    /// Called at every interval: this is where a dock-app takes its
    /// measurements. Returning `false` when the display has not changed
    /// avoids a useless redraw.
    fn tick(&mut self) -> bool {
        true
    }

    /// Click on the tile, in logical coordinates. Return `true` to redraw.
    ///
    /// `button` is the Linux button code (`BTN_LEFT` = 0x110…). Parameters
    /// prefixed with `_` are not used by the default implementation; the
    /// prefix avoids the compiler warning.
    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        false
    }
}

/// Fatal errors of the SDK.
///
/// `thiserror` generates the implementation of the `std::error::Error`
/// trait and the message of each variant (`#[error(…)]`, where `{0}` is
/// the first field). `#[from]` also generates an automatic conversion: the
/// `?` operator then turns a `ConnectError` into `Error::Connect`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No Wayland socket, or connection refused.
    #[error("cannot connect to the compositor: {0}")]
    Connect(#[from] wayland_client::ConnectError),
    /// The initial registry roundtrip failed.
    #[error("unreadable Wayland registry: {0}")]
    Registry(#[from] wayland_client::globals::GlobalError),
    /// A required global (named in the field) is not advertised.
    #[error("the compositor does not expose {0} (is it Waystep?)")]
    MissingGlobal(&'static str),
    /// Failure of the event loop or of the shared memory pool.
    #[error("event loop: {0}")]
    EventLoop(String),
}

/// Whether the event loop failed because the connection to the compositor
/// is closed: reading or writing the socket fails with a broken pipe or a
/// reset (its other end is gone). The connection keeps that error, so
/// flushing it tells as well when the loop's own error is less precise.
fn compositor_gone(
    err: &smithay_client_toolkit::reexports::calloop::Error,
    conn: &Connection,
) -> bool {
    use std::io::ErrorKind;
    let closed = |e: &std::io::Error| {
        matches!(
            e.kind(),
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::UnexpectedEof
        )
    };
    match (err, conn.flush()) {
        (smithay_client_toolkit::reexports::calloop::Error::IoError(e), _) if closed(e) => true,
        (_, Err(wayland_client::backend::WaylandError::Io(e))) => closed(&e),
        _ => false,
    }
}

/// Complete state of a running dock-app, passed by mutable reference to
/// every event handler.
///
/// The `registry`, `seat`, `outputs` and `shm` fields are the states kept
/// by SCTK; `surface` and `dockapp` are the tile and its role;
/// `fractional` and `viewport` only exist if the compositor supports
/// fractional scaling. `dirty` signals that a redraw is needed, `exit`
/// that the loop must stop.
struct State<A: DockApp> {
    registry: RegistryState,
    seat: SeatState,
    outputs: OutputState,
    shm: Shm,
    /// Shared memory pool in which pixel buffers are created.
    pool: SlotPool,
    surface: wl_surface::WlSurface,
    dockapp: WaystepDockappV1,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    /// Logical size imposed by the compositor.
    size: Option<(u32, u32)>,
    /// Current scale factor (1.0, 1.5, 2.0…).
    scale: f64,
    /// The dock-app itself, owned by the state.
    app: A,
    dirty: bool,
    exit: bool,
}

impl<A: DockApp> State<A> {
    /// Draws the tile and sends it to the compositor.
    ///
    /// Called by the loop of [`run`] when `dirty` is true. Does nothing as
    /// long as the compositor has not given a size (`configure`).
    fn redraw(&mut self) {
        // Step 1: physical size. `let … else` returns if the size is still
        // unknown.
        let Some((w, h)) = self.size else {
            return;
        };
        // Integer scale without viewporter: the physical size must be an exact multiple.
        let scale = if self.viewport.is_some() {
            self.scale
        } else {
            self.scale.round().max(1.0)
        };
        let pw = ((w as f64) * scale).round().max(1.0) as u32;
        let ph = ((h as f64) * scale).round().max(1.0) as u32;
        // Step 2: the application draws into a fresh (transparent) image.
        // `&mut pixmap` lends it the image for writing during the call.
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };
        self.app.draw(&mut pixmap, scale);

        // Step 3: get a shared memory buffer of the same size (4 bytes per
        // pixel) and copy the image into it.
        let stride = pw as i32 * 4;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(pw as i32, ph as i32, stride, wl_shm::Format::Argb8888)
        else {
            tracing::warn!("shared buffer unavailable");
            return;
        };
        // tiny-skia: premultiplied RGBA; wl_shm ARGB8888: bytes B, G, R, A.
        // `chunks_exact_mut(4)` cuts into pixels; `zip` walks destination
        // and source at the same time.
        for (dst, src) in canvas
            .chunks_exact_mut(4)
            .zip(pixmap.data().chunks_exact(4))
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        // Step 4: tell the compositor how to bring the buffer back to the
        // logical size. With viewporter, we set the destination size
        // directly (fractional case); otherwise, we declare an integer
        // factor.
        match &self.viewport {
            Some(viewport) => {
                self.surface.set_buffer_scale(1);
                viewport.set_destination(w as i32, h as i32);
            }
            None => self.surface.set_buffer_scale(scale as i32),
        }
        // Step 5: attach the buffer, declare the whole surface modified
        // ("damage") and validate (`commit`). Under Wayland, a surface's
        // changes only take effect at `commit`, all together.
        if buffer.attach_to(&self.surface).is_err() {
            return;
        }
        self.surface.damage_buffer(0, 0, pw as i32, ph as i32);
        self.surface.commit();
        self.dirty = false;
    }
}

/// Side of the tile drawn by [`preview`], in logical pixels.
pub const PREVIEW_SIZE: u32 = 64;

/// Scale of the tile drawn by [`preview`]: sharp on a HiDPI screen and
/// when shrunk.
pub const PREVIEW_SCALE: f64 = 2.0;

/// Draws one tile of the dock-app into the PNG file `path`, without any
/// compositor: what the dock would show shortly after its start (the
/// thumbnails of `waystep-prefs` for dock-apps out of the dock). A
/// dock-app with a timer takes two measurements first, so that rates
/// (CPU, network…) have something to compare.
pub fn preview<A: DockApp>(mut app: A, path: &std::path::Path) -> Result<(), String> {
    if let Some(interval) = app.interval() {
        app.tick();
        std::thread::sleep(interval.min(Duration::from_millis(500)));
        app.tick();
    }
    let px = (PREVIEW_SIZE as f64 * PREVIEW_SCALE).round() as u32;
    let mut canvas = Pixmap::new(px, px).ok_or("empty tile")?;
    app.draw(&mut canvas, PREVIEW_SCALE);
    canvas.save_png(path).map_err(|e| e.to_string())
}

/// Runs the dock-app until the compositor removes it.
///
/// Takes ownership of `app` (passed by value) and only returns on close or
/// on error. The `'static` bound requires that `A` contain no borrowed
/// reference with a limited lifetime: the state is handed to the event
/// loop for the whole duration of the program.
pub fn run<A: DockApp + 'static>(app: A) -> Result<(), Error> {
    // Step 1: connection and registry of globals. Errors are converted to
    // `Error` by `?` thanks to the `#[from]` attributes.
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init::<State<A>>(&conn)?;
    let qh = event_queue.handle();

    // Step 2: bind the required globals. Without the dock-app manager, the
    // compositor is not Waystep.
    let compositor =
        CompositorState::bind(&globals, &qh).map_err(|_| Error::MissingGlobal("wl_compositor"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| Error::MissingGlobal("wl_shm"))?;
    let manager: WaystepDockappManagerV1 = globals
        .bind(&qh, 1..=1, ManagerData)
        .map_err(|_| Error::MissingGlobal("waystep_dockapp_manager_v1"))?;

    // Step 3: create the surface, prepare fractional scaling if possible,
    // and give the surface the dock-app role. The first `commit` without a
    // buffer triggers the sending of `configure`.
    let surface = compositor.create_surface(&qh);
    let (fractional, viewport) = bind_scaling(&globals, &qh, &surface);
    let dockapp = manager.get_dockapp(&surface, app.app_id(), &qh, DockappData);
    surface.commit();

    // Step 4: shared memory pool (initial size for a 256×256 pixel tile,
    // grown when needed) and assembly of the state.
    let pool = SlotPool::new(256 * 256 * 4, &shm).map_err(|e| Error::EventLoop(e.to_string()))?;
    let interval = app.interval();
    let mut state = State {
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        surface,
        dockapp,
        fractional,
        viewport,
        size: None,
        scale: 1.0,
        app,
        dirty: true,
        exit: false,
    };

    // Step 5: calloop event loop. The Wayland queue is plugged into it as
    // a source; its events are dispatched to `state`.
    let mut event_loop: EventLoop<State<A>> =
        EventLoop::try_new().map_err(|e| Error::EventLoop(e.to_string()))?;
    WaylandSource::new(conn.clone(), event_queue)
        .insert(event_loop.handle())
        .map_err(|e| Error::EventLoop(e.to_string()))?;
    // Optional periodic timer. The `move` closure captures `every` by value
    // (it must live as long as the loop); it receives the state and re-arms
    // the timer for the next interval.
    if let Some(every) = interval {
        event_loop
            .handle()
            .insert_source(Timer::from_duration(every), move |_, _, state| {
                if state.app.tick() {
                    state.dirty = true;
                }
                TimeoutAction::ToDuration(every)
            })
            .map_err(|e| Error::EventLoop(e.to_string()))?;
    }

    // Step 6: run until `closed`. `dispatch` waits at most 500 ms for an
    // event; the redraw is done once after each pass, even if several
    // events asked for it.
    while !state.exit {
        if let Err(e) = event_loop.dispatch(Duration::from_millis(500), &mut state) {
            // The compositor has gone (end of the session, or it was
            // stopped): a normal end for a dock-app, not an error to
            // print.
            if compositor_gone(&e, &conn) {
                return Ok(());
            }
            return Err(Error::EventLoop(e.to_string()));
        }
        if state.dirty {
            state.redraw();
        }
    }
    // The protocol asks for the dock-app object to be destroyed after `closed`.
    state.dockapp.destroy();
    Ok(())
}

/// Prepares fractional scaling: it needs both
/// `wp_fractional_scale_manager_v1` (the compositor announces a scale such
/// as 1.5) and `wp_viewporter` (the client presents a larger buffer at a
/// given logical size). If either is missing, `(None, None)` is returned
/// and the SDK falls back to integer scaling.
fn bind_scaling<A: DockApp + 'static>(
    globals: &GlobalList,
    qh: &QueueHandle<State<A>>,
    surface: &wl_surface::WlSurface,
) -> (Option<WpFractionalScaleV1>, Option<WpViewport>) {
    let fm: Option<WpFractionalScaleManagerV1> = globals.bind(qh, 1..=1, Unit).ok();
    let vp: Option<WpViewporter> = globals.bind(qh, 1..=1, Unit).ok();
    match (fm, vp) {
        (Some(fm), Some(vp)) => (
            Some(fm.get_fractional_scale(surface, qh, FractionalData)),
            Some(vp.get_viewport(surface, qh, Unit)),
        ),
        _ => (None, None),
    }
}

// --- Protocol objects ------------------------------------------------------
//
// With `Dispatch2` (SCTK), the handling of a Wayland object's events is
// carried by the type of its user data: each empty struct below acts as a
// tag that selects the handler. The `delegate_dispatch2!` macro at the end
// of the file connects these implementations to the event queue.

/// Tag of the dock-app manager (no events).
struct ManagerData;
/// Tag of the dock-app object (`configure`, `closed`).
struct DockappData;
/// Tag of the fractional scale object (`preferred_scale`).
struct FractionalData;
/// Tag of the objects whose events are ignored.
struct Unit;

/// The manager emits no events.
impl<A: DockApp> Dispatch2<WaystepDockappManagerV1, State<A>> for ManagerData {
    fn event(
        &self,
        _: &mut State<A>,
        _: &WaystepDockappManagerV1,
        _: <WaystepDockappManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State<A>>,
    ) {
    }
}

/// Tile events: new size or removal from the dock.
impl<A: DockApp> Dispatch2<WaystepDockappV1, State<A>> for DockappData {
    fn event(
        &self,
        state: &mut State<A>,
        proxy: &WaystepDockappV1,
        event: waystep_dockapp_v1::Event,
        _: &Connection,
        _: &QueueHandle<State<A>>,
    ) {
        match event {
            // `configure`: acknowledge with the received serial (so the
            // compositor knows which request the next buffer answers),
            // remember the size (at least 1×1) and request a redraw, which
            // will do the `commit`.
            waystep_dockapp_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                proxy.ack_configure(serial);
                state.size = Some((width.max(1), height.max(1)));
                state.dirty = true;
            }
            waystep_dockapp_v1::Event::Closed => state.exit = true,
            _ => {}
        }
    }
}

/// Preferred fractional scale, sent in 120ths (180 = 1.5).
impl<A: DockApp> Dispatch2<WpFractionalScaleV1, State<A>> for FractionalData {
    fn event(
        &self,
        state: &mut State<A>,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<State<A>>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.scale = scale as f64 / 120.0;
            state.dirty = true;
        }
    }
}

/// Local macro: generates, for each listed interface, a `Dispatch2`
/// implementation that ignores all its events. `$($iface:ty),*` accepts a
/// comma-separated list of types, and `$( … )*` repeats the block for each
/// one.
macro_rules! ignore_events {
    ($($iface:ty),*) => {$(
        impl<A: DockApp> Dispatch2<$iface, State<A>> for Unit {
            fn event(&self, _: &mut State<A>, _: &$iface, _: <$iface as Proxy>::Event, _: &Connection, _: &QueueHandle<State<A>>) {}
        }
    )*};
}
ignore_events!(WpFractionalScaleManagerV1, WpViewporter, WpViewport);

// --- SCTK handlers -----------------------------------------------------------
//
// SCTK handles the common Wayland objects itself and calls these traits for
// the events the application cares about. Most methods are empty: the
// trait requires them, but a dock-app has no use for them.

/// Surface: only the integer scale change matters.
impl<A: DockApp + 'static> CompositorHandler for State<A> {
    /// Preferred integer scale (`preferred_buffer_scale`). Ignored when the
    /// more precise fractional scale is available.
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if self.fractional.is_none() {
            self.scale = new_factor.max(1) as f64;
            self.dirty = true;
        }
    }
    /// Output rotation: the tile is always drawn upright, nothing to do.
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    /// Frame callback: unused, redraws are driven by `dirty`.
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    /// The surface entered an output: nothing to do.
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    /// The surface left an output: nothing to do.
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

/// Outputs (screens): tracked by SCTK for the scale computation, with no
/// action of the dock-app itself.
impl<A: DockApp + 'static> OutputHandler for State<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

/// Seat: the set of a user's input devices (keyboard, pointer…). Only the
/// pointer interests a dock-app, for clicks.
impl<A: DockApp + 'static> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    /// As soon as the seat announces a pointer, ask to receive its events.
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            let _ = self.seat.get_pointer(qh, &seat);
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

/// Pointer: events arrive grouped by "frame"; only button presses on our
/// surface are passed to [`DockApp::on_click`].
impl<A: DockApp + 'static> PointerHandler for State<A> {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if e.surface != self.surface {
                continue;
            }
            // `if let` with a partial pattern: `..` ignores the other fields
            // of the `Press` variant.
            if let PointerEventKind::Press { button, .. } = e.kind {
                if self.app.on_click(e.position.0, e.position.1, button) {
                    self.dirty = true;
                }
            }
        }
    }
}

/// Shared memory: SCTK only needs access to the `Shm` state.
impl<A: DockApp + 'static> ShmHandler for State<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

/// Registry: SCTK tracks the appearance and disappearance of outputs and
/// seats through it (`registry_handlers!`).
impl<A: DockApp + 'static> ProvidesRegistryState for State<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

// These macros generate the `Dispatch` implementations (the
// `wayland-client` trait) that forward each event to SCTK or to the
// `Dispatch2` implementations above. `@<A: …>` passes the generic parameter.
delegate_registry!(@<A: DockApp + 'static> State<A>);
smithay_client_toolkit::delegate_dispatch2!(@<A: DockApp + 'static> State<A>);

#[cfg(test)]
mod tests {
    use super::*;

    /// A tile painted in one color, with a timer counting its ticks.
    struct Flat {
        ticks: u32,
    }

    impl DockApp for Flat {
        fn app_id(&self) -> String {
            "flat".into()
        }
        fn draw(&mut self, canvas: &mut Pixmap, _scale: f64) {
            canvas.fill(tiny_skia::Color::from_rgba8(200, 0, 0, 255));
        }
        fn interval(&self) -> Option<Duration> {
            Some(Duration::from_millis(1))
        }
        fn tick(&mut self) -> bool {
            self.ticks += 1;
            true
        }
    }

    /// The preview is a PNG of the tile at `PREVIEW_SCALE`.
    #[test]
    fn preview_writes_the_tile_as_png() {
        let path = std::env::temp_dir().join(format!("waystep-preview-{}.png", std::process::id()));
        preview(Flat { ticks: 0 }, &path).unwrap();
        let image = Pixmap::load_png(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(image.width(), 128);
        assert_eq!(image.height(), 128);
        assert_eq!(image.pixel(64, 64).unwrap().red(), 200);
    }
}
