// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing of title bars, resize bars and tiles.
//!
//! # Role in the whole
//!
//! Each public function of this module produces a fresh [`Pixmap`] (an
//! in-memory RGBA image) from a [`Theme`], a logical size and the output's
//! scale factor. The compositor (crate `waystep`, module `render`) then
//! uploads these images as textures and places them around client windows
//! or in the dock and the Clip. This module knows nothing about Wayland or
//! windows: it only draws.
//!
//! The small primitives (`fill`, `bevel`, `brush`, `line`, `new_pixmap`) are
//! also used by `menu` and `panel`: they are declared `pub(crate)`, that is
//! visible throughout the crate but not from the outside.
//!
//! All drawing happens in physical pixels; logical positions (those of
//! [`Theme::titlebar_layout`], for example) are converted by multiplying by
//! `scale` and rounding, so that strokes land on whole pixels and stay
//! sharp.
//!
//! # Rust notions met here
//!
//! - **Lifetime `'a`**: `TileContent<'a>` holds references (`&'a Pixmap`,
//!   `&'a str`) to data owned by the caller. The `'a` parameter tells the
//!   compiler that the tile cannot outlive that data; it checks that no
//!   reference points to a value that has already been freed.
//! - **`enum` with data**: each variant of [`TileContent`] can carry its own
//!   fields (`Icon(&Pixmap)`, `Clip { number, name }`). A `match`
//!   destructures them to get those fields back.
//! - **`if let` and `let ... else`**: shortcuts for `match` when only one
//!   case matters. `if let Some(r) = ...` runs the block only if the value
//!   is present; `let Some(x) = ... else { return; }` leaves the function
//!   otherwise.
//! - **`vec!`**: macro that creates a vector (dynamic array) from a list of
//!   values.

use resvg::tiny_skia::{
    Color, FilterQuality, GradientStop, LinearGradient, Paint, PathBuilder, Pattern, Pixmap,
    PixmapPaint, Point, Rect as SkRect, Shader, SpreadMode, Stroke, Transform,
};

use crate::{
    theme::{Gradient, GradientDirection, PixmapMode, Rgba, Texture, Theme},
    to_physical, Rect, TextRenderer,
};

/// Visual state of a title bar.
///
/// A struct rather than a plain boolean: other states can be added without
/// changing the signature of [`titlebar`]. `Default` gives
/// `focused: false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TitlebarState {
    pub focused: bool,
    /// The miniaturize button is not drawn (application attributes
    /// `no-miniaturize-button` or `no-titlebar-buttons`); the compositor
    /// routes the clicks that would have hit the button to the title.
    pub hide_miniaturize: bool,
    /// The close button is not drawn (`no-close-button` or
    /// `no-titlebar-buttons`).
    pub hide_close: bool,
}

/// Content of a tile (dock, appicon).
///
/// The background (raised gradient) is shared by all tiles; only what is
/// drawn on top of it changes with the variant.
#[derive(Debug, Clone)]
pub enum TileContent<'a> {
    Empty,
    /// Icon already rendered at the right physical size.
    Icon(&'a Pixmap),
    /// Fallback text (initials of an application without an icon).
    Label(&'a str),
    /// Waystep logo (header tile of the dock).
    Logo,
    /// Clip: number and name of the current workspace, arrows towards the
    /// neighbouring workspaces (next at the top right, previous at the
    /// bottom left).
    Clip {
        number: usize,
        name: &'a str,
    },
}

/// Part of the Clip under the pointer.
///
/// `Next` and `Previous` are the workspace switching arrows; `Body` is the
/// rest of the tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipPart {
    Next,
    Previous,
    Body,
}

/// Fraction of the side taken by each Clip arrow.
const CLIP_ARROW: f64 = 0.3;

/// Part of the Clip at (`x`, `y`), relative to its corner, for a side `size`
/// (same units).
///
/// Used by the compositor to know which arrow a click lands on. It shares
/// the `CLIP_ARROW` constant with the drawing in [`tile`], so that the
/// clickable area matches the displayed triangle exactly.
pub fn clip_part(x: f64, y: f64, size: f64) -> ClipPart {
    let a = size * CLIP_ARROW;
    // Right triangles in the corners. A point is in the top-right triangle
    // if its distance to the right edge plus its distance to the top edge
    // does not exceed the triangle side `a`; same reasoning for the
    // bottom-left corner.
    if (size - x) + y <= a {
        ClipPart::Next
    } else if x + (size - y) <= a {
        ClipPart::Previous
    } else {
        ClipPart::Body
    }
}

