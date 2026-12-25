// SPDX-License-Identifier: GPL-3.0-or-later
//! Loading of Window Maker themes.
//!
//! # What is a Window Maker theme?
//!
//! Window Maker stores its appearance in *style files*: property lists
//! (the same OpenStep plist syntax as `~/GNUstep/Defaults`) whose keys
//! describe the colors and textures of the interface — `FTitleBack` for the
//! focused title bar, `MenuTextBack` for menus, `IconBack` for dock tiles…
//! A *theme pack* is a directory `Name.themed/` holding a `style` file plus
//! every image it references; a *style file* (`Name.style`) is the same
//! thing without images. Both are accepted here.
//!
//! A texture value is an array like `(solid, black)`, `(dgradient, "#505050",
//! "#232337")` or `(tpixmap, "tile.xpm", "#808080")`. The title bars,
//! the menu titles and the desktop (`WorkspaceBack`) draw the texture
//! itself: gradient, image (tiled, scaled, centered…) or image over a
//! gradient. Everything else (menu entries, resize bars, dock tiles) is
//! drawn flat, so a rich texture is also *reduced to a representative
//! color*: the average of its colors for gradients, of its pixels for
//! pixmaps. That color is also the one text contrast is checked against.
//!
//! The fonts (`TitlebarFont`, `MenuTitleFont`, `MenuTextFont`) are read
//! by [`parse_font`] and loaded by the text engine on first use.
//!
//! # Notions Rust met en jeu (explained for a newcomer)
//!
//! - `Path`/`PathBuf`: a path in the filesystem. `&Path` is the borrowed
//!   form (like `&str` for strings), `PathBuf` the owned one (like
//!   `String`).
//! - `?` on an `Option`: inside a function returning `Option`, `expr?`
//!   means "if `expr` is `None`, return `None` now; otherwise unwrap it".
//!   It chains fallible steps without nested `match`.
//! - `Iterator::fold`: accumulates a value while walking a sequence, here
//!   to sum pixel colors.

use std::path::Path;

use waystep_config::plist::{self, Plist};

use std::sync::Arc;

use resvg::tiny_skia::Pixmap;

use crate::{
    text::Face,
    theme::{Gradient, GradientDirection, PixmapMode, Rgba, Texture as DrawnTexture, Theme},
};

/// Loads a Window Maker theme and maps it onto Waystep's [`Theme`].
///
/// `path` is either a theme pack directory (it must contain a `style`
/// file), or a style file directly. Keys that Waystep has no equivalent
/// for are ignored; unknown color names fall
/// back to the built-in theme value for that key. `None` means "this path
/// is not a usable theme": the caller keeps its current theme.
pub fn load(path: &Path) -> Option<Theme> {
    load_over(&Theme::default(), path)
}

/// Same as [`load`], but keys the style does not set keep the values of
/// `base` instead of NeXT: the Window Maker theme is loaded *on top of*
/// the built-in theme in use (choosing `ubuntu` in the configuration and
/// adding `wm-theme` gives an Ubuntu theme dressed with the style's
/// colors, not a NeXT one with a few Ubuntu remnants).
pub fn load_over(base: &Theme, path: &Path) -> Option<Theme> {
    // `~/…` written in the configuration: the home directory, as a shell
    // would expand it (the configuration is not read by a shell).
    let expanded;
    let path = match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => {
            expanded = Path::new(&home).join(rest);
            expanded.as_path()
        }
        _ => path,
    };
    // A directory is a theme pack: read `<dir>/style`. A file is read as
    // is; images are then resolved relative to its directory.
    let (dir, text) = if path.is_dir() {
        (
            path.to_path_buf(),
            std::fs::read_to_string(path.join("style")).ok()?,
        )
    } else {
        let dir = path.parent()?.to_path_buf();
        (dir, std::fs::read_to_string(path).ok()?)
    };
    let root = plist::parse(&text).ok()?;
    Some(from_style(&root, &dir, base))
}

