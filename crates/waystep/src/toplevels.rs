// SPDX-License-Identifier: GPL-3.0-or-later
//! Window list for taskbars:
//! `wlr-foreign-toplevel-management-unstable-v1` (waybar, sfwbar…), with
//! activate, close, miniaturize, maximize and fullscreen, and
//! `ext-foreign-toplevel-list-v1` (read-only).
//!
//! # Place in the whole
//!
//! A taskbar is a Wayland client like any other: it cannot see the windows
//! of other applications. These two protocols give it a "handle" per
//! top-level window (**toplevel**), with title, application id, states and
//! screen; the wlr protocol additionally allows acting on the window.
//!
//! Synchronization works by comparison: `main.rs` calls
//! [`Waystep::refresh_toplevels`] on every loop iteration; it computes a
//! snapshot ([`Snapshot`]) of each window, and only what changed since the
//! previous snapshot is sent to the bars. Actions requested by the bars are
//! forwarded to the usual functions (`focus.rs`, `layout.rs`, `shell.rs`…).
//!
//! # Notions met here
//!
//! - **global / bind / handle**: the client binds the global (the
//!   "manager"); the compositor then creates one object per window for it,
//!   and sends it events terminated by `done`.
//! - **`IsAlive`**: a Smithay trait telling whether a Wayland object still
//!   exists (a client may have destroyed it in the meantime).
//! - Rust: `#[derive(PartialEq)]` to compare two snapshots, `std::mem::take`
//!   to work on a list moved out of `self`, `match` with a guard
//!   (`Some(t) if …`), `bool::then`.

use smithay::{
    delegate_foreign_toplevel_list,
    desktop::Window,
    output::Output,
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{
            protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle,
            GlobalDispatch, New, Resource,
        },
    },
    utils::{IsAlive, SERIAL_COUNTER},
    wayland::foreign_toplevel_list::{
        ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState,
    },
};

use crate::{
    shell::{title_and_app_id, toplevel_surface, window_data},
    Waystep,
};

/// Advertised wlr protocol version (version 3 adds the parent window).
const WLR_VERSION: u32 = 3;

/// What taskbars know about a window.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    title: String,
    app_id: String,
    /// wlr protocol states (maximized, minimized, activated, fullscreen).
    states: Vec<u32>,
    /// Screen the window is shown on; `None` if it is not visible (other
    /// workspace, miniaturized, hidden).
    output: Option<Output>,
}

/// A window announced to the taskbars.
pub struct Tracked {
    window: Window,
    /// Main surface: it is the data attached to the wlr handles, used to
    /// find the window again when a bar acts on it.
    surface: WlSurface,
    /// Last snapshot sent.
    sent: Snapshot,
    /// wlr handles, with the manager that received them.
    wlr: Vec<(ZwlrForeignToplevelManagerV1, ZwlrForeignToplevelHandleV1)>,
    /// ext protocol handle (managed by Smithay for all clients).
    ext: ForeignToplevelHandle,
}

/// State of both protocols.
pub struct Toplevels {
    pub ext_state: ForeignToplevelListState,
    /// Bars bound to the wlr protocol.
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    /// Announced windows.
    tracked: Vec<Tracked>,
}

impl Toplevels {
    /// Creates both globals, visible only to trusted clients
    /// (`crate::state::trusted` is passed as the filter function).
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<Waystep, ZwlrForeignToplevelManagerV1, _>(WLR_VERSION, ());
        Toplevels {
            ext_state: ForeignToplevelListState::new_with_filter::<Waystep>(
                dh,
                crate::state::trusted,
            ),
            managers: Vec::new(),
            tracked: Vec::new(),
        }
    }
}

/// The protocol carries the states as an array of 32-bit integers in byte
/// form, in the machine's byte order (`to_ne_bytes`).
fn state_bytes(states: &[u32]) -> Vec<u8> {
    states.iter().flat_map(|s| s.to_ne_bytes()).collect()
}

