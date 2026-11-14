// SPDX-License-Identifier: GPL-3.0-or-later
//! Bureaux virtuels. Les fenêtres du bureau courant vivent dans l'espace
//! Smithay ; celles des autres bureaux sont mises de côté avec leur position
//! et leur ordre d'empilement, et retrouvent l'espace au retour.

use smithay::{
    desktop::{PopupManager, Window},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
};

use crate::{
    shell::{set_activated, toplevel_surface, window_data},
    Waystep,
};

/// Un bureau virtuel.
pub struct Workspace {
    pub name: String,
    /// Fenêtres mises de côté (bureau non affiché), de la plus basse à la plus haute.
    pub windows: Vec<(Window, Point<i32, Logical>)>,
    /// Fenêtre qui avait le focus quand on a quitté ce bureau.
    pub focus: Option<Window>,
    /// Lanceurs retenus par le Clip sur ce bureau.
    pub clip: Vec<waystep_config::Launcher>,
}

impl Workspace {
    pub fn new(name: String) -> Self {
        Workspace {
            name,
            windows: Vec::new(),
            focus: None,
            clip: Vec::new(),
        }
    }
}

/// Ferme les menus (popups) ouverts par une fenêtre.
fn dismiss_popups(window: &Window) {
    let Some(surface) = toplevel_surface(window) else {
        return;
    };
    let popups: Vec<_> = PopupManager::popups_for_surface(&surface)
        .map(|(p, _)| p)
        .collect();
    for popup in popups {
        let _ = PopupManager::dismiss_popup(&surface, &popup);
    }
}

impl Waystep {
    pub fn workspace_count(&self) -> usize {
        self.workspaces.len()
    }

    /// Fenêtre d'un bureau non affiché dont `surface` est la surface principale.
    pub fn hidden_window_for(&self, surface: &WlSurface) -> Option<(usize, Window)> {
        self.workspaces.iter().enumerate().find_map(|(i, ws)| {
            ws.windows
                .iter()
                .find(|(w, _)| toplevel_surface(w).as_ref() == Some(surface))
                .map(|(w, _)| (i, w.clone()))
        })
    }

    /// Bureau d'une fenêtre (affichée ou non) ; `None` si elle est miniaturisée.
    pub fn workspace_of(&self, window: &Window) -> Option<usize> {
        if self.space.elements().any(|w| w == window) {
            return Some(self.current_workspace);
        }
        self.workspaces
            .iter()
            .position(|ws| ws.windows.iter().any(|(w, _)| w == window))
    }

    /// Oublie une fenêtre détruite.
    pub fn forget_hidden_window(&mut self, surface: &WlSurface) {
        for ws in &mut self.workspaces {
            ws.windows
                .retain(|(w, _)| toplevel_surface(w).as_ref() != Some(surface));
            if ws
                .focus
                .as_ref()
                .is_some_and(|w| toplevel_surface(w).as_ref() == Some(surface))
            {
                ws.focus = None;
            }
        }
    }

    /// Passe au bureau `index`.
    pub fn switch_workspace(&mut self, index: usize) {
        if index == self.current_workspace || index >= self.workspaces.len() {
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        // Mettre de côté les fenêtres du bureau courant.
        let focus = self.focused_window();
        // Les fenêtres présentes sur tous les bureaux restent affichées.
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !window_data(w).borrow().omnipresent)
            .cloned()
            .collect();
        let mut saved = Vec::with_capacity(windows.len());
        for window in windows {
            let Some(loc) = self.space.element_location(&window) else {
                continue;
            };
            dismiss_popups(&window);
            self.space.unmap_elem(&window);
            set_activated(&window, false);
            saved.push((window, loc));
        }
        let current = &mut self.workspaces[self.current_workspace];
        current.windows = saved;
        current.focus = focus;

        // Afficher celles du bureau demandé.
        self.current_workspace = index;
        let target = &mut self.workspaces[index];
        let windows = std::mem::take(&mut target.windows);
        let focus = target.focus.take();
        for (window, loc) in windows {
            if window.alive() {
                self.space.map_element(window, loc, false);
            }
        }
        // Omniprésentes devant les fenêtres du bureau, puis couches.
        let omni: Vec<Window> = self
            .space
            .elements()
            .filter(|w| window_data(w).borrow().omnipresent)
            .cloned()
            .collect();
        for w in &omni {
            self.space.raise_element(w, false);
        }
        self.restack();
        let focus = focus
            .filter(|w| w.alive() && self.space.elements().any(|e| e == w))
            .or_else(|| self.space.elements().next_back().cloned());
        self.focus_window(focus.as_ref(), serial);
        self.refresh_pointer_focus();
        tracing::debug!(index, name = %self.workspaces[index].name, "bureau");
        self.persist_state();
    }

    pub fn switch_workspace_relative(&mut self, delta: isize) {
        let n = self.workspaces.len() as isize;
        let next = (self.current_workspace as isize + delta).rem_euclid(n);
        self.switch_workspace(next as usize);
    }

    /// Fenêtre sur tous les bureaux, ou seulement sur le courant.
    pub fn toggle_omnipresent(&mut self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        data.omnipresent = !data.omnipresent;
    }

    /// Toujours au-dessus (1), normale (0), toujours en dessous (-1) :
    /// demander la couche actuelle la remet à normale.
    pub fn set_stacking(&mut self, window: &Window, layer: i8) {
        {
            let mut data = window_data(window).borrow_mut();
            data.stacking = if data.stacking == layer { 0 } else { layer };
        }
        if self.space.element_location(window).is_some() {
            self.space.raise_element(window, false);
            self.restack();
        }
    }

    /// Envoie une fenêtre affichée sur le bureau `index` (au premier plan).
    pub fn move_to_workspace(&mut self, window: &Window, index: usize) {
        window_data(window).borrow_mut().omnipresent = false;
        if index == self.current_workspace || index >= self.workspaces.len() {
            return;
        }
        let Some(loc) = self.space.element_location(window) else {
            return;
        };
        let was_focused = self.focused_window().as_ref() == Some(window);
        dismiss_popups(window);
        self.space.unmap_elem(window);
        set_activated(window, false);
        self.workspaces[index].windows.push((window.clone(), loc));
        if was_focused {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer_focus();
    }

    /// Montre une fenêtre où qu'elle soit : change de bureau si besoin,
    /// la restaure si elle est miniaturisée, puis lui donne le focus.
    pub fn show_window(&mut self, window: &Window) {
        if !window.alive() {
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        // Application cachée : elle revient d'abord.
        self.unhide_window(window);
        if let Some(i) = self.miniaturized.iter().position(|m| m.window == *window) {
            self.restore(i, serial);
            return;
        }
        if let Some(ws) = self.workspace_of(window) {
            self.switch_workspace(ws);
        }
        self.focus_window(Some(window), serial);
    }
}
