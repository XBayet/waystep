// SPDX-License-Identifier: GPL-3.0-or-later
//! Applications installées, d'après les fichiers `.desktop` (spécification
//! freedesktop « Desktop Entry »), pour le sous-menu « Applications ».
//!
//! # Place dans l'ensemble
//!
//! Module sans dépendance au compositeur : il lit des fichiers texte et
//! rend des valeurs simples, ce qui le rend facile à tester. Il sert à deux
//! endroits :
//!
//! - `menu.rs` construit le sous-menu « Applications » avec [`scan`] et
//!   [`by_category`] ;
//! - `dock.rs` retrouve, pour une fenêtre qu'on attache au dock, la
//!   commande de son application ([`App::matches`]).
//!
//! # Format `.desktop` en bref
//!
//! Fichier texte en sections `[Nom]` et lignes `Clé=Valeur`. Seule la
//! section `[Desktop Entry]` nous intéresse : `Type`, `Name` (et ses
//! traductions `Name[fr]`…), `Exec` (la commande), `Categories`, `Icon`,
//! etc. Les fichiers sont cherchés dans les dossiers `applications/` des
//! répertoires de données XDG, du plus prioritaire au moins prioritaire.
//!
//! # Notions Rust rencontrées
//!
//! - `&'static str` : chaîne dont la durée de vie est celle du programme
//!   (ici, les libellés de catégorie écrits en dur), qu'on peut donc
//!   conserver partout sans copie.
//! - Itérateurs chaînés (`filter_map`, `find_map`, `chain`…) et `Option`
//!   comme valeur « peut-être absente ».
//! - `BTreeMap` (dictionnaire trié) et `HashSet` (ensemble sans doublons).
//! - Analyse caractère par caractère avec `chars()` et `peekable()`.
//! - Récursion (parcours de dossiers), tests unitaires `#[cfg(test)]`.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

/// Une application lançable.
///
/// `#[derive(Debug, Clone, PartialEq, Eq)]` : affichage de débogage, copie
/// profonde avec `.clone()`, comparaison avec `==` (utile dans les tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// Commande, codes de champ (`%f`, `%U`…) retirés.
    pub exec: Vec<String>,
    /// À lancer dans un terminal.
    pub terminal: bool,
    /// Catégorie principale, libellé français.
    pub category: &'static str,
    /// Identifiant du fichier (`org.gnome.Nautilus` pour
    /// `org.gnome.Nautilus.desktop`).
    pub id: String,
    /// Icône (`Icon=`).
    pub icon: Option<String>,
    /// Classe des fenêtres (`StartupWMClass=`).
    pub wm_class: Option<String>,
}

impl App {
    /// Cette application ouvre-t-elle les fenêtres d'identifiant `window_id`
    /// (app_id Wayland ou classe X11) ?
    ///
    /// Comparaison sans tenir compte de la casse, par trois voies : identifiant
    /// complet du `.desktop`, `StartupWMClass`, ou dernier segment de
    /// l'identifiant (`org.gnome.Nautilus` correspond à `nautilus`). Un
    /// identifiant de fenêtre vide ne correspond à rien.
    pub fn matches(&self, window_id: &str) -> bool {
        let w = window_id.to_lowercase();
        let id = self.id.to_lowercase();
        !w.is_empty()
            && (id == w
                || self
                    .wm_class
                    .as_ref()
                    .is_some_and(|c| c.to_lowercase() == w)
                || id.rsplit('.').next() == Some(w.as_str()))
    }
}

/// Catégories principales freedesktop → libellés du menu.
///
/// Tableau constant de couples (`&[(…)]` : tranche de tuples), parcouru
/// dans l'ordre ; plusieurs catégories peuvent partager un libellé.
const CATEGORIES: &[(&str, &str)] = &[
    ("AudioVideo", "Multimédia"),
    ("Audio", "Multimédia"),
    ("Video", "Multimédia"),
    ("Development", "Développement"),
    ("Education", "Éducation"),
    ("Game", "Jeux"),
    ("Graphics", "Graphisme"),
    ("Network", "Internet"),
    ("Office", "Bureautique"),
    ("Science", "Sciences"),
    ("Settings", "Réglages"),
    ("System", "Système"),
    ("Utility", "Accessoires"),
];
/// Libellé des applications sans catégorie principale reconnue.
const OTHER: &str = "Autres";

