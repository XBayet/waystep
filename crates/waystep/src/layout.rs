// SPDX-License-Identifier: GPL-3.0-or-later
//! Géométrie de l'espace de travail : zone utile (écran moins les barres
//! layer-shell et le dock),
//! placement des nouvelles fenêtres, maximisation et plein écran.
//!
//! # Place dans l'ensemble
//!
//! Ce module répond à « où va cette fenêtre, et quelle taille lui impose-t-on ? ».
//! Il est en deux parties :
//!
//! - des fonctions libres, de pur calcul (`dock_columns`, `smart_place`,
//!   `snap_rect`, `drop_zone`, `cascade`), testées par le module `tests` en
//!   bas du fichier ;
//! - des méthodes de `Waystep` qui appliquent ces calculs aux fenêtres :
//!   placement au premier affichage (appelé par `handlers/compositor.rs` et
//!   `xwayland.rs`), maximisation, plein écran, ancrage sur une moitié ou un
//!   quart d'écran (appelés par les menus, les raccourcis, les requêtes des
//!   clients et le grab de déplacement `grabs/move_grab.rs`).
//!
//! L'état de chaque fenêtre (maximisée, ancrée, plein écran, géométrie à
//! restaurer) est rangé dans son `WindowData` (`shell.rs`).
//!
//! # Notions Wayland
//!
//! - *Zone exclusive* : bande qu'une barre layer-shell (waybar…) réserve au
//!   bord d'un écran ; les fenêtres ne doivent pas la recouvrir.
//! - *État en attente* (`with_pending_state`) puis `send_pending_configure` :
//!   Smithay accumule les changements (taille, états `Maximized`,
//!   `Fullscreen`, `Tiled…`) et les envoie au client en un seul *configure*.
//!   Le client choisit ensuite sa taille réelle ; on ne peut que la
//!   proposer. Avant le tout premier configure (`is_initial_configure_sent`),
//!   rien n'est envoyé : Smithay s'en charge au premier commit.
//! - Une fenêtre X11 reçoit au contraire sa géométrie directement
//!   (`x.configure(rect)`), avec position absolue.
//!
//! # Notions Rust rencontrées ici
//!
//! - `impl Fn(Point) -> bool` en paramètre : « n'importe quelle fonction ou
//!   fermeture de cette signature ». Cela permet de tester `drop_zone` avec
//!   des fermetures simples au lieu d'un vrai `Space`.
//! - Itérateurs chaînés (`once(…).chain(…).collect()`,
//!   `skip_while(…).skip(1)`) : chaque étape transforme la suite précédente,
//!   rien n'est calculé avant `collect()`.
//! - `drop(data)` rend explicitement un emprunt de `RefCell` avant la fin du
//!   bloc, pour pouvoir réemprunter ensuite.

use smithay::{
    backend::renderer::element::solid::SolidColorBuffer,
    desktop::Window,
    output::Output,
    reexports::wayland_protocols::xdg::{
        decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        shell::server::xdg_toplevel,
    },
    utils::{Logical, Point, Rectangle, Size},
};
use waystep_config::{Placement, SnapZone};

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
///
/// `None` si la fenêtre est plus grande que la zone ou qu'aucune case libre
/// ne convient : l'appelant passe alors en cascade.
pub fn smart_place(
    area: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
    others: &[Rectangle<i32, Logical>],
) -> Option<Point<i32, Logical>> {
    if size.w > area.size.w || size.h > area.size.h {
        return None;
    }
    // Abscisses et ordonnées candidates, triées et sans doublon (`dedup`
    // retire les doublons voisins, d'où le tri préalable).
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
    // Parcours ligne par ligne : la première case qui tient dans la zone et
    // ne touche aucune fenêtre l'emporte. `for &y in &ys` emprunte la liste
    // et copie chaque entier dans `y`.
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

/// États xdg que l'on retire d'un coup quand une fenêtre reprend sa taille
/// libre. Tableau de taille fixe (`[T; 5]`), connu à la compilation.
const TILED_OR_MAXIMIZED: [xdg_toplevel::State; 5] = [
    xdg_toplevel::State::Maximized,
    xdg_toplevel::State::TiledLeft,
    xdg_toplevel::State::TiledRight,
    xdg_toplevel::State::TiledTop,
    xdg_toplevel::State::TiledBottom,
];

/// Rectangle d'une zone d'ancrage dans la zone utile `area`.
///
/// Chaque axe est traité à part : moitié de début, moitié de fin, ou toute
/// la longueur. Pour une dimension impaire, la moitié de fin reçoit le
/// point en plus, si bien que les deux moitiés couvrent toute la zone.
pub fn snap_rect(area: Rectangle<i32, Logical>, zone: SnapZone) -> Rectangle<i32, Logical> {
    let (left, right, top, bottom) = zone.edges();
    let half_w = area.size.w / 2;
    let half_h = area.size.h / 2;
    let (x, w) = match (left, right) {
        (true, false) => (area.loc.x, half_w),
        (false, true) => (area.loc.x + half_w, area.size.w - half_w),
        _ => (area.loc.x, area.size.w),
    };
    let (y, h) = match (top, bottom) {
        (true, false) => (area.loc.y, half_h),
        (false, true) => (area.loc.y + half_h, area.size.h - half_h),
        _ => (area.loc.y, area.size.h),
    };
    Rectangle::new((x, y).into(), (w, h).into())
}

/// Ce que devient une fenêtre lâchée contre un bord de l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZone {
    /// Bord haut : la fenêtre est maximisée.
    Maximize,
    /// Bord gauche ou droit (et coins) : la fenêtre est ancrée.
    Snap(SnapZone),
}

