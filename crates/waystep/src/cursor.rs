// SPDX-License-Identifier: GPL-3.0-or-later
//! Curseur dessiné par Waystep (backend TTY) : thème Xcursor à la taille
//! physique voulue, avec une flèche de repli si aucun thème n'est installé.
//!
//! # Place dans l'ensemble
//!
//! En mode imbriqué, c'est la session hôte qui dessine le curseur. En mode
//! TTY, personne d'autre ne le fait : quand le client sous le pointeur ne
//! fournit pas sa propre image de curseur mais un *nom* (« default »,
//! « text »…), `render.rs` demande l'image correspondante à
//! `Waystep::cursors` (un [`CursorCache`]), à la taille en pixels physiques
//! de la sortie (taille logique × scale).
//!
//! *Xcursor* est le format de thèmes de curseurs hérité de X11 (dossiers
//! `icons/<thème>/cursors`), choisi par les variables `XCURSOR_THEME` et
//! `XCURSOR_SIZE`. Un fichier contient le même curseur à plusieurs tailles.
//!
//! # Notions Rust rencontrées ici
//!
//! - `HashMap` et son API `entry(…).or_insert_with(…)` : on ne calcule la
//!   valeur (chargement du fichier) que si la clé est absente.
//! - `..Default::default()` dans une construction de structure : les champs
//!   non cités prennent leur valeur par défaut.

use std::collections::HashMap;

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::Transform,
};
use waystep_render::tiny_skia::{
    FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform as SkTransform,
};

/// Taille logique du curseur (pt), surchargeable par `XCURSOR_SIZE`.
///
/// Une valeur absente, illisible ou hors de 8 à 256 donne 24.
pub fn logical_size() -> u32 {
    std::env::var("XCURSOR_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&s: &u32| (8..=256).contains(&s))
        .unwrap_or(24)
}

/// Image de curseur prête à rendre.
#[derive(Clone)]
pub struct CursorImage {
    pub buffer: MemoryRenderBuffer,
    /// Taille en pixels physiques.
    pub size: (u32, u32),
    /// Point chaud en pixels physiques.
    pub hotspot: (u32, u32),
}

/// Images déjà chargées, par (nom, taille physique) : le fichier Xcursor
/// n'est lu qu'une fois par nom et par taille.
#[derive(Default)]
pub struct CursorCache {
    images: HashMap<(String, u32), CursorImage>,
}

impl CursorCache {
    /// Image du curseur `name` (« default », « text »…) pour une taille physique donnée.
    ///
    /// Repli en cascade : le curseur demandé dans le thème, sinon « default »
    /// du thème, sinon la flèche dessinée. Ne peut donc pas échouer. L'image
    /// est clonée (le tampon interne est partagé, la copie est légère).
    pub fn get(&mut self, name: &str, size_px: u32) -> CursorImage {
        self.images
            .entry((name.to_owned(), size_px))
            .or_insert_with(|| {
                load_xcursor(name, size_px)
                    .or_else(|| {
                        (name != "default")
                            .then(|| load_xcursor("default", size_px))
                            .flatten()
                    })
                    .unwrap_or_else(|| fallback_arrow(size_px))
            })
            .clone()
    }
}

/// Charge le curseur `name` du thème `XCURSOR_THEME` (« default » si la
/// variable est absente). `None` si le thème, le curseur ou le fichier
/// manque, ou si le fichier est illisible : chaque `?` arrête au premier
/// échec.
fn load_xcursor(name: &str, size_px: u32) -> Option<CursorImage> {
    let theme_name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
    let theme = xcursor::CursorTheme::load(&theme_name);
    let path = theme.load_icon(name)?;
    let data = std::fs::read(path).ok()?;
    let images = xcursor::parser::parse_xcursor(&data)?;
    // La plus petite image au moins aussi grande que demandé, sinon la plus grande.
    let best = images
        .iter()
        .filter(|i| i.size >= size_px)
        .min_by_key(|i| i.size)
        .or_else(|| images.iter().max_by_key(|i| i.size))?;
    Some(CursorImage {
        // pixels_rgba : octets R, G, B, A (prémultipliés) = ABGR8888 côté DRM.
        buffer: MemoryRenderBuffer::from_slice(
            &best.pixels_rgba,
            Fourcc::Abgr8888,
            (best.width as i32, best.height as i32),
            1,
            Transform::Normal,
            None,
        ),
        size: (best.width, best.height),
        hotspot: (best.xhot, best.yhot),
    })
}

/// Flèche noire bordée de blanc, dessinée à la taille voulue.
///
/// Dessin vectoriel avec tiny-skia (bibliothèque de dessin 2D en mémoire) :
/// le contour de la flèche est décrit en proportion de la taille, rempli en
/// noir puis tracé en blanc. Le point chaud est la pointe de la flèche.
fn fallback_arrow(size_px: u32) -> CursorImage {
    let s = size_px.max(8) as f32;
    let mut p = Pixmap::new(size_px.max(8), size_px.max(8)).expect("taille valide");
    let mut pb = PathBuilder::new();
    pb.move_to(0.08 * s, 0.04 * s);
    pb.line_to(0.08 * s, 0.80 * s);
    pb.line_to(0.28 * s, 0.62 * s);
    pb.line_to(0.42 * s, 0.94 * s);
    pb.line_to(0.54 * s, 0.89 * s);
    pb.line_to(0.40 * s, 0.58 * s);
    pb.line_to(0.66 * s, 0.58 * s);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color_rgba8(0, 0, 0, 255);
        p.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            SkTransform::identity(),
            None,
        );
        paint.set_color_rgba8(255, 255, 255, 255);
        let stroke = Stroke {
            width: (s / 16.0).max(1.0),
            ..Stroke::default()
        };
        p.stroke_path(&path, &paint, &stroke, SkTransform::identity(), None);
    }
    CursorImage {
        buffer: MemoryRenderBuffer::from_slice(
            p.data(),
            Fourcc::Abgr8888,
            (p.width() as i32, p.height() as i32),
            1,
            Transform::Normal,
            None,
        ),
        size: (p.width(), p.height()),
        hotspot: ((0.08 * s) as u32, (0.04 * s) as u32),
    }
}

// Test : même sans thème installé (machine de CI) et pour un nom inconnu,
// `get` rend une image valide dont le point chaud est dans l'image.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_returns_an_image() {
        let mut cache = CursorCache::default();
        for size in [24, 36, 48] {
            let img = cache.get("un-curseur-qui-n-existe-pas", size);
            assert!(img.size.0 >= 8 && img.size.1 >= 8);
            assert!(img.hotspot.0 < img.size.0 && img.hotspot.1 < img.size.1);
        }
    }
}
