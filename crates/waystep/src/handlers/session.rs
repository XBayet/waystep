// SPDX-License-Identifier: GPL-3.0-or-later
//! Session: locking (ext-session-lock, swaylock), idle (ext-idle-notify,
//! swayidle) and idle inhibition (idle-inhibit, video players).
//!
//! # Place in the whole
//!
//! Three protocols, each following the delegation model described in
//! `handlers/mod.rs` (a `*Handler` trait + a `delegate_*!` macro):
//!
//! - **ext-session-lock**: a lock client (swaylock) asks the compositor to
//!   hide the desktop, then provides one surface per screen (password
//!   field). The compositor only confirms the lock once the desktop is
//!   really hidden on every screen, so that no image of the desktop stays
//!   visible. The renderer (`render.rs`) checks [`Waystep::is_locked`] and
//!   calls [`Waystep::confirm_lock`] after each frame; input (`input.rs`)
//!   sends everything to the lock surface.
//! - **ext-idle-notify**: a client (swayidle) asks to be notified after N
//!   seconds without activity; `input.rs` reports every activity through
//!   [`Waystep::notify_activity`].
//! - **idle-inhibit**: an application (video player) prevents going idle as
//!   long as its surface exists.
//!
//! # Rust notions met here
//!
//! - `#[derive(Default)]`: an attribute that makes the compiler write a
//!   default value of the type (false, `None`, empty lists); we use it to
//!   reset the state on unlock.
//! - `let … else { return; }`: destructure a value, and leave the function
//!   if it does not match the expected pattern.
//! - `?` on an `Option`: if the value is `None`, the function returns
//!   `None` right away; otherwise execution continues with the contained
//!   value.
//! - `retain(|x| …)`: keep in a vector only the elements for which the
//!   closure returns true.

use smithay::{
    delegate_idle_inhibit, delegate_idle_notify, delegate_session_lock,
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
    },
};

use crate::Waystep;

/// Lock state.
///
/// Stored in the `lock` field of [`Waystep`]; `Lock::default()` corresponds
/// to an unlocked session.
#[derive(Default)]
pub struct Lock {
    /// Screens hidden: nothing but the lock surfaces is displayed or
    /// receives input. Stays true if the lock client dies without
    /// unlocking.
    pub locked: bool,
    /// Confirmation to send to the client once the screens are hidden.
    pub pending: Option<SessionLocker>,
    /// Lock surface of each output.
    pub surfaces: Vec<(Output, LockSurface)>,
    /// Outputs redrawn since the lock (desktop hidden).
    pub blanked: Vec<Output>,
}

/// Waystep's reactions to the lock protocol.
impl SessionLockHandler for Waystep {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    /// A client asks for a lock. We hide everything at once, but the
    /// confirmation (`locker.lock()`) waits until each screen has been
    /// redrawn without the desktop (see [`Waystep::confirm_lock`]).
    fn lock(&mut self, confirmation: SessionLocker) {
        tracing::info!("session verrouillée");
        // Step 1: switch to locked mode, forgetting the surfaces of a
        // previous lock.
        self.lock.locked = true;
        self.lock.surfaces.clear();
        self.lock.blanked.clear();
        // The "locked" event goes out after the next frame, in which nothing is visible any more.
        self.lock.pending = Some(confirmation);
        // Step 2: cut off everything that could still capture input:
        // Waystep's menus, pointer grab (window move in progress,
        // application menu…), keyboard grab and focus. A *grab* is a mode in
        // which one object captures all input, ignoring what is under the
        // pointer; the *serial* is an increasing number that identifies each
        // event and lets us check that a request answers a recent user
        // action.
        self.close_menus();
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), 0);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
        // Step 3: fully redraw the next two frames (`full_redraw`, used by
        // the nested backend).
        self.full_redraw = 2;
    }

    /// The lock client has validated the password: everything comes back,
    /// and the keyboard goes to the topmost window.
    fn unlock(&mut self) {
        tracing::info!("session déverrouillée");
        self.lock = Lock::default();
        // `elements()` walks the windows from back to front; `next_back()`
        // therefore takes the topmost one.
        let top = self.space.elements().next_back().cloned();
        self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
        self.full_redraw = 2;
    }

    /// The lock client provides its surface for an output: it receives the
    /// size of the whole screen, and the keyboard if it is the first one.
    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output) else {
            return;
        };
        if let Some(geo) = self.space.output_geometry(&output) {
            surface.with_pending_state(|s| {
                s.size = Some((geo.size.w as u32, geo.size.h as u32).into());
            });
            surface.send_configure();
        }
        // The keyboard goes to the surface of the first output.
        if self.lock.surfaces.is_empty() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(
                    self,
                    Some(surface.wl_surface().clone().into()),
                    SERIAL_COUNTER.next_serial(),
                );
            }
        }
        // Only one surface per output: the new one replaces the old one.
        self.lock.surfaces.retain(|(o, _)| *o != output);
        self.lock.surfaces.push((output, surface));
    }
}
delegate_session_lock!(Waystep);

