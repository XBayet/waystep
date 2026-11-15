// SPDX-License-Identifier: GPL-3.0-or-later
//! `wlr-layer-shell` : barres (waybar), fonds d'écran (swaybg), notifications
//! (mako), lanceurs (fuzzel, wofi)…
//!
//! # Place dans l'ensemble
//!
//! Une surface *layer-shell* n'est pas une fenêtre : elle est attachée à une
//! sortie, sur l'un des quatre niveaux `Background`, `Bottom`, `Top`,
//! `Overlay` (du plus bas au plus haut, les fenêtres se trouvant entre
//! `Bottom` et `Top`). Elle s'ancre à des bords de l'écran et peut réserver
//! une *zone exclusive* (la hauteur d'une barre) que les fenêtres
//! maximisées ne recouvrent pas.
//!
//! Smithay calcule la disposition des surfaces de chaque sortie dans une
//! *layer map* (`layer_map_for_output`). Ce fichier :
//!
//! - implémente [`WlrLayerShellHandler`] (modèle de délégation décrit dans
//!   `handlers/mod.rs`) pour accueillir et retirer les surfaces ;
//! - fournit des fonctions de recherche utilisées par le rendu
//!   (`render.rs`), la recherche de ce qui est sous le pointeur
//!   (`shell.rs`), le placement des fenêtres (`layout.rs`, via
//!   [`Waystep::non_exclusive_zone`]) et les menus des barres
//!   (`xdg_shell.rs`) ;
//! - gère le focus clavier des surfaces qui le réclament (lanceurs).
//!
//! # Notions Rust rencontrées ici
//!
//! - Itérateurs chaînés : `layers_on(…).rev().filter_map(…).collect()`
//!   parcourt une collection paresseusement, chaque étape transformant ou
//!   filtrant les éléments, et `collect()` construit le résultat final.
//!   `find_map` s'arrête au premier élément qui donne `Some`.
//! - `drop(map)` : libère une valeur avant la fin de son bloc. La layer map
//!   est protégée par un verrou (*mutex*) ; tant qu'on la garde, un autre
//!   appel à `layer_map_for_output` sur la même sortie attendrait
//!   indéfiniment.
//! - `Option` et `?` : voir `handlers/session.rs`.

use smithay::{
    delegate_layer_shell,
    desktop::{layer_map_for_output, LayerSurface, WindowSurfaceType},
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::with_states,
        shell::{
            wlr_layer::{
                KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface,
                LayerSurfaceCachedState, LayerSurfaceData, WlrLayerShellHandler,
                WlrLayerShellState,
            },
            xdg::PopupSurface,
        },
    },
};

use crate::Waystep;

/// Réactions de Waystep aux surfaces layer-shell.
impl WlrLayerShellHandler for Waystep {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    /// Un client crée une surface layer-shell : on la range dans la layer map
    /// de sa sortie. Son premier `configure` part plus tard, à son premier
    /// commit (voir [`Waystep::layer_commit`]).
    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        // Sortie demandée, sinon celle du pointeur, sinon la première.
        let output = output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.output_under_pointer())
            .or_else(|| self.space.outputs().next().cloned());
        // Aucun écran : la surface ne peut aller nulle part, on la ferme.
        let Some(output) = output else {
            surface.send_close();
            return;
        };
        let layer = LayerSurface::new(surface, namespace);
        let mapped = layer_map_for_output(&output).map_layer(&layer);
        if let Err(err) = mapped {
            tracing::warn!(?err, "surface layer-shell refusée");
            layer.layer_surface().send_close();
        }
    }

    /// Menu ouvert par une barre (clic sur une icône de waybar…) : on le
    /// garde dans les limites de l'écran.
    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
    }

    /// Le client détruit sa surface : on la retire de la layer map qui la
    /// contient, et on rend le clavier si elle l'avait.
    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let wl_surface = surface.wl_surface().clone();
        // Liste des sorties copiée d'avance : on ne peut pas parcourir
        // `self.space` tout en appelant ensuite une méthode qui modifie
        // `self` (règle d'emprunt de Rust).
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in outputs {
            let mut map = layer_map_for_output(&output);
            let layer = map
                .layers()
                .find(|l| l.layer_surface() == &surface)
                .cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        self.restore_keyboard_after_layer(&wl_surface);
    }
}
delegate_layer_shell!(Waystep);