impl Waystep {
    /// Every displayable window: current workspace, other workspaces,
    /// miniaturized (without X11 menus and tooltips, which are unmanaged).
    ///
    /// Hidden windows (`hidden`) are included too.
    fn all_windows(&self) -> Vec<Window> {
        let mut all: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !crate::shell::window_data(w).borrow().unmanaged)
            .cloned()
            .collect();
        for ws in &self.workspaces {
            all.extend(ws.windows.iter().map(|(w, _)| w.clone()));
        }
        all.extend(self.miniaturized.iter().map(|m| m.window.clone()));
        all.extend(self.hidden.iter().map(|h| h.window.clone()));
        all
    }

    /// Window of a main surface, wherever it is.
    pub fn any_window_for(&self, surface: &WlSurface) -> Option<Window> {
        self.all_windows()
            .into_iter()
            .find(|w| toplevel_surface(w).as_ref() == Some(surface))
    }

    /// Snapshot of a window as the bars should see it.
    ///
    /// `focused` is passed by the caller, computed once for all windows.
    /// `State::Maximized as u32` converts an enum variant into its numeric
    /// value in the protocol.
    fn snapshot(&self, window: &Window, focused: Option<&Window>) -> Snapshot {
        use zwlr_foreign_toplevel_handle_v1::State;
        let (title, app_id) = title_and_app_id(window);
        let data = window_data(window).borrow();
        let minimized = self.miniaturized.iter().any(|m| m.window == *window);
        let mut states = Vec::new();
        if data.maximized {
            states.push(State::Maximized as u32);
        }
        if minimized {
            states.push(State::Minimized as u32);
        }
        if focused == Some(window) {
            states.push(State::Activated as u32);
        }
        if data.fullscreen.is_some() {
            states.push(State::Fullscreen as u32);
        }
        let shown = self.space.elements().any(|w| w == window);
        Snapshot {
            title,
            app_id,
            states,
            output: shown.then(|| self.output_of(window)).flatten(),
        }
    }

    /// Creates a wlr handle for `manager` and sends the full state on it.
    ///
    /// The screen is sent as the `wl_output` objects this client owns for it
    /// (`client_outputs`): a client may have bound the same screen several
    /// times, or not at all. `None` if the client is gone.
    fn announce(
        &self,
        manager: &ZwlrForeignToplevelManagerV1,
        surface: &WlSurface,
        snap: &Snapshot,
    ) -> Option<ZwlrForeignToplevelHandleV1> {
        let client = manager.client()?;
        let handle = client
            .create_resource::<ZwlrForeignToplevelHandleV1, _, Waystep>(
                &self.display_handle,
                manager.version(),
                surface.clone(),
            )
            .ok()?;
        manager.toplevel(&handle);
        handle.title(snap.title.clone());
        handle.app_id(snap.app_id.clone());
        if let Some(output) = &snap.output {
            for wl in output.client_outputs(&client) {
                handle.output_enter(&wl);
            }
        }
        handle.state(state_bytes(&snap.states));
        if handle.version() >= 3 {
            handle.parent(None);
        }
        handle.done();
        Some(handle)
    }

    /// Updates the taskbars (called on every loop iteration): new windows,
    /// changes, closures.
    pub fn refresh_toplevels(&mut self) {
        let focused = self.focused_window();
        let windows = self.all_windows();

        // Vanished windows.
        // The tracked list is moved out of `self` (`mem::take`) during the
        // processing, because methods of `self` are called while it is being
        // modified. A window destroyed or removed from every list receives
        // `closed` on all its handles.
        let mut tracked = std::mem::take(&mut self.toplevels.tracked);
        tracked.retain(|t| {
            let alive = t.window.alive() && windows.contains(&t.window);
            if !alive {
                for (_, h) in &t.wlr {
                    h.closed();
                }
                self.toplevels.ext_state.remove_toplevel(&t.ext);
            }
            alive
        });

        // New or modified windows.
        for window in windows {
            let Some(surface) = toplevel_surface(&window) else {
                continue;
            };
            // Announced only once shown (first content received).
            if window.geometry().size.w <= 0 {
                continue;
            }
            let snap = self.snapshot(&window, focused.as_ref());
            match tracked.iter_mut().find(|t| t.window == window) {
                // New window: one wlr handle per bound bar, and one ext
                // handle.
                None => {
                    let wlr = self
                        .toplevels
                        .managers
                        .iter()
                        .filter_map(|m| self.announce(m, &surface, &snap).map(|h| (m.clone(), h)))
                        .collect();
                    let ext = self
                        .toplevels
                        .ext_state
                        .new_toplevel::<Waystep>(snap.title.clone(), snap.app_id.clone());
                    ext.send_done();
                    tracked.push(Tracked {
                        window,
                        surface,
                        sent: snap,
                        wlr,
                        ext,
                    });
                }
                // Modified window: only the differences are sent, followed by
                // `done`. Handles the client destroyed are removed first. The
                // ext protocol only carries the title and the application
                // id.
                Some(t) if t.sent != snap => {
                    t.wlr.retain(|(_, h)| h.is_alive());
                    for (_, h) in &t.wlr {
                        if t.sent.title != snap.title {
                            h.title(snap.title.clone());
                        }
                        if t.sent.app_id != snap.app_id {
                            h.app_id(snap.app_id.clone());
                        }
                        if t.sent.output != snap.output {
                            if let Some(client) = h.client() {
                                if let Some(old) = &t.sent.output {
                                    for wl in old.client_outputs(&client) {
                                        h.output_leave(&wl);
                                    }
                                }
                                if let Some(new) = &snap.output {
                                    for wl in new.client_outputs(&client) {
                                        h.output_enter(&wl);
                                    }
                                }
                            }
                        }
                        if t.sent.states != snap.states {
                            h.state(state_bytes(&snap.states));
                        }
                        h.done();
                    }
                    if t.sent.title != snap.title || t.sent.app_id != snap.app_id {
                        t.ext.send_title(&snap.title);
                        t.ext.send_app_id(&snap.app_id);
                        t.ext.send_done();
                    }
                    t.sent = snap;
                }
                // Nothing changed.
                Some(_) => {}
            }
        }
        self.toplevels.tracked = tracked;
        self.toplevels.ext_state.cleanup_closed_handles();
    }

    /// A client stops listening: no more events on its handles (some clients
    /// free everything as soon as they send `stop`).
    fn forget_manager(&mut self, manager: &ZwlrForeignToplevelManagerV1) {
        self.toplevels.managers.retain(|m| m != manager);
        for t in &mut self.toplevels.tracked {
            t.wlr.retain(|(m, _)| m != manager);
        }
    }

    /// Action requested by a taskbar on a window.
    ///
    /// The window is found through its surface; if it no longer exists, the
    /// request is ignored. Miniaturize only affects a window shown on the
    /// current workspace; restore, only a miniaturized window.
    fn toplevel_request(
        &mut self,
        surface: &WlSurface,
        request: zwlr_foreign_toplevel_handle_v1::Request,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Request;
        let Some(window) = self.any_window_for(surface) else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        match request {
            Request::Activate { .. } => self.show_window(&window),
            Request::Close => crate::shell::close_window(&window),
            Request::SetMinimized => {
                if self.space.elements().any(|w| *w == window) {
                    self.miniaturize(&window, serial);
                }
            }
            Request::UnsetMinimized => {
                if let Some(i) = self.miniaturized.iter().position(|m| m.window == window) {
                    self.restore(i, serial);
                }
            }
            Request::SetMaximized => self.set_maximized(&window, true),
            Request::UnsetMaximized => self.set_maximized(&window, false),
            Request::SetFullscreen { output } => {
                let output = output.as_ref().and_then(Output::from_resource);
                self.set_fullscreen(&window, true, output);
            }
            Request::UnsetFullscreen => self.set_fullscreen(&window, false, None),
            _ => {}
        }
    }
}

