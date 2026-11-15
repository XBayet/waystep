// SPDX-License-Identifier: GPL-3.0-or-later
//! Dessin des éléments propres à Waystep : barres de titre, barres de
//! redimensionnement, tuiles du dock et icônes.
//!
//! Tout est dessiné en pixels physiques à partir de tailles logiques et d'un
//! facteur d'échelle (`scale`), entier ou fractionnaire : rien n'est agrandi
//! après coup, d'où un rendu net en 4K.
//!
//! Ce crate ne dépend pas de Smithay : il produit des [`Pixmap`] RGBA
//! prémultipliés que le compositeur téléverse en textures.
//!
//! # Rôle dans l'ensemble
//!
//! Ce fichier est la racine du crate (la « bibliothèque » `waystep_render`).
//! Il déclare les sous-modules et choisit ce qui est visible de l'extérieur.
//! Le compositeur et l'exemple `preview` n'importent que ce qui est ré-exporté
//! ici ; ils n'ont pas à connaître le découpage interne en fichiers.
//!
//! - `theme` : couleurs et dimensions des thèmes intégrés, choisis par leur
//!   nom dans la configuration ;
//! - `text` : mise en forme et rendu du texte ;
//! - `draw` : barres de titre, barres de redimensionnement, tuiles, Clip ;
//! - `menu` : menus (racine, sous-menus, flèches de défilement) ;
//! - `panel` : bulles d'aide (balloons) et panneau de bascule de fenêtres ;
//! - `icon` : recherche et rastérisation des icônes de thème.
//!
//! # Notions Rust rencontrées ici
//!
//! - **Modules et visibilité** : `mod x;` inclut le fichier `x.rs` comme
//!   sous-module privé ; `pub mod x;` le rend accessible de l'extérieur.
//!   Par défaut, tout est privé en Rust : il faut `pub` pour exposer.
//! - **Ré-export** (`pub use`) : rend un élément d'un sous-module accessible
//!   directement à la racine, par exemple `waystep_render::titlebar` au lieu
//!   de `waystep_render::draw::titlebar`. Cela fixe l'API publique
//!   indépendamment de l'organisation des fichiers.
//! - **Attributs** (`#[derive(...)]`) : instructions données au compilateur.
//!   `derive` génère automatiquement des implémentations de traits
//!   (copie, comparaison, affichage de débogage).

// On ré-exporte tiny-skia (via resvg, qui l'embarque déjà) pour que les
// utilisateurs du crate manipulent exactement la même version de `Pixmap`,
// `Color`, etc., sans devoir ajouter eux-mêmes la dépendance.
pub use resvg::tiny_skia;

// Déclaration des sous-modules. `icon` et `theme` sont publics car leurs
// fonctions et types annexes sont utilisés tels quels par le compositeur ;
// les autres restent privés et n'exposent que ce qui est ré-exporté plus bas.
mod draw;
pub mod icon;
mod menu;
mod panel;
mod text;
pub mod theme;

// API publique du crate : fonctions de dessin et types de description
// (« vues ») que le compositeur remplit avant de demander un rendu.
pub use draw::{
    clip_part, dim, resizebar, running_mark, tile, titlebar, ClipPart, TileContent, TitlebarState,
};
pub use menu::{menu, menu_size, MenuEntryView, MenuView, ScrollArrow};
pub use panel::{
    balloon, balloon_width, switch_panel, switch_panel_capacity, switch_panel_size, BALLOON_HEIGHT,
};
pub use text::{Align, TextRenderer};
pub use theme::Theme;
pub use tiny_skia::Pixmap;

/// Rectangle en unités logiques, relatif à l'élément qui le contient.
///
/// Sert surtout au test de position du pointeur (quel bouton de la barre de
/// titre est survolé, par exemple). Les coordonnées sont en `f64` car les
/// positions du pointeur Wayland sont fractionnaires.
///
/// `#[derive(Clone, Copy)]` rend le type copiable par simple recopie de bits :
/// on peut le passer par valeur sans se soucier de la possession, comme un
/// entier. `PartialEq` permet de le comparer avec `==`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

// Un bloc `impl Type { ... }` regroupe les fonctions (méthodes) associées à
// un type. `Self` y désigne le type lui-même.
impl Rect {
    /// Construit un rectangle. `const fn` permet de l'appeler à la
    /// compilation, par exemple pour définir une constante.
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }

    /// Indique si le point (`x`, `y`) est dans le rectangle. Le bord gauche
    /// et le bord haut sont inclus, le bord droit et le bord bas exclus, pour
    /// que deux rectangles adjacents ne revendiquent jamais le même point.
    ///
    /// `&self` signifie que la méthode emprunte le rectangle en lecture
    /// seule : l'appelant le conserve et peut continuer à s'en servir.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Taille en pixels physiques d'une longueur logique au scale donné.
///
/// L'arrondi évite les décalages d'un pixel aux échelles fractionnaires
/// (1,5×, par exemple). Le minimum de 1 garantit qu'un élément très fin
/// (une bordure) reste visible et qu'on ne crée jamais de `Pixmap` de largeur
/// nulle, ce que tiny-skia refuse.
pub fn to_physical(logical: f64, scale: f64) -> u32 {
    (logical * scale).round().max(1.0) as u32
}
