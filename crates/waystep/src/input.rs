//! Keyboard and mouse input: shortcuts, Waystep's menus, then forwarding to
//! clients.
//!
//! # Place in the whole
//!
//! The backends (`udev.rs` with libinput on a console, `winit.rs` in nested
//! mode) read the devices and pass each raw event to
//! [`Waystep::process_input_event`]. That function decides, in order:
//!
//! - whether the event is for Waystep itself (keyboard shortcut, desktop or
//!   tile menu, window switcher, click on a frame or on the dock, see
//!   `shell.rs`, `menu.rs`, `switcher.rs`);
//! - otherwise, it hands it to Smithay's *seat* (`keyboard.input`,
//!   `pointer.motion`, `pointer.button`…), which sends it to the client that
//!   has focus, or to the current *grab* (window move, application
//!   menu…).
//!
//! The *serial* (`SERIAL_COUNTER.next_serial()`) is an increasing number
//! attached to every forwarded event; clients send it back in their
//! requests (move the window, open a menu) to prove that they answer a
//! recent user action.
//!
//! Locked session (`handlers/session.rs`): no shortcut and no menu,
//! everything goes to the lock screen.
//!
//! # Rust notions met here
//!
//! - Generic `process_input_event<I: InputBackend>`: the same function
//!   serves both backends; `I` is the backend type, constrained by the
//!   `InputBackend` trait.
//! - `match` with advanced patterns: several variants joined with `|`,
//!   `if` guards, binding `a @ (…)` that names the matched value, ranges
//!   (`KEY_XF86Switch_VT_1..=KEY_XF86Switch_VT_12`).
//! - `matches!(value, pattern)`: true if the value matches the pattern.
//! - Closure passed to `keyboard.input`: Smithay calls it in the middle of
//!   processing the key, with the state and the modifiers, and it returns
//!   whether to intercept the key or forward it.
//! - `Option<Option<T>>`: the result of `keyboard.input` is `None` if the
//!   key was forwarded, `Some(x)` if it was intercepted, and `x` is itself
//!   an `Option` (intercepted with or without an action).

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{keysyms, FilterResult},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    utils::Rectangle,
    utils::{Logical, Point, SERIAL_COUNTER},
};
use waystep_config::Action;

use crate::{binds, shell::Target, state::Waystep};

/// evdev button codes.
///
/// evdev is the Linux kernel's interface for input devices; these values
/// come from `linux/input-event-codes.h`.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// What the keyboard filter intercepted.
///
/// The filter of `keyboard.input` only decides; the action is run
/// afterwards, once Smithay has released the keyboard (see
/// `process_input_event`).
enum KeyOutcome {
    Action(Action, waystep_config::Modifiers),
    /// Window switcher: commit, cancel, or advance.
    SwitcherCommit,
    SwitcherCancel,
    /// Key intended for the open menu (keysym).
    Menu(u32),
    /// Key for the keyboard move/resize mode: keysym, Ctrl, Shift.
    KeyMove(u32, bool, bool),
    /// Key for the text prompt: keysym and the character it produces.
    Prompt(u32, Option<char>),
}

/// Input processing.
impl Waystep {
    /// Brings a position back inside the union of the outputs (the pointer does not leave the screen).
    ///
    /// Since screens may have different sizes, the union is not a rectangle:
    /// we look for the closest point in each output and keep the closest of
    /// all. Without any output, the position is left unchanged.
    pub fn clamp_to_outputs(&self, pos: Point<f64, Logical>) -> Point<f64, Logical> {
        let rects: Vec<_> = self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .collect();
        if rects.iter().any(|r| r.to_f64().contains(pos)) || rects.is_empty() {
            return pos;
        }
        // Closest point in the closest output.
        rects
            .iter()
            .map(|r| {
                let r = r.to_f64();
                let x = pos.x.clamp(r.loc.x, r.loc.x + r.size.w - 1.0);
                let y = pos.y.clamp(r.loc.y, r.loc.y + r.size.h - 1.0);
                Point::from((x, y))
            })
            // `total_cmp` compares two floats with a total order (`f64`
            // values have no total order because of NaN, hence this detour).
            .min_by(|a, b| {
                let da = (a.x - pos.x).powi(2) + (a.y - pos.y).powi(2);
                let db = (b.x - pos.x).powi(2) + (b.y - pos.y).powi(2);
                da.total_cmp(&db)
            })
            .unwrap_or(pos)
    }

