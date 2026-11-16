// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard and pointer focus target: a Wayland surface, or an X11 window
//! (XWayland), whose focus must also be given on the X side.
//!
//! # Place in the whole
//!
//! Smithay's seat needs to know *whom* to send keyboard and pointer events
//! to. `handlers/mod.rs` declares this type through `SeatHandler`:
//! `type KeyboardFocus = FocusTarget; type PointerFocus = FocusTarget;`.
//! Every surface under the pointer (`shell.rs`, `surface_under`) and every
//! window receiving the focus (`shell.rs`, `focus_target`) is therefore
//! converted into a `FocusTarget`.
//!
//! Why not use `WlSurface` directly? An X11 window must receive the focus
//! through the X protocol (Smithay's X11 window manager does it when going
//! through `X11Surface`), not only through Wayland. Smithay already knows how
//! to do this for each of the two types; this file merely gathers them into
//! an `enum` and forwards each call to the right variant.
//!
//! # Rust notions met here
//!
//! - *Traits*: a trait is an interface (`KeyboardTarget`, `PointerTarget`,
//!   `IsAlive`…). `impl Trait for Type` provides its methods for a given
//!   type; Smithay can then call `enter`, `key`, `motion`… on a
//!   `FocusTarget` without knowing about Waystep.
//! - `KeyboardTarget<Waystep>`: a *generic* trait, parameterized by the type
//!   of compositor state its methods receive (`data: &mut Waystep`).
//! - `From<T>`: standard conversion; implementing it allows writing
//!   `surface.into()` to get a `FocusTarget`.
//! - `Cow` ("copy on write"): returns either a borrow of an existing value
//!   (`Cow::Borrowed`) or an owned value (`Cow::Owned`) when it had to be
//!   built. Avoids a copy in the common case.
//! - `macro_rules!`: a declarative macro, which produces code at compile
//!   time from patterns; used here to avoid writing the same `match` twenty
//!   times.
//! - `'_`: anonymous lifetime, left to the compiler; it only says that the
//!   returned value borrows from `self`.

use std::borrow::Cow;

use smithay::{
    backend::input::KeyState,
    input::{
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
        pointer::{
            AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent,
            GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
            GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, MotionEvent,
            PointerTarget, RelativeMotionEvent,
        },
        Seat,
    },
    reexports::wayland_server::{backend::ObjectId, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
    xwayland::X11Surface,
};

use crate::Waystep;

/// What can receive the keyboard or pointer focus.
#[derive(Debug, Clone, PartialEq)]
pub enum FocusTarget {
    /// Wayland surface: window, popup, layer-shell, dock-app, lock screen.
    Surface(WlSurface),
    /// X11 window managed by XWayland.
    X11(X11Surface),
}

/// A bare Wayland surface becomes a `Surface` target.
impl From<WlSurface> for FocusTarget {
    fn from(s: WlSurface) -> Self {
        FocusTarget::Surface(s)
    }
}

/// A popup (a client's menu) receives the focus through its surface.
impl From<smithay::desktop::PopupKind> for FocusTarget {
    fn from(p: smithay::desktop::PopupKind) -> Self {
        FocusTarget::Surface(p.wl_surface().clone())
    }
}

impl FocusTarget {
    /// Wayland surface of the target (an X11 window does not always have one yet).
    pub fn surface(&self) -> Option<WlSurface> {
        match self {
            FocusTarget::Surface(s) => Some(s.clone()),
            FocusTarget::X11(x) => x.wl_surface(),
        }
    }
}

/// Smithay checks that the target still exists before sending it an event
/// (the window may have been closed in the meantime).
impl IsAlive for FocusTarget {
    fn alive(&self) -> bool {
        match self {
            FocusTarget::Surface(s) => s.alive(),
            FocusTarget::X11(x) => x.alive(),
        }
    }
}

/// Links the target to its Wayland surface and its client, which Smithay
/// needs to find from a focus target.
impl WaylandFocus for FocusTarget {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        match self {
            FocusTarget::Surface(s) => Some(Cow::Borrowed(s)),
            FocusTarget::X11(x) => x.wl_surface().map(Cow::Owned),
        }
    }

    fn same_client_as(&self, object_id: &ObjectId) -> bool {
        match self {
            FocusTarget::Surface(s) => s.same_client_as(object_id),
            FocusTarget::X11(x) => x.same_client_as(object_id),
        }
    }
}

