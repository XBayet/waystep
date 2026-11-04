use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
    },
    input::{
        keyboard::FilterResult,
        pointer::{
            AxisFrame, ButtonEvent, Focus, GrabStartData as PointerGrabStartData, MotionEvent,
        },
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
};
use waystep_config::Action;

use crate::{binds, grabs::MoveSurfaceGrab, state::Waystep};

/// Code evdev du bouton gauche.
const BTN_LEFT: u32 = 0x110;

impl Waystep {
    /// Exécute une action de raccourci.
    pub fn run_action(&mut self, action: Action) {
        match action {
            Action::Terminal => {
                let cmd = self.config.terminal.clone();
                crate::spawn(&cmd);
            }
            Action::Spawn(cmd) => crate::spawn(&cmd),
            Action::Close => {
                let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
                if let Some(surface) = focus {
                    let window = self
                        .space
                        .elements()
                        .find(|w| w.toplevel().is_some_and(|t| *t.wl_surface() == surface))
                        .cloned();
                    match window.as_ref().and_then(|w| w.toplevel()) {
                        Some(toplevel) => toplevel.send_close(),
                        None => {
                            tracing::debug!("close : la surface focalisée n'est pas une fenêtre")
                        }
                    }
                } else {
                    tracing::debug!("close : aucune fenêtre n'a le focus");
                }
            }
            Action::Quit => self.loop_signal.stop(),
        }
    }

    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        match event {
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let keycode = event.key_code();
                let key_state = event.state();

                let action = self
                    .seat
                    .get_keyboard()
                    .unwrap()
                    .input::<Option<Action>, _>(
                        self,
                        keycode,
                        key_state,
                        serial,
                        time,
                        |state, mods, handle| {
                            if key_state == KeyState::Released {
                                // Le relâchement d'une touche interceptée ne doit pas atteindre le client.
                                if state.suppressed_keys.remove(&keycode) {
                                    return FilterResult::Intercept(None);
                                }
                                return FilterResult::Forward;
                            }
                            match binds::find(
                                &state.binds,
                                mods,
                                handle.raw_latin_sym_or_raw_current_sym(),
                            ) {
                                Some(action) => {
                                    state.suppressed_keys.insert(keycode);
                                    FilterResult::Intercept(Some(action))
                                }
                                None => FilterResult::Forward,
                            }
                        },
                    );
                if let Some(Some(action)) = action {
                    self.run_action(action);
                }
            }
            InputEvent::PointerMotion { .. } => {}
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let output = self.space.outputs().next().unwrap();

                let output_geo = self.space.output_geometry(output).unwrap();

                let pos = event.position_transformed(output_geo.size) + output_geo.loc.to_f64();

                let serial = SERIAL_COUNTER.next_serial();

                let pointer = self.seat.get_pointer().unwrap();

                let under = self.surface_under(pos);

                pointer.motion(
                    self,
                    under,
                    &MotionEvent {
                        location: pos,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerButton { event, .. } => {
                let pointer = self.seat.get_pointer().unwrap();
                let keyboard = self.seat.get_keyboard().unwrap();

                let serial = SERIAL_COUNTER.next_serial();

                let button = event.button_code();

                let button_state = event.state();

                if ButtonState::Pressed == button_state && !pointer.is_grabbed() {
                    if let Some((window, _loc)) = self
                        .space
                        .element_under(pointer.current_location())
                        .map(|(w, l)| (w.clone(), l))
                    {
                        self.space.raise_element(&window, true);

                        // Alt + clic gauche : déplacer la fenêtre, comme dans Window Maker.
                        if button == BTN_LEFT && keyboard.modifier_state().alt {
                            if let Some(initial_window_location) =
                                self.space.element_location(&window)
                            {
                                let grab = MoveSurfaceGrab {
                                    start_data: PointerGrabStartData {
                                        focus: None,
                                        button,
                                        location: pointer.current_location(),
                                    },
                                    window: window.clone(),
                                    initial_window_location,
                                };
                                pointer.set_grab(self, grab, serial, Focus::Clear);
                            }
                        }
                        keyboard.set_focus(
                            self,
                            Some(window.toplevel().unwrap().wl_surface().clone()),
                            serial,
                        );
                        self.space.elements().for_each(|window| {
                            window.toplevel().unwrap().send_pending_configure();
                        });
                    } else {
                        self.space.elements().for_each(|window| {
                            window.set_activated(false);
                            window.toplevel().unwrap().send_pending_configure();
                        });
                        keyboard.set_focus(self, Option::<WlSurface>::None, serial);
                    }
                };

                pointer.button(
                    self,
                    &ButtonEvent {
                        button,
                        state: button_state,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerAxis { event, .. } => {
                let source = event.source();

                let horizontal_amount = event.amount(Axis::Horizontal).unwrap_or_else(|| {
                    event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.
                });
                let vertical_amount = event.amount(Axis::Vertical).unwrap_or_else(|| {
                    event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.
                });
                let horizontal_amount_discrete = event.amount_v120(Axis::Horizontal);
                let vertical_amount_discrete = event.amount_v120(Axis::Vertical);

                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                if horizontal_amount != 0.0 {
                    frame = frame.value(Axis::Horizontal, horizontal_amount);
                    if let Some(discrete) = horizontal_amount_discrete {
                        frame = frame.v120(Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical_amount != 0.0 {
                    frame = frame.value(Axis::Vertical, vertical_amount);
                    if let Some(discrete) = vertical_amount_discrete {
                        frame = frame.v120(Axis::Vertical, discrete as i32);
                    }
                }

                if source == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) {
                        frame = frame.stop(Axis::Horizontal);
                    }
                    if event.amount(Axis::Vertical) == Some(0.0) {
                        frame = frame.stop(Axis::Vertical);
                    }
                }

                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}