    /// Runs a shortcut action.
    ///
    /// Called for keyboard shortcuts, but also by the menus (`menu.rs`) and
    /// the hot corners (`hover.rs`). Actions on "the window" target the one
    /// that has focus and do nothing if there is none. The `match` must
    /// cover every variant of `Action`: adding one in `waystep-config`
    /// without handling it here breaks the build.
    pub fn run_action(&mut self, action: Action) {
        match action {
            Action::Terminal => {
                let cmd = self.config.terminal_command().command;
                crate::spawn(&cmd);
            }
            Action::Spawn(cmd) => {
                crate::spawn(&cmd);
            }
            Action::Close => match self.focused_window() {
                Some(w) => crate::shell::close_window(&w),
                None => tracing::debug!("close: no window has the focus"),
            },
            // `quit` carries the "save on exit" preference.
            Action::Quit => self.quit(),
            Action::Maximize => {
                if let Some(w) = self.focused_window() {
                    let on = !crate::shell::window_data(&w).borrow().maximized;
                    self.set_maximized(&w, on);
                }
            }
            Action::MoveResize => {
                if let Some(w) = self.focused_window() {
                    self.start_key_move(&w);
                }
            }
            Action::MaximizeVertical | Action::MaximizeHorizontal => {
                if let Some(w) = self.focused_window() {
                    let axis = if action == Action::MaximizeVertical {
                        crate::layout::MaxAxis::Vertical
                    } else {
                        crate::layout::MaxAxis::Horizontal
                    };
                    self.toggle_axis_maximized(&w, axis);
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
                    // The same zone a second time: the window is released.
                    let again = crate::shell::window_data(&w).borrow().snap == Some(zone);
                    self.set_snap(&w, (!again).then_some(zone));
                }
            }
            // Without a modifier (IPC, hot corner): immediate choice.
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
            Action::Suspend => self.power(crate::session::PowerVerb::Suspend),
            Action::Hibernate => self.power(crate::session::PowerVerb::Hibernate),
            Action::Reboot => self.power(crate::session::PowerVerb::Reboot),
            Action::PowerOff => self.power(crate::session::PowerVerb::PowerOff),
        }
    }

