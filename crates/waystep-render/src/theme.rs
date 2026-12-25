// SPDX-License-Identifier: GPL-3.0-or-later
//! Theme: (logical) sizes and colors. Defaults inspired by Window Maker's
//! original theme: black title bar when the window has the focus, gray
//! otherwise, raised gray widgets.
//!
//! # Role in the whole
//!
//! A [`Theme`] is a plain data structure: it draws nothing. The functions of
//! `draw`, `menu` and `panel` receive it as a parameter and read colors and
//! dimensions from it. The compositor chooses the theme by its name in the
//! KDL configuration (`Theme::built_in`); an unknown name falls back to the
//! default theme (NeXT). This file also computes the layout of the clickable
//! areas of title bars and resize bars, so that drawing and pointer hit
//! testing use the same rectangles.
//!
//! Sizes are in logical points ("pt"): the compositor multiplies them by the
//! scale factor of the output (the screen) at drawing time.
//!
//! # Rust notions met here
//!
//! - **Traits**: a trait is an interface (a set of methods).
//!   `impl Default for Theme` provides Rust's standard default value, which
//!   other parts of the code obtain with `Theme::default()` or
//!   `unwrap_or_default()`.
//! - **Struct update syntax** (`..Theme::default()`): builds a struct by
//!   specifying only a few fields, the others being copied from another
//!   value. Each distribution theme thus only redefines its colors.
//! - **`'static` lifetime**: `&'static str` is a reference to a text that
//!   exists for the whole run of the program (a literal stored in the
//!   executable). The theme can therefore keep these names without owning a
//!   copy of them.
//! - **`Option`**: `Option<T>` is either `Some(value)` or `None`. Rust has no
//!   null pointer; the absence of a value is explicit and the compiler
//!   forces both cases to be handled.

use crate::{text::Face, Rect};

/// Non-premultiplied RGBA color.
///
/// This is a "tuple struct": its four fields have no name and are read as
/// `.0` (red), `.1` (green), `.2` (blue) and `.3` (opacity). It is `Copy`:
/// passing it to a function makes a copy, as with an integer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    /// Opaque color. `const fn` allows using it in constants and in the
    /// themes' default values.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Rgba(r, g, b, 255)
    }

    /// Conversion to the color type of tiny-skia, the drawing library.
    /// `self` (without `&`) takes the color by value, which costs nothing
    /// since it is `Copy`.
    pub fn skia(self) -> resvg::tiny_skia::Color {
        resvg::tiny_skia::Color::from_rgba8(self.0, self.1, self.2, self.3)
    }
}

/// Direction of a gradient texture (Window Maker's `hgradient`,
/// `vgradient`, `dgradient`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradientDirection {
    /// Left to right.
    Horizontal,
    /// Top to bottom.
    Vertical,
    /// Top left to bottom right.
    Diagonal,
}

/// A gradient texture: two colors or more, spread evenly along the
/// direction.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub colors: Vec<Rgba>,
    pub direction: GradientDirection,
}

/// How an image texture covers its area (Window Maker's `tpixmap`,
/// `spixmap`, `cpixmap`, and for the desktop `mpixmap`, `fpixmap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixmapMode {
    /// Repeated from the top-left corner (`tpixmap`).
    Tile,
    /// Stretched to the area, proportions lost (`spixmap`).
    Scale,
    /// Centered at its own size over the fallback color (`cpixmap`).
    Center,
    /// Scaled to fit whole, proportions kept, centered over the fallback
    /// color (`mpixmap`).
    Maximize,
    /// Scaled to cover the whole area, proportions kept, cropped
    /// (`fpixmap`).
    Fill,
}

