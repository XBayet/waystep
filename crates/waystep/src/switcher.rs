// SPDX-License-Identifier: GPL-3.0-or-later
//! Sélecteur de fenêtres (Alt-Tab), le « switch panel » de Window Maker :
//! tant que le modificateur du raccourci reste enfoncé, Tab passe à la
//! fenêtre suivante dans un panneau d'icônes ; au relâchement, la fenêtre
//! choisie prend le focus (restaurée si elle était miniaturisée). Échap
//! annule.
//!
//! # Rôle dans l'ensemble
//!
//! `input.rs` reconnaît le raccourci et appelle [`Waystep::switch_window`],
//! puis [`Waystep::switcher_commit`] ou [`Waystep::switcher_cancel`] quand les
//! modificateurs sont relâchés ou qu'Échap est pressé. Pendant ce temps,
//! `render.rs` dessine le panneau d'après [`Waystep::switcher_layout`] et
//! [`Waystep::switcher_title`]. L'état tient dans `state.switcher`, une
//! `Option<Switcher>` : `None` quand le sélecteur est fermé.
//!
//! La liste des fenêtres est figée à l'ouverture : une fenêtre fermée pendant
//! le choix reste dans la liste, d'où le test `alive()` au moment de valider.
//!
//! Notions Rust : `Option::take()` (prend la valeur en laissant `None` à sa
//! place, ce qui ferme le sélecteur et récupère son contenu d'un seul geste),
//! les plages `a..b` (`std::ops::Range`), l'opérateur `?` sur des `Option`,
//! et un module de tests pour les deux fonctions de calcul pures.

use smithay::{
    desktop::Window,
    output::Output,
    utils::{IsAlive, Logical, Rectangle, SERIAL_COUNTER},
};
use waystep_config::Modifiers;

use crate::{
    shell::{title_and_app_id, window_data, Cached},
    Waystep,
};

/// État du sélecteur ouvert.
///
/// `index` est la position de la fenêtre choisie dans `windows`. Le cache
/// du panneau a pour clé (`index`, scale) ; `render.rs` le redessine quand
/// l'un des deux change.
pub struct Switcher {
    /// Fenêtres dans l'ordre du cycle (la plus récente d'abord).
    pub windows: Vec<Window>,
    pub index: usize,
    /// Modificateurs du raccourci : le choix est validé quand ils sont relâchés.
    pub mods: Modifiers,
    /// Sortie où le panneau s'affiche.
    pub output: Option<Output>,
    pub cache: Option<Cached<(usize, f64)>>,
}

