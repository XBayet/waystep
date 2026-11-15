// SPDX-License-Identifier: GPL-3.0-or-later
//! Import des réglages de Window Maker (`~/GNUstep/Defaults`) :
//!
//! - `WindowMaker` : placement des fenêtres, raccourcis clavier ;
//! - `WMRootMenu` : menu racine (format liste de propriétés) ;
//! - `WMState` : contenu du dock, noms des bureaux.
//!
//! Lecture seule : les fichiers de Window Maker ne sont jamais modifiés. Ce
//! qui n'a pas d'équivalent dans Waystep est listé dans le rapport.
//!
//! Déroulé, en deux temps séparés :
//! 1. [`import`] lit les fichiers (via [`crate::plist`]) et remplit une
//!    structure [`Import`] : réglages traduits en KDL, lanceurs, liste de
//!    ce qui a été écarté. Rien n'est écrit.
//! 2. [`Import::apply`] écrit ce résultat dans la configuration (par
//!    [`ConfigEditor`], qui garde les commentaires) et dans l'état
//!    ([`State`] : dock et Clip). L'appelant enregistre ensuite les deux.
//!
//! Cette séparation permet à `waystep import-wmaker` de proposer un essai à
//! blanc (afficher sans écrire) et au compositeur de faire l'import
//! automatiquement au premier lancement, quand aucune configuration Waystep
//! n'existe encore (voir `crates/waystep/src/main.rs`).
//!
//! Les réglages sont traduits en fragments de texte KDL (`"focus-mode
//! \"sloppy\""`) plutôt qu'en valeurs typées : ils passent tels quels à
//! `ConfigEditor::put_node`, et la relecture finale par `Config::parse`
//! (dans `ConfigEditor::save`) les valide.
//!
//! Notions Rust rencontrées ici : `Option` et l'opérateur `?` dans une
//! fonction qui renvoie `Option` (il sort avec `None`), `let … else`,
//! fermetures locales, motifs de `match` sur des couples, itérateurs
//! (`map`, `filter_map`, `collect`), paramètre générique
//! `impl Iterator<Item = &'a Plist>`.

use std::path::{Path, PathBuf};

use crate::{
    edit::quote,
    plist::{self, Plist},
    ConfigEditor, ConfigError, Launcher, Placement, State,
};

/// Ce que l'import a trouvé, prêt à écrire.
///
/// Les champs en `Option` valent `None` quand le fichier source ne disait
/// rien : la configuration existante est alors laissée telle quelle sur ce
/// point. `#[derive(Default)]` donne un `Import` vide, rempli au fil de la
/// lecture.
#[derive(Debug, Default)]
pub struct Import {
    /// Placement des fenêtres (`WindowPlacement` de `WindowMaker`).
    pub placement: Option<Placement>,
    /// (combinaison, action KDL).
    pub binds: Vec<(String, String)>,
    /// Nœud `menu` complet.
    pub menu: Option<String>,
    /// Noms des bureaux (`Workspaces` de `WMState`).
    pub workspaces: Option<Vec<String>>,
    /// Lanceurs du dock, de haut en bas ; destinés à `state.kdl`.
    pub launchers: Option<Vec<Launcher>>,
    /// Dock-apps du dock (commande et arguments) ; destinées à `state.kdl`.
    pub dockapps: Option<Vec<Vec<String>>>,
    /// Lancés au démarrage (`AutoLaunch = Yes`).
    pub autostart: Vec<Vec<String>>,
    /// Icônes retenues par le Clip, par bureau.
    pub clip: Option<Vec<Vec<Launcher>>>,
    /// Réglages simples (nœud KDL racine complet : `focus-mode "sloppy"`).
    pub settings: Vec<String>,
    /// Fichiers lus.
    pub read: Vec<PathBuf>,
    /// Ce qui n'a pas été repris, et pourquoi.
    pub skipped: Vec<String>,
}