/// A texture drawn instead of a flat color: a gradient, or an image.
///
/// The image is decoded once, when the theme is loaded; `Arc` shares it
/// between the copies of the theme (the compositor clones the theme for
/// its renderers) without copying the pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Texture {
    Gradient(Gradient),
    Image {
        image: std::sync::Arc<resvg::tiny_skia::Pixmap>,
        mode: PixmapMode,
        /// Color of the areas the image leaves uncovered (centered or
        /// maximized image), and of the whole area if the image cannot be
        /// drawn.
        fallback: Rgba,
        /// Gradient under a tiled image, and the image's opacity (0–255):
        /// Window Maker's `thgradient`, `tvgradient`, `tdgradient`.
        under: Option<(Gradient, u8)>,
    },
}

/// Set of sizes and colors used to draw window decorations, the dock, the
/// Clip and menus.
///
/// The type is `Clone` but not `Copy`: it is bigger, and copying it should
/// stay an explicit action (`.clone()`). `PartialEq` is for the tests, which
/// compare whole themes.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Height of the title bar (pt).
    pub title_height: f64,
    /// Height of the resize bar (pt).
    pub resizebar_height: f64,
    /// Width of the resize bar's corner handles (pt).
    pub resize_handle_width: f64,
    /// Size of the title text (pt).
    pub title_font_size: f64,
    /// Size of a dock tile (pt).
    pub tile_size: f64,

    pub title_focused: Rgba,
    pub title_focused_text: Rgba,
    pub title_unfocused: Rgba,
    pub title_unfocused_text: Rgba,
    /// Background of raised widgets (buttons, resize bar).
    pub widget: Rgba,
    pub widget_light: Rgba,
    pub widget_dark: Rgba,
    pub widget_black: Rgba,
    pub glyph: Rgba,
    /// Vertical gradient of the dock tiles (top, bottom).
    pub tile_top: Rgba,
    pub tile_bottom: Rgba,
    /// Height of a menu entry (pt).
    pub menu_item_height: f64,
    pub menu_font_size: f64,
    pub menu_text: Rgba,
    /// Entry under the pointer.
    pub menu_highlight: Rgba,
    pub menu_highlight_text: Rgba,
    /// Inactive entry (empty submenu…).
    pub menu_disabled_text: Rgba,
    /// "Brushed metal" texture on bars and tiles.
    pub brushed: bool,
    /// Header tile of the dock: (freedesktop) icons of the distribution
    /// logo, tried in order; none found → Waystep logo. The logos are not
    /// shipped: they are the ones installed on the system.
    pub logo_icons: &'static [&'static str],
    /// `ID` from `/etc/os-release` of the theme's distribution: on it, the
    /// os-release `LOGO=` and `distributor-logo` are used as well.
    pub distro_id: Option<&'static str>,
    /// Textures (gradients, images) drawn instead of the flat colors
    /// (Window Maker themes, `FTitleBack`, `UTitleBack`, `MenuTitleBack`):
    /// focused and unfocused title bars, menu titles. `None`: the flat color
    /// (`title_focused`…), which stays the representative color used for
    /// the text contrast.
    pub title_focused_texture: Option<Texture>,
    pub title_unfocused_texture: Option<Texture>,
    pub menu_title_texture: Option<Texture>,
    /// Fonts of the window titles, menu titles and menu entries (Window
    /// Maker: `TitlebarFont`, `MenuTitleFont`, `MenuTextFont`). Bold,
    /// bold and regular default sans-serif in the built-in themes.
    pub title_face: Face,
    pub menu_title_face: Face,
    pub menu_face: Face,
    /// Size of the menu titles (pt).
    pub menu_title_font_size: f64,
    /// Desktop background of a Window Maker theme (`WorkspaceBack`),
    /// drawn in place of the distribution gradient; `None` in the
    /// built-in themes.
    pub workspace_back: Option<Texture>,
}

