// SPDX-License-Identifier: GPL-3.0-or-later
//! Theme preview: `cargo run -p waystep-render --example preview -- <directory>`
//! writes a PNG sheet (title bars, resize bar, tiles) at 1×, 1.5× and 2×.
//!
//! # Role in the whole
//!
//! A Cargo "example" is a small program placed in `examples/` that uses the
//! crate as any other program would: it only has access to the public API
//! re-exported by `lib.rs`. This one is for checking the default theme by
//! eye, without starting a compositor. It writes one `theme-<scale>x.png`
//! file per scale factor into the given directory (the current directory by
//! default) and prints the path of each file.
//!
//! # Rust notions met here
//!
//! - **`fn main()`**: entry point of the program.
//! - **`unwrap_or_else`**: extracts the value of an `Option`, or computes a
//!   fallback value with the supplied closure if it is absent.
//! - **`unwrap()`**: extracts the value or stops the program with an error.
//!   Acceptable in a demonstration tool, to be avoided in the compositor.
//! - **`format!("{out}/...")`**: variable names between braces are replaced
//!   by their value.

use waystep_render::{
    icon, resizebar, tile,
    tiny_skia::{Pixmap, PixmapPaint, Transform},
    titlebar, TextRenderer, Theme, TileContent, TitlebarState,
};

fn main() {
    // Output directory: first command-line argument (element 0 is the
    // program name), otherwise the current directory.
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let theme = Theme::default();
    let mut text = TextRenderer::new();

    // One sheet per scale, including a fractional one (1.5×), to check that
    // the rendering stays sharp without enlarging after the fact.
    for scale in [1.0, 1.5, 2.0] {
        // Step 1: window elements (active title bar, inactive title bar,
        // resize bar), all 420 pt wide.
        let w = 420.0;
        let parts = [
            titlebar(
                &theme,
                &mut text,
                w,
                scale,
                "foot — ~/waystep",
                TitlebarState {
                    focused: true,
                    ..Default::default()
                },
            ),
            titlebar(
                &theme,
                &mut text,
                w,
                scale,
                "Firefox",
                TitlebarState {
                    focused: false,
                    ..Default::default()
                },
            ),
            resizebar(&theme, w, scale),
        ];
        // Step 2: three tiles (logo, terminal icon from the installed icon
        // theme or fallback initials if it cannot be found, empty tile).
        // `match &term` examines the option without consuming it.
        let icon_px = (48.0 * scale) as u32;
        let term = icon::load("utilities-terminal", icon_px);
        let tiles = [
            tile(&theme, &mut text, scale, TileContent::Logo),
            match &term {
                Some(i) => tile(&theme, &mut text, scale, TileContent::Icon(i)),
                None => tile(&theme, &mut text, scale, TileContent::Label("Te")),
            },
            tile(&theme, &mut text, scale, TileContent::Empty),
        ];

        // Step 3: size of the sheet. Window elements are stacked vertically,
        // tiles lined up on a last row; `sum::<u32>()` states the type of the
        // total, which the compiler cannot guess on its own here.
        let gap = (8.0 * scale) as u32;
        let width = parts[0].width() + 2 * gap;
        let height =
            parts.iter().map(|p| p.height() + gap).sum::<u32>() + tiles[0].height() + 2 * gap;
        let mut sheet = Pixmap::new(width, height).unwrap();
        sheet.fill(waystep_render::tiny_skia::Color::from_rgba8(
            80, 90, 110, 255,
        ));
        // Step 4: paste the elements, then the tiles side by side.
        // `as_ref()` gives a read-only view of the pixmap, the type expected
        // by `draw_pixmap`.
        let mut y = gap;
        for p in parts.iter() {
            sheet.draw_pixmap(
                gap as i32,
                y as i32,
                p.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            y += p.height() + gap;
        }
        let mut x = gap;
        for t in tiles.iter() {
            sheet.draw_pixmap(
                x as i32,
                y as i32,
                t.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            x += t.width();
        }
        // Step 5: write the PNG.
        let path = format!("{out}/theme-{scale}x.png");
        sheet.save_png(&path).unwrap();
        println!("{path}");
    }
}
