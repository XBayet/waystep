// SPDX-License-Identifier: GPL-3.0-or-later
//! Côté compositeur du protocole `waystep-dockapp-v1` : chaque dock-app
//! connectée occupe une tuile du dock, sous les lanceurs.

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

/// Rôle de surface attribué par `get_dockapp`.
pub const ROLE: &str = "waystep_dockapp_v1";

/// Dock-app connectée.
pub struct DockApp {
    pub resource: WaystepDockappV1,
    pub surface: WlSurface,
    pub app_id: String,
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, WaystepDockappManagerV1, ()>(1, ());
}

impl GlobalDispatch<WaystepDockappManagerV1, ()> for Waystep {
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

impl Dispatch<WaystepDockappManagerV1, ()> for Waystep {
    fn request(
        state: &mut Self,
        _client: &Client,
        manager: &WaystepDockappManagerV1,
        request: waystep_dockapp_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            waystep_dockapp_manager_v1::Request::GetDockapp {
                id,
                surface,
                app_id,
            } => {
                if compositor::give_role(&surface, ROLE).is_err() {
                    manager.post_error(
                        waystep_dockapp_manager_v1::Error::Role,
                        "la surface a déjà un rôle",
                    );
                    return;
                }
                let resource = data_init.init(id, ());
                let size = state.theme.tile_size.round() as u32;
                resource.configure(SERIAL_COUNTER.next_serial().into(), size, size);
                if let Some(output) = state.space.outputs().next() {
                    output.enter(&surface);
                }
                tracing::info!(%app_id, "dock-app connectée");
                state.dockapps.push(DockApp {
                    resource,
                    surface,
                    app_id,
                });
            }
            waystep_dockapp_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<WaystepDockappV1, ()> for Waystep {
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

    fn destroyed(state: &mut Self, _client: ClientId, resource: &WaystepDockappV1, _data: &()) {
        state.dockapps.retain(|d| {
            let keep = d.resource.id() != resource.id();
            if !keep {
                tracing::info!(app_id = %d.app_id, "dock-app retirée");
            }
            keep
        });
    }
}