/// Distance (points) au bord de l'écran qui déclenche l'ancrage.
const EDGE: f64 = 4.0;

/// Zone d'ancrage désignée par le pointeur `pos` sur une sortie de
/// géométrie `out` ; `outer(p)` dit si `p` est hors de toute sortie (les
/// bords partagés entre deux écrans n'ancrent pas : le pointeur les franchit).
pub fn drop_zone(
    out: Rectangle<i32, Logical>,
    pos: Point<f64, Logical>,
    outer: impl Fn(Point<i32, Logical>) -> bool,
) -> Option<DropZone> {
    // Bords touchés : le pointeur est à moins de `EDGE` points du bord, et
    // le point juste au-delà n'appartient à aucune sortie.
    let (x0, y0) = (out.loc.x as f64, out.loc.y as f64);
    let (x1, y1) = (x0 + out.size.w as f64, y0 + out.size.h as f64);
    let (px, py) = (pos.x as i32, pos.y as i32);
    let left = pos.x - x0 < EDGE && outer((out.loc.x - 1, py).into());
    let right = x1 - pos.x <= EDGE && outer((out.loc.x + out.size.w, py).into());
    let top = pos.y - y0 < EDGE && outer((px, out.loc.y - 1).into());
    // Coins : le long d'un bord latéral, près du haut ou du bas.
    let corner = (out.size.h as f64 / 8.0).max(48.0);
    let near_top = pos.y - y0 < corner;
    let near_bottom = y1 - pos.y <= corner;
    // Bord latéral d'abord (moitié ou quart selon la hauteur), puis bord haut.
    // `_ => return None` sort de la fonction depuis l'intérieur du `match`.
    Some(match (left, right) {
        (true, _) if near_top => DropZone::Snap(SnapZone::TopLeft),
        (true, _) if near_bottom => DropZone::Snap(SnapZone::BottomLeft),
        (true, _) => DropZone::Snap(SnapZone::Left),
        (_, true) if near_top => DropZone::Snap(SnapZone::TopRight),
        (_, true) if near_bottom => DropZone::Snap(SnapZone::BottomRight),
        (_, true) => DropZone::Snap(SnapZone::Right),
        _ if top => DropZone::Maximize,
        _ => return None,
    })
}

/// Aperçu de la zone d'ancrage pendant un déplacement : un voile et un
/// liseré aux couleurs d'accent.
#[derive(Debug, Default)]
pub struct SnapPreview {
    /// Zone affichée ; `None` : pas d'aperçu.
    pub rect: Option<Rectangle<i32, Logical>>,
    /// Voile, puis les liserés haut, bas, gauche et droit.
    pub buffers: [SolidColorBuffer; 5],
}

impl SnapPreview {
    /// Épaisseur du liseré, en points.
    const BORDER: i32 = 2;
    /// Couleurs prémultipliées (accent bleu, voile à 25 %, liseré à 80 %).
    const FILL: [f32; 4] = [0.052, 0.13, 0.224, 0.25];
    const LINE: [f32; 4] = [0.166, 0.414, 0.715, 0.8];

