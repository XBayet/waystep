// SPDX-License-Identifier: GPL-3.0-or-later
//! Text rendering (cosmic-text) into a tiny-skia pixmap.
//!
//! # Role in the whole
//!
//! All the text drawn by Waystep (window titles, menu entries, help
//! balloons, tile labels) goes through [`TextRenderer`]. cosmic-text takes
//! care of finding the system fonts, of shaping (choice of glyphs,
//! ligatures, complex scripts) and of rasterizing the glyphs; this module
//! measures, truncates and composites the result into a tiny-skia
//! [`Pixmap`].
//!
//! The sizes received here are already in physical pixels: the caller
//! (module `draw`, `menu`, `panel`) has multiplied the theme's logical size
//! by the output's scale factor.
//!
//! # Rust notions met here
//!
//! - **Mutable borrow** (`&mut self`): almost all methods modify the glyph
//!   cache and the font database, so they borrow the `TextRenderer` for
//!   writing. Rust forbids two simultaneous mutable borrows of the same
//!   value; this is why a single instance is used, passed from function to
//!   function.
//! - **`enum`**: a type that takes one value from a fixed list ([`Align`]).
//!   A `match` on an `enum` must handle every variant, otherwise the code
//!   does not compile.
//! - **Closures** (`|x| ...`): anonymous functions that can capture local
//!   variables. `draw_aligned` passes one to cosmic-text, which calls it for
//!   each piece of glyph to paint.

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use resvg::tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::theme::Rgba;

/// Horizontal alignment of a text within its area.
///
/// `Eq` in addition to `PartialEq` states that equality is total (no special
/// case like the floating-point `NaN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// System fonts + glyph cache. Expensive to create (fonts are read): one
/// instance for the whole compositor.
///
/// The fields are not `pub`: they stay private to the module, and the rest
/// of the program can only go through the methods below.
pub struct TextRenderer {
    fonts: FontSystem,
    cache: SwashCache,
}