/// A bar binds the wlr protocol.
impl GlobalDispatch<ZwlrForeignToplevelManagerV1, (), Waystep> for Waystep {
    /// Invisible to sandboxed applications (see [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    fn bind(
        state: &mut Waystep,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        let manager = data_init.init(resource, ());
        // Existing windows are announced right away.
        // In two passes: the handles are created while reading `state`, then
        // stored in `tracked` (a modification), so as not to mix read and
        // write borrows.
        let focused = state.focused_window();
        let mut handles = Vec::new();
        for (i, t) in state.toplevels.tracked.iter().enumerate() {
            let snap = state.snapshot(&t.window, focused.as_ref());
            if let Some(h) = state.announce(&manager, &t.surface, &snap) {
                handles.push((i, h));
            }
        }
        for (i, h) in handles {
            state.toplevels.tracked[i].wlr.push((manager.clone(), h));
        }
        state.toplevels.managers.push(manager);
    }
}

/// Requests on the wlr manager: only `stop` is useful.
impl Dispatch<ZwlrForeignToplevelManagerV1, (), Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            state.forget_manager(manager);
            manager.finished();
        }
    }

    fn destroyed(
        state: &mut Waystep,
        _: smithay::reexports::wayland_server::backend::ClientId,
        manager: &ZwlrForeignToplevelManagerV1,
        _: &(),
    ) {
        state.forget_manager(manager);
    }
}

/// Requests on a window handle: forwarded to `toplevel_request`, with the
/// surface attached to the handle.
impl Dispatch<ZwlrForeignToplevelHandleV1, WlSurface, Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        _: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        state.toplevel_request(surface, request);
    }
}

/// ext protocol: Smithay does everything; it only needs access to its state.
impl ForeignToplevelListHandler for Waystep {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.toplevels.ext_state
    }
}
// Routes the ext protocol messages to the implementation above.
delegate_foreign_toplevel_list!(Waystep);