/// Dossiers `applications/` par ordre de priorité ($XDG_DATA_HOME d'abord).
///
/// Suit la spécification XDG Base Directory : `XDG_DATA_HOME` (s'il est
/// absolu) ou `~/.local/share`, puis chaque dossier de `XDG_DATA_DIRS`
/// (par défaut `/usr/local/share:/usr/share`).
pub fn application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    // `Option::into_iter` donne 0 ou 1 élément : le dossier personnel, s'il
    // existe, passe en tête de la liste.
    home.into_iter()
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .map(|d| d.join("applications"))
        .collect()
}

/// Langue des messages (`fr_FR.UTF-8` → `fr_FR`), pour les clés `Name[xx]`.
///
/// Première variable non vide parmi `LC_ALL`, `LC_MESSAGES`, `LANG` ; les
/// locales neutres `C` et `POSIX` sont ignorées. Le jeu de caractères
/// (`.UTF-8`) et le modificateur (`@euro`) sont retirés.
pub fn locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty() && v != "C" && v != "POSIX")
        .map(|v| v.split(['.', '@']).next().unwrap_or_default().to_owned())
}

/// Toutes les applications visibles, triées par nom. Un même identifiant
/// (`org.example.App.desktop`) n'est retenu que dans le dossier le plus prioritaire.
///
/// Les dossiers sont lus dans l'ordre donné ; `seen` mémorise les
/// identifiants déjà rencontrés (`insert` renvoie `false` pour un doublon).
/// Un fichier illisible ou à masquer est simplement ignoré, mais son
/// identifiant reste « vu » : il masque les fichiers de même nom des
/// dossiers moins prioritaires, comme le veut la spécification.
pub fn scan(dirs: &[PathBuf], locale: Option<&str>) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect_desktop_files(dir, dir, &mut files);
        files.sort();
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(mut app) = parse_desktop(&text, locale) {
                app.id = id.strip_suffix(".desktop").unwrap_or(&id).to_owned();
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Applications rangées par catégorie (ordre alphabétique, « Autres » en dernier).
///
/// La clé de tri est le couple (« est-ce Autres ? », libellé) : `false`
/// se classant avant `true`, « Autres » passe après toutes les catégories,
/// et un `BTreeMap` garde ses clés triées. L'ordre des libellés est celui
/// des octets UTF-8 (une initiale accentuée se classe après les lettres
/// sans accent). Les applications gardent l'ordre de la liste reçue.
pub fn by_category(apps: Vec<App>) -> Vec<(&'static str, Vec<App>)> {
    let mut map: BTreeMap<(bool, &'static str), Vec<App>> = BTreeMap::new();
    for app in apps {
        // `entry(…).or_default()` : liste de la catégorie, créée vide au besoin.
        map.entry((app.category == OTHER, app.category))
            .or_default()
            .push(app);
    }
    map.into_iter().map(|((_, c), apps)| (c, apps)).collect()
}

/// Ajoute à `out` les fichiers `.desktop` de `dir` et de ses sous-dossiers,
/// avec leur identifiant freedesktop (calculé par rapport à `root`).
///
/// Les erreurs de lecture (dossier absent, droits) sont silencieuses :
/// un dossier XDG inexistant est un cas normal.
fn collect_desktop_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // `flatten()` saute les entrées illisibles (`Err`) de l'itérateur.
    for entry in entries.flatten() {
        let path = entry.path();
        // Sous-dossiers réels seulement, sur 4 niveaux : un lien symbolique
        // vers un dossier parent ferait boucler le parcours.
        let is_real_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let depth = path
            .strip_prefix(root)
            .map_or(0, |p| p.components().count());
        if is_real_dir && depth <= 4 {
            collect_desktop_files(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            // Identifiant : chemin relatif, « / » remplacés par « - ».
            let id = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('/', "-");
            out.push((id, path));
        }
    }
}

/// Interprète un fichier `.desktop` ; `None` s'il ne doit pas figurer au menu.
///
/// Exclus : tout ce qui n'est pas `Type=Application` (liens, dossiers),
/// `NoDisplay=true` ou `Hidden=true`, les entrées réservées à certains
/// environnements (`OnlyShowIn`), un `TryExec` introuvable, une commande
/// vide ou l'absence de nom. L'`id` est laissé vide : c'est [`scan`] qui
/// le remplit d'après le nom du fichier.
pub fn parse_desktop(text: &str, locale: Option<&str>) -> Option<App> {
    let mut in_entry = false;
    let mut name = None;
    // Meilleur nom traduit trouvé : (rang dans `wanted`, texte). Un rang
    // plus petit est une correspondance plus précise.
    let mut localized: Option<(usize, String)> = None;
    let mut exec = None;
    let mut terminal = false;
    let mut categories = String::new();
    let mut is_app = false;
    let mut try_exec = None;
    let mut icon = None;
    let mut wm_class = None;

    // Clés localisées acceptées, de la plus précise à la moins précise.
    // Pour `fr_CA` : `Name[fr_CA]`, puis `Name[fr]`.
    let wanted: Vec<String> = locale
        .map(|l| {
            let mut v = vec![l.to_owned()];
            if let Some((lang, _)) = l.split_once('_') {
                v.push(lang.to_owned());
            }
            v
        })
        .unwrap_or_default();

    // Lecture ligne par ligne. Un en-tête `[…]` change de section ; seules
    // les lignes de `[Desktop Entry]` comptent (les sections `[Desktop
    // Action …]` décrivent des actions secondaires, ignorées ici).
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), unescape(value.trim()));
        // Un `match` sur des chaînes : chaque clé connue remplit sa variable.
        // La branche `"NoDisplay" | "Hidden" if …` combine deux motifs et une
        // garde ; si la garde est fausse, on passe aux branches suivantes.
        match key {
            "Type" => is_app = value == "Application",
            "Name" => name = Some(value),
            "Exec" => exec = Some(value),
            "TryExec" => try_exec = Some(value),
            "Terminal" => terminal = value == "true",
            "Categories" => categories = value,
            "Icon" => icon = Some(value),
            "StartupWMClass" => wm_class = Some(value),
            "NoDisplay" | "Hidden" if value == "true" => return None,
            // Réservées à d'autres environnements.
            "OnlyShowIn" => return None,
            _ => {
                if let Some(lang) = key.strip_prefix("Name[").and_then(|k| k.strip_suffix(']')) {
                    if let Some(rank) = wanted.iter().position(|w| w == lang) {
                        if localized.as_ref().is_none_or(|(r, _)| rank < *r) {
                            localized = Some((rank, value));
                        }
                    }
                }
            }
        }
    }
    // Contrôles finaux, puis assemblage. `exec?` et le `?` final sur le nom
    // font renvoyer `None` si la clé correspondante manquait.
    if !is_app {
        return None;
    }
    if try_exec.is_some_and(|t| !in_path(&t)) {
        return None;
    }
    let exec = parse_exec(&exec?);
    if exec.is_empty() {
        return None;
    }
    // Première catégorie de la liste qui soit une catégorie principale connue.
    let category = categories
        .split(';')
        .find_map(|c| CATEGORIES.iter().find(|(k, _)| *k == c).map(|(_, l)| *l))
        .unwrap_or(OTHER);
    Some(App {
        name: localized.map(|(_, n)| n).or(name)?,
        exec,
        terminal,
        category,
        id: String::new(),
        icon,
        wm_class,
    })
}