/// The "next" theme, the reference: the other themes start from it and only
/// change their colors (see `..Theme::default()` below).
impl Default for Theme {
    fn default() -> Self {
        // Dimensions shared by all built-in themes.
        Theme {
            title_height: 22.0,
            resizebar_height: 8.0,
            resize_handle_width: 28.0,
            title_font_size: 12.0,
            tile_size: 64.0,

            // NeXT palette: black for the active window, gray for the
            // others, light gray widgets with white highlights and gray
            // shadows.
            title_focused: Rgba::rgb(0, 0, 0),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(170, 170, 170),
            title_unfocused_text: Rgba::rgb(0, 0, 0),
            widget: Rgba::rgb(174, 170, 174),
            widget_light: Rgba::rgb(255, 255, 255),
            widget_dark: Rgba::rgb(85, 85, 85),
            widget_black: Rgba::rgb(0, 0, 0),
            glyph: Rgba::rgb(0, 0, 0),
            tile_top: Rgba::rgb(200, 200, 200),
            tile_bottom: Rgba::rgb(110, 110, 110),
            menu_item_height: 20.0,
            menu_font_size: 12.0,
            menu_text: Rgba::rgb(0, 0, 0),
            menu_highlight: Rgba::rgb(255, 255, 255),
            menu_highlight_text: Rgba::rgb(0, 0, 0),
            menu_disabled_text: Rgba::rgb(110, 110, 110),
            // No texture, and no distribution logo: the dock's header tile
            // shows the Waystep logo.
            brushed: false,
            logo_icons: &[],
            distro_id: None,
            title_focused_texture: None,
            title_unfocused_texture: None,
            menu_title_texture: None,
            title_face: Face::BOLD,
            menu_title_face: Face::BOLD,
            menu_face: Face::REGULAR,
            menu_title_font_size: 12.0,
            workspace_back: None,
        }
    }
}

impl Theme {
    /// Names of the built-in themes (those of `waystep_config::THEMES`).
    ///
    /// Both lists must stay in sync: the configuration only accepts the
    /// names in `THEMES`, and each one must be recognized by
    /// [`Theme::built_in`]. The `every_theme_is_readable` test walks through
    /// this list.
    pub const NAMES: [&'static str; 8] = [
        "next",
        "brushed-metal",
        "fedora",
        "debian",
        "ubuntu",
        "mint",
        "manjaro",
        "arch",
    ];

    /// Built-in themes, by their name in the configuration.
    ///
    /// Returns `None` for an unknown name; the caller then decides on the
    /// fallback (at startup, the default theme; on a reload, the current
    /// theme is kept).
    ///
    /// `match` compares the value with each pattern in order; `_` catches
    /// everything else. The compiler checks that no case is forgotten.
    pub fn built_in(name: &str) -> Option<Self> {
        match name {
            "next" => Some(Theme::default()),
            "brushed-metal" => Some(Theme::brushed_metal()),
            "fedora" => Some(Theme::fedora()),
            "debian" => Some(Theme::debian()),
            "ubuntu" => Some(Theme::ubuntu()),
            "mint" => Some(Theme::mint()),
            "manjaro" => Some(Theme::manjaro()),
            "arch" => Some(Theme::arch()),
            _ => None,
        }
    }

    /// Brushed metal, after the Enlightenment DR16 theme of the same name:
    /// gray steel, darker focused title bar, horizontal brushed texture.
    pub fn brushed_metal() -> Self {
        Theme {
            title_focused: Rgba::rgb(72, 76, 86),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(146, 148, 154),
            title_unfocused_text: Rgba::rgb(24, 24, 28),
            widget: Rgba::rgb(152, 154, 160),
            widget_light: Rgba::rgb(216, 218, 222),
            widget_dark: Rgba::rgb(80, 82, 90),
            widget_black: Rgba::rgb(24, 24, 28),
            glyph: Rgba::rgb(24, 24, 28),
            tile_top: Rgba::rgb(180, 182, 188),
            tile_bottom: Rgba::rgb(112, 114, 122),
            menu_highlight: Rgba::rgb(96, 104, 128),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            brushed: true,
            ..Theme::default()
        }
    }
}

// Distribution themes: colors inspired by their websites and brand
// guidelines (see each theme); the rest reuses the NeXT layout.
//
// A type can have several `impl` blocks; they are split here simply to
// group the distribution themes. Each one also fills in `logo_icons` and
// `distro_id`, which the compositor uses to find the distribution logo
// among the installed icons.