/// Une surface layer-shell et sa position globale.
///
/// La layer map de Smithay donne des positions relatives à la sortie ;
/// `geometry` est déjà traduite dans l'espace global (toutes sorties mises
/// bout à bout), celui du pointeur et des fenêtres.
#[derive(Debug, Clone)]
pub struct PlacedLayer {
    pub layer: LayerSurface,
    pub geometry: Rectangle<i32, Logical>,
}

/// Recherche et gestion des surfaces layer-shell.
impl Waystep {
    /// Sortie sous le pointeur (aucune s'il n'y a pas de pointeur ou pas
    /// d'écran).
    pub fn output_under_pointer(&self) -> Option<Output> {
        let pos = self.seat.get_pointer()?.current_location();
        self.space.output_under(pos).next().cloned()
    }

    /// Surfaces d'un niveau sur une sortie, de l'avant vers l'arrière.
    ///
    /// Cet ordre sert la recherche sous le pointeur (la première trouvée est
    /// celle du dessus) ; le rendu le suit aussi.
    pub fn layers_on(&self, output: &Output, level: Layer) -> Vec<PlacedLayer> {
        let Some(out_geo) = self.space.output_geometry(output) else {
            return Vec::new();
        };
        let map = layer_map_for_output(output);
        map.layers_on(level)
            .rev()
            .filter_map(|layer| {
                let mut geometry = map.layer_geometry(layer)?;
                geometry.loc += out_geo.loc;
                Some(PlacedLayer {
                    layer: layer.clone(),
                    geometry,
                })
            })
            .collect()
    }

    /// Surface layer-shell d'un niveau sous `pos`, toutes sorties confondues.
    ///
    /// Le test porte sur la surface réelle (et ses sous-surfaces ou menus),
    /// pas seulement sur son rectangle : une zone transparente déclarée hors
    /// de sa région d'entrée laisse passer le clic.
    pub fn layer_at(&self, pos: Point<f64, Logical>, level: Layer) -> Option<PlacedLayer> {
        self.space.outputs().find_map(|output| {
            self.layers_on(output, level).into_iter().find(|p| {
                p.layer
                    .surface_under(pos - p.geometry.loc.to_f64(), WindowSurfaceType::ALL)
                    .is_some()
            })
        })
    }

    /// Surface layer-shell dont `surface` est la surface principale.
    pub fn placed_layer_for(&self, surface: &WlSurface) -> Option<PlacedLayer> {
        self.space.outputs().find_map(|output| {
            let layer = layer_map_for_output(output)
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .cloned()?;
            let level = layer.layer();
            self.layers_on(output, level)
                .into_iter()
                .find(|p| p.layer == layer)
        })
    }

