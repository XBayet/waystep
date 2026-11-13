// SPDX-License-Identifier: GPL-3.0-or-later
//! XWayland : applications X11, gérées comme les fenêtres Wayland (cadre,
//! placement, focus, bureaux…), et pont pour les dock-apps Window Maker
//! d'origine : leur fenêtre-icône prend une tuile du dock.

use std::{process::Stdio, time::Duration};

use smithay::{
    delegate_xwayland_shell,
    desktop::Window,
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        xwm::{Reorder, ResizeEdge as X11ResizeEdge, WmWindowProperty, XwmId},
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
    },
};

use crate::{
    dockapp::{DockApp, DockAppSource},
    grabs::resize_grab::ResizeEdge,
    shell::{toplevel_surface, window_data},
    CalloopData, Waystep,
};

/// État XWayland du compositeur.
#[derive(Default)]
pub struct XState {
    pub wm: Option<X11Wm>,
    /// Fenêtres X11 connues (créées, pas forcément affichées).
    pub surfaces: Vec<X11Surface>,
    pub display: Option<u32>,
    /// Connexion X11 à nous, pour lire les propriétés brutes.
    pub conn: Option<x11rb::rust_connection::RustConnection>,
}

/// WM_HINTS brut : (fenêtre-icône, état initial « withdrawn »).
fn raw_wm_hints(
    conn: &x11rb::rust_connection::RustConnection,
    window: u32,
) -> Option<(Option<u32>, bool)> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    const STATE_HINT: u32 = 1 << 1;
    const ICON_WINDOW_HINT: u32 = 1 << 3;
    let reply = conn
        .get_property(false, window, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, 0, 9)
        .ok()?
        .reply()
        .ok()?;
    let v: Vec<u32> = reply.value32()?.collect();
    let flags = *v.first()?;
    let withdrawn = flags & STATE_HINT != 0 && v.get(2) == Some(&0);
    let icon = (flags & ICON_WINDOW_HINT != 0)
        .then(|| v.get(4).copied())
        .flatten();
    Some((icon.filter(|i| *i != 0), withdrawn))
}

/// Lance XWayland ; `on_ready` est appelé quand il est prêt, ou s'il n'a pas
/// pu démarrer, ou au bout de 5 s au plus tard.
pub fn start(event_loop: &mut EventLoop<'static, CalloopData>, state: &mut Waystep) {
    let spawned = XWayland::spawn(
        &state.display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        Stdio::null(),
        Stdio::null(),
        |_| {},
    );
    let (xwayland, client) = match spawned {
        Ok(x) => x,
        Err(err) => {
            tracing::warn!(%err, "XWayland n'a pas pu être lancé");
            state.launch_startup_programs();
            return;
        }
    };
    let handle = event_loop.handle();
    let inserted = event_loop
        .handle()
        .insert_source(xwayland, move |event, _, data| {
            match event {
                XWaylandEvent::Ready {
                    x11_socket,
                    display_number,
                } => match X11Wm::start_wm(handle.clone(), x11_socket, client.clone()) {
                    Ok(wm) => {
                        data.xstate.wm = Some(wm);
                        data.xstate.display = Some(display_number);
                        data.xstate.conn = x11rb::rust_connection::RustConnection::connect(Some(
                            &format!(":{display_number}"),
                        ))
                        .map(|(c, _)| c)
                        .map_err(|err| tracing::warn!(%err, "connexion X11 de lecture"))
                        .ok();
                        std::env::set_var("DISPLAY", format!(":{display_number}"));
                        tracing::info!(display_number, "XWayland prêt");
                    }
                    Err(err) => tracing::warn!(%err, "gestionnaire X11 impossible"),
                },
                XWaylandEvent::Error => tracing::warn!("XWayland s'est arrêté au démarrage"),
            }
            data.launch_startup_programs();
        });
    if let Err(err) = inserted {
        tracing::warn!(%err, "source XWayland");
        state.launch_startup_programs();
        return;
    }
    // Filet de sécurité : ne jamais retenir les programmes de démarrage.
    let _ = event_loop.handle().insert_source(
        Timer::from_duration(Duration::from_secs(5)),
        |_, _, data| {
            data.launch_startup_programs();
            TimeoutAction::Drop
        },
    );
}

impl Waystep {
    /// Fenêtre (de l'espace, d'un autre bureau ou miniaturisée) d'une surface X11.
    pub fn window_for_x11(&self, x: &X11Surface) -> Option<Window> {
        self.space
            .elements()
            .find(|w| w.x11_surface() == Some(x))
            .cloned()
            .or_else(|| {
                self.workspaces
                    .iter()
                    .flat_map(|ws| ws.windows.iter().map(|(w, _)| w))
                    .find(|w| w.x11_surface() == Some(x))
                    .cloned()
            })
            .or_else(|| {
                self.miniaturized
                    .iter()
                    .map(|m| &m.window)
                    .find(|w| w.x11_surface() == Some(x))
                    .cloned()
            })
    }

