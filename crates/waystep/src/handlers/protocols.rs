// SPDX-License-Identifier: GPL-3.0-or-later
//! Auxiliary protocols: server-side decorations, fractional scale, viewporter.
//!
//! # Place in the whole
//!
//! These protocols complement `xdg_shell` and `wl_compositor` without
//! asking Waystep for any important decision; they follow the delegation
//! model described in `handlers/mod.rs` (a `*Handler` trait + a
//! `delegate_*!` macro).
//!
//! - `xdg-decoration`: the client and the compositor agree on who draws the
//!   title bar and the borders. Waystep always imposes its own frames
//!   (title bar and resize bar, drawn by `render.rs`).
//! - `fractional-scale`: tells clients a non-integer scale (1.25, 1.5…) so
//!   that they draw sharply on HiDPI screens.
//! - `viewporter`: lets a client crop or stretch its image (used together
//!   with the previous one).
//! - `wp-security-context-v1`: a sandbox (Flatpak) opens a dedicated socket
//!   for its applications, which are then marked as sandboxed.
//!
//! # Rust notions met here
//!
//! - Closures (`|state| { … }`) passed as arguments: Smithay calls them
//!   with the state to modify, which guarantees the modification happens
//!   under its control (lock, sending at the right moment).
//! - `move` before a closure: it takes ownership of the variables it uses
//!   (`context`), needed because it will be called later, after the
//!   function that created it has returned.
//! - `..Default::default()`: fill the fields of a struct that are not
//!   listed with their default values.
//! - `Arc`: a reference-counted shared pointer, usable across threads;
//!   `wayland-server` requires it for client data.

use smithay::{
    delegate_fractional_scale, delegate_viewporter, delegate_xdg_decoration,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    wayland::{
        fractional_scale::FractionalScaleHandler,
        shell::xdg::{decoration::XdgDecorationHandler, ToplevelSurface},
    },
};

use crate::Waystep;

/// Waystep draws Window Maker-style frames: we always impose the
/// "server-side" mode on clients that support the protocol.
///
/// The value is first set in the window's *pending* state; it is only sent
/// right away (`configure`) if the initial configure has already happened.
/// Otherwise it will go out with that initial configure, sent on the first
/// commit (see `xdg_shell::handle_commit`): the protocol forbids sending one
/// earlier.
fn force_server_side(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| {
        state.decoration_mode = Some(Mode::ServerSide);
    });
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

/// Every client request (new decoration object, requested mode, going back
/// to the compositor's choice) receives the same answer: server-side.
impl XdgDecorationHandler for Waystep {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        force_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: Mode) {
        force_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        force_server_side(&toplevel);
    }
}
delegate_xdg_decoration!(Waystep);

// Fractional scale: Smithay's default behavior, which tells surfaces the
// preferred scale of the output they are on.
impl FractionalScaleHandler for Waystep {}
delegate_fractional_scale!(Waystep);

// Viewporter: no trait to implement, the macro is enough.
delegate_viewporter!(Waystep);

// --- wp-security-context-v1 -------------------------------------------------

/// Security context: welcoming sandboxed applications.
impl smithay::wayland::security_context::SecurityContextHandler for Waystep {
    /// A sandbox (Flatpak…) opens a socket for its applications: their
    /// clients carry the context and do not see the sensitive protocols.
    ///
    /// The socket (`source`) is added to the *calloop* event loop: the
    /// compositor's central loop, which watches sockets, timers and devices,
    /// and calls the associated closure when one of them is ready. Here,
    /// every new connection becomes a Wayland client whose data
    /// (`ClientState`) carries the context; `state::trusted` then uses it to
    /// hide the sensitive globals.
    fn context_created(
        &mut self,
        source: smithay::wayland::security_context::SecurityContextListenerSource,
        context: smithay::wayland::security_context::SecurityContext,
    ) {
        let inserted = self
            .loop_handle
            .insert_source(source, move |stream, _, state| {
                let data = crate::state::ClientState {
                    security_context: Some(context.clone()),
                    ..Default::default()
                };
                // `if let Err(err) = …`: handle only the failure case of a
                // `Result` (success `Ok` or error `Err`), here by logging it.
                if let Err(err) = state
                    .display_handle
                    .insert_client(stream, std::sync::Arc::new(data))
                {
                    tracing::warn!(%err, "sandboxed client refused");
                }
            });
        if let Err(err) = inserted {
            tracing::warn!(%err, "security context");
        }
    }
}
smithay::delegate_security_context!(Waystep);
