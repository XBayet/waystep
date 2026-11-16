// SPDX-License-Identifier: GPL-3.0-or-later
//! `wlr-layer-shell`: bars (waybar), wallpapers (swaybg), notifications
//! (mako), launchers (fuzzel, wofi)…
//!
//! # Place in the whole
//!
//! A *layer-shell* surface is not a window: it is attached to an output, on
//! one of the four levels `Background`, `Bottom`, `Top`, `Overlay` (from
//! lowest to highest, windows sitting between `Bottom` and `Top`). It
//! anchors to edges of the screen and can reserve an *exclusive zone* (the
//! height of a bar) that maximized windows do not cover.
//!
//! Smithay computes the layout of each output's surfaces in a *layer map*
//! (`layer_map_for_output`). This file:
//!
//! - implements [`WlrLayerShellHandler`] (delegation model described in
//!   `handlers/mod.rs`) to welcome and remove surfaces;
//! - provides lookup functions used by rendering (`render.rs`), by the
//!   search for what is under the pointer (`shell.rs`), by window placement
//!   (`layout.rs`, through [`Waystep::non_exclusive_zone`]) and by the bars'
//!   menus (`xdg_shell.rs`);
//! - handles keyboard focus for surfaces that request it (launchers).
//!
//! # Rust notions met here
//!
//! - Chained iterators: `layers_on(…).rev().filter_map(…).collect()` walks
//!   a collection lazily, each step transforming or filtering the elements,
//!   and `collect()` builds the final result. `find_map` stops at the first
//!   element that yields `Some`.
//! - `drop(map)`: releases a value before the end of its block. The layer
//!   map is protected by a lock (*mutex*); as long as we hold it, another
//!   call to `layer_map_for_output` on the same output would wait forever.
//! - `Option` and `?`: see `handlers/session.rs`.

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

/// Waystep's reactions to layer-shell surfaces.
impl WlrLayerShellHandler for Waystep {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    /// A client creates a layer-shell surface: we store it in the layer map
    /// of its output. Its first `configure` goes out later, on its first
    /// commit (see [`Waystep::layer_commit`]).
    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        // Requested output, otherwise the pointer's, otherwise the first one.
        let output = output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.output_under_pointer())
            .or_else(|| self.space.outputs().next().cloned());
        // No screen: the surface cannot go anywhere, so we close it.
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

    /// Menu opened by a bar (click on a waybar icon…): we keep it within the
    /// bounds of the screen.
    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
    }

    /// The client destroys its surface: we remove it from the layer map
    /// that holds it, and give the keyboard back if it had it.
    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let wl_surface = surface.wl_surface().clone();
        // List of outputs copied beforehand: we cannot walk `self.space`
        // while then calling a method that modifies `self` (Rust's borrowing
        // rule).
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

/// A layer-shell surface and its global position.
///
/// Smithay's layer map gives positions relative to the output; `geometry`
/// is already translated into the global space (all outputs laid side by
/// side), the one used by the pointer and the windows.
#[derive(Debug, Clone)]
pub struct PlacedLayer {
    pub layer: LayerSurface,
    pub geometry: Rectangle<i32, Logical>,
}

/// Lookup and management of layer-shell surfaces.
impl Waystep {
    /// Output under the pointer (none if there is no pointer or no screen).
    pub fn output_under_pointer(&self) -> Option<Output> {
        let pos = self.seat.get_pointer()?.current_location();
        self.space.output_under(pos).next().cloned()
    }

    /// Surfaces of one level on an output, from front to back.
    ///
    /// This order serves the search under the pointer (the first one found
    /// is the topmost); rendering follows it too.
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

    /// Layer-shell surface of one level under `pos`, across all outputs.
    ///
    /// The test is on the actual surface (and its subsurfaces or menus), not
    /// only its rectangle: a transparent area declared outside its input
    /// region lets the click through.
    pub fn layer_at(&self, pos: Point<f64, Logical>, level: Layer) -> Option<PlacedLayer> {
        self.space.outputs().find_map(|output| {
            self.layers_on(output, level).into_iter().find(|p| {
                p.layer
                    .surface_under(pos - p.geometry.loc.to_f64(), WindowSurfaceType::ALL)
                    .is_some()
            })
        })
    }

    /// Layer-shell surface whose main surface is `surface`.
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

    /// Surface that claims the keyboard for itself alone (launcher, lock
    /// screen…): top or overlay level, "exclusive" interactivity.
    ///
    /// Overlay is examined before Top, and within each level the topmost
    /// surface first.
    pub fn exclusive_keyboard_layer(&self) -> Option<WlSurface> {
        self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            // The "cached" state of a surface is the one from the last
            // commit (`current()`), as opposed to the state the client is
            // still preparing.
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

    /// On commit of a layer-shell surface: arrange it, send its first
    /// configure, and give it the keyboard if it requests it.
    ///
    /// Called by `handlers/compositor.rs` for every commit; does nothing if
    /// `surface` is not a layer-shell surface.
    pub fn layer_commit(&mut self, surface: &WlSurface) {
        // Step 1: find the output that carries this surface.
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
        // Step 2: find out whether the first `configure` (assigned size) has
        // already gone out. Smithay stores this information in the surface's
        // data, behind a `Mutex` (hence `lock().unwrap()`).
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .is_some_and(|d| d.lock().unwrap().initial_configure_sent)
        });
        // Step 3: recompute the output's layout (anchors, exclusive zones)
        // with the new state of the surface.
        let mut map = layer_map_for_output(&output);
        map.arrange();
        // First commit: the protocol wants the client to receive its size
        // before it can display anything; focus will wait.
        if !initial_configure_sent {
            if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL) {
                layer.layer_surface().send_configure();
            }
            return;
        }
        // Layer map lock released before the following calls, which take it
        // again.
        drop(map);
        // Step 4: keyboard focus. Locked session: only the lock screen may
        // have it (see `session.rs`).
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

    /// A surface that had the keyboard goes away: it returns to the topmost
    /// window.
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

    /// Non-exclusive zone of an output (the output minus the layer-shell
    /// bars), in global coordinates.
    ///
    /// If the bars take up the whole screen (empty zone), the entire output
    /// is returned, so that windows always have somewhere to go.
    pub fn non_exclusive_zone(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let out_geo = self.space.output_geometry(output)?;
        let mut zone = layer_map_for_output(output).non_exclusive_zone();
        if zone.size.w <= 0 || zone.size.h <= 0 {
            return Some(out_geo);
        }
        zone.loc += out_geo.loc;
        Some(zone)
    }

    /// Re-arranges the surfaces of every output (size changed…).
    pub fn arrange_layers(&mut self) {
        for output in self.space.outputs() {
            layer_map_for_output(output).arrange();
        }
    }

    /// Popup whose root is a layer-shell surface: rectangle of the output
    /// relative to that surface.
    ///
    /// This is the area the menu must fit in; Smithay expects this rectangle
    /// in the coordinate system of the parent surface (see `xdg_shell.rs`,
    /// `unconstrain_popup`).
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
