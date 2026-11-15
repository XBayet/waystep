// SPDX-License-Identifier: GPL-3.0-or-later
//! Gestion des fenêtres façon Window Maker : cadres (barre de titre, barre de
//! redimensionnement), shade, miniaturisation en appicons, dock et focus.
//!
//! # Place dans l'ensemble
//!
//! Ce module est le cœur « gestionnaire de fenêtres » de Waystep. Il fournit :
//!
//! - les données que Waystep attache à chaque fenêtre (`WindowData` :
//!   enroulée, maximisée, plein écran, couche d'empilement…) et les petites
//!   fonctions libres qui interrogent une `Window` (titre, surface, cible du
//!   focus, décorations côté serveur) ;
//! - le *test de position* (`target_at`) : quel élément se trouve sous le
//!   pointeur, menus, barres layer-shell, dock, appicons ou fenêtres, dans
//!   l'ordre d'affichage. `input.rs` s'en sert à chaque clic et mouvement ;
//! - le traitement du clic gauche sur les éléments de Waystep
//!   (`handle_left_press`) : boutons de la barre de titre, double-clic,
//!   début d'un déplacement ou d'un redimensionnement, glisser vers le dock ;
//! - le focus clavier (`focus_window`, `set_focus`) et l'empilement
//!   (`restack`) ; la miniaturisation et la restauration.
//!
//! La géométrie (zone utile, placement, maximisation) est dans `layout.rs`,
//! le dessin dans `render.rs`, le dock interactif dans `dock.rs`, les
//! déplacements à la souris dans `grabs/`.
//!
//! # Notions Wayland
//!
//! - Une `Window` Smithay enveloppe soit une fenêtre Wayland (surface au rôle
//!   `xdg_toplevel`), soit une fenêtre X11 venue d'XWayland ; d'où les
//!   nombreux `if let Some(x) = window.x11_surface()`.
//! - *Configure* : message par lequel le compositeur propose un état à une
//!   fenêtre (taille, activée, maximisée…) ; le client l'applique et répond
//!   par un *commit* de sa surface.
//! - *Sérial* (`Serial`) : numéro unique attaché à un événement d'entrée ;
//!   les requêtes qui en dépendent (focus, grab) le citent pour prouver
//!   qu'elles répondent à une action réelle de l'utilisateur.
//! - *Grab du pointeur* : pendant un déplacement ou un redimensionnement, un
//!   objet (`MoveSurfaceGrab`, `ResizeSurfaceGrab`) reçoit tous les
//!   événements du pointeur à la place des clients, jusqu'au relâchement.
//! - *SSD* (server-side decorations) : le compositeur dessine le cadre ; à
//!   l'inverse, en CSD, le client dessine ses propres décorations.
//!
//! # Notions Rust rencontrées ici
//!
//! - `RefCell<T>` : *mutabilité intérieure*. Une `Window` est partagée (on la
//!   clone, ce qui copie un pointeur), et les données qu'on y attache ne
//!   sont accessibles que par une référence partagée `&`. `RefCell` permet
//!   quand même de les modifier : `borrow()` pour lire, `borrow_mut()` pour
//!   écrire, avec une vérification à l'exécution (deux `borrow_mut`
//!   simultanés font paniquer le programme).
//! - Génériques : `Cached<K>` est une structure paramétrée par le type de sa
//!   clé, ce qui sert à plusieurs caches différents.
//! - `match` avec gardes (`Target::DockTile(i) if …`) et motifs imbriqués
//!   (`Target::Window(window, Part::Content)`).
//! - `pub(crate)` : visible dans toute la crate, mais pas au-dehors.

use std::{cell::RefCell, time::Instant};

use smithay::{
    backend::renderer::element::memory::MemoryRenderBuffer,
    desktop::{Window, WindowSurfaceType},
    input::pointer::{Focus, GrabStartData as PointerGrabStartData, MotionEvent},
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
            shell::server::xdg_toplevel,
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{IsAlive, Logical, Point, Rectangle, Serial, SERIAL_COUNTER},
    wayland::{
        compositor::with_states,
        shell::{wlr_layer::Layer, xdg::XdgToplevelSurfaceData},
    },
};
use waystep_config::Launcher;

use crate::{
    grabs::{resize_grab::ResizeEdge, MoveSurfaceGrab, ResizeSurfaceGrab},
    Waystep,
};

/// Délai maximal entre deux clics d'un double-clic.
const DOUBLE_CLICK_MS: u128 = 400;

/// Texture mise en cache, avec la clé qui l'a produite.
///
/// Dessiner une barre de titre ou une tuile coûte cher (rendu logiciel) :
/// on garde l'image tant que sa clé (largeur, titre, scale…) ne change pas.
/// `K` est un paramètre de type : chaque cache choisit sa propre clé.
pub struct Cached<K> {
    pub key: K,
    pub buffer: MemoryRenderBuffer,
    pub size: (u32, u32),
}

