// SPDX-License-Identifier: GPL-3.0-or-later
//! Ce qui dépend de l'endroit où se trouve le pointeur : focus au survol
//! (et mise au premier plan différée), coins actifs, bulles d'aide.
//!
//! # Rôle dans l'ensemble
//!
//! `input.rs` appelle [`Waystep::pointer_moved`] à chaque mouvement du
//! pointeur. Ce module décide alors, d'après ce qui est sous le pointeur
//! (une [`Target`] calculée par `shell.rs`), de trois comportements :
//! - le focus au survol (« sloppy ») : la fenêtre survolée reçoit le focus
//!   clavier aussitôt, et passe au premier plan après un délai configurable ;
//! - les coins actifs : une action configurée se déclenche si le pointeur
//!   reste un moment dans un coin de l'écran ;
//! - les bulles d'aide : après un court délai, une bulle décrit la tuile,
//!   l'appicon ou le titre tronqué survolé. `render.rs` la dessine.
//!
//! # Minuteries calloop
//!
//! Les trois comportements sont différés. Chacun enregistre une minuterie
//! dans la boucle d'événements calloop (`insert_source`) et garde le
//! jeton (`RegistrationToken`) renvoyé, pour pouvoir l'annuler
//! (`loop_handle.remove`) si le pointeur bouge avant l'échéance. La
//! fermeture de la minuterie reçoit l'état `state` du compositeur à
//! l'échéance ; elle est `move`, c'est-à-dire qu'elle emporte une copie des
//! valeurs qu'elle utilise, car elle s'exécutera bien après le retour de la
//! fonction qui l'a créée. Elle renvoie `TimeoutAction::Drop` pour ne se
//! déclencher qu'une fois. Retirer un jeton déjà expiré est sans effet :
//! calloop vérifie que le jeton désigne toujours la même source.

use std::time::Duration;

use smithay::{
    desktop::Window,
    reexports::calloop::{
        timer::{TimeoutAction, Timer},
        RegistrationToken,
    },
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};
use waystep_config::FocusMode;

use crate::{
    shell::{title_and_app_id, window_data, Cached, Part, Target},
    Waystep,
};

/// Délai avant qu'une bulle apparaisse (ms).
const BALLOON_DELAY: u64 = 600;
/// Taille (pt) de la zone d'un coin actif.
///
/// Une bande de deux unités logiques sur chaque bord : le pointeur est bloqué
/// au bord de l'écran, il y arrive donc sans viser précisément.
const CORNER: f64 = 2.0;

/// Bulle d'aide affichée.
///
/// Créée par `show_balloon` à l'échéance du délai, avec un cache vide ;
/// `render.rs` la dessine et remplit le cache (clé : le scale).
pub struct Balloon {
    pub text: String,
    /// Coin haut gauche (logique).
    pub at: Point<i32, Logical>,
    pub width: i32,
    pub cache: Option<Cached<f64>>,
}

/// État du survol, rangé dans `state.hover`.
///
/// `#[derive(Default)]` fait générer un état initial où tous les champs
/// valent leur valeur par défaut (`None` pour une `Option`). Les champs
/// privés (sans `pub`) ne sont modifiables que depuis ce module.
#[derive(Default)]
pub struct Hover {
    /// Mise au premier plan programmée (focus au survol).
    raise: Option<(Window, RegistrationToken)>,
    /// Coin où se trouve le pointeur, son minuteur, et s'il a déjà agi.
    corner: Option<(usize, Option<RegistrationToken>)>,
    /// Ce que la bulle décrirait, son minuteur.
    balloon_target: Option<(String, Rectangle<i32, Logical>, RegistrationToken)>,
    pub balloon: Option<Balloon>,
}

/// Coin (rang dans `HotCorners::NAMES`) où se trouve `pos` sur une sortie
/// de géométrie `out`.
///
/// Ordre des rangs : 0 haut gauche, 1 haut droit, 2 bas gauche, 3 bas
/// droit. Le `match` sur le quadruplet de booléens utilise `_` pour les
/// conditions indifférentes ; les cas sont essayés dans l'ordre.
pub fn corner_at(out: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> Option<usize> {
    let (x0, y0) = (out.loc.x as f64, out.loc.y as f64);
    let (x1, y1) = (x0 + out.size.w as f64, y0 + out.size.h as f64);
    let left = pos.x - x0 < CORNER;
    let right = x1 - pos.x <= CORNER;
    let top = pos.y - y0 < CORNER;
    let bottom = y1 - pos.y <= CORNER;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(0),
        (_, true, true, _) => Some(1),
        (true, _, _, true) => Some(2),
        (_, true, _, true) => Some(3),
        _ => None,
    }
}