/// Dossier des réglages GNUstep : `$GNUSTEP_USER_ROOT/Defaults`, sinon
/// `~/GNUstep/Defaults`.
///
/// `None` seulement si `HOME` n'est pas défini. `var_os` renvoie la
/// variable d'environnement sans exiger qu'elle soit de l'UTF-8 valide
/// (un chemin Unix peut contenir n'importe quels octets).
pub fn defaults_dir() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("GNUSTEP_USER_ROOT").filter(|r| !r.is_empty()) {
        return Some(PathBuf::from(root).join("Defaults"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("GNUstep/Defaults"))
}

/// Y a-t-il des réglages Window Maker à importer dans `dir` ?
///
/// Utilisée au premier lancement pour décider d'un import automatique :
/// il suffit qu'un des trois fichiers existe.
pub fn present(dir: &Path) -> bool {
    ["WindowMaker", "WMRootMenu", "WMState"]
        .iter()
        .any(|f| dir.join(f).is_file())
}

/// Lit et analyse le fichier `name` de `dir`.
///
/// Le type de retour `Result<Option<Plist>, _>` distingue trois cas :
/// fichier illisible ou absent (`Ok(None)`, on passe simplement au
/// suivant), fichier présent mais mal formé (`Err`, l'import s'arrête car
/// le résultat serait incomplet sans que l'utilisateur le sache), fichier
/// lu (`Ok(Some(…))`, ajouté à la liste des fichiers lus du rapport).
fn read(dir: &Path, name: &str, import: &mut Import) -> Result<Option<Plist>, ConfigError> {
    let path = dir.join(name);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let value = plist::parse(&text).map_err(|e| ConfigError::Invalid {
        node: name.to_owned(),
        message: e.to_string(),
    })?;
    import.read.push(path);
    Ok(Some(value))
}

/// Lit les réglages de Window Maker de `dir`.
///
/// Point d'entrée de l'import : chaque fichier présent est confié à sa
/// fonction de traduction. `&mut im` prête l'`Import` en écriture à
/// chaque fonction, qui y ajoute ce qu'elle trouve ; `im` reste la
/// propriété de cette fonction, qui le renvoie à la fin.
pub fn import(dir: &Path) -> Result<Import, ConfigError> {
    let mut im = Import::default();
    if let Some(defaults) = read(dir, "WindowMaker", &mut im)? {
        import_defaults(&defaults, &mut im);
    }
    if let Some(menu) = read(dir, "WMRootMenu", &mut im)? {
        import_menu(&menu, dir, &mut im)?;
    }
    if let Some(state) = read(dir, "WMState", &mut im)? {
        import_state(&state, &mut im);
    }
    Ok(im)
}

// --- WindowMaker -------------------------------------------------------------

/// Raccourcis de Window Maker ayant un équivalent.
///
/// Reçoit le nom d'un réglage (`CloseKey`) et renvoie l'action KDL de
/// Waystep (`close`), ou `None` s'il n'y a pas d'équivalent. Les noms
/// fixes sont listés un par un ; les raccourcis numérotés
/// (`Workspace3Key`, `MoveToWorkspace3Key`) sont reconnus dans la dernière
/// branche. Le `match` entier est enveloppé dans `Some(…)` ; une branche
/// peut quand même renvoyer `None` grâce à `?`.
fn bind_action(key: &str) -> Option<String> {
    Some(match key {
        "MiniaturizeKey" => "miniaturize".into(),
        "CloseKey" => "close".into(),
        "MaximizeKey" => "maximize".into(),
        "NextWorkspaceKey" => "workspace-next".into(),
        "FocusNextKey" => "focus-next".into(),
        "KeepOnTopKey" => "keep-on-top".into(),
        "KeepAtBottomKey" => "keep-at-bottom".into(),
        "OmnipresentKey" => "omnipresent".into(),
        "FocusPrevKey" => "focus-previous".into(),
        "PrevWorkspaceKey" => "workspace-previous".into(),
        "LHMaximizeKey" => "snap \"left\"".into(),
        "RHMaximizeKey" => "snap \"right\"".into(),
        "THMaximizeKey" => "snap \"top\"".into(),
        "BHMaximizeKey" => "snap \"bottom\"".into(),
        "TLCMaximizeKey" => "snap \"top-left\"".into(),
        "TRCMaximizeKey" => "snap \"top-right\"".into(),
        "BLCMaximizeKey" => "snap \"bottom-left\"".into(),
        "BRCMaximizeKey" => "snap \"bottom-right\"".into(),
        // Raccourcis numérotés. La fermeture `n` extrait le numéro entre un
        // préfixe et le suffixe `Key`, s'il est compris entre 1 et 32
        // (nombre maximal de bureaux de Waystep). Elle capture `k` depuis
        // la fonction englobante. `n("MoveToWorkspace")?` : si ce n'est pas
        // non plus un raccourci de déplacement, toute la fonction renvoie
        // `None`.
        k => {
            let n = |prefix: &str| {
                k.strip_prefix(prefix)
                    .and_then(|r| r.strip_suffix("Key"))
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|n| (1..=32).contains(n))
            };
            match n("Workspace") {
                Some(n) => format!("workspace {n}"),
                None => format!("move-to-workspace {}", n("MoveToWorkspace")?),
            }
        }
    })
}

