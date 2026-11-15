//! Grab de redimensionnement d'une fenêtre à la souris.
//!
//! # Place dans l'ensemble
//!
//! Lancé par `Waystep::start_resize` (`shell.rs` : clic sur la barre de
//! redimensionnement de Waystep) ou par `resize_request`
//! (`handlers/xdg_shell.rs` : bord dessiné par l'application).
//!
//! Le redimensionnement d'une fenêtre Wayland est asynchrone : le
//! compositeur *propose* une taille par un `configure`, et le client
//! dessine à cette taille (ou à une autre, s'il a des contraintes) puis
//! valide par un commit. Quand on tire le bord gauche ou haut, la position
//! de la fenêtre doit changer en même temps que sa taille ; on ne peut
//! donc la déplacer qu'au commit, quand la taille réelle est connue. C'est
//! le rôle de [`ResizeSurfaceState`], rangé dans la surface, et de
//! [`handle_commit`], appelé par `handlers/compositor.rs`.
//!
//! Les fenêtres X11 (via XWayland, le serveur X qui fait tourner les
//! anciennes applications sous Wayland) prennent au contraire leur taille
//! immédiatement : leur cas est traité directement dans `motion`.
//!
//! # Notions Rust rencontrées ici
//!
//! - Macro `bitflags!` (bibliothèque externe) : génère un type d'ensemble
//!   de drapeaux binaires combinables par `|`, avec `intersects`, `bits`…
//! - `impl From<A> for B` : conversion standard ; elle rend aussi
//!   disponible `a.into()` là où un `B` est attendu.
//! - `enum` à variantes porteuses de données (`Resizing { edges, … }`) :
//!   chaque variante a ses propres champs, et `match` les extrait.
//! - Générique avec contrainte `where F: FnOnce(&mut Self) -> T` : la
//!   fonction accepte n'importe quelle fermeture appelée une seule fois avec
//!   l'état, et renvoie ce que la fermeture renvoie.
//! - `RefCell` : mutabilité intérieure, voir `move_grab.rs`.
//! - `bool::then` / `then_some` : transformer une condition en `Option`
//!   (`Some(valeur)` si vrai, `None` sinon).

use crate::Waystep;
use smithay::utils::IsAlive;
use smithay::{
    desktop::{Space, Window},
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
        GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData,
        MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, Rectangle, Size},
    wayland::{compositor, shell::xdg::SurfaceCachedState},
};
use std::cell::RefCell;

// Bords saisis. Les valeurs reprennent exactement celles de
// `xdg_toplevel::ResizeEdge` (haut = 1, bas = 2, gauche = 4, droite = 8,
// coins = sommes), ce qui permet la conversion directe plus bas.
bitflags::bitflags! {
    /// Bord ou coin de la fenêtre tiré pendant un redimensionnement.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct ResizeEdge: u32 {
        const TOP          = 0b0001;
        const BOTTOM       = 0b0010;
        const LEFT         = 0b0100;
        const RIGHT        = 0b1000;

        const TOP_LEFT     = Self::TOP.bits() | Self::LEFT.bits();
        const BOTTOM_LEFT  = Self::BOTTOM.bits() | Self::LEFT.bits();

        const TOP_RIGHT    = Self::TOP.bits() | Self::RIGHT.bits();
        const BOTTOM_RIGHT = Self::BOTTOM.bits() | Self::RIGHT.bits();
    }
}

/// Conversion depuis le bord du protocole `xdg_shell`.
///
/// Le `unwrap()` ne peut pas échouer pour les valeurs définies par le
/// protocole, toutes composées des quatre bits ci-dessus.
impl From<xdg_toplevel::ResizeEdge> for ResizeEdge {
    #[inline]
    fn from(x: xdg_toplevel::ResizeEdge) -> Self {
        Self::from_bits(x as u32).unwrap()
    }
}

/// Redimensionnement en cours d'une fenêtre.
pub struct ResizeSurfaceGrab {
    start_data: PointerGrabStartData<Waystep>,
    window: Window,

    /// Bord ou coin tiré.
    edges: ResizeEdge,

    /// Position et taille de la fenêtre au début du grab.
    initial_rect: Rectangle<i32, Logical>,
    /// Dernière taille proposée au client, bornée par ses tailles minimale
    /// et maximale.
    last_window_size: Size<i32, Logical>,
}

impl ResizeSurfaceGrab {
    /// Prépare le grab et inscrit dans la surface (fenêtres Wayland
    /// seulement) qu'un redimensionnement est en cours, pour que
    /// [`handle_commit`] corrige la position aux commits suivants.
    pub fn start(
        start_data: PointerGrabStartData<Waystep>,
        window: Window,
        edges: ResizeEdge,
        initial_window_rect: Rectangle<i32, Logical>,
    ) -> Self {
        let initial_rect = initial_window_rect;

        if let Some(t) = window.toplevel() {
            ResizeSurfaceState::with(t.wl_surface(), |state| {
                *state = ResizeSurfaceState::Resizing {
                    edges,
                    initial_rect,
                };
            });
        }

        Self {
            start_data,
            window,
            edges,
            initial_rect,
            last_window_size: initial_rect.size,
        }
    }
}