/// Allows `TextRenderer::default()`, equivalent to `TextRenderer::new()`.
/// Clippy (Rust's style linter) recommends providing `Default` when a type
/// has a `new()` constructor without arguments.
impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    /// Enumerates the system fonts (a slow operation, hence a single
    /// instance) and creates an empty glyph cache.
    pub fn new() -> Self {
        TextRenderer {
            fonts: FontSystem::new(),
            cache: SwashCache::new(),
        }
    }

    /// Width in physical pixels of a text of a given size (physical px).
    ///
    /// Shapes the text in a cosmic-text buffer with no imposed width
    /// (`set_size(None, None)`, hence no line wrapping), then returns the
    /// width of the longest line. The text is not drawn. The line height of
    /// 1.3 times the size is the one also used for drawing.
    pub fn measure(&mut self, text: &str, size_px: f32, bold: bool) -> f32 {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, size_px * 1.3));
        // `borrow_with` temporarily ties the buffer to the font database,
        // which it needs for every shaping operation.
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(text, &attrs(bold), Shaping::Advanced, None);
        // Iterator chain: for each shaped line (`layout_runs`), take its
        // width (`map`) and keep the largest (`fold`, which accumulates a
        // value starting from 0).
        b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Fits a text into a maximum width (px) by truncating it with "…".
    ///
    /// Returns the text unchanged if it fits, otherwise the longest prefix
    /// followed by "…" that fits, or an empty string if even "…" alone is too
    /// wide. The result is a `String` (owned, allocated text) and not a
    /// `&str` (borrowed text), because it may be a new string.
    pub fn fit(&mut self, text: &str, size_px: f32, bold: bool, max_w: f32) -> String {
        // An oversized title (nothing bounds that of an X11 window) is first
        // shortened: no title bar displays 512 characters. The work is done
        // on `char`s (Unicode characters) and not on bytes: cutting a UTF-8
        // string in the middle of a character would be invalid.
        let chars: Vec<char> = text.chars().take(512).collect();
        let whole = chars.len() == text.chars().count();
        if whole && self.measure(text, size_px, bold) <= max_w {
            return text.to_owned();
        }
        // Closure building the candidate "first n characters + …".
        let candidate = |n: usize| chars[..n].iter().collect::<String>() + "…";
        // Binary search for the longest prefix that fits: the width grows
        // with the number of characters, so only about ten candidates need
        // measuring instead of all of them. `lo` is always a prefix that fits
        // (0 at the start), `hi` an upper bound.
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.measure(&candidate(mid), size_px, bold) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        // No character fits: "…" alone is shown only if it fits.
        if lo == 0 && self.measure("…", size_px, bold) > max_w {
            return String::new();
        }
        candidate(lo)
    }

    /// Draws `text` horizontally centered in `[x, x+w]` and vertically
    /// centered around `center_y` (all in physical pixels).
    ///
    /// Shortcut to [`TextRenderer::draw_aligned`] with [`Align::Center`].
    /// The `#[allow(clippy::too_many_arguments)]` attribute silences Clippy's
    /// warning about the number of parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        size_px: f32,
        bold: bool,
        color: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
    ) {
        self.draw_aligned(
            pixmap,
            text,
            size_px,
            bold,
            color,
            x,
            w,
            center_y,
            Align::Center,
        );
    }

    /// Draws `text` in `[x, x+w]` with the desired alignment, vertically
    /// centered around `center_y`. Text that is too long is truncated.
    ///
    /// `pixmap: &mut Pixmap`: the function borrows the image for writing to
    /// paint into it; the caller gets it back modified at the end of the
    /// call.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_aligned(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        size_px: f32,
        bold: bool,
        color: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
        align: Align,
    ) {
        // Step 1: truncate the text to the available width. The new `text`
        // variable hides the parameter of the same name ("shadowing"), which
        // is common in Rust.
        let text = self.fit(text, size_px, bold, w);
        if text.is_empty() {
            return;
        }
        // Step 2: position of the top-left corner of the text, according to
        // the horizontal alignment and centering the line vertically.
        let line_h = size_px * 1.3;
        let text_w = self.measure(&text, size_px, bold);
        let free = (w - text_w).max(0.0);
        let ox = x + match align {
            Align::Left => 0.0,
            Align::Center => free / 2.0,
            Align::Right => free,
        };
        let oy = center_y - line_h / 2.0;

        // Step 3: shaping of the truncated text.
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, line_h));
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(&text, &attrs(bold), Shaping::Advanced, None);
        let base = Color::rgba(color.0, color.1, color.2, color.3);
        // Direct compositing into the pixmap ("source over", premultiplied
        // alpha): much faster than one rectangle per glyph pixel.
        //
        // Step 4: cosmic-text calls the closure for each rectangle (`gx`,
        // `gy`, `gw`, `gh`) of a given color `c`, in coordinates relative to
        // the text. That color is blended with the pixel already there:
        // result = source + destination × (1 − source alpha). The
        // `max(0)` / `min(pw)` bounds discard whatever overflows the pixmap.
        let (pw, ph) = (pixmap.width() as i32, pixmap.height() as i32);
        let (ox, oy) = (ox.round() as i32, oy.round() as i32);
        let pixels = pixmap.pixels_mut();
        b.draw(&mut self.cache, base, |gx, gy, gw, gh, c| {
            let a = c.a() as u32;
            if a == 0 {
                return;
            }
            let inv = 255 - a;
            let src = [
                c.r() as u32 * a / 255,
                c.g() as u32 * a / 255,
                c.b() as u32 * a / 255,
            ];
            for y in (oy + gy).max(0)..(oy + gy + gh as i32).min(ph) {
                for x in (ox + gx).max(0)..(ox + gx + gw as i32).min(pw) {
                    let px = &mut pixels[(y * pw + x) as usize];
                    let alpha = (a + px.alpha() as u32 * inv / 255).min(255);
                    let mix = |s: u32, d: u8| (s + d as u32 * inv / 255).min(alpha) as u8;
                    if let Some(out) = PremultipliedColorU8::from_rgba(
                        mix(src[0], px.red()),
                        mix(src[1], px.green()),
                        mix(src[2], px.blue()),
                        alpha as u8,
                    ) {
                        *px = out;
                    }
                }
            }
        });
    }
}

/// Font attributes: sans-serif, bold if requested.
///
/// `Attrs<'static>`: `Attrs` holds references, and `'static` states that
/// they only point to data valid for the whole program (here, no dynamic
/// font name). The result can therefore be used freely, without any tie to
/// a local variable.
fn attrs(bold: bool) -> Attrs<'static> {
    let a = Attrs::new().family(Family::SansSerif);
    if bold {
        a.weight(Weight::BOLD)
    } else {
        a
    }
}
