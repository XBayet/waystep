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
use crate::theme::{Gradient, GradientDirection, Rgba, Theme};

/// Loads a Window Maker theme and maps it onto Waystep's [`Theme`].
///
/// `path` is either a theme pack directory (it must contain a `style`
/// file), or a style file directly. Keys that Waystep has no equivalent
/// for (fonts, root background…) are ignored; unknown color names fall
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
    // Title bars and menu titles: gradients are drawn as such (the
    // representative color stays for the text contrast); other textures
    // are reduced to their representative color.
    if let Some(t) = style.get("FTitleBack").and_then(|t| texture(t, dir)) {
        theme.title_focused = t.representative();
        theme.title_focused_texture = t.gradient();
    }
    if let Some(t) = style.get("UTitleBack").and_then(|t| texture(t, dir)) {
        theme.title_unfocused = t.representative();
        theme.title_unfocused_texture = t.gradient();
    }
    if let Some(t) = style.get("MenuTitleBack").and_then(|t| texture(t, dir)) {
        theme.menu_title_texture = Some(t.gradient().unwrap_or(Gradient {
            colors: vec![t.representative(); 2],
            direction: GradientDirection::Horizontal,
        }));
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
            Texture::Gradient(colors, _) if colors.len() >= 2 => {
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

/// A Window Maker texture, reduced to what Waystep can draw.
#[derive(Debug, Clone, PartialEq)]
enum Texture {
    /// `(solid, color)`.
    Solid(Rgba),
    /// Any multi-color texture (h/v/dgradient…): colors in file order,
    /// and the direction.
    Gradient(Vec<Rgba>, GradientDirection),
    /// A pixmap texture: representative color of the image, or the
    /// fallback color when the image is missing or unreadable.
    Pixmap(Rgba),
}

impl Texture {
    /// The gradient to draw, for a gradient texture.
    fn gradient(&self) -> Option<Gradient> {
        match self {
            Texture::Gradient(colors, direction) if colors.len() >= 2 => Some(Gradient {
                colors: colors.clone(),
                direction: *direction,
            }),
            _ => None,
        }
    }

    /// The one color that best stands for this texture.
    fn representative(&self) -> Rgba {
        match self {
            Texture::Solid(c) => *c,
            Texture::Gradient(colors, _) => average(colors.iter().copied()),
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
            let direction = match kind.as_bytes()[0] {
                b'v' => GradientDirection::Vertical,
                b'd' => GradientDirection::Diagonal,
                // `h…`, and `tgradient`/`mgradient`, drawn horizontally.
                _ => GradientDirection::Horizontal,
            };
            if colors.is_empty() {
                None
            } else {
                Some(Texture::Gradient(colors, direction))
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
            Some(Texture::Pixmap(
                match (image_average(dir, file), gradient) {
                    (Some(img), Some(grad)) => blend(img, grad, opacity),
                    (Some(img), None) => img,
                    (None, Some(grad)) => grad,
                    (None, None) => Rgba::rgb(170, 170, 170),
                },
            ))
        }
        "tpixmap" | "spixmap" | "cpixmap" => {
            let file = args.get(1)?.as_str()?;
            let fallback = args
                .get(2)
                .and_then(Plist::as_str)
                .and_then(parse_color)
                .unwrap_or(Rgba::rgb(170, 170, 170));
            Some(Texture::Pixmap(
                image_average(dir, file).unwrap_or(fallback),
            ))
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

/// Average of the *opaque* pixels of an image referenced by a texture.
///
/// Window Maker themes mostly reference XPM images (a text format, read
/// by [`parse_xpm`]), but older theme packs use TIFF and recent ones
/// PNG: the `image` crate decodes those two formats. The average is the
/// same as for gradients (per channel, opaque pixels only), since
/// Waystep draws a texture as one representative color.
fn image_average(dir: &Path, file: &str) -> Option<Rgba> {
    let path = dir.join(file);
    // XPM first: one text read, no image decoder involved. A file that
    // exists but is not a valid XPM falls through to the decoders below.
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Some(p) = parse_xpm(&text) {
            // `demultiply()` undoes the premultiplication tiny-skia
            // stores, giving the true RGB; its accessors return f32
            // values in 0..1, scaled back to 0..255 here.
            return Some(average(p.pixels().iter().filter(|c| c.alpha() > 0).map(
                |c| {
                    let c = c.demultiply();
                    Rgba(c.red(), c.green(), c.blue(), 255)
                },
            )));
        }
    }
    // Binary image (TIFF, PNG…). `image::open` guesses the format from
    // the file's content; only the formats compiled in (`png`, `tiff`
    // features) are recognized.
    let img = image::open(&path).ok()?.to_rgba8();
    Some(average(
        img.pixels()
            .filter(|p| p[3] > 0)
            .map(|p| Rgba(p[0], p[1], p[2], 255)),
    ))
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
        let g = t.title_focused_texture.expect("focused gradient");
        assert_eq!(g.direction, GradientDirection::Vertical);
        assert_eq!(g.colors.len(), 2);
        assert!(t.title_unfocused_texture.is_none());
        let m = t.menu_title_texture.expect("menu title gradient");
        assert_eq!(m.direction, GradientDirection::Diagonal);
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
