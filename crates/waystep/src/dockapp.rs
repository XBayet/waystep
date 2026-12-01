// SPDX-License-Identifier: GPL-3.0-or-later
//! Compositor side of the `waystep-dockapp-v1` protocol: each connected
//! dock-app occupies a dock tile, below the launchers.
//!
//! # Place in the whole
//!
//! A dock-app is a small program (clock, load monitor…) that continuously
//! draws the content of a square tile. It is a Wayland client like any
//! other, but instead of creating a window, it gives its surface the role
//! `waystep_dockapp_v1` through the in-house protocol described in the
//! `waystep-protocols` crate. The compositor sends it the tile size and
//! stores the dock-app in `Waystep::dockapps`; rendering (`render.rs`) and
//! the dock geometry (`shell.rs`, `layout.rs`) read that list.
//!
//! Window Maker's X11 dock-apps (through XWayland) end up in the same list,
//! as [`DockAppSource::X11`]; they are detected in `xwayland.rs`.
//!
//! # A protocol without a delegation macro
//!
//! For standard protocols, Smithay provides a `*Handler` trait and a
//! `delegate_*!` macro that writes the message-receiving code (see
//! `handlers/mod.rs`). For an in-house protocol, this code is written by
//! hand, with the two traits of `wayland-server`:
//!
//! - `GlobalDispatch`: a *global* is an object advertised to every client
//!   when it connects (here the manager `waystep_dockapp_manager_v1`);
//!   `bind` is called when a client decides to use it;
//! - `Dispatch`: `request` is called for every request received on an
//!   object of the given type, `destroyed` when the object goes away
//!   (explicit destruction or client disconnection).
//!
//! The second type parameter (`()` here) is the data attached to each
//! object; this protocol does not need any.
//!
//! # Rust notions met here
//!
//! - `enum` with variants carrying named fields (`Native { resource,
//!   surface }`) and a `match` that extracts them; `..` ignores the fields
//!   not listed.
//! - `#[allow(clippy::large_enum_variant)]`: an attribute that silences a
//!   warning from the Clippy lint tool, here about the size difference
//!   between the variants.
//! - `create_global::<Waystep, WaystepDockappManagerV1, ()>`: calling a
//!   generic function while stating its types ("turbofish" syntax `::<>`).
//! - `matches!(value, pattern if condition)`: a macro that returns true if
//!   the value matches the pattern.

use smithay::{
    reexports::wayland_server::{
        backend::ClientId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch,
        DisplayHandle, GlobalDispatch, New, Resource,
    },
    utils::SERIAL_COUNTER,
    wayland::compositor,
};
use waystep_protocols::server::dockapp::{
    waystep_dockapp_manager_v1::{self, WaystepDockappManagerV1},
    waystep_dockapp_v1::{self, WaystepDockappV1},
};

use crate::Waystep;

/// Surface role assigned by `get_dockapp`.
///
/// A Wayland surface has only one role in its lifetime: a surface that is
/// already a window or a menu cannot become a dock-app.
pub const ROLE: &str = "waystep_dockapp_v1";

/// A connected dock-app: native (Waystep protocol) or of X11 origin (icon
/// window of a Window Maker dock-app, through XWayland).
pub struct DockApp {
    pub source: DockAppSource,
    pub app_id: String,
    /// Rank in the dock: that of the `dockapp` line in the configuration for
    /// a dock-app launched by Waystep, after all the others otherwise.
    pub slot: usize,
}

/// Origin of a dock-app and the objects that represent it.
#[allow(clippy::large_enum_variant)]
pub enum DockAppSource {
    /// Wayland dock-app: the protocol object and the surface to display.
    Native {
        resource: WaystepDockappV1,
        surface: WlSurface,
    },
    X11 {
        /// Main window ("withdrawn", never displayed).
        main: smithay::xwayland::X11Surface,
        /// Icon window displayed in the tile.
        icon: smithay::xwayland::X11Surface,
    },
}