impl Theme {
    /// Fedora: Fedora blue #51A2DA (brand guidelines, "New Fedora Blue"),
    /// deep blue #0B57A4 for the active bar.
    pub fn fedora() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x0B, 0x57, 0xA4),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0xC9, 0xD6, 0xE3),
            title_unfocused_text: Rgba::rgb(0x07, 0x2C, 0x61),
            widget: Rgba::rgb(0xD4, 0xDA, 0xE1),
            widget_light: Rgba::rgb(0xF5, 0xF8, 0xFB),
            widget_dark: Rgba::rgb(0x6A, 0x7A, 0x8C),
            widget_black: Rgba::rgb(0x07, 0x2C, 0x61),
            glyph: Rgba::rgb(0x07, 0x2C, 0x61),
            tile_top: Rgba::rgb(0xE4, 0xEE, 0xF7),
            tile_bottom: Rgba::rgb(0x51, 0xA2, 0xDA),
            menu_highlight: Rgba::rgb(0x51, 0xA2, 0xDA),
            menu_highlight_text: Rgba::rgb(0x07, 0x2C, 0x61),
            logo_icons: &["fedora-logo-icon", "fedora-logo-sprite", "fedora-logo"],
            distro_id: Some("fedora"),
            ..Theme::default()
        }
    }

    /// Debian: Debian red #CE0056 (PANTONE Strong Red C, logo page of
    /// debian.org) on light gray.
    pub fn debian() -> Self {
        Theme {
            title_focused: Rgba::rgb(0xCE, 0x00, 0x56),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0xD8, 0xD8, 0xD8),
            title_unfocused_text: Rgba::rgb(0x33, 0x33, 0x33),
            widget: Rgba::rgb(0xDD, 0xDD, 0xDD),
            widget_light: Rgba::rgb(255, 255, 255),
            widget_dark: Rgba::rgb(0x80, 0x80, 0x80),
            widget_black: Rgba::rgb(0x22, 0x22, 0x22),
            glyph: Rgba::rgb(0x22, 0x22, 0x22),
            tile_top: Rgba::rgb(0xF4, 0xF4, 0xF4),
            tile_bottom: Rgba::rgb(0xB8, 0xB8, 0xB8),
            menu_highlight: Rgba::rgb(0xCE, 0x00, 0x56),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            logo_icons: &["debian-logo", "emblem-debian", "debian-swirl"],
            distro_id: Some("debian"),
            ..Theme::default()
        }
    }

    /// Ubuntu: orange #E95420, aubergines #2C001E / #5E2750 / #77216F, warm
    /// gray #AEA79F, cool gray #333333 (design.ubuntu.com).
    pub fn ubuntu() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x5E, 0x27, 0x50),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0xAE, 0xA7, 0x9F),
            title_unfocused_text: Rgba::rgb(0x33, 0x33, 0x33),
            widget: Rgba::rgb(0xCF, 0xCA, 0xC5),
            widget_light: Rgba::rgb(0xF7, 0xF6, 0xF5),
            widget_dark: Rgba::rgb(0x7A, 0x74, 0x6E),
            widget_black: Rgba::rgb(0x2C, 0x00, 0x1E),
            glyph: Rgba::rgb(0x2C, 0x00, 0x1E),
            tile_top: Rgba::rgb(0xEE, 0xEB, 0xE8),
            tile_bottom: Rgba::rgb(0xAE, 0xA7, 0x9F),
            menu_highlight: Rgba::rgb(0xE9, 0x54, 0x20),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            logo_icons: &["ubuntu-logo-icon", "ubuntu-logo", "distributor-logo-ubuntu"],
            distro_id: Some("ubuntu"),
            ..Theme::default()
        }
    }

    /// Linux Mint: Mint green #86BE43 and the grays of its website.
    pub fn mint() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x86, 0xBE, 0x43),
            title_focused_text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            title_unfocused: Rgba::rgb(0xD6, 0xD6, 0xD6),
            title_unfocused_text: Rgba::rgb(0x40, 0x40, 0x40),
            widget: Rgba::rgb(0xD9, 0xD9, 0xD9),
            widget_light: Rgba::rgb(0xF8, 0xF8, 0xF8),
            widget_dark: Rgba::rgb(0x76, 0x76, 0x76),
            widget_black: Rgba::rgb(0x2F, 0x2F, 0x2F),
            glyph: Rgba::rgb(0x2F, 0x2F, 0x2F),
            tile_top: Rgba::rgb(0xEC, 0xF4, 0xE2),
            tile_bottom: Rgba::rgb(0x9A, 0xA8, 0x8C),
            menu_highlight: Rgba::rgb(0x86, 0xBE, 0x43),
            menu_highlight_text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            logo_icons: &["linuxmint-logo", "linuxmint-logo-ring", "mintinstall"],
            distro_id: Some("linuxmint"),
            ..Theme::default()
        }
    }

    /// Manjaro: green #34BE5B on the very dark gray #1A1A1A of its website.
    pub fn manjaro() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x1A, 0x1A, 0x1A),
            title_focused_text: Rgba::rgb(0x34, 0xBE, 0x5B),
            title_unfocused: Rgba::rgb(0xB4, 0xB8, 0xB5),
            title_unfocused_text: Rgba::rgb(0x2A, 0x2A, 0x2A),
            widget: Rgba::rgb(0xC6, 0xCA, 0xC7),
            widget_light: Rgba::rgb(0xEE, 0xF2, 0xEF),
            widget_dark: Rgba::rgb(0x5E, 0x63, 0x60),
            widget_black: Rgba::rgb(0x1A, 0x1A, 0x1A),
            glyph: Rgba::rgb(0x1A, 0x1A, 0x1A),
            tile_top: Rgba::rgb(0xD8, 0xEE, 0xDE),
            tile_bottom: Rgba::rgb(0x34, 0xBE, 0x5B),
            menu_highlight: Rgba::rgb(0x34, 0xBE, 0x5B),
            menu_highlight_text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            logo_icons: &["manjaro", "manjaro-logo", "distributor-logo-manjaro"],
            distro_id: Some("manjaro"),
            ..Theme::default()
        }
    }

    /// Arch Linux: Arch blue #1793D1 and gray #333333 from its website.
    pub fn arch() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x17, 0x93, 0xD1),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0x33, 0x33, 0x33),
            title_unfocused_text: Rgba::rgb(0xCC, 0xCC, 0xCC),
            widget: Rgba::rgb(0xCF, 0xD4, 0xD8),
            widget_light: Rgba::rgb(0xF4, 0xF6, 0xF8),
            widget_dark: Rgba::rgb(0x6B, 0x74, 0x7C),
            widget_black: Rgba::rgb(0x33, 0x33, 0x33),
            glyph: Rgba::rgb(0x33, 0x33, 0x33),
            tile_top: Rgba::rgb(0xE6, 0xEC, 0xF0),
            tile_bottom: Rgba::rgb(0x8C, 0x99, 0xA3),
            menu_highlight: Rgba::rgb(0x17, 0x93, 0xD1),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            logo_icons: &["archlinux-logo", "archlinux", "distributor-logo-archlinux"],
            distro_id: Some("arch"),
            ..Theme::default()
        }
    }
}