/// Delegates a call to the variant.
///
/// `dispatch!(self, Trait, method(a, b))` becomes a `match` that calls
/// `Trait::<Waystep>::method(s, a, b)` on the surface or the X11 window. The
/// `$name:kind` are macro variables (`ident`: a name, `expr`: an
/// expression); `$($arg:expr),*` accepts a comma-separated list of
/// arguments.
macro_rules! dispatch {
    ($self:ident, $trait:ident, $method:ident ( $($arg:expr),* )) => {
        match $self {
            FocusTarget::Surface(s) => $trait::<Waystep>::$method(s, $($arg),*),
            FocusTarget::X11(x) => $trait::<Waystep>::$method(x, $($arg),*),
        }
    };
}

/// Keyboard events: focus enter and leave, keys, modifiers. Each method
/// forwards the call to the variant, with no processing of its own.
impl KeyboardTarget<Waystep> for FocusTarget {
    fn enter(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        dispatch!(self, KeyboardTarget, enter(seat, data, keys, serial))
    }
    fn leave(&self, seat: &Seat<Waystep>, data: &mut Waystep, serial: Serial) {
        dispatch!(self, KeyboardTarget, leave(seat, data, serial))
    }
    fn key(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: u32,
    ) {
        dispatch!(
            self,
            KeyboardTarget,
            key(seat, data, key, state, serial, time)
        )
    }
    fn modifiers(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        dispatch!(
            self,
            KeyboardTarget,
            modifiers(seat, data, modifiers, serial)
        )
    }
}

/// Pointer events: motion, buttons, wheel (`axis`), end of an event group
/// (`frame`), touchpad gestures (swipe, pinch, hold). Forwarded to the
/// variant, as for the keyboard.
impl PointerTarget<Waystep> for FocusTarget {
    fn enter(&self, seat: &Seat<Waystep>, data: &mut Waystep, event: &MotionEvent) {
        dispatch!(self, PointerTarget, enter(seat, data, event))
    }
    fn motion(&self, seat: &Seat<Waystep>, data: &mut Waystep, event: &MotionEvent) {
        dispatch!(self, PointerTarget, motion(seat, data, event))
    }
    fn relative_motion(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &RelativeMotionEvent,
    ) {
        dispatch!(self, PointerTarget, relative_motion(seat, data, event))
    }
    fn button(&self, seat: &Seat<Waystep>, data: &mut Waystep, event: &ButtonEvent) {
        dispatch!(self, PointerTarget, button(seat, data, event))
    }
    fn axis(&self, seat: &Seat<Waystep>, data: &mut Waystep, frame: AxisFrame) {
        dispatch!(self, PointerTarget, axis(seat, data, frame))
    }
    fn frame(&self, seat: &Seat<Waystep>, data: &mut Waystep) {
        dispatch!(self, PointerTarget, frame(seat, data))
    }
    fn gesture_swipe_begin(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GestureSwipeBeginEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_swipe_begin(seat, data, event))
    }
    fn gesture_swipe_update(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GestureSwipeUpdateEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_swipe_update(seat, data, event))
    }
    fn gesture_swipe_end(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GestureSwipeEndEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_swipe_end(seat, data, event))
    }
    fn gesture_pinch_begin(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GesturePinchBeginEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_pinch_begin(seat, data, event))
    }
    fn gesture_pinch_update(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GesturePinchUpdateEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_pinch_update(seat, data, event))
    }
    fn gesture_pinch_end(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GesturePinchEndEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_pinch_end(seat, data, event))
    }
    fn gesture_hold_begin(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GestureHoldBeginEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_hold_begin(seat, data, event))
    }
    fn gesture_hold_end(
        &self,
        seat: &Seat<Waystep>,
        data: &mut Waystep,
        event: &GestureHoldEndEvent,
    ) {
        dispatch!(self, PointerTarget, gesture_hold_end(seat, data, event))
    }
    fn leave(&self, seat: &Seat<Waystep>, data: &mut Waystep, serial: Serial, time: u32) {
        dispatch!(self, PointerTarget, leave(seat, data, serial, time))
    }
}