/// Maps a parsed style dictionary onto a [`Theme`], starting from `base`:
/// every key the style does not set keeps the value of `base` (NeXT when
/// called through [`load`], the built-in theme in use through
/// [`load_over`]).
///
/// Pure function (no filesystem) when the style has no pixmap textures, so
/// it can be tested offline.
pub fn from_style(style: &Plist, dir: &Path, base: &Theme) -> Theme {
    let mut theme = base.clone();
    // Colors (plain strings, not textures).
    if let Some(c) = style.str_of("FTitleColor").and_then(parse_color) {
        theme.title_focused_text = c;
    }
    if let Some(c) = style.str_of("UTitleColor").and_then(parse_color) {
        theme.title_unfocused_text = c;
    }
    if let Some(c) = style.str_of("MenuTextColor").and_then(parse_color) {
        theme.menu_text = c;
    }
    if let Some(c) = style.str_of("MenuDisabledColor").and_then(parse_color) {
        theme.menu_disabled_text = c;
    }
    if let Some(c) = style.str_of("HighlightColor").and_then(parse_color) {
        theme.menu_highlight = c;
    }
    if let Some(c) = style.str_of("HighlightTextColor").and_then(parse_color) {
        theme.menu_highlight_text = c;
    }
    // Textures (arrays). `MenuTextBack` feeds both the menu body and the
    // raised widgets (they share `theme.widget` in Waystep).
    // Title bars and menu titles: gradients and images are drawn as such
    // (the representative color stays for the text contrast); flat colors
    // stay flat.
    if let Some(t) = style.get("FTitleBack").and_then(|t| texture(t, dir)) {
        theme.title_focused = t.representative();
        theme.title_focused_texture = t.drawn();
    }
    if let Some(t) = style.get("UTitleBack").and_then(|t| texture(t, dir)) {
        theme.title_unfocused = t.representative();
        theme.title_unfocused_texture = t.drawn();
    }
    // A flat menu title is still a texture: otherwise the menu would fall
    // back to the focused title bar's.
    if let Some(t) = style.get("MenuTitleBack").and_then(|t| texture(t, dir)) {
        theme.menu_title_texture = Some(t.drawn().unwrap_or(DrawnTexture::Gradient(Gradient {
            colors: vec![t.representative(); 2],
            direction: GradientDirection::Horizontal,
        })));
    }
    // Desktop background (drawn by the compositor in place of the
    // distribution gradient).
    if let Some(t) = style.get("WorkspaceBack").and_then(|t| texture(t, dir)) {
        theme.workspace_back = Some(t.drawn().unwrap_or(DrawnTexture::Gradient(Gradient {
            colors: vec![t.representative(); 2],
            direction: GradientDirection::Horizontal,
        })));
    }
    if let Some(t) = style.get("MenuTextBack").and_then(|t| texture(t, dir)) {
        theme.widget = t.representative();
    }
    if let Some(t) = style.get("ResizebarBack").and_then(|t| texture(t, dir)) {
        theme.widget_dark = t.representative();
    }
    // Dock tiles: Waystep draws a vertical gradient (`tile_top` to
    // `tile_bottom`); a two-color gradient maps naturally, anything else
    // uses its representative color twice.
    if let Some(t) = style.get("IconBack").and_then(|t| texture(t, dir)) {
        match t {
            Parsed::Gradient(colors, _) if colors.len() >= 2 => {
                theme.tile_top = colors[0];
                theme.tile_bottom = colors[colors.len() - 1];
            }
            t => {
                let c = t.representative();
                theme.tile_top = c;
                theme.tile_bottom = c;
            }
        }
    }
    // Fonts. A title or menu row grows with its font so that the text
    // is never clipped; it never shrinks below the built-in size (the
    // buttons are drawn from the title height).
    if let Some(f) = style.str_of("TitlebarFont").and_then(parse_font) {
        theme.title_face = f.face;
        if let Some(size) = f.size {
            theme.title_font_size = size;
            theme.title_height = theme.title_height.max(row_height(size));
        }
    }
    if let Some(f) = style.str_of("MenuTitleFont").and_then(parse_font) {
        theme.menu_title_face = f.face;
        if let Some(size) = f.size {
            theme.menu_title_font_size = size;
        }
    }
    if let Some(f) = style.str_of("MenuTextFont").and_then(parse_font) {
        theme.menu_face = f.face;
        if let Some(size) = f.size {
            theme.menu_font_size = size;
            theme.menu_item_height = theme.menu_item_height.max(row_height(size));
        }
    }
    // Readability: the style's authors had their own fonts and rendering;
    // once every texture is reduced to one flat color, a text can end up
    // over a background of almost the same color. Below a 3:1 contrast
    // (the WCAG threshold for large text), the text falls back to black
    // or white, whichever reads better.
    theme.title_focused_text = readable(theme.title_focused_text, theme.title_focused);
    theme.title_unfocused_text = readable(theme.title_unfocused_text, theme.title_unfocused);
    theme.menu_text = readable(theme.menu_text, theme.widget);
    theme.menu_disabled_text = readable(theme.menu_disabled_text, theme.widget);
    theme.menu_highlight_text = readable(theme.menu_highlight_text, theme.menu_highlight);
    // The glyphs (workspace number of the Clip, arrows, title bar
    // buttons) are drawn in one color over two kinds of backgrounds: the
    // dock tiles (`IconBack`) and the raised widgets (`MenuTextBack`). It
    // must read on all of them.
    theme.glyph = readable_on(
        theme.glyph,
        &[theme.tile_top, theme.tile_bottom, theme.widget],
    );
    theme
}

/// A font named by a theme: its face, and its size in logical pixels
/// when the name gives one.
#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub face: Face,
    pub size: Option<f64>,
}

/// Height of a title bar or menu row that holds text of `size` pixels:
/// the line height Waystep draws with (1.3 × the size) plus a 2-pixel
/// margin above and below, rounded up.
fn row_height(size: f64) -> f64 {
    (size * 1.3 + 4.0).ceil()
}

/// Parses a Window Maker font name.
///
/// Window Maker 0.80 and later take fontconfig names: a family, an
/// optional point size after a dash, then `:`-separated properties —
/// `DejaVu Sans:bold:pixelsize=12`, `Lucida Sans-10:italic`,
/// `Sans:weight=200:slant=0:pixelsize=11`. Older themes use X11 names
/// (XLFD): `-adobe-helvetica-bold-r-normal--12-*-*-*-*-*-*-*`, sometimes
/// several separated by commas (a font set), of which the first counts.
///
/// Sizes are converted to logical pixels: `pixelsize` as is, points at
/// 96 dpi (× 4/3), the usual X11 resolution. They are bounded to 6–48
/// pixels: a theme with a 200-pixel title font would make the windows
/// unusable. `None` for an empty name.
pub fn parse_font(name: &str) -> Option<FontSpec> {
    let name = name.split(',').next()?.trim();
    if name.is_empty() {
        return None;
    }
    let bound = |v: f64| v.clamp(6.0, 48.0);
    let points = |pt: f64| bound(pt * 4.0 / 3.0);
    if name.starts_with('-') {
        return Some(parse_xlfd(name, bound, points));
    }
    // fontconfig name. A dash escaped with a backslash (`Foo\-Bar`)
    // belongs to the family, not to a size; the backslashes are dropped
    // afterwards. (An escaped `:` is not handled: no theme seen uses one.)
    let mut parts = name.split(':');
    let head = parts.next().unwrap_or_default();
    let (family, mut size) = match head.rsplit_once('-') {
        Some((f, sz)) if !f.ends_with('\\') && sz.trim().parse::<f64>().is_ok() => {
            (f, sz.trim().parse::<f64>().ok().map(points))
        }
        _ => (head, None),
    };
    let family = family.replace('\\', "").trim().to_owned();
    let mut face = Face {
        family: (!family.is_empty()).then_some(family),
        ..Face::REGULAR
    };
    for prop in parts.map(str::trim) {
        let (key, value) = prop.split_once('=').unwrap_or((prop, ""));
        let number = value.trim().parse::<f64>().ok();
        match (key.trim().to_ascii_lowercase().as_str(), number) {
            ("bold" | "demibold" | "black" | "heavy" | "extrabold", _) => face.bold = true,
            ("italic" | "oblique", _) => face.italic = true,
            ("medium" | "regular" | "normal" | "roman", _) => {}
            ("pixelsize", Some(px)) => size = Some(bound(px)),
            ("size", Some(pt)) => size = Some(points(pt)),
            // fontconfig weights: 80 regular, 100 medium, 180 demibold,
            // 200 bold, 210 black.
            ("weight", Some(w)) => face.bold = w >= 180.0,
            ("weight", None) => {
                let w = value.trim().to_ascii_lowercase();
                face.bold = ["bold", "demibold", "black", "heavy"]
                    .iter()
                    .any(|b| w.contains(b));
            }
            // fontconfig slants: 0 roman, 100 italic, 110 oblique.
            ("slant", Some(sl)) => face.italic = sl > 0.0,
            ("slant", None) => {
                let sl = value.trim().to_ascii_lowercase();
                face.italic = sl == "italic" || sl == "oblique";
            }
            _ => {}
        }
    }
    Some(FontSpec { face, size })
}

