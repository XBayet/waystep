// SPDX-License-Identifier: GPL-3.0-or-later
//! Panels laid over the desktop: the window switcher (Alt-Tab, Window
//! Maker's "switch panel") and help balloons.
//!
//! # Role in the whole
//!
//! As with menus, the logic lives in the compositor (module `switcher` for
//! Alt-Tab, `hover` for balloons) and this module only measures and draws.
//! Size functions are separate from drawing functions: the compositor needs
//! the (logical) size to place the panel or balloon on the output before
//! asking for the image.
//!
//! # Rust notions met here
//!
//! - **Slices** (`&[Pixmap]`): a borrowed view over a sequence of contiguous
//!   elements (array, vector or part of a vector), without copying. The
//!   switcher thus receives the tiles already rendered by the caller.
//! - **`pub const`**: exported constant, evaluated at compile time.
//! - **Full path** (`crate::theme::Rgba`): an item can be named by its path
//!   from the crate root (`crate::`) without importing it with `use`.

use resvg::tiny_skia::{Pixmap, PixmapPaint, Transform};

use crate::{
    draw::{bevel, fill, line, new_pixmap},
    text::Align,
    theme::Theme,
    to_physical, TextRenderer,
};

/// Margins and spacing of the switcher (pt).
const PAD: f64 = 12.0;
const GAP: f64 = 8.0;
const TITLE: f64 = 22.0;

/// Size (pt) of the switcher for `n` tiles.
///
/// A row of tiles spaced by `GAP`, with a `PAD` margin all around and a
/// `TITLE` strip under the tiles for the title of the chosen window. `n` is
/// at least 1 so that an empty panel keeps a reasonable size.
pub fn switch_panel_size(theme: &Theme, n: usize) -> (f64, f64) {
    let n = n.max(1) as f64;
    let w = 2.0 * PAD + n * theme.tile_size + (n - 1.0) * GAP;
    let h = 2.0 * PAD + theme.tile_size + TITLE;
    (w, h)
}

/// Number of tiles that fit in `width` pt.
///
/// Inverse of [`switch_panel_size`] (at least 1). The compositor uses it to
/// display only a slice of the windows when there are too many of them for
/// the output's width.
pub fn switch_panel_capacity(theme: &Theme, width: f64) -> usize {
    (((width - 2.0 * PAD + GAP) / (theme.tile_size + GAP)).floor() as usize).max(1)
}

/// Window switcher: a row of tiles (already rendered at the scale), the
/// chosen tile framed, its title below.
///
/// `selected` is the index, in `tiles`, of the tile to frame; an index
/// outside the slice frames no tile.
pub fn switch_panel(
    theme: &Theme,
    text: &mut TextRenderer,
    scale: f64,
    tiles: &[Pixmap],
    selected: usize,
    title: &str,
) -> Pixmap {
    let (wl, hl) = switch_panel_size(theme, tiles.len());
    let (w, h) = (to_physical(wl, scale), to_physical(hl, scale));
    let mut p = new_pixmap(w, h);
    let px = |v: f64| (v * scale).round() as f32;
    let t = line(scale);
    // Step 1: raised background.
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, theme.widget);
    bevel(&mut p, 0.0, 0.0, w as f32, h as f32, t, theme);
    // Step 2: the tiles, from left to right. The selection frame is painted
    // before the tile, which covers it; only a 4 pt border around the tile
    // remains visible.
    for (i, tile) in tiles.iter().enumerate() {
        let x = px(PAD + i as f64 * (theme.tile_size + GAP));
        let y = px(PAD);
        if i == selected {
            // Selection frame, in the colors of the active title.
            let m = px(4.0);
            let s = px(theme.tile_size);
            fill(
                &mut p,
                x - m,
                y - m,
                s + 2.0 * m,
                s + 2.0 * m,
                theme.title_focused,
            );
        }
        p.draw_pixmap(
            x.round() as i32,
            y.round() as i32,
            tile.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    // Step 3: title of the chosen window, truncated to the panel width and
    // centered in the strip under the tiles.
    let fitted = text.fit(
        title,
        (theme.menu_font_size * scale) as f32,
        true,
        (w as f32 - 2.0 * px(PAD)).max(0.0),
    );
    text.draw_aligned(
        &mut p,
        &fitted,
        (theme.menu_font_size * scale) as f32,
        true,
        theme.menu_text,
        px(PAD),
        (w as f32 - 2.0 * px(PAD)).max(0.0),
        px(PAD + theme.tile_size + TITLE / 2.0 + 2.0),
        Align::Center,
    );
    p
}

/// Height (pt) of a help balloon.
///
/// Fixed, unlike the width: a balloon has only one line of text.
pub const BALLOON_HEIGHT: f64 = 20.0;

/// Width (pt) of the balloon for `label`.
///
/// Width of the text measured at scale 1, plus an 8 pt margin on each side
/// (the same margins as in [`balloon`]).
pub fn balloon_width(theme: &Theme, text: &mut TextRenderer, label: &str) -> f64 {
    text.measure(label, theme.menu_font_size as f32, false) as f64 + 16.0
}

/// Help balloon: text on a light background, dark edge (the "balloons").
///
/// The pale yellow background is fixed and does not depend on the theme,
/// unlike the edge and the text. The edge is obtained by filling the whole
/// pixmap with black, then the inside with yellow, inset by one stroke.
pub fn balloon(
    theme: &Theme,
    text: &mut TextRenderer,
    scale: f64,
    width: f64,
    label: &str,
) -> Pixmap {
    let (w, h) = (
        to_physical(width, scale),
        to_physical(BALLOON_HEIGHT, scale),
    );
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, theme.widget_black);
    fill(
        &mut p,
        t,
        t,
        w as f32 - 2.0 * t,
        h as f32 - 2.0 * t,
        crate::theme::Rgba::rgb(255, 255, 225),
    );
    text.draw_aligned(
        &mut p,
        label,
        (theme.menu_font_size * scale) as f32,
        false,
        theme.menu_text,
        (8.0 * scale) as f32,
        (w as f32 - 16.0 * scale as f32).max(0.0),
        h as f32 / 2.0,
        Align::Left,
    );
    p
}

// Dimension test: switcher size, inverse capacity, size of the pixmap
// rendered at scale 2 and height of a balloon.
#[cfg(test)]
mod tests {
    use super::*;

    /// `switch_panel_capacity` is indeed the inverse of `switch_panel_size`,
    /// and the rendered pixmap has the expected physical size (here for two
    /// tiles at scale 2).
    #[test]
    fn panel_sizes() {
        let theme = Theme::default();
        let (w, h) = switch_panel_size(&theme, 3);
        assert_eq!((w, h), (24.0 + 3.0 * 64.0 + 16.0, 24.0 + 64.0 + 22.0));
        assert_eq!(switch_panel_capacity(&theme, w), 3);
        let mut text = TextRenderer::new();
        let tile = new_pixmap(128, 128);
        let p = switch_panel(&theme, &mut text, 2.0, &[tile.clone(), tile], 1, "Terminal");
        assert_eq!(
            (p.width(), p.height()),
            (
                to_physical(24.0 + 128.0 + 8.0, 2.0),
                to_physical(110.0, 2.0)
            )
        );
        let b = balloon(&theme, &mut text, 1.0, 80.0, "Firefox");
        assert_eq!(b.height(), 20);
    }
}
