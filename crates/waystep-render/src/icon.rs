// SPDX-License-Identifier: GPL-3.0-or-later
//! Chargement d'icônes : nom de thème freedesktop ou chemin de fichier,
//! SVG (resvg) ou PNG, rendues directement à la taille physique voulue.

use std::path::{Path, PathBuf};

use resvg::{tiny_skia::Pixmap, usvg};

/// Résout un nom d'icône du thème courant (ou un chemin absolu) en fichier.
pub fn find(name: &str, size_px: u32) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return path.exists().then(|| path.to_owned());
    }
    // On cherche la taille la plus proche disponible ; un SVG convient à toutes.
    let size = size_px.clamp(16, 512) as u16;
    freedesktop_icons::lookup(name)
        .with_size(size)
        .with_cache()
        .find()
}

/// Charge une icône et la ramène dans un carré de `size_px` pixels.
pub fn load(name: &str, size_px: u32) -> Option<Pixmap> {
    let path = find(name, size_px)?;
    let result = match path.extension().and_then(|e| e.to_str()) {
        Some("svg") | Some("svgz") => load_svg(&path, size_px),
        _ => load_raster(&path, size_px),
    };
    if result.is_none() {
        tracing::warn!(icon = %path.display(), "icône illisible");
    }
    result
}

fn load_svg(path: &Path, size_px: u32) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).ok()?;
    let ts = tree.size();
    let k = size_px as f32 / ts.width().max(ts.height());
    let (w, h) = (
        (ts.width() * k).round().max(1.0) as u32,
        (ts.height() * k).round().max(1.0) as u32,
    );
    let mut p = Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(k, k),
        &mut p.as_mut(),
    );
    Some(p)
}

fn load_raster(path: &Path, size_px: u32) -> Option<Pixmap> {
    let src = Pixmap::load_png(path).ok()?;
    if src.width().max(src.height()) == size_px {
        return Some(src);
    }
    // Rééchantillonnage bilinéaire vers la taille cible.
    let k = size_px as f32 / src.width().max(src.height()) as f32;
    let (w, h) = (
        (src.width() as f32 * k).round().max(1.0) as u32,
        (src.height() as f32 * k).round().max(1.0) as u32,
    );
    let mut dst = Pixmap::new(w, h)?;
    let paint = resvg::tiny_skia::PixmapPaint {
        quality: resvg::tiny_skia::FilterQuality::Bicubic,
        ..Default::default()
    };
    dst.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        resvg::tiny_skia::Transform::from_scale(k, k),
        None,
    );
    Some(dst)
}

/// Initiales de repli pour une application sans icône (« foot » → « Fo »).
pub fn initials(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    let mut chars = base.chars().filter(|c| c.is_alphanumeric());
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b),
        (Some(a), None) => a.to_uppercase().to_string(),
        _ => "?".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_fallback() {
        assert_eq!(initials("foot"), "Fo");
        assert_eq!(initials("/usr/bin/x"), "X");
        assert_eq!(initials("--"), "?");
    }

    #[test]
    fn svg_renders_at_requested_size() {
        let dir = std::env::temp_dir().join("waystep-icon-test");
        std::fs::create_dir_all(&dir).unwrap();
        let svg = dir.join("t.svg");
        std::fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#,
        )
        .unwrap();
        let p = load(svg.to_str().unwrap(), 96).unwrap();
        assert_eq!((p.width(), p.height()), (96, 96));
        assert_eq!(p.pixel(48, 48).unwrap().red(), 255);
    }
}