/// An X11 font name: `-foundry-family-weight-slant-setwidth-style-
/// pixels-decipoints-…`. `*` is a wildcard: no family, or no size.
fn parse_xlfd(name: &str, bound: impl Fn(f64) -> f64, points: impl Fn(f64) -> f64) -> FontSpec {
    let fields: Vec<&str> = name.split('-').collect();
    let field = |i: usize| {
        fields
            .get(i)
            .map(|f| f.trim())
            .filter(|f| !f.is_empty() && *f != "*")
    };
    let weight = field(3).unwrap_or_default().to_ascii_lowercase();
    let slant = field(4).unwrap_or_default().to_ascii_lowercase();
    let pixels = field(7)
        .and_then(|p| p.parse::<f64>().ok())
        .filter(|p| *p > 0.0);
    let decipoints = field(8)
        .and_then(|p| p.parse::<f64>().ok())
        .filter(|p| *p > 0.0);
    FontSpec {
        face: Face {
            family: field(2).map(str::to_owned),
            bold: ["bold", "demibold", "black", "heavy"]
                .iter()
                .any(|b| weight.contains(b)),
            italic: slant == "i" || slant == "o",
        },
        size: pixels
            .map(&bound)
            .or_else(|| decipoints.map(|d| points(d / 10.0))),
    }
}

/// A Window Maker texture as read from a style.
#[derive(Debug, Clone, PartialEq)]
enum Parsed {
    /// `(solid, color)`.
    Solid(Rgba),
    /// Any multi-color texture (h/v/dgradient…): colors in file order,
    /// and the direction.
    Gradient(Vec<Rgba>, GradientDirection),
    /// A pixmap texture: its representative color (average of the image,
    /// or the fallback color when the image is missing or unreadable),
    /// and what to draw when the image could be read.
    Pixmap(Rgba, Option<DrawnTexture>),
}

impl Parsed {
    /// The texture to draw where Waystep draws textures (title bars, menu
    /// titles, desktop): a gradient or a readable image; `None` for a
    /// flat color, drawn as such.
    fn drawn(&self) -> Option<DrawnTexture> {
        match self {
            Parsed::Gradient(colors, direction) if colors.len() >= 2 => {
                Some(DrawnTexture::Gradient(Gradient {
                    colors: colors.clone(),
                    direction: *direction,
                }))
            }
            Parsed::Pixmap(_, drawn) => drawn.clone(),
            _ => None,
        }
    }

    /// The one color that best stands for this texture: what reads text
    /// against (contrast), and what the elements drawn flat use.
    fn representative(&self) -> Rgba {
        match self {
            Parsed::Solid(c) => *c,
            Parsed::Gradient(colors, _) => average(colors.iter().copied()),
            Parsed::Pixmap(c, _) => *c,
        }
    }
}

/// Interprets a texture value `(type, parameters…)`.
///
/// `dir` resolves relative pixmap paths (theme packs carry their images).
fn texture(value: &Plist, dir: &Path) -> Option<Parsed> {
    let args = value.as_array()?;
    let kind = args.first()?.as_str()?;
    match kind {
        "solid" => Some(Parsed::Solid(parse_color(args.get(1)?.as_str()?)?)),
        "hgradient" | "vgradient" | "dgradient" | "hlinear" | "vlinear" | "tgradient"
        | "mgradient" => {
            let colors: Vec<Rgba> = args
                .iter()
                .skip(1)
                .filter_map(Plist::as_str)
                .filter_map(parse_color)
                .collect();
            let direction = match kind.as_bytes()[0] {
                b'v' => GradientDirection::Vertical,
                b'd' => GradientDirection::Diagonal,
                // `h…`, and `tgradient`/`mgradient`, drawn horizontally.
                _ => GradientDirection::Horizontal,
            };
            if colors.is_empty() {
                None
            } else {
                Some(Parsed::Gradient(colors, direction))
            }
        }
        // Pixmap textures: (tpixmap, file, fallback) / (spixmap, file,
        // fallback) / (cpixmap, file, fallback). The fallback color is
        // used for the areas the pixmap does not cover; here it is also
        // the fallback when the image cannot be loaded.
        // Pixmap over a gradient: (thgradient, file, opacity, color1,
        // color2). The image is laid over the gradient with the given
        // opacity (0–255): the representative color blends the two.
        "thgradient" | "tvgradient" | "tdgradient" => {
            let file = args.get(1)?.as_str()?;
            let opacity = args
                .get(2)
                .and_then(Plist::as_str)
                .and_then(|o| o.trim().parse::<u8>().ok())
                .unwrap_or(255);
            let colors: Vec<Rgba> = args
                .iter()
                .skip(3)
                .filter_map(Plist::as_str)
                .filter_map(parse_color)
                .collect();
            let gradient = (!colors.is_empty()).then(|| average(colors.iter().copied()));
            let image = load_image(dir, file);
            let avg = image.as_ref().map(image_average);
            let representative = match (avg, gradient) {
                (Some(img), Some(grad)) => blend(img, grad, opacity),
                (Some(img), None) => img,
                (None, Some(grad)) => grad,
                (None, None) => Rgba::rgb(170, 170, 170),
            };
            let direction = match kind.as_bytes()[1] {
                b'v' => GradientDirection::Vertical,
                b'd' => GradientDirection::Diagonal,
                _ => GradientDirection::Horizontal,
            };
            // Gradient of at least two colors under the image (one color
            // given: a flat one).
            let under = Gradient {
                colors: match colors.len() {
                    0 => vec![representative; 2],
                    1 => vec![colors[0]; 2],
                    _ => colors,
                },
                direction,
            };
            let drawn = image.map(|image| DrawnTexture::Image {
                image: Arc::new(image),
                mode: PixmapMode::Tile,
                fallback: representative,
                under: Some((under, opacity)),
            });
            Some(Parsed::Pixmap(representative, drawn))
        }
        // `mpixmap` (maximized) and `fpixmap` (filled) only make sense on
        // the desktop (`WorkspaceBack`), where Window Maker accepts them.
        "tpixmap" | "spixmap" | "cpixmap" | "mpixmap" | "fpixmap" => {
            let file = args.get(1)?.as_str()?;
            let fallback = args
                .get(2)
                .and_then(Plist::as_str)
                .and_then(parse_color)
                .unwrap_or(Rgba::rgb(170, 170, 170));
            let mode = match kind.as_bytes()[0] {
                b't' => PixmapMode::Tile,
                b's' => PixmapMode::Scale,
                b'c' => PixmapMode::Center,
                b'm' => PixmapMode::Maximize,
                _ => PixmapMode::Fill,
            };
            let image = load_image(dir, file);
            let representative = image.as_ref().map(image_average).unwrap_or(fallback);
            let drawn = image.map(|image| DrawnTexture::Image {
                image: Arc::new(image),
                mode,
                fallback,
                under: None,
            });
            Some(Parsed::Pixmap(representative, drawn))
        }
        _ => None,
    }
}

