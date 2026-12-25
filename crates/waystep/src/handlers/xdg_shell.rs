//! `xdg_shell`: application windows (`xdg_toplevel`) and menus
//! (`xdg_popup`).
//!
//! # Place in the whole
//!
//! `xdg_shell` is the protocol through which a Wayland surface becomes an
//! ordinary window (title, maximize, fullscreen, minimize…) or a menu
//! attached to another surface. This file implements [`XdgShellHandler`]
//! following the delegation model described in `handlers/mod.rs`; the
//! placement and state decisions are made elsewhere (`layout.rs`,
//! `shell.rs`), this file only translates client requests into calls to
//! those functions.
//!
//! The dialogue follows a *configure / ack / commit* pattern: the
//! compositor proposes a state (size, maximized…) with a `configure`, the
//! client accepts it, draws, then validates with a `commit`. The functions
//! `with_pending_state` + `send_pending_configure` prepare and then send
//! that proposal.
//!
//! Moves and resizes requested by the client (click in a title bar drawn by
//! the application) start a pointer *grab* defined in `grabs/`: as long as
//! it lasts, every mouse movement is sent to it instead of going to the
//! clients.
//!
//! # Rust notions met here
//!
//! - `let (Some(a), Some(b)) = (…, …) else { return; }`: a pattern on a
//!   pair, requiring both values to be present.
//! - `match` on an `enum` (`PopupKind::Xdg`, `PopupKind::InputMethod`):
//!   every variant is handled; the compiler rejects a `match` that forgets
//!   one.
//! - `let _ = …;`: deliberately ignore a result (here an inconsequential
//!   error), which silences the compiler's warning.
//! - Visibility: `fn check_grab` (private to the module) versus
//!   `pub fn handle_commit` (called from `compositor.rs`).

use smithay::{
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKeyboardGrab, PopupKind,
        PopupManager, PopupPointerGrab, PopupUngrabStrategy, Space, Window,
    },
    input::{
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            protocol::{wl_output, wl_seat, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::{IsAlive, Rectangle, Serial, SERIAL_COUNTER},
    wayland::shell::xdg::{
        PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
    },
};

use crate::{
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
    shell::toplevel_surface,
    Waystep,
};

/// Waystep's reactions to `xdg_shell` windows and menus.
impl XdgShellHandler for Waystep {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    /// An application creates a window. It has neither content nor size
    /// yet: we add it to the space (`Space`, the set of displayed windows
    /// with their positions) and wait for its first commit.
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        // Largest size that keeps the frame on screen, announced in the
        // first configure (`configure_bounds`, xdg-shell v4).
        let bounds = self.new_window_bounds();
        surface.with_pending_state(|state| state.bounds = bounds);
        let window = Window::new_wayland_window(surface);
        // Provisional position: the real place is chosen when it is first
        // displayed, once the window's size is known.
        let title = self.theme.title_height.round() as i32;
        self.space.map_element(window, (48, 48 + title), false);

        // Like Window Maker, the new window will receive focus when it is first displayed.
        // (see `handlers/compositor.rs`, `commit`).
        self.pending_focus.push(wl_surface);
    }

    /// A menu is created: we fit it into the screen and hand it over to
    /// Smithay's `PopupManager`, which tracks the tree of nested menus.
    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    /// The client asks to reposition an existing menu (new *positioner*, the
    /// placement rules relative to the parent). `token` identifies the
    /// request in the `repositioned` answer.
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    /// The window is destroyed by its client: we forget it everywhere it may
    /// be (waiting for focus, miniaturized, on another workspace, on
    /// screen).
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        // Step 1: side lists.
        self.pending_focus.retain(|s| *s != wl_surface);
        self.miniaturized
            .retain(|m| toplevel_surface(&m.window).as_ref() != Some(&wl_surface));
        self.forget_hidden_window(&wl_surface);
        // Step 2: displayed window. If it is not on screen, nothing more to
        // do.
        let Some(window) = self.window_for(&wl_surface) else {
            return;
        };
        // Did it have keyboard focus? (An already dead focus counts too: the
        // client may have destroyed the surface before the window object.)
        let had_focus = self
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| f.surface().as_ref() == Some(&wl_surface) || !f.alive());
        self.space.unmap_elem(&window);
        // Like Window Maker: focus moves to the highest remaining window.
        if had_focus {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer_focus();
    }

    // The following state requests (maximize, fullscreen, minimize) only
    // concern displayed windows; the others are ignored.

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.set_maximized(&window, true);
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.set_maximized(&window, false);
        }
    }

    /// Fullscreen, on the output requested by the client if it names one.
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        output: Option<wl_output::WlOutput>,
    ) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            let output = output.as_ref().and_then(Output::from_resource);
            self.set_fullscreen(&window, true, output);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.set_fullscreen(&window, false, None);
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        // "Minimize" button of applications that draw their own decorations.
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.miniaturize(&window, SERIAL_COUNTER.next_serial());
        }
    }

    /// The client asks for an interactive move (press in its own title
    /// bar). Accepted only if the button is still held (see
    /// [`check_grab`]); we then start the move grab.
    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            // A request for a window that is not displayed (miniaturized…) is ignored:
            // a client must not be able to bring the compositor down.
            let (Some(pointer), Some(window)) = (seat.get_pointer(), self.window_for(wl_surface))
            else {
                return;
            };
            // Fullscreen: no move (see `shell.rs`).
            if !self.can_move_or_resize(&window, true) {
                return;
            }
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };

            let grab = MoveSurfaceGrab::new(start_data, window, initial_window_location);

            // `Focus::Clear`: during the grab, no client has pointer focus.
            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    /// The client asks for an interactive resize by the edge `edges`. Same
    /// check as for moving; in addition the window is told that it enters
    /// the "Resizing" state.
    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();
        tracing::debug!(?edges, ?serial, "client resize request");

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let (Some(pointer), Some(window)) = (seat.get_pointer(), self.window_for(wl_surface))
            else {
                tracing::debug!("resize request ignored: window not displayed");
                return;
            };
            if !self.can_move_or_resize(&window, false) {
                tracing::debug!("resize request ignored: fullscreen window");
                return;
            }
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };
            let initial_window_size = window.geometry().size;

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });

            surface.send_pending_configure();

            // `edges.into()` converts the protocol's edge into Waystep's
            // `ResizeEdge`, thanks to the `impl From` in
            // `grabs/resize_grab.rs`.
            let grab = ResizeSurfaceGrab::start(
                start_data,
                window,
                edges.into(),
                Rectangle::new(initial_window_location, initial_window_size),
            );

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    /// An application's menu or drop-down list: while it is open, the
    /// keyboard is reserved for it and a click outside the application
    /// closes it.
    ///
    /// The protocol only accepts such a grab in response to a recent user
    /// action, identified by `serial`; if it does not match the current
    /// grab, the menu is closed right away.
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Self>::from_resource(&seat) else {
            return;
        };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        // Only displayed windows (and later layer-shell surfaces) may open a
        // menu with a grab.
        // Locked session: no menu may take the keyboard (the password input
        // would go to the client).
        if self.is_locked() || !self.can_grab_popup(&root) {
            let _ = PopupManager::dismiss_popup(&root, &kind);
            return;
        }
        let Ok(mut grab) = self.popups.grab_popup(root.into(), kind, &seat, serial) else {
            return;
        };
        // Keyboard: another grab is active and this menu is not its
        // continuation (neither the same serial nor the parent menu's)? We
        // give up. Otherwise the menu takes focus and the keyboard grab.
        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        // Pointer: same rule; `Focus::Keep` leaves the pointer on the
        // surface it is on.
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }
}

