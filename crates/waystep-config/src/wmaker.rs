// SPDX-License-Identifier: GPL-3.0-or-later
//! Import des réglages de Window Maker (`~/GNUstep/Defaults`) :
//!
//! - `WindowMaker` : placement des fenêtres, raccourcis clavier ;
//! - `WMRootMenu` : menu racine (format liste de propriétés) ;
//! - `WMState` : contenu du dock, noms des bureaux.
//!
//! Lecture seule : les fichiers de Window Maker ne sont jamais modifiés. Ce
//! qui n'a pas d'équivalent dans Waystep est listé dans le rapport.

use std::path::{Path, PathBuf};

use crate::{
    edit::quote,
    plist::{self, Plist},
    ConfigEditor, ConfigError, Launcher, Placement, State,
};

/// Ce que l'import a trouvé, prêt à écrire.
#[derive(Debug, Default)]
pub struct Import {
    pub placement: Option<Placement>,
    /// (combinaison, action KDL).
    pub binds: Vec<(String, String)>,
    /// Nœud `menu` complet.
    pub menu: Option<String>,
    pub workspaces: Option<Vec<String>>,
    pub launchers: Option<Vec<Launcher>>,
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
pub fn defaults_dir() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("GNUSTEP_USER_ROOT").filter(|r| !r.is_empty()) {
        return Some(PathBuf::from(root).join("Defaults"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("GNUstep/Defaults"))
}

/// Y a-t-il des réglages Window Maker à importer dans `dir` ?
pub fn present(dir: &Path) -> bool {
    ["WindowMaker", "WMRootMenu", "WMState"]
        .iter()
        .any(|f| dir.join(f).is_file())
}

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
pub fn convert_combo(wm: &str) -> Option<String> {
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

fn import_defaults(d: &Plist, im: &mut Import) {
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
fn command(cmd: &str, shell: bool) -> Vec<String> {
    let needs_shell = shell || cmd.contains(['|', '>', '<', '&', ';', '$', '`', '*', '~']);
    if needs_shell {
        vec!["sh".into(), "-c".into(), cmd.into()]
    } else {
        split_command(cmd)
    }
}

/// Une entrée du menu racine en KDL, `None` si elle n'a pas d'équivalent.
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
    let mut rest = &item[1..];
    if rest.first().and_then(Plist::as_str) == Some("SHORTCUT") {
        rest = rest.get(2..).unwrap_or_default();
    }
    let kind = rest.first().and_then(Plist::as_str).unwrap_or_default();
    let param = rest.get(1).and_then(Plist::as_str);
    let item = |action: String| Some(format!("{indent}item {} {{ {action}; }}\n", quote(title)));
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

fn import_menu(menu: &Plist, dir: &Path, im: &mut Import) -> Result<(), ConfigError> {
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
fn split_name(name: &str) -> (&str, &str) {
    name.split_once('.').unwrap_or((name, ""))
}

/// Dock-app Window Maker (wmclock, wmcpuload…) plutôt qu'application ?
fn is_dockapp(name: &str) -> bool {
    let (instance, class) = split_name(name);
    class == "DockApp"
        || (instance.starts_with("wm") && class.to_ascii_lowercase().starts_with("wm"))
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