/// Parses a Window Maker color: `#rgb`, `#rrggbb`, `rgb:rr/gg/bb` or an
/// X11 color name (a small table of the common ones, plus `grayNN` /
/// `greyNN` percentages).
pub fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return match hex.len() {
            // `#fff` → `ff` per channel (each digit doubled).
            3 => {
                let v: Vec<u8> = hex
                    .chars()
                    .filter_map(|c| c.to_digit(16).map(|d| (d * 17) as u8))
                    .collect();
                (v.len() == 3).then(|| Rgba::rgb(v[0], v[1], v[2]))
            }
            6 => {
                let r = u8::from_str_radix(hex.get(0..2)?, 16).ok()?;
                let g = u8::from_str_radix(hex.get(2..4)?, 16).ok()?;
                let b = u8::from_str_radix(hex.get(4..6)?, 16).ok()?;
                Some(Rgba::rgb(r, g, b))
            }
            _ => None,
        };
    }
    // `rgb:r/g/b`, the X11 numeric form: 1 to 4 hexadecimal digits per
    // component (`rgb:ff/00/00` and `rgb:ffff/0000/0000` are the same
    // red), each scaled to 0–255.
    if let Some(rest) = s.strip_prefix("rgb:") {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() == 3 {
            let channel = |p: &str| -> Option<u8> {
                if p.is_empty() || p.len() > 4 {
                    return None;
                }
                let v = u32::from_str_radix(p, 16).ok()?;
                let max = (1u32 << (4 * p.len())) - 1;
                Some(((v * 255 + max / 2) / max) as u8)
            };
            return Some(Rgba::rgb(
                channel(parts[0])?,
                channel(parts[1])?,
                channel(parts[2])?,
            ));
        }
        return None;
    }
    // `gray40` / `grey40`: percentage of white.
    let lower = s.to_ascii_lowercase();
    if let Some(pct) = lower
        .strip_prefix("gray")
        .or_else(|| lower.strip_prefix("grey"))
    {
        if let Ok(p) = pct.parse::<u8>() {
            let v = (p.min(100) as u16 * 255 / 100) as u8;
            return Some(Rgba::rgb(v, v, v));
        }
    }
    named_color(&lower)
}

/// The X11 color names a theme is likely to use. The full table has about
/// three hundred entries; these cover the vast majority of real themes,
/// and anything unknown simply keeps the built-in color.
fn named_color(name: &str) -> Option<Rgba> {
    let c = |r, g, b| Some(Rgba::rgb(r, g, b));
    match name {
        "black" => c(0, 0, 0),
        "white" => c(255, 255, 255),
        "red" => c(255, 0, 0),
        "green" => c(0, 255, 0),
        "blue" => c(0, 0, 255),
        "yellow" => c(255, 255, 0),
        "magenta" => c(255, 0, 255),
        "cyan" => c(0, 255, 255),
        "gray" | "grey" => c(190, 190, 190),
        "darkgray" | "darkgrey" | "dimgray" | "dimgrey" => c(105, 105, 105),
        "lightgray" | "lightgrey" => c(211, 211, 211),
        "slategray" | "slategrey" => c(112, 128, 144),
        "navy" => c(0, 0, 128),
        "royalblue" => c(65, 105, 225),
        "skyblue" => c(135, 206, 235),
        "steelblue" => c(70, 130, 180),
        "cadetblue" => c(95, 158, 160),
        "darkblue" => c(0, 0, 139),
        "lightblue" => c(173, 216, 230),
        "darkgreen" => c(0, 100, 0),
        "lightgreen" => c(144, 238, 144),
        "seagreen" => c(46, 139, 87),
        "forestgreen" => c(34, 139, 34),
        "olive" => c(128, 128, 0),
        "olivedrab" => c(107, 142, 35),
        "darkred" => c(139, 0, 0),
        "firebrick" => c(178, 34, 34),
        "brown" => c(165, 42, 42),
        "chocolate" => c(210, 105, 30),
        "orange" => c(255, 165, 0),
        "orangered" => c(255, 69, 0),
        "gold" => c(255, 215, 0),
        "goldenrod" => c(218, 165, 32),
        "darkgoldenrod" => c(184, 134, 11),
        "pink" => c(255, 192, 203),
        "purple" => c(160, 32, 240),
        "violet" => c(238, 130, 238),
        "indigo" => c(75, 0, 130),
        "tan" => c(210, 180, 140),
        "wheat" => c(245, 222, 179),
        "beige" => c(245, 245, 220),
        _ => None,
    }
}

