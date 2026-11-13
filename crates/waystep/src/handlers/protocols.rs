// SPDX-License-Identifier: GPL-3.0-or-later
//! Protocoles annexes : décorations côté serveur, scale fractionnaire, viewporter.

use smithay::{
    delegate_fractional_scale, delegate_viewporter, delegate_xdg_decoration,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    wayland::{
        fractional_scale::FractionalScaleHandler,
        shell::xdg::{decoration::XdgDecorationHandler, ToplevelSurface},
    },
};

use crate::Waystep;

/// Waystep dessine les cadres façon Window Maker : on impose toujours le mode
/// « côté serveur » aux clients qui gèrent le protocole.
fn force_server_side(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| {
        state.decoration_mode = Some(Mode::ServerSide);
    });
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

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

impl FractionalScaleHandler for Waystep {}
delegate_fractional_scale!(Waystep);

delegate_viewporter!(Waystep);

// --- wp-security-context-v1 -------------------------------------------------

impl smithay::wayland::security_context::SecurityContextHandler for Waystep {
    /// Un bac à sable (Flatpak…) ouvre un socket pour ses applications : leurs
    /// clients portent le contexte et ne voient pas les protocoles sensibles.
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
                if let Err(err) = state
                    .display_handle
                    .insert_client(stream, std::sync::Arc::new(data))
                {
                    tracing::warn!(%err, "client isolé refusé");
                }
            });
        if let Err(err) = inserted {
            tracing::warn!(%err, "contexte de sécurité");
        }
    }
}
smithay::delegate_security_context!(Waystep);