/// Échappements des valeurs chaînes : `\s`, `\n`, `\t`, `\r`, `\\`.
///
/// Un échappement inconnu est conservé tel quel (barre oblique comprise),
/// ce qui laisse à [`parse_exec`] les échappements propres à `Exec`
/// (`\"`, `\$`…).
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Découpe une ligne `Exec=` en arguments : guillemets doubles, échappements
/// `\"`, `` \` ``, `\$`, `\\` entre guillemets ; codes de champ retirés,
/// `%%` → `%`.
///
/// Petit automate : `quoted` dit si l'on est entre guillemets, `current`
/// accumule l'argument en cours, `has_arg` dit s'il faut le garder même
/// vide (cas de `""`). Un blanc hors guillemets termine l'argument. Aucun
/// shell n'est invoqué : la commande est lancée directement avec ces
/// arguments.
pub fn parse_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_arg = false;
    let mut quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has_arg = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ' ' | '\t' if !quoted => {
                if has_arg {
                    // `mem::take` rend la chaîne en cours et laisse une
                    // chaîne vide à sa place, sans copie.
                    args.push(std::mem::take(&mut current));
                    has_arg = false;
                }
            }
            '%' => {
                // %% donne %, tout autre code de champ (%f, %U, %i…) est retiré.
                if let Some('%') = chars.next() {
                    current.push('%');
                }
                has_arg = has_arg || !current.is_empty();
            }
            _ => {
                current.push(c);
                has_arg = true;
            }
        }
    }
    if has_arg {
        args.push(current);
    }
    args.retain(|a| !a.is_empty());
    args
}

