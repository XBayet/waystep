// SPDX-License-Identifier: GPL-3.0-or-later
//! Liste des fenêtres pour les barres des tâches :
//! `wlr-foreign-toplevel-management-unstable-v1` (waybar, sfwbar…), avec
//! activation, fermeture, miniaturisation, maximisation et plein écran, et
//! `ext-foreign-toplevel-list-v1` (lecture seule).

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

const WLR_VERSION: u32 = 3;

/// Ce que les barres des tâches savent d'une fenêtre.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    title: String,
    app_id: String,
    states: Vec<u32>,
    output: Option<Output>,
}

/// Une fenêtre annoncée aux barres des tâches.
pub struct Tracked {
    window: Window,
    surface: WlSurface,
    sent: Snapshot,
    /// Poignées wlr, avec le gestionnaire qui les a reçues.
    wlr: Vec<(ZwlrForeignToplevelManagerV1, ZwlrForeignToplevelHandleV1)>,
    ext: ForeignToplevelHandle,
}

/// État des deux protocoles.
pub struct Toplevels {
    pub ext_state: ForeignToplevelListState,
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    tracked: Vec<Tracked>,
}

impl Toplevels {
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

fn state_bytes(states: &[u32]) -> Vec<u8> {
    states.iter().flat_map(|s| s.to_ne_bytes()).collect()
}

impl Waystep {
    /// Toutes les fenêtres affichables : bureau courant, autres bureaux,
    /// miniaturisées (sans les menus et bulles X11, non gérés).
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

    /// Fenêtre d'une surface principale, où qu'elle soit.
    pub fn any_window_for(&self, surface: &WlSurface) -> Option<Window> {
        self.all_windows()
            .into_iter()
            .find(|w| toplevel_surface(w).as_ref() == Some(surface))
    }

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

    /// Crée une poignée wlr pour `manager` et y envoie l'état complet.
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

    /// Met les barres des tâches à jour (appelé à chaque tour de boucle) :
    /// nouvelles fenêtres, changements, fermetures.
    pub fn refresh_toplevels(&mut self) {
        let focused = self.focused_window();
        let windows = self.all_windows();

        // Fenêtres disparues.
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

        for window in windows {
            let Some(surface) = toplevel_surface(&window) else {
                continue;
            };
            // Annoncée seulement une fois affichée (premier contenu reçu).
            if window.geometry().size.w <= 0 {
                continue;
            }
            let snap = self.snapshot(&window, focused.as_ref());
            match tracked.iter_mut().find(|t| t.window == window) {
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
                Some(_) => {}
            }
        }
        self.toplevels.tracked = tracked;
        self.toplevels.ext_state.cleanup_closed_handles();
    }

    /// Un client arrête l'écoute : plus aucun événement sur ses poignées
    /// (certains clients libèrent tout dès `stop`).
    fn forget_manager(&mut self, manager: &ZwlrForeignToplevelManagerV1) {
        self.toplevels.managers.retain(|m| m != manager);
        for t in &mut self.toplevels.tracked {
            t.wlr.retain(|(m, _)| m != manager);
        }
    }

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

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, (), Waystep> for Waystep {
    /// Invisible aux applications isolées (voir [`crate::state::trusted`]).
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
        // Les fenêtres existantes sont annoncées tout de suite.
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

impl ForeignToplevelListHandler for Waystep {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.toplevels.ext_state
    }
}
delegate_foreign_toplevel_list!(Waystep);