/// Comportement du grab pour chaque événement du pointeur. Comme pour le
/// déplacement (`move_grab.rs`), seules `motion`, `button` et `unset` ont
/// une logique propre ; les autres transmettent l'événement tel quel.
impl PointerGrab<Waystep> for ResizeSurfaceGrab {
    /// Le pointeur bouge : on calcule la nouvelle taille et on la propose à
    /// la fenêtre.
    fn motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        _focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        // Fenêtre fermée ou retirée de l'écran pendant le redimensionnement.
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }

        // Étape 1 : nouvelle taille brute d'après le déplacement du pointeur.
        // Tirer le bord gauche (ou haut) vers la gauche (ou le haut) agrandit
        // la fenêtre : le déplacement est alors pris en sens inverse.
        let mut delta = event.location - self.start_data.location;

        let mut new_window_width = self.initial_rect.size.w;
        let mut new_window_height = self.initial_rect.size.h;

        if self.edges.intersects(ResizeEdge::LEFT | ResizeEdge::RIGHT) {
            if self.edges.intersects(ResizeEdge::LEFT) {
                delta.x = -delta.x;
            }

            new_window_width = (self.initial_rect.size.w as f64 + delta.x) as i32;
        }

        if self.edges.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) {
            if self.edges.intersects(ResizeEdge::TOP) {
                delta.y = -delta.y;
            }

            new_window_height = (self.initial_rect.size.h as f64 + delta.y) as i32;
        }

        // Étape 2 : bornes imposées par l'application. Une fenêtre Wayland
        // les déclare dans l'état de sa surface (`set_min_size`,
        // `set_max_size`), une fenêtre X11 dans ses indications de taille.
        // Une valeur nulle signifie « pas de limite ».
        let (min_size, max_size) = match (self.window.toplevel(), self.window.x11_surface()) {
            (Some(t), _) => compositor::with_states(t.wl_surface(), |states| {
                let mut guard = states.cached_state.get::<SurfaceCachedState>();
                let data = guard.current();
                (data.min_size, data.max_size)
            }),
            (None, Some(x)) => (
                x.min_size().unwrap_or_default(),
                x.max_size().unwrap_or_default(),
            ),
            (None, None) => (Size::default(), Size::default()),
        };

        let min_width = min_size.w.max(1);
        let min_height = min_size.h.max(1);

        let max_width = if max_size.w == 0 {
            i32::MAX
        } else {
            max_size.w
        };
        let max_height = if max_size.h == 0 {
            i32::MAX
        } else {
            max_size.h
        };

        // Étape 3 : taille finale, bornée.
        self.last_window_size = Size::from((
            new_window_width.max(min_width).min(max_width),
            new_window_height.max(min_height).min(max_height),
        ));

        if let Some(x) = self.window.x11_surface() {
            // X11 : la fenêtre prend aussitôt sa nouvelle taille ; les bords
            // gauche et haut déplacent son coin.
            let size = self.last_window_size;
            let mut loc = self.initial_rect.loc;
            if self.edges.intersects(ResizeEdge::LEFT) {
                loc.x += self.initial_rect.size.w - size.w;
            }
            if self.edges.intersects(ResizeEdge::TOP) {
                loc.y += self.initial_rect.size.h - size.h;
            }
            let _ = x.configure(Rectangle::new(loc, size));
            data.space.map_element(self.window.clone(), loc, true);
            return;
        }
        // Étape 4 (Wayland) : proposer la taille par un `configure`. La
        // position sera corrigée au commit du client (`handle_commit`).
        let Some(xdg) = self.window.toplevel() else {
            return;
        };
        xdg.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Resizing);
            state.size = Some(self.last_window_size);
        });

        xdg.send_pending_configure();
    }

    fn relative_motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    /// Bouton : le relâchement du bouton gauche termine le redimensionnement.
    fn button(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        // The button is a button code as defined in the
        // Linux kernel's linux/input-event-codes.h header file, e.g. BTN_LEFT.
        const BTN_LEFT: u32 = 0x110;

        if !handle.current_pressed().contains(&BTN_LEFT) {
            // No more buttons are pressed, release the grab (voir `unset`).
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Waystep, handle: &mut PointerInnerHandle<'_, Waystep>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Waystep> {
        &self.start_data
    }

    /// Fin du redimensionnement, bouton relâché ou grab annulé (verrouillage,
    /// autre grab) : l'état « Resizing » ne doit pas rester posé.
    ///
    /// La surface passe en « attente du dernier commit » : le client va
    /// répondre à ce dernier configure, et c'est à ce commit que la position
    /// est corrigée une dernière fois. Rien à faire pour une fenêtre X11.
    fn unset(&mut self, _data: &mut Waystep) {
        let Some(xdg) = self.window.toplevel() else {
            return;
        };
        if !self.window.alive() {
            return;
        }
        xdg.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Resizing);
            state.size = Some(self.last_window_size);
        });
        xdg.send_pending_configure();
        ResizeSurfaceState::with(xdg.wl_surface(), |state| {
            *state = ResizeSurfaceState::WaitingForLastCommit {
                edges: self.edges,
                initial_rect: self.initial_rect,
            };
        });
    }
}