/// `Mod1+Control+Right` → `Alt+Ctrl+Right` ; `None` si un modificateur n'a
/// pas d'équivalent (Mod2, Mod3, Mod5).
///
/// Le résultat suit la syntaxe des raccourcis de Waystep (voir
/// `parse_combo` dans `lib.rs`) ; la touche finale est gardée telle quelle,
/// les noms de touches X11 et XKB étant les mêmes.
pub fn convert_combo(wm: &str) -> Option<String> {
    // `split_last` sépare le dernier élément (la touche) des précédents
    // (les modificateurs) ; `?` renvoie `None` pour une chaîne vide.
    let parts: Vec<&str> = wm.split('+').map(str::trim).collect();
    let (key, mods) = parts.split_last()?;
    if key.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for m in mods {
        out.push(match m.to_ascii_lowercase().as_str() {
            "mod1" | "alt" | "meta" => "Alt",
            "mod4" | "super" | "hyper" => "Super",
            "control" | "ctrl" => "Ctrl",
            "shift" => "Shift",
            _ => return None,
        });
    }
    out.push(key);
    Some(out.join("+"))
}

/// Traduit le fichier `WindowMaker` (dictionnaire de réglages généraux).
///
/// Trois étapes : le placement des fenêtres, les réglages simples
/// (`import_settings`), puis tous les raccourcis clavier, reconnus à leur
/// nom en `…Key`.
fn import_defaults(d: &Plist, im: &mut Import) {
    // Étape 1 : placement. Les politiques de Window Maker sans équivalent
    // (`random`, `manual`…) sont signalées et le placement par défaut reste.
    if let Some(p) = d.str_of("WindowPlacement") {
        im.placement = match p.to_ascii_lowercase().as_str() {
            "auto" | "smart" => Some(Placement::Smart),
            "cascade" => Some(Placement::Cascade),
            "center" => Some(Placement::Center),
            other => {
                im.skipped.push(format!(
                    "WindowPlacement = {other} : pas d'équivalent, placement intelligent gardé"
                ));
                None
            }
        };
    }
    import_settings(d, im);
    // Étape 3 : raccourcis. `let Plist::Dict(pairs) = d else { … }` exige
    // que le fichier soit un dictionnaire ; sinon on s'arrête là.
    // `ModifierKey` porte le nom `…Key` mais désigne le modificateur des
    // actions à la souris, pas un raccourci. `None` désactive un raccourci.
    // Le `match` sur le couple (action, combinaison) explique pourquoi un
    // raccourci est écarté.
    let Plist::Dict(pairs) = d else {
        return;
    };
    for (key, value) in pairs {
        if !key.ends_with("Key") || key == "ModifierKey" {
            continue;
        }
        let Some(combo) = value.as_str().filter(|v| !v.eq_ignore_ascii_case("none")) else {
            continue;
        };
        match (bind_action(key), convert_combo(combo)) {
            (Some(action), Some(combo)) => im.binds.push((combo, action)),
            (Some(_), None) => im
                .skipped
                .push(format!("{key} = {combo} : modificateur sans équivalent")),
            (None, _) => im
                .skipped
                .push(format!("{key} = {combo} : action sans équivalent")),
        }
    }
}

/// Focus, bords, bureaux liés, coins actifs.
///
/// Chaque réglage reconnu devient un nœud KDL racine complet dans
/// `im.settings`. Les valeurs numériques sont ramenées dans les bornes que
/// `Config::parse` accepte (`clamp`), pour que la configuration écrite
/// reste valide.
fn import_settings(d: &Plist, im: &mut Import) {
    if let Some(f) = d.str_of("FocusMode") {
        match f.to_ascii_lowercase().as_str() {
            "manual" | "clicktofocus" => im.settings.push("focus-mode \"click\"".into()),
            "sloppy" | "semiauto" | "auto" => im.settings.push("focus-mode \"sloppy\"".into()),
            other => im
                .skipped
                .push(format!("FocusMode = {other} : valeur inconnue")),
        }
    }
    // Entier d'une clé (les plists n'ont que des chaînes). `parse::<i64>()`
    // précise le type visé ; `.ok()` convertit l'échec de conversion en
    // `None` : une valeur illisible est ignorée.
    let int = |key: &str| d.str_of(key).and_then(|v| v.trim().parse::<i64>().ok());
    if let Some(ms) = int("RaiseDelay") {
        im.settings
            .push(format!("raise-delay {}", ms.clamp(0, 10_000)));
    }
    if let Some(px) = int("EdgeResistance") {
        im.settings
            .push(format!("edge-resistance {}", px.clamp(0, 64)));
    }
    // Bureaux liés : pousser une fenêtre au bord change de bureau.
    // Réglage formulé en négatif chez Window Maker : `DontLinkWorkspaces =
    // NO` veut dire « bureaux liés », traduit par un délai de 300 ms.
    if let Some(v) = d.str_of("DontLinkWorkspaces") {
        let linked = matches!(v.to_ascii_lowercase().as_str(), "no" | "n" | "false" | "0");
        im.settings.push(format!(
            "edge-workspace-delay {}",
            if linked { 300 } else { 0 }
        ));
    }
    if d.str_of("HotCorners").is_some() || d.get("HotCornerActions").is_some() {
        im.skipped.push(
            "coins actifs : leurs actions (commandes) ne sont pas reprises, à régler dans \
             hot-corners"
                .into(),
        );
    }
}

