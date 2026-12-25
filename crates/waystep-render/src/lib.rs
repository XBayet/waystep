// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing of Waystep's own elements: title bars, resize bars, dock tiles
//! and icons.
//!
//! Everything is drawn in physical pixels from logical sizes and a scale
//! factor (`scale`), integer or fractional: nothing is enlarged after the
//! fact, hence a sharp rendering in 4K.
//!
//! This crate does not depend on Smithay: it produces premultiplied RGBA
//! [`Pixmap`]s that the compositor uploads as textures.
//!
//! # Role in the whole
//!
//! This file is the crate root (the `waystep_render` "library"). It declares
//! the submodules and chooses what is visible from the outside. The
//! compositor and the `preview` example only import what is re-exported
//! here; they do not need to know how the code is split into files.
//!
//! - `theme`: colors and dimensions of the built-in themes, chosen by name
//!   in the configuration;
//! - `text`: text layout and rendering;
//! - `draw`: title bars, resize bars, tiles, Clip;
//! - `menu`: menus (root, submenus, scroll arrows);
//! - `panel`: help balloons and the window switch panel;
//! - `icon`: lookup and rasterization of theme icons.
//!
//! # Rust notions met here
//!
//! - **Modules and visibility**: `mod x;` includes the file `x.rs` as a
//!   private submodule; `pub mod x;` makes it reachable from the outside.
//!   Everything is private by default in Rust: `pub` is needed to expose it.
//! - **Re-export** (`pub use`): makes an item of a submodule reachable
//!   directly at the root, for example `waystep_render::titlebar` instead of
//!   `waystep_render::draw::titlebar`. This fixes the public API
//!   independently of how the files are organized.
//! - **Attributes** (`#[derive(...)]`): instructions given to the compiler.
//!   `derive` automatically generates trait implementations (copy,
//!   comparison, debug display).

// tiny-skia is re-exported (through resvg, which already bundles it) so that
// users of the crate handle exactly the same version of `Pixmap`, `Color`,
// etc., without having to add the dependency themselves.
pub use resvg::tiny_skia;

// Submodule declarations. `icon` and `theme` are public because their helper
// functions and types are used as is by the compositor; the others stay
// private and only expose what is re-exported below.
mod draw;
pub mod icon;
mod menu;
mod panel;
mod text;
pub mod theme;
pub mod wmtheme;

// Public API of the crate: drawing functions and description types
// ("views") that the compositor fills in before asking for a rendering.
pub use draw::{
    clip_part, dim, gradient_pixmap, resizebar, running_mark, texture_pixmap, tile, titlebar,
    ClipPart, TileContent, TitlebarState,
};
pub use menu::{menu, menu_icon_size, menu_size, MenuEntryView, MenuIcon, MenuView, ScrollArrow};
pub use panel::{
    balloon, balloon_width, switch_panel, switch_panel_capacity, switch_panel_size, BALLOON_HEIGHT,
};
pub use text::{Align, Face, TextRenderer};
pub use theme::{PixmapMode, Texture, Theme};
pub use tiny_skia::Pixmap;

/// Rectangle in logical units, relative to the element that contains it.
///
/// Mostly used for pointer hit testing (which title bar button is hovered,
/// for example). Coordinates are `f64` because Wayland pointer positions are
/// fractional.
///
/// `#[derive(Clone, Copy)]` makes the type copyable by a plain bit copy: it
/// can be passed by value without worrying about ownership, like an integer.
/// `PartialEq` allows comparing it with `==`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

// An `impl Type { ... }` block groups the functions (methods) associated
// with a type. `Self` there means the type itself.
impl Rect {
    /// Builds a rectangle. `const fn` allows calling it at compile time, for
    /// example to define a constant.
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }

    /// Tells whether the point (`x`, `y`) is inside the rectangle. The left
    /// and top edges are included, the right and bottom edges excluded, so
    /// that two adjacent rectangles never both claim the same point.
    ///
    /// `&self` means the method borrows the rectangle read-only: the caller
    /// keeps it and can go on using it.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Size in physical pixels of a logical length at the given scale.
///
/// Rounding avoids one-pixel offsets at fractional scales (1.5×, for
/// example). The minimum of 1 guarantees that a very thin element (a border)
/// stays visible and that a zero-width `Pixmap` is never created, which
/// tiny-skia refuses.
pub fn to_physical(logical: f64, scale: f64) -> u32 {
    (logical * scale).round().max(1.0) as u32
}