/// Creates a transparent pixmap of `w` × `h` physical pixels, clamping the
/// size between 1 and 16384.
///
/// `Pixmap::new` returns an `Option` (`None` for a zero or too large size).
/// Here the clamping guarantees `Some`, hence `expect`, which extracts the
/// value and would otherwise stop the program ("panic") with this message.
pub(crate) fn new_pixmap(w: u32, h: u32) -> Pixmap {
    // Sizes partly come from clients (a window's width): they are clamped so
    // that a client can neither make tiny-skia panic nor claim gigabytes
    // (16384: the usual maximum texture size).
    const MAX: u32 = 16384;
    Pixmap::new(w.clamp(1, MAX), h.clamp(1, MAX)).expect("valid pixmap size")
}

/// Thickness of a 1 pt stroke in physical pixels.
///
/// Rounded to an integer (at least 1): a 1.5-pixel stroke would be blurry,
/// since it would partially cover two rows of pixels.
pub(crate) fn line(scale: f64) -> f32 {
    (scale.round().max(1.0)) as f32
}

/// Fills a rectangle (physical coordinates) with a solid color.
///
/// `SkRect::from_xywh` returns `None` for an invalid rectangle (negative or
/// zero width, for example); nothing is drawn then, which saves handling
/// those cases at every call.
pub(crate) fn fill(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
    if let Some(r) = SkRect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// A `w`×`h` pixmap filled with the gradient `g` (the desktop gradient,
/// see [`Theme::desktop_gradient`]); `None` for an empty size.
pub fn gradient_pixmap(g: &Gradient, w: u32, h: u32) -> Option<Pixmap> {
    let mut p = Pixmap::new(w, h)?;
    let first = g.colors.first().copied().unwrap_or(Rgba::rgb(0, 0, 0));
    fill_gradient(&mut p, (0.0, 0.0, w as f32, h as f32), first, g);
    Some(p)
}

/// A `w`×`h` pixmap filled with `texture` at output scale `scale` (a
/// Window Maker `WorkspaceBack`); `None` for an empty size.
pub fn texture_pixmap(texture: &Texture, w: u32, h: u32, scale: f64) -> Option<Pixmap> {
    let mut p = Pixmap::new(w, h)?;
    let base = match texture {
        Texture::Gradient(g) => g.colors.first().copied().unwrap_or(Rgba::rgb(0, 0, 0)),
        Texture::Image { fallback, .. } => *fallback,
    };
    fill_texture(
        &mut p,
        (0.0, 0.0, w as f32, h as f32),
        base,
        Some(texture),
        scale,
    );
    Some(p)
}

/// Fills a rectangle (physical coordinates) with a texture when there is
/// one, otherwise with the flat color `c`.
///
/// Images are drawn at the output scale: a theme pixel covers `scale`
/// physical pixels, so a tiled title bar looks the same at 1× and 2×.
/// Theme images are bitmaps: enlarged pixel for pixel at whole scales,
/// with smoothing at fractional ones.
pub(crate) fn fill_texture(
    p: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    c: Rgba,
    texture: Option<&Texture>,
    scale: f64,
) {
    match texture {
        Some(Texture::Gradient(g)) => fill_gradient(p, rect, c, g),
        Some(Texture::Image {
            image,
            mode,
            fallback,
            under,
        }) => {
            let (x, y, w, h) = rect;
            match under {
                Some((g, _)) => fill_gradient(p, rect, *fallback, g),
                None => fill(p, x, y, w, h, *fallback),
            }
            let opacity = under.as_ref().map_or(1.0, |(_, o)| f32::from(*o) / 255.0);
            fill_image(p, rect, image, *mode, opacity, scale);
        }
        None => {
            let (x, y, w, h) = rect;
            fill(p, x, y, w, h, c);
        }
    }
}

/// Lays `image` over a rectangle according to `mode` (see
/// [`PixmapMode`]), clipped to the rectangle.
///
/// tiny-skia paints an image through a *pattern* shader: a fill whose
/// color at each point is read from the image through a transform
/// (image coordinates → pixmap coordinates). `Repeat` tiles it, `Pad`
/// draws it once (the rectangle filled is then the image's own,
/// intersected with the target).
fn fill_image(
    p: &mut Pixmap,
    (x, y, w, h): (f32, f32, f32, f32),
    image: &Pixmap,
    mode: PixmapMode,
    opacity: f32,
    scale: f64,
) {
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    if iw == 0.0 || ih == 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let s = scale as f32;
    // Size of the drawn image, then its top-left corner.
    let (dw, dh) = match mode {
        PixmapMode::Tile | PixmapMode::Center => (iw * s, ih * s),
        PixmapMode::Scale => (w, h),
        PixmapMode::Maximize | PixmapMode::Fill => {
            let k = if mode == PixmapMode::Maximize {
                (w / iw).min(h / ih)
            } else {
                (w / iw).max(h / ih)
            };
            (iw * k, ih * k)
        }
    };
    let (dx, dy) = match mode {
        PixmapMode::Tile | PixmapMode::Scale => (x, y),
        _ => (x + ((w - dw) / 2.0).round(), y + ((h - dh) / 2.0).round()),
    };
    // Pixel for pixel when the enlargement is whole (crisp theme
    // bitmaps), smoothed otherwise.
    let whole = |k: f32| (k - k.round()).abs() < 1e-3;
    let quality = if whole(dw / iw) && whole(dh / ih) {
        FilterQuality::Nearest
    } else {
        FilterQuality::Bilinear
    };
    let spread = if mode == PixmapMode::Tile {
        SpreadMode::Repeat
    } else {
        SpreadMode::Pad
    };
    let transform = Transform::from_row(dw / iw, 0.0, 0.0, dh / ih, dx, dy);
    let shader = Pattern::new(image.as_ref(), spread, quality, opacity, transform);
    // Area painted: the whole rectangle for a tiled image, otherwise the
    // image's own rectangle within it.
    let area = if mode == PixmapMode::Tile {
        SkRect::from_xywh(x, y, w, h)
    } else {
        SkRect::from_ltrb(
            dx.max(x),
            dy.max(y),
            (dx + dw).min(x + w),
            (dy + dh).min(y + h),
        )
    };
    if let Some(area) = area {
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        p.fill_rect(area, &paint, Transform::identity(), None);
    }
}

/// Fills a rectangle with a gradient (two colors or more), otherwise with
/// the flat color `c`.
fn fill_gradient(p: &mut Pixmap, (x, y, w, h): (f32, f32, f32, f32), c: Rgba, g: &Gradient) {
    if g.colors.len() < 2 {
        fill(p, x, y, w, h, c);
        return;
    }
    let end = match g.direction {
        GradientDirection::Horizontal => Point::from_xy(x + w, y),
        GradientDirection::Vertical => Point::from_xy(x, y + h),
        GradientDirection::Diagonal => Point::from_xy(x + w, y + h),
    };
    let last = (g.colors.len() - 1) as f32;
    let stops = g
        .colors
        .iter()
        .enumerate()
        .map(|(i, c)| GradientStop::new(i as f32 / last, c.skia()))
        .collect();
    let shader = LinearGradient::new(
        Point::from_xy(x, y),
        end,
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    );
    match (shader, SkRect::from_xywh(x, y, w, h)) {
        (Some(shader), Some(r)) => {
            let paint = Paint {
                shader,
                ..Paint::default()
            };
            p.fill_rect(r, &paint, Transform::identity(), None);
        }
        _ => fill(p, x, y, w, h, c),
    }
}

/// NeXT-style bevel: light at the top and left, dark then black at the
/// bottom and right.
///
/// Only draws the frame, of thickness `t`, around the rectangle: the
/// background is painted beforehand by the caller. The dark edge
/// (`widget_dark`) sits just inside the black edge, which gives the raised
/// button effect.
pub(crate) fn bevel(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, t: f32, theme: &Theme) {
    fill(p, x, y, w, t, theme.widget_light);
    fill(p, x, y, t, h, theme.widget_light);
    fill(p, x, y + h - t, w, t, theme.widget_black);
    fill(p, x + w - t, y, t, h, theme.widget_black);
    fill(p, x + t, y + h - 2.0 * t, w - 2.0 * t, t, theme.widget_dark);
    fill(p, x + w - 2.0 * t, y + t, t, h - 2.0 * t, theme.widget_dark);
}

/// "Brushed metal" texture: one-pixel horizontal lines, light or dark, of
/// pseudo-random but deterministic intensity (a given bar does not flicker
/// from one frame to the next).
pub(crate) fn brush(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    let (x0, y0) = (x.round() as i32, y.round() as i32);
    let (x1, y1) = ((x + w).round() as i32, (y + h).round() as i32);
    // Linear congruential generator: each row draws a new number from the
    // sequence, always the same one since the seed is fixed. The
    // `wrapping_*` methods compute modulo 2^32 without triggering the
    // overflow error that a plain `*` or `+` would raise in debug mode.
    let mut seed: u32 = 0x9e37_79b9;
    for row in y0..y1.max(y0) {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        // Low opacity (0 to 15 out of 255) and light or dark tint, taken
        // from different bits of the seed; a zero opacity leaves the row
        // untouched.
        let alpha = ((seed >> 24) & 0x0f) as u8;
        if alpha == 0 {
            continue;
        }
        let c = if (seed >> 28) & 1 == 0 {
            Rgba(255, 255, 255, alpha)
        } else {
            Rgba(0, 0, 0, alpha)
        };
        fill(p, x0 as f32, row as f32, (x1 - x0).max(0) as f32, 1.0, c);
    }
}

/// Raised square button, physical coordinates.
fn button(p: &mut Pixmap, x: f32, y: f32, s: f32, t: f32, theme: &Theme) {
    fill(p, x, y, s, s, theme.widget);
    bevel(p, x, y, s, s, t, theme);
}

/// Converts a logical rectangle into rounded physical (x, y, width, height).
/// Returns a tuple: a group of unnamed values, which the caller unpacks with
/// `let (x, y, w, h) = ...` (`_` ignores an element).
fn px_rect(r: Rect, scale: f64) -> (f32, f32, f32, f32) {
    (
        (r.x * scale).round() as f32,
        (r.y * scale).round() as f32,
        (r.w * scale).round() as f32,
        (r.h * scale).round() as f32,
    )
}

/// Title bar of a window of logical width `width`.
///
/// Called by the compositor whenever a window's title, focus state, width or
/// scale changes. The `&Theme` and `&mut TextRenderer` parameters are
/// borrows: the function reads the theme and uses the text engine without
/// taking ownership of them. The returned `Pixmap`, on the other hand,
/// belongs to the caller.
pub fn titlebar(
    theme: &Theme,
    text: &mut TextRenderer,
    width: f64,
    scale: f64,
    title: &str,
    state: TitlebarState,
) -> Pixmap {
    // Step 1: physical size, stroke thickness and position of the areas
    // (computed in logical units, then converted with `px_rect`).
    let w = to_physical(width, scale);
    let h = to_physical(theme.title_height, scale);
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    let layout = theme.titlebar_layout(width);

    // Step 2: background according to focus. `if` is an expression in Rust:
    // here it returns a pair (background, text).
    let (bg, fg, texture) = if state.focused {
        (
            theme.title_focused,
            theme.title_focused_text,
            theme.title_focused_texture.as_ref(),
        )
    } else {
        (
            theme.title_unfocused,
            theme.title_unfocused_text,
            theme.title_unfocused_texture.as_ref(),
        )
    };
    fill_texture(&mut p, (0.0, 0.0, w as f32, h as f32), bg, texture, scale);
    // Black edge around the bar.
    fill(&mut p, 0.0, 0.0, w as f32, t, theme.widget_black);
    fill(&mut p, 0.0, h as f32 - t, w as f32, t, theme.widget_black);

    // Miniaturize button: a small hollow rectangle. Skipped entirely when
    // the application asked for no button: the title keeps its own slot
    // (the layout still reserves the button areas, so the bar is only a
    // bit emptier), exactly what Window Maker does with NoTitlebarButtons.
    let (mx, my, ms, _) = px_rect(layout.miniaturize, scale);
    if !state.hide_miniaturize {
        button(&mut p, mx, my, ms, t, theme);
        let g = ms * 0.3;
        let gw = ms - 2.0 * g;
        fill(&mut p, mx + g, my + g, gw, t, theme.glyph);
        fill(&mut p, mx + g, my + ms - g - t, gw, t, theme.glyph);
        fill(&mut p, mx + g, my + g, t, gw, theme.glyph);
        fill(&mut p, mx + ms - g - t, my + g, t, gw, theme.glyph);
    }

    // Close button: a cross, drawn as two smoothed segments (`anti_alias`)
    // since a diagonal on whole pixels would be jagged. Hidden exactly like
    // the miniaturize one above.
    let (cx, cy, cs, _) = px_rect(layout.close, scale);
    if !state.hide_close {
        button(&mut p, cx, cy, cs, t, theme);
        let m = cs * 0.3;
        let mut pb = PathBuilder::new();
        pb.move_to(cx + m, cy + m);
        pb.line_to(cx + cs - m, cy + cs - m);
        pb.move_to(cx + cs - m, cy + m);
        pb.line_to(cx + m, cy + cs - m);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(theme.glyph.skia());
            paint.anti_alias = true;
            let stroke = Stroke {
                width: (1.6 * scale) as f32,
                ..Stroke::default()
            };
            p.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    // Brushed texture over the background and buttons, but before the text
    // so as not to smear it.
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, w as f32, h as f32);
    }

    // Title centered between the buttons.
    let (tx, _, tw, _) = px_rect(layout.title, scale);
    let pad = (6.0 * scale) as f32;
    text.draw_centered(
        &mut p,
        title,
        (theme.title_font_size * scale) as f32,
        &theme.title_face,
        fg,
        tx + pad,
        (tw - 2.0 * pad).max(0.0),
        h as f32 / 2.0,
    );
    p
}

