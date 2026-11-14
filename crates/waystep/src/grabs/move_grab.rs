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

pub struct MoveSurfaceGrab {
    pub start_data: PointerGrabStartData<Waystep>,
    pub window: Window,
    pub initial_window_location: Point<i32, Logical>,
    /// Fenêtre maximisée ou ancrée pas encore détachée : elle reprend sa
    /// taille libre dès que le pointeur s'éloigne un peu.
    detach: bool,
    /// Position d'avant le déplacement (ou d'avant l'ancrage).
    origin: Rectangle<i32, Logical>,
    /// Zone d'ancrage sous le pointeur (aperçu affiché, appliquée au lâcher).
    zone: Option<(DropZone, Rectangle<i32, Logical>)>,
}

/// Distance (points) à partir de laquelle une fenêtre ancrée se détache.
const DETACH_DISTANCE: f64 = 8.0;

impl MoveSurfaceGrab {
    pub fn new(
        start_data: PointerGrabStartData<Waystep>,
        window: Window,
        initial_window_location: Point<i32, Logical>,
    ) -> Self {
        let detach = {
            let data = window_data(&window).borrow();
            data.maximized || data.snap.is_some()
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

impl PointerGrab<Waystep> for MoveSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        _focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        // Fenêtre fermée, miniaturisée ou envoyée sur un autre bureau pendant
        // le déplacement : le grab s'arrête (sinon elle reviendrait ici).
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }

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
        let zone = data.drop_zone_at(event.location);
        if zone != self.zone {
            self.zone = zone;
            data.snap_preview.set(zone.map(|(_, rect)| rect));
        }
        data.edge_push(&self.window, event.location);
        let mut new_location: Point<i32, Logical> =
            (self.initial_window_location.to_f64() + delta).to_i32_round();
        // Attraction des bords (sauf pendant un aperçu d'ancrage).
        if self.zone.is_none() {
            new_location = data.attract_edges(&self.window, new_location, event.location);
        }
        // La barre de titre ne sort pas par le haut de l'écran : la fenêtre
        // resterait sinon impossible à rattraper à la souris.
        let top = data
            .space
            .outputs()
            .filter_map(|o| data.space.output_geometry(o))
            .map(|g| g.loc.y)
            .min()
            .unwrap_or(0);
        let title = data.decoration_heights(&self.window).0;
        new_location.y = new_location.y.max(top + title);
        data.space
            .map_element(self.window.clone(), new_location, true);
        data.sync_x11_geometry(&self.window);
    }

    fn relative_motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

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
                // Après le grab : l'ancrage rafraîchit le focus du pointeur,
                // dont le verrou est tenu pendant cet appel.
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

    fn unset(&mut self, data: &mut Waystep) {
        data.snap_preview.set(None);
        data.stop_edge_push();
    }
}
