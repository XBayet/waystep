// SPDX-License-Identifier: GPL-3.0-or-later
//! Éléments de dessin communs aux dock-apps : écran en creux, texte, jauges,
//! graphes d'historique. Toutes les coordonnées sont en points (pt) dans la
//! tuile (64×64 pt) ; le [`Painter`] les convertit en pixels physiques et les
//! aligne sur la grille de pixels, pour un rendu net à tout scale.

use std::collections::VecDeque;

use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};
use waystep_render::{theme::Rgba, Align, TextRenderer};

/// Palette commune : un écran LCD sombre, à la manière des dock-apps d'origine.
pub mod color {
    use waystep_render::theme::Rgba;

    pub const SCREEN: Rgba = Rgba::rgb(24, 28, 34);
    pub const BEZEL_DARK: Rgba = Rgba::rgb(60, 60, 60);
    pub const BEZEL_LIGHT: Rgba = Rgba::rgb(235, 235, 235);
    /// Valeur principale.
    pub const INK: Rgba = Rgba::rgb(130, 220, 255);
    /// Libellés et valeurs secondaires.
    pub const DIM: Rgba = Rgba::rgb(200, 204, 210);
    /// Fond des jauges, graduations.
    pub const TRACK: Rgba = Rgba::rgb(46, 54, 64);
    pub const GREEN: Rgba = Rgba::rgb(120, 230, 140);
    pub const AMBER: Rgba = Rgba::rgb(255, 190, 90);
    pub const RED: Rgba = Rgba::rgb(255, 110, 100);
}

/// Zone rectangulaire en pt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Cadre de l'écran en creux et zone utile à l'intérieur, en pt.
pub const SCREEN: Area = Area {
    x: 4.0,
    y: 4.0,
    w: 56.0,
    h: 56.0,
};
pub const INNER: Area = Area {
    x: 7.0,
    y: 6.0,
    w: 50.0,
    h: 52.0,
};

/// Couleur d'alerte pour un taux d'occupation (0 à 1) : vert, ambre, rouge.
pub fn level_color(fraction: f32) -> Rgba {
    if fraction >= 0.9 {
        color::RED
    } else if fraction >= 0.7 {
        color::AMBER
    } else {
        color::GREEN
    }
}

/// Historique borné de valeurs normalisées (0 à 1), la plus récente en dernier.
#[derive(Debug, Clone)]
pub struct History {
    cap: usize,
    values: VecDeque<f32>,
}

impl History {
    pub fn new(cap: usize) -> Self {
        History {
            cap: cap.max(1),
            values: VecDeque::new(),
        }
    }

    pub fn push(&mut self, v: f32) {
        if self.values.len() == self.cap {
            self.values.pop_front();
        }
        self.values
            .push_back(if v.is_finite() { v.max(0.0) } else { 0.0 });
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Valeurs de la plus ancienne à la plus récente.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = f32> + '_ {
        self.values.iter().copied()
    }

    pub fn max(&self) -> f32 {
        self.values.iter().copied().fold(0.0, f32::max)
    }
}

/// Dessine dans le pixmap d'une tuile, en pt.
pub struct Painter<'a> {
    canvas: &'a mut Pixmap,
    scale: f32,
    text: &'a mut TextRenderer,
}

impl<'a> Painter<'a> {
    pub fn new(canvas: &'a mut Pixmap, scale: f64, text: &'a mut TextRenderer) -> Self {
        Painter {
            canvas,
            scale: scale as f32,
            text,
        }
    }

    /// Bord physique (px) correspondant à une coordonnée en pt.
    fn px(&self, pt: f32) -> f32 {
        (pt * self.scale).round()
    }

    /// Épaisseur d'un trait fin : 1 pt, jamais moins d'un pixel.
    fn hairline(&self) -> f32 {
        self.scale.round().max(1.0)
    }

