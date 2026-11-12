// SPDX-License-Identifier: GPL-3.0-or-later
//! Cible du focus clavier et pointeur : une surface Wayland, ou une fenêtre
//! X11 (XWayland), dont le focus doit aussi être donné côté X.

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

#[derive(Debug, Clone, PartialEq)]
pub enum FocusTarget {
    Surface(WlSurface),
    X11(X11Surface),
}

impl From<WlSurface> for FocusTarget {
    fn from(s: WlSurface) -> Self {
        FocusTarget::Surface(s)
    }
}

impl From<smithay::desktop::PopupKind> for FocusTarget {
    fn from(p: smithay::desktop::PopupKind) -> Self {
        FocusTarget::Surface(p.wl_surface().clone())
    }
}

impl FocusTarget {
    /// Surface Wayland de la cible (une fenêtre X11 n'en a pas toujours encore).
    pub fn surface(&self) -> Option<WlSurface> {
        match self {
            FocusTarget::Surface(s) => Some(s.clone()),
            FocusTarget::X11(x) => x.wl_surface(),
        }
    }
}

impl IsAlive for FocusTarget {
    fn alive(&self) -> bool {
        match self {
            FocusTarget::Surface(s) => s.alive(),
            FocusTarget::X11(x) => x.alive(),
        }
    }
}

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

/// Délègue un appel à la variante.
macro_rules! dispatch {
    ($self:ident, $trait:ident, $method:ident ( $($arg:expr),* )) => {
        match $self {
            FocusTarget::Surface(s) => $trait::<Waystep>::$method(s, $($arg),*),
            FocusTarget::X11(x) => $trait::<Waystep>::$method(x, $($arg),*),
        }
    };
}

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
