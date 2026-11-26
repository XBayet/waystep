// SPDX-License-Identifier: GPL-3.0-or-later
//! Wallpapers installed on the system, offered by the preferences.
//!
//! Waystep ships no wallpaper image (their licenses differ from one
//! distribution to the next, and the logos they often carry are
//! trademarks); it offers the ones the distribution and the desktops
//! installed. They live in a few shared places under each data directory
//! (`$XDG_DATA_HOME`, then each entry of `$XDG_DATA_DIRS`):
//!
//! - `backgrounds/`: Fedora, Ubuntu, Mint, Arch (`archlinux-wallpaper`),
//!   GNOME; images, possibly in subfolders;
//! - `wallpapers/`: KDE Plasma packages, one folder per wallpaper with
//!   one image per resolution in `contents/images/` (`1920x1080.png`…),
//!   the name in `metadata.json` or `metadata.desktop`; Debian installs
//!   its theme wallpapers this way too;
//! - `gnome-background-properties/*.xml`: lists written for GNOME's
//!   settings, which give the display name of the images they point to
//!   (and their dark variant).
//!
//! Only the formats the compositor decodes are listed (PNG, JPEG, TIFF,
//! WebP, SVG, XPM); GNOME's JPEG XL images (`.jxl`) are left out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// An installed wallpaper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wallpaper {
    /// Display name: from the GNOME list or the KDE package when they
    /// give one, otherwise the file name without its extension.
    pub name: String,
    /// Image file.
    pub path: PathBuf,
}

/// Image extensions the compositor can decode (`waystep_render::icon::open_image`).
const EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "tif", "tiff", "webp", "svg", "xpm"];

/// Depth of the search under `backgrounds/` (`backgrounds/f41/default/…`
/// is three levels down).
const MAX_DEPTH: usize = 4;

/// Upper bound on the list: a picker with thousands of thumbnails would
/// be of no use, and the search stays short.
const MAX_WALLPAPERS: usize = 1000;

/// Wallpapers of the system's data directories, sorted by name.
pub fn installed() -> Vec<Wallpaper> {
    scan(&data_dirs())
}

/// Data directories, most specific first: `$XDG_DATA_HOME` (default
/// `~/.local/share`), then `$XDG_DATA_DIRS` (default
/// `/usr/local/share:/usr/share`).
pub fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(home) => dirs.push(PathBuf::from(home)),
        None => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(Path::new(&home).join(".local/share"));
            }
        }
    }
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    dirs.extend(
        system
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from),
    );
    dirs
}

/// Wallpapers found under `dirs`, without duplicates (the same file
/// reached twice, through a symbolic link or two lists), sorted by name
/// ignoring case.
pub fn scan(dirs: &[PathBuf]) -> Vec<Wallpaper> {
    // Names from the GNOME lists first: they apply to images found
    // anywhere (often under `backgrounds/`).
    let mut names = HashMap::new();
    for dir in dirs {
        gnome_names(&dir.join("gnome-background-properties"), &mut names);
    }
    let mut found = Vec::new();
    for dir in dirs {
        images_under(&dir.join("backgrounds"), MAX_DEPTH, &mut found);
        kde_packages(&dir.join("wallpapers"), &mut found);
    }
    // Images named by a GNOME list but stored elsewhere.
    found.extend(names.keys().cloned().map(|p| (p, None)));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (path, name) in found {
        if out.len() >= MAX_WALLPAPERS {
            break;
        }
        if !is_image(&path) || !path.is_file() {
            continue;
        }
        let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(real.clone()) {
            continue;
        }
        let name = names
            .get(&path)
            .or_else(|| names.get(&real))
            .cloned()
            .or(name)
            .unwrap_or_else(|| stem(&path));
        out.push(Wallpaper { name, path });
    }
    out.sort_by_key(|w| (w.name.to_lowercase(), w.path.clone()));
    out
}

/// Supported image extension?
fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// File name without its extension, `_` and `-` turned into spaces.
fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().replace(['_', '-'], " "))
        .unwrap_or_default()
}

/// Directory entries, sorted (a stable order whatever the file system),
/// hidden ones skipped.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    !p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Images under `dir`, down to `depth` levels of subfolders. A KDE
/// package met on the way (a folder with `contents/images/`) counts as one
/// wallpaper.
fn images_under(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, Option<String>)>) {
    for path in entries(dir) {
        if path.is_dir() {
            if let Some(w) = kde_package(&path) {
                out.push(w);
            } else if depth > 0 {
                images_under(&path, depth - 1, out);
            }
        } else if is_image(&path) {
            out.push((path, None));
        }
    }
}

/// `wallpapers/`: KDE packages, plus loose images.
fn kde_packages(dir: &Path, out: &mut Vec<(PathBuf, Option<String>)>) {
    for path in entries(dir) {
        if path.is_dir() {
            if let Some(w) = kde_package(&path) {
                out.push(w);
            }
        } else if is_image(&path) {
            out.push((path, None));
        }
    }
}

/// A KDE wallpaper package: its largest image in `contents/images/`
/// (named `WIDTHxHEIGHT.ext`; a name that is not a size counts as 0) and
/// its display name. `None` if the folder is not a package.
fn kde_package(dir: &Path) -> Option<(PathBuf, Option<String>)> {
    let area = |p: &Path| -> u64 {
        p.file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split_once('x'))
            .and_then(|(w, h)| Some(w.parse::<u64>().ok()? * h.parse::<u64>().ok()?))
            .unwrap_or(0)
    };
    let best = entries(&dir.join("contents/images"))
        .into_iter()
        .filter(|p| is_image(p))
        .max_by_key(|p| area(p))?;
    let name = kde_name(dir).or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()));
    Some((best, name))
}