impl DockApp {
    /// Surface to display (absent as long as XWayland has not associated
    /// it).
    pub fn surface(&self) -> Option<WlSurface> {
        match &self.source {
            DockAppSource::Native { surface, .. } => Some(surface.clone()),
            DockAppSource::X11 { icon, .. } => icon.wl_surface(),
        }
    }

    /// Does the dock-app still exist? An X11 dock-app is dead as soon as one
    /// of its two windows is.
    pub fn alive(&self) -> bool {
        // `use` inside a function: the trait `IsAlive` (which provides
        // `.alive()`) is only imported where it is needed.
        use smithay::utils::IsAlive;
        match &self.source {
            DockAppSource::Native { surface, .. } => surface.alive(),
            DockAppSource::X11 { icon, main } => icon.alive() && main.alive(),
        }
    }
}

/// Advertises the global `waystep_dockapp_manager_v1` (version 1) to
/// clients. Called once at compositor startup.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, WaystepDockappManagerV1, ()>(1, ());
}

/// A client binding to the dock-app manager.
impl GlobalDispatch<WaystepDockappManagerV1, ()> for Waystep {
    /// Invisible to sandboxed applications (see [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    /// The client creates its manager object: nothing to prepare, we
    /// initialize it without data.
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<WaystepDockappManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

/// Requests on the manager: `get_dockapp` creates a dock-app.
impl Dispatch<WaystepDockappManagerV1, ()> for Waystep {
    fn request(
        state: &mut Self,
        client: &Client,
        manager: &WaystepDockappManagerV1,
        request: waystep_dockapp_manager_v1::Request,
        _data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            waystep_dockapp_manager_v1::Request::GetDockapp {
                id,
                surface,
                app_id,
            } => {
                // The object must always be initialized, even on error:
                // wayland-server panics otherwise, and a faulty client would
                // bring the compositor down.
                let resource = data_init.init(id, ());
                // Step 1: reserve the surface's role. If it already has one,
                // this is a protocol error: the client will be disconnected.
                if compositor::give_role(&surface, ROLE).is_err() {
                    manager.post_error(
                        waystep_dockapp_manager_v1::Error::Role,
                        "the surface already has a role",
                    );
                    return;
                }
                // Step 2: give the client the (square) tile size and tell it
                // which output it is shown on, so that it chooses its scale.
                let size = state.theme.tile_size.round() as u32;
                resource.configure(SERIAL_COUNTER.next_serial().into(), size, size);
                if let Some(output) = state.space.outputs().next() {
                    output.enter(&surface);
                }
                // Step 3: find its rank and add it to the sorted list.
                // Dock-apps start in parallel: we order them according to the
                // configuration, not according to their connection order.
                // `dockapp_slots` maps the PID of each dock-app launched by
                // Waystep to its rank; the others go to the end
                // (`usize::MAX`).
                let slot = client
                    .get_credentials(dh)
                    .ok()
                    .and_then(|c| state.dockapp_slots.get(&(c.pid as u32)).copied())
                    .unwrap_or(usize::MAX);
                tracing::info!(%app_id, slot, "dock-app connected");
                state.dockapps.push(DockApp {
                    source: DockAppSource::Native { resource, surface },
                    app_id,
                    slot,
                });
                state.dockapps.sort_by_key(|d| d.slot);
            }
            waystep_dockapp_manager_v1::Request::Destroy => {}
            // The enums generated for protocols are marked "non exhaustive":
            // `_` covers possible future requests.
            _ => {}
        }
    }
}

/// Requests and destruction of a dock-app.
impl Dispatch<WaystepDockappV1, ()> for Waystep {
    /// No request calls for a reaction: acknowledging a configure has no
    /// effect here, and destruction is handled in `destroyed`.
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WaystepDockappV1,
        request: waystep_dockapp_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            waystep_dockapp_v1::Request::AckConfigure { .. } => {}
            waystep_dockapp_v1::Request::Destroy => {}
            _ => {}
        }
    }

    /// The dock-app object goes away (`destroy` request or client closed):
    /// its tile is removed. X11 dock-apps do not go through here.
    fn destroyed(state: &mut Self, _client: ClientId, resource: &WaystepDockappV1, _data: &()) {
        state.dockapps.retain(|d| {
            let keep = !matches!(&d.source, DockAppSource::Native { resource: r, .. } if r.id() == resource.id());
            if !keep {
                tracing::info!(app_id = %d.app_id, "dock-app removed");
            }
            keep
        });
    }
}