/// Resize bar under a window of logical width `width`.
///
/// A raised strip, cut by two grooves that separate the corner handles
/// (diagonal resizing) from the middle part.
pub fn resizebar(theme: &Theme, width: f64, scale: f64) -> Pixmap {
    let w = to_physical(width, scale);
    let h = to_physical(theme.resizebar_height, scale);
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, theme.widget);
    bevel(&mut p, 0.0, 0.0, w as f32, h as f32, t, theme);
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, w as f32, h as f32);
    }

    // Grooves separating the corner handles: a dark stroke followed by a
    // light one, which gives the look of a carved furrow.
    let layout = theme.resizebar_layout(width);
    for x in [layout.middle.x, layout.right.x] {
        let xp = (x * scale).round() as f32;
        fill(&mut p, xp - t, t, t, h as f32 - 2.0 * t, theme.widget_dark);
        fill(&mut p, xp, t, t, h as f32 - 2.0 * t, theme.widget_light);
    }
    p
}

/// Square dock tile (logical size `theme.tile_size`).
///
/// Also used for appicons (miniaturized windows), the Clip and empty tiles.
/// The compositor then adds [`running_mark`] or [`dim`] on top if needed.
pub fn tile(theme: &Theme, text: &mut TextRenderer, scale: f64, content: TileContent) -> Pixmap {
    let s = to_physical(theme.tile_size, scale);
    let mut p = new_pixmap(s, s);
    let t = line(scale);
    let sf = s as f32;

    // Step 1: vertical gradient background. `LinearGradient::new` returns an
    // `Option`; on failure, `unwrap_or` supplies a plain gray fallback.
    let shader = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(0.0, sf),
        vec![
            GradientStop::new(0.0, theme.tile_top.skia()),
            GradientStop::new(1.0, theme.tile_bottom.skia()),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap_or(Shader::SolidColor(Color::from_rgba8(150, 150, 150, 255)));
    if let Some(r) = SkRect::from_xywh(0.0, 0.0, sf, sf) {
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
    // Step 2: bevel and optional texture.
    bevel(&mut p, 0.0, 0.0, sf, sf, t, theme);
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, sf, sf);
    }

    // Step 3: content specific to each variant. The `match` destructures the
    // variant and binds its fields (`icon`, `number`, `name`, `label`) to
    // local variables.
    match content {
        TileContent::Empty => {}
        TileContent::Icon(icon) => {
            // Centered icon. Computed in `i32` (signed integers) because the
            // difference would be negative for an icon larger than the tile;
            // `max(0)` then pins it to the corner.
            let x = ((s as i32 - icon.width() as i32) / 2).max(0);
            let y = ((s as i32 - icon.height() as i32) / 2).max(0);
            p.draw_pixmap(
                x,
                y,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        TileContent::Logo => logo(&mut p, sf, theme),
        TileContent::Clip { number, name } => {
            // Workspace number in large type, name in small type below it,
            // then the two triangular arrows (top right: next workspace;
            // bottom left: previous workspace), sized by `CLIP_ARROW`.
            text.draw_centered(
                &mut p,
                &number.to_string(),
                (24.0 * scale) as f32,
                true,
                theme.glyph,
                t * 2.0,
                sf - t * 4.0,
                sf * 0.45,
            );
            text.draw_centered(
                &mut p,
                name,
                (9.0 * scale) as f32,
                false,
                theme.glyph,
                sf * CLIP_ARROW as f32,
                sf * (1.0 - 2.0 * CLIP_ARROW as f32),
                sf * 0.8,
            );
            // Each array element describes a triangle: the right-angle
            // vertex (`x0`, `y0`) and the signed lengths of its two sides
            // (`dx`, `dy`).
            let a = sf * CLIP_ARROW as f32 - t;
            for (x0, y0, dx, dy) in [(sf - t, t, -a, a), (t, sf - t, a, -a)] {
                let mut pb = PathBuilder::new();
                pb.move_to(x0, y0);
                pb.line_to(x0 + dx, y0);
                pb.line_to(x0, y0 + dy);
                pb.close();
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    // The color follows the theme (NeXT black, charcoal gray
                    // for brushed metal) instead of a hard-coded value.
                    paint.set_color(theme.widget_black.skia());
                    paint.anti_alias = true;
                    p.fill_path(
                        &path,
                        &paint,
                        resvg::tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        TileContent::Label(label) => {
            text.draw_centered(
                &mut p,
                label,
                (22.0 * scale) as f32,
                true,
                theme.glyph,
                t * 2.0,
                sf - t * 4.0,
                sf / 2.0,
            );
        }
    }
    p
}

/// Original logo: three raised rising steps, in a square of side `s`.
///
/// The square is divided into eighths (`unit`); each step is taller and
/// further right than the previous one, with a light highlight on the top
/// and left side. Used when no distribution logo is found.
fn logo(p: &mut Pixmap, s: f32, theme: &Theme) {
    let unit = s / 8.0;
    let t = (s / 64.0).round().max(1.0);
    let base = s - 2.0 * unit;
    for i in 0..3 {
        let x = unit * (1.5 + 1.75 * i as f32);
        let h = unit * (1.5 + 1.5 * i as f32);
        let w = unit * 1.5;
        let y = base - h;
        fill(p, x, y, w, h, Rgba::rgb(30, 30, 34));
        fill(p, x, y, w, t, theme.widget_light);
        fill(p, x, y, t, h, Rgba::rgb(120, 120, 130));
    }
    // Ground.
    fill(
        p,
        unit * 1.0,
        base,
        unit * 6.0,
        t * 2.0,
        Rgba::rgb(30, 30, 34),
    );
}

/// Veil over a tile: hidden application (Window Maker shows it dimmed).
///
/// Modifies the given pixmap in place (`&mut Pixmap`) instead of creating a
/// new one: a semi-transparent gray is composited on top.
pub fn dim(p: &mut Pixmap) {
    let (w, h) = (p.width() as f32, p.height() as f32);
    fill(p, 0.0, 0.0, w, h, Rgba(60, 60, 60, 130));
}

/// "Application running" indicator: a dot at the bottom left of the tile.
///
/// A dark disc surrounded by a one-point white halo, so that it stays
/// visible whatever the color of the icon underneath. Like [`dim`], it
/// modifies the pixmap in place.
pub fn running_mark(p: &mut Pixmap, scale: f64) {
    let r = (2.5 * scale) as f32;
    let m = (6.0 * scale) as f32;
    let (cx, cy) = (m, p.height() as f32 - m);
    let Some(circle) = PathBuilder::from_circle(cx, cy, r) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(Color::from_rgba8(255, 255, 255, 230));
    if let Some(halo) = PathBuilder::from_circle(cx, cy, r + scale as f32) {
        p.fill_path(
            &halo,
            &paint,
            resvg::tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    paint.set_color(Color::from_rgba8(20, 20, 20, 255));
    p.fill_path(
        &circle,
        &paint,
        resvg::tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}

// Drawing tests: they check the physical sizes produced and a few sample
// pixels (background, Clip arrows, presence of text). The module is only
// compiled for `cargo test` (`#[cfg(test)]`).
#[cfg(test)]
mod tests {
    use super::*;

    /// Color (without alpha) of a pixel; `unwrap` fails the test if the
    /// coordinates fall outside the image.
    fn pixel(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }

    /// The clickable areas of the Clip and the drawn arrows coincide: the
    /// points classified as `Next` / `Previous` are indeed painted in the
    /// arrow color.
    #[test]
    fn clip_corners() {
        assert_eq!(clip_part(60.0, 4.0, 64.0), ClipPart::Next);
        assert_eq!(clip_part(4.0, 60.0, 64.0), ClipPart::Previous);
        assert_eq!(clip_part(32.0, 32.0, 64.0), ClipPart::Body);
        assert_eq!(clip_part(4.0, 4.0, 64.0), ClipPart::Body);
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = tile(
            &theme,
            &mut text,
            1.0,
            TileContent::Clip {
                number: 2,
                name: "Web",
            },
        );
        let w = theme.widget_black;
        assert_eq!(pixel(&p, 60, 4), (w.0, w.1, w.2));
        assert_eq!(pixel(&p, 4, 60), (w.0, w.1, w.2));
    }

    /// A gradient texture fills the rectangle from its first color to its
    /// last one, in the requested direction.
    #[test]
    fn gradient_textures() {
        let red = Rgba::rgb(255, 0, 0);
        let blue = Rgba::rgb(0, 0, 255);
        let g = Gradient {
            colors: vec![red, blue],
            direction: GradientDirection::Horizontal,
        };
        let mut p = Pixmap::new(100, 10).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 100.0, 10.0),
            Rgba::rgb(0, 0, 0),
            Some(&Texture::Gradient(g.clone())),
            1.0,
        );
        let (r0, _, b0) = pixel(&p, 0, 5);
        let (r1, _, b1) = pixel(&p, 99, 5);
        assert!(r0 > 240 && b0 < 15, "left is red");
        assert!(r1 < 15 && b1 > 240, "right is blue");
        // Vertical: same color along a row, changing down a column.
        let g = Gradient {
            direction: GradientDirection::Vertical,
            ..g
        };
        let mut p = Pixmap::new(10, 100).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 10.0, 100.0),
            Rgba::rgb(0, 0, 0),
            Some(&Texture::Gradient(g)),
            1.0,
        );
        assert_eq!(pixel(&p, 0, 2), pixel(&p, 9, 2));
        assert_ne!(pixel(&p, 0, 2), pixel(&p, 0, 97));
        // No texture: the flat color.
        let mut p = Pixmap::new(4, 4).unwrap();
        fill_texture(&mut p, (0.0, 0.0, 4.0, 4.0), red, None, 1.0);
        assert_eq!(pixel(&p, 2, 2), (255, 0, 0));
    }

    /// A 2×2 checkerboard image: red, green on the first row, blue, white
    /// on the second.
    fn checker() -> std::sync::Arc<Pixmap> {
        let mut img = Pixmap::new(2, 2).unwrap();
        fill(&mut img, 0.0, 0.0, 1.0, 1.0, Rgba::rgb(255, 0, 0));
        fill(&mut img, 1.0, 0.0, 1.0, 1.0, Rgba::rgb(0, 255, 0));
        fill(&mut img, 0.0, 1.0, 1.0, 1.0, Rgba::rgb(0, 0, 255));
        fill(&mut img, 1.0, 1.0, 1.0, 1.0, Rgba::rgb(255, 255, 255));
        std::sync::Arc::new(img)
    }

    fn image(mode: PixmapMode) -> Texture {
        Texture::Image {
            image: checker(),
            mode,
            fallback: Rgba::rgb(0, 0, 0),
            under: None,
        }
    }

    /// Image textures at 1× and 2×: tiled from the corner, one theme pixel
    /// per `scale` physical pixels, the same pattern at both scales.
    #[test]
    fn tiled_images_follow_the_scale() {
        let (red, green, blue) = ((255, 0, 0), (0, 255, 0), (0, 0, 255));
        // 1×: the 2×2 pattern repeats every 2 pixels.
        let mut p = Pixmap::new(8, 4).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 8.0, 4.0),
            Rgba::rgb(0, 0, 0),
            Some(&image(PixmapMode::Tile)),
            1.0,
        );
        assert_eq!(pixel(&p, 0, 0), red);
        assert_eq!(pixel(&p, 1, 0), green);
        assert_eq!(pixel(&p, 0, 1), blue);
        assert_eq!(pixel(&p, 2, 0), red, "repeated");
        assert_eq!(pixel(&p, 7, 3), (255, 255, 255));
        // 2×: each image pixel covers 2×2 physical pixels, pixel for
        // pixel (no smoothing at a whole scale).
        let mut p = Pixmap::new(16, 8).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 16.0, 8.0),
            Rgba::rgb(0, 0, 0),
            Some(&image(PixmapMode::Tile)),
            2.0,
        );
        assert_eq!(pixel(&p, 0, 0), red);
        assert_eq!(pixel(&p, 1, 1), red);
        assert_eq!(pixel(&p, 2, 0), green);
        assert_eq!(pixel(&p, 3, 1), green);
        assert_eq!(pixel(&p, 0, 2), blue);
        assert_eq!(pixel(&p, 4, 0), red, "repeated every 4 physical pixels");
        // A tile starts at the rectangle's corner, not the pixmap's.
        let mut p = Pixmap::new(8, 4).unwrap();
        fill_texture(
            &mut p,
            (3.0, 1.0, 4.0, 2.0),
            Rgba::rgb(0, 0, 0),
            Some(&image(PixmapMode::Tile)),
            1.0,
        );
        assert_eq!(pixel(&p, 3, 1), red);
        assert_eq!(pixel(&p, 4, 1), green);
        assert_eq!(pixel(&p, 0, 0), (0, 0, 0), "nothing outside the rectangle");
    }

    /// Scaled, centered, maximized and filled images.
    #[test]
    fn placed_images() {
        let (red, white, black) = ((255, 0, 0), (255, 255, 255), (0, 0, 0));
        // Scaled to 8×4: each image pixel becomes 4×2, the corners keep
        // their colors (sampled away from the smoothed edges).
        let mut p = Pixmap::new(8, 4).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 8.0, 4.0),
            Rgba::rgb(0, 0, 0),
            Some(&image(PixmapMode::Scale)),
            1.0,
        );
        assert_eq!(pixel(&p, 0, 0), red);
        assert_eq!(pixel(&p, 7, 3), white);
        // Centered at 1× in 6×6: the image covers (2,2)–(4,4), the rest is
        // the fallback color.
        let mut p = Pixmap::new(6, 6).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 6.0, 6.0),
            Rgba::rgb(9, 9, 9),
            Some(&image(PixmapMode::Center)),
            1.0,
        );
        assert_eq!(
            pixel(&p, 0, 0),
            black,
            "the fallback of the texture, not `c`"
        );
        assert_eq!(pixel(&p, 2, 2), red);
        assert_eq!(pixel(&p, 3, 3), white);
        // Maximized in 8×4: square, 4×4, centered horizontally; black bars.
        let mut p = Pixmap::new(8, 4).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 8.0, 4.0),
            Rgba::rgb(0, 0, 0),
            Some(&image(PixmapMode::Maximize)),
            1.0,
        );
        assert_eq!(pixel(&p, 0, 0), black);
        assert_eq!(pixel(&p, 2, 0), red);
        assert_eq!(pixel(&p, 5, 3), white);
        assert_eq!(pixel(&p, 7, 3), black);
        // Filled in 8×4: 8×8, cropped to its middle rows; no bars.
        let mut p = Pixmap::new(8, 4).unwrap();
        fill_texture(
            &mut p,
            (0.0, 0.0, 8.0, 4.0),
            Rgba::rgb(0, 0, 0),
            Some(&image(PixmapMode::Fill)),
            1.0,
        );
        assert_eq!(pixel(&p, 0, 0), red);
        assert_eq!(pixel(&p, 7, 3), white);
    }

    /// A tiled image over a gradient (`thgradient`): at opacity 0 only the
    /// gradient shows, at 255 only the image.
    #[test]
    fn textured_gradients_blend_image_and_gradient() {
        let g = Gradient {
            colors: vec![Rgba::rgb(0, 0, 0), Rgba::rgb(0, 0, 0)],
            direction: GradientDirection::Horizontal,
        };
        let draw = |opacity| {
            let t = Texture::Image {
                image: checker(),
                mode: PixmapMode::Tile,
                fallback: Rgba::rgb(0, 0, 0),
                under: Some((g.clone(), opacity)),
            };
            let mut p = Pixmap::new(4, 4).unwrap();
            fill_texture(
                &mut p,
                (0.0, 0.0, 4.0, 4.0),
                Rgba::rgb(0, 0, 0),
                Some(&t),
                1.0,
            );
            pixel(&p, 0, 0)
        };
        assert_eq!(draw(0), (0, 0, 0));
        assert_eq!(draw(255), (255, 0, 0));
        let (r, _, _) = draw(128);
        assert!((120..=136).contains(&r), "half red: {r}");
    }

    /// The physical size of the title bar follows `to_physical` exactly,
    /// fractional scales included.
    #[test]
    fn titlebar_sizes_follow_scale() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        for scale in [1.0, 1.5, 2.0, 3.0] {
            let p = titlebar(
                &theme,
                &mut text,
                400.0,
                scale,
                "foot",
                TitlebarState::default(),
            );
            assert_eq!(p.width(), to_physical(400.0, scale));
            assert_eq!(p.height(), to_physical(theme.title_height, scale));
        }
    }

    #[test]
    fn focused_titlebar_is_dark() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            2.0,
            "",
            TitlebarState {
                focused: true,
                ..Default::default()
            },
        );
        // Middle of the title area, without text: black background.
        assert_eq!(pixel(&p, 400, 22), (0, 0, 0));
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            2.0,
            "",
            TitlebarState {
                focused: false,
                ..Default::default()
            },
        );
        assert_eq!(pixel(&p, 400, 22), (170, 170, 170));
    }

    /// The title is actually painted: light pixels appear in the middle of
    /// an active bar, whose background is black. Catches a regression in
    /// text rendering (font not found, wrong position…).
    #[test]
    fn title_text_is_drawn() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            1.0,
            "Terminal",
            TitlebarState {
                focused: true,
                ..Default::default()
            },
        );
        let row = 11;
        let lit = (100..300).filter(|&x| pixel(&p, x, row).0 > 128).count();
        assert!(lit > 0, "no text pixel in the middle of the bar");
    }

    #[test]
    fn tile_sizes_follow_scale() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = tile(&theme, &mut text, 2.0, TileContent::Label("Ff"));
        assert_eq!((p.width(), p.height()), (128, 128));
        let p = resizebar(&theme, 300.0, 1.5);
        assert_eq!((p.width(), p.height()), (450, 12));
    }
}