/// Clé du cache de décorations : ce qui change l'aspect.
#[derive(Debug, Clone, PartialEq)]
pub struct DecoKey {
    pub width: i32,
    pub title: String,
    pub focused: bool,
    pub scale: f64,
}

/// Données que Waystep attache à chaque fenêtre.
///
/// Rangées dans les `user_data` de la `Window` (voir [`window_data`]) : elles
/// suivent ainsi la fenêtre partout, y compris sur les autres bureaux ou
/// quand elle est miniaturisée, et disparaissent avec elle.
#[derive(Default)]
pub struct WindowData {
    /// Enroulée (shade) : seule la barre de titre reste visible.
    pub shaded: bool,
    /// Fenêtre non gérée (menu X11…) : ni cadre, ni placement, ni focus.
    pub unmanaged: bool,
    /// Une entrée par scale : une fenêtre à cheval sur deux écrans de scales
    /// différents ne redessine pas sa barre de titre à chaque trame.
    pub title_cache: Vec<Cached<DecoKey>>,
    /// Barre de redimensionnement mise en cache, clé (largeur, scale).
    pub resize_cache: Vec<Cached<(i32, f64)>>,
    /// Maximisée dans la zone utile de sa sortie.
    pub maximized: bool,
    /// En plein écran sur cette sortie (sans décorations, au-dessus du dock).
    pub fullscreen: Option<smithay::output::Output>,
    /// Toujours au-dessus (1), normale (0) ou toujours en dessous (-1).
    pub stacking: i8,
    /// Visible sur tous les bureaux.
    pub omnipresent: bool,
    /// Ancrée sur une moitié ou un quart de la zone utile de sa sortie.
    pub snap: Option<waystep_config::SnapZone>,
    /// Géométrie du contenu avant maximisation, ancrage ou plein écran.
    pub restore: Option<Rectangle<i32, Logical>>,
}

/// Données Waystep d'une fenêtre, créées vides au premier accès.
///
/// La valeur rendue est un *emprunt* (`&`) lié à `window` : le compilateur
/// interdit de la garder plus longtemps que la fenêtre elle-même. Le
/// `unwrap()` ne peut pas échouer, puisque la ligne précédente vient
/// d'insérer la donnée si elle manquait.
pub fn window_data(window: &Window) -> &RefCell<WindowData> {
    window
        .user_data()
        .insert_if_missing(|| RefCell::new(WindowData::default()));
    window.user_data().get::<RefCell<WindowData>>().unwrap()
}

/// Surface principale d'une fenêtre (Wayland, ou X11 une fois associée).
pub fn toplevel_surface(window: &Window) -> Option<WlSurface> {
    smithay::wayland::seat::WaylandFocus::wl_surface(window).map(|s| s.into_owned())
}

/// Demande poliment à une fenêtre de se fermer.
pub fn close_window(window: &Window) {
    if let Some(t) = window.toplevel() {
        t.send_close();
    } else if let Some(x) = window.x11_surface() {
        let _ = x.close();
    }
}

/// Cible du clavier pour une fenêtre.
pub fn focus_target(window: &Window) -> Option<crate::focus::FocusTarget> {
    match window.x11_surface() {
        Some(x) => Some(crate::focus::FocusTarget::X11(x.clone())),
        None => toplevel_surface(window).map(crate::focus::FocusTarget::Surface),
    }
}

/// La cible du clavier est-elle cette fenêtre ?
pub fn is_focus_of(window: &Window, focus: &crate::focus::FocusTarget) -> bool {
    match focus {
        crate::focus::FocusTarget::X11(x) => window.x11_surface() == Some(x),
        crate::focus::FocusTarget::Surface(s) => toplevel_surface(window).as_ref() == Some(s),
    }
}

/// Titre et app_id d'une fenêtre.
///
/// Pour une fenêtre X11, l'app_id est la classe WM_CLASS. Pour une fenêtre
/// Wayland, titre et app_id sont lus dans les données de la surface, gardées
/// derrière un `Mutex` par Smithay (`lock()`). Valeurs vides si inconnues.
pub fn title_and_app_id(window: &Window) -> (String, String) {
    if let Some(x) = window.x11_surface() {
        return (x.title(), x.class());
    }
    let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else {
        return (String::new(), String::new());
    };
    with_states(&surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .map(|d| {
                let d = d.lock().unwrap();
                (
                    d.title.clone().unwrap_or_default(),
                    d.app_id.clone().unwrap_or_default(),
                )
            })
            .unwrap_or_default()
    })
}