/// Adding and removing dock-apps while the session runs: the "Dock-apps"
/// submenu, and a dock edited in `waystep-prefs` (applied on reload).
impl Waystep {
    /// Whether the dock lists the dock-app `command` (its program name,
    /// whatever its arguments).
    pub fn dockapp_in_dock(&self, command: &str) -> bool {
        self.dockapp_commands
            .iter()
            .any(|c| c.first().map(String::as_str) == Some(command))
    }

    /// Adds the dock-app `command` at the end of the dock and starts it, or,
    /// when the dock already has it, removes it and stops it. The dock is
    /// saved (`state.kdl`).
    pub fn toggle_dockapp(&mut self, command: &str) {
        let mut wanted = self.dockapp_commands.clone();
        match wanted
            .iter()
            .position(|c| c.first().map(String::as_str) == Some(command))
        {
            Some(i) => {
                wanted.remove(i);
            }
            None => wanted.push(vec![command.to_owned()]),
        }
        self.sync_dockapps(wanted);
        self.persist_state();
    }

    /// Makes the running dock-apps match the list `wanted` (commands in
    /// dock order): the ones no longer listed are stopped, the new ones
    /// started, the others keep running and only change rank.
    ///
    /// The old and new lists are matched entry by entry (a command listed
    /// twice runs twice). Before the startup programs are launched
    /// (`startup` still pending, XWayland not ready yet), only the list
    /// changes: they will all start from it.
    pub fn sync_dockapps(&mut self, wanted: Vec<Vec<String>>) {
        if self.startup.is_some() {
            self.dockapp_commands = wanted;
            return;
        }
        let old = std::mem::take(&mut self.dockapp_commands);
        // `moved[i]`: new rank of the old entry `i`, `None` if it goes.
        let mut moved: Vec<Option<usize>> = vec![None; old.len()];
        let mut to_start = Vec::new();
        for (j, cmd) in wanted.iter().enumerate() {
            match (0..old.len()).find(|&i| moved[i].is_none() && old[i] == *cmd) {
                Some(i) => moved[i] = Some(j),
                None => to_start.push(j),
            }
        }
        // Stopped: the protocol's `closed` for a native dock-app (it then
        // destroys itself and exits), a close request for an X11 one.
        for (i, _) in moved.iter().enumerate().filter(|(_, m)| m.is_none()) {
            self.dockapps.retain(|d| {
                if d.slot != i {
                    return true;
                }
                tracing::info!(app_id = %d.app_id, "dock-app removed from the dock");
                match &d.source {
                    DockAppSource::Native { resource, .. } => resource.closed(),
                    DockAppSource::X11 { main, .. } => {
                        let _ = main.close();
                    }
                }
                false
            });
        }
        // Ranks: those of the kept entries in the new list. Dock-apps not
        // started by Waystep (`usize::MAX`) stay last.
        let rank = |slot: usize| moved.get(slot).copied().flatten();
        for d in &mut self.dockapps {
            if let Some(j) = rank(d.slot) {
                d.slot = j;
            }
        }
        self.dockapp_slots.retain(|_, slot| rank(*slot).is_some());
        for slot in self.dockapp_slots.values_mut() {
            if let Some(j) = rank(*slot) {
                *slot = j;
            }
        }
        self.dockapp_commands = wanted;
        for j in to_start {
            if let Some(pid) = crate::spawn_dockapp(&self.dockapp_commands[j]) {
                self.dockapp_slots.insert(pid, j);
            }
        }
        self.dockapps.sort_by_key(|d| d.slot);
        self.full_redraw = 2;
        crate::udev::wake(self);
    }
}
