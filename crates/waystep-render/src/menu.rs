// SPDX-License-Identifier: GPL-3.0-or-later
//! Menus à la Window Maker : barre de titre noire, entrées grises en relief,
//! flèche pour les sous-menus, entrée survolée en blanc.

use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::{
    draw::{bevel, fill, line, new_pixmap},
    text::Align,
    theme::Theme,
    to_physical, TextRenderer,
};

/// Une entrée telle qu'affichée.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MenuEntryView {
    pub label: String,
    /// Ouvre un sous-menu (flèche à droite).
    pub submenu: bool,
    /// Grisée et inactive.
    pub disabled: bool,
    /// Rangée de défilement (flèche vers le haut ou vers le bas) au lieu
    /// d'une entrée, quand le menu dépasse l'écran.
    pub scroll: Option<ScrollArrow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScrollArrow {
    Up,
    Down,
}

impl MenuEntryView {
    pub fn arrow(arrow: ScrollArrow) -> Self {
        MenuEntryView {
            label: String::new(),
            submenu: false,
            disabled: false,
            scroll: Some(arrow),
        }
    }
}

/// Un menu tel qu'affiché.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MenuView {
    pub title: String,
    pub entries: Vec<MenuEntryView>,
    pub highlighted: Option<usize>,
}

const PAD: f64 = 8.0;
const ARROW_SPACE: f64 = 18.0;
const MIN_WIDTH: f64 = 120.0;
const MAX_WIDTH: f64 = 420.0;

/// Taille logique (largeur, hauteur) d'un menu.
pub fn menu_size(theme: &Theme, text: &mut TextRenderer, view: &MenuView) -> (f64, f64) {
    let title_w = text.measure(&view.title, theme.title_font_size as f32, true) as f64 + 2.0 * PAD;
    let entries_w = view
        .entries
        .iter()
        .map(|e| {
            text.measure(&e.label, theme.menu_font_size as f32, false) as f64
                + 2.0 * PAD
                + ARROW_SPACE
        })
        .fold(0.0, f64::max);
    let w = title_w.max(entries_w).clamp(MIN_WIDTH, MAX_WIDTH).ceil();
    let h = theme.title_height + view.entries.len() as f64 * theme.menu_item_height;
    (w, h)
}

/// Dessine un menu de largeur logique `width` (voir [`menu_size`]).
pub fn menu(
    theme: &Theme,
    text: &mut TextRenderer,
    scale: f64,
    width: f64,
    view: &MenuView,
) -> Pixmap {
    let th = theme.title_height;
    let ih = theme.menu_item_height;
    let height = th + view.entries.len() as f64 * ih;
    let (w, h) = (to_physical(width, scale), to_physical(height, scale));
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    let px = |v: f64| (v * scale).round() as f32;

    // Barre de titre.
    fill(&mut p, 0.0, 0.0, w as f32, px(th), theme.title_focused);
    text.draw_aligned(
        &mut p,
        &view.title,
        (theme.title_font_size * scale) as f32,
        true,
        theme.title_focused_text,
        px(PAD),
        (w as f32 - 2.0 * px(PAD)).max(0.0),
        px(th) / 2.0,
        Align::Left,
    );

    for (i, entry) in view.entries.iter().enumerate() {
        let y = px(th + i as f64 * ih);
        let y_next = px(th + (i + 1) as f64 * ih);
        let ih_px = y_next - y;
        let highlighted = view.highlighted == Some(i) && !entry.disabled;
        let (bg, fg) = if highlighted {
            (theme.menu_highlight, theme.menu_highlight_text)
        } else if entry.disabled {
            (theme.widget, theme.menu_disabled_text)
        } else {
            (theme.widget, theme.menu_text)
        };
        fill(&mut p, 0.0, y, w as f32, ih_px, bg);
        bevel(&mut p, 0.0, y, w as f32, ih_px, t, theme);
        if let Some(arrow) = entry.scroll {
            // Triangle centré, pointe vers le haut ou le bas.
            let s = px(ih * 0.4);
            let (cx, cy) = (w as f32 / 2.0, y + ih_px / 2.0);
            let dir = if arrow == ScrollArrow::Up { -1.0 } else { 1.0 };
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s, cy - dir * s * 0.5);
            pb.line_to(cx + s, cy - dir * s * 0.5);
            pb.line_to(cx, cy + dir * s * 0.5);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(fg.skia());
                paint.anti_alias = true;
                p.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            continue;
        }
        let arrow_w = if entry.submenu { px(ARROW_SPACE) } else { 0.0 };
        text.draw_aligned(
            &mut p,
            &entry.label,
            (theme.menu_font_size * scale) as f32,
            false,
            fg,
            px(PAD),
            (w as f32 - 2.0 * px(PAD) - arrow_w).max(0.0),
            y + ih_px / 2.0,
            Align::Left,
        );
        if entry.submenu {
            // Triangle pointant à droite.
            let s = px(ih * 0.35);
            let cx = w as f32 - px(PAD) - s * 0.5;
            let cy = y + ih_px / 2.0;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s * 0.5, cy - s * 0.5);
            pb.line_to(cx + s * 0.5, cy);
            pb.line_to(cx - s * 0.5, cy + s * 0.5);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(fg.skia());
                paint.anti_alias = true;
                p.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
    // Liseré noir autour du menu.
    let black = theme.widget_black;
    fill(&mut p, 0.0, 0.0, w as f32, t, black);
    fill(&mut p, 0.0, h as f32 - t, w as f32, t, black);
    fill(&mut p, 0.0, 0.0, t, h as f32, black);
    fill(&mut p, w as f32 - t, 0.0, t, h as f32, black);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(n: usize, highlighted: Option<usize>) -> MenuView {
        MenuView {
            title: "Waystep".into(),
            entries: (0..n)
                .map(|i| MenuEntryView {
                    label: format!("Entrée {i}"),
                    submenu: i == 0,
                    disabled: false,
                    scroll: None,
                })
                .collect(),
            highlighted,
        }
    }

    #[test]
    fn size_and_highlight() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let v = view(3, Some(1));
        let (w, h) = menu_size(&theme, &mut text, &v);
        assert!((MIN_WIDTH..=MAX_WIDTH).contains(&w));
        assert_eq!(h, theme.title_height + 3.0 * theme.menu_item_height);
        let p = menu(&theme, &mut text, 2.0, w, &v);
        assert_eq!(p.height(), (h * 2.0) as u32);
        // Milieu de la 2e entrée (survolée) : blanc ; 3e : gris des widgets.
        let at = |y: f64| {
            let c = p
                .pixel(((w - 20.0) * 2.0) as u32, (y * 2.0) as u32)
                .unwrap();
            (c.red(), c.green(), c.blue())
        };
        let ih = theme.menu_item_height;
        let mid = |i: f64| theme.title_height + i * ih + ih / 2.0 - 3.0;
        assert_eq!(at(mid(1.0)), (255, 255, 255));
        let wd = theme.widget;
        assert_eq!(at(mid(2.0)), (wd.0, wd.1, wd.2));
        // Titre noir.
        assert_eq!(at(2.0), (0, 0, 0));

        // Rangée de défilement : flèche noire au centre.
        let mut v = view(2, None);
        v.entries.push(MenuEntryView::arrow(ScrollArrow::Down));
        let p = menu(&theme, &mut text, 1.0, w, &v);
        let y = (theme.title_height + 2.5 * theme.menu_item_height) as u32;
        let c = p.pixel((w / 2.0) as u32, y).unwrap();
        assert_eq!((c.red(), c.green(), c.blue()), (0, 0, 0));
    }
}