/// Reads an image referenced by a texture.
///
/// Window Maker themes mostly reference XPM images (a text format, read
/// by [`crate::icon::parse_xpm`]), but older theme packs use TIFF and
/// recent ones PNG: `open_image` reads them all, within the bounds of a
/// third-party image (`Bounds::IMAGE`) — a theme pack is downloaded, its
/// pictures may be hostile.
///
/// The name is looked up where Window Maker would find it: relative to
/// the theme (a theme pack carries its images), as an absolute or `~/`
/// path, then in Window Maker's `PixmapPath` and `Backgrounds`
/// directories (themes written for an installed Window Maker name
/// `"metal.xpm"` and rely on that search path).
fn load_image(dir: &Path, file: &str) -> Option<Pixmap> {
    find_image(dir, file, &pixmap_path())
}

/// Window Maker's image directories: the user's, then the system's.
fn pixmap_path() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        dirs.push(home.join("GNUstep/Library/WindowMaker/Pixmaps"));
        dirs.push(home.join("GNUstep/Library/WindowMaker/Backgrounds"));
    }
    for system in [
        "/usr/share/WindowMaker/Pixmaps",
        "/usr/share/WindowMaker/Backgrounds",
        "/usr/local/share/WindowMaker/Pixmaps",
        "/usr/local/share/WindowMaker/Backgrounds",
        "/usr/share/pixmaps",
    ] {
        dirs.push(system.into());
    }
    dirs
}

/// [`load_image`] over an explicit `search` path (the tests give their
/// own instead of the user's directories).
fn find_image(dir: &Path, file: &str, search: &[std::path::PathBuf]) -> Option<Pixmap> {
    let file = file.trim();
    if file.is_empty() {
        return None;
    }
    let mut candidates = vec![dir.join(file)];
    if let (Some(rest), Some(home)) = (file.strip_prefix("~/"), std::env::var_os("HOME")) {
        candidates.push(Path::new(&home).join(rest));
    }
    let name = Path::new(file);
    if name.is_relative() {
        candidates.extend(search.iter().map(|d| d.join(name)));
    }
    candidates
        .iter()
        .filter(|c| c.is_file())
        .find_map(|c| crate::icon::open_image(c))
}

/// Average of the *opaque* pixels of an image: the same average as for
/// gradients (per channel, opaque pixels only), the color that stands for
/// the image where Waystep draws flat colors.
fn image_average(p: &Pixmap) -> Rgba {
    // `demultiply()` undoes the premultiplication tiny-skia stores, giving
    // the true RGB.
    average(p.pixels().iter().filter(|c| c.alpha() > 0).map(|c| {
        let c = c.demultiply();
        Rgba(c.red(), c.green(), c.blue(), 255)
    }))
}