    /// Change la zone affichée, appelée par le grab de déplacement à chaque
    /// mouvement. Les tampons de couleur unie ne sont redimensionnés que
    /// s'il y a une zone ; `let … else { return }` sort sinon.
    pub fn set(&mut self, rect: Option<Rectangle<i32, Logical>>) {
        self.rect = rect;
        let Some(r) = rect else { return };
        let b = Self::BORDER;
        self.buffers[0].update(r.size, Self::FILL);
        self.buffers[1].update((r.size.w, b), Self::LINE);
        self.buffers[2].update((r.size.w, b), Self::LINE);
        self.buffers[3].update((b, r.size.h), Self::LINE);
        self.buffers[4].update((b, r.size.h), Self::LINE);
    }

    /// Position (logique) de chaque tampon, pour `render.rs` : les liserés
    /// d'abord, le voile en dernier (la liste va de l'avant vers l'arrière).
    /// `vec![…]` est une macro qui construit un `Vec` à partir d'une liste.
    pub fn parts(&self) -> Vec<(&SolidColorBuffer, Point<i32, Logical>)> {
        let Some(r) = self.rect else {
            return Vec::new();
        };
        let b = Self::BORDER;
        let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
        vec![
            (&self.buffers[1], (x, y).into()),
            (&self.buffers[2], (x, y + h - b).into()),
            (&self.buffers[3], (x, y).into()),
            (&self.buffers[4], (x + w - b, y).into()),
            (&self.buffers[0], (x, y).into()),
        ]
    }
}

/// Position en cascade de la `n`-ième fenêtre (coin du cadre).
///
/// Décalage de 32 points par fenêtre, sur un cycle de 10, borné pour que le
/// cadre reste dans la zone (collé au bord s'il est trop grand).
fn cascade(area: Rectangle<i32, Logical>, n: i32, size: Size<i32, Logical>) -> Point<i32, Logical> {
    let step = 32;
    let offset = 48 + step * (n % 10);
    let x = (area.loc.x + offset).min(area.loc.x + (area.size.w - size.w).max(0));
    let y = (area.loc.y + offset).min(area.loc.y + (area.size.h - size.h).max(0));
    (x, y).into()
}

