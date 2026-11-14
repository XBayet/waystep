use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{keysyms, FilterResult},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};
use waystep_config::Action;

use crate::{binds, shell::Target, state::Waystep};

/// Codes evdev des boutons.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// Ce que le filtre clavier a intercepté.
enum KeyOutcome {
    Action(Action, waystep_config::Modifiers),
    /// Sélecteur de fenêtres : valider, annuler, ou avancer.
    SwitcherCommit,
    SwitcherCancel,
    /// Touche destinée au menu ouvert (keysym).
    Menu(u32),
}

impl Waystep {
    /// Ramène une position dans l'union des sorties (le pointeur ne sort pas de l'écran).
    pub fn clamp_to_outputs(&self, pos: Point<f64, Logical>) -> Point<f64, Logical> {
        let rects: Vec<_> = self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .collect();
        if rects.iter().any(|r| r.to_f64().contains(pos)) || rects.is_empty() {
            return pos;
        }
        // Point le plus proche dans la sortie la plus proche.
        rects
            .iter()
            .map(|r| {
                let r = r.to_f64();
                let x = pos.x.clamp(r.loc.x, r.loc.x + r.size.w - 1.0);
                let y = pos.y.clamp(r.loc.y, r.loc.y + r.size.h - 1.0);
                Point::from((x, y))
            })
            .min_by(|a, b| {
                let da = (a.x - pos.x).powi(2) + (a.y - pos.y).powi(2);
                let db = (b.x - pos.x).powi(2) + (b.y - pos.y).powi(2);
                da.total_cmp(&db)
            })
            .unwrap_or(pos)
    }

    /// Exécute une action de raccourci.
    pub fn run_action(&mut self, action: Action) {
        match action {
            Action::Terminal => {
                let cmd = self.config.terminal.clone();
                crate::spawn(&cmd);
            }
            Action::Spawn(cmd) => {
                crate::spawn(&cmd);
            }
            Action::Close => match self.focused_window() {
                Some(w) => crate::shell::close_window(&w),
                None => tracing::debug!("close : aucune fenêtre n'a le focus"),
            },
            Action::Quit => self.loop_signal.stop(),
            Action::Maximize => {
                if let Some(w) = self.focused_window() {
                    let on = !crate::shell::window_data(&w).borrow().maximized;
                    self.set_maximized(&w, on);
                }
            }
            Action::Fullscreen => {
                if let Some(w) = self.focused_window() {
                    let on = crate::shell::window_data(&w).borrow().fullscreen.is_none();
                    self.set_fullscreen(&w, on, None);
                }
            }
            Action::Miniaturize => {
                if let Some(w) = self.focused_window() {
                    self.miniaturize(&w, smithay::utils::SERIAL_COUNTER.next_serial());
                }
            }
            Action::Workspace(i) => self.switch_workspace(i),
            Action::MoveToWorkspace(i) => {
                if let Some(w) = self.focused_window() {
                    self.move_to_workspace(&w, i);
                }
            }
            Action::WorkspaceNext => self.switch_workspace_relative(1),
            Action::WorkspacePrevious => self.switch_workspace_relative(-1),
            Action::Snap(zone) => {
                if let Some(w) = self.focused_window() {
                    // La même zone une seconde fois : la fenêtre est libérée.
                    let again = crate::shell::window_data(&w).borrow().snap == Some(zone);
                    self.set_snap(&w, (!again).then_some(zone));
                }
            }
            // Sans modificateur (IPC, coin actif) : choix immédiat.
            Action::FocusNext => self.switch_window(true, Default::default()),
            Action::KeepOnTop | Action::KeepAtBottom | Action::Omnipresent => {
                if let Some(w) = self.focused_window() {
                    match action {
                        Action::KeepOnTop => self.set_stacking(&w, 1),
                        Action::KeepAtBottom => self.set_stacking(&w, -1),
                        _ => self.toggle_omnipresent(&w),
                    }
                }
            }
            Action::FocusPrevious => self.switch_window(false, Default::default()),
            Action::Restore => {
                if let Some(w) = self.focused_window() {
                    self.restore_window(&w);
                }
            }
        }
    }