    /// Dock-app Window Maker : fenêtre « withdrawn » avec une fenêtre-icône.
    /// Renvoie la fenêtre-icône à placer dans le dock.
    fn legacy_dockapp_icon(&self, window: &X11Surface) -> Option<X11Surface> {
        // État initial « withdrawn » avec une fenêtre-icône, comme le font
        // les dock-apps de Window Maker (libdockapp). x11rb ne sait pas lire
        // cet état : des WM_HINTS lisibles par Smithay ne sont donc pas ceux
        // d'une dock-app, et on évite la lecture brute, bloquante (un client
        // qui tient le serveur X, XGrabServer, la ferait attendre).
        if window.hints().is_some() {
            return None;
        }
        let (icon, withdrawn) = raw_wm_hints(self.xstate.conn.as_ref()?, window.window_id())?;
        let icon = icon?;
        if !withdrawn {
            return None;
        }
        if icon == window.window_id() {
            return Some(window.clone());
        }
        // Fenêtre-icône de premier niveau : c'est elle qu'on affiche. Fille
        // de la fenêtre principale (cas courant, wmgeneral) : XWayland ne lui
        // donne pas de surface propre, on affiche alors la fenêtre principale,
        // que ces dock-apps dessinent de la même façon.
        Some(
            self.xstate
                .surfaces
                .iter()
                .find(|s| s.window_id() == icon)
                .cloned()
                .unwrap_or_else(|| window.clone()),
        )
    }

    fn add_legacy_dockapp(&mut self, main: X11Surface, icon: X11Surface) {
        let pid = main.get_client_pid().ok().or_else(|| main.pid());
        let slot = pid
            .and_then(|p| self.dockapp_slots.get(&p).copied())
            .unwrap_or(usize::MAX);
        let app_id = main.class();
        tracing::info!(%app_id, slot, "dock-app X11 connectée");
        let _ = icon.set_mapped(true);
        self.dockapps.push(DockApp {
            source: DockAppSource::X11 { main, icon },
            app_id,
            slot,
        });
        self.dockapps.sort_by_key(|d| d.slot);
        self.place_x11_dockapps();
    }

    /// Les fenêtres-icônes X11 suivent leur tuile (ordre, colonnes).
    pub fn place_x11_dockapps(&self) {
        let tile = self.theme.tile_size.round() as i32;
        for (j, d) in self.dockapps.iter().enumerate() {
            if let DockAppSource::X11 { icon, .. } = &d.source {
                if let Some(rect) = self.dock_tile_rect(self.dock.len() + j) {
                    let target = Rectangle::new(rect.loc, (tile, tile).into());
                    if icon.geometry() != target {
                        let _ = icon.configure(target);
                    }
                }
            }
        }
    }

    fn forget_x11(&mut self, window: &X11Surface) {
        self.dockapps.retain(|d| {
            !matches!(&d.source, DockAppSource::X11 { main, icon } if main == window || icon == window)
        });
        if let Some(w) = self.window_for_x11(window) {
            let had_focus = self.focused_window().as_ref() == Some(&w);
            self.space.unmap_elem(&w);
            self.miniaturized.retain(|m| m.window != w);
            for ws in &mut self.workspaces {
                ws.windows.retain(|(x, _)| *x != w);
            }
            if had_focus {
                let next = self
                    .space
                    .elements()
                    .rev()
                    .find(|w| !window_data(w).borrow().unmanaged)
                    .cloned();
                self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
            }
            self.refresh_pointer_focus();
        }
    }
}

fn resize_edge(edge: X11ResizeEdge) -> ResizeEdge {
    match edge {
        X11ResizeEdge::Top => ResizeEdge::TOP,
        X11ResizeEdge::Bottom => ResizeEdge::BOTTOM,
        X11ResizeEdge::Left => ResizeEdge::LEFT,
        X11ResizeEdge::Right => ResizeEdge::RIGHT,
        X11ResizeEdge::TopLeft => ResizeEdge::TOP_LEFT,
        X11ResizeEdge::TopRight => ResizeEdge::TOP_RIGHT,
        X11ResizeEdge::BottomLeft => ResizeEdge::BOTTOM_LEFT,
        X11ResizeEdge::BottomRight => ResizeEdge::BOTTOM_RIGHT,
    }
}

