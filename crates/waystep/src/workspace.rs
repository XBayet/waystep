// SPDX-License-Identifier: GPL-3.0-or-later
//! Bureaux virtuels. Les fenêtres du bureau courant vivent dans l'espace
//! Smithay ; celles des autres bureaux sont mises de côté avec leur position
//! et leur ordre d'empilement, et retrouvent l'espace au retour.
//!
//! # Place dans l'ensemble
//!
//! Smithay ne connaît pas les bureaux : son `Space` est un seul plan. Waystep
//! simule les bureaux en retirant de l'espace (`unmap_elem`) les fenêtres
//! du bureau qu'on quitte, rangées dans `Waystep::workspaces`, et en y
//! remettant (`map_element`) celles du bureau qu'on rejoint. Une fenêtre
//! d'un bureau caché n'est pas fermée : son client continue de tourner, il
//! n'est simplement plus affiché.
//!
//! Le changement de bureau est demandé par le Clip (`shell.rs`), les
//! raccourcis (`input.rs`), les menus, le bord de l'écran (`edges.rs`) ou une
//! barre des tâches qui active une fenêtre d'un autre bureau
//! (`show_window`). Le nombre et les noms des bureaux viennent de la
//! configuration (et changent au rechargement, voir `ipc.rs`).
//!
//! # Notions rencontrées ici
//!
//! - *Popup* (Wayland) : menu ou info-bulle d'un client, rattaché à sa
//!   fenêtre ; on les ferme avant de cacher la fenêtre.
//! - *Sérial* : `SERIAL_COUNTER.next_serial()` fabrique un nouveau numéro
//!   d'événement quand le compositeur change le focus de lui-même, sans
//!   action directe de l'utilisateur à citer.
//! - `std::mem::take` : prend le contenu d'un champ en y laissant une valeur
//!   vide ; utile pour déplacer une liste hors d'une structure qu'on ne
//!   possède pas entièrement.
//! - `rem_euclid` : reste toujours positif, pour boucler du premier bureau
//!   au dernier (`-1 mod 4 = 3`).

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
///
/// Pour le bureau affiché, `windows` est vide : ses fenêtres sont dans
/// l'espace Smithay. La liste n'est remplie que quand on le quitte.
pub struct Workspace {
    /// Nom affiché (Clip, menus, sélecteur).
    pub name: String,
    /// Fenêtres mises de côté (bureau non affiché), de la plus basse à la plus haute.
    pub windows: Vec<(Window, Point<i32, Logical>)>,
    /// Fenêtre qui avait le focus quand on a quitté ce bureau.
    pub focus: Option<Window>,
    /// Lanceurs retenus par le Clip sur ce bureau.
    pub clip: Vec<waystep_config::Launcher>,
}

impl Workspace {
    /// Bureau vide. Le nom est pris *par valeur* (`String`) : le bureau en
    /// devient propriétaire.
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
///
/// La liste est d'abord copiée dans un `Vec` : on ne peut pas fermer des
/// popups tout en parcourant la liste que Smithay en tient.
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
    /// Rend aussi le rang du bureau. `find_map` s'arrête au premier bureau
    /// pour lequel la fermeture rend `Some`.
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

    /// Oublie une fenêtre détruite : retirée des bureaux cachés et de leur
    /// mémoire du focus (sinon on garderait une fenêtre morte).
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
    ///
    /// Déroulé : les fenêtres du bureau courant (sauf les omniprésentes)
    /// sont retirées de l'espace avec leur position, de la plus basse à la
    /// plus haute ; celles du bureau demandé y sont remises dans le même
    /// ordre ; le focus revient à la fenêtre qui l'avait, à défaut à celle du
    /// dessus. Le bureau courant est enregistré dans `state.kdl`.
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
        // `&mut self.workspaces[…]` : emprunt modifiable d'un seul élément du
        // vecteur, le temps de deux affectations.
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
        // Focus : la fenêtre mémorisée si elle existe encore et est affichée,
        // sinon la plus haute de l'espace.
        let focus = focus
            .filter(|w| w.alive() && self.space.elements().any(|e| e == w))
            .or_else(|| self.space.elements().next_back().cloned());
        self.focus_window(focus.as_ref(), serial);
        self.refresh_pointer_focus();
        tracing::debug!(index, name = %self.workspaces[index].name, "bureau");
        self.persist_state();
    }

    /// Passe au bureau suivant (`delta` = 1) ou précédent (-1), en boucle.
    /// `isize` est un entier signé, nécessaire pour un décalage négatif.
    pub fn switch_workspace_relative(&mut self, delta: isize) {
        let n = self.workspaces.len() as isize;
        let next = (self.current_workspace as isize + delta).rem_euclid(n);
        self.switch_workspace(next as usize);
    }

    /// Fenêtre sur tous les bureaux, ou seulement sur le courant. Une fenêtre
    /// omniprésente reste simplement dans l'espace aux changements de bureau.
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
    ///
    /// La fenêtre perd son omniprésence. Elle est ajoutée en fin de liste du
    /// bureau cible, donc au sommet de sa pile. Si elle avait le focus, il
    /// passe à la fenêtre du dessus du bureau courant.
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
    ///
    /// Utilisée quand on choisit une fenêtre dans le menu des fenêtres, par
    /// une appicon d'application ou depuis une barre des tâches.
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
