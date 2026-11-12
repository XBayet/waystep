// SPDX-License-Identifier: GPL-3.0-or-later
//! Géométrie de l'espace de travail : zone utile (écran moins les barres
//! layer-shell et le dock),
//! placement des nouvelles fenêtres, maximisation et plein écran.

use smithay::{
    desktop::Window,
    output::Output,
    reexports::wayland_protocols::xdg::{
        decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        shell::server::xdg_toplevel,
    },
    utils::{Logical, Point, Rectangle, Size},
};
use waystep_config::Placement;

use crate::{
    shell::{has_ssd, window_data},
    Waystep,
};

/// Nombre de colonnes occupées par `tiles` tuiles de `tile` points sur une
/// sortie haute de `out_h` points (voir [`crate::shell::dock_slot`]).
pub fn dock_columns(tiles: usize, tile: i32, out_h: i32) -> i32 {
    if tiles == 0 {
        return 0;
    }
    let per_column = (out_h / tile).max(1) as usize;
    tiles.div_ceil(per_column) as i32
}

/// Placement « intelligent » de Window Maker : première position, de haut en
/// bas puis de gauche à droite, où un cadre de taille `size` tient dans `area`
/// sans chevaucher `others`. Les positions candidates sont les bords de la
/// zone et les bords droit/bas des fenêtres existantes.
pub fn smart_place(
    area: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
    others: &[Rectangle<i32, Logical>],
) -> Option<Point<i32, Logical>> {
    if size.w > area.size.w || size.h > area.size.h {
        return None;
    }
    let mut xs: Vec<i32> = std::iter::once(area.loc.x)
        .chain(others.iter().map(|r| r.loc.x + r.size.w))
        .collect();
    let mut ys: Vec<i32> = std::iter::once(area.loc.y)
        .chain(others.iter().map(|r| r.loc.y + r.size.h))
        .collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    for &y in &ys {
        for &x in &xs {
            let candidate = Rectangle::new((x, y).into(), size);
            if area.contains_rect(candidate) && !others.iter().any(|o| o.overlaps(candidate)) {
                return Some(candidate.loc);
            }
        }
    }
    None
}

/// Position en cascade de la `n`-ième fenêtre (coin du cadre).
fn cascade(area: Rectangle<i32, Logical>, n: i32, size: Size<i32, Logical>) -> Point<i32, Logical> {
    let step = 32;
    let offset = 48 + step * (n % 10);
    let x = (area.loc.x + offset).min(area.loc.x + (area.size.w - size.w).max(0));
    let y = (area.loc.y + offset).min(area.loc.y + (area.size.h - size.h).max(0));
    (x, y).into()
}

impl Waystep {
    /// Hauteurs de la barre de titre et de la barre de redimensionnement d'une
    /// fenêtre (nulles sans décorations, ou en plein écran).
    pub fn decoration_heights(&self, window: &Window) -> (i32, i32) {
        if self.decorated(window) {
            (
                self.theme.title_height.round() as i32,
                self.theme.resizebar_height.round() as i32,
            )
        } else {
            (0, 0)
        }
    }

    /// Waystep dessine-t-il le cadre de cette fenêtre ?
    pub fn decorated(&self, window: &Window) -> bool {
        has_ssd(window) && window_data(window).borrow().fullscreen.is_none()
    }

    /// Comme [`Self::decorated`], mais d'après l'état qui sera envoyé au
    /// client (la fenêtre peut ne pas avoir encore accepté ses décorations).
    fn will_be_decorated(&self, window: &Window) -> bool {
        window.toplevel().is_some_and(|t| {
            t.with_pending_state(|s| s.decoration_mode) == Some(DecorationMode::ServerSide)
        }) && window_data(window).borrow().fullscreen.is_none()
    }

