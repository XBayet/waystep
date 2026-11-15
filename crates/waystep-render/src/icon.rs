// SPDX-License-Identifier: GPL-3.0-or-later
//! Chargement d'icônes : nom de thème freedesktop ou chemin de fichier,
//! SVG (resvg) ou PNG, rendues directement à la taille physique voulue.
//!
//! # Rôle dans l'ensemble
//!
//! Le compositeur garde un [`IconFinder`] (construit avec le thème d'icônes
//! de la configuration) et s'en sert pour les tuiles du dock, les appicons
//! et le logo de distribution. Une application Wayland s'identifie par son
//! `app_id` (par exemple `org.mozilla.firefox`) ; on en déduit un nom
//! d'icône via son fichier `.desktop` (le fichier de description des
//! applications installées, standard freedesktop), puis on cherche ce nom
//! dans les thèmes d'icônes installés.
//!
//! Les icônes sont rastérisées à la taille physique finale (taille logique ×
//! échelle de la sortie) : un SVG reste net en 4K, un PNG est rééchantillonné
//! une seule fois.
//!
//! # Notions Rust rencontrées ici
//!
//! - **`Option` et opérateur `?`** : la plupart des fonctions renvoient
//!   `Option<...>` (une icône peut être introuvable ou illisible). Écrit
//!   après une expression, `?` renvoie immédiatement `None` à l'appelant si
//!   la valeur est absente, et sinon extrait la valeur. Sur un `Result`
//!   (succès ou erreur), `.ok()` le convertit d'abord en `Option` en
//!   abandonnant le détail de l'erreur.
//! - **Itérateurs chaînés** : `iter().find_map(...)`, `chain`, `filter`,
//!   `map`, `collect` décrivent un traitement de liste sans boucle explicite ;
//!   rien n'est calculé avant l'étape finale (`collect`, `find_map`…), et
//!   `find_map` s'arrête au premier résultat trouvé.
//! - **`Path` / `PathBuf`** : comme `&str` / `String`, l'un est un chemin
//!   emprunté, l'autre un chemin possédé et modifiable.

use std::path::{Path, PathBuf};

use resvg::{tiny_skia::Pixmap, usvg};

/// Thèmes essayés après celui de l'utilisateur. `freedesktop-icons` suit de
/// lui-même les thèmes hérités, puis `hicolor` et `/usr/share/pixmaps`.
const FALLBACK_THEMES: [&str; 3] = ["Adwaita", "breeze", "hicolor"];

/// Recherche d'icônes dans une liste ordonnée de thèmes.
///
/// Les champs sont privés : on ne peut construire un `IconFinder` que par
/// [`IconFinder::new`], qui garantit une liste sans doublon. Le compositeur
/// en recrée un quand le thème d'icônes change dans la configuration.
#[derive(Debug, Clone)]
pub struct IconFinder {
    themes: Vec<String>,
    /// Dossiers `applications/` où chercher les fichiers `.desktop`.
    app_dirs: Vec<PathBuf>,
}

/// Recherche avec les seuls thèmes de repli.
impl Default for IconFinder {
    fn default() -> Self {
        Self::new(None)
    }
}

impl IconFinder {
    /// `preferred` : thème de l'utilisateur, essayé en premier.
    ///
    /// Les dossiers `applications/` sont lus dans l'environnement une fois
    /// pour toutes, à la construction.
    pub fn new(preferred: Option<&str>) -> Self {
        // Thème préféré puis thèmes de repli, en écartant les noms vides et
        // les doublons. `Option::into_iter` donne zéro ou un élément, ce qui
        // permet d'enchaîner (`chain`) l'option avec le tableau.
        let mut themes: Vec<String> = Vec::new();
        for t in preferred.into_iter().chain(FALLBACK_THEMES.iter().copied()) {
            if !t.is_empty() && !themes.iter().any(|x| x == t) {
                themes.push(t.to_owned());
            }
        }
        IconFinder {
            themes,
            app_dirs: xdg_application_dirs(),
        }
    }