// Xdg Shell
// Generates the `Dispatch` impls of `xdg_wm_base`, `xdg_surface`,
// `xdg_toplevel`, `xdg_popup`, `xdg_positioner` (see `handlers/mod.rs`).
delegate_xdg_shell!(Waystep);

/// Checks that a move or resize request does answer an ongoing press on a
/// surface of the same client, and returns the start data of the button's
/// implicit grab.
///
/// When a button is pressed, Smithay opens a "click" grab that sends events
/// to the pressed surface until release. A client can only request a move
/// during that grab, with its serial; this prevents an application from
/// seizing the pointer at any time.
fn check_grab(
    seat: &Seat<Waystep>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<PointerGrabStartData<Waystep>> {
    let pointer = seat.get_pointer()?;

    // Check that this surface has a click grab.
    if !pointer.has_grab(serial) {
        tracing::debug!(
            ?serial,
            "move/resize request refused: no pointer grab with that serial"
        );
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let Some((focus, _)) = start_data.focus.as_ref() else {
        tracing::debug!("move/resize request refused: the grab has no focus");
        return None;
    };
    // If the focus was for a different surface, ignore the request.
    // (In practice we compare clients: a subsurface of the same client is
    // enough.)
    if !smithay::wayland::seat::WaylandFocus::same_client_as(focus, &surface.id()) {
        tracing::debug!("move/resize request refused: the grab belongs to another client");
        return None;
    }

    Some(start_data)
}

/// Should be called on `WlSurface::commit`
///
/// Sends the first `configure` of a window or a menu on its first commit:
/// the protocol wants the client to have validated its role before it
/// receives its initial state. Called by `handlers/compositor.rs` for every
/// commit.
pub fn handle_commit(popups: &mut PopupManager, space: &Space<Window>, surface: &WlSurface) {
    // Handle toplevel commits.
    // `filter_map` keeps the Wayland windows (X11 windows have no
    // `toplevel()`) and extracts their `xdg_toplevel` object.
    if let Some(toplevel) = space
        .elements()
        .filter_map(|w| w.toplevel())
        .find(|t| t.wl_surface() == surface)
    {
        if !toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }

    // Handle popup commits.
    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    if let Err(err) = xdg.send_configure() {
                        tracing::warn!(?err, "initial configure of a popup");
                    }
                }
            }
            // Input method popups: nothing to configure here.
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

/// Helpers specific to application menus.
impl Waystep {
    /// May the root surface of a menu take its grab?
    fn can_grab_popup(&self, root: &WlSurface) -> bool {
        self.window_for(root).is_some() || self.placed_layer_for(root).is_some()
    }

    /// Fits a menu so that it stays within the screen.
    ///
    /// Smithay knows how to move or flip a menu according to the rules of
    /// its *positioner* (`get_unconstrained_geometry`), provided it is given
    /// the allowed area in the parent window's coordinate system. The
    /// computation below performs that change of coordinates.
    pub fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self.window_for(&root) else {
            // Menu of a layer-shell bar: constrained to the bar's output.
            if let Some(mut target) = self.layer_popup_target(&root) {
                target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
                popup.with_pending_state(|state| {
                    state.geometry = state.positioner.get_unconstrained_geometry(target);
                });
            }
            return;
        };
        // Output that contains the window, failing that the first one.
        let Some(window_geo) = self.space.element_geometry(&window) else {
            return;
        };
        let Some(output_geo) = self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .find(|g| g.overlaps(window_geo))
            .or_else(|| self.primary_output_geometry())
        else {
            return;
        };

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
