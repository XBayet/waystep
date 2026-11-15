// SPDX-License-Identifier: GPL-3.0-or-later
//! Panneaux posés sur le bureau : le sélecteur de fenêtres (Alt-Tab, le
//! « switch panel » de Window Maker) et les bulles d'aide.
//!
//! # Rôle dans l'ensemble
//!
//! Comme pour les menus, la logique vit dans le compositeur (module
//! `switcher` pour Alt-Tab, `hover` pour les bulles) et ce module ne fait
//! que mesurer et dessiner. Les fonctions de taille sont séparées des
//! fonctions de dessin : le compositeur a besoin de la taille (logique) pour
//! placer le panneau ou la bulle sur la sortie avant de demander l'image.
//!
//! # Notions Rust rencontrées ici
//!
//! - **Tranches** (`&[Pixmap]`) : une vue empruntée sur une suite
//!   d'éléments contigus (tableau, vecteur ou partie de vecteur), sans copie.
//!   Le sélecteur reçoit ainsi les tuiles déjà rendues par l'appelant.
//! - **`pub const`** : constante exportée, évaluée à la compilation.
//! - **Chemin complet** (`crate::theme::Rgba`) : on peut nommer un élément
//!   par son chemin depuis la racine du crate (`crate::`) sans l'importer
//!   avec `use`.

use resvg::tiny_skia::{Pixmap, PixmapPaint, Transform};

use crate::{
    draw::{bevel, fill, line, new_pixmap},
    text::Align,
    theme::Theme,
    to_physical, TextRenderer,
};

/// Marges et espacements du sélecteur (pt).
const PAD: f64 = 12.0;
const GAP: f64 = 8.0;
const TITLE: f64 = 22.0;

/// Taille (pt) du sélecteur pour `n` tuiles.
///
/// Une rangée de tuiles espacées de `GAP`, avec une marge `PAD` tout
/// autour et une bande `TITLE` sous les tuiles pour le titre de la fenêtre
/// choisie. `n` vaut au moins 1 pour qu'un panneau vide garde une taille
/// raisonnable.
pub fn switch_panel_size(theme: &Theme, n: usize) -> (f64, f64) {
    let n = n.max(1) as f64;
    let w = 2.0 * PAD + n * theme.tile_size + (n - 1.0) * GAP;
    let h = 2.0 * PAD + theme.tile_size + TITLE;
    (w, h)
}

/// Nombre de tuiles qui tiennent dans `width` pt.
///
/// Inverse de [`switch_panel_size`] (au moins 1). Le compositeur s'en sert
/// pour n'afficher qu'une tranche des fenêtres quand elles sont trop
/// nombreuses pour la largeur de la sortie.
pub fn switch_panel_capacity(theme: &Theme, width: f64) -> usize {
    (((width - 2.0 * PAD + GAP) / (theme.tile_size + GAP)).floor() as usize).max(1)
}

/// Sélecteur de fenêtres : une rangée de tuiles (déjà rendues au scale),
/// la tuile choisie encadrée, son titre dessous.
///
/// `selected` est l'indice, dans `tiles`, de la tuile à encadrer ; un
/// indice hors de la tranche ne fait encadrer aucune tuile.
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
    // Étape 1 : fond en relief.
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, theme.widget);
    bevel(&mut p, 0.0, 0.0, w as f32, h as f32, t, theme);
    // Étape 2 : les tuiles, de gauche à droite. Le cadre de sélection est
    // peint avant la tuile, qui le recouvre ; il n'en reste qu'une bordure
    // de 4 pt autour d'elle.
    for (i, tile) in tiles.iter().enumerate() {
        let x = px(PAD + i as f64 * (theme.tile_size + GAP));
        let y = px(PAD);
        if i == selected {
            // Cadre de la sélection, aux couleurs du titre actif.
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
    // Étape 3 : titre de la fenêtre choisie, tronqué à la largeur du
    // panneau et centré dans la bande sous les tuiles.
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

/// Hauteur (pt) d'une bulle d'aide.
///
/// Fixe, contrairement à la largeur : une bulle n'a qu'une ligne de texte.
pub const BALLOON_HEIGHT: f64 = 20.0;

/// Largeur (pt) de la bulle pour `label`.
///
/// Largeur du texte mesurée à l'échelle 1, plus 8 pt de marge de chaque
/// côté (les mêmes marges que dans [`balloon`]).
pub fn balloon_width(theme: &Theme, text: &mut TextRenderer, label: &str) -> f64 {
    text.measure(label, theme.menu_font_size as f32, false) as f64 + 16.0
}

/// Bulle d'aide : texte sur fond clair, liseré sombre (les « balloons »).
///
/// Le fond jaune pâle est fixe et ne dépend pas du thème, contrairement au
/// liseré et au texte. Le liseré est obtenu en remplissant tout le pixmap
/// de noir, puis l'intérieur de jaune avec un retrait d'un trait.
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

// Test des dimensions : taille du sélecteur, capacité réciproque, taille du
// pixmap rendu à l'échelle 2 et hauteur d'une bulle.
#[cfg(test)]
mod tests {
    use super::*;

    /// `switch_panel_capacity` est bien l'inverse de `switch_panel_size`,
    /// et le pixmap rendu a la taille physique attendue (ici pour deux
    /// tuiles à l'échelle 2).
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