    /// Remplace les dossiers `applications/` (tests).
    ///
    /// Prend `self` par valeur (`mut self`) et le renvoie modifié : on peut
    /// ainsi enchaîner `IconFinder::new(None).with_app_dirs(...)`.
    pub fn with_app_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.app_dirs = dirs;
        self
    }

    /// Résout un nom d'icône (ou un chemin absolu) en fichier.
    ///
    /// Un chemin absolu est pris tel quel s'il existe (la taille est alors
    /// ignorée). Sinon, chaque thème est interrogé dans l'ordre par la
    /// bibliothèque `freedesktop-icons`, et le premier fichier trouvé gagne.
    pub fn find(&self, name: &str, size_px: u32) -> Option<PathBuf> {
        let path = Path::new(name);
        if path.is_absolute() {
            return path.exists().then(|| path.to_owned());
        }
        // Taille la plus proche disponible ; un SVG convient à toutes.
        let size = size_px.clamp(16, 512) as u16;
        self.themes.iter().find_map(|theme| {
            freedesktop_icons::lookup(name)
                .with_theme(theme)
                .with_size(size)
                .with_cache()
                .find()
        })
    }

    /// Charge une icône et la ramène dans un carré de `size_px` pixels.
    ///
    /// Le côté le plus long mesure `size_px` ; une icône non carrée n'est
    /// pas complétée. Le format est choisi d'après l'extension : SVG
    /// (éventuellement compressé, `.svgz`), sinon PNG. Un fichier trouvé
    /// mais illisible est signalé dans le journal (`tracing::warn!`, une
    /// macro de journalisation) et donne `None`.
    pub fn load(&self, name: &str, size_px: u32) -> Option<Pixmap> {
        let path = self.find(name, size_px)?;
        let result = match path.extension().and_then(|e| e.to_str()) {
            Some("svg") | Some("svgz") => load_svg(&path, size_px),
            _ => load_raster(&path, size_px),
        };
        if result.is_none() {
            tracing::warn!(icon = %path.display(), "icône illisible");
        }
        result
    }

    /// Icône d'une application d'après son `app_id` Wayland ou le nom de son
    /// programme : d'abord la ligne `Icon=` de son fichier `.desktop`, puis des
    /// variantes du nom (`org.mozilla.firefox` → `firefox`).
    ///
    /// Le premier candidat qui se charge est retenu ; `None` si aucun ne se
    /// charge, auquel cas l'appelant affiche les initiales ([`initials`]).
    pub fn load_for_app(&self, app_id: &str, size_px: u32) -> Option<Pixmap> {
        app_icon_candidates(app_id, &self.app_dirs)
            .iter()
            .find_map(|name| self.load(name, size_px))
    }
}

/// `$XDG_DATA_HOME/applications` puis chaque `$XDG_DATA_DIRS/applications`.
///
/// Applique les valeurs par défaut de la spécification XDG Base Directory
/// quand les variables sont absentes : `~/.local/share` et
/// `/usr/local/share:/usr/share`. Un `XDG_DATA_HOME` relatif est ignoré,
/// comme le demande la spécification.
fn xdg_application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    home.into_iter()
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .map(|d| d.join("applications"))
        .collect()
}

/// Valeur `Icon=` de la section `[Desktop Entry]` d'un fichier `.desktop`.
///
/// Analyse ligne à ligne en suivant la section courante : les lignes `Icon`
/// des autres sections (actions `[Desktop Action …]`) sont ignorées. Des
/// espaces sont tolérés autour du `=`, une clé qui commence seulement par
/// `Icon` (`IconTheme`, par exemple) n'est pas prise, et une valeur vide
/// donne `None`.
fn desktop_icon(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry {
            if let Some(value) = line.strip_prefix("Icon") {
                let value = value.trim_start();
                if let Some(value) = value.strip_prefix('=') {
                    let value = value.trim();
                    return (!value.is_empty()).then(|| value.to_owned());
                }
            }
        }
    }
    None
}

/// Noms d'icône à essayer pour une application, du plus fiable au plus vague.
///
/// Ordre : `Icon=` des fichiers `<app_id>.desktop` (tel quel puis en
/// minuscules), puis l'`app_id` lui-même, en minuscules, et enfin son
/// dernier segment après le dernier point. Si l'`app_id` est un chemin de
/// programme, seul le nom du fichier est gardé. Les doublons sont écartés.
fn app_icon_candidates(app_id: &str, app_dirs: &[PathBuf]) -> Vec<String> {
    let base = app_id.rsplit('/').next().unwrap_or(app_id);
    let lower = base.to_lowercase();
    let last = base.rsplit('.').next().unwrap_or(base).to_lowercase();
    let mut out: Vec<String> = Vec::new();
    // Fermeture qui modifie `out` : elle emprunte le vecteur en écriture tant
    // qu'elle existe (d'où `let mut push`). Rust vérifie qu'on n'accède pas
    // à `out` autrement pendant ce temps ; on ne le relit qu'à la fin.
    let mut push = |s: String| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    for stem in [base, lower.as_str()] {
        for dir in app_dirs {
            if let Ok(text) = std::fs::read_to_string(dir.join(format!("{stem}.desktop"))) {
                if let Some(icon) = desktop_icon(&text) {
                    push(icon);
                }
            }
        }
    }
    push(base.to_owned());
    push(lower.clone());
    push(last);
    out
}

/// Résout un nom d'icône avec les thèmes par défaut.
///
/// Raccourci pour qui n'a pas d'[`IconFinder`] sous la main ; il en
/// construit un à chaque appel.
pub fn find(name: &str, size_px: u32) -> Option<PathBuf> {
    IconFinder::default().find(name, size_px)
}