    /// Rectangle d'une fenêtre cadre compris (barre de titre seule si enroulée).
    pub fn framed_rect(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let (th, rh) = self.decoration_heights(window);
        let h = if window_data(window).borrow().shaded {
            th
        } else {
            size.h + th + rh
        };
        Some(Rectangle::new(
            (loc.x, loc.y - th).into(),
            (size.w, h).into(),
        ))
    }

    /// Sortie qui contient le centre de la fenêtre, à défaut la première.
    pub fn output_of(&self, window: &Window) -> Option<Output> {
        let center = self.space.element_location(window).map(|loc| {
            let size = window.geometry().size;
            Point::<i32, Logical>::from((loc.x + size.w / 2, loc.y + size.h / 2))
        });
        center
            .and_then(|c| {
                self.space
                    .outputs()
                    .find(|o| self.space.output_geometry(o).is_some_and(|g| g.contains(c)))
                    .cloned()
            })
            .or_else(|| self.space.outputs().next().cloned())
    }

    /// Zone utile d'une sortie : la sortie moins les zones exclusives des
    /// barres layer-shell et, sur la sortie principale, les colonnes du dock.
    /// Les fenêtres s'y placent et s'y maximisent.
    pub fn usable_area(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let mut area = self.non_exclusive_zone(output)?;
        if self.space.outputs().next() == Some(output) {
            let tile = self.theme.tile_size.round() as i32;
            let columns = dock_columns(self.dock.len() + self.dockapps.len(), tile, area.size.h);
            area.size.w = (area.size.w - columns * tile).max(tile);
        }
        Some(area)
    }

    /// Place une nouvelle fenêtre à son premier affichage, selon la politique
    /// configurée.
    pub fn place_new_window(&mut self, window: &Window) {
        {
            let data = window_data(window).borrow();
            if data.maximized || data.fullscreen.is_some() || data.unmanaged {
                return;
            }
        }
        let Some(area) = self.output_of(window).and_then(|o| self.usable_area(&o)) else {
            return;
        };
        let (th, rh) = self.decoration_heights(window);
        let size = window.geometry().size;
        let framed: Size<i32, Logical> = (size.w, size.h + th + rh).into();
        let others: Vec<_> = self
            .space
            .elements()
            .filter(|w| *w != window)
            .filter_map(|w| self.framed_rect(w))
            .collect();
        let corner = match self.config.placement {
            Placement::Smart => smart_place(area, framed, &others),
            Placement::Center => Some(
                (
                    area.loc.x + (area.size.w - framed.w).max(0) / 2,
                    area.loc.y + (area.size.h - framed.h).max(0) / 2,
                )
                    .into(),
            ),
            Placement::Cascade => None,
        }
        .unwrap_or_else(|| cascade(area, others.len() as i32, framed));
        self.relocate(window, (corner.x, corner.y + th).into());
    }

    /// Déplace une fenêtre sans changer l'ordre d'empilement.
    pub fn relocate(&mut self, window: &Window, location: Point<i32, Logical>) {
        if self.space.element_location(window) == Some(location) {
            return;
        }
        let above: Vec<Window> = self
            .space
            .elements()
            .skip_while(|w| *w != window)
            .skip(1)
            .cloned()
            .collect();
        self.space.map_element(window.clone(), location, false);
        for w in &above {
            self.space.raise_element(w, false);
        }
        self.sync_x11_geometry(window);
    }

    /// Une fenêtre X11 doit connaître sa position et sa taille réelles
    /// (ses menus sont placés en coordonnées absolues).
    pub fn sync_x11_geometry(&self, window: &Window) {
        if let (Some(x), Some(loc)) = (window.x11_surface(), self.space.element_location(window)) {
            let rect = Rectangle::new(loc, x.geometry().size);
            if x.geometry() != rect {
                let _ = x.configure(rect);
            }
        }
    }