/// Rang suivant (ou précédent) dans un cycle de `len` éléments.
///
/// Le recul ajoute `len` avant de soustraire : les entiers `usize` sont non
/// signés, `0 - 1` serait un dépassement de capacité. Une liste vide donne 0.
pub fn step(index: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

/// Tranche de `len` éléments à afficher quand seuls `capacity` tiennent,
/// contenant `selected`.
///
/// La sélection est tenue autant que possible au milieu de la tranche, sans
/// déborder aux extrémités. `saturating_sub` s'arrête à 0 au lieu de passer
/// sous zéro.
pub fn visible_range(len: usize, capacity: usize, selected: usize) -> std::ops::Range<usize> {
    if len <= capacity {
        return 0..len;
    }
    let start = selected.saturating_sub(capacity / 2).min(len - capacity);
    start..start + capacity
}

impl Waystep {
    /// Fenêtres du cycle : celles du bureau courant, de la plus haute à la
    /// plus basse (la plus récemment active d'abord), puis les miniaturisées.
    ///
    /// Les fenêtres non gérées (menus X11…) sont exclues ; les fenêtres des
    /// autres bureaux ne sont pas dans l'espace, donc pas dans le cycle.
    /// Les deux sources sont enchaînées en un seul itérateur (`chain`), puis
    /// copiées dans un vecteur (`cloned().collect()`) pour que la liste ne
    /// dépende plus de `self`.
    pub fn cycle_windows(&self) -> Vec<Window> {
        self.space
            .elements()
            .rev()
            .filter(|w| !window_data(w).borrow().unmanaged)
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .filter(|w| w.alive())
            .cloned()
            .collect()
    }

    /// Alt-Tab : ouvre le sélecteur ou passe à la fenêtre suivante.
    ///
    /// `mods` sont les modificateurs du raccourci. Appelée aussi par les
    /// actions `FocusNext` et `FocusPrevious` avec des modificateurs vides :
    /// le choix est alors immédiat, sans panneau.
    ///
    /// Le panneau s'ouvre sur la sortie sous le pointeur (sinon la première
    /// sortie), avec la fenêtre suivante déjà sélectionnée : un Alt-Tab
    /// bref ramène donc à la fenêtre précédente.
    pub fn switch_window(&mut self, forward: bool, mods: Modifiers) {
        // Sélecteur déjà ouvert : avancer ou reculer d'un cran.
        if let Some(s) = self.switcher.as_mut() {
            s.index = step(s.index, s.windows.len(), forward);
            s.cache = None;
            return;
        }
        // Sinon, ouverture : le comportement dépend du nombre de fenêtres.
        let windows = self.cycle_windows();
        match windows.len() {
            0 => {}
            // Une seule fenêtre : rien à choisir.
            1 => self.activate_window(&windows[0]),
            n => {
                // Sans modificateur à relâcher (raccourci sur une touche
                // seule), le choix est immédiat.
                if !(mods.alt || mods.ctrl || mods.logo || mods.shift) {
                    let i = step(0, n, forward);
                    self.activate_window(&windows[i]);
                    return;
                }
                let pointer = self
                    .seat
                    .get_pointer()
                    .map(|p| p.current_location())
                    .unwrap_or_default();
                let output = self
                    .space
                    .output_under(pointer)
                    .next()
                    .or_else(|| self.space.outputs().next())
                    .cloned();
                self.switcher = Some(Switcher {
                    index: step(0, n, forward),
                    windows,
                    mods,
                    output,
                    cache: None,
                });
            }
        }
    }

    /// Modificateurs relâchés : la fenêtre choisie prend le focus.
    pub fn switcher_commit(&mut self) {
        let Some(s) = self.switcher.take() else {
            return;
        };
        if let Some(w) = s.windows.get(s.index) {
            if w.alive() {
                let w = w.clone();
                self.activate_window(&w);
            }
        }
    }

    /// Échap : ferme le sélecteur sans changer de fenêtre.
    pub fn switcher_cancel(&mut self) {
        self.switcher = None;
    }

    /// Donne le focus à une fenêtre et la met au premier plan, en la
    /// restaurant si elle est miniaturisée.
    ///
    /// Une fenêtre qui n'est ni miniaturisée ni dans l'espace (fermée, ou
    /// passée sur un autre bureau entre-temps) est ignorée. Le sérial
    /// Wayland accompagne le changement de focus clavier.
    pub fn activate_window(&mut self, window: &Window) {
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(i) = self.miniaturized.iter().position(|m| &m.window == window) {
            self.restore(i, serial);
        } else if self.space.element_location(window).is_some() {
            self.focus_window(Some(window), serial);
        }
    }

    /// Titre affiché sous le panneau.
    ///
    /// Titre de la fenêtre sélectionnée, ou son app_id si elle n'a pas de
    /// titre ; chaîne vide si le sélecteur est fermé.
    pub fn switcher_title(&self) -> String {
        self.switcher
            .as_ref()
            .and_then(|s| s.windows.get(s.index))
            .map(|w| {
                let (title, app_id) = title_and_app_id(w);
                if title.is_empty() {
                    app_id
                } else {
                    title
                }
            })
            .unwrap_or_default()
    }

    /// Rectangle (logique) du panneau sur sa sortie, et tranche affichée.
    ///
    /// Le panneau est centré sur sa sortie et occupe au plus 90 % de sa
    /// largeur ; au-delà, seule une tranche des fenêtres est affichée. Chaque
    /// `?` renvoie `None` si un maillon manque (sélecteur fermé, sortie
    /// disparue).
    pub fn switcher_layout(&self) -> Option<(Rectangle<i32, Logical>, std::ops::Range<usize>)> {
        let s = self.switcher.as_ref()?;
        let geo = self.space.output_geometry(s.output.as_ref()?)?;
        let capacity = waystep_render::switch_panel_capacity(&self.theme, geo.size.w as f64 * 0.9);
        let range = visible_range(s.windows.len(), capacity, s.index);
        let (w, h) = waystep_render::switch_panel_size(&self.theme, range.len());
        let (w, h) = (w.round() as i32, h.round() as i32);
        let loc = (
            geo.loc.x + (geo.size.w - w) / 2,
            geo.loc.y + (geo.size.h - h) / 2,
        );
        Some((Rectangle::new(loc.into(), (w, h).into()), range))
    }
}

// Tests des calculs purs du cycle et de la tranche visible.
#[cfg(test)]
mod tests {
    use super::*;

    /// Le cycle boucle dans les deux sens et tolère une liste vide.
    #[test]
    fn cycle_steps_wrap() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(0, 0, true), 0);
    }

    /// La tranche visible contient la sélection, la centre si possible et
    /// reste dans les bornes aux extrémités.
    #[test]
    fn visible_slice_follows_selection() {
        assert_eq!(visible_range(3, 10, 2), 0..3);
        assert_eq!(visible_range(20, 5, 0), 0..5);
        assert_eq!(visible_range(20, 5, 10), 8..13);
        assert_eq!(visible_range(20, 5, 19), 15..20);
    }
}