/// Desktop gradients and distribution detection: what shows behind a
/// workspace without a wallpaper image (`background "gradient"`).
impl Theme {
    /// Gradient of the desktop for the built-in theme `name`: the colors
    /// of its distribution, from the light brand color in the top-left
    /// corner to a dark shade in the bottom-right one. Drawn by Waystep,
    /// so no image (and no artwork license) is involved. The themes tied
    /// to no distribution, and unknown names, get a vertical gradient
    /// around the plain background color.
    pub fn desktop_gradient(name: &str) -> Gradient {
        let diagonal = |c: [u32; 3]| Gradient {
            colors: c
                .iter()
                .map(|&v| Rgba::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
                .collect(),
            direction: GradientDirection::Diagonal,
        };
        match name {
            "fedora" => diagonal([0x51A2DA, 0x0B57A4, 0x072C61]),
            "debian" => diagonal([0xCE0056, 0x7A0035, 0x2A0014]),
            "ubuntu" => diagonal([0xE95420, 0x77216F, 0x2C001E]),
            "mint" => diagonal([0x86BE43, 0x3E6B2A, 0x1A2A14]),
            "manjaro" => diagonal([0x34BE5B, 0x1D6B38, 0x1A1A1A]),
            "arch" => diagonal([0x1793D1, 0x145A80, 0x1C1F24]),
            _ => Gradient {
                colors: vec![
                    Rgba::rgb(0x6E, 0x74, 0x8E),
                    Rgba::rgb(0x54, 0x59, 0x6E),
                    Rgba::rgb(0x2E, 0x31, 0x3D),
                ],
                direction: GradientDirection::Vertical,
            },
        }
    }

    /// Built-in theme of an installed distribution, from the `ID` and
    /// `ID_LIKE` fields of `/etc/os-release`: the `ID` first (Manjaro and
    /// Mint have themes of their own although they derive from Arch and
    /// Ubuntu), then each `ID_LIKE` entry in order (Pop!_OS, `ubuntu
    /// debian`, gets Ubuntu's; EndeavourOS, `arch`, Arch's; CentOS,
    /// `rhel fedora`, Fedora's). `None` when nothing matches.
    pub fn of_distribution(id: Option<&str>, id_like: Option<&str>) -> Option<&'static str> {
        let theme = |id: &str| match id {
            "fedora" => Some("fedora"),
            "debian" => Some("debian"),
            "ubuntu" => Some("ubuntu"),
            "linuxmint" => Some("mint"),
            "manjaro" => Some("manjaro"),
            "arch" => Some("arch"),
            _ => None,
        };
        id.and_then(theme)
            .or_else(|| id_like?.split_whitespace().find_map(theme))
    }
}

