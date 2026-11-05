// SPDX-License-Identifier: GPL-3.0-or-later
//! Rendu de texte (cosmic-text) dans un pixmap tiny-skia.

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use resvg::tiny_skia::{Paint, Pixmap, Rect as SkRect, Transform};

use crate::theme::Rgba;

/// Polices système + cache de glyphes. Coûteux à créer (lecture des polices) :
/// une instance pour tout le compositeur.
pub struct TextRenderer {
    fonts: FontSystem,
    cache: SwashCache,
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    pub fn new() -> Self {
        TextRenderer {
            fonts: FontSystem::new(),
            cache: SwashCache::new(),
        }
    }

    /// Largeur en pixels physiques d'un texte d'une taille donnée (px physiques).
    pub fn measure(&mut self, text: &str, size_px: f32, bold: bool) -> f32 {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, size_px * 1.3));
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(text, &attrs(bold), Shaping::Advanced, None);
        b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Ajuste un texte à une largeur maximale (px) en le tronquant avec « … ».
    pub fn fit(&mut self, text: &str, size_px: f32, bold: bool, max_w: f32) -> String {
        if self.measure(text, size_px, bold) <= max_w {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        let mut n = chars.len();
        while n > 0 {
            n -= 1;
            let candidate: String = chars[..n].iter().collect::<String>() + "…";
            if self.measure(&candidate, size_px, bold) <= max_w {
                return candidate;
            }
        }
        String::new()
    }

    /// Dessine `text` centré horizontalement dans `[x, x+w]` et verticalement
    /// autour de `center_y` (tout en pixels physiques).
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
        let text = self.fit(text, size_px, bold, w);
        if text.is_empty() {
            return;
        }
        let line_h = size_px * 1.3;
        let text_w = self.measure(&text, size_px, bold);
        let ox = x + ((w - text_w) / 2.0).max(0.0);
        let oy = center_y - line_h / 2.0;

        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, line_h));
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(&text, &attrs(bold), Shaping::Advanced, None);
        let base = Color::rgba(color.0, color.1, color.2, color.3);
        b.draw(&mut self.cache, base, |gx, gy, gw, gh, c| {
            let Some(rect) =
                SkRect::from_xywh(ox + gx as f32, oy + gy as f32, gw as f32, gh as f32)
            else {
                return;
            };
            let mut paint = Paint::default();
            paint.set_color_rgba8(c.r(), c.g(), c.b(), c.a());
            paint.anti_alias = false;
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        });
    }
}

fn attrs(bold: bool) -> Attrs<'static> {
    let a = Attrs::new().family(Family::SansSerif);
    if bold {
        a.weight(Weight::BOLD)
    } else {
        a
    }
}
