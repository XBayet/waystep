// SPDX-License-Identifier: GPL-3.0-or-later
//! Dessin des barres de titre, barres de redimensionnement et tuiles.

use resvg::tiny_skia::{
    Color, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, PixmapPaint, Point,
    Rect as SkRect, Shader, SpreadMode, Stroke, Transform,
};

use crate::{
    theme::{Rgba, Theme},
    to_physical, Rect, TextRenderer,
};

/// État visuel d'une barre de titre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TitlebarState {
    pub focused: bool,
}

/// Contenu d'une tuile (dock, appicon).
#[derive(Debug, Clone)]
pub enum TileContent<'a> {
    Empty,
    /// Icône déjà rendue à la bonne taille physique.
    Icon(&'a Pixmap),
    /// Texte de repli (initiales d'une application sans icône).
    Label(&'a str),
    /// Logo de Waystep (tuile d'en-tête du dock).
    Logo,
    /// Clip : numéro et nom du bureau courant, flèches vers les bureaux
    /// voisins (suivant en haut à droite, précédent en bas à gauche).
    Clip {
        number: usize,
        name: &'a str,
    },
}

/// Partie du Clip sous le pointeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipPart {
    Next,
    Previous,
    Body,
}

/// Fraction du côté occupée par chaque flèche du Clip.
const CLIP_ARROW: f64 = 0.3;

/// Partie du Clip en (`x`, `y`), relatifs à son coin, pour un côté `size`
/// (mêmes unités).
pub fn clip_part(x: f64, y: f64, size: f64) -> ClipPart {
    let a = size * CLIP_ARROW;
    // Triangles rectangles dans les coins.
    if (size - x) + y <= a {
        ClipPart::Next
    } else if x + (size - y) <= a {
        ClipPart::Previous
    } else {
        ClipPart::Body
    }
}

pub(crate) fn new_pixmap(w: u32, h: u32) -> Pixmap {
    // Les tailles viennent en partie des clients (largeur d'une fenêtre) :
    // bornées pour qu'un client ne puisse ni faire paniquer tiny-skia ni
    // réclamer des gigaoctets (16384 : taille de texture usuelle maximale).
    const MAX: u32 = 16384;
    Pixmap::new(w.clamp(1, MAX), h.clamp(1, MAX)).expect("taille de pixmap valide")
}

/// Épaisseur d'un trait de 1 pt en pixels physiques.
pub(crate) fn line(scale: f64) -> f32 {
    (scale.round().max(1.0)) as f32
}

pub(crate) fn fill(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
    if let Some(r) = SkRect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// Relief « à la NeXT » : clair en haut et à gauche, sombre puis noir en bas et à droite.
pub(crate) fn bevel(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, t: f32, theme: &Theme) {
    fill(p, x, y, w, t, theme.widget_light);
    fill(p, x, y, t, h, theme.widget_light);
    fill(p, x, y + h - t, w, t, theme.widget_black);
    fill(p, x + w - t, y, t, h, theme.widget_black);
    fill(p, x + t, y + h - 2.0 * t, w - 2.0 * t, t, theme.widget_dark);
    fill(p, x + w - 2.0 * t, y + t, t, h - 2.0 * t, theme.widget_dark);
}

/// Texture « métal brossé » : lignes horizontales d'un pixel, claires ou
/// sombres, d'intensité pseudo-aléatoire mais déterministe (une même barre
/// ne scintille pas d'une trame à l'autre).
pub(crate) fn brush(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    let (x0, y0) = (x.round() as i32, y.round() as i32);
    let (x1, y1) = ((x + w).round() as i32, (y + h).round() as i32);
    let mut seed: u32 = 0x9e37_79b9;
    for row in y0..y1.max(y0) {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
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

/// Bouton carré en relief, coordonnées physiques.
fn button(p: &mut Pixmap, x: f32, y: f32, s: f32, t: f32, theme: &Theme) {
    fill(p, x, y, s, s, theme.widget);
    bevel(p, x, y, s, s, t, theme);
}

fn px_rect(r: Rect, scale: f64) -> (f32, f32, f32, f32) {
    (
        (r.x * scale).round() as f32,
        (r.y * scale).round() as f32,
        (r.w * scale).round() as f32,
        (r.h * scale).round() as f32,
    )
}

/// Barre de titre d'une fenêtre de largeur logique `width`.
pub fn titlebar(
    theme: &Theme,
    text: &mut TextRenderer,
    width: f64,
    scale: f64,
    title: &str,
    state: TitlebarState,
) -> Pixmap {
    let w = to_physical(width, scale);
    let h = to_physical(theme.title_height, scale);
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    let layout = theme.titlebar_layout(width);

    let (bg, fg) = if state.focused {
        (theme.title_focused, theme.title_focused_text)
    } else {
        (theme.title_unfocused, theme.title_unfocused_text)
    };
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, bg);
    // Liseré noir autour de la barre.
    fill(&mut p, 0.0, 0.0, w as f32, t, theme.widget_black);
    fill(&mut p, 0.0, h as f32 - t, w as f32, t, theme.widget_black);

    // Bouton miniaturiser : un petit rectangle évidé.
    let (mx, my, ms, _) = px_rect(layout.miniaturize, scale);
    button(&mut p, mx, my, ms, t, theme);
    let g = ms * 0.3;
    let gw = ms - 2.0 * g;
    fill(&mut p, mx + g, my + g, gw, t, theme.glyph);
    fill(&mut p, mx + g, my + ms - g - t, gw, t, theme.glyph);
    fill(&mut p, mx + g, my + g, t, gw, theme.glyph);
    fill(&mut p, mx + ms - g - t, my + g, t, gw, theme.glyph);

    // Bouton fermer : une croix.
    let (cx, cy, cs, _) = px_rect(layout.close, scale);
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
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, w as f32, h as f32);
    }

    // Titre centré entre les boutons.
    let (tx, _, tw, _) = px_rect(layout.title, scale);
    let pad = (6.0 * scale) as f32;
    text.draw_centered(
        &mut p,
        title,
        (theme.title_font_size * scale) as f32,
        true,
        fg,
        tx + pad,
        (tw - 2.0 * pad).max(0.0),
        h as f32 / 2.0,
    );
    p
}