    /// Surface qui réclame le clavier pour elle seule (lanceur, écran de
    /// verrouillage…) : niveau top ou overlay, interactivité « exclusive ».
    ///
    /// Overlay est examiné avant Top, et dans chaque niveau la surface du
    /// dessus d'abord.
    pub fn exclusive_keyboard_layer(&self) -> Option<WlSurface> {
        self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            // L'état « en cache » d'une surface est celui du dernier commit
            // (`current()`), par opposition à l'état en cours de préparation
            // par le client.
            let found = map
                .layers_on(Layer::Overlay)
                .rev()
                .chain(map.layers_on(Layer::Top).rev())
                .find(|l| {
                    with_states(l.wl_surface(), |states| {
                        states
                            .cached_state
                            .get::<LayerSurfaceCachedState>()
                            .current()
                            .keyboard_interactivity
                            == KeyboardInteractivity::Exclusive
                    })
                })
                .map(|l| l.wl_surface().clone());
            found
        })
    }

    /// Au commit d'une surface layer-shell : la ranger, envoyer son premier
    /// configure, et lui donner le clavier si elle le réclame.
    ///
    /// Appelé par `handlers/compositor.rs` pour chaque commit ; ne fait rien
    /// si `surface` n'est pas une surface layer-shell.
    pub fn layer_commit(&mut self, surface: &WlSurface) {
        // Étape 1 : retrouver la sortie qui porte cette surface.
        let Some(output) = self
            .space
            .outputs()
            .find(|o| {
                layer_map_for_output(o)
                    .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .cloned()
        else {
            return;
        };
        // Étape 2 : savoir si le premier `configure` (taille attribuée) est
        // déjà parti. L'information est rangée par Smithay dans les données
        // de la surface, derrière un `Mutex` (d'où `lock().unwrap()`).
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .is_some_and(|d| d.lock().unwrap().initial_configure_sent)
        });
        // Étape 3 : recalculer la disposition de la sortie (ancrages, zones
        // exclusives) avec le nouvel état de la surface.
        let mut map = layer_map_for_output(&output);
        map.arrange();
        // Premier commit : le protocole veut que le client reçoive sa taille
        // avant de pouvoir afficher quoi que ce soit ; le focus attendra.
        if !initial_configure_sent {
            if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL) {
                layer.layer_surface().send_configure();
            }
            return;
        }
        // Verrou de la layer map relâché avant les appels suivants, qui la
        // reprennent.
        drop(map);
        // Étape 4 : focus clavier. Session verrouillée : seul l'écran de
        // verrouillage peut l'avoir (voir `session.rs`).
        if self.is_locked() {
            return;
        }
        let keyboard = self.seat.get_keyboard();
        if let (Some(exclusive), Some(keyboard)) = (self.exclusive_keyboard_layer(), keyboard) {
            if keyboard.current_focus().and_then(|f| f.surface()).as_ref() != Some(&exclusive) {
                keyboard.set_focus(self, Some(exclusive.into()), SERIAL_COUNTER.next_serial());
            }
        }
    }

    /// Une surface qui avait le clavier disparaît : il revient à la fenêtre
    /// du dessus.
    pub fn restore_keyboard_after_layer(&mut self, surface: &WlSurface) {
        let had_focus = self
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| f.surface().as_ref() == Some(surface));
        if had_focus && !self.is_locked() {
            let top = self.space.elements().next_back().cloned();
            self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        }
    }

    /// Zone non exclusive d'une sortie (sortie moins les barres layer-shell),
    /// en coordonnées globales.
    ///
    /// Si les barres occupent tout l'écran (zone vide), la sortie entière est
    /// renvoyée, pour que les fenêtres aient toujours une place.
    pub fn non_exclusive_zone(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let out_geo = self.space.output_geometry(output)?;
        let mut zone = layer_map_for_output(output).non_exclusive_zone();
        if zone.size.w <= 0 || zone.size.h <= 0 {
            return Some(out_geo);
        }
        zone.loc += out_geo.loc;
        Some(zone)
    }

    /// Réarrange les surfaces de toutes les sorties (taille changée…).
    pub fn arrange_layers(&mut self) {
        for output in self.space.outputs() {
            layer_map_for_output(output).arrange();
        }
    }

    /// Popup dont la racine est une surface layer-shell : rectangle de la
    /// sortie relatif à cette surface.
    ///
    /// C'est la zone dans laquelle le menu doit tenir ; Smithay attend ce
    /// rectangle dans le repère de la surface parente (voir
    /// `xdg_shell.rs`, `unconstrain_popup`).
    pub fn layer_popup_target(&self, root: &WlSurface) -> Option<Rectangle<i32, Logical>> {
        let placed = self.placed_layer_for(root)?;
        let output = self
            .space
            .outputs()
            .find(|o| {
                layer_map_for_output(o)
                    .layer_for_surface(root, WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })?
            .clone();
        let mut target = self.space.output_geometry(&output)?;
        target.loc -= placed.geometry.loc;
        Some(target)
    }
}