/// Clickable areas of a title bar, in pt, relative to its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TitlebarLayout {
    pub miniaturize: Rect,
    pub close: Rect,
    pub title: Rect,
}

/// Areas of a resize bar: left handle, middle, right handle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResizebarLayout {
    pub left: Rect,
    pub middle: Rect,
    pub right: Rect,
}

// Bar layout: these computations serve both the drawing (module `draw`) and
// the compositor, which uses them to know which button or handle is under
// the pointer.
impl Theme {
    /// Areas of a title bar of width `width` (pt): miniaturize button on the
    /// left, close button on the right, title in between. The `max(0.0)`
    /// calls avoid negative widths when the window is narrower than two
    /// buttons.
    pub fn titlebar_layout(&self, width: f64) -> TitlebarLayout {
        let h = self.title_height;
        let b = h; // square buttons
        TitlebarLayout {
            miniaturize: Rect::new(0.0, 0.0, b, h),
            close: Rect::new((width - b).max(0.0), 0.0, b, h),
            title: Rect::new(b, 0.0, (width - 2.0 * b).max(0.0), h),
        }
    }

    /// Areas of a resize bar: left corner handle, middle part (vertical
    /// resizing only), right corner handle. The handles are limited to a
    /// third of the width so that the middle part always exists on a narrow
    /// window.
    pub fn resizebar_layout(&self, width: f64) -> ResizebarLayout {
        let h = self.resizebar_height;
        let hw = self.resize_handle_width.min(width / 3.0);
        ResizebarLayout {
            left: Rect::new(0.0, 0.0, hw, h),
            middle: Rect::new(hw, 0.0, (width - 2.0 * hw).max(0.0), h),
            right: Rect::new((width - hw).max(0.0), 0.0, hw, h),
        }
    }
}