/// La fenêtre utilise-t-elle les décorations dessinées par Waystep ?
///
/// Pour une fenêtre Wayland, c'est le mode négocié par le protocole
/// xdg-decoration (`handlers/protocols.rs`) ; pour une fenêtre X11, c'est
/// déduit de ses propriétés.
pub fn has_ssd(window: &Window) -> bool {
    if let Some(x) = window.x11_surface() {
        // Fenêtre X11 : décorée par Waystep sauf menus et fenêtres qui se
        // décorent elles-mêmes (indications Motif).
        return !x.is_override_redirect()
            && !x.is_decorated()
            && !window_data(window).borrow().unmanaged;
    }
    window
        .toplevel()
        .is_some_and(|t| t.current_state().decoration_mode == Some(DecorationMode::ServerSide))
}

/// Partie d'une fenêtre sous le pointeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Content,
    Title,
    Miniaturize,
    Close,
    Resize(ResizeEdge),
}

/// Ce qui se trouve sous le pointeur, de l'avant vers l'arrière.
///
/// Une `enum` Rust est un type somme : chaque variante peut porter ses
/// propres données (un rang, une fenêtre, une partie de fenêtre…). Le code
/// qui la reçoit doit traiter chaque cas par un `match`.
#[derive(Debug, Clone)]
pub enum Target {
    /// Menu de Waystep ouvert.
    Menu(crate::menu::MenuHit),
    /// Tuile `i` du dock (en-tête, Clip ou lanceur).
    DockTile(usize),
    /// Dock-app `j` (tuile `dock.len() + j`).
    DockApp(usize),
    /// Icône de la fenêtre miniaturisée `i`.
    AppIcon(usize),
    /// Appicon de l'application lancée `j`.
    App(usize),
    /// Icône `k` d'une rangée (Clip, tiroir ouvert).
    Row(crate::rows::Row, usize),
    /// Une fenêtre et la partie touchée (contenu, titre, bouton, bord).
    Window(Window, Part),
    /// Surface layer-shell (barre, fond d'écran, lanceur…).
    Layer(crate::handlers::layer_shell::PlacedLayer),
    /// Le bureau nu.
    Background,
}

/// Cible d'un double-clic en cours.
///
/// Distincte de [`Target`] car il faut pouvoir comparer deux clics
/// (`PartialEq`) : une barre de titre est reconnue par sa surface, une
/// appicon d'application par son identifiant, plus stable qu'un rang.
#[derive(Debug, Clone, PartialEq)]
pub enum ClickTarget {
    Title(WlSurface),
    DockTile(usize),
    AppIcon(usize),
    App(String),
    Row(crate::rows::Row, usize),
    Clip,
}

/// Tuile du dock : l'en-tête (logo), le Clip, puis les lanceurs.
pub struct DockTile {
    /// Programme lancé par la tuile ; `None` pour l'en-tête et le Clip.
    pub launcher: Option<Launcher>,
    /// Le Clip : bureau courant et flèches vers les bureaux voisins.
    pub clip: bool,
    /// Clé : (scale, bureau affiché par le Clip).
    pub cache: Option<Cached<(f64, usize)>>,
}

/// Fenêtre miniaturisée, représentée par une appicon en bas de l'écran.
pub struct Miniaturized {
    pub window: Window,
    /// Position de la fenêtre avant miniaturisation, reprise à la restauration.
    pub location: Point<i32, Logical>,
    pub cache: Option<Cached<f64>>,
}

/// Rectangles du cadre d'une fenêtre, en coordonnées globales logiques.
///
/// *Logique* : unités indépendantes de la densité de l'écran ; elles sont
/// multipliées par le scale de la sortie pour obtenir des pixels physiques.
/// La barre de titre est au-dessus du contenu, la barre de
/// redimensionnement en dessous.
pub struct Frame {
    pub content: Rectangle<i32, Logical>,
    pub title: Rectangle<i32, Logical>,
    pub resize: Rectangle<i32, Logical>,
}

/// Change l'état « activée » d'une fenêtre et en informe le client, sauf
/// avant son premier configure (envoyé à son premier commit).
pub(crate) fn set_activated(window: &Window, active: bool) {
    if !window.alive() {
        return;
    }
    window.set_activated(active);
    if let Some(t) = window.toplevel() {
        if t.is_initial_configure_sent() {
            t.send_pending_configure();
        }
    }
}

/// Position (relative à la sortie) de la tuile `i` du dock.
///
/// Les tuiles remplissent une colonne au bord droit, de haut en bas ; une
/// fois la hauteur pleine, la colonne suivante s'ouvre à gauche. Le
/// `.max(1)` évite une division par zéro sur un écran moins haut qu'une
/// tuile. Fonction libre (sans `self`) pour pouvoir être testée seule.
pub fn dock_slot(i: usize, tile: i32, out_w: i32, out_h: i32) -> (i32, i32) {
    let per_column = (out_h / tile).max(1) as usize;
    let (column, row) = (i / per_column, i % per_column);
    (out_w - tile * (column as i32 + 1), tile * row as i32)
}