    /// Waystep's buttons and menus. Returns `true` if the button is
    /// consumed.
    ///
    /// Three situations: release of a button that opened or operated a menu
    /// (choice of the entry under the pointer); press while a menu is open
    /// (the menu handles it); right or middle press on an element that has a
    /// menu (desktop, tile, appicon, window frame), which opens that menu.
    /// `menu_buttons` remembers the consumed buttons, so that their release
    /// is consumed too.
    fn menu_button(&mut self, button: u32, state: ButtonState) -> bool {
        let Some(pos) = self.seat.get_pointer().map(|p| p.current_location()) else {
            return false;
        };
        // Case 1: release.
        if state == ButtonState::Released {
            if !self.menu_buttons.remove(&button) {
                return false;
            }
            if self.menu_open() {
                // Releasing the button that opened the menu without having
                // moved chooses nothing: the menu, fitted into the screen,
                // may have opened with an entry under the pointer.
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
        // Case 2: press, menu already open.
        if self.menu_open() {
            self.menu_open_pos = None;
            self.menu_press(pos);
            self.menu_buttons.insert(button);
            return true;
        }
        // Case 3: press elsewhere. The menu depends on the button and on the
        // element under the pointer (`target_at`, `shell.rs`);
        // `_ => return false` lets every other click through.
        let target = self.target_at(pos);
        tracing::debug!(button, ?target, "press outside a menu");
        let menu = match (button, target) {
            (BTN_RIGHT, Target::Background) => self.root_menu(),
            (BTN_MIDDLE, Target::Background) => self.window_list_menu(),
            // A layer-shell wallpaper behaves like the desktop.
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
            (BTN_RIGHT, Target::DesktopIcon(i)) => self.desktop_icon_menu(i),
            (BTN_RIGHT, Target::App(j)) => match self.app_icon_menu(j) {
                Some(menu) => menu,
                None => return false,
            },
            // (Alt + right drag resizes instead, see the press handling.)
            (BTN_RIGHT, Target::Window(window, part))
                if part != crate::shell::Part::Content
                    && !self
                        .seat
                        .get_keyboard()
                        .is_some_and(|k| k.modifier_state().alt) =>
            {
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

    /// Entry point of every input event, called by the backends for each
    /// event read.
    ///
    /// Events not handled here (touch, tablet, gestures, device added…) are
    /// ignored (`_ => {}`).
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        // Any user action postpones going idle (`ext-idle-notify`, see
        // `handlers/session.rs`).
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
            // --- Keyboard --------------------------------------------------
            // Smithay updates the keyboard state (modifiers, xkb layout),
            // then calls the filter closure. It returns `Intercept(x)` to
            // keep the key (the client does not see it) or `Forward` to pass
            // it to the client that has focus. A key intercepted on press is
            // recorded in `suppressed_keys`, so that its release is
            // intercepted too.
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
                        // Step 1: key release.
                        if key_state == KeyState::Released {
                            // Switcher open: releasing its modifiers commits the choice.
                            let commit = state.switcher.as_ref().is_some_and(|s| {
                                !((s.mods.alt && mods.alt)
                                    || (s.mods.ctrl && mods.ctrl)
                                    || (s.mods.logo && mods.logo))
                            });
                            if commit {
                                state.suppressed_keys.remove(&keycode);
                                return FilterResult::Intercept(Some(KeyOutcome::SwitcherCommit));
                            }
                            // The release of an intercepted key must not reach the client.
                            if state.suppressed_keys.remove(&keycode) {
                                return FilterResult::Intercept(None);
                            }
                            return FilterResult::Forward;
                        }
                        // Step 2: press. `sym` is the *keysym*, the symbol
                        // produced by the key according to the layout and the
                        // modifiers (as opposed to the physical code).
                        // Ctrl+Alt+F1…F12: switch virtual console (TTY backend).
                        let sym = handle.modified_sym().raw();
                        // Locked session: no shortcut, everything goes to the
                        // lock surface.
                        if state.is_locked() {
                            return FilterResult::Forward;
                        }
                        // Text prompt (renaming a workspace): every key.
                        if state.prompt.is_some() {
                            state.suppressed_keys.insert(keycode);
                            let ch = handle.modified_sym().key_char();
                            return FilterResult::Intercept(Some(KeyOutcome::Prompt(sym, ch)));
                        }
                        // Keyboard move/resize: it takes every key.
                        if state.key_move.is_some() {
                            state.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(Some(KeyOutcome::KeyMove(
                                sym, mods.ctrl, mods.shift,
                            )));
                        }
                        // An open menu takes every key.
                        if state.menu_open() {
                            state.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(Some(KeyOutcome::Menu(sym)));
                        }
                        // The xkb layout translates Ctrl+Alt+Fn into the
                        // keysym `XF86Switch_VT_n`; the switch itself is done
                        // by the TTY backend (`pending_vt`).
                        if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12)
                            .contains(&sym)
                        {
                            state.pending_vt =
                                Some((sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32);
                            state.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(None);
                        }
                        // A configured shortcut? The lookup uses the key's
                        // Latin symbol, so that a shortcut such as Logo+T also
                        // works with a non-Latin layout (see `binds.rs`).
                        let found = binds::find(
                            &state.binds,
                            mods,
                            handle.raw_latin_sym_or_raw_current_sym(),
                        );
                        // Held modifiers, passed on to the window switcher:
                        // it commits when they are released.
                        let held = waystep_config::Modifiers {
                            logo: mods.logo,
                            ctrl: mods.ctrl,
                            alt: mods.alt,
                            shift: false,
                        };
                        // Switcher open: it takes every key.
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
                        // General case: a shortcut is intercepted, any other
                        // key goes to the client.
                        match found {
                            Some(action) => {
                                state.suppressed_keys.insert(keycode);
                                FilterResult::Intercept(Some(KeyOutcome::Action(action, held)))
                            }
                            None => FilterResult::Forward,
                        }
                    },
                );
                // Step 3: run what the filter decided, now that Smithay has
                // finished processing the key. Switching windows (and hence
                // keyboard focus) inside the filter would disturb that
                // processing.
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
                    Some(Some(KeyOutcome::Prompt(sym, ch))) => self.prompt_key(sym, ch),
                    Some(Some(KeyOutcome::KeyMove(sym, ctrl, shift))) => {
                        self.key_move_key(sym, ctrl, shift)
                    }
                    _ => {}
                }
            }
            // --- Relative motion (mouse, touchpad) -------------------------
            // The device gives a displacement; we compute the new position,
            // clamped to the screens, then the surface found there. Smithay
            // sends the client the absolute motion (`motion`) and the raw
            // relative motion (`relative_motion`, useful for games), then
            // `frame` closes the group of events.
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
                // Waystep side: menu hover, then focus on hover, hot corners
                // and help balloons (`hover.rs`).
                if self.menu_open() {
                    self.menu_hover(pos);
                }
                self.pointer_moved(pos);
            }
            // --- Absolute position (host window in nested mode, tablet) ----
            // The device is mapped to the first output.
            InputEvent::PointerMotionAbsolute { event, .. } => {
                // Without a screen (all unplugged), there is nothing to point at.
                let (Some(output), Some(pointer)) = (
                    self.space.outputs().next().cloned(),
                    self.seat.get_pointer(),
                ) else {
                    return;
                };
                let Some(mode) = output.current_mode() else {
                    return;
                };
                // Device pixel (unrotated output) → global space, including
                // the output's rotation.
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
            // --- Buttons ---------------------------------------------------
            // Order of priority: lock, Waystep's menus, clicks on Waystep's
            // elements (frames, dock, appicons), then forwarding to the
            // client.
            InputEvent::PointerButton { event, .. } => {
                // A click clears the help balloon (it will come back on hover)
                // and ends a keyboard move/resize, keeping the geometry.
                self.hide_balloon();
                self.end_key_move(true);
                // A click also cancels a workspace-name prompt.
                if self.prompt.take().is_some() {
                    crate::udev::wake(self);
                }
                let (Some(pointer), Some(keyboard)) =
                    (self.seat.get_pointer(), self.seat.get_keyboard())
                else {
                    return;
                };
                // An open menu (grab) intercepts the click; if it closes the
                // menu, the click is then handled as an ordinary click
                // (below).
                let grabbed_before = pointer.is_grabbed();

                let serial = SERIAL_COUNTER.next_serial();

                let button = event.button_code();

                let button_state = event.state();

                // Locked session: the click goes as is to the lock surface.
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

                // Waystep's menus: neither the press nor the release reaches the clients.
                if !pointer.is_grabbed() && self.menu_button(button, button_state) {
                    pointer.frame(self);
                    self.refresh_pointer_focus();
                    return;
                }

                // Press outside a grab: Waystep reacts first (focus, start of
                // a move, click on the dock…). The click is then forwarded to
                // the client in every case; if Waystep started a grab, that
                // grab receives it.
                if ButtonState::Pressed == button_state && !pointer.is_grabbed() {
                    let pos = pointer.current_location();
                    let alt = keyboard.modifier_state().alt;
                    match self.target_at(pos) {
                        // Alt + left click anywhere on a window: move it.
                        Target::Window(window, _) if button == BTN_LEFT && alt => {
                            self.focus_window(Some(&window), serial);
                            self.start_move(window, pos, button, serial);
                        }
                        // Alt + right click anywhere on a window: resize it
                        // from the nearest corner.
                        Target::Window(window, _) if button == BTN_RIGHT && alt => {
                            self.focus_window(Some(&window), serial);
                            if let Some(loc) = self.space.element_location(&window) {
                                let rect = Rectangle::new(loc, window.geometry().size);
                                let edges = crate::shell::nearest_corner(rect, pos);
                                self.start_resize(window, edges, pos, button, serial);
                            }
                        }
                        // Alt + left drag on a dock-app: move it among the
                        // dock-apps. The click does not reach it (the grab
                        // clears the pointer focus).
                        Target::DockApp(j) if button == BTN_LEFT && alt => {
                            let slot = self.dockapps.get(j).map(|d| d.slot);
                            let rect = self.dock_tile_rect(self.dock.len() + j);
                            if let (Some(slot), Some(rect)) = (slot, rect) {
                                let source = crate::dock::DragSource::DockApp(slot);
                                self.start_dock_drag(source, rect, pos, button, serial);
                            }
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
                // The click has just closed a menu by leaving its application:
                // the clicked window takes focus, as for an ordinary click.
                if grabbed_before && !pointer.is_grabbed() && button_state == ButtonState::Pressed {
                    if let Target::Window(window, _) = self.target_at(pointer.current_location()) {
                        self.focus_window(Some(&window), serial);
                    }
                }
                pointer.frame(self);
            }
            // --- Wheel and scrolling ---------------------------------------
            // A scroll event carries a continuous value (in points) and, for
            // a notched wheel, a discrete value in "v120" (120 per notch).
            // Both are forwarded to the client in an `AxisFrame`, deriving
            // one from the other when needed (one notch = 15 points).
            InputEvent::PointerAxis { event, .. } => {
                let source = event.source();
                // Wheel over a Waystep menu: it scrolls.
                if self.menu_open() {
                    // One wheel notch (120 in v120) = one entry.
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

                // Touchpad: a zero value signals that the fingers have been
                // lifted; the client is told (`stop`) so that it can start
                // kinetic scrolling if it wishes.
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