// --- WMRootMenu --------------------------------------------------------------

/// Découpe une commande à la manière de Window Maker (guillemets, `\`).
///
/// Petit automate : `quote` mémorise le guillemet ouvert (`"` ou `'`), et
/// `started` indique qu'un argument est en cours, ce qui permet de garder
/// un argument vide écrit `""`. Les blancs hors guillemets séparent les
/// arguments ; `\` protège le caractère suivant, y compris entre
/// guillemets.
pub fn split_command(cmd: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (_, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    started = true;
                }
            }
            // Fin d'argument. `std::mem::take` sort la chaîne de `cur` en
            // y laissant une chaîne vide : pas de copie, et `cur` reste
            // utilisable pour l'argument suivant.
            (None, c) if c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (_, c) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(cur);
    }
    args
}

/// Commande à lancer : découpée, ou confiée à `sh -c` si elle utilise le
/// shell (tubes, redirections, `||`…).
///
/// Waystep lance ses programmes directement, sans shell : une commande
/// comme `xosview || xload` ne fonctionnerait pas découpée en mots. Dès
/// qu'un caractère spécial du shell apparaît (ou pour un `SHEXEC`), on la
/// confie donc entière à `sh -c`.
fn command(cmd: &str, shell: bool) -> Vec<String> {
    let needs_shell = shell || cmd.contains(['|', '>', '<', '&', ';', '$', '`', '*', '~']);
    if needs_shell {
        vec!["sh".into(), "-c".into(), cmd.into()]
    } else {
        split_command(cmd)
    }
}

/// Une entrée du menu racine en KDL, `None` si elle n'a pas d'équivalent.
///
/// Dans `WMRootMenu`, une entrée est un tableau `("Titre", COMMANDE,
/// paramètre)`, éventuellement avec `SHORTCUT, "touche"` intercalé après le
/// titre ; un sous-menu est un tableau `("Titre", (entrée), (entrée)…)`.
/// `depth` règle l'indentation du KDL produit (quatre espaces par niveau).
/// La fonction est récursive pour les sous-menus.
fn menu_entry(item: &[Plist], depth: usize, im: &mut Import) -> Option<String> {
    let indent = "    ".repeat(depth);
    let title = item.first()?.as_str()?;
    // Sous-menu : le deuxième élément est une liste.
    if item.get(1).and_then(Plist::as_array).is_some() {
        let mut body = String::new();
        for child in &item[1..] {
            if let Some(child) = child.as_array() {
                if let Some(line) = menu_entry(child, depth + 1, im) {
                    body += &line;
                }
            }
        }
        return Some(format!(
            "{indent}submenu {} {{\n{body}{indent}}}\n",
            quote(title)
        ));
    }
    // Entrée simple. Le raccourci clavier propre à l'entrée n'est pas
    // repris : on saute `SHORTCUT` et sa touche (`get(2..)` donne une
    // tranche vide plutôt que de paniquer si l'entrée est tronquée).
    let mut rest = &item[1..];
    if rest.first().and_then(Plist::as_str) == Some("SHORTCUT") {
        rest = rest.get(2..).unwrap_or_default();
    }
    let kind = rest.first().and_then(Plist::as_str).unwrap_or_default();
    let param = rest.get(1).and_then(Plist::as_str);
    // Fermeture qui fabrique la ligne `item "Titre" { action; }`. Elle
    // masque volontairement le paramètre `item`, devenu inutile ici.
    let item = |action: String| Some(format!("{indent}item {} {{ {action}; }}\n", quote(title)));
    // Traduction selon la commande Window Maker. L'ordre des branches
    // compte : les commandes contenant `%` (saisie demandée à
    // l'utilisateur, sélection X11) sont écartées avant le cas général.
    match (kind, param) {
        ("EXEC" | "SHEXEC", Some(cmd)) if cmd.contains('%') => {
            im.skipped.push(format!(
                "menu « {title} » : « {cmd} » demande une saisie ou la sélection (%…)"
            ));
            None
        }
        ("EXEC", Some(cmd)) | ("SHEXEC", Some(cmd)) => {
            let args = command(cmd, kind == "SHEXEC");
            if args.is_empty() {
                return None;
            }
            let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
            item(format!("spawn {}", args.join(" ")))
        }
        ("EXIT" | "SHUTDOWN", _) => item("quit".into()),
        ("WORKSPACE_MENU", _) => Some(format!("{indent}workspaces\n")),
        ("WINDOWS_MENU", _) => Some(format!("{indent}windows\n")),
        (other, _) => {
            im.skipped
                .push(format!("menu « {title} » : {other} sans équivalent"));
            None
        }
    }
}