// Méthodes de `Waystep` propres aux fenêtres et au dock. Ce bloc `impl`
// complète celui de `state.rs` : un type peut avoir plusieurs blocs `impl`.
impl Waystep {
    /// Tuiles initiales du dock : l'en-tête (logo), le Clip, puis un lanceur
    /// par entrée de la configuration. Appelée par `Waystep::new`.
    pub fn build_dock(launchers: &[Launcher]) -> Vec<DockTile> {
        [false, true]
            .into_iter()
            .map(|clip| DockTile {
                launcher: None,
                clip,
                cache: None,
            })
            .chain(launchers.iter().map(|l| DockTile {
                launcher: Some(l.clone()),
                clip: false,
                cache: None,
            }))
            .collect()
    }

    /// Géométrie de la sortie principale (la première de l'espace).
    pub fn primary_output_geometry(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.space.output_geometry(output)
    }

    /// Zone du dock et des appicons : la sortie principale moins les zones
    /// exclusives des barres layer-shell.
    pub fn dock_zone(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.non_exclusive_zone(output)
    }

    fn tile_size(&self) -> i32 {
        self.theme.tile_size.round() as i32
    }

    /// Rectangle de la tuile `i` du dock : colonne au bord droit, depuis le
    /// haut ; quand l'écran est plein, une nouvelle colonne s'ouvre à gauche.
    pub fn dock_tile_rect(&self, i: usize) -> Option<Rectangle<i32, Logical>> {
        let out = self.dock_zone()?;
        let (x, y) = dock_slot(i, self.tile_size(), out.size.w, out.size.h);
        let s = self.tile_size();
        Some(Rectangle::new(
            (out.loc.x + x, out.loc.y + y).into(),
            (s, s).into(),
        ))
    }

