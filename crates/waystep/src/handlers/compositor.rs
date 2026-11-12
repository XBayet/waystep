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

impl CompositorHandler for Waystep {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            // Y compris les fenêtres miniaturisées ou sur un autre bureau, absentes de l'espace.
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

            // Premier commit avec contenu d'une nouvelle fenêtre : lui donner le focus.
            if let Some(idx) = self.pending_focus.iter().position(|s| *s == root) {
                let window = self.window_for(&root).filter(|w| w.geometry().size.w > 0);
                if let Some(window) = window {
                    self.pending_focus.swap_remove(idx);
                    self.place_new_window(&window);
                    self.focus_window(Some(&window), smithay::utils::SERIAL_COUNTER.next_serial());
                    self.refresh_pointer_focus();
                }
            }
        };

        self.layer_commit(surface);
        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        resize_grab::handle_commit(&mut self.space, surface);
    }
}

impl BufferHandler for Waystep {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Waystep {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_compositor!(Waystep);
delegate_shm!(Waystep);