impl XwmHandler for Waystep {
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        self.xstate.wm.as_mut().expect("gestionnaire X11 démarré")
    }

    fn new_window(&mut self, _: XwmId, window: X11Surface) {
        self.xstate.surfaces.push(window);
    }

    fn new_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        self.xstate.surfaces.push(window);
    }

    fn map_window_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        tracing::debug!(id = window.window_id(), class = %window.class(), "fenêtre X11 à afficher");
        if let Some(icon) = self.legacy_dockapp_icon(&window) {
            self.add_legacy_dockapp(window, icon);
            return;
        }
        if self.window_for_x11(&window).is_some() {
            return;
        }
        let _ = window.set_mapped(true);
        let w = Window::new_x11_window(window.clone());
        let geo = window.geometry();
        let title = self.theme.title_height.round() as i32;
        self.space.map_element(w.clone(), (48, 48 + title), false);
        if geo.size.w > 0 && geo.size.h > 0 {
            self.place_new_window(&w);
        }
        self.sync_x11_geometry(&w);
        if let Some(wm) = self.xstate.wm.as_mut() {
            let _ = wm.raise_window(&window);
        }
        self.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
    }

    fn mapped_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        // Menus, bulles d'aide… : à leur place, au-dessus, sans cadre ni focus.
        let w = Window::new_x11_window(window.clone());
        window_data(&w).borrow_mut().unmanaged = true;
        self.space.map_element(w, window.geometry().loc, false);
        self.refresh_pointer_focus();
    }

    fn unmapped_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        self.forget_x11(&window);
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        self.forget_x11(&window);
        self.xstate.surfaces.retain(|s| *s != window);
    }

    fn configure_request(
        &mut self,
        _: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _: Option<Reorder>,
    ) {
        crate::udev::wake(self);
        // Fenêtre-icône d'une dock-app : sa taille est celle de la tuile.
        if self
            .dockapps
            .iter()
            .any(|d| matches!(&d.source, DockAppSource::X11 { icon, .. } if *icon == window))
        {
            self.place_x11_dockapps();
            return;
        }
        let mut geo = window.geometry();
        if let Some(w) = w {
            geo.size.w = w as i32;
        }
        if let Some(h) = h {
            geo.size.h = h as i32;
        }
        match self.window_for_x11(&window) {
            // Fenêtre gérée et affichée : la taille est accordée, la position
            // reste celle choisie par Waystep (sauf maximisée / plein écran).
            Some(win) => {
                let data = window_data(&win).borrow();
                if data.maximized || data.snap.is_some() || data.fullscreen.is_some() {
                    return;
                }
                drop(data);
                if let Some(loc) = self.space.element_location(&win) {
                    geo.loc = loc;
                }
                let _ = window.configure(geo);
            }
            None => {
                if let Some(x) = x {
                    geo.loc.x = x;
                }
                if let Some(y) = y {
                    geo.loc.y = y;
                }
                let _ = window.configure(geo);
            }
        }
    }

    fn configure_notify(
        &mut self,
        _: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _: Option<u32>,
    ) {
        crate::udev::wake(self);
        if !window.is_override_redirect() {
            return;
        }
        if let Some(w) = self.window_for_x11(&window) {
            self.space.map_element(w, geometry.loc, false);
        }
    }

    fn property_notify(&mut self, _: XwmId, _: X11Surface, _: WmWindowProperty) {}

    fn maximize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_maximized(&w, true);
        }
    }

    fn unmaximize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_maximized(&w, false);
        }
    }

    fn fullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_fullscreen(&w, true, None);
        }
    }

    fn unfullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_fullscreen(&w, false, None);
        }
    }

    fn minimize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.miniaturize(&w, SERIAL_COUNTER.next_serial());
        }
    }

    fn resize_request(&mut self, _: XwmId, window: X11Surface, button: u32, edge: X11ResizeEdge) {
        let (Some(w), Some(pointer)) = (self.window_for_x11(&window), self.seat.get_pointer())
        else {
            return;
        };
        if !pointer.is_grabbed() {
            let pos = pointer.current_location();
            self.start_resize(
                w,
                resize_edge(edge),
                pos,
                button,
                SERIAL_COUNTER.next_serial(),
            );
        }
    }

    fn move_request(&mut self, _: XwmId, window: X11Surface, button: u32) {
        let (Some(w), Some(pointer)) = (self.window_for_x11(&window), self.seat.get_pointer())
        else {
            return;
        };
        if !pointer.is_grabbed() {
            let pos = pointer.current_location();
            self.start_move(w, pos, button, SERIAL_COUNTER.next_serial());
        }
    }

    fn disconnected(&mut self, _: XwmId) {
        crate::udev::wake(self);
        tracing::warn!("XWayland déconnecté");
        self.xstate = XState::default();
        // Fenêtres et dock-apps X11 : mortes avec le serveur, retirées tout de
        // suite (sinon leurs tuiles et cadres resteraient affichés).
        let dead: Vec<Window> = self
            .space
            .elements()
            .filter(|w| w.x11_surface().is_some())
            .cloned()
            .collect();
        for w in &dead {
            self.space.unmap_elem(w);
        }
        for ws in &mut self.workspaces {
            ws.windows.retain(|(w, _)| w.x11_surface().is_none());
        }
        self.miniaturized
            .retain(|m| m.window.x11_surface().is_none());
        self.dockapps
            .retain(|d| !matches!(d.source, DockAppSource::X11 { .. }));
        let top = self
            .space
            .elements()
            .rev()
            .find(|w| !window_data(w).borrow().unmanaged)
            .cloned();
        self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
        self.refit_windows();
    }
}

impl XWaylandShellHandler for Waystep {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _: XwmId, _: WlSurface, window: X11Surface) {
        // La fenêtre a maintenant une surface : le focus clavier peut la suivre.
        if let Some(w) = self.window_for_x11(&window) {
            if self.focused_window().is_none() && toplevel_surface(&w).is_some() {
                self.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
            }
        }
        self.refresh_pointer_focus();
    }
}
delegate_xwayland_shell!(Waystep);