    /// Géométrie imposée du contenu (maximisée ou plein écran), s'il y en a une.
    fn imposed_geometry(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let (fullscreen, maximized) = {
            let data = window_data(window).borrow();
            (data.fullscreen.clone(), data.maximized)
        };
        if let Some(output) = fullscreen {
            return self
                .space
                .output_geometry(&output)
                .or_else(|| self.space.output_geometry(&self.output_of(window)?));
        }
        if !maximized {
            return None;
        }
        let area = self.usable_area(&self.output_of(window)?)?;
        let (th, rh) = if self.will_be_decorated(window) {
            (
                self.theme.title_height.round() as i32,
                self.theme.resizebar_height.round() as i32,
            )
        } else {
            (0, 0)
        };
        Some(Rectangle::new(
            (area.loc.x, area.loc.y + th).into(),
            (area.size.w, (area.size.h - th - rh).max(1)).into(),
        ))
    }

    /// Envoie au client la taille et les états imposés, et place la fenêtre.
    fn apply_geometry(&mut self, window: &Window) {
        if let Some(x) = window.x11_surface().cloned() {
            let (fullscreen, maximized) = {
                let data = window_data(window).borrow();
                (data.fullscreen.is_some(), data.maximized)
            };
            let _ = x.set_fullscreen(fullscreen);
            let _ = x.set_maximized(maximized && !fullscreen);
            if let Some(rect) = self.imposed_geometry(window) {
                if x.geometry() != rect {
                    let _ = x.configure(rect);
                }
                self.relocate(window, rect.loc);
            }
            return;
        }
        let Some(toplevel) = window.toplevel().cloned() else {
            return;
        };
        let (fullscreen, maximized) = {
            let data = window_data(window).borrow();
            (data.fullscreen.is_some(), data.maximized)
        };
        let imposed = self.imposed_geometry(window);
        toplevel.with_pending_state(|s| {
            for (state, on) in [
                (xdg_toplevel::State::Fullscreen, fullscreen),
                (xdg_toplevel::State::Maximized, maximized && !fullscreen),
            ] {
                if on {
                    s.states.set(state);
                } else {
                    s.states.unset(state);
                }
            }
            if let Some(rect) = imposed {
                s.size = Some(rect.size);
            }
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
        if let Some(rect) = imposed {
            self.relocate(window, rect.loc);
        }
    }

    /// Mémorise la géométrie « normale » avant de la quitter.
    fn save_restore_geometry(&self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        if data.maximized || data.fullscreen.is_some() {
            return;
        }
        data.restore = self
            .space
            .element_location(window)
            .map(|loc| Rectangle::new(loc, window.geometry().size));
    }

    /// Revient à la géométrie mémorisée (taille laissée au client si inconnue).
    fn restore_geometry(&mut self, window: &Window) {
        let restore = window_data(window).borrow_mut().restore.take();
        if let Some(x) = window.x11_surface().cloned() {
            let _ = x.set_fullscreen(false);
            let _ = x.set_maximized(false);
            if let Some(r) = restore.filter(|r| r.size.w > 0 && r.size.h > 0) {
                let _ = x.configure(r);
                self.relocate(window, r.loc);
            }
            return;
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                s.size = restore.map(|r| r.size).filter(|s| s.w > 0 && s.h > 0);
            });
        }
        self.apply_geometry(window);
        if let Some(r) = restore {
            self.relocate(window, r.loc);
        }
    }

    pub fn set_maximized(&mut self, window: &Window, on: bool) {
        if window_data(window).borrow().maximized == on {
            return;
        }
        self.save_restore_geometry(window);
        {
            let mut data = window_data(window).borrow_mut();
            data.maximized = on;
            if on {
                data.shaded = false;
            }
        }
        if on || window_data(window).borrow().fullscreen.is_some() {
            self.apply_geometry(window);
        } else {
            self.restore_geometry(window);
        }
        self.refresh_pointer_focus();
    }