impl Waystep {
    /// Le pointeur a bougé (hors grab) : focus au survol, coins, bulles.
    ///
    /// Session verrouillée : tout est annulé. Pendant un grab (déplacement de
    /// fenêtre, glisser), ou quand un menu ou le sélecteur Alt-Tab est
    /// ouvert, ni focus au survol ni bulle. Un grab du pointeur est l'état où
    /// le compositeur capture tous les événements du pointeur pour une
    /// opération en cours, jusqu'au relâchement du bouton. Les coins actifs,
    /// eux, sont toujours suivis (et désactivés pendant un grab).
    pub fn pointer_moved(&mut self, pos: Point<f64, Logical>) {
        if self.is_locked() {
            self.clear_hover();
            return;
        }
        let grabbed = self.seat.get_pointer().is_some_and(|p| p.is_grabbed());
        let target = self.target_at(pos);
        if !grabbed && !self.menu_open() && self.switcher.is_none() {
            if self.config.focus_mode == FocusMode::Sloppy {
                if let Target::Window(w, _) = &target {
                    self.sloppy_focus(w);
                }
            }
            self.update_balloon(&target, pos);
        } else {
            self.hide_balloon();
        }
        self.update_hot_corner(pos, grabbed);
    }

    /// Annule bulle, mise au premier plan programmée et minuterie de coin.
    /// `Option::take()` vide le champ en rendant son contenu, ce qui permet
    /// de retirer le jeton en même temps.
    fn clear_hover(&mut self) {
        self.hide_balloon();
        if let Some((_, token)) = self.hover.raise.take() {
            self.loop_handle.remove(token);
        }
        if let Some((_, Some(token))) = self.hover.corner.take() {
            self.loop_handle.remove(token);
        }
    }

    // --- Focus au survol -----------------------------------------------------