/// Relative luminance of a color (Rec. 709 weights, sRGB gamma undone).
///
/// The eye is far more sensitive to green than to blue: comparing raw
/// RGB values would see lime (128,255,0) and blue (0,0,255) as equally
/// bright, which they are not. The gamma step ("linearize") undoes the
/// way screens value their voltage; 0.03928 and the 2.4 exponent are
/// from the sRGB specification.
fn luminance(c: Rgba) -> f64 {
    let lin = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// Contrast ratio between two colors, from 1 (identical) to 21 (black on
/// white). The WCAG formula: the luminances are ordered, the lighter one
/// goes below the fraction, and 0.05 keeps the ratio finite when one of
/// the two colors is pure black.
fn contrast(a: Rgba, b: Rgba) -> f64 {
    let (l1, l2) = (luminance(a), luminance(b));
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// A text color readable over `bg`.
///
/// Kept as is when its contrast with the background reaches 3.0 (the
/// WCAG threshold for large text, close to what a title bar font looks
/// like); otherwise black or white, whichever contrasts more — a theme
/// that asks for `gray40` on `gray39` was never readable, black at
/// least is.
fn readable(text: Rgba, bg: Rgba) -> Rgba {
    if contrast(text, bg) >= 3.0 {
        return text;
    }
    let black = Rgba::rgb(0, 0, 0);
    let white = Rgba::rgb(255, 255, 255);
    if contrast(black, bg) >= contrast(white, bg) {
        black
    } else {
        white
    }
}

/// A color readable over every background of `bgs`: kept when it reaches
/// a 3:1 contrast with each, otherwise black or white, whichever has the
/// best *worst* contrast over them.
fn readable_on(text: Rgba, bgs: &[Rgba]) -> Rgba {
    let worst = |c: Rgba| {
        bgs.iter()
            .map(|&b| contrast(c, b))
            .fold(f64::INFINITY, f64::min)
    };
    if worst(text) >= 3.0 {
        return text;
    }
    let black = Rgba::rgb(0, 0, 0);
    let white = Rgba::rgb(255, 255, 255);
    if worst(black) >= worst(white) {
        black
    } else {
        white
    }
}

/// `top` laid over `bottom` with an opacity of `alpha` (0–255).
fn blend(top: Rgba, bottom: Rgba, alpha: u8) -> Rgba {
    let mix = |t: u8, b: u8| {
        ((u32::from(t) * u32::from(alpha) + u32::from(b) * (255 - u32::from(alpha)) + 127) / 255)
            as u8
    };
    Rgba::rgb(
        mix(top.0, bottom.0),
        mix(top.1, bottom.1),
        mix(top.2, bottom.2),
    )
}

/// Average of a list of colors (per channel; alpha forced opaque).
///
/// `u64` intermediates avoid overflowing when summing 255s: a 4 000 ×
/// 4 000 image holds 16 million pixels, just above what `u32` admits.
fn average(colors: impl Iterator<Item = Rgba>) -> Rgba {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for c in colors {
        r += u64::from(c.0);
        g += u64::from(c.1);
        b += u64::from(c.2);
        n += 1;
    }
    if n == 0 {
        return Rgba::rgb(170, 170, 170);
    }
    Rgba::rgb((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A minimal valid XPM (2×1, one color), as a file would contain it.
    const XPM: &str = r#"
/* XPM */
static char * tile_xpm[] = {
"2 1 1 1",
"  c #606060",
"  "};
"#;

    fn style(text: &str) -> Plist {
        plist::parse(text).expect("style parses")
    }

    /// Window Maker font names, in fontconfig and X11 forms.
    #[test]
    fn fonts_are_parsed_in_both_forms() {
        let f = parse_font("DejaVu Sans:bold:pixelsize=12").unwrap();
        assert_eq!(f.face.family.as_deref(), Some("DejaVu Sans"));
        assert!(f.face.bold && !f.face.italic);
        assert_eq!(f.size, Some(12.0));
        // Size in points after a dash: 9 pt at 96 dpi = 12 px.
        let f = parse_font("Lucida Sans-9:italic").unwrap();
        assert_eq!(f.face.family.as_deref(), Some("Lucida Sans"));
        assert!(!f.face.bold && f.face.italic);
        assert_eq!(f.size, Some(12.0));
        // Numeric weight and slant (fontconfig's scale).
        let f = parse_font("Sans:slant=0:weight=200:pixelsize=11").unwrap();
        assert!(f.face.bold && !f.face.italic);
        assert_eq!(f.size, Some(11.0));
        let f = parse_font("Sans:weight=80:slant=100").unwrap();
        assert!(!f.face.bold && f.face.italic);
        assert_eq!(f.size, None);
        // An escaped dash belongs to the family.
        let f = parse_font("Foo\\-Bar:size=6").unwrap();
        assert_eq!(f.face.family.as_deref(), Some("Foo-Bar"));
        assert_eq!(f.size, Some(8.0));
        // X11 name, pixel size; the first font of a set counts.
        let f =
            parse_font("-adobe-helvetica-bold-r-normal--12-*-*-*-*-*-*-*,-*-*-medium-r-*").unwrap();
        assert_eq!(f.face.family.as_deref(), Some("helvetica"));
        assert!(f.face.bold && !f.face.italic);
        assert_eq!(f.size, Some(12.0));
        // X11 name, size in decipoints (120 = 12 pt = 16 px), oblique.
        let f = parse_font("-*-lucida-medium-o-normal-*-*-120-*-*-*-*-*-*").unwrap();
        assert_eq!(f.face.family.as_deref(), Some("lucida"));
        assert!(!f.face.bold && f.face.italic);
        assert_eq!(f.size, Some(16.0));
        // Wildcard family: the default sans-serif.
        assert_eq!(
            parse_font("-*-*-*-*-*-*-*-*-*-*-*-*-*-*").unwrap().face,
            Face::REGULAR
        );
        // Sizes are bounded; an empty name is no font.
        assert_eq!(parse_font("Sans:pixelsize=300").unwrap().size, Some(48.0));
        assert_eq!(parse_font("Sans:pixelsize=1").unwrap().size, Some(6.0));
        assert_eq!(parse_font("  "), None);
    }

    /// A theme's fonts reach the theme, and a large title font makes the
    /// title bar taller (never shorter than the built-in one).
    #[test]
    fn theme_fonts_set_faces_and_heights() {
        let st = style(
            r#"{
                TitlebarFont = "Serif:bold:pixelsize=20";
                MenuTitleFont = "Mono:pixelsize=14";
                MenuTextFont = "Sans:italic:pixelsize=8";
            }"#,
        );
        let t = from_style(&st, &PathBuf::new(), &Theme::default());
        assert_eq!(t.title_face.family.as_deref(), Some("Serif"));
        assert!(t.title_face.bold);
        assert_eq!(t.title_font_size, 20.0);
        // 20 × 1.3 + 4 = 30.
        assert_eq!(t.title_height, 30.0);
        assert_eq!(t.menu_title_face.family.as_deref(), Some("Mono"));
        assert!(!t.menu_title_face.bold);
        assert_eq!(t.menu_title_font_size, 14.0);
        assert!(t.menu_face.italic);
        assert_eq!(t.menu_font_size, 8.0);
        // Small font: the built-in row height stays.
        assert_eq!(t.menu_item_height, Theme::default().menu_item_height);
        // No font keys: the built-in faces stay.
        let t = from_style(&style("{}"), &PathBuf::new(), &Theme::default());
        assert_eq!(t.title_face, Face::BOLD);
        assert_eq!(t.menu_face, Face::REGULAR);
    }

    #[test]
    fn colors_are_parsed_in_every_form() {
        assert_eq!(parse_color("black"), Some(Rgba::rgb(0, 0, 0)));
        assert_eq!(parse_color("White"), Some(Rgba::rgb(255, 255, 255)));
        assert_eq!(parse_color("#000000"), Some(Rgba::rgb(0, 0, 0)));
        assert_eq!(parse_color("#fff"), Some(Rgba::rgb(255, 255, 255)));
        assert_eq!(parse_color("rgb:80/80/80"), Some(Rgba::rgb(128, 128, 128)));
        assert_eq!(
            parse_color("rgb:ffff/0000/8080"),
            Some(Rgba::rgb(255, 0, 128))
        );
        assert_eq!(parse_color("rgb:f/0/8"), Some(Rgba::rgb(255, 0, 136)));
        assert_eq!(parse_color("rgb:fffff/0/0"), None);
        assert_eq!(parse_color("gray40"), Some(Rgba::rgb(102, 102, 102)));
        assert_eq!(parse_color("grey100"), Some(Rgba::rgb(255, 255, 255)));
        // Unknown name: None, the caller keeps the built-in value.
        assert_eq!(parse_color("pasune_couleur"), None);
    }

    #[test]
    fn textures_are_reduced_to_representative_colors() {
        let dir = PathBuf::new();
        let solid = texture(&style("(solid, black)"), &dir).unwrap();
        assert_eq!(solid.representative(), Rgba::rgb(0, 0, 0));

        let grad = texture(&style("(dgradient, \"#000000\", \"#ffffff\")"), &dir).unwrap();
        // Integer average: (0 + 255) / 2 = 127.
        assert_eq!(grad.representative(), Rgba::rgb(127, 127, 127));

        // Unknown texture kind: None, the key is ignored.
        assert_eq!(texture(&style("(weird, black)"), &dir), None);
    }

    #[test]
    fn pixmap_textures_load_their_image_or_fall_back() {
        // Write a real theme pack in a temporary directory: `style` plus
        // the XPM it references.
        let dir = std::env::temp_dir().join("waystep-wmtheme-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tile.xpm"), XPM).unwrap();
        std::fs::write(
            dir.join("style"),
            "{ IconBack = (tpixmap, \"tile.xpm\", \"black\"); }",
        )
        .unwrap();
        let theme = load(&dir).expect("the theme pack loads");
        // The XPM is a flat #606060: the average is exactly that.
        assert_eq!(theme.tile_top, Rgba::rgb(0x60, 0x60, 0x60));
        assert_eq!(theme.tile_bottom, Rgba::rgb(0x60, 0x60, 0x60));

        // Missing image: the fallback color is used.
        let t = texture(&style("(tpixmap, \"nope.xpm\", \"#101010\")"), &dir).unwrap();
        assert_eq!(t.representative(), Rgba::rgb(0x10, 0x10, 0x10));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_style_maps_onto_the_theme() {
        let s = style(
            "{ FTitleBack = (solid, black); FTitleColor = white; \
              UTitleBack = (solid, \"#aaaaaa\"); UTitleColor = black; \
              MenuTextBack = (solid, gray40); MenuTextColor = black; \
              HighlightColor = white; HighlightTextColor = black; \
              MenuDisabledColor = gray40; \
              MenuTitleFont = \"font\"; WorkspaceBack = (solid, blue); }",
        );
        let t = from_style(&s, Path::new(""), &Theme::default());
        assert_eq!(t.title_focused, Rgba::rgb(0, 0, 0));
        assert_eq!(t.title_focused_text, Rgba::rgb(255, 255, 255));
        assert_eq!(t.title_unfocused, Rgba::rgb(170, 170, 170));
        assert_eq!(t.title_unfocused_text, Rgba::rgb(0, 0, 0));
        assert_eq!(t.widget, Rgba::rgb(102, 102, 102));
        assert_eq!(t.menu_text, Rgba::rgb(0, 0, 0));
        assert_eq!(t.menu_highlight, Rgba::rgb(255, 255, 255));
        assert_eq!(t.menu_highlight_text, Rgba::rgb(0, 0, 0));
        // gray40 on gray40 (the same `MenuTextBack` serves as background
        // of disabled entries): contrast 1:1, the readability rule picks
        // white (5.7:1 there, against 3.7:1 for black).
        assert_eq!(t.menu_disabled_text, Rgba::rgb(255, 255, 255));
        // Keys without a Waystep equivalent are ignored: sizes, fonts and
        // the root background keep the built-in values.
        assert_eq!(t.title_height, Theme::default().title_height);
        assert!(!t.brushed);
    }

    #[test]
    fn a_two_color_gradient_fills_the_dock_tiles() {
        let s = style("{ IconBack = (vgradient, \"#202020\", \"#e0e0e0\"); }");
        let t = from_style(&s, Path::new(""), &Theme::default());
        assert_eq!(t.tile_top, Rgba::rgb(0x20, 0x20, 0x20));
        assert_eq!(t.tile_bottom, Rgba::rgb(0xe0, 0xe0, 0xe0));
    }

    /// `load_over` starts from the given theme: what the style does not
    /// set keeps the *base* value, not NeXT's. Here the title stays
    /// brushed (base theme) while the tiles take the style's color.
    #[test]
    fn a_style_loads_over_its_base_theme() {
        let base = Theme::built_in("brushed-metal").expect("built-in theme");
        let s = style("{ IconBack = (solid, black); }");
        let t = from_style(&s, Path::new(""), &base);
        assert_eq!(t.tile_top, Rgba::rgb(0, 0, 0));
        assert_eq!(t.title_focused, base.title_focused);
        assert!(t.brushed);
    }

    #[test]
    fn a_malformed_theme_keeps_the_default() {
        // A directory without a style file, an unusable texture: nothing
        // panics, the caller keeps its theme.
        assert_eq!(load(Path::new("/fake-location")), None);
        // A texture whose color name is unknown: the key is ignored.
        let s = style("{ FTitleBack = (solid, pasune_couleur); }");
        let t = from_style(&s, Path::new(""), &Theme::default());
        assert_eq!(t.title_focused, Theme::default().title_focused);
    }

    /// Gradient title textures are kept as gradients (with their
    /// direction); a solid one stays a flat color.
    #[test]
    fn title_gradients_are_kept() {
        let s = style(
            "{ FTitleBack = (vgradient, \"#000000\", \"#ffffff\"); \
               UTitleBack = (solid, gray); \
               MenuTitleBack = (dgradient, red, blue); }",
        );
        let t = from_style(&s, Path::new(""), &Theme::default());
        let Some(DrawnTexture::Gradient(g)) = t.title_focused_texture else {
            panic!("focused gradient");
        };
        assert_eq!(g.direction, GradientDirection::Vertical);
        assert_eq!(g.colors.len(), 2);
        assert!(t.title_unfocused_texture.is_none());
        let Some(DrawnTexture::Gradient(m)) = t.menu_title_texture else {
            panic!("menu title gradient");
        };
        assert_eq!(m.direction, GradientDirection::Diagonal);
    }

    /// Pixmap textures of a theme pack are kept as images (title bars,
    /// menu titles, desktop), with their mode and fallback color; a
    /// missing image falls back to a flat color, and the desktop to the
    /// fallback color.
    #[test]
    fn pixmap_textures_are_drawn_as_images() {
        let dir = std::env::temp_dir().join(format!("waystep-wmtheme-px-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tile.xpm"), XPM).unwrap();
        std::fs::write(
            dir.join("style"),
            "{ FTitleBack = (tpixmap, tile.xpm, black); \
               UTitleBack = (tvgradient, tile.xpm, 64, red, blue); \
               MenuTitleBack = (cpixmap, missing.xpm, \"#102030\"); \
               WorkspaceBack = (mpixmap, tile.xpm, \"#405060\"); }",
        )
        .unwrap();
        let t = load(&dir).expect("the theme pack loads");
        let Some(DrawnTexture::Image {
            image, mode, under, ..
        }) = &t.title_focused_texture
        else {
            panic!("focused title: an image");
        };
        assert_eq!(
            (image.width(), image.height(), *mode),
            (2, 1, PixmapMode::Tile)
        );
        assert!(under.is_none());
        // The representative color is still the image's average.
        assert_eq!(t.title_focused, Rgba::rgb(0x60, 0x60, 0x60));
        let Some(DrawnTexture::Image {
            under: Some((g, opacity)),
            ..
        }) = &t.title_unfocused_texture
        else {
            panic!("unfocused title: an image over a gradient");
        };
        assert_eq!((g.direction, *opacity), (GradientDirection::Vertical, 64));
        assert_eq!(g.colors, [Rgba::rgb(255, 0, 0), Rgba::rgb(0, 0, 255)]);
        // Missing image: the flat fallback color.
        let Some(DrawnTexture::Gradient(m)) = &t.menu_title_texture else {
            panic!("menu title: flat");
        };
        assert_eq!(m.colors, [Rgba::rgb(0x10, 0x20, 0x30); 2]);
        let Some(DrawnTexture::Image { mode, fallback, .. }) = &t.workspace_back else {
            panic!("desktop: an image");
        };
        assert_eq!(
            (*mode, *fallback),
            (PixmapMode::Maximize, Rgba::rgb(0x40, 0x50, 0x60))
        );
        // A solid desktop is a flat texture; none in the built-in themes.
        let s = style("{ WorkspaceBack = (solid, \"#123456\"); }");
        let t = from_style(&s, Path::new(""), &Theme::default());
        let Some(DrawnTexture::Gradient(w)) = &t.workspace_back else {
            panic!("desktop: flat");
        };
        assert_eq!(w.colors[0], Rgba::rgb(0x12, 0x34, 0x56));
        assert!(Theme::default().workspace_back.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// An image named without a path is found in Window Maker's search
    /// path when the theme does not carry it; the first directory that
    /// has it wins.
    #[test]
    fn images_are_found_in_the_pixmap_path() {
        let root =
            std::env::temp_dir().join(format!("waystep-wmtheme-path-{}", std::process::id()));
        let (first, second) = (root.join("Pixmaps"), root.join("Backgrounds"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(second.join("bg.xpm"), XPM).unwrap();
        let search = [first, second];
        let theme_dir = root.join("Theme.themed");
        let found = find_image(&theme_dir, "bg.xpm", &search);
        assert_eq!(found.map(|p| (p.width(), p.height())), Some((2, 1)));
        assert!(find_image(&theme_dir, "no-such-image.xpm", &search).is_none());
        assert!(find_image(&theme_dir, "  ", &search).is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    /// Dark dock tiles: the glyph (Clip number) turns white, since black
    /// would not read on them.
    #[test]
    fn glyphs_stay_readable_on_dark_tiles() {
        let s = style("{ IconBack = (solid, \"#202020\"); }");
        let t = from_style(&s, Path::new(""), &Theme::default());
        assert_eq!(t.glyph, Rgba::rgb(255, 255, 255));
        // Light tiles of the default theme: the black glyph is kept.
        let t = from_style(&style("{ }"), Path::new(""), &Theme::default());
        assert_eq!(t.glyph, Theme::default().glyph);
    }

    /// A textured gradient blends its image with its gradient colors;
    /// without the image, the gradient alone stands for it.
    #[test]
    fn textured_gradients_use_their_colors() {
        let dir = PathBuf::new();
        let t = texture(
            &style("(thgradient, \"absent.xpm\", 128, \"#000000\", \"#ffffff\")"),
            &dir,
        )
        .unwrap();
        assert_eq!(t.representative(), Rgba::rgb(127, 127, 127));
        assert_eq!(
            blend(Rgba::rgb(255, 255, 255), Rgba::rgb(0, 0, 0), 128),
            Rgba::rgb(128, 128, 128)
        );
    }

    /// `~/…` is the home directory.
    #[test]
    fn tilde_is_expanded() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let dir = Path::new(&home).join(".waystep-wmtheme-tilde-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("style"), "{ FTitleBack = (solid, red); }").unwrap();
        let t = load(Path::new("~/.waystep-wmtheme-tilde-test"));
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(t.unwrap().title_focused, Rgba::rgb(255, 0, 0));
    }

    /// The readability rule only rewrites the texts that need it, and
    /// picks black or white depending on the background.
    #[test]
    fn texts_stay_readable() {
        let white = Rgba::rgb(255, 255, 255);
        let black = Rgba::rgb(0, 0, 0);
        // Readable already: unchanged.
        assert_eq!(readable(white, black), white);
        // Unreadable on a mid gray: white reads better than black.
        assert_eq!(
            readable(Rgba::rgb(102, 102, 102), Rgba::rgb(102, 102, 102)),
            white
        );
        // Same background, near-white text: black reads better… still not
        // enough, white wins again; check the ratio to be sure black wins
        // on a light background.
        assert_eq!(readable(white, Rgba::rgb(230, 230, 230)), black);
        assert_eq!(contrast(black, white), 21.0);
    }

    /// A PNG referenced by a texture is decoded like an XPM (the older
    /// theme packs use TIFF, covered by the same decoder).
    #[test]
    fn png_textures_are_decoded() {
        let dir = std::env::temp_dir().join("waystep-wmtheme-png");
        std::fs::create_dir_all(&dir).unwrap();
        // A black pixel and a white one: the average is mid gray, like
        // the gradient test above. `GrayImage::save` writes a real PNG
        // (the `png` feature also enables the encoder).
        let img = image::GrayImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Luma([0])
            } else {
                image::Luma([255])
            }
        });
        img.save(dir.join("tile.png")).unwrap();
        let s = style("{ IconBack = (tpixmap, \"tile.png\", \"black\"); }");
        let t = from_style(&s, &dir, &Theme::default()).tile_top;
        assert_eq!(t, Rgba::rgb(127, 127, 127));
        std::fs::remove_dir_all(&dir).ok();
    }
}