/// Session functions used by rendering and input.
impl Waystep {
    pub fn is_locked(&self) -> bool {
        self.lock.locked
    }

    /// Lock surface of an output.
    ///
    /// Surfaces whose client is dead (`alive()` false) are ignored: the
    /// screen then stays hidden, with nothing interactive.
    pub fn lock_surface_for(&self, output: &Output) -> Option<&LockSurface> {
        self.lock
            .surfaces
            .iter()
            .find(|(o, s)| o == output && s.alive())
            .map(|(_, s)| s)
    }

    /// Lock surface under the pointer, with its global position.
    ///
    /// The returned position is the corner of the output: the surface covers
    /// the whole screen.
    pub fn lock_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.space.output_under(pos).next()?;
        let loc = self.space.output_geometry(output)?.loc;
        let surface = self.lock_surface_for(output)?;
        Some((surface.wl_surface().clone(), loc.to_f64()))
    }

    /// After a frame rendered locked on `output`: the lock is confirmed to
    /// the client when every output has hidden the desktop.
    ///
    /// Without a pending confirmation (already sent, or no lock), there is
    /// nothing to do.
    pub fn confirm_lock(&mut self, output: &Output) {
        if self.lock.pending.is_none() {
            return;
        }
        if !self.lock.blanked.contains(output) {
            self.lock.blanked.push(output.clone());
        }
        let all = self.space.outputs().all(|o| self.lock.blanked.contains(o));
        if all {
            // `take()` removes the value from the `Option` (which becomes
            // `None`): the confirmation can only be sent once.
            if let Some(locker) = self.lock.pending.take() {
                locker.lock();
            }
        }
    }

    /// User activity (keyboard or mouse input).
    ///
    /// Resets the idle timers of `ext-idle-notify` clients.
    pub fn notify_activity(&mut self) {
        // Copy of the seat (shared pointer, cheap copy): we cannot lend
        // `self.seat` for reading while modifying `self.idle_notifier_state`,
        // two fields of the same `self` borrowed through separate methods.
        let seat = self.seat.clone();
        self.idle_notifier_state.notify_activity(&seat);
    }

    /// Recomputes idle inhibition: at least one living surface that asked
    /// for it.
    pub fn update_idle_inhibit(&mut self) {
        self.idle_inhibitors.retain(|s| s.alive());
        let inhibited = !self.idle_inhibitors.is_empty();
        self.idle_notifier_state.set_is_inhibited(inhibited);
    }
}

/// Idle: Smithay keeps the timers, Waystep only provides access to their
/// state.
impl IdleNotifierHandler for Waystep {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}
delegate_idle_notify!(Waystep);

/// Idle inhibition: the `idle_inhibitors` list remembers the surfaces that
/// asked for it.
impl IdleInhibitHandler for Waystep {
    fn inhibit(&mut self, surface: WlSurface) {
        if !self.idle_inhibitors.contains(&surface) {
            self.idle_inhibitors.push(surface);
        }
        self.update_idle_inhibit();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.idle_inhibitors.retain(|s| *s != surface);
        self.update_idle_inhibit();
    }
}
delegate_idle_inhibit!(Waystep);