    /// Fenêtre affichée dont la surface principale est `surface`.
    pub fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .find(|w| toplevel_surface(w).as_ref() == Some(surface))
            .cloned()
    }

    /// Recalcule la surface sous le pointeur sans mouvement de souris (après
    /// l'ouverture, la fermeture ou le déplacement d'une fenêtre).
    ///
    /// On simule un mouvement sur place : Smithay compare la nouvelle surface
    /// à l'ancienne et envoie aux clients les événements d'entrée et de
    /// sortie du pointeur. Rien n'est fait pendant un grab, qui décide seul
    /// du focus du pointeur.
    pub fn refresh_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pointer.is_grabbed() {
            return;
        }
        let location = pointer.current_location();
        let under = self.surface_under(location);
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: self.start_time.elapsed().as_millis() as u32,
            },
        );
        pointer.frame(self);
    }

    /// Rectangle de l'appicon `i` (rangée en bas à gauche).
    /// Rectangle de l'icône de la fenêtre miniaturisée `i` (après les
    /// appicons d'application).
    pub fn appicon_rect(&self, i: usize) -> Option<Rectangle<i32, Logical>> {
        self.icon_slot_rect(self.app_icons.len() + i)
    }

    /// Case `k` de la rangée d'icônes en bas à gauche.
    pub fn icon_slot_rect(&self, k: usize) -> Option<Rectangle<i32, Logical>> {
        let out = self.dock_zone()?;
        let s = self.tile_size();
        Some(Rectangle::new(
            (out.loc.x + s * k as i32, out.loc.y + out.size.h - s).into(),
            (s, s).into(),
        ))
    }

    /// Cadre d'une fenêtre décorée par Waystep. `None` si la fenêtre n'est
    /// pas dans l'espace (autre bureau, miniaturisée).
    pub fn frame(&self, window: &Window) -> Option<Frame> {
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let th = self.theme.title_height.round() as i32;
        let rh = self.theme.resizebar_height.round() as i32;
        Some(Frame {
            content: Rectangle::new(loc, size),
            title: Rectangle::new((loc.x, loc.y - th).into(), (size.w, th).into()),
            resize: Rectangle::new((loc.x, loc.y + size.h).into(), (size.w, rh).into()),
        })
    }

    /// Ce qui se trouve à la position `pos` (logique, globale).
    ///
    /// L'ordre des tests reproduit l'ordre d'affichage de `render.rs` : le
    /// premier élément touché, en partant de l'avant, gagne. Les fenêtres
    /// sont coupées en deux groupes : celles qui passent devant le dock (une
    /// fenêtre plein écran et celles ouvertes par-dessus) et les autres.
    pub fn target_at(&self, pos: Point<f64, Logical>) -> Target {
        // Petites fermetures locales : `contains` teste un rectangle, `layer`
        // cherche une surface layer-shell d'un niveau donné. Elles capturent
        // `pos` et `self` par emprunt. `rev()` met la fenêtre du dessus en
        // premier.
        let contains = |r: Rectangle<i32, Logical>| r.to_f64().contains(pos);
        let windows: Vec<&Window> = self.space.elements().rev().collect();
        let (above, below) = windows.split_at(self.windows_above_dock());
        let layer = |level| self.layer_at(pos, level).map(Target::Layer);

        if let Some(hit) = self.menu_at(pos) {
            return Target::Menu(hit);
        }
        // De l'avant vers l'arrière : menus de Waystep, surfaces overlay, fenêtres plein écran
        // (et celles ouvertes par-dessus), surfaces top, dock, appicons,
        // fenêtres, surfaces bottom et background.
        if let Some(target) = layer(Layer::Overlay) {
            return target;
        }
        for window in above {
            if let Some(target) = self.window_target_at(window, pos) {
                return target;
            }
        }
        if let Some(target) = layer(Layer::Top) {
            return target;
        }
        // Éléments de Waystep : tuiles du dock, dock-apps (tuiles qui suivent
        // les lanceurs), rangées du Clip et des tiroirs, appicons
        // d'application, puis icônes des fenêtres miniaturisées.
        for i in 0..self.dock.len() {
            if self.dock_tile_rect(i).is_some_and(contains) {
                return Target::DockTile(i);
            }
        }
        for j in 0..self.dockapps.len() {
            if self
                .dock_tile_rect(self.dock.len() + j)
                .is_some_and(contains)
            {
                return Target::DockApp(j);
            }
        }
        if let Some((row, k)) = self.row_item_at(pos) {
            return Target::Row(row, k);
        }
        for j in 0..self.app_icons.len() {
            if self.app_icon_rect(j).is_some_and(contains) {
                return Target::App(j);
            }
        }
        for i in 0..self.miniaturized.len() {
            if self.appicon_rect(i).is_some_and(contains) {
                return Target::AppIcon(i);
            }
        }
        // Enfin les fenêtres ordinaires, puis le fond (layer-shell ou bureau nu).
        for window in below {
            if let Some(target) = self.window_target_at(window, pos) {
                return target;
            }
        }
        layer(Layer::Bottom)
            .or_else(|| layer(Layer::Background))
            .unwrap_or(Target::Background)
    }

    /// Partie de `window` sous `pos`, si elle y est.
    ///
    /// Le contenu (surfaces du client, popups compris) est testé d'abord,
    /// sauf si la fenêtre est enroulée ; puis la barre de titre (bouton de
    /// miniaturisation, bouton de fermeture, ou titre) ; puis la barre de
    /// redimensionnement, découpée en coin gauche, coin droit et milieu.
    fn window_target_at(&self, window: &Window, pos: Point<f64, Logical>) -> Option<Target> {
        // `geometry().loc` est le décalage de la partie visible dans la
        // surface (ombres dessinées par le client) : on le retire pour
        // obtenir l'origine de la surface elle-même.
        let contains = |r: Rectangle<i32, Logical>| r.to_f64().contains(pos);
        let shaded = window_data(window).borrow().shaded;
        let loc = self.space.element_location(window)?;
        let render_loc = loc - window.geometry().loc;
        if !shaded
            && window
                .surface_under(pos - render_loc.to_f64(), WindowSurfaceType::ALL)
                .is_some()
        {
            return Some(Target::Window(window.clone(), Part::Content));
        }
        if !self.decorated(window) {
            return None;
        }
        let frame = self.frame(window)?;
        if contains(frame.title) {
            let local = pos - frame.title.loc.to_f64();
            let layout = self.theme.titlebar_layout(frame.title.size.w as f64);
            let part = if layout.miniaturize.contains(local.x, local.y) {
                Part::Miniaturize
            } else if layout.close.contains(local.x, local.y) {
                Part::Close
            } else {
                Part::Title
            };
            return Some(Target::Window(window.clone(), part));
        }
        if !shaded && contains(frame.resize) {
            let local = pos - frame.resize.loc.to_f64();
            let layout = self.theme.resizebar_layout(frame.resize.size.w as f64);
            let edge = if layout.left.contains(local.x, local.y) {
                ResizeEdge::BOTTOM_LEFT
            } else if layout.right.contains(local.x, local.y) {
                ResizeEdge::BOTTOM_RIGHT
            } else {
                ResizeEdge::BOTTOM
            };
            return Some(Target::Window(window.clone(), Part::Resize(edge)));
        }
        None
    }

    /// Surface client sous le pointeur (aucune si le pointeur est sur un
    /// élément de Waystep : cadre, dock, appicon).
    ///
    /// Renvoie la surface et la position de son origine, en coordonnées
    /// globales : Smithay en déduit la position locale à envoyer au client.
    /// Le `.into()` convertit la `WlSurface` en `FocusTarget` (`focus.rs`).
    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(crate::focus::FocusTarget, Point<f64, Logical>)> {
        self.wl_surface_under(pos).map(|(s, p)| (s.into(), p))
    }

    /// Version qui rend la `WlSurface` brute. Session verrouillée : seule la
    /// surface de verrouillage compte. Sinon, la cible est le contenu d'une
    /// fenêtre, une dock-app (sa surface est posée dans sa tuile) ou une
    /// surface layer-shell.
    fn wl_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.is_locked() {
            return self.lock_surface_under(pos);
        }
        let window = match self.target_at(pos) {
            Target::Window(window, Part::Content) => window,
            Target::DockApp(j) => {
                let rect = self.dock_tile_rect(self.dock.len() + j)?;
                return Some((self.dockapps[j].surface()?, rect.loc.to_f64()));
            }
            Target::Layer(placed) => {
                let loc = placed.geometry.loc;
                return placed
                    .layer
                    .surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + loc).to_f64()));
            }
            _ => return None,
        };
        let render_loc = self.space.element_location(&window)? - window.geometry().loc;
        window
            .surface_under(pos - render_loc.to_f64(), WindowSurfaceType::ALL)
            .map(|(s, p)| (s, (p + render_loc).to_f64()))
    }

    /// Donne le focus à une fenêtre (ou à personne), la passe au premier plan
    /// et met à jour l'état « activée » de toutes les fenêtres.
    pub fn focus_window(&mut self, window: Option<&Window>, serial: Serial) {
        self.set_focus(window, serial, true);
    }

    /// Donne le focus, en passant la fenêtre au premier plan si `raise`
    /// (le focus au survol la laisse à sa place).
    pub fn set_focus(&mut self, window: Option<&Window>, serial: Serial, raise: bool) {
        // Étape 1 : premier plan (puis remise en ordre des couches), et état
        // « activée » envoyé à chaque fenêtre (le client change l'aspect de
        // ses décorations). `if let (Some(w), true) = …` filtre deux
        // conditions d'un coup avec un motif sur un couple.
        if let (Some(w), true) = (window, raise) {
            self.space.raise_element(w, true);
            self.restack();
        }
        for w in self.space.elements() {
            set_activated(w, Some(w) == window);
        }
        // Étape 2 : focus clavier, qui peut aller ailleurs que sur la fenêtre.
        let focused = window.and_then(focus_target);
        // Une surface layer-shell « exclusive » (lanceur…) garde le clavier ;
        // session verrouillée : il reste à la surface de verrouillage.
        let keyboard_target = if self.is_locked() {
            self.lock
                .surfaces
                .first()
                .map(|(_, s)| s.wl_surface().clone().into())
        } else {
            self.exclusive_keyboard_layer().map(Into::into).or(focused)
        };
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, keyboard_target, serial);
        }
    }

    /// Remet l'empilement en ordre : fenêtres « toujours en dessous », puis
    /// normales, puis « toujours au-dessus », l'ordre étant gardé à
    /// l'intérieur de chaque couche.
    ///
    /// Appelée après chaque mise au premier plan. Si l'ordre est déjà bon
    /// (`windows(2)` parcourt les paires de voisins), rien n'est fait. Sinon
    /// le tri, *stable*, garde l'ordre relatif d'une même couche, puis chaque
    /// fenêtre est remontée dans cet ordre : la dernière finit au sommet.
    pub fn restack(&mut self) {
        let order: Vec<Window> = self.space.elements().cloned().collect();
        let layer = |w: &Window| window_data(w).borrow().stacking;
        if order.windows(2).all(|p| layer(&p[0]) <= layer(&p[1])) {
            return;
        }
        let mut sorted = order;
        sorted.sort_by_key(|w| layer(w));
        for w in &sorted {
            self.space.raise_element(w, false);
        }
    }

    /// Fenêtre ayant actuellement le focus clavier.
    pub fn focused_window(&self) -> Option<Window> {
        let focus = self.seat.get_keyboard()?.current_focus()?;
        self.space
            .elements()
            .find(|w| is_focus_of(w, &focus))
            .cloned()
    }

    /// Enroule ou déroule une fenêtre (double-clic sur le titre). Sans effet
    /// sur une fenêtre non décorée, maximisée ou ancrée.
    pub fn toggle_shade(&mut self, window: &Window) {
        // Bloc à part : l'emprunt en lecture `data` doit être rendu (à la
        // fin du bloc) avant l'emprunt en écriture qui suit, sinon `RefCell`
        // paniquerait.
        {
            let data = window_data(window).borrow();
            if !self.decorated(window) || data.maximized || data.snap.is_some() {
                return;
            }
        }
        let mut data = window_data(window).borrow_mut();
        data.shaded = !data.shaded;
    }

    /// Une fenêtre plein écran ne se déplace pas. Une fenêtre maximisée ou
    /// ancrée qu'on redimensionne quitte cet état en gardant sa taille ; celle
    /// qu'on déplace le quitte au premier mouvement (voir le grab).
    pub fn can_move_or_resize(&mut self, window: &Window, moving: bool) -> bool {
        if window_data(window).borrow().fullscreen.is_some() {
            return false;
        }
        if !moving {
            self.drop_imposed(window);
        }
        true
    }

    /// Miniaturise une fenêtre : elle quitte l'espace sans être fermée (elle
    /// est seulement désactivée) et une icône apparaît en bas de l'écran.
    /// Si elle avait le focus, il passe à la fenêtre du dessus.
    pub fn miniaturize(&mut self, window: &Window, serial: Serial) {
        let Some(location) = self.space.element_location(window) else {
            return;
        };
        let was_focused = self.focused_window().as_ref() == Some(window);
        self.space.unmap_elem(window);
        set_activated(window, false);
        self.miniaturized.push(Miniaturized {
            window: window.clone(),
            location,
            cache: None,
        });
        if was_focused {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), serial);
        }
        self.refresh_pointer_focus();
    }

    /// Restaure la fenêtre miniaturisée `index` à sa position d'origine et
    /// lui donne le focus. Un rang hors limites est ignoré.
    pub fn restore(&mut self, index: usize, serial: Serial) {
        if index >= self.miniaturized.len() {
            return;
        }
        let m = self.miniaturized.remove(index);
        self.space.map_element(m.window.clone(), m.location, true);
        self.focus_window(Some(&m.window), serial);
    }

    /// Retire les appicons des fenêtres fermées et les dock-apps dont la
    /// surface a disparu (ainsi que les fenêtres cachées fermées).
    /// `retain` garde les éléments pour lesquels la fermeture rend `true`.
    pub fn prune_miniaturized(&mut self) {
        self.miniaturized.retain(|m| m.window.alive());
        self.hidden.retain(|h| h.window.alive());
        self.dockapps.retain(|d| d.alive());
    }

    /// Vrai si ce clic complète un double-clic sur la même cible.
    ///
    /// Un double-clic reconnu remet la mémoire à zéro : un troisième clic
    /// rapide commence un nouveau double-clic au lieu d'en compter un second.
    /// `matches!` est une macro qui teste un motif (avec garde `if`) et rend
    /// un booléen.
    fn is_double_click(&mut self, target: ClickTarget) -> bool {
        let now = Instant::now();
        let double = matches!(&self.last_click,
            Some((t, prev)) if *prev == target && now.duration_since(*t).as_millis() <= DOUBLE_CLICK_MS);
        self.last_click = if double { None } else { Some((now, target)) };
        double
    }

    /// Traite un clic gauche sur un élément de Waystep. Renvoie `true` si le
    /// clic a été consommé (il ne doit pas atteindre un client).
    ///
    /// Appelée par `input.rs` à l'appui du bouton gauche. Selon la cible :
    /// - Clip : flèches de changement de bureau, double-clic pour replier ;
    /// - tuile du dock, rangée, appicon : double-clic pour activer, sinon
    ///   début d'un glisser (réordonner, ancrer au dock, retirer) ;
    /// - fenêtre : focus ; sur le cadre, bouton ou début d'un déplacement
    ///   ou d'un redimensionnement ; le contenu laisse le clic au client ;
    /// - layer-shell ou bureau : focus clavier, clic transmis.
    pub fn handle_left_press(
        &mut self,
        pos: Point<f64, Logical>,
        button: u32,
        serial: Serial,
    ) -> bool {
        match self.target_at(pos) {
            Target::DockTile(i) if self.dock.get(i).is_some_and(|t| t.clip) => {
                if let Some(rect) = self.dock_tile_rect(i) {
                    let local = pos - rect.loc.to_f64();
                    match waystep_render::clip_part(local.x, local.y, rect.size.w as f64) {
                        waystep_render::ClipPart::Next => self.switch_workspace_relative(1),
                        waystep_render::ClipPart::Previous => self.switch_workspace_relative(-1),
                        // Double-clic : le Clip replie ou déplie ses icônes.
                        waystep_render::ClipPart::Body => {
                            if self.is_double_click(ClickTarget::Clip) {
                                self.toggle_clip_collapsed();
                            }
                        }
                    }
                }
                true
            }
            Target::DockTile(i) => {
                if self.is_double_click(ClickTarget::DockTile(i)) {
                    self.activate_tile(i);
                } else if i >= crate::dock::FIRST_LAUNCHER {
                    // Glisser : réordonner, ou retirer en lâchant hors du dock.
                    if let Some(rect) = self.dock_tile_rect(i) {
                        let source = crate::dock::DragSource::Tile(i);
                        self.start_dock_drag(source, rect, pos, button, serial);
                    }
                }
                true
            }
            Target::DockApp(_) | Target::Menu(_) => false,
            Target::Row(row, k) => {
                if self.is_double_click(ClickTarget::Row(row, k)) {
                    self.activate_row_item(row, k);
                } else if let Some(rect) = self.row_rect(row, k) {
                    let source = crate::dock::DragSource::Row(row, k);
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::App(j) => {
                let Some(id) = self.app_icons.get(j).map(|a| a.id.clone()) else {
                    return true;
                };
                if self.is_double_click(ClickTarget::App(id.clone())) {
                    self.raise_app(&id);
                } else if let (Some(rect), Some(w)) = (
                    self.app_icon_rect(j),
                    self.app_windows(&id).first().cloned(),
                ) {
                    // Glisser sur le dock : l'application y est ancrée.
                    let source = crate::dock::DragSource::AppIcon(w);
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::AppIcon(i) => {
                if self.is_double_click(ClickTarget::AppIcon(i)) {
                    self.restore(i, serial);
                } else if let (Some(rect), Some(m)) =
                    (self.appicon_rect(i), self.miniaturized.get(i))
                {
                    // Glisser sur le dock : l'application y est ancrée.
                    let source = crate::dock::DragSource::AppIcon(m.window.clone());
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::Window(window, Part::Content) => {
                self.focus_window(Some(&window), serial);
                false
            }
            Target::Window(window, part) => {
                self.focus_window(Some(&window), serial);
                match part {
                    Part::Close => close_window(&window),
                    Part::Miniaturize => self.miniaturize(&window, serial),
                    Part::Title => {
                        let surface = toplevel_surface(&window);
                        if surface.is_some_and(|s| self.is_double_click(ClickTarget::Title(s))) {
                            self.toggle_shade(&window);
                        } else {
                            self.start_move(window, pos, button, serial);
                        }
                    }
                    Part::Resize(edges) => self.start_resize(window, edges, pos, button, serial),
                    // Déjà traité par la branche précédente du `match`.
                    Part::Content => unreachable!(),
                }
                true
            }
            Target::Layer(placed) => {
                if placed.layer.can_receive_keyboard_focus() {
                    if let Some(keyboard) = self.seat.get_keyboard() {
                        keyboard.set_focus(
                            self,
                            Some(placed.layer.wl_surface().clone().into()),
                            serial,
                        );
                    }
                } else if placed.layer.layer() == Layer::Background {
                    // Un fond d'écran se comporte comme le bureau.
                    self.focus_window(None, serial);
                }
                false
            }
            Target::Background => {
                self.focus_window(None, serial);
                false
            }
        }
    }

    /// Commence un déplacement à la souris : un `MoveSurfaceGrab` prend le
    /// pointeur jusqu'au relâchement de `button`. `Focus::Clear` retire le
    /// focus du pointeur aux clients pendant le grab.
    pub fn start_move(
        &mut self,
        window: Window,
        pos: Point<f64, Logical>,
        button: u32,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !self.can_move_or_resize(&window, true) {
            return;
        }
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };
        let grab = MoveSurfaceGrab::new(
            PointerGrabStartData {
                focus: None,
                button,
                location: pos,
            },
            window,
            initial_window_location,
        );
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    /// Commence un redimensionnement à la souris par le bord `edges`. Le
    /// client est prévenu par l'état `Resizing` (il peut alléger son rendu),
    /// puis un `ResizeSurfaceGrab` prend le pointeur jusqu'au relâchement.
    /// Une fenêtre X11 n'a pas de `xdg_toplevel` : le grab la redimensionne
    /// directement dans `motion` (configure immédiat) — on ne marque l'état
    /// `Resizing` que pour une fenêtre Wayland.
    pub fn start_resize(
        &mut self,
        window: Window,
        edges: ResizeEdge,
        pos: Point<f64, Logical>,
        button: u32,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let toplevel = window.toplevel().cloned();
        if toplevel.is_none() && window.x11_surface().is_none() {
            return;
        }
        if !self.can_move_or_resize(&window, false) {
            return;
        }
        let Some(loc) = self.space.element_location(&window) else {
            return;
        };
        let size = window.geometry().size;
        if let Some(toplevel) = &toplevel {
            toplevel.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Resizing);
            });
            toplevel.send_pending_configure();
        }
        let grab = ResizeSurfaceGrab::start(
            PointerGrabStartData {
                focus: None,
                button,
                location: pos,
            },
            window,
            edges,
            Rectangle::new(loc, size),
        );
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }
}

// Tests unitaires. `#[cfg(test)]` : ce module n'est compilé que pour
// `cargo test`. `use super::…` importe depuis le module parent. Ici on vérifie
// la disposition des tuiles du dock en colonnes.
#[cfg(test)]
mod tests {
    use super::dock_slot;

    /// Le dock passe à une nouvelle colonne, à gauche, quand la précédente
    /// est pleine.
    #[test]
    fn dock_wraps_into_new_columns() {
        // Écran 1280×400 pt (ex. 800 px de haut à 2×) : 6 tuiles par colonne.
        assert_eq!(dock_slot(0, 64, 1280, 400), (1216, 0));
        assert_eq!(dock_slot(5, 64, 1280, 400), (1216, 320));
        assert_eq!(dock_slot(6, 64, 1280, 400), (1152, 0));
        assert_eq!(dock_slot(13, 64, 1280, 400), (1088, 64));
        // Écran plus petit qu'une tuile : une tuile par colonne, sans division par zéro.
        assert_eq!(dock_slot(2, 64, 300, 40), (300 - 192, 0));
    }
}
