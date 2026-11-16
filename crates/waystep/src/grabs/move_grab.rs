//! Grab for moving a window with the mouse.
//!
//! # Place in the whole
//!
//! Started by `Waystep::start_move` (`shell.rs`: click on the title bar,
//! Alt + click) or by `move_request` (`handlers/xdg_shell.rs`: title bar
//! drawn by the application). During the move, it calls into other modules:
//!
//! - `layout.rs`: detaching a maximized or snapped window
//!   (`detach_for_move`), snap zones on the edges (`drop_zone_at`,
//!   `drop_window`), title bar height;
//! - `edges.rs`: edge attraction and switching workspace by pushing against
//!   the edge of the screen.
//!
//! # Rust notions met here
//!
//! - `impl PointerGrab<Waystep> for MoveSurfaceGrab`: the trait is
//!   *generic* (parameterized by the compositor's state type); we implement
//!   it for our `Waystep` state.
//! - `&mut Waystep` and `&mut PointerInnerHandle<'_, Waystep>`: mutable
//!   borrows of the state and of the pointer handle, valid for the duration
//!   of the call. `'_` is an anonymous lifetime, inferred by the compiler.
//! - `RefCell` and `borrow()` (through `window_data`): Waystep's own data is
//!   attached to each window in a `RefCell`, which allows modifying it
//!   through a shared reference; the "one writer or many readers" rule is
//!   checked at run time rather than at compile time.
//! - Closure `move |state| { … }` passed to `insert_idle`: run later by the
//!   event loop, it must own what it uses.

use crate::{layout::DropZone, shell::window_data, Waystep};
use smithay::utils::IsAlive;
use smithay::{
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
        GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData,
        MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
    },
    utils::{Logical, Point, Rectangle},
};

/// A window move in progress.
///
/// The new position is always computed from the starting point
/// (`initial_window_location` + pointer movement since
/// `start_data.location`), and not by accumulating small moves: no rounding
/// error adds up.
pub struct MoveSurfaceGrab {
    /// Start data: pointer position and button at the start of the grab.
    pub start_data: PointerGrabStartData<Waystep>,
    pub window: Window,
    /// Position of the window (corner of the content, below the title bar)
    /// at the start of the move, or after it was detached.
    pub initial_window_location: Point<i32, Logical>,
    /// Maximized or snapped window not yet detached: it gets back its free
    /// size as soon as the pointer moves away a little.
    detach: bool,
    /// Position before the move (or before snapping).
    origin: Rectangle<i32, Logical>,
    /// Snap zone under the pointer (preview shown, applied on drop).
    zone: Option<(DropZone, Rectangle<i32, Logical>)>,
}

/// Distance (points) beyond which a snapped window detaches.
const DETACH_DISTANCE: f64 = 8.0;

impl MoveSurfaceGrab {
    /// Prepares the grab. A maximized or snapped window is not detached
    /// right away: a simple click on its title bar must not change its size.
    pub fn new(
        start_data: PointerGrabStartData<Waystep>,
        window: Window,
        initial_window_location: Point<i32, Logical>,
    ) -> Self {
        // Block `{ … }`: the `borrow()` of the window's data is released at
        // the end of the block, as soon as `detach` is computed.
        let detach = {
            let data = window_data(&window).borrow();
            data.maximized || data.snap.is_some() || data.axis_max.is_some()
        };
        let origin = Rectangle::new(initial_window_location, window.geometry().size);
        MoveSurfaceGrab {
            start_data,
            window,
            initial_window_location,
            origin,
            detach,
            zone: None,
        }
    }
}

/// Behavior of the grab for each pointer event.
impl PointerGrab<Waystep> for MoveSurfaceGrab {
    /// The pointer moves: the window follows, with detaching, snap preview,
    /// workspace switching at the edge and edge attraction.
    fn motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        _focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        // Window closed, miniaturized or sent to another workspace during the
        // move: the grab stops (otherwise the window would come back here).
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }

        // Step 1: maximized or snapped window. As long as the pointer stays
        // within `DETACH_DISTANCE`, nothing moves; beyond that, the window
        // gets back its free size under the pointer and the computation
        // starts again from there.
        let delta = event.location - self.start_data.location;
        if self.detach {
            if delta.x.hypot(delta.y) < DETACH_DISTANCE {
                return;
            }
            self.detach = false;
            if let Some((loc, origin)) =
                data.detach_for_move(&self.window, self.start_data.location)
            {
                self.initial_window_location = loc;
                self.origin = origin;
            }
        }
        // Step 2: snap zone under the pointer. The preview is only updated
        // when the zone changes.
        let zone = data.drop_zone_at(event.location);
        if zone != self.zone {
            self.zone = zone;
            data.snap_preview.set(zone.map(|(_, rect)| rect));
        }
        // Step 3: pushing against the left or right edge of the screen
        // switches workspace after a delay (see `edges.rs`).
        data.edge_push(&self.window, event.location);
        // Step 4: new position, rounded to a whole point.
        let mut new_location: Point<i32, Logical> =
            (self.initial_window_location.to_f64() + delta).to_i32_round();
        // Edge attraction (except while a snap preview is shown).
        if self.zone.is_none() {
            new_location = data.attract_edges(&self.window, new_location, event.location);
        }
        // The title bar does not leave through the top of the screen:
        // otherwise the window could no longer be caught with the mouse.
        let top = data
            .space
            .outputs()
            .filter_map(|o| data.space.output_geometry(o))
            .map(|g| g.loc.y)
            .min()
            .unwrap_or(0);
        let title = data.decoration_heights(&self.window).0;
        new_location.y = new_location.y.max(top + title);
        // Step 5: apply. `map_element` puts the window back on top of the
        // stack and, with `true`, marks it active; an X11 window must also
        // learn its new position.
        data.space
            .map_element(self.window.clone(), new_location, true);
        data.sync_x11_geometry(&self.window);
    }

    // The other functions of the trait, except `button`, `start_data` and
    // `unset`, forward the event to the client unchanged.

    fn relative_motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    /// Button: when the left button is released, the move ends, snapping
    /// the window if it was dropped on a zone.
    fn button(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        // The button is a button code as defined in the
        // Linux kernel's linux/input-event-codes.h header file, e.g. BTN_LEFT.
        const BTN_LEFT: u32 = 0x110;

        if !handle.current_pressed().contains(&BTN_LEFT) {
            // No more buttons are pressed, release the grab.
            if let Some(zone) = self.zone.take() {
                // After the grab: snapping refreshes the pointer focus, whose
                // lock is held during this call.
                // `insert_idle` runs the closure on the next turn of the
                // event loop, once the grab is over. The values are copied
                // beforehand because `self` will no longer exist.
                let (window, origin) = (self.window.clone(), self.origin);
                data.loop_handle.insert_idle(move |state| {
                    if window.alive() && state.space.element_location(&window).is_some() {
                        state.drop_window(&window, zone, origin);
                    }
                });
            }
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Waystep, handle: &mut PointerInnerHandle<'_, Waystep>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Waystep> {
        &self.start_data
    }

    /// End of the grab, whatever the cause (button released, window gone,
    /// grab replaced): we remove the snap preview and stop the
    /// workspace-switch timer.
    fn unset(&mut self, data: &mut Waystep) {
        data.snap_preview.set(None);
        data.stop_edge_push();
    }
}
