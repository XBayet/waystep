//! Wayland protocol handlers: what Waystep answers to client requests.
//!
//! # Place in the whole
//!
//! A Wayland *client* (an application) talks to the *compositor* (Waystep)
//! through *protocols*: sets of objects and messages described in XML
//! (`wl_surface`, `xdg_toplevel`, `zwlr_layer_surface_v1`…). The Smithay
//! library decodes these messages and keeps the state of each protocol;
//! this folder holds the Waystep-specific part, that is, the decisions:
//! where to place a window, who gets the keyboard, when to confirm a lock,
//! and so on.
//!
//! How the files are split:
//!
//! - this file: the *seat* (keyboard and pointer), the clipboard and
//!   drag-and-drop between clients (`wl_data_device`), the outputs
//!   (`wl_output`, `xdg_output`);
//! - `compositor`: `wl_compositor` (surfaces, *commit*) and `wl_shm`
//!   (image buffers in shared memory);
//! - `xdg_shell`: application windows (`xdg_toplevel`) and menus
//!   (`xdg_popup`);
//! - `layer_shell`: bars, wallpapers, notifications (`wlr-layer-shell`);
//! - `session`: locking, idle, idle inhibition;
//! - `protocols`: server-side decorations, fractional scale, viewporter,
//!   security context.
//!
//! # Smithay's "delegation" model
//!
//! All of the compositor's state lives in a single struct, [`Waystep`]
//! (defined in `state.rs`). Smithay does not know this type; so that it can
//! call into it, every protocol relies on three pieces:
//!
//! 1. A **protocol state** provided by Smithay (`SeatState`,
//!    `CompositorState`, `XdgShellState`…), stored in a field of `Waystep`.
//!    It keeps the list of objects created by clients.
//! 2. A **`*Handler` trait** (`SeatHandler`, `CompositorHandler`,
//!    `XdgShellHandler`…). A trait is a list of functions that a type
//!    promises to provide, like an interface in Java or C#. We write
//!    `impl XdgShellHandler for Waystep { … }`: this is where Waystep
//!    decides what to do ("a new window arrives", "the client asks to be
//!    maximized"…). The trait almost always requires an accessor to the
//!    protocol state (`fn xdg_shell_state(&mut self)`), so that Smithay can
//!    find its data inside `Waystep`. Trait functions that have a default
//!    behavior can be left out: `impl OutputHandler for Waystep {}` accepts
//!    all of the standard behavior.
//! 3. A **`delegate_*!` macro** (`delegate_seat!(Waystep)`…). On the
//!    `wayland-server` side, every Wayland object type requires
//!    implementations of the traits `Dispatch` ("a request arrives on this
//!    object") and `GlobalDispatch` ("a client binds to this global").
//!    Writing them by hand would be long and repetitive; the macro generates
//!    them for `Waystep`, forwarding each message to Smithay's code, which
//!    in turn calls our `*Handler`. Hence the name: `Waystep` *delegates*
//!    the decoding to Smithay and keeps only the decisions.
//!
//! A Rust macro (a name followed by `!`) produces code at compile time;
//! here it saves hundreds of identical lines from one protocol to the next.
//! The in-house protocol `waystep-dockapp-v1` has no Smithay macro: its
//! `Dispatch` impls are written by hand in `dockapp.rs`, which shows what
//! the macros hide.
//!
//! # Rust notions met here
//!
//! - `mod x;` declares a private submodule (file `x.rs`); `pub mod` makes
//!   it visible to the rest of the crate; `pub use session::Lock`
//!   re-exports a type so that one can write `handlers::Lock`.
//! - `use crate::…`: a path starting from the root of the crate (the
//!   program).
//! - Associated types (`type KeyboardFocus = …;`): a trait can let the
//!   implementer choose some types; here, what can receive keyboard or
//!   pointer focus.

mod compositor;
pub mod layer_shell;
mod session;
pub use session::Lock;
mod protocols;
mod xdg_shell;

use crate::Waystep;

//
// Wl Seat
//
// A *seat* groups the input devices of one user: a keyboard, a pointer, a
// touch screen. Clients receive input events through it. Smithay handles
// sending the events; Waystep chooses the focus types and reacts to
// changes.
//

use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::data_device::{
    set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
    ServerDndGrabHandler,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::{delegate_data_device, delegate_output, delegate_seat};

/// Waystep's reactions to seat events.
///
/// The three associated types say what can hold focus: for the keyboard
/// and the pointer, a [`crate::focus::FocusTarget`] (an ordinary Wayland
/// surface or an X11 window through XWayland); for touch, a plain
/// `WlSurface`.
impl SeatHandler for Waystep {
    type KeyboardFocus = crate::focus::FocusTarget;
    type PointerFocus = crate::focus::FocusTarget;
    type TouchFocus = WlSurface;

    /// Access to the seat state kept by Smithay. `&mut` is a *mutable
    /// borrow*: Smithay may modify this field, but only for the duration of
    /// the call, and nobody else touches it at the same time (a guarantee
    /// checked by the compiler).
    fn seat_state(&mut self) -> &mut SeatState<Waystep> {
        &mut self.seat_state
    }

    /// A client asks for a cursor image (or to hide it): we remember it, and
    /// the renderer will draw it at the pointer position.
    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        self.cursor_status = image;
    }

    /// Keyboard focus changes: the clipboard follows. Only the client that
    /// has focus may read the current selection, as `wl_data_device`
    /// requires.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&crate::focus::FocusTarget>) {
        let dh = &self.display_handle;
        // Chain of `Option`s: `and_then` calls the closure (`|f| …`) only
        // if the previous value exists, and propagates `None` otherwise. This
        // goes from the focus target to its surface, then to the owning
        // client, without testing each step by hand.
        let client = focused
            .and_then(|f| f.surface())
            .and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

// Generates the `Dispatch`/`GlobalDispatch` impls of `wl_seat`,
// `wl_keyboard`, `wl_pointer`, `wl_touch` for `Waystep` (see the file
// header).
delegate_seat!(Waystep);

//
// Wl Data Device
//
// Copy-paste and drag-and-drop between applications. Smithay does all the
// work; the traits below add nothing to the default behavior.
//

/// Selection (clipboard): no Waystep-specific data is attached to
/// selections, hence the type `()` ("unit", the equivalent of `void`).
impl SelectionHandler for Waystep {
    type SelectionUserData = ();
}

/// Access to the `wl_data_device` state kept by Smithay.
impl DataDeviceHandler for Waystep {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

// Drag-and-drop started by a client or by the compositor: Smithay's default
// behavior (empty bodies).
impl ClientDndGrabHandler for Waystep {}
impl ServerDndGrabHandler for Waystep {}

delegate_data_device!(Waystep);

//
// Wl Output & Xdg Output
//
// An *output* is a screen. Clients discover its size, position and scale
// through `wl_output` and `xdg_output`; Smithay publishes this information
// from the `Output` objects created by the backends.
//

impl OutputHandler for Waystep {}
delegate_output!(Waystep);
