// SPDX-License-Identifier: GPL-3.0-or-later
//! Dessin des éléments propres à Waystep : barres de titre, barres de
//! redimensionnement, tuiles du dock et icônes.
//!
//! Tout est dessiné en pixels physiques à partir de tailles logiques et d'un
//! facteur d'échelle (`scale`), entier ou fractionnaire : rien n'est agrandi
//! après coup, d'où un rendu net en 4K.
//!
//! Ce crate ne dépend pas de Smithay : il produit des [`Pixmap`] RGBA
//! prémultipliés que le compositeur téléverse en textures.

pub use resvg::tiny_skia;

mod draw;
pub mod icon;
mod menu;
mod panel;
mod text;
pub mod theme;

pub use draw::{
    clip_part, dim, resizebar, running_mark, tile, titlebar, ClipPart, TileContent, TitlebarState,
};
pub use menu::{menu, menu_size, MenuEntryView, MenuView, ScrollArrow};
pub use panel::{
    balloon, balloon_width, switch_panel, switch_panel_capacity, switch_panel_size, BALLOON_HEIGHT,
};
pub use text::{Align, TextRenderer};
pub use theme::Theme;
pub use tiny_skia::Pixmap;

/// Rectangle en unités logiques, relatif à l'élément qui le contient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Taille en pixels physiques d'une longueur logique au scale donné.
pub fn to_physical(logical: f64, scale: f64) -> u32 {
    (logical * scale).round().max(1.0) as u32
}
