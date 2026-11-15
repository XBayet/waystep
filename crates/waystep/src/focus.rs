// SPDX-License-Identifier: GPL-3.0-or-later
//! Cible du focus clavier et pointeur : une surface Wayland, ou une fenêtre
//! X11 (XWayland), dont le focus doit aussi être donné côté X.
//!
//! # Place dans l'ensemble
//!
//! Le seat de Smithay a besoin de savoir *à qui* envoyer le clavier et le
//! pointeur. `handlers/mod.rs` déclare ce type par `SeatHandler` :
//! `type KeyboardFocus = FocusTarget; type PointerFocus = FocusTarget;`.
//! Toute surface sous le pointeur (`shell.rs`, `surface_under`) et toute
//! fenêtre qui reçoit le focus (`shell.rs`, `focus_target`) est donc
//! convertie en `FocusTarget`.
//!
//! Pourquoi ne pas utiliser directement `WlSurface` ? Une fenêtre X11 doit
//! recevoir le focus par le protocole X (le gestionnaire X11 de Smithay le
//! fait quand on passe par `X11Surface`), pas seulement par Wayland. Smithay
//! sait déjà le faire pour chacun des deux types ; ce fichier se contente de
//! les réunir dans une `enum` et de transmettre chaque appel à la bonne
//! variante.
//!
//! # Notions Rust rencontrées ici
//!
//! - *Traits* : un trait est une interface (`KeyboardTarget`,
//!   `PointerTarget`, `IsAlive`…). `impl Trait for Type` fournit ses
//!   méthodes pour un type donné ; Smithay peut alors appeler `enter`,
//!   `key`, `motion`… sur un `FocusTarget` sans connaître Waystep.
//! - `KeyboardTarget<Waystep>` : trait *générique*, paramétré par le type
//!   d'état du compositeur que ses méthodes reçoivent (`data: &mut Waystep`).
//! - `From<T>` : conversion standard ; l'implémenter permet d'écrire
//!   `surface.into()` pour obtenir un `FocusTarget`.
//! - `Cow` (« copy on write ») : rend soit un emprunt d'une valeur existante
//!   (`Cow::Borrowed`), soit une valeur possédée (`Cow::Owned`) quand il a
//!   fallu la fabriquer. Évite une copie dans le cas courant.
//! - `macro_rules!` : macro déclarative, qui produit du code au moment de la
//!   compilation à partir de motifs ; ici pour ne pas écrire vingt fois le
//!   même `match`.
//! - `'_` : durée de vie anonyme, laissée au compilateur ; elle dit seulement
//!   que la valeur rendue emprunte à `self`.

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

/// Ce qui peut recevoir le focus clavier ou pointeur.
#[derive(Debug, Clone, PartialEq)]
pub enum FocusTarget {
    /// Surface Wayland : fenêtre, popup, layer-shell, dock-app, verrouillage.
    Surface(WlSurface),
    /// Fenêtre X11 gérée par XWayland.
    X11(X11Surface),
}

impl From<WlSurface> for FocusTarget {
    fn from(s: WlSurface) -> Self {
        FocusTarget::Surface(s)
    }
}

/// Un popup (menu d'un client) reçoit le focus par sa surface.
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

/// Smithay vérifie que la cible existe encore avant de lui envoyer un
/// événement (la fenêtre a pu être fermée entre-temps).
impl IsAlive for FocusTarget {
    fn alive(&self) -> bool {
        match self {
            FocusTarget::Surface(s) => s.alive(),
            FocusTarget::X11(x) => x.alive(),
        }
    }
}

/// Relie la cible à sa surface Wayland et à son client, que Smithay a
/// besoin de retrouver à partir d'une cible de focus.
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
///
/// `dispatch!(self, Trait, methode(a, b))` devient un `match` qui appelle
/// `Trait::<Waystep>::methode(s, a, b)` sur la surface ou la fenêtre X11.
/// Les `$nom:genre` sont des variables de la macro (`ident` : un nom,
/// `expr` : une expression) ; `$($arg:expr),*` accepte une liste d'arguments
/// séparés par des virgules.
macro_rules! dispatch {
    ($self:ident, $trait:ident, $method:ident ( $($arg:expr),* )) => {
        match $self {
            FocusTarget::Surface(s) => $trait::<Waystep>::$method(s, $($arg),*),
            FocusTarget::X11(x) => $trait::<Waystep>::$method(x, $($arg),*),
        }
    };
}

/// Événements clavier : entrée et sortie du focus, touches, modificateurs.
/// Chaque méthode transmet l'appel à la variante, sans traitement propre.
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

/// Événements du pointeur : mouvements, boutons, molette (`axis`), fin de
/// groupe d'événements (`frame`), gestes du pavé tactile (balayage,
/// pincement, appui). Transmis à la variante, comme pour le clavier.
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
