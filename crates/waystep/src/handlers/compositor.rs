//! `wl_compositor` and `wl_shm`: creating surfaces and receiving their
//! content.
//!
//! # Place in the whole
//!
//! A *surface* (`wl_surface`) is a rectangle of image owned by a client; it
//! only becomes a window, a menu or a bar once another protocol gives it a
//! *role* (`xdg_toplevel`, `xdg_popup`, `layer_surface`…). The client
//! prepares the state of its surface (image buffer, damaged area, size…)
//! then applies it all at once with a *commit*. This file receives every
//! commit and dispatches it: windows (`shell.rs`, `layout.rs`), layer-shell
//! surfaces (`layer_shell.rs`), menus (`xdg_shell.rs`), ongoing resize
//! (`grabs/resize_grab.rs`).
//!
//! `wl_shm` (*shared memory*) lets clients provide their images in memory
//! shared with the compositor; Smithay takes care of it.
//!
//! This file follows Smithay's delegation model described in
//! `handlers/mod.rs`: a `*Handler` trait + a `delegate_*!` macro.
//!
//! # Rust notions met here
//!
//! - Lifetime `'a` in `client_compositor_state<'a>`: the returned reference
//!   is valid as long as the `client` passed in, no longer.
//! - `if let Some(x) = …` and `while let`: run a block only if an optional
//!   value is present (pattern matching).
//! - Explicit generics `on_commit_buffer_handler::<Self>`: we state the type
//!   for which the generic function is called.

use crate::{grabs::resize_grab, shell::toplevel_surface, state::ClientState, Waystep};
use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler,
            CompositorState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use super::xdg_shell;

/// Waystep's reactions to surfaces and their commits.
impl CompositorHandler for Waystep {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    /// Per-client compositor data. Each client carries data attached to its
    /// connection: XWayland clients carry a different type
    /// (`XWaylandClientData`) from ordinary Wayland clients (`ClientState`),
    /// hence the two attempts.
    ///
    /// The final `unwrap()` assumes that every non-XWayland client was
    /// registered with a `ClientState` (true in `state.rs` and for the
    /// sandboxed clients of `protocols.rs`); otherwise the program would
    /// abort (*panic*).
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    /// A client has committed the state of one of its surfaces. Called by
    /// Smithay for every `wl_surface.commit`, whatever the role of the
    /// surface.
    fn commit(&mut self, surface: &WlSurface) {
        // Step 1: take the new image buffer into account (Smithay keeps it
        // for rendering).
        on_commit_buffer_handler::<Self>(surface);
        // Step 2: windows. A synchronized subsurface only applies its state
        // together with its parent's commit, so we wait for that one.
        if !is_sync_subsurface(surface) {
            // Walk up to the root surface (the window's): a window can be
            // made of several stacked subsurfaces.
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            // Including miniaturized windows or windows on another workspace, which are not in the space.
            // `or_else` only evaluates the next lookup if the previous one
            // found nothing; `cloned()` copies the `Window` found (a shared
            // pointer, so the copy is cheap) so as not to keep a borrow on
            // `self`.
            if let Some(window) = self.window_for(&root).or_else(|| {
                self.miniaturized
                    .iter()
                    .map(|m| &m.window)
                    .find(|w| toplevel_surface(w).as_ref() == Some(&root))
                    .cloned()
                    .or_else(|| self.hidden_window_for(&root).map(|(_, w)| w))
            }) {
                window.on_commit();
            }

            // First commit with content of a new window: give it focus.
            // `pending_focus` is filled by `new_toplevel` (xdg_shell.rs); as
            // long as the window has no size, its final position cannot be
            // chosen, so we wait for a later commit.
            if let Some(idx) = self.pending_focus.iter().position(|s| *s == root) {
                let window = self.window_for(&root).filter(|w| w.geometry().size.w > 0);
                if let Some(window) = window {
                    self.pending_focus.swap_remove(idx);
                    // Application attributes (`app` blocks): those that
                    // change the frame before placing, those that move the
                    // window after; a window sent elsewhere takes no focus.
                    self.attributes_before_placement(&window);
                    self.place_new_window(&window);
                    // Session restore: this may be the window of an
                    // application re-launched by `restore_session` (the
                    // saved state then overrides the placement).
                    self.apply_restore(&window);
                    if self.attributes_after_placement(&window) {
                        self.focus_window(
                            Some(&window),
                            smithay::utils::SERIAL_COUNTER.next_serial(),
                        );
                    }
                    self.refresh_pointer_focus();
                }
            }
        };

        // Step 3: the other possible roles. Each function checks by itself
        // whether the surface concerns it and does nothing otherwise.
        self.layer_commit(surface);
        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        resize_grab::handle_commit(&mut self.space, surface);
    }
}

/// Image buffers: nothing to do when a client destroys one.
impl BufferHandler for Waystep {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

/// Access to the `wl_shm` state (advertised pixel formats, memory pools).
impl ShmHandler for Waystep {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

// Generates the `Dispatch` impls of `wl_compositor`, `wl_surface`,
// `wl_subsurface`, `wl_region`, `wl_shm`… (see `handlers/mod.rs`).
delegate_compositor!(Waystep);
delegate_shm!(Waystep);