/// Traduit `WMRootMenu` en un nœud `menu` complet.
///
/// Le fichier contient soit le menu lui-même (un tableau dont le premier
/// élément est le titre), soit le chemin d'un autre fichier de menu. Un
/// menu au format historique (préprocesseur cpp) n'est pas lu : c'est
/// signalé dans le rapport, sans erreur.
fn import_menu(menu: &Plist, dir: &Path, im: &mut Import) -> Result<(), ConfigError> {
    // Étape 1 : obtenir la liste des entrées. `items.clone()` copie le
    // tableau pour que les deux branches du `match` donnent le même type
    // (un `Vec` possédé).
    let items = match menu {
        Plist::Array(items) => items.clone(),
        // Chemin vers un menu : liste de propriétés, ou ancien format (cpp).
        Plist::String(path) => {
            let path = path.replace("$HOME", &std::env::var("HOME").unwrap_or_default());
            let path = match path.strip_prefix("~/") {
                Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
                None if Path::new(&path).is_relative() => dir.join(&path),
                None => PathBuf::from(&path),
            };
            match std::fs::read_to_string(&path)
                .ok()
                .map(|t| plist::parse(&t))
            {
                Some(Ok(Plist::Array(items))) => {
                    im.read.push(path);
                    items
                }
                _ => {
                    im.skipped.push(format!(
                        "menu racine {} : seul le format liste de propriétés est lu",
                        path.display()
                    ));
                    return Ok(());
                }
            }
        }
        _ => return Ok(()),
    };
    // Étape 2 : titre puis entrées ; une entrée sans équivalent donne
    // `None`, remplacé par une chaîne vide (`unwrap_or_default`).
    let title = items
        .first()
        .and_then(Plist::as_str)
        .unwrap_or("Window Maker");
    let mut body = String::new();
    for item in items.iter().skip(1) {
        if let Some(item) = item.as_array() {
            body += &menu_entry(item, 1, im).unwrap_or_default();
        }
    }
    im.menu = Some(format!("menu {} {{\n{body}}}", quote(title)));
    Ok(())
}

// --- WMState -----------------------------------------------------------------

/// `xterm.XTerm` → (`xterm`, `XTerm`).
///
/// Window Maker identifie une application par « instance.classe » (les
/// deux parties de la propriété X11 `WM_CLASS`). Sans point, la classe est
/// vide.
fn split_name(name: &str) -> (&str, &str) {
    name.split_once('.').unwrap_or((name, ""))
}

/// Dock-app Window Maker (wmclock, wmcpuload…) plutôt qu'application ?
///
/// Heuristique : classe `DockApp`, ou instance et classe commençant toutes
/// deux par « wm ». Une dock-app occupe une tuile du dock où elle dessine
/// elle-même ; Waystep la lance au démarrage au lieu d'en faire un lanceur.
fn is_dockapp(name: &str) -> bool {
    let (instance, class) = split_name(name);
    class == "DockApp"
        || (instance.starts_with("wm") && class.to_ascii_lowercase().starts_with("wm"))
}

/// Traduit `WMState` : contenu du dock, puis bureaux et Clip.
///
/// Dans `WMState`, chaque icône du dock a une `Position` « colonne,ligne »
/// et la liste n'est pas forcément triée. On trie donc par ligne pour
/// retrouver l'ordre de haut en bas ; une icône sans position lisible va
/// en dernier (`i32::MAX`). Le tri (`sort_by_key`) est stable : à ligne
/// égale, l'ordre du fichier est conservé.
fn import_state(state: &Plist, im: &mut Import) {
    if let Some(apps) = state
        .get("Dock")
        .and_then(|d| d.get("Applications"))
        .and_then(Plist::as_array)
    {
        let mut placed: Vec<(i32, &Plist)> = apps
            .iter()
            .map(|a| {
                let row = a
                    .str_of("Position")
                    .and_then(|p| p.split(',').nth(1))
                    .and_then(|y| y.trim().parse().ok())
                    .unwrap_or(i32::MAX);
                (row, a)
            })
            .collect();
        placed.sort_by_key(|(row, _)| *row);
        let (launchers, dockapps) = parse_apps(placed.into_iter().map(|(_, a)| a), im);
        im.launchers = Some(launchers);
        im.dockapps = Some(dockapps);
    }
    import_workspaces(state, im);
}

