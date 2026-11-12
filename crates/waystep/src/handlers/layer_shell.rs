// SPDX-License-Identifier: GPL-3.0-or-later
//! `wlr-layer-shell` : barres (waybar), fonds d'écran (swaybg), notifications
//! (mako), lanceurs (fuzzel, wofi)…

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

impl WlrLayerShellHandler for Waystep {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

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

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let wl_surface = surface.wl_surface().clone();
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
#[derive(Debug, Clone)]
pub struct PlacedLayer {
    pub layer: LayerSurface,
    pub geometry: Rectangle<i32, Logical>,
}

impl Waystep {
    pub fn output_under_pointer(&self) -> Option<Output> {
        let pos = self.seat.get_pointer()?.current_location();
        self.space.output_under(pos).next().cloned()
    }

    /// Surfaces d'un niveau sur une sortie, de l'avant vers l'arrière.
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
    pub fn exclusive_keyboard_layer(&self) -> Option<WlSurface> {
        self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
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
    pub fn layer_commit(&mut self, surface: &WlSurface) {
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
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .is_some_and(|d| d.lock().unwrap().initial_configure_sent)
        });
        let mut map = layer_map_for_output(&output);
        map.arrange();
        if !initial_configure_sent {
            if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL) {
                layer.layer_surface().send_configure();
            }
            return;
        }
        drop(map);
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
