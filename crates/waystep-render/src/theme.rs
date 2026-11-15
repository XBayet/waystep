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
    /// Tuile d'en-tête du dock : icônes (freedesktop) du logo de la
    /// distribution, essayées dans l'ordre ; aucune trouvée → logo de Waystep.
    /// Les logos ne sont pas fournis : ce sont ceux installés sur le système.
    pub logo_icons: &'static [&'static str],
    /// `ID` de `/etc/os-release` de la distribution du thème : sur elle, le
    /// `LOGO=` d'os-release et `distributor-logo` servent aussi.
    pub distro_id: Option<&'static str>,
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
            logo_icons: &[],
            distro_id: None,
        }
    }
}

impl Theme {
    /// Noms des thèmes intégrés (ceux de `waystep_config::THEMES`).
    pub const NAMES: [&'static str; 8] = [
        "next",
        "brushed-metal",
        "fedora",
        "debian",
        "ubuntu",
        "mint",
        "manjaro",
        "arch",
    ];

    /// Thèmes intégrés, d'après leur nom dans la configuration.
    pub fn built_in(name: &str) -> Option<Self> {
        match name {
            "next" => Some(Theme::default()),
            "brushed-metal" => Some(Theme::brushed_metal()),
            "fedora" => Some(Theme::fedora()),
            "debian" => Some(Theme::debian()),
            "ubuntu" => Some(Theme::ubuntu()),
            "mint" => Some(Theme::mint()),
            "manjaro" => Some(Theme::manjaro()),
            "arch" => Some(Theme::arch()),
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

// Thèmes des distributions : couleurs inspirées de leurs sites et chartes
// (voir chaque thème) ; le reste reprend la disposition NeXT.

impl Theme {
    /// Fedora : bleu Fedora #51A2DA (charte, « New Fedora Blue »), bleu
    /// soutenu #0B57A4 pour la barre active.
    pub fn fedora() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x0B, 0x57, 0xA4),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0xC9, 0xD6, 0xE3),
            title_unfocused_text: Rgba::rgb(0x07, 0x2C, 0x61),
            widget: Rgba::rgb(0xD4, 0xDA, 0xE1),
            widget_light: Rgba::rgb(0xF5, 0xF8, 0xFB),
            widget_dark: Rgba::rgb(0x6A, 0x7A, 0x8C),
            widget_black: Rgba::rgb(0x07, 0x2C, 0x61),
            glyph: Rgba::rgb(0x07, 0x2C, 0x61),
            tile_top: Rgba::rgb(0xE4, 0xEE, 0xF7),
            tile_bottom: Rgba::rgb(0x51, 0xA2, 0xDA),
            menu_highlight: Rgba::rgb(0x51, 0xA2, 0xDA),
            menu_highlight_text: Rgba::rgb(0x07, 0x2C, 0x61),
            logo_icons: &["fedora-logo-icon", "fedora-logo-sprite", "fedora-logo"],
            distro_id: Some("fedora"),
            ..Theme::default()
        }
    }

    /// Debian : rouge Debian #CE0056 (PANTONE Strong Red C, page des logos
    /// de debian.org) sur gris clair.
    pub fn debian() -> Self {
        Theme {
            title_focused: Rgba::rgb(0xCE, 0x00, 0x56),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0xD8, 0xD8, 0xD8),
            title_unfocused_text: Rgba::rgb(0x33, 0x33, 0x33),
            widget: Rgba::rgb(0xDD, 0xDD, 0xDD),
            widget_light: Rgba::rgb(255, 255, 255),
            widget_dark: Rgba::rgb(0x80, 0x80, 0x80),
            widget_black: Rgba::rgb(0x22, 0x22, 0x22),
            glyph: Rgba::rgb(0x22, 0x22, 0x22),
            tile_top: Rgba::rgb(0xF4, 0xF4, 0xF4),
            tile_bottom: Rgba::rgb(0xB8, 0xB8, 0xB8),
            menu_highlight: Rgba::rgb(0xCE, 0x00, 0x56),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            logo_icons: &["debian-logo", "emblem-debian", "debian-swirl"],
            distro_id: Some("debian"),
            ..Theme::default()
        }
    }

    /// Ubuntu : orange #E95420, aubergines #2C001E / #5E2750 / #77216F,
    /// gris chaud #AEA79F, gris froid #333333 (design.ubuntu.com).
    pub fn ubuntu() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x5E, 0x27, 0x50),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0xAE, 0xA7, 0x9F),
            title_unfocused_text: Rgba::rgb(0x33, 0x33, 0x33),
            widget: Rgba::rgb(0xCF, 0xCA, 0xC5),
            widget_light: Rgba::rgb(0xF7, 0xF6, 0xF5),
            widget_dark: Rgba::rgb(0x7A, 0x74, 0x6E),
            widget_black: Rgba::rgb(0x2C, 0x00, 0x1E),
            glyph: Rgba::rgb(0x2C, 0x00, 0x1E),
            tile_top: Rgba::rgb(0xEE, 0xEB, 0xE8),
            tile_bottom: Rgba::rgb(0xAE, 0xA7, 0x9F),
            menu_highlight: Rgba::rgb(0xE9, 0x54, 0x20),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            logo_icons: &["ubuntu-logo-icon", "ubuntu-logo", "distributor-logo-ubuntu"],
            distro_id: Some("ubuntu"),
            ..Theme::default()
        }
    }

    /// Linux Mint : vert Mint #86BE43 et gris de son site.
    pub fn mint() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x86, 0xBE, 0x43),
            title_focused_text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            title_unfocused: Rgba::rgb(0xD6, 0xD6, 0xD6),
            title_unfocused_text: Rgba::rgb(0x40, 0x40, 0x40),
            widget: Rgba::rgb(0xD9, 0xD9, 0xD9),
            widget_light: Rgba::rgb(0xF8, 0xF8, 0xF8),
            widget_dark: Rgba::rgb(0x76, 0x76, 0x76),
            widget_black: Rgba::rgb(0x2F, 0x2F, 0x2F),
            glyph: Rgba::rgb(0x2F, 0x2F, 0x2F),
            tile_top: Rgba::rgb(0xEC, 0xF4, 0xE2),
            tile_bottom: Rgba::rgb(0x9A, 0xA8, 0x8C),
            menu_highlight: Rgba::rgb(0x86, 0xBE, 0x43),
            menu_highlight_text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            logo_icons: &["linuxmint-logo", "linuxmint-logo-ring", "mintinstall"],
            distro_id: Some("linuxmint"),
            ..Theme::default()
        }
    }

    /// Manjaro : vert #34BE5B sur le gris très sombre #1A1A1A de son site.
    pub fn manjaro() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x1A, 0x1A, 0x1A),
            title_focused_text: Rgba::rgb(0x34, 0xBE, 0x5B),
            title_unfocused: Rgba::rgb(0xB4, 0xB8, 0xB5),
            title_unfocused_text: Rgba::rgb(0x2A, 0x2A, 0x2A),
            widget: Rgba::rgb(0xC6, 0xCA, 0xC7),
            widget_light: Rgba::rgb(0xEE, 0xF2, 0xEF),
            widget_dark: Rgba::rgb(0x5E, 0x63, 0x60),
            widget_black: Rgba::rgb(0x1A, 0x1A, 0x1A),
            glyph: Rgba::rgb(0x1A, 0x1A, 0x1A),
            tile_top: Rgba::rgb(0xD8, 0xEE, 0xDE),
            tile_bottom: Rgba::rgb(0x34, 0xBE, 0x5B),
            menu_highlight: Rgba::rgb(0x34, 0xBE, 0x5B),
            menu_highlight_text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            logo_icons: &["manjaro", "manjaro-logo", "distributor-logo-manjaro"],
            distro_id: Some("manjaro"),
            ..Theme::default()
        }
    }

    /// Arch Linux : bleu Arch #1793D1 et gris #333333 de son site.
    pub fn arch() -> Self {
        Theme {
            title_focused: Rgba::rgb(0x17, 0x93, 0xD1),
            title_focused_text: Rgba::rgb(255, 255, 255),
            title_unfocused: Rgba::rgb(0x33, 0x33, 0x33),
            title_unfocused_text: Rgba::rgb(0xCC, 0xCC, 0xCC),
            widget: Rgba::rgb(0xCF, 0xD4, 0xD8),
            widget_light: Rgba::rgb(0xF4, 0xF6, 0xF8),
            widget_dark: Rgba::rgb(0x6B, 0x74, 0x7C),
            widget_black: Rgba::rgb(0x33, 0x33, 0x33),
            glyph: Rgba::rgb(0x33, 0x33, 0x33),
            tile_top: Rgba::rgb(0xE6, 0xEC, 0xF0),
            tile_bottom: Rgba::rgb(0x8C, 0x99, 0xA3),
            menu_highlight: Rgba::rgb(0x17, 0x93, 0xD1),
            menu_highlight_text: Rgba::rgb(255, 255, 255),
            logo_icons: &["archlinux-logo", "archlinux", "distributor-logo-archlinux"],
            distro_id: Some("arch"),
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

    /// Contraste WCAG entre deux couleurs.
    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let lum = |c: Rgba| {
            let ch = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn every_theme_is_readable() {
        for name in Theme::NAMES {
            let t = Theme::built_in(name).unwrap();
            let pairs = [
                ("titre actif", t.title_focused, t.title_focused_text),
                ("titre inactif", t.title_unfocused, t.title_unfocused_text),
                ("menu", t.widget, t.menu_text),
                (
                    "entrée en évidence",
                    t.menu_highlight,
                    t.menu_highlight_text,
                ),
                ("glyphes", t.widget, t.glyph),
                ("Clip", t.tile_top, t.glyph),
            ];
            for (what, bg, fg) in pairs {
                let c = contrast(bg, fg);
                assert!(c >= 3.0, "{name} : {what} illisible ({c:.2})");
            }
        }
    }

    #[test]
    fn brushed_metal_keeps_the_layouts() {
        let metal = Theme::brushed_metal();
        let l = metal.titlebar_layout(400.0);
        assert_eq!(l.miniaturize.w, metal.title_height);
        assert_eq!(l.close.x + l.close.w, 400.0);
    }
}