    /// Focus au survol : la fenêtre reçoit le focus clavier tout de suite,
    /// sans passer devant (dernier argument `false` de `set_focus`). Si
    /// `raise_delay` n'est pas nul, une minuterie la met au premier plan
    /// plus tard, à condition qu'elle ait encore le focus à ce moment. Les
    /// fenêtres non gérées (menus X11…) et la fenêtre déjà active sont
    /// ignorées. Une seule mise au premier plan est en attente à la fois.
    fn sloppy_focus(&mut self, window: &Window) {
        if window_data(window).borrow().unmanaged || self.focused_window().as_ref() == Some(window)
        {
            return;
        }
        self.set_focus(Some(window), SERIAL_COUNTER.next_serial(), false);
        if let Some((_, token)) = self.hover.raise.take() {
            self.loop_handle.remove(token);
        }
        let delay = self.config.raise_delay;
        if delay == 0 {
            return;
        }
        let w = window.clone();
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(delay as u64)),
            move |_, _, state| {
                state.hover.raise = None;
                // Toujours la fenêtre active : elle passe devant.
                if w.alive() && state.focused_window().as_ref() == Some(&w) {
                    state.space.raise_element(&w, true);
                    crate::udev::wake(state);
                }
                TimeoutAction::Drop
            },
        );
        if let Ok(token) = inserted {
            self.hover.raise = Some((window.clone(), token));
        }
    }

    // --- Coins actifs --------------------------------------------------------

    /// Coins actifs : suit le coin occupé par le pointeur.
    ///
    /// Étape 1 : déterminer le coin (seulement s'il a une action). Étape 2 :
    /// si c'est le même qu'avant, ne rien faire, la minuterie court déjà ou a
    /// déjà agi. Étape 3 : sinon annuler l'ancienne minuterie et, si le
    /// pointeur est dans un coin, en lancer une nouvelle. À l'échéance, le
    /// jeton est remis à `None` mais le coin reste mémorisé : l'action ne se
    /// répète pas tant que le pointeur ne ressort pas du coin.
    fn update_hot_corner(&mut self, pos: Point<f64, Logical>, grabbed: bool) {
        let corners = &self.config.hot_corners;
        let corner = if grabbed || !corners.any() {
            None
        } else {
            self.space
                .output_under(pos)
                .next()
                .and_then(|o| self.space.output_geometry(o))
                .and_then(|g| corner_at(g, pos))
                .filter(|&c| corners.actions[c].is_some())
        };
        if self.hover.corner.as_ref().map(|(c, _)| *c) == corner {
            return;
        }
        if let Some((_, Some(token))) = self.hover.corner.take() {
            self.loop_handle.remove(token);
        }
        let Some(c) = corner else {
            return;
        };
        let delay = self.config.hot_corners.delay as u64;
        // Si la minuterie n'a pas pu être enregistrée, le coin est retenu
        // sans jeton (`inserted.ok()` vaut `None`) : l'action ne partira pas.
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(delay)),
            move |_, _, state| {
                // Une seule fois tant que le pointeur reste dans le coin.
                if let Some((current, token)) = state.hover.corner.as_mut() {
                    if *current == c {
                        *token = None;
                        if let Some(action) = state.config.hot_corners.actions[c].clone() {
                            state.run_action(action);
                            crate::udev::wake(state);
                        }
                    }
                }
                TimeoutAction::Drop
            },
        );
        self.hover.corner = Some((c, inserted.ok()));
    }

    // --- Bulles ----------------------------------------------------------------

    /// Texte de la bulle pour ce qui est sous le pointeur, et la zone qu'il
    /// décrit (la bulle se place dessous).
    ///
    /// Selon la cible : numéro et nom du bureau pour le Clip, nom du tiroir,
    /// commande d'un lanceur, app_id d'une dock-app, titre d'une fenêtre
    /// miniaturisée, etc. Pour une barre de titre, la bulle ne sert qu'à
    /// montrer un titre trop long pour être lu en entier. Chaque `?` renvoie
    /// `None` (pas de bulle) si la cible a disparu entre-temps. `&mut self`
    /// est nécessaire pour mesurer le texte.
    fn balloon_text(&mut self, target: &Target) -> Option<(String, Rectangle<i32, Logical>)> {
        match target {
            Target::DockTile(i) => {
                let rect = self.dock_tile_rect(*i)?;
                let tile = self.dock.get(*i)?;
                let text = if tile.clip {
                    let n = self.current_workspace;
                    let name = self
                        .workspaces
                        .get(n)
                        .map(|w| crate::i18n::workspace_name(&w.name))
                        .unwrap_or_default();
                    format!("{} — {name}", n + 1)
                } else if let Some(d) = tile.launcher.as_ref().and_then(|l| l.drawer.as_ref()) {
                    d.name.clone()
                } else if let Some(l) = &tile.launcher {
                    l.command.join(" ")
                } else {
                    "Waystep".into()
                };
                Some((text, rect))
            }
            Target::DockApp(j) => {
                let rect = self.dock_tile_rect(self.dock.len() + j)?;
                Some((self.dockapps.get(*j)?.app_id.clone(), rect))
            }
            Target::AppIcon(i) => {
                let rect = self.appicon_rect(*i)?;
                let (title, app_id) = title_and_app_id(&self.miniaturized.get(*i)?.window);
                Some((if title.is_empty() { app_id } else { title }, rect))
            }
            Target::App(j) => {
                let rect = self.app_icon_rect(*j)?;
                let id = self.app_icons.get(*j)?.id.clone();
                let label = self
                    .app_windows(&id)
                    .first()
                    .map(|w| title_and_app_id(w).1)
                    .unwrap_or(id);
                Some((label, rect))
            }
            Target::Row(row, k) => {
                let rect = self.row_rect(*row, *k)?;
                let text = match self.row_items(*row).get(*k)? {
                    crate::rows::RowItem::Launcher(l) => l.command.join(" "),
                    crate::rows::RowItem::Attracted(id) => id.clone(),
                };
                Some((text, rect))
            }
            Target::Window(w, Part::Title) => {
                // Seulement un titre tronqué dans sa barre.
                let frame = self.frame(w)?;
                let (title, _) = title_and_app_id(w);
                // Place disponible pour le titre (entre les boutons), moins une
                // petite marge, comparée à la largeur du texte en gras.
                let room = self
                    .theme
                    .titlebar_layout(frame.title.size.w as f64)
                    .title
                    .w
                    - 8.0;
                let width = self
                    .text
                    .measure(&title, self.theme.title_font_size as f32, true);
                (width as f64 > room).then_some((title, frame.title))
            }
            _ => None,
        }
    }

    /// Programme ou annule la bulle pour la cible survolée.
    ///
    /// Si la bulle voulue (texte et zone) est celle déjà programmée ou
    /// affichée, rien ne change : bouger à l'intérieur d'une tuile ne
    /// relance pas le délai. Sinon l'ancienne disparaît et, si un texte non
    /// vide est voulu, une minuterie l'affichera après `BALLOON_DELAY`. La
    /// minuterie relit `balloon_target` à l'échéance plutôt que de capturer le
    /// texte ; elle capture seulement la position du pointeur, qui centre la
    /// bulle.
    fn update_balloon(&mut self, target: &Target, pos: Point<f64, Logical>) {
        let wanted = if self.config.balloons {
            self.balloon_text(target)
        } else {
            None
        };
        let same = match (&wanted, &self.hover.balloon_target) {
            (Some((t, r)), Some((t2, r2, _))) => t == t2 && r == r2,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.hide_balloon();
        let Some((text, rect)) = wanted.filter(|(t, _)| !t.is_empty()) else {
            return;
        };
        let at_pointer = pos;
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(BALLOON_DELAY)),
            move |_, _, state| {
                if let Some((text, rect, _)) = state.hover.balloon_target.as_ref() {
                    let (text, rect) = (text.clone(), *rect);
                    state.show_balloon(text, rect, at_pointer);
                }
                TimeoutAction::Drop
            },
        );
        if let Ok(token) = inserted {
            self.hover.balloon_target = Some((text, rect, token));
        }
    }

    /// Crée la bulle sous la zone décrite (au-dessus si elle sortirait de
    /// l'écran), centrée horizontalement sur le pointeur et gardée dans la
    /// sortie. `udev::wake` demande un nouveau rendu des écrans au repos.
    fn show_balloon(
        &mut self,
        text: String,
        rect: Rectangle<i32, Logical>,
        pos: Point<f64, Logical>,
    ) {
        let width = waystep_render::balloon_width(&self.theme, &mut self.text, &text).ceil() as i32;
        let height = waystep_render::BALLOON_HEIGHT as i32;
        let Some(geo) = self
            .space
            .output_under(pos)
            .next()
            .and_then(|o| self.space.output_geometry(o))
        else {
            return;
        };
        // Sous la zone décrite, sinon au-dessus ; toujours dans l'écran.
        let mut y = rect.loc.y + rect.size.h + 4;
        if y + height > geo.loc.y + geo.size.h {
            y = rect.loc.y - height - 4;
        }
        let x = (pos.x as i32 - width / 2)
            .clamp(geo.loc.x, (geo.loc.x + geo.size.w - width).max(geo.loc.x));
        self.hover.balloon = Some(Balloon {
            text,
            at: (x, y).into(),
            width,
            cache: None,
        });
        crate::udev::wake(self);
    }

    /// Masque la bulle et annule sa minuterie éventuelle. Appelée aussi par
    /// `menu.rs` à l'ouverture d'un menu.
    pub fn hide_balloon(&mut self) {
        if let Some((_, _, token)) = self.hover.balloon_target.take() {
            self.loop_handle.remove(token);
        }
        self.hover.balloon = None;
    }
}

// Test de la détection des coins actifs, fonction pure testable sans
// compositeur.
#[cfg(test)]
mod tests {
    use super::*;

    /// Les quatre coins sont reconnus jusqu'au dernier pixel de la sortie
    /// (1279, 799), et un point au bord mais hors des coins n'en est pas un.
    #[test]
    fn corners() {
        let out = Rectangle::new((0, 0).into(), (1280, 800).into());
        let at = |x: f64, y: f64| Point::<f64, Logical>::from((x, y));
        assert_eq!(corner_at(out, at(0.0, 0.0)), Some(0));
        assert_eq!(corner_at(out, at(1279.0, 0.5)), Some(1));
        assert_eq!(corner_at(out, at(0.0, 799.0)), Some(2));
        assert_eq!(corner_at(out, at(1279.0, 799.0)), Some(3));
        assert_eq!(corner_at(out, at(10.0, 0.0)), None);
        assert_eq!(corner_at(out, at(640.0, 400.0)), None);
    }
}