/// State of the resize operation.
///
/// It is stored inside of WlSurface,
/// and can be accessed using [`ResizeSurfaceState::with`]
///
/// Machine à trois états : `Idle` (rien en cours) → `Resizing` (pendant le
/// grab) → `WaitingForLastCommit` (grab fini, dernier commit attendu) →
/// `Idle`. Le ranger dans la surface plutôt que dans le grab permet de
/// traiter les commits qui arrivent après la fin du grab.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
enum ResizeSurfaceState {
    /// Aucun redimensionnement en cours (valeur par défaut, `#[default]`).
    #[default]
    Idle,
    /// Grab en cours.
    Resizing {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
    /// Resize is done, we are now waiting for last commit, to do the final move
    WaitingForLastCommit {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
}

impl ResizeSurfaceState {
    /// Donne accès en écriture à l'état rangé dans `surface`, en le créant
    /// (à `Idle`) s'il n'existe pas encore.
    ///
    /// Smithay attache à chaque surface une table de données typée
    /// (`data_map`) : on y range un `RefCell<ResizeSurfaceState>`, que
    /// `borrow_mut()` permet de modifier bien que la table ne soit accessible
    /// qu'en lecture.
    fn with<F, T>(surface: &WlSurface, cb: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        compositor::with_states(surface, |states| {
            states.data_map.insert_if_missing(RefCell::<Self>::default);
            let state = states.data_map.get::<RefCell<Self>>().unwrap();

            cb(&mut state.borrow_mut())
        })
    }

    /// Au commit : renvoie les bords tirés et le rectangle de départ si un
    /// redimensionnement est en cours ou vient de finir (et repasse alors à
    /// `Idle`) ; `None` sinon.
    fn commit(&mut self) -> Option<(ResizeEdge, Rectangle<i32, Logical>)> {
        match *self {
            Self::Resizing {
                edges,
                initial_rect,
            } => Some((edges, initial_rect)),
            Self::WaitingForLastCommit {
                edges,
                initial_rect,
            } => {
                // The resize is done, let's go back to idle
                *self = Self::Idle;

                Some((edges, initial_rect))
            }
            Self::Idle => None,
        }
    }
}

/// Should be called on `WlSurface::commit`
///
/// Corrige la position d'une fenêtre Wayland redimensionnée par le bord
/// gauche ou haut : le bord opposé (droit ou bas) doit rester en place,
/// quelle que soit la taille que le client a finalement adoptée.
///
/// Le type de retour `Option<()>` ne porte aucune valeur utile : il permet
/// seulement d'utiliser `?` pour sortir tôt quand la surface n'est pas une
/// fenêtre affichée.
pub fn handle_commit(space: &mut Space<Window>, surface: &WlSurface) -> Option<()> {
    // Étape 1 : la fenêtre dont `surface` est la surface principale.
    let window = space
        .elements()
        .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
        .cloned()?;

    let mut window_loc = space.element_location(&window)?;
    let geometry = window.geometry();

    // Étape 2 : nouvelle position, axe par axe. `None` sur un axe : rien à
    // changer (bord droit ou bas tiré, ou pas de redimensionnement).
    // Exemple : fenêtre de 400 de large en x = 100, tirée par la gauche
    // jusqu'à 500 de large ; x devient 100 + (400 − 500) = 0.
    let new_loc: Point<Option<i32>, Logical> = ResizeSurfaceState::with(surface, |state| {
        state
            .commit()
            .and_then(|(edges, initial_rect)| {
                // If the window is being resized by top or left, its location must be adjusted
                // accordingly.
                edges.intersects(ResizeEdge::TOP_LEFT).then(|| {
                    let new_x = edges
                        .intersects(ResizeEdge::LEFT)
                        .then_some(initial_rect.loc.x + (initial_rect.size.w - geometry.size.w));

                    let new_y = edges
                        .intersects(ResizeEdge::TOP)
                        .then_some(initial_rect.loc.y + (initial_rect.size.h - geometry.size.h));

                    (new_x, new_y).into()
                })
            })
            .unwrap_or_default()
    });

    if let Some(new_x) = new_loc.x {
        window_loc.x = new_x;
    }
    if let Some(new_y) = new_loc.y {
        window_loc.y = new_y;
    }

    if new_loc.x.is_some() || new_loc.y.is_some() {
        // If TOP or LEFT side of the window got resized, we have to move it
        space.map_element(window, window_loc, false);
    }

    Some(())
}