/// Le programme existe-t-il (chemin absolu, ou dans le PATH) ?
///
/// Sert au contrôle `TryExec`. Un nom contenant `/` est testé tel quel ;
/// sinon on cherche un fichier de ce nom dans chaque dossier du `PATH`.
fn in_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).exists();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Tests du module : découpage des commandes, lecture des fichiers
/// `.desktop`, et parcours de dossiers réels créés dans le dossier
/// temporaire.
#[cfg(test)]
mod tests {
    use super::*;

    /// Découpage `Exec` : codes de champ retirés, guillemets et échappements,
    /// `%%`, chemin avec espace, ligne vide.
    #[test]
    fn exec_lines() {
        assert_eq!(parse_exec("firefox %u"), ["firefox"]);
        assert_eq!(
            parse_exec(r#"sh -c "echo \"a b\" \$HOME" %F"#),
            ["sh", "-c", r#"echo "a b" $HOME"#]
        );
        assert_eq!(parse_exec("prog --size=100%%"), ["prog", "--size=100%"]);
        assert_eq!(parse_exec("prog --file=%f x"), ["prog", "--file=", "x"]);
        assert_eq!(
            parse_exec(r#""/opt/My App/run" -x"#),
            ["/opt/My App/run", "-x"]
        );
        assert!(parse_exec("   ").is_empty());
    }

    /// Choix du nom traduit le plus précis, section d'action ignorée,
    /// catégorie principale, et cas d'exclusion (masquée, lien, réservée à
    /// GNOME, `TryExec` absent).
    #[test]
    fn desktop_entries() {
        let text = "\
[Desktop Entry]
Type=Application
Name=Text Editor
Name[fr]=Éditeur de texte
Name[fr_CA]=Éditeur
Exec=gedit %U
Categories=GNOME;GTK;Utility;TextEditor;

[Desktop Action new-window]
Name=New Window
Exec=gedit --new-window
";
        let app = parse_desktop(text, Some("fr_FR")).unwrap();
        assert_eq!(app.name, "Éditeur de texte");
        assert_eq!(app.exec, ["gedit"]);
        assert_eq!(app.category, "Accessoires");
        assert!(!app.terminal);
        assert_eq!(parse_desktop(text, Some("fr_CA")).unwrap().name, "Éditeur");
        assert_eq!(parse_desktop(text, None).unwrap().name, "Text Editor");

        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n";
        assert_eq!(parse_desktop(hidden, None), None);
        let link = "[Desktop Entry]\nType=Link\nName=X\nURL=http://x\n";
        assert_eq!(parse_desktop(link, None), None);
        let gnome_only = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nOnlyShowIn=GNOME;\n";
        assert_eq!(parse_desktop(gnome_only, None), None);
        let missing = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nTryExec=/nonexistent/x\n";
        assert_eq!(parse_desktop(missing, None), None);
        let term = "[Desktop Entry]\nType=Application\nName=htop\nExec=htop\nTerminal=true\nCategories=Monitor;\n";
        let htop = parse_desktop(term, None).unwrap();
        assert!(htop.terminal);
        assert_eq!(htop.category, "Autres");
    }

    /// Garantit que le dossier prioritaire masque le même identifiant d'un
    /// dossier moins prioritaire, que les sous-dossiers sont parcourus, que
    /// le tri par nom ignore la casse, et que « Autres » vient en dernier.
    #[test]
    fn scan_dedupes_and_groups() {
        let tmp = std::env::temp_dir().join(format!("waystep-apps-{}", std::process::id()));
        let (high, low) = (tmp.join("high"), tmp.join("low"));
        std::fs::create_dir_all(high.join("sub")).unwrap();
        std::fs::create_dir_all(&low).unwrap();
        let entry = |name: &str, cat: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=true\nCategories={cat};\n"
            )
        };
        std::fs::write(high.join("a.desktop"), entry("Alpha", "Game")).unwrap();
        std::fs::write(low.join("a.desktop"), entry("Alpha (ignoré)", "Game")).unwrap();
        std::fs::write(high.join("sub/b.desktop"), entry("beta", "Office")).unwrap();
        std::fs::write(low.join("c.desktop"), entry("Gamma", "Rien")).unwrap();
        let apps = scan(&[high, low], None);
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "Gamma"]);
        let groups: Vec<_> = by_category(apps)
            .into_iter()
            .map(|(c, a)| (c, a.len()))
            .collect();
        assert_eq!(groups, [("Bureautique", 1), ("Jeux", 1), ("Autres", 1)]);
        std::fs::remove_dir_all(tmp).unwrap();
    }
}