/// Lanceurs et dock-apps d'une liste `Applications` (dock, Clip).
///
/// Générique sur la source : `impl Iterator<Item = &'a Plist>` accepte
/// tout itérateur d'emprunts de `Plist` (la liste triée du dock comme la
/// liste brute d'un Clip), sans imposer un type de collection. `'a` relie
/// la durée de vie de ces emprunts à leur source. Le résultat est un
/// couple (lanceurs, dock-apps). Effet de bord : les applications marquées
/// `AutoLaunch` sont ajoutées à `im.autostart`.
fn parse_apps<'a>(
    apps: impl Iterator<Item = &'a Plist>,
    im: &mut Import,
) -> (Vec<Launcher>, Vec<Vec<String>>) {
    let (mut launchers, mut dockapps) = (Vec::new(), Vec::new());
    for app in apps {
        let name = app.str_of("Name").unwrap_or_default();
        let Some(cmd) = app.str_of("Command").map(str::trim) else {
            continue;
        };
        // Logo du dock (WPrefs) et entrées sans commande.
        if cmd.is_empty() || cmd == "-" || cmd.starts_with('#') || name.starts_with("Logo.") {
            continue;
        }
        let args = command(cmd, false);
        if args.is_empty() {
            continue;
        }
        if is_dockapp(name) {
            dockapps.push(args);
            continue;
        }
        if app.bool_of("AutoLaunch") {
            im.autostart.push(args.clone());
        }
        // Identifiant des fenêtres : la classe X11 de préférence, sinon
        // l'instance, sinon rien (Waystep prendra le nom du programme).
        let (instance, class) = split_name(name);
        launchers.push(Launcher {
            command: args,
            icon: None,
            app_id: [class, instance]
                .into_iter()
                .find(|s| !s.is_empty())
                .map(str::to_owned),
            drawer: None,
        });
    }
    (launchers, dockapps)
}

/// Noms des bureaux et contenu du Clip de chacun (`Workspaces` de
/// `WMState`).
///
/// Le Clip est l'icône à trombone de Window Maker qui retient des appicons
/// propres à chaque bureau. On garde une liste par bureau, même vide, pour
/// conserver la correspondance indice ↔ bureau ; rien n'est retenu si
/// tous les Clips sont vides.
fn import_workspaces(state: &Plist, im: &mut Import) {
    if let Some(ws) = state.get("Workspaces").and_then(Plist::as_array) {
        let names: Vec<String> = ws
            .iter()
            .filter_map(|w| w.str_of("Name").map(str::to_owned))
            .collect();
        if !names.is_empty() {
            im.workspaces = Some(names);
        }
        let clip: Vec<Vec<Launcher>> = ws
            .iter()
            .map(|w| {
                let apps = w
                    .get("Clip")
                    .and_then(|c| c.get("Applications"))
                    .and_then(Plist::as_array)
                    .unwrap_or_default();
                // Pas de dock-app dans le Clip de Waystep.
                parse_apps(apps.iter(), im).0
            })
            .collect();
        if clip.iter().any(|c| !c.is_empty()) {
            im.clip = Some(clip);
        }
    }
}

impl Import {
    /// Rien à écrire ?
    ///
    /// `dockapps` et `autostart` ne sont pas testés : ils ne sont remplis
    /// qu'en même temps que `launchers` ou `clip`.
    pub fn is_empty(&self) -> bool {
        self.placement.is_none()
            && self.binds.is_empty()
            && self.menu.is_none()
            && self.workspaces.is_none()
            && self.launchers.is_none()
            && self.clip.is_none()
            && self.settings.is_empty()
    }