// Unit tests. `#[cfg(test)]` only includes this module for `cargo test`: it
// does not weigh down the final program. Each function marked `#[test]` is
// run and fails if an assertion (`assert!`, `assert_eq!`) is false.
// `use super::*` imports everything from the parent module.
#[cfg(test)]
mod tests {
    use super::*;

    /// Names resolve to the right theme, the brushed metal theme inherits
    /// the default dimensions, and an unknown name gives `None`.
    #[test]
    fn desktop_gradients() {
        // Every distribution theme has its own gradient; the others share
        // the neutral one.
        let neutral = Theme::desktop_gradient("next");
        assert_eq!(Theme::desktop_gradient("brushed-metal"), neutral);
        assert_eq!(neutral.direction, GradientDirection::Vertical);
        for name in ["fedora", "debian", "ubuntu", "mint", "manjaro", "arch"] {
            let g = Theme::desktop_gradient(name);
            assert_ne!(g, neutral, "{name}");
            assert_eq!(g.colors.len(), 3, "{name}");
            // The brand color comes first.
            assert_eq!(
                g.colors[0],
                Theme::built_in(name).unwrap().menu_highlight,
                "{name}"
            );
        }
    }

    #[test]
    fn distribution_themes() {
        assert_eq!(Theme::of_distribution(Some("arch"), None), Some("arch"));
        assert_eq!(
            Theme::of_distribution(Some("manjaro"), Some("arch")),
            Some("manjaro")
        );
        assert_eq!(
            Theme::of_distribution(Some("linuxmint"), Some("ubuntu debian")),
            Some("mint")
        );
        assert_eq!(
            Theme::of_distribution(Some("pop"), Some("ubuntu debian")),
            Some("ubuntu")
        );
        assert_eq!(
            Theme::of_distribution(Some("centos"), Some("rhel fedora")),
            Some("fedora")
        );
        assert_eq!(Theme::of_distribution(Some("gentoo"), None), None);
        assert_eq!(Theme::of_distribution(None, None), None);
    }

    #[test]
    fn built_in_themes() {
        assert_eq!(Theme::built_in("next"), Some(Theme::default()));
        let metal = Theme::built_in("brushed-metal").unwrap();
        assert!(metal.brushed);
        assert_eq!(metal.title_height, Theme::default().title_height);
        assert_eq!(Theme::built_in("bogus"), None);
    }

    /// WCAG contrast between two colors.
    ///
    /// Computes the relative luminance of each color (WCAG 2 formula), then
    /// their ratio, from 1 (identical) to 21 (black on white). The
    /// `|c: Rgba| { ... }` closures are anonymous functions defined in
    /// place.
    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let lum = |c: Rgba| {
            let ch = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Guarantees that every built-in theme stays readable: each text /
    /// background pair must reach a contrast of at least 3:1. Guards against
    /// a badly chosen color when a theme is added or retouched.
    #[test]
    fn every_theme_is_readable() {
        for name in Theme::NAMES {
            let t = Theme::built_in(name).unwrap();
            let pairs = [
                ("active title", t.title_focused, t.title_focused_text),
                ("inactive title", t.title_unfocused, t.title_unfocused_text),
                ("menu", t.widget, t.menu_text),
                ("highlighted entry", t.menu_highlight, t.menu_highlight_text),
                ("glyphs", t.widget, t.glyph),
                ("Clip", t.tile_top, t.glyph),
            ];
            for (what, bg, fg) in pairs {
                let c = contrast(bg, fg);
                assert!(c >= 3.0, "{name}: {what} unreadable ({c:.2})");
            }
        }
    }

    /// A theme that only changes colors keeps the button layout: the
    /// miniaturize button is square and the close button touches the right
    /// edge.
    #[test]
    fn brushed_metal_keeps_the_layouts() {
        let metal = Theme::brushed_metal();
        let l = metal.titlebar_layout(400.0);
        assert_eq!(l.miniaturize.w, metal.title_height);
        assert_eq!(l.close.x + l.close.w, 400.0);
    }
}