    /// `output` : sortie demandée par le client, sinon celle de la fenêtre.
    pub fn set_fullscreen(&mut self, window: &Window, on: bool, output: Option<Output>) {
        if window_data(window).borrow().fullscreen.is_some() == on {
            return;
        }
        self.save_restore_geometry(window);
        let output = output.or_else(|| self.output_of(window));
        {
            let mut data = window_data(window).borrow_mut();
            data.fullscreen = if on { output } else { None };
            if on {
                data.shaded = false;
            }
        }
        if on || window_data(window).borrow().maximized {
            self.apply_geometry(window);
        } else {
            self.restore_geometry(window);
        }
        self.refresh_pointer_focus();
    }

    /// Quitte l'état maximisé quand l'utilisateur déplace ou redimensionne la
    /// fenêtre : elle garde sa taille courante.
    pub fn drop_maximized(&mut self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        if !data.maximized {
            return;
        }
        data.maximized = false;
        data.restore = None;
        drop(data);
        if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Maximized);
            });
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        }
    }

    /// Réajuste les fenêtres maximisées ou plein écran quand la zone utile
    /// change (écran redimensionné, dock-app ajoutée ou retirée, décorations
    /// acceptées par le client…). Ne fait rien si tout est déjà en place.
    pub fn refit_windows(&mut self) {
        self.arrange_layers();
        self.place_x11_dockapps();
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| {
                let d = window_data(w).borrow();
                d.maximized || d.fullscreen.is_some()
            })
            .cloned()
            .collect();
        for window in windows {
            // Sortie de plein écran disparue : la fenêtre suit la sortie qui la contient.
            let gone = window_data(&window)
                .borrow()
                .fullscreen
                .as_ref()
                .is_some_and(|o| self.space.output_geometry(o).is_none());
            if gone {
                let output = self.output_of(&window);
                window_data(&window).borrow_mut().fullscreen = output;
            }
            self.apply_geometry(&window);
        }
    }

    /// Nombre de fenêtres, depuis le haut de la pile, dessinées au-dessus du
    /// dock : jusqu'à la plus haute fenêtre plein écran incluse.
    pub fn windows_above_dock(&self) -> usize {
        self.space
            .elements()
            .rev()
            .position(|w| window_data(w).borrow().fullscreen.is_some())
            .map_or(0, |i| i + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn dock_columns_count() {
        assert_eq!(dock_columns(0, 64, 800), 0);
        assert_eq!(dock_columns(12, 64, 800), 1);
        assert_eq!(dock_columns(13, 64, 800), 2);
        assert_eq!(dock_columns(3, 64, 40), 3);
    }

    #[test]
    fn smart_place_fills_free_space() {
        let area = rect(0, 0, 1216, 800);
        let size = (500, 400).into();
        assert_eq!(smart_place(area, size, &[]), Some((0, 0).into()));
        // À droite de la première fenêtre.
        let first = rect(0, 0, 500, 400);
        assert_eq!(smart_place(area, size, &[first]), Some((500, 0).into()));
        // Plus de place sur la première rangée : sous la première fenêtre.
        let second = rect(500, 0, 500, 400);
        assert_eq!(
            smart_place(area, size, &[first, second]),
            Some((0, 400).into())
        );
        // Écran plein ou fenêtre trop grande : pas de place.
        let third = rect(0, 400, 1216, 400);
        assert_eq!(smart_place(area, size, &[first, second, third]), None);
        assert_eq!(smart_place(area, (2000, 10).into(), &[]), None);
    }

    #[test]
    fn cascade_stays_in_area() {
        let area = rect(0, 0, 1216, 800);
        assert_eq!(cascade(area, 0, (500, 400).into()), (48, 48).into());
        assert_eq!(cascade(area, 1, (500, 400).into()), (80, 80).into());
        // Grande fenêtre : collée au bord pour rester visible.
        assert_eq!(cascade(area, 3, (1200, 790).into()), (16, 10).into());
    }
}