/// Barre de redimensionnement sous une fenêtre de largeur logique `width`.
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

    // Rainures séparant les poignées d'angle.
    let layout = theme.resizebar_layout(width);
    for x in [layout.middle.x, layout.right.x] {
        let xp = (x * scale).round() as f32;
        fill(&mut p, xp - t, t, t, h as f32 - 2.0 * t, theme.widget_dark);
        fill(&mut p, xp, t, t, h as f32 - 2.0 * t, theme.widget_light);
    }
    p
}

/// Tuile carrée du dock (taille logique `theme.tile_size`).
pub fn tile(theme: &Theme, text: &mut TextRenderer, scale: f64, content: TileContent) -> Pixmap {
    let s = to_physical(theme.tile_size, scale);
    let mut p = new_pixmap(s, s);
    let t = line(scale);
    let sf = s as f32;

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
    bevel(&mut p, 0.0, 0.0, sf, sf, t, theme);
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, sf, sf);
    }

    match content {
        TileContent::Empty => {}
        TileContent::Icon(icon) => {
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
            let a = sf * CLIP_ARROW as f32 - t;
            for (x0, y0, dx, dy) in [(sf - t, t, -a, a), (t, sf - t, a, -a)] {
                let mut pb = PathBuilder::new();
                pb.move_to(x0, y0);
                pb.line_to(x0 + dx, y0);
                pb.line_to(x0, y0 + dy);
                pb.close();
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(Rgba::rgb(30, 30, 34).skia());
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

/// Logo original : trois marches montantes en relief, dans un carré de côté `s`.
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
    // Sol.
    fill(
        p,
        unit * 1.0,
        base,
        unit * 6.0,
        t * 2.0,
        Rgba::rgb(30, 30, 34),
    );
}

/// Voile sur une tuile : application cachée (Window Maker l'affiche estompée).
pub fn dim(p: &mut Pixmap) {
    let (w, h) = (p.width() as f32, p.height() as f32);
    fill(p, 0.0, 0.0, w, h, Rgba(60, 60, 60, 130));
}

/// Témoin « application lancée » : un point en bas à gauche de la tuile.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }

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
        assert_eq!(pixel(&p, 60, 4), (30, 30, 34));
        assert_eq!(pixel(&p, 4, 60), (30, 30, 34));
    }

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
            TitlebarState { focused: true },
        );
        // Milieu de la zone de titre, sans texte : fond noir.
        assert_eq!(pixel(&p, 400, 22), (0, 0, 0));
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            2.0,
            "",
            TitlebarState { focused: false },
        );
        assert_eq!(pixel(&p, 400, 22), (170, 170, 170));
    }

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
            TitlebarState { focused: true },
        );
        let row = 11;
        let lit = (100..300).filter(|&x| pixel(&p, x, row).0 > 128).count();
        assert!(lit > 0, "aucun pixel de texte au milieu de la barre");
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