/// Charge une icône avec les thèmes par défaut (utilisé par l'exemple
/// `preview` et les tests).
pub fn load(name: &str, size_px: u32) -> Option<Pixmap> {
    IconFinder::default().load(name, size_px)
}

/// Rastérise un SVG à la taille voulue : on calcule le facteur `k` qui
/// amène le plus grand côté du dessin à `size_px`, puis resvg dessine
/// directement à cette échelle (aucune perte de netteté).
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

/// Charge un PNG et le met à l'échelle si son plus grand côté ne mesure pas
/// déjà `size_px`. Les autres formats bitmap (XPM, par exemple) ne sont
/// pas pris en charge et donnent `None`.
fn load_raster(path: &Path, size_px: u32) -> Option<Pixmap> {
    let src = Pixmap::load_png(path).ok()?;
    if src.width().max(src.height()) == size_px {
        return Some(src);
    }
    // Rééchantillonnage bicubique vers la taille cible.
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
///
/// On garde le dernier segment du nom (après `/` puis après `.`), ses deux
/// premiers caractères alphanumériques, le premier en majuscule ; « ? »
/// s'il n'y en a aucun. `format!` construit une `String` comme `printf`.
pub fn initials(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    let base = base.rsplit('.').next().unwrap_or(base);
    let mut chars = base.chars().filter(|c| c.is_alphanumeric());
    // Motifs sur un couple d'`Option` : deux caractères, un seul, ou aucun
    // (`_` couvre les cas restants).
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b),
        (Some(a), None) => a.to_uppercase().to_string(),
        _ => "?".to_owned(),
    }
}

// Tests : initiales, rendu SVG, lecture des `.desktop` et ordre des
// candidats et des thèmes. Ils n'interrogent pas les thèmes d'icônes du
// système, qui varient d'une machine à l'autre ; les fichiers nécessaires
// sont créés dans un dossier temporaire.
#[cfg(test)]
mod tests {
    use super::*;

    /// Dossier temporaire propre à ce test et à ce processus, pour que des
    /// exécutions parallèles ne se gênent pas.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waystep-icon-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn initials_fallback() {
        assert_eq!(initials("foot"), "Fo");
        assert_eq!(initials("/usr/bin/x"), "X");
        assert_eq!(initials("org.mozilla.firefox"), "Fi");
        assert_eq!(initials("--"), "?");
    }

    /// Un SVG de 16 × 16 demandé à 96 px est rendu à 96 × 96 (et non
    /// agrandi après coup) avec sa couleur.
    #[test]
    fn svg_renders_at_requested_size() {
        let svg = temp_dir("svg").join("t.svg");
        std::fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#,
        )
        .unwrap();
        let p = load(svg.to_str().unwrap(), 96).unwrap();
        assert_eq!((p.width(), p.height()), (96, 96));
        assert_eq!(p.pixel(48, 48).unwrap().red(), 255);
    }

    /// Seule la section `[Desktop Entry]` compte, les espaces autour de `=`
    /// sont tolérés, et `IconTheme` ou une valeur vide ne sont pas pris.
    #[test]
    fn desktop_entry_icon_line() {
        let text =
            "[Desktop Entry]\nName=Firefox\nIcon = firefox-esr\n[Desktop Action new]\nIcon=autre\n";
        assert_eq!(desktop_icon(text).as_deref(), Some("firefox-esr"));
        assert_eq!(desktop_icon("[Autre]\nIcon=x\n"), None);
        assert_eq!(desktop_icon("[Desktop Entry]\nIconTheme=x\nIcon=\n"), None);
    }

    /// L'icône du fichier `.desktop` passe avant les variantes du nom ; sans
    /// fichier, on ne garde que les variantes, sans doublon.
    #[test]
    fn app_candidates_prefer_the_desktop_file() {
        let dir = temp_dir("apps");
        std::fs::write(
            dir.join("org.mozilla.firefox.desktop"),
            "[Desktop Entry]\nIcon=firefox-esr\n",
        )
        .unwrap();
        assert_eq!(
            app_icon_candidates("org.mozilla.firefox", std::slice::from_ref(&dir)),
            vec!["firefox-esr", "org.mozilla.firefox", "firefox"]
        );
        assert_eq!(app_icon_candidates("Foot", &[dir]), vec!["Foot", "foot"]);
    }

    #[test]
    fn preferred_theme_comes_first_without_duplicates() {
        let f = IconFinder::new(Some("breeze"));
        assert_eq!(f.themes, vec!["breeze", "Adwaita", "hicolor"]);
        assert_eq!(
            IconFinder::new(None).themes,
            vec!["Adwaita", "breeze", "hicolor"]
        );
    }
}