// Méthodes de `Waystep` liées à la géométrie des fenêtres.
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
    /// C'est sur cette sortie qu'elle se maximise ou s'ancre.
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
    ///
    /// La « sortie principale » est la première de l'espace : c'est elle qui
    /// porte le dock. Les dock-apps occupent des tuiles du dock et comptent
    /// donc dans le nombre de colonnes.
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
    ///
    /// Les calculs portent sur le cadre complet (barre de titre et barre de
    /// redimensionnement comprises) ; la position finale est celle du
    /// contenu, donc décalée de la hauteur du titre. Les fenêtres déjà
    /// maximisées, plein écran ou non gérées gardent leur position.
    pub fn place_new_window(&mut self, window: &Window) {
        // Étape 1 : cas exclus. Le bloc limite la durée de l'emprunt `data`.
        {
            let data = window_data(window).borrow();
            if data.maximized || data.fullscreen.is_some() || data.unmanaged {
                return;
            }
        }
        let Some(area) = self.output_of(window).and_then(|o| self.usable_area(&o)) else {
            return;
        };
        // Étape 2 : taille du cadre et rectangles des autres fenêtres.
        let (th, rh) = self.decoration_heights(window);
        let size = window.geometry().size;
        let framed: Size<i32, Logical> = (size.w, size.h + th + rh).into();
        let others: Vec<_> = self
            .space
            .elements()
            .filter(|w| *w != window)
            .filter_map(|w| self.framed_rect(w))
            .collect();
        // Étape 3 : politique configurée ; si elle ne trouve rien (ou vaut
        // `Cascade`), repli sur la cascade.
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
    ///
    /// `Space::map_element` remet la fenêtre en haut de la pile : on note
    /// d'abord les fenêtres situées au-dessus d'elle, puis on les remonte
    /// une à une pour rétablir l'ordre.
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
    ///
    /// Plein écran : toute la sortie. Maximisée : la zone utile. Ancrée : la
    /// zone d'ancrage dans la zone utile. Dans ces deux derniers cas, la
    /// place du cadre est retirée en haut et en bas.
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
        let snap = window_data(window).borrow().snap;
        if !maximized && snap.is_none() {
            return None;
        }
        let mut area = self.usable_area(&self.output_of(window)?)?;
        if let (false, Some(zone)) = (maximized, snap) {
            area = snap_rect(area, zone);
        }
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
    ///
    /// Point de passage commun de la maximisation, du plein écran, de
    /// l'ancrage et de `refit_windows`.
    fn apply_geometry(&mut self, window: &Window) {
        // Cas X11 : états et géométrie sont appliqués directement.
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
        // Cas Wayland : les états xdg sont posés dans l'état en attente, avec
        // la taille imposée, puis envoyés dans un seul configure.
        let Some(toplevel) = window.toplevel().cloned() else {
            return;
        };
        let (fullscreen, maximized) = {
            let data = window_data(window).borrow();
            (data.fullscreen.is_some(), data.maximized)
        };
        let imposed = self.imposed_geometry(window);
        // Fenêtre ancrée : les bords collés à l'écran sont « tuilés » (le
        // client y retire ombres et coins arrondis).
        let (tl, tr, tt, tb) = window_data(window)
            .borrow()
            .snap
            .filter(|_| !maximized && !fullscreen)
            .map_or((false, false, false, false), SnapZone::edges);
        toplevel.with_pending_state(|s| {
            for (state, on) in [
                (xdg_toplevel::State::Fullscreen, fullscreen),
                (xdg_toplevel::State::Maximized, maximized && !fullscreen),
                (xdg_toplevel::State::TiledLeft, tl),
                (xdg_toplevel::State::TiledRight, tr),
                (xdg_toplevel::State::TiledTop, tt),
                (xdg_toplevel::State::TiledBottom, tb),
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

    /// Mémorise la géométrie « normale » avant de la quitter. Rien n'est noté
    /// si la fenêtre est déjà maximisée, ancrée ou plein écran : on garde la
    /// géométrie libre mémorisée la première fois.
    fn save_restore_geometry(&self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        if data.maximized || data.fullscreen.is_some() || data.snap.is_some() {
            return;
        }
        data.restore = self
            .space
            .element_location(window)
            .map(|loc| Rectangle::new(loc, window.geometry().size));
    }

    /// Revient à la géométrie mémorisée (taille laissée au client si inconnue).
    /// Pour une fenêtre Wayland, `s.size = None` laisse le client choisir.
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

    /// Maximise (`on`) ou rend sa taille libre à une fenêtre.
    ///
    /// Si la fenêtre est aussi en plein écran, le plein écran reste
    /// prioritaire : on réapplique la géométrie imposée au lieu de restaurer.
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
                // Maximiser une fenêtre ancrée : la restaurer ensuite rend sa
                // géométrie libre, pas l'ancrage.
                data.snap = None;
            }
        }
        if on || window_data(window).borrow().fullscreen.is_some() {
            self.apply_geometry(window);
        } else {
            self.restore_geometry(window);
        }
        self.refresh_pointer_focus();
    }

    /// Met une fenêtre en plein écran ou l'en sort.
    ///
    /// `output` : sortie demandée par le client, sinon celle de la fenêtre.
    /// En sortant du plein écran, une fenêtre encore maximisée ou ancrée
    /// retrouve cet état ; sinon elle reprend sa géométrie libre.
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
        if on || {
            let data = window_data(window).borrow();
            data.maximized || data.snap.is_some()
        } {
            self.apply_geometry(window);
        } else {
            self.restore_geometry(window);
        }
        self.refresh_pointer_focus();
    }

    /// Ancre la fenêtre sur une zone de l'écran (`None` : la libère, elle
    /// reprend sa géométrie d'avant).
    ///
    /// Sans effet en plein écran. Ancrer une fenêtre maximisée lui retire la
    /// maximisation.
    pub fn set_snap(&mut self, window: &Window, zone: Option<SnapZone>) {
        let current = {
            let data = window_data(window).borrow();
            if data.fullscreen.is_some() {
                return;
            }
            data.snap
        };
        if current == zone && !window_data(window).borrow().maximized {
            return;
        }
        match zone {
            Some(zone) => {
                self.save_restore_geometry(window);
                {
                    let mut data = window_data(window).borrow_mut();
                    data.maximized = false;
                    data.shaded = false;
                    data.snap = Some(zone);
                }
                if let Some(x) = window.x11_surface() {
                    let _ = x.set_maximized(false);
                }
                self.apply_geometry(window);
            }
            None => {
                window_data(window).borrow_mut().snap = None;
                if window_data(window).borrow().maximized {
                    self.apply_geometry(window);
                } else {
                    self.restore_geometry(window);
                }
            }
        }
        self.refresh_pointer_focus();
    }

    /// Rend sa géométrie libre à une fenêtre maximisée ou ancrée.
    pub fn restore_window(&mut self, window: &Window) {
        if window_data(window).borrow().maximized {
            self.set_maximized(window, false);
        } else {
            self.set_snap(window, None);
        }
    }

    /// Zone d'ancrage sous le pointeur pendant un déplacement, avec le
    /// rectangle que la fenêtre (cadre compris) occuperait.
    ///
    /// Appelée par le grab de déplacement à chaque mouvement, pour l'aperçu
    /// et pour l'ancrage au relâchement. Désactivée par l'option
    /// `edge_snapping` de la configuration.
    pub fn drop_zone_at(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(DropZone, Rectangle<i32, Logical>)> {
        if !self.config.edge_snapping {
            return None;
        }
        let output = self.space.output_under(pos).next()?.clone();
        let geo = self.space.output_geometry(&output)?;
        let outer = |p: Point<i32, Logical>| {
            !self
                .space
                .outputs()
                .any(|o| self.space.output_geometry(o).is_some_and(|g| g.contains(p)))
        };
        let zone = drop_zone(geo, pos, outer)?;
        let area = self.usable_area(&output)?;
        Some((
            zone,
            match zone {
                DropZone::Maximize => area,
                DropZone::Snap(z) => snap_rect(area, z),
            },
        ))
    }

    /// Fenêtre lâchée sur une zone d'ancrage (`rect` : la zone, sur la
    /// sortie visée). `origin` : position d'avant le déplacement, où la
    /// fenêtre revient quand on la restaure.
    pub fn drop_window(
        &mut self,
        window: &Window,
        (zone, rect): (DropZone, Rectangle<i32, Logical>),
        origin: Rectangle<i32, Logical>,
    ) {
        // La fenêtre est d'abord centrée sur la zone visée : maximisation et
        // ancrage suivent la sortie qui contient son centre.
        let size = window.geometry().size;
        self.relocate(
            window,
            (
                rect.loc.x + (rect.size.w - size.w) / 2,
                rect.loc.y + (rect.size.h - size.h) / 2,
            )
                .into(),
        );
        match zone {
            DropZone::Maximize => self.set_maximized(window, true),
            DropZone::Snap(z) => self.set_snap(window, Some(z)),
        }
        window_data(window).borrow_mut().restore = Some(origin);
    }

    /// Fenêtre maximisée ou ancrée qu'on commence à déplacer : elle reprend
    /// sa taille libre, sous le pointeur (`grab` : point saisi, gardé à la
    /// même proportion de la largeur). Renvoie sa nouvelle position et sa
    /// géométrie libre (position d'avant l'ancrage, taille rendue).
    pub fn detach_for_move(
        &mut self,
        window: &Window,
        grab: Point<f64, Logical>,
    ) -> Option<(Point<i32, Logical>, Rectangle<i32, Logical>)> {
        // Étape 1 : l'état imposé est oublié, la géométrie libre récupérée.
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let restore = {
            let mut data = window_data(window).borrow_mut();
            data.maximized = false;
            data.snap = None;
            data.restore.take()
        };
        // Taille libre inconnue (maximisée dès l'ouverture) : le client la
        // choisit ; en attendant, la moitié de la taille actuelle sert de repère.
        let known = restore.map(|r| r.size).filter(|s| s.w > 0 && s.h > 0);
        let free = known.unwrap_or((size.w / 2, size.h / 2).into());
        // Étape 2 : nouvelle position, pour que le point saisi reste sous le
        // pointeur à la même proportion de la largeur.
        let ratio = if size.w > 0 {
            ((grab.x - loc.x as f64) / size.w as f64).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let new_loc: Point<i32, Logical> =
            ((grab.x - ratio * free.w as f64).round() as i32, loc.y).into();
        // Étape 3 : le client est prévenu (X11 : géométrie directe ; Wayland :
        // états retirés et taille libre proposée, ou laissée à son choix).
        if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
            let _ = x.configure(Rectangle::new(new_loc, free));
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for state in TILED_OR_MAXIMIZED {
                    s.states.unset(state);
                }
                s.size = known;
            });
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        }
        self.relocate(window, new_loc);
        Some((
            new_loc,
            Rectangle::new(restore.map_or(new_loc, |r| r.loc), free),
        ))
    }

    /// Quitte l'état maximisé ou ancré quand l'utilisateur redimensionne la
    /// fenêtre : elle garde sa taille courante.
    pub fn drop_imposed(&mut self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        if !data.maximized && data.snap.is_none() {
            return;
        }
        data.maximized = false;
        data.snap = None;
        data.restore = None;
        drop(data);
        if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for state in TILED_OR_MAXIMIZED {
                    s.states.unset(state);
                }
            });
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        }
    }

    /// Réajuste les fenêtres maximisées ou plein écran quand la zone utile
    /// change (écran redimensionné, dock-app ajoutée ou retirée, décorations
    /// acceptées par le client…). Ne fait rien si tout est déjà en place.
    ///
    /// Les surfaces layer-shell et les dock-apps X11 sont replacées d'abord,
    /// car elles déterminent la zone utile. La liste des fenêtres est copiée
    /// (`cloned().collect()`) avant la boucle : `apply_geometry` modifie
    /// l'espace, qu'on ne peut pas parcourir en même temps.
    pub fn refit_windows(&mut self) {
        self.arrange_layers();
        self.place_x11_dockapps();
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| {
                let d = window_data(w).borrow();
                d.maximized || d.snap.is_some() || d.fullscreen.is_some()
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
    /// Sert à `render.rs` et à `target_at` (`shell.rs`) pour garder le même
    /// ordre à l'affichage et au clic.
    pub fn windows_above_dock(&self) -> usize {
        self.space
            .elements()
            .rev()
            .position(|w| window_data(w).borrow().fullscreen.is_some())
            .map_or(0, |i| i + 1)
    }
}

// Tests des fonctions de calcul pur : pas besoin de compositeur, seulement
// des rectangles. `use super::*` importe tout le module parent.
#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    /// Le nombre de colonnes du dock suit le remplissage (12 tuiles de 64
    /// tiennent sur 800 points), et un écran trop bas donne une colonne par
    /// tuile.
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

    /// Dimensions impaires : la moitié de fin prend le point en trop, sans
    /// trou ni chevauchement entre les deux moitiés.
    #[test]
    fn snap_rects_split_area() {
        let area = rect(10, 20, 1001, 801);
        assert_eq!(snap_rect(area, SnapZone::Left), rect(10, 20, 500, 801));
        assert_eq!(snap_rect(area, SnapZone::Right), rect(510, 20, 501, 801));
        assert_eq!(snap_rect(area, SnapZone::Top), rect(10, 20, 1001, 400));
        assert_eq!(
            snap_rect(area, SnapZone::BottomRight),
            rect(510, 420, 501, 401)
        );
        assert_eq!(snap_rect(area, SnapZone::TopLeft), rect(10, 20, 500, 400));
    }

    /// Seuls les bords extérieurs de l'ensemble des écrans ancrent ; le
    /// bas de l'écran n'ancre jamais.
    #[test]
    fn drop_zones_on_outer_edges_only() {
        let out = rect(0, 0, 1280, 800);
        let single = |p: Point<i32, Logical>| !out.contains(p);
        let at = |x: f64, y: f64| Point::<f64, Logical>::from((x, y));
        assert_eq!(
            drop_zone(out, at(0.0, 400.0), single),
            Some(DropZone::Snap(SnapZone::Left))
        );
        assert_eq!(
            drop_zone(out, at(1279.0, 400.0), single),
            Some(DropZone::Snap(SnapZone::Right))
        );
        assert_eq!(
            drop_zone(out, at(600.0, 0.0), single),
            Some(DropZone::Maximize)
        );
        assert_eq!(
            drop_zone(out, at(0.0, 10.0), single),
            Some(DropZone::Snap(SnapZone::TopLeft))
        );
        assert_eq!(
            drop_zone(out, at(1279.0, 790.0), single),
            Some(DropZone::Snap(SnapZone::BottomRight))
        );
        assert_eq!(drop_zone(out, at(600.0, 400.0), single), None);
        assert_eq!(drop_zone(out, at(600.0, 799.0), single), None);
        // Un second écran à droite : le bord commun n'ancre pas.
        let right = rect(1280, 0, 1280, 800);
        let dual = |p: Point<i32, Logical>| !out.contains(p) && !right.contains(p);
        assert_eq!(drop_zone(out, at(1279.0, 400.0), dual), None);
        assert_eq!(drop_zone(right, at(1280.0, 400.0), dual), None);
        assert_eq!(
            drop_zone(right, at(2559.0, 400.0), dual),
            Some(DropZone::Snap(SnapZone::Right))
        );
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
