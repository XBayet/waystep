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
//! "#232337")` or `(tpixmap, "tile.xpm", "#808080")`. Waystep draws its
//! decorations as flat colors (plus the optional brushed-metal texture), so
//! a rich texture is *reduced to a representative color*: the average of
//! its colors for gradients, the average of its pixels for pixmaps. This
//! keeps every Window Maker theme loadable (no crash, no unreadable text)
//! while staying honest about fidelity: a textured title bar becomes its
//! dominant color.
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

use crate::icon::parse_xpm;
use crate::theme::{Rgba, Theme};

/// Loads a Window Maker theme and maps it onto Waystep's [`Theme`].
///
/// `path` is either a theme pack directory (it must contain a `style`
/// file), or a style file directly. Keys that Waystep has no equivalent
/// for (fonts, root background…) are ignored; unknown color names fall
/// back to the built-in theme value for that key. `None` means "this path
/// is not a usable theme": the caller keeps its current theme.
pub fn load(path: &Path) -> Option<Theme> {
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
    Some(from_style(&root, &dir))
}

/// Maps a parsed style dictionary onto a [`Theme`], starting from the
/// built-in default: every key the style does not set keeps the NeXT value.
///
/// Pure function (no filesystem) when the style has no pixmap textures, so
/// it can be tested offline.
pub fn from_style(style: &Plist, dir: &Path) -> Theme {
    let mut theme = Theme::default();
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
    if let Some(t) = style.get("FTitleBack").and_then(|t| texture(t, dir)) {
        theme.title_focused = t.representative();
    }
    if let Some(t) = style.get("UTitleBack").and_then(|t| texture(t, dir)) {
        theme.title_unfocused = t.representative();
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
            Texture::Gradient(colors) if colors.len() >= 2 => {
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
    theme
}

/// A Window Maker texture, reduced to what Waystep can draw.
#[derive(Debug, Clone, PartialEq)]
enum Texture {
    /// `(solid, color)`.
    Solid(Rgba),
    /// Any multi-color texture (h/v/dgradient…): colors in file order.
    Gradient(Vec<Rgba>),
    /// A pixmap texture: representative color of the image, or the
    /// fallback color when the image is missing or unreadable.
    Pixmap(Rgba),
}

impl Texture {
    /// The one color that best stands for this texture.
    fn representative(&self) -> Rgba {
        match self {
            Texture::Solid(c) => *c,
            Texture::Gradient(colors) => average(colors.iter().copied()),
            Texture::Pixmap(c) => *c,
        }
    }
}

/// Interprets a texture value `(type, parameters…)`.
///
/// `dir` resolves relative pixmap paths (theme packs carry their images).
fn texture(value: &Plist, dir: &Path) -> Option<Texture> {
    let args = value.as_array()?;
    let kind = args.first()?.as_str()?;
    match kind {
        "solid" => Some(Texture::Solid(parse_color(args.get(1)?.as_str()?)?)),
        "hgradient" | "vgradient" | "dgradient" | "hlinear" | "vlinear" | "tgradient"
        | "mgradient" => {
            let colors: Vec<Rgba> = args
                .iter()
                .skip(1)
                .filter_map(Plist::as_str)
                .filter_map(parse_color)
                .collect();
            if colors.is_empty() {
                None
            } else {
                Some(Texture::Gradient(colors))
            }
        }
        // Pixmap textures: (tpixmap, file, fallback) / (spixmap, file,
        // fallback) / (cpixmap, file, fallback). The fallback color is
        // used for the areas the pixmap does not cover; here it is also
        // the fallback when the image cannot be loaded.
        "tpixmap" | "spixmap" | "cpixmap" | "thgradient" | "tvgradient" => {
            let file = args.get(1)?.as_str()?;
            let fallback = args
                .get(2)
                .and_then(Plist::as_str)
                .and_then(parse_color)
                .unwrap_or(Rgba::rgb(170, 170, 170));
            let pixmap = std::fs::read_to_string(dir.join(file))
                .ok()
                .and_then(|text| parse_xpm(&text));
            Some(match pixmap {
                // Average of the *opaque* pixels of the image.
                // `demultiply()` undoes the premultiplication tiny-skia
                // stores, giving the true RGB; its accessors return f32
                // in 0..1, scaled back to 0..255 here.
                Some(p) => Texture::Pixmap(average(
                    p.pixels()
                        .iter()
                        .filter(|c| c.alpha() > 0)
                        // `demultiply()` undoes the premultiplication
                        // tiny-skia stores, giving the true RGB.
                        .map(|c| {
                            let c = c.demultiply();
                            Rgba(c.red(), c.green(), c.blue(), 255)
                        }),
                )),
                None => Texture::Pixmap(fallback),
            })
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
    // `rgb:rr/gg/bb`, the X11 numeric form.
    if let Some(rest) = s.strip_prefix("rgb:") {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() == 3 {
            let r = u8::from_str_radix(parts[0], 16).ok()?;
            let g = u8::from_str_radix(parts[1], 16).ok()?;
            let b = u8::from_str_radix(parts[2], 16).ok()?;
            return Some(Rgba::rgb(r, g, b));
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

/// Average of a list of colors (per channel; alpha forced opaque).
///
/// `u16` intermediates avoid overflowing when summing 255s; `fold` walks
/// the colors keeping the running sums.
fn average(colors: impl Iterator<Item = Rgba>) -> Rgba {
    let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
    for c in colors {
        r += c.0 as u32;
        g += c.1 as u32;
        b += c.2 as u32;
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

    #[test]
    fn colors_are_parsed_in_every_form() {
        assert_eq!(parse_color("black"), Some(Rgba::rgb(0, 0, 0)));
        assert_eq!(parse_color("White"), Some(Rgba::rgb(255, 255, 255)));
        assert_eq!(parse_color("#000000"), Some(Rgba::rgb(0, 0, 0)));
        assert_eq!(parse_color("#fff"), Some(Rgba::rgb(255, 255, 255)));
        assert_eq!(parse_color("rgb:80/80/80"), Some(Rgba::rgb(128, 128, 128)));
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
        let t = from_style(&s, Path::new(""));
        assert_eq!(t.title_focused, Rgba::rgb(0, 0, 0));
        assert_eq!(t.title_focused_text, Rgba::rgb(255, 255, 255));
        assert_eq!(t.title_unfocused, Rgba::rgb(170, 170, 170));
        assert_eq!(t.title_unfocused_text, Rgba::rgb(0, 0, 0));
        assert_eq!(t.widget, Rgba::rgb(102, 102, 102));
        assert_eq!(t.menu_text, Rgba::rgb(0, 0, 0));
        assert_eq!(t.menu_highlight, Rgba::rgb(255, 255, 255));
        assert_eq!(t.menu_highlight_text, Rgba::rgb(0, 0, 0));
        assert_eq!(t.menu_disabled_text, Rgba::rgb(102, 102, 102));
        // Keys without a Waystep equivalent are ignored: sizes, fonts and
        // the root background keep the built-in values.
        assert_eq!(t.title_height, Theme::default().title_height);
        assert!(!t.brushed);
    }

    #[test]
    fn a_two_color_gradient_fills_the_dock_tiles() {
        let s = style("{ IconBack = (vgradient, \"#202020\", \"#e0e0e0\"); }");
        let t = from_style(&s, Path::new(""));
        assert_eq!(t.tile_top, Rgba::rgb(0x20, 0x20, 0x20));
        assert_eq!(t.tile_bottom, Rgba::rgb(0xe0, 0xe0, 0xe0));
    }

    #[test]
    fn a_malformed_theme_keeps_the_default() {
        // A directory without a style file, an unusable texture: nothing
        // panics, the caller keeps its theme.
        assert_eq!(load(Path::new("/emplacement-factice")), None);
        // A texture whose color name is unknown: the key is ignored.
        let s = style("{ FTitleBack = (solid, pasune_couleur); }");
        let t = from_style(&s, Path::new(""));
        assert_eq!(t.title_focused, Theme::default().title_focused);
    }
}
