// SPDX-License-Identifier: GPL-3.0-or-later
//! Aperçu du thème : `cargo run -p waystep-render --example preview -- <dossier>`
//! écrit une planche PNG (barres de titre, barre de redimensionnement, tuiles) à 1×, 1,5× et 2×.

use waystep_render::{
    icon, resizebar, tile,
    tiny_skia::{Pixmap, PixmapPaint, Transform},
    titlebar, TextRenderer, Theme, TileContent, TitlebarState,
};

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let theme = Theme::default();
    let mut text = TextRenderer::new();

    for scale in [1.0, 1.5, 2.0] {
        let w = 420.0;
        let parts = [
            titlebar(
                &theme,
                &mut text,
                w,
                scale,
                "foot — ~/waystep",
                TitlebarState { focused: true },
            ),
            titlebar(
                &theme,
                &mut text,
                w,
                scale,
                "Firefox",
                TitlebarState { focused: false },
            ),
            resizebar(&theme, w, scale),
        ];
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

        let gap = (8.0 * scale) as u32;
        let width = parts[0].width() + 2 * gap;
        let height =
            parts.iter().map(|p| p.height() + gap).sum::<u32>() + tiles[0].height() + 2 * gap;
        let mut sheet = Pixmap::new(width, height).unwrap();
        sheet.fill(waystep_render::tiny_skia::Color::from_rgba8(
            80, 90, 110, 255,
        ));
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
        let path = format!("{out}/theme-{scale}x.png");
        sheet.save_png(&path).unwrap();
        println!("{path}");
    }
}
