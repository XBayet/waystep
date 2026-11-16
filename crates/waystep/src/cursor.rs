// SPDX-License-Identifier: GPL-3.0-or-later
//! Cursor drawn by Waystep (TTY backend): Xcursor theme at the desired
//! physical size, with a fallback arrow if no theme is installed.
//!
//! # Place in the whole
//!
//! In nested mode, the host session draws the cursor. In TTY mode, nobody
//! else does: when the client under the pointer does not provide its own
//! cursor image but a *name* ("default", "text"…), `render.rs` asks
//! `Waystep::cursors` (a [`CursorCache`]) for the matching image, at the
//! output's size in physical pixels (logical size × scale).
//!
//! *Xcursor* is the cursor theme format inherited from X11 (folders
//! `icons/<theme>/cursors`), selected through the `XCURSOR_THEME` and
//! `XCURSOR_SIZE` variables. One file holds the same cursor at several
//! sizes.
//!
//! # Rust notions met here
//!
//! - `HashMap` and its `entry(…).or_insert_with(…)` API: the value (loading
//!   the file) is only computed if the key is absent.
//! - `..Default::default()` in a struct construction: the fields not listed
//!   take their default value.

use std::collections::HashMap;

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::Transform,
};
use waystep_render::tiny_skia::{
    FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform as SkTransform,
};

/// Logical cursor size (pt), overridable through `XCURSOR_SIZE`.
///
/// A missing or unreadable value, or one outside 8 to 256, gives 24.
pub fn logical_size() -> u32 {
    std::env::var("XCURSOR_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&s: &u32| (8..=256).contains(&s))
        .unwrap_or(24)
}

/// Cursor image ready to render.
#[derive(Clone)]
pub struct CursorImage {
    pub buffer: MemoryRenderBuffer,
    /// Size in physical pixels.
    pub size: (u32, u32),
    /// Hotspot in physical pixels.
    pub hotspot: (u32, u32),
}

/// Images already loaded, by (name, physical size): the Xcursor file is read
/// only once per name and size.
#[derive(Default)]
pub struct CursorCache {
    images: HashMap<(String, u32), CursorImage>,
}

impl CursorCache {
    /// Image of cursor `name` ("default", "text"…) for a given physical size.
    ///
    /// Cascading fallback: the requested cursor from the theme, otherwise the
    /// theme's "default", otherwise the drawn arrow. So it cannot fail. The
    /// image is cloned (the inner buffer is shared, the copy is cheap).
    pub fn get(&mut self, name: &str, size_px: u32) -> CursorImage {
        self.images
            .entry((name.to_owned(), size_px))
            .or_insert_with(|| {
                load_xcursor(name, size_px)
                    .or_else(|| {
                        (name != "default")
                            .then(|| load_xcursor("default", size_px))
                            .flatten()
                    })
                    .unwrap_or_else(|| fallback_arrow(size_px))
            })
            .clone()
    }
}

/// Loads cursor `name` from the `XCURSOR_THEME` theme ("default" if the
/// variable is absent). `None` if the theme, the cursor or the file is
/// missing, or if the file is unreadable: each `?` stops at the first
/// failure.
fn load_xcursor(name: &str, size_px: u32) -> Option<CursorImage> {
    let theme_name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
    let theme = xcursor::CursorTheme::load(&theme_name);
    let path = theme.load_icon(name)?;
    let data = std::fs::read(path).ok()?;
    let images = xcursor::parser::parse_xcursor(&data)?;
    // The smallest image at least as large as requested, otherwise the largest.
    let best = images
        .iter()
        .filter(|i| i.size >= size_px)
        .min_by_key(|i| i.size)
        .or_else(|| images.iter().max_by_key(|i| i.size))?;
    Some(CursorImage {
        // pixels_rgba: R, G, B, A bytes (premultiplied) = ABGR8888 on the DRM side.
        buffer: MemoryRenderBuffer::from_slice(
            &best.pixels_rgba,
            Fourcc::Abgr8888,
            (best.width as i32, best.height as i32),
            1,
            Transform::Normal,
            None,
        ),
        size: (best.width, best.height),
        hotspot: (best.xhot, best.yhot),
    })
}

/// Black arrow with a white border, drawn at the desired size.
///
/// Vector drawing with tiny-skia (an in-memory 2D drawing library): the
/// arrow outline is described in proportion to the size, filled in black
/// then stroked in white. The hotspot is the tip of the arrow.
fn fallback_arrow(size_px: u32) -> CursorImage {
    let s = size_px.max(8) as f32;
    let mut p = Pixmap::new(size_px.max(8), size_px.max(8)).expect("taille valide");
    let mut pb = PathBuilder::new();
    pb.move_to(0.08 * s, 0.04 * s);
    pb.line_to(0.08 * s, 0.80 * s);
    pb.line_to(0.28 * s, 0.62 * s);
    pb.line_to(0.42 * s, 0.94 * s);
    pb.line_to(0.54 * s, 0.89 * s);
    pb.line_to(0.40 * s, 0.58 * s);
    pb.line_to(0.66 * s, 0.58 * s);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color_rgba8(0, 0, 0, 255);
        p.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            SkTransform::identity(),
            None,
        );
        paint.set_color_rgba8(255, 255, 255, 255);
        let stroke = Stroke {
            width: (s / 16.0).max(1.0),
            ..Stroke::default()
        };
        p.stroke_path(&path, &paint, &stroke, SkTransform::identity(), None);
    }
    CursorImage {
        buffer: MemoryRenderBuffer::from_slice(
            p.data(),
            Fourcc::Abgr8888,
            (p.width() as i32, p.height() as i32),
            1,
            Transform::Normal,
            None,
        ),
        size: (p.width(), p.height()),
        hotspot: ((0.08 * s) as u32, (0.04 * s) as u32),
    }
}

// Test: even with no theme installed (CI machine) and for an unknown name,
// `get` returns a valid image whose hotspot lies inside the image.
#[cfg(test)]
mod tests {
    use super::*;

    /// Unknown cursor name at several sizes: an image is always returned.
    #[test]
    fn always_returns_an_image() {
        let mut cache = CursorCache::default();
        for size in [24, 36, 48] {
            let img = cache.get("un-curseur-qui-n-existe-pas", size);
            assert!(img.size.0 >= 8 && img.size.1 >= 8);
            assert!(img.hotspot.0 < img.size.0 && img.hotspot.1 < img.size.1);
        }
    }
}