/// Display name of a KDE package: `"Name"` of `KPlugin` in
/// `metadata.json`, otherwise `Name=` in `metadata.desktop`.
fn kde_name(dir: &Path) -> Option<String> {
    if let Ok(json) = std::fs::read_to_string(dir.join("metadata.json")) {
        // The first `"Name"` key is KPlugin's (the translated names are
        // `"Name[fr]"`). A small search rather than a JSON parser: only
        // this string is needed.
        if let Some(rest) = json.split("\"Name\"").nth(1) {
            let value = rest.trim_start().strip_prefix(':')?.trim_start();
            let value = value.strip_prefix('"')?;
            let end = value.find('"')?;
            let name = value[..end].trim();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    let desktop = std::fs::read_to_string(dir.join("metadata.desktop")).ok()?;
    desktop
        .lines()
        .find_map(|l| l.strip_prefix("Name="))
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
}

/// Display names from GNOME's lists (`<wallpaper>` entries with `<name>`,
/// `<filename>` and `<filename-dark>`; deleted entries and slideshows,
/// whose `filename` is an XML file, are skipped). The dark variant gets
/// the name followed by `(dark)`, translated.
fn gnome_names(dir: &Path, names: &mut HashMap<PathBuf, String>) {
    for file in entries(dir) {
        if file.extension().is_none_or(|e| e != "xml") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(doc) = roxmltree::Document::parse_with_options(
            &text,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        ) else {
            continue;
        };
        for wp in doc.descendants().filter(|n| n.has_tag_name("wallpaper")) {
            if wp.attribute("deleted") == Some("true") {
                continue;
            }
            let child = |tag: &str| {
                wp.children()
                    .find(|c| c.has_tag_name(tag))
                    .and_then(|c| c.text())
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty())
            };
            let Some(name) = child("name") else {
                continue;
            };
            if let Some(f) = child("filename") {
                names
                    .entry(PathBuf::from(f))
                    .or_insert_with(|| name.clone());
            }
            if let Some(f) = child("filename-dark") {
                names
                    .entry(PathBuf::from(f))
                    .or_insert_with(|| format!("{name} ({})", waystep_i18n::tr("dark")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake data directory with the three layouts: loose and nested
    /// images under `backgrounds/`, a KDE package, a GNOME list naming
    /// one image (and its dark variant), files to ignore (slideshow XML,
    /// JPEG XL, hidden).
    #[test]
    fn finds_the_three_layouts() {
        let root = std::env::temp_dir().join(format!("waystep-wallpapers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let share = root.join("share");
        let bg = share.join("backgrounds");
        std::fs::create_dir_all(bg.join("f41/default")).unwrap();
        std::fs::create_dir_all(bg.join("gnome")).unwrap();
        std::fs::create_dir_all(bg.join(".cache")).unwrap();
        for f in [
            "archwave.png",
            "f41/default/f41-01-day.png",
            "f41/default/f41.xml",
            "gnome/adwaita-l.jxl",
            "gnome/blobs-l.svg",
            "gnome/blobs-d.svg",
            ".cache/x.png",
            "notes.txt",
        ] {
            std::fs::write(bg.join(f), b"").unwrap();
        }
        let kde = share.join("wallpapers/Next/contents/images");
        std::fs::create_dir_all(&kde).unwrap();
        for f in ["1280x800.png", "3840x2160.png", "1920x1080.png"] {
            std::fs::write(kde.join(f), b"").unwrap();
        }
        std::fs::write(
            share.join("wallpapers/Next/metadata.json"),
            r#"{ "KPlugin": { "Name": "Next", "Name[fr]": "Suivant" } }"#,
        )
        .unwrap();
        let props = share.join("gnome-background-properties");
        std::fs::create_dir_all(&props).unwrap();
        std::fs::write(
            props.join("blobs.xml"),
            format!(
                r#"<?xml version="1.0"?>
<!DOCTYPE wallpapers SYSTEM "gnome-wp-list.dtd">
<wallpapers>
  <wallpaper deleted="false">
    <name>Blobs</name>
    <filename>{0}/gnome/blobs-l.svg</filename>
    <filename-dark>{0}/gnome/blobs-d.svg</filename-dark>
  </wallpaper>
  <wallpaper deleted="true">
    <name>Gone</name>
    <filename>{0}/archwave.png</filename>
  </wallpaper>
</wallpapers>"#,
                bg.display()
            ),
        )
        .unwrap();

        let found = scan(std::slice::from_ref(&share));
        let names: Vec<&str> = found.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            names,
            ["archwave", "Blobs", "Blobs (dark)", "f41 01 day", "Next"]
        );
        let next = found.iter().find(|w| w.name == "Next").unwrap();
        assert_eq!(next.path, kde.join("3840x2160.png"));

        // The same directory twice (XDG_DATA_HOME = an entry of
        // XDG_DATA_DIRS): no duplicates.
        assert_eq!(scan(&[share.clone(), share]).len(), found.len());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn kde_name_from_desktop_file() {
        let dir = std::env::temp_dir().join(format!("waystep-kde-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("metadata.desktop"),
            "[Desktop Entry]\nName=Emerald\n",
        )
        .unwrap();
        assert_eq!(kde_name(&dir).as_deref(), Some("Emerald"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
