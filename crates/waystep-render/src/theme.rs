// SPDX-License-Identifier: GPL-3.0-or-later
//! Thème : tailles (logiques) et couleurs. Valeurs par défaut inspirées du
//! thème d'origine de Window Maker : barre de titre noire quand la fenêtre a le
//! focus, grise sinon, widgets gris en relief.

use crate::Rect;

/// Couleur RVBA non prémultipliée.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Rgba(r, g, b, 255)
    }

    pub fn skia(self) -> resvg::tiny_skia::Color {
        resvg::tiny_skia::Color::from_rgba8(self.0, self.1, self.2, self.3)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Hauteur de la barre de titre (pt).
    pub title_height: f64,
    /// Hauteur de la barre de redimensionnement (pt).
    pub resizebar_height: f64,
    /// Largeur des poignées d'angle de la barre de redimensionnement (pt).
    pub resize_handle_width: f64,
    /// Taille du texte de titre (pt).
    pub title_font_size: f64,
    /// Taille d'une tuile du dock (pt).
    pub tile_size: f64,

    pub title_focused: Rgba,
    pub title_focused_text: Rgba,
    pub title_unfocused: Rgba,
    pub title_unfocused_text: Rgba,
    /// Fond des widgets en relief (boutons, barre de redimensionnement).
    pub widget: Rgba,
    pub widget_light: Rgba,
    pub widget_dark: Rgba,
    pub widget_black: Rgba,
    pub glyph: Rgba,
    /// Dégradé vertical des tuiles du dock (haut, bas).
    pub tile_top: Rgba,
    pub tile_bottom: Rgba,
    /// Hauteur d'une entrée de menu (pt).
    pub menu_item_height: f64,
    pub menu_font_size: f64,
    pub menu_text: Rgba,
    /// Entrée sous le pointeur.
    pub menu_highlight: Rgba,
    pub menu_highlight_text: Rgba,
    /// Entrée inactive (sous-menu vide…).
    pub menu_disabled_text: Rgba,
    /// Texture « métal brossé » sur les barres et les tuiles.
    pub brushed: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            title_height: 22.0,
            resizebar_height: 8.0,
            resize_handle_width: 28.0,
            title_font_size: 12.0,
            tile_size: 64.0,

            title_focused: Rgba::rgb(0, 0, 0),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(170, 170, 170),
            title_unfocused_text: Rgba::rgb(0, 0, 0),
            widget: Rgba::rgb(174, 170, 174),
            widget_light: Rgba::rgb(255, 255, 255),
            widget_dark: Rgba::rgb(85, 85, 85),
            widget_black: Rgba::rgb(0, 0, 0),
            glyph: Rgba::rgb(0, 0, 0),
            tile_top: Rgba::rgb(200, 200, 200),
            tile_bottom: Rgba::rgb(110, 110, 110),
            menu_item_height: 20.0,
            menu_font_size: 12.0,
            menu_text: Rgba::rgb(0, 0, 0),
            menu_highlight: Rgba::rgb(255, 255, 255),
            menu_highlight_text: Rgba::rgb(0, 0, 0),
            menu_disabled_text: Rgba::rgb(110, 110, 110),
            brushed: false,
        }
    }
}

impl Theme {
    /// Thèmes intégrés, d'après leur nom dans la configuration.
    pub fn built_in(name: &str) -> Option<Self> {
        match name {
            "next" => Some(Theme::default()),
            "brushed-metal" => Some(Theme::brushed_metal()),
            _ => None,
        }
    }

    /// Métal brossé, d'après le thème éponyme d'Enlightenment DR16 : acier
    /// gris, barre de titre focalisée plus sombre, texture brossée horizontale.
    pub fn brushed_metal() -> Self {
        Theme {
            title_focused: Rgba::rgb(72, 76, 86),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(146, 148, 154),
            title_unfocused_text: Rgba::rgb(24, 24, 28),
            widget: Rgba::rgb(152, 154, 160),
            widget_light: Rgba::rgb(216, 218, 222),
            widget_dark: Rgba::rgb(80, 82, 90),
            widget_black: Rgba::rgb(24, 24, 28),
            glyph: Rgba::rgb(24, 24, 28),
            tile_top: Rgba::rgb(180, 182, 188),
            tile_bottom: Rgba::rgb(112, 114, 122),
            menu_highlight: Rgba::rgb(96, 104, 128),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            brushed: true,
            ..Theme::default()
        }
    }
}

/// Zones cliquables d'une barre de titre, en pt, relatives à son coin haut gauche.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TitlebarLayout {
    pub miniaturize: Rect,
    pub close: Rect,
    pub title: Rect,
}

/// Zones d'une barre de redimensionnement : poignée gauche, centre, poignée droite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResizebarLayout {
    pub left: Rect,
    pub middle: Rect,
    pub right: Rect,
}

impl Theme {
    pub fn titlebar_layout(&self, width: f64) -> TitlebarLayout {
        let h = self.title_height;
        let b = h; // boutons carrés
        TitlebarLayout {
            miniaturize: Rect::new(0.0, 0.0, b, h),
            close: Rect::new((width - b).max(0.0), 0.0, b, h),
            title: Rect::new(b, 0.0, (width - 2.0 * b).max(0.0), h),
        }
    }

    pub fn resizebar_layout(&self, width: f64) -> ResizebarLayout {
        let h = self.resizebar_height;
        let hw = self.resize_handle_width.min(width / 3.0);
        ResizebarLayout {
            left: Rect::new(0.0, 0.0, hw, h),
            middle: Rect::new(hw, 0.0, (width - 2.0 * hw).max(0.0), h),
            right: Rect::new((width - hw).max(0.0), 0.0, hw, h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_themes() {
        assert_eq!(Theme::built_in("next"), Some(Theme::default()));
        let metal = Theme::built_in("brushed-metal").unwrap();
        assert!(metal.brushed);
        assert_eq!(metal.title_height, Theme::default().title_height);
        assert_eq!(Theme::built_in("bogus"), None);
    }

    #[test]
    fn brushed_metal_keeps_the_layouts() {
        let metal = Theme::brushed_metal();
        let l = metal.titlebar_layout(400.0);
        assert_eq!(l.miniaturize.w, metal.title_height);
        assert_eq!(l.close.x + l.close.w, 400.0);
    }
}
