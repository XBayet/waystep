// SPDX-License-Identifier: GPL-3.0-or-later
//! Rendu de texte (cosmic-text) dans un pixmap tiny-skia.

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use resvg::tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::theme::Rgba;

/// Alignement horizontal d'un texte dans sa zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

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
        // Un titre démesuré (rien ne borne celui d'une fenêtre X11) est
        // d'abord écourté : aucune barre de titre n'affiche 512 caractères.
        let chars: Vec<char> = text.chars().take(512).collect();
        let whole = chars.len() == text.chars().count();
        if whole && self.measure(text, size_px, bold) <= max_w {
            return text.to_owned();
        }
        let candidate = |n: usize| chars[..n].iter().collect::<String>() + "…";
        // Recherche dichotomique du plus long préfixe qui tient.
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.measure(&candidate(mid), size_px, bold) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo == 0 && self.measure("…", size_px, bold) > max_w {
            return String::new();
        }
        candidate(lo)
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

    /// Dessine `text` dans `[x, x+w]` avec l'alignement voulu, centré
    /// verticalement autour de `center_y`. Le texte trop long est tronqué.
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
        let text = self.fit(text, size_px, bold, w);
        if text.is_empty() {
            return;
        }
        let line_h = size_px * 1.3;
        let text_w = self.measure(&text, size_px, bold);
        let free = (w - text_w).max(0.0);
        let ox = x + match align {
            Align::Left => 0.0,
            Align::Center => free / 2.0,
            Align::Right => free,
        };
        let oy = center_y - line_h / 2.0;

        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, line_h));
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(&text, &attrs(bold), Shaping::Advanced, None);
        let base = Color::rgba(color.0, color.1, color.2, color.3);
        // Composition directe dans le pixmap (source « over », alpha
        // prémultiplié) : bien plus rapide qu'un rectangle par pixel de glyphe.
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

fn attrs(bold: bool) -> Attrs<'static> {
    let a = Attrs::new().family(Family::SansSerif);
    if bold {
        a.weight(Weight::BOLD)
    } else {
        a
    }
}