    /// Écrit l'import dans la configuration (`editor`) et l'état (`state`).
    ///
    /// Tout se passe en mémoire : l'appelant décide ensuite d'enregistrer
    /// (`editor.save()`, `state.save(…)`) ou seulement d'afficher le
    /// résultat. Chaque réglage remplace son équivalent dans la
    /// configuration ; ce que Window Maker ne fournissait pas reste
    /// intact. Le dock et le Clip vont dans l'état, qui prime sur la
    /// configuration pour ces deux éléments. Les programmes lancés au
    /// démarrage sont repérés par leur programme (`cmd[0]`) : relancer
    /// l'import remplace le nœud `autostart` correspondant au lieu d'en
    /// ajouter un second.
    pub fn apply(&self, editor: &mut ConfigEditor, state: &mut State) -> Result<(), ConfigError> {
        if let Some(p) = self.placement {
            editor.set_placement(p)?;
        }
        for (combo, action) in &self.binds {
            editor.set_bind(combo, action)?;
        }
        for s in &self.settings {
            editor.put_node(None, s)?;
        }
        if let Some(c) = &self.clip {
            state.clip = c.clone();
        }
        if let Some(menu) = &self.menu {
            editor.put_node(None, menu)?;
        }
        if let Some(names) = &self.workspaces {
            editor.set_workspaces(names)?;
        }
        for cmd in &self.autostart {
            let args: Vec<String> = cmd.iter().map(|a| quote(a)).collect();
            editor.put_node(Some(&cmd[0]), &format!("autostart {}", args.join(" ")))?;
        }
        if let Some(l) = &self.launchers {
            state.dock = Some(l.clone());
        }
        if let Some(d) = &self.dockapps {
            state.dockapps = Some(d.clone());
        }
        Ok(())
    }

    /// Rapport lisible.
    ///
    /// Affiché par `waystep import-wmaker` : fichiers lus, ce qui a été
    /// repris, puis ce qui ne l'a pas été et pourquoi (ligne « non repris »).
    pub fn report(&self) -> String {
        let mut r = String::new();
        for p in &self.read {
            r += &format!("lu : {}\n", p.display());
        }
        if self.placement.is_some() {
            r += "placement des fenêtres repris\n";
        }
        if !self.binds.is_empty() {
            r += &format!("{} raccourci(s) repris\n", self.binds.len());
        }
        for s in &self.settings {
            r += &format!("réglage : {s}\n");
        }
        if let Some(c) = &self.clip {
            r += &format!(
                "Clip : {} icône(s) retenue(s)\n",
                c.iter().map(Vec::len).sum::<usize>()
            );
        }
        if self.menu.is_some() {
            r += "menu racine repris\n";
        }
        if let Some(w) = &self.workspaces {
            r += &format!("{} bureau(x) : {}\n", w.len(), w.join(", "));
        }
        if let Some(l) = &self.launchers {
            r += &format!("dock : {} lanceur(s)", l.len());
            if let Some(d) = &self.dockapps {
                r += &format!(", {} dock-app(s)", d.len());
            }
            r += "\n";
        }
        if !self.autostart.is_empty() {
            r += &format!(
                "{} programme(s) lancé(s) au démarrage\n",
                self.autostart.len()
            );
        }
        r += "thèmes (.themed, styles) : pas encore pris en charge par Waystep\n";
        for s in &self.skipped {
            r += &format!("non repris : {s}\n");
        }
        r
    }
}

// Tests de l'import : conversions élémentaires, puis import complet d'un
// dossier GNUstep factice, appliqué à une configuration et relu.
#[cfg(test)]
mod tests {
    use super::*;