    /// Boutons et menus de Waystep. Renvoie `true` si le bouton est consommé.
    fn menu_button(&mut self, button: u32, state: ButtonState) -> bool {
        let Some(pos) = self.seat.get_pointer().map(|p| p.current_location()) else {
            return false;
        };
        if state == ButtonState::Released {
            if !self.menu_buttons.remove(&button) {
                return false;
            }
            if self.menu_open() {
                // Relâcher le bouton qui a ouvert le menu sans avoir bougé ne
                // choisit rien : le menu, recadré dans l'écran, peut s'être
                // ouvert avec une entrée sous le pointeur.
                let still = self
                    .menu_open_pos
                    .take()
                    .is_some_and(|o| (o.x - pos.x).abs() < 4.0 && (o.y - pos.y).abs() < 4.0);
                if !still {
                    self.menu_release(pos);
                }
            }
            return true;
        }
        if self.menu_open() {
            self.menu_open_pos = None;
            self.menu_press(pos);
            self.menu_buttons.insert(button);
            return true;
        }
        let menu = match (button, self.target_at(pos)) {
            (BTN_RIGHT, Target::Background) => self.root_menu(),
            (BTN_MIDDLE, Target::Background) => self.window_list_menu(),
            // Un fond d'écran layer-shell se comporte comme le bureau.
            (BTN_RIGHT | BTN_MIDDLE, Target::Layer(placed))
                if placed.layer.layer()
                    == smithay::wayland::shell::wlr_layer::Layer::Background =>
            {
                if button == BTN_RIGHT {
                    self.root_menu()
                } else {
                    self.window_list_menu()
                }
            }
            (BTN_RIGHT, Target::DockTile(i)) if self.dock.get(i).is_some_and(|t| t.clip) => {
                self.workspaces_menu()
            }
            (BTN_RIGHT, Target::DockTile(i)) if i >= crate::dock::FIRST_LAUNCHER => {
                self.dock_tile_menu(i)
            }
            (BTN_RIGHT, Target::Row(row, k)) => match self.row_item_menu(row, k) {
                Some(menu) => menu,
                None => return false,
            },
            (BTN_RIGHT, Target::App(j)) => match self.app_icon_menu(j) {
                Some(menu) => menu,
                None => return false,
            },
            (BTN_RIGHT, Target::Window(window, part)) if part != crate::shell::Part::Content => {
                self.focus_window(Some(&window), SERIAL_COUNTER.next_serial());
                self.window_menu(&window)
            }
            _ => return false,
        };
        self.open_menu(menu, pos);
        self.menu_open_pos = Some(pos);
        self.menu_buttons.insert(button);
        true
    }

    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        if matches!(
            event,
            InputEvent::Keyboard { .. }
                | InputEvent::PointerMotion { .. }
                | InputEvent::PointerMotionAbsolute { .. }
                | InputEvent::PointerButton { .. }
                | InputEvent::PointerAxis { .. }
        ) {
            self.notify_activity();
        }
        match event {
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let keycode = event.key_code();
                let key_state = event.state();

                let Some(keyboard) = self.seat.get_keyboard() else {
                    return;
                };
                let action = keyboard.input::<Option<KeyOutcome>, _>(
                    self,
                    keycode,
                    key_state,
                    serial,
                    time,
                    |state, mods, handle| {
                        if key_state == KeyState::Released {
                            // Sélecteur ouvert : relâcher ses modificateurs valide le choix.
                            let commit = state.switcher.as_ref().is_some_and(|s| {
                                !((s.mods.alt && mods.alt)
                                    || (s.mods.ctrl && mods.ctrl)
                                    || (s.mods.logo && mods.logo))
                            });
                            if commit {
                                state.suppressed_keys.remove(&keycode);
                                return FilterResult::Intercept(Some(KeyOutcome::SwitcherCommit));
                            }
                            // Le relâchement d'une touche interceptée ne doit pas atteindre le client.
                            if state.suppressed_keys.remove(&keycode) {
                                return FilterResult::Intercept(None);
                            }
                            return FilterResult::Forward;
                        }
                        // Ctrl+Alt+F1…F12 : changement de console virtuelle (backend TTY).
                        let sym = handle.modified_sym().raw();
                        // Session verrouillée : aucun raccourci, tout va à
                        // la surface de verrouillage.
                        if state.is_locked() {
                            return FilterResult::Forward;
                        }
                        // Un menu ouvert prend toutes les touches.
                        if state.menu_open() {
                            state.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(Some(KeyOutcome::Menu(sym)));
                        }
                        if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12)
                            .contains(&sym)
                        {
                            state.pending_vt =
                                Some((sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32);
                            state.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(None);
                        }
                        let found = binds::find(
                            &state.binds,
                            mods,
                            handle.raw_latin_sym_or_raw_current_sym(),
                        );
                        let held = waystep_config::Modifiers {
                            logo: mods.logo,
                            ctrl: mods.ctrl,
                            alt: mods.alt,
                            shift: false,
                        };
                        // Sélecteur ouvert : il prend toutes les touches.
                        if state.switcher.is_some() {
                            state.suppressed_keys.insert(keycode);
                            let outcome = match (found, sym) {
                                (Some(a @ (Action::FocusNext | Action::FocusPrevious)), _) => {
                                    KeyOutcome::Action(a, held)
                                }
                                (_, keysyms::KEY_Escape) => KeyOutcome::SwitcherCancel,
                                (_, keysyms::KEY_Return | keysyms::KEY_KP_Enter) => {
                                    KeyOutcome::SwitcherCommit
                                }
                                _ => return FilterResult::Intercept(None),
                            };
                            return FilterResult::Intercept(Some(outcome));
                        }
                        match found {
                            Some(action) => {
                                state.suppressed_keys.insert(keycode);
                                FilterResult::Intercept(Some(KeyOutcome::Action(action, held)))
                            }
                            None => FilterResult::Forward,
                        }
                    },
                );
                match action {
                    Some(Some(KeyOutcome::Action(Action::FocusNext, mods))) => {
                        self.switch_window(true, mods)
                    }
                    Some(Some(KeyOutcome::Action(Action::FocusPrevious, mods))) => {
                        self.switch_window(false, mods)
                    }
                    Some(Some(KeyOutcome::Action(action, _))) => self.run_action(action),
                    Some(Some(KeyOutcome::SwitcherCommit)) => self.switcher_commit(),
                    Some(Some(KeyOutcome::SwitcherCancel)) => self.switcher_cancel(),
                    Some(Some(KeyOutcome::Menu(sym))) => self.menu_key(sym),
                    _ => {}
                }
            }
            InputEvent::PointerMotion { event, .. } => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                let serial = SERIAL_COUNTER.next_serial();
                let delta = event.delta();
                let pos = self.clamp_to_outputs(pointer.current_location() + delta);
                let under = self.surface_under(pos);
                pointer.motion(
                    self,
                    under.clone(),
                    &MotionEvent {
                        location: pos,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.relative_motion(
                    self,
                    under,
                    &RelativeMotionEvent {
                        delta,
                        delta_unaccel: event.delta_unaccel(),
                        utime: event.time(),
                    },
                );
                pointer.frame(self);
                if self.menu_open() {
                    self.menu_hover(pos);
                }
                self.pointer_moved(pos);
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                // Sans écran (tous débranchés), il n'y a rien à pointer.
                let (Some(output), Some(pointer)) = (
                    self.space.outputs().next().cloned(),
                    self.seat.get_pointer(),
                ) else {
                    return;
                };
                let Some(mode) = output.current_mode() else {
                    return;
                };
                // Pixel du périphérique (sortie non tournée) → espace global,
                // rotation de la sortie comprise.
                let px = event.position_transformed((mode.size.w, mode.size.h).into());
                let Some(pos) = self.absolute_to_global(&output, (px.x, px.y).into()) else {
                    return;
                };

                let serial = SERIAL_COUNTER.next_serial();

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
                if self.menu_open() {
                    self.menu_hover(pos);
                }
                self.pointer_moved(pos);
            }
            InputEvent::PointerButton { event, .. } => {
                // Un clic efface la bulle d'aide (elle reviendra au survol).
                self.hide_balloon();
                let (Some(pointer), Some(keyboard)) =
                    (self.seat.get_pointer(), self.seat.get_keyboard())
                else {
                    return;
                };
                // Un menu ouvert (grab) intercepte le clic ; s'il le ferme, le
                // clic est ensuite traité comme un clic ordinaire (plus bas).
                let grabbed_before = pointer.is_grabbed();

                let serial = SERIAL_COUNTER.next_serial();

                let button = event.button_code();

                let button_state = event.state();

                // Session verrouillée : le clic va tel quel à la surface de verrouillage.
                if self.is_locked() {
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
                    return;
                }

                // Menus de Waystep : ni l'appui ni le relâchement n'atteignent les clients.
                if !pointer.is_grabbed() && self.menu_button(button, button_state) {
                    pointer.frame(self);
                    self.refresh_pointer_focus();
                    return;
                }

                if ButtonState::Pressed == button_state && !pointer.is_grabbed() {
                    let pos = pointer.current_location();
                    let alt = keyboard.modifier_state().alt;
                    match self.target_at(pos) {
                        // Alt + clic gauche n'importe où sur une fenêtre : la déplacer.
                        Target::Window(window, _) if button == BTN_LEFT && alt => {
                            self.focus_window(Some(&window), serial);
                            self.start_move(window, pos, button, serial);
                        }
                        _ if button == BTN_LEFT => {
                            self.handle_left_press(pos, button, serial);
                        }
                        Target::Window(window, _) => self.focus_window(Some(&window), serial),
                        _ => {}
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
                // Le clic vient de fermer un menu en sortant de son application :
                // la fenêtre cliquée prend le focus, comme pour un clic ordinaire.
                if grabbed_before && !pointer.is_grabbed() && button_state == ButtonState::Pressed {
                    if let Target::Window(window, _) = self.target_at(pointer.current_location()) {
                        self.focus_window(Some(&window), serial);
                    }
                }
                pointer.frame(self);
            }
            InputEvent::PointerAxis { event, .. } => {
                let source = event.source();
                // Molette sur un menu de Waystep : il défile.
                if self.menu_open() {
                    // Un cran de molette (120 en v120) = une entrée.
                    let amount = event
                        .amount_v120(Axis::Vertical)
                        .map(|v| v / 120.0 * 15.0)
                        .or_else(|| event.amount(Axis::Vertical))
                        .unwrap_or(0.0);
                    if let Some(pos) = self.seat.get_pointer().map(|p| p.current_location()) {
                        if self.menu_wheel(pos, amount) {
                            return;
                        }
                    }
                }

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

                if let Some(pointer) = self.seat.get_pointer() {
                    pointer.axis(self, frame);
                    pointer.frame(self);
                }
            }
            _ => {}
        }
    }
}