    /// Rectangle plein, bords alignés sur les pixels.
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        let (x0, y0) = (self.px(x), self.px(y));
        let (x1, y1) = (self.px(x + w), self.px(y + h));
        self.rect_px(x0, y0, x1 - x0, y1 - y0, c);
    }

    fn rect_px(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        if let Some(r) = Rect::from_xywh(x, y, w, h) {
            let mut paint = Paint::default();
            paint.set_color(c.skia());
            self.canvas
                .fill_rect(r, &paint, Transform::identity(), None);
        }
    }

    /// Écran LCD en creux occupant la tuile ; renvoie la zone utile.
    pub fn screen(&mut self) -> Area {
        let Area { x, y, w, h } = SCREEN;
        let t = self.hairline();
        let (x0, y0) = (self.px(x), self.px(y));
        let (w0, h0) = (self.px(x + w) - x0, self.px(y + h) - y0);
        self.rect_px(x0, y0, w0, h0, color::SCREEN);
        self.rect_px(x0, y0, w0, t, color::BEZEL_DARK);
        self.rect_px(x0, y0, t, h0, color::BEZEL_DARK);
        self.rect_px(x0, y0 + h0 - t, w0, t, color::BEZEL_LIGHT);
        self.rect_px(x0 + w0 - t, y0, t, h0, color::BEZEL_LIGHT);
        INNER
    }

    /// Texte dans `[x, x+w]`, centré verticalement autour de `center_y`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        s: &str,
        size: f32,
        bold: bool,
        c: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
        align: Align,
    ) {
        self.text.draw_aligned(
            self.canvas,
            s,
            size * self.scale,
            bold,
            c,
            x * self.scale,
            w * self.scale,
            center_y * self.scale,
            align,
        );
    }

    /// Le texte tient-il dans `w` pt sans être tronqué ?
    pub fn fits(&mut self, s: &str, size: f32, bold: bool, w: f32) -> bool {
        self.text.measure(s, size * self.scale, bold) <= w * self.scale
    }

    /// Plus grande taille de `sizes` (décroissantes) à laquelle `s` tient
    /// dans `w` pt ; la dernière si aucune ne convient (le texte sera tronqué).
    pub fn fitting_size(&mut self, s: &str, sizes: &[f32], bold: bool, w: f32) -> f32 {
        sizes
            .iter()
            .copied()
            .find(|size| self.fits(s, *size, bold, w))
            .or(sizes.last().copied())
            .unwrap_or(7.0)
    }

    /// Jauge horizontale : piste sombre, remplissage proportionnel à `fraction`.
    pub fn bar(&mut self, x: f32, y: f32, w: f32, h: f32, fraction: f32, c: Rgba) {
        let f = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.rect(x, y, w, h, color::TRACK);
        let (x0, x1) = (self.px(x), self.px(x + w));
        let mut fill = ((x1 - x0) * f).round();
        // Une valeur non nulle se voit toujours.
        if f > 0.0 {
            fill = fill.max(self.hairline());
        }
        let (y0, y1) = (self.px(y), self.px(y + h));
        self.rect_px(x0, y0, fill, y1 - y0, c);
    }

    /// Jauge verticale (remplissage depuis le bas).
    pub fn vbar(&mut self, x: f32, y: f32, w: f32, h: f32, fraction: f32, c: Rgba) {
        let f = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.rect(x, y, w, h, color::TRACK);
        let (y0, y1) = (self.px(y), self.px(y + h));
        let mut fill = ((y1 - y0) * f).round();
        if f > 0.0 {
            fill = fill.max(self.hairline());
        }
        let (x0, x1) = (self.px(x), self.px(x + w));
        self.rect_px(x0, y1 - fill, x1 - x0, fill, c);
    }

    /// Graphe d'historique en colonnes de 1 pt, la valeur la plus récente à
    /// droite. `values` : de la plus ancienne à la plus récente, dans 0..=1.
    pub fn graph(
        &mut self,
        area: Area,
        values: impl DoubleEndedIterator<Item = f32>,
        c: Rgba,
        background: bool,
    ) {
        let Area { x, y, w, h } = area;
        if background {
            self.rect(x, y, w, h, color::TRACK);
        }
        let (y0, y1) = (self.px(y), self.px(y + h));
        let columns = w.floor() as usize;
        for (i, v) in values.rev().take(columns).enumerate() {
            let v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if v <= 0.0 {
                continue;
            }
            let right = x + w - i as f32;
            let (cx0, cx1) = (self.px(right - 1.0), self.px(right));
            let height = ((y1 - y0) * v).round().max(self.hairline());
            self.rect_px(cx0, y1 - height, cx1 - cx0, height, c);
        }
    }

    /// Segment anticrénelé d'épaisseur `width` pt (aiguilles, graduations).
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgba) {
        let s = self.scale;
        let mut pb = PathBuilder::new();
        pb.move_to(x0 * s, y0 * s);
        pb.line_to(x1 * s, y1 * s);
        let Some(path) = pb.finish() else {
            return;
        };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(c.skia());
        let stroke = Stroke {
            width: (width * s).max(1.0),
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        self.canvas
            .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    /// Polygone plein anticrénelé (flèches, éclair de charge…).
    pub fn polygon(&mut self, points: &[(f32, f32)], c: Rgba) {
        let s = self.scale;
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let mut pb = PathBuilder::new();
        pb.move_to(first.0 * s, first.1 * s);
        for p in rest {
            pb.line_to(p.0 * s, p.1 * s);
        }
        pb.close();
        let Some(path) = pb.finish() else {
            return;
        };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(c.skia());
        self.canvas.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    /// Disque plein anticrénelé.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: Rgba) {
        let s = self.scale;
        let Some(path) = PathBuilder::from_circle(cx * s, cy * s, (r * s).max(0.5)) else {
            return;
        };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(c.skia());
        self.canvas.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }

    fn painter_test(scale: f64, f: impl FnOnce(&mut Painter)) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        let mut pixmap = Pixmap::new(px, px).unwrap();
        let mut text = TextRenderer::new();
        f(&mut Painter::new(&mut pixmap, scale, &mut text));
        pixmap
    }

    #[test]
    fn history_is_bounded_and_ordered() {
        let mut h = History::new(3);
        for v in [0.1, 0.2, f32::NAN, 0.4] {
            h.push(v);
        }
        assert_eq!(h.len(), 3);
        assert_eq!(h.iter().collect::<Vec<_>>(), vec![0.2, 0.0, 0.4]);
        assert_eq!(h.max(), 0.4);
    }

    #[test]
    fn bar_fill_is_proportional_at_every_scale() {
        for scale in [1.0, 1.5, 2.0] {
            let p = painter_test(scale, |g| g.bar(8.0, 20.0, 40.0, 4.0, 0.5, color::GREEN));
            let s = scale as f32;
            let y = (22.0 * s) as u32;
            // La moitié gauche est remplie, la moitié droite ne l'est pas.
            assert_eq!(
                rgb(&p, (18.0 * s) as u32, y),
                (120, 230, 140),
                "scale {scale}"
            );
            assert_eq!(rgb(&p, (38.0 * s) as u32, y), (46, 54, 64), "scale {scale}");
        }
    }

    #[test]
    fn tiny_values_stay_visible() {
        let p = painter_test(1.0, |g| g.bar(8.0, 20.0, 40.0, 4.0, 0.001, color::RED));
        assert_eq!(rgb(&p, 8, 21), (255, 110, 100));
        let p = painter_test(1.0, |g| g.bar(8.0, 20.0, 40.0, 4.0, 0.0, color::RED));
        assert_eq!(rgb(&p, 8, 21), (46, 54, 64));
    }

    #[test]
    fn graph_puts_the_newest_value_on_the_right() {
        let area = Area {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 20.0,
        };
        let p = painter_test(2.0, |g| {
            g.graph(area, [1.0, 0.0, 0.5].into_iter(), color::INK, true)
        });
        // Dernière colonne (29..30 pt) : 0,5 → moitié basse seulement.
        assert_eq!(rgb(&p, 59, 58), (130, 220, 255));
        assert_eq!(rgb(&p, 59, 22), (46, 54, 64));
        // Avant-dernière (28..29 pt) : 0 → vide. Antépénultième : 1 → pleine.
        assert_eq!(rgb(&p, 57, 58), (46, 54, 64));
        assert_eq!(rgb(&p, 55, 22), (130, 220, 255));
    }

    #[test]
    fn screen_bezel_and_inner_area() {
        let p = painter_test(2.0, |g| {
            let inner = g.screen();
            assert!(inner.x >= SCREEN.x && inner.x + inner.w <= SCREEN.x + SCREEN.w);
        });
        assert_eq!(rgb(&p, 64, 64), (24, 28, 34));
        assert_eq!(rgb(&p, 8, 60), (60, 60, 60));
        assert_eq!(rgb(&p, 119, 60), (235, 235, 235));
        // Hors de l'écran : transparent, la tuile du dock reste visible.
        assert_eq!(p.pixel(2, 2).unwrap().alpha(), 0);
    }

    #[test]
    fn level_colors() {
        assert_eq!(level_color(0.2), color::GREEN);
        assert_eq!(level_color(0.75), color::AMBER);
        assert_eq!(level_color(0.95), color::RED);
    }
}