    /// Crée un dossier temporaire contenant les fichiers donnés (nom,
    /// contenu). Le nom inclut le numéro de processus pour ne pas entrer en
    /// collision avec une autre exécution des tests.
    fn dir_with(files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "waystep-wmaker-{}-{}",
            std::process::id(),
            files.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    /// Conversion des combinaisons (modificateur sans équivalent refusé),
    /// découpage d'une commande avec guillemets simples et doubles, passage
    /// par `sh -c` pour `||`, raccourcis numérotés reconnus au-delà de 9.
    #[test]
    fn combos_and_commands() {
        assert_eq!(
            convert_combo("Mod1+Control+Right").as_deref(),
            Some("Alt+Ctrl+Right")
        );
        assert_eq!(
            convert_combo("Mod4+Return").as_deref(),
            Some("Super+Return")
        );
        assert_eq!(convert_combo("F12").as_deref(), Some("F12"));
        assert_eq!(convert_combo("Mod5+a"), None);
        assert_eq!(
            split_command(r###"xterm -T "Mon terminal" -e 'top -d 1'"###),
            ["xterm", "-T", "Mon terminal", "-e", "top -d 1"]
        );
        assert_eq!(command("xosview || xload", false)[0], "sh");
        assert_eq!(
            bind_action("Workspace10Key").as_deref(),
            Some("workspace 10")
        );
        assert_eq!(
            bind_action("MoveToWorkspace3Key").as_deref(),
            Some("move-to-workspace 3")
        );
        assert_eq!(bind_action("RootMenuKey"), None);
    }

    /// Import de bout en bout. Le dossier contient les trois fichiers, avec
    /// des cas à écarter (raccourci `None`, action sans équivalent, saisie
    /// `%a`, `INFO_PANEL`), un dock non trié avec logo, dock-app et
    /// `AutoLaunch`, et un Clip sur le second bureau seulement. On vérifie
    /// l'`Import` obtenu, puis la configuration et l'état après `apply`,
    /// et enfin que `save` accepte le résultat.
    #[test]
    fn full_import() {
        let dir = dir_with(&[
            (
                "WindowMaker",
                r###"{ WindowPlacement = cascade; ModifierKey = Mod1; FocusMode = Sloppy;
                     RaiseDelay = 200; EdgeResistance = 30; DontLinkWorkspaces = NO;
                     NextWorkspaceKey = "Mod1+Control+Right"; Workspace1Key = "Mod1+1";
                     RootMenuKey = F12; CloseKey = None; }"###,
            ),
            (
                "WMRootMenu",
                r###"("Applications",
                     ("Terminal X", EXEC, "xterm -sb"),
                     ("Démarrer...", SHEXEC, "%a(Démarrer)"),
                     ("Charge", SHORTCUT, "Mod1+L", SHEXEC, "xosview || xload"),
                     ("Bureau", WORKSPACE_MENU),
                     ("Infos", ("Panneau", INFO_PANEL), ("Top", EXEC, "xterm -e top")),
                     ("Quitter", EXIT))"###,
            ),
            (
                "WMState",
                r###"{ Dock = { Applications = (
                      { Command = "#wprefs#"; Name = Logo.WMDock; Position = "0,0"; },
                      { Command = "firefox"; Name = Navigator.firefox; Position = "0,2"; AutoLaunch = Yes; },
                      { Command = xterm; Name = xterm.XTerm; Position = "0,1"; },
                      { Command = "wmcpuload -bl"; Name = wmcpuload.DockApp; Position = "0,3"; }
                    ); };
                    Workspaces = ( { Name = "Main"; }, { Name = Web; Clip = { Applications = ( { Command = x; } ); }; } ); }"###,
            ),
        ]);
        let im = import(&dir).unwrap();
        assert_eq!(im.placement, Some(Placement::Cascade));
        assert!(im
            .binds
            .contains(&("Alt+Ctrl+Right".into(), "workspace-next".into())));
        assert!(im.binds.contains(&("Alt+1".into(), "workspace 1".into())));
        assert_eq!(im.binds.len(), 2);
        let launchers = im.launchers.clone().unwrap();
        assert_eq!(launchers[0].command, ["xterm"]);
        assert_eq!(launchers[0].app_id.as_deref(), Some("XTerm"));
        assert_eq!(launchers[1].command, ["firefox"]);
        assert_eq!(
            im.dockapps.clone().unwrap(),
            [vec!["wmcpuload".to_owned(), "-bl".into()]]
        );
        assert_eq!(im.autostart, [vec!["firefox".to_owned()]]);
        assert_eq!(im.workspaces.clone().unwrap(), ["Main", "Web"]);
        assert!(im.skipped.iter().any(|s| s.contains("INFO_PANEL")));
        assert!(im.skipped.iter().any(|s| s.contains("%")));
        let clip = im.clip.clone().unwrap();
        assert!(clip[0].is_empty());
        assert_eq!(clip[1][0].command, ["x"]);

        // Écrit dans une configuration existante : le résultat se relit.
        let mut editor = ConfigEditor::open(&dir.join("waystep.kdl")).unwrap();
        let mut state = State::default();
        im.apply(&mut editor, &mut state).unwrap();
        let config = editor.config().unwrap();
        assert_eq!(config.placement, Placement::Cascade);
        assert_eq!(config.focus_mode, crate::FocusMode::Sloppy);
        assert_eq!(config.raise_delay, 200);
        assert_eq!(config.edge_resistance, 30);
        assert_eq!(config.edge_workspace_delay, 300);
        assert_eq!(state.clip[1].len(), 1);
        assert_eq!(config.menu.title, "Applications");
        assert_eq!(config.workspaces.len(), 2);
        assert_eq!(config.autostart, [vec!["firefox".to_owned()]]);
        let text = editor.text();
        assert!(text.contains(r#"spawn sh -c "xosview || xload""#), "{text}");
        assert!(text.contains("item Quitter { quit; }"), "{text}");
        assert_eq!(state.dock.unwrap().len(), 2);
        editor.save().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
