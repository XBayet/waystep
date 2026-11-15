// SPDX-License-Identifier: GPL-3.0-or-later
//! Aperçu du thème : `cargo run -p waystep-render --example preview -- <dossier>`
//! écrit une planche PNG (barres de titre, barre de redimensionnement, tuiles) à 1×, 1,5× et 2×.
//!
//! # Rôle dans l'ensemble
//!
//! Un « exemple » Cargo est un petit programme placé dans `examples/`, qui
//! utilise le crate comme le ferait n'importe quel autre programme : il n'a
//! accès qu'à l'API publique ré-exportée par `lib.rs`. Celui-ci sert à
//! contrôler à l'œil le thème par défaut, sans lancer de compositeur. Il
//! écrit un fichier `theme-<échelle>x.png` par facteur d'échelle dans le
//! dossier donné (le dossier courant par défaut) et affiche le chemin de
//! chaque fichier.
//!
//! # Notions Rust rencontrées ici
//!
//! - **`fn main()`** : point d'entrée du programme.
//! - **`unwrap_or_else`** : extrait la valeur d'une `Option`, ou calcule une
//!   valeur de repli avec la fermeture fournie si elle est absente.
//! - **`unwrap()`** : extrait la valeur ou arrête le programme avec une
//!   erreur. Acceptable dans un outil de démonstration, à éviter dans le
//!   compositeur.
//! - **`format!("{out}/...")`** : les noms de variables entre accolades sont
//!   remplacés par leur valeur.

use waystep_render::{
    icon, resizebar, tile,
    tiny_skia::{Pixmap, PixmapPaint, Transform},
    titlebar, TextRenderer, Theme, TileContent, TitlebarState,
};

fn main() {
    // Dossier de sortie : premier argument de la ligne de commande
    // (l'élément 0 est le nom du programme), sinon le dossier courant.
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let theme = Theme::default();
    let mut text = TextRenderer::new();

    // Une planche par échelle, dont une fractionnaire (1,5×), pour vérifier
    // que le rendu reste net sans agrandissement après coup.
    for scale in [1.0, 1.5, 2.0] {
        // Étape 1 : éléments de fenêtre (barre de titre active, inactive,
        // barre de redimensionnement), tous à 420 pt de large.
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
        // Étape 2 : trois tuiles (logo, icône de terminal du thème d'icônes
        // installé ou initiales de repli si elle est introuvable, tuile
        // vide). `match &term` examine l'option sans la consommer.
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

        // Étape 3 : taille de la planche. Les éléments de fenêtre sont
        // empilés verticalement, les tuiles alignées sur une dernière
        // rangée ; `sum::<u32>()` précise le type du total, que le
        // compilateur ne peut pas deviner seul ici.
        let gap = (8.0 * scale) as u32;
        let width = parts[0].width() + 2 * gap;
        let height =
            parts.iter().map(|p| p.height() + gap).sum::<u32>() + tiles[0].height() + 2 * gap;
        let mut sheet = Pixmap::new(width, height).unwrap();
        sheet.fill(waystep_render::tiny_skia::Color::from_rgba8(
            80, 90, 110, 255,
        ));
        // Étape 4 : collage des éléments, puis des tuiles côte à côte.
        // `as_ref()` donne une vue en lecture seule du pixmap, le type
        // attendu par `draw_pixmap`.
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
        // Étape 5 : écriture du PNG.
        let path = format!("{out}/theme-{scale}x.png");
        sheet.save_png(&path).unwrap();
        println!("{path}");
    }
}
