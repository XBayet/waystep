// SPDX-License-Identifier: GPL-3.0-or-later
//! Modification du fichier de configuration par programme (outil de
//! préférences), en gardant les commentaires et la mise en forme de ce que
//! l'on ne touche pas.

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlValue};

use crate::{
    Config, ConfigError, Keyboard, Language, Launcher, Locale, OutputConfig, OutputTransform,
    Placement, DEFAULT_CONFIG,
};

/// Valeur KDL d'une chaîne, guillemets et échappements compris.
pub fn quote(s: &str) -> String {
    KdlValue::String(s.to_owned()).to_string()
}

fn transform_name(t: OutputTransform) -> &'static str {
    match t {
        OutputTransform::Normal => "normal",
        OutputTransform::Rotate90 => "90",
        OutputTransform::Rotate180 => "180",
        OutputTransform::Rotate270 => "270",
        OutputTransform::Flipped => "flipped",
        OutputTransform::Flipped90 => "flipped-90",
        OutputTransform::Flipped180 => "flipped-180",
        OutputTransform::Flipped270 => "flipped-270",
    }
}

/// Fichier de configuration ouvert en modification.
pub struct ConfigEditor {
    doc: KdlDocument,
    path: PathBuf,
}

impl ConfigEditor {
    /// Ouvre le fichier ; s'il n'existe pas, part de la configuration par
    /// défaut (commentée), qui sera écrite à l'enregistrement.
    pub fn open(path: &Path) -> Result<Self, ConfigError> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG.to_owned(),
            Err(source) => {
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source,
                })
            }
        };
        Ok(ConfigEditor {
            doc: text.parse()?,
            path: path.to_owned(),
        })
    }

    /// Ouvre le fichier de l'utilisateur (~/.config/waystep/waystep.kdl).
    pub fn open_user() -> Result<Self, ConfigError> {
        let path = Config::user_path().ok_or_else(|| ConfigError::Io {
            path: PathBuf::from("~/.config/waystep/waystep.kdl"),
            source: std::io::Error::other("ni XDG_CONFIG_HOME ni HOME"),
        })?;
        Self::open(&path)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// Configuration telle qu'elle serait chargée.
    pub fn config(&self) -> Result<Config, ConfigError> {
        Config::parse(&self.text())
    }

    /// Remplace le nœud racine `name` dont le premier argument vaut
    /// `first_arg` (ou le premier nœud `name` si `None`) par le KDL `snippet`
    /// (un seul nœud) ; l'ajoute à la fin s'il n'existe pas. Les commentaires
    /// qui précédaient l'ancien nœud sont gardés.
    fn put(
        &mut self,
        name: &str,
        first_arg: Option<&str>,
        snippet: &str,
    ) -> Result<(), ConfigError> {
        let parsed: KdlDocument = snippet.parse()?;
        let mut node = parsed
            .nodes()
            .first()
            .cloned()
            .expect("fragment KDL d'un seul nœud");
        let index = self.find(name, first_arg);
        let nodes = self.doc.nodes_mut();
        match index {
            Some(i) => {
                // Le nouveau nœud reprend ce qui entourait l'ancien : les
                // commentaires qui le précèdent et sa fin de ligne (sinon le
                // nœud suivant se collerait à lui).
                let old = nodes[i]
                    .format()
                    .map(|f| (f.leading.clone(), f.terminator.clone()));
                if let (Some((leading, terminator)), Some(f)) = (old, node.format_mut()) {
                    f.leading = leading;
                    f.terminator = if terminator.is_empty() {
                        "\n".into()
                    } else {
                        terminator
                    };
                }
                nodes[i] = node;
            }
            None => {
                if let Some(f) = node.format_mut() {
                    f.leading = "\n".into();
                }
                nodes.push(node);
            }
        }
        Ok(())
    }

    fn find(&self, name: &str, first_arg: Option<&str>) -> Option<usize> {
        // Le dernier nœud du nom : c'est lui que la lecture retient.
        self.doc.nodes().iter().rposition(|n| {
            n.name().value() == name
                && first_arg.is_none_or(|a| {
                    matches!(n.entries().first().map(|e| e.value()), Some(KdlValue::String(s)) if s == a)
                })
        })
    }

    /// Supprime le nœud racine `name` (celui dont le premier argument vaut
    /// `first_arg`, si donné).
    pub fn remove(&mut self, name: &str, first_arg: Option<&str>) {
        if let Some(i) = self.find(name, first_arg) {
            self.doc.nodes_mut().remove(i);
        }
    }

    /// Remplace (ou ajoute) un nœud racine entier, écrit en KDL : `menu`
    /// complet, `autostart "prog"`… `first_arg` distingue les nœuds répétés.
    pub fn put_node(&mut self, first_arg: Option<&str>, snippet: &str) -> Result<(), ConfigError> {
        let parsed: KdlDocument = snippet.parse()?;
        let name = parsed
            .nodes()
            .first()
            .map(|n| n.name().value().to_owned())
            .ok_or_else(|| crate::invalid("fragment", "un nœud KDL est attendu"))?;
        self.put(&name, first_arg, snippet)
    }

    /// Raccourci `combo` → `action` (KDL d'une action, `workspace 2`) dans
    /// le bloc `binds`, remplaçant celui de même combinaison ; les autres
    /// raccourcis et les commentaires restent.
    pub fn set_bind(&mut self, combo: &str, action: &str) -> Result<(), ConfigError> {
        let snippet = format!("{} {{ {action}; }}", quote(combo));
        self.set_child("binds", combo, Some(&snippet))
    }

    /// Entier racine : `raise-delay 300`.
    pub fn set_int(&mut self, name: &str, value: i64) -> Result<(), ConfigError> {
        self.put(name, None, &format!("{name} {value}"))
    }

    /// Coin actif `corner` (`top-left`…) → action KDL, ou aucun.
    pub fn set_hot_corner(
        &mut self,
        corner: &str,
        action: Option<&str>,
    ) -> Result<(), ConfigError> {
        let snippet = action.map(|a| format!("{corner} {{ {a}; }}"));
        self.set_child("hot-corners", corner, snippet.as_deref())
    }

    /// Délai des coins actifs (ms).
    pub fn set_hot_corner_delay(&mut self, ms: u32) -> Result<(), ConfigError> {
        self.set_child("hot-corners", "delay", Some(&format!("delay {ms}")))
    }

    /// Enfant `child` du bloc racine `block` remplacé par `snippet` (ou
    /// retiré) ; les autres enfants et les commentaires restent.
    fn set_child(
        &mut self,
        block: &str,
        child: &str,
        snippet: Option<&str>,
    ) -> Result<(), ConfigError> {
        let mut bind = match snippet {
            Some(s) => {
                let parsed: KdlDocument = s.parse()?;
                Some(parsed.nodes()[0].clone())
            }
            None => None,
        };
        if self.find(block, None).is_none() {
            if bind.is_none() {
                return Ok(());
            }
            self.put(block, None, &format!("{block} {{\n}}"))?;
        }
        let i = self.find(block, None).expect("bloc présent");
        let binds = &mut self.doc.nodes_mut()[i];
        let children = binds.ensure_children();
        let nodes = children.nodes_mut();
        let Some(mut bind) = bind.take() else {
            nodes.retain(|n| n.name().value() != child);
            return Ok(());
        };
        if let Some(f) = bind.format_mut() {
            f.leading = "    ".into();
            f.terminator = "\n".into();
        }
        // Le dernier raccourci existant passe à la ligne avant le nouveau.
        if let Some(f) = nodes.last_mut().and_then(|n| n.format_mut()) {
            if !f.terminator.contains('\n') {
                f.terminator = "\n".into();
            }
        }
        match nodes.iter().position(|n| n.name().value() == child) {
            Some(j) => {
                if let (Some(old), Some(f)) = (nodes[j].format().cloned(), bind.format_mut()) {
                    f.leading = old.leading;
                    f.terminator = old.terminator;
                }
                nodes[j] = bind;
            }
            None => nodes.push(bind),
        }
        Ok(())
    }

    /// Nœud racine à arguments chaînes : `terminal "foot" "-e"`, `icon-theme "Papirus"`.
    pub fn set_strings(&mut self, name: &str, args: &[String]) -> Result<(), ConfigError> {
        let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
        self.put(name, None, &format!("{name} {}", args.join(" ")))
    }

    pub fn set_bool(&mut self, name: &str, value: bool) -> Result<(), ConfigError> {
        self.put(
            name,
            None,
            &format!("{name} {}", if value { "#true" } else { "#false" }),
        )
    }

    pub fn set_placement(&mut self, p: Placement) -> Result<(), ConfigError> {
        let v = match p {
            Placement::Smart => "smart",
            Placement::Cascade => "cascade",
            Placement::Center => "center",
        };
        self.set_strings("placement", &[v.to_owned()])
    }

    pub fn set_workspaces(&mut self, names: &[String]) -> Result<(), ConfigError> {
        self.set_strings("workspaces", names)
    }

    pub fn set_keyboard(&mut self, k: &Keyboard) -> Result<(), ConfigError> {
        let mut body = String::new();
        if !k.layout.is_empty() {
            body += &format!("    layout {}\n", quote(&k.layout));
        }
        if !k.variant.is_empty() {
            body += &format!("    variant {}\n", quote(&k.variant));
        }
        if let Some(o) = k.options.as_deref().filter(|o| !o.is_empty()) {
            body += &format!("    options {}\n", quote(o));
        }
        body += &format!(
            "    repeat-delay {}\n    repeat-rate {}\n",
            k.repeat_delay, k.repeat_rate
        );
        self.put("keyboard", None, &format!("keyboard {{\n{body}}}"))
    }

    /// Réglages d'une sortie (remplace ceux qui existaient).
    pub fn set_output(&mut self, o: &OutputConfig) -> Result<(), ConfigError> {
        let mut body = String::new();
        if let Some(m) = o.mode {
            let refresh = if m.refresh_mhz > 0 {
                format!("@{}", m.refresh_mhz as f64 / 1000.0)
            } else {
                String::new()
            };
            body += &format!("    mode \"{}x{}{refresh}\"\n", m.width, m.height);
        }
        if let Some(s) = o.scale {
            body += &format!("    scale {s:?}\n");
        }
        if let Some(t) = o.transform {
            body += &format!("    transform \"{}\"\n", transform_name(t));
        }
        if let Some((x, y)) = o.position {
            body += &format!("    position x={x} y={y}\n");
        }
        if body.is_empty() {
            self.remove("output", Some(&o.name));
            return Ok(());
        }
        self.put(
            "output",
            Some(&o.name),
            &format!("output {} {{\n{body}}}", quote(&o.name)),
        )
    }

    /// Langue de l'interface de Waystep.
    pub fn set_language(&mut self, l: Language) -> Result<(), ConfigError> {
        let v = match l {
            Language::Auto => "auto",
            Language::Fr => "fr",
            Language::En => "en",
            Language::De => "de",
            Language::It => "it",
            Language::Es => "es",
            Language::Pt => "pt",
        };
        self.set_strings("language", &[v.to_owned()])
    }

    /// Locale des programmes lancés (LANG, LC_TIME…).
    pub fn set_locale(&mut self, locale: &Locale) -> Result<(), ConfigError> {
        let body: String = Locale::KEYS
            .iter()
            .filter_map(|k| locale.get(k).map(|v| format!("    {k} {}\n", quote(v))))
            .collect();
        if body.is_empty() {
            self.remove("locale", None);
            return Ok(());
        }
        self.put("locale", None, &format!("locale {{\n{body}}}"))
    }

    /// Lanceurs et dock-apps du dock.
    pub fn set_dock(
        &mut self,
        launchers: &[Launcher],
        dockapps: &[Vec<String>],
    ) -> Result<(), ConfigError> {
        self.put("dock", None, &dock_node(launchers, dockapps))
    }

    /// Vérifie puis écrit le fichier (remplacement atomique).
    pub fn save(&self) -> Result<(), ConfigError> {
        let mut text = self.text();
        Config::parse(&text)?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        write_atomic(&self.path, &text)
    }
}

/// Remplace `path` par `text` sans jamais laisser un fichier à moitié écrit :
/// fichier temporaire propre au processus, `fsync`, puis renommage. Un lien
/// symbolique (dotfiles) est suivi, sa cible remplacée ; les droits du
/// fichier existant sont conservés.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), ConfigError> {
    use std::io::Write;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let io = |source| ConfigError::Io {
        path: target.clone(),
        source,
    };
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        if let Ok(meta) = std::fs::metadata(&target) {
            file.set_permissions(meta.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(io)
}

/// Nœud `dock { launcher …; dockapp …; }` (configuration et state.kdl).
pub(crate) fn dock_node(launchers: &[Launcher], dockapps: &[Vec<String>]) -> String {
    let mut body = String::new();
    for l in launchers {
        body += &launcher_line(l, "    ");
    }
    for d in dockapps {
        let args: Vec<String> = d.iter().map(|a| quote(a)).collect();
        body += &format!("    dockapp {}\n", args.join(" "));
    }
    format!("dock {{\n{body}}}")
}

/// `launcher …` ou `drawer "nom" { … }`, indenté par `indent`.
pub(crate) fn launcher_line(l: &Launcher, indent: &str) -> String {
    let mut props = String::new();
    if let Some(i) = &l.icon {
        props += &format!(" icon={}", quote(i));
    }
    if let Some(a) = &l.app_id {
        props += &format!(" app-id={}", quote(a));
    }
    if let Some(d) = &l.drawer {
        let mut inner = String::new();
        for item in &d.items {
            inner += &launcher_line(item, &format!("{indent}    "));
        }
        return format!(
            "{indent}drawer {}{props} {{\n{inner}{indent}}}\n",
            quote(&d.name)
        );
    }
    let args: Vec<String> = l.command.iter().map(|a| quote(a)).collect();
    format!("{indent}launcher {}{props}\n", args.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputMode;

    fn editor(text: &str) -> ConfigEditor {
        ConfigEditor {
            doc: text.parse().unwrap(),
            path: PathBuf::from("/nonexistent"),
        }
    }

    #[test]
    fn keeps_comments_and_replaces_in_place() {
        let mut e = editor(
            "// mon terminal\nterminal \"foot\"\n\n// mes écrans\noutput \"DP-1\" { scale 2.0; }\n",
        );
        e.set_strings("terminal", &["alacritty".into()]).unwrap();
        e.set_output(&OutputConfig {
            name: "DP-1".into(),
            scale: Some(1.5),
            mode: Some(OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 59_950,
            }),
            transform: Some(OutputTransform::Rotate90),
            position: Some((0, 0)),
        })
        .unwrap();
        let text = e.text();
        assert!(text.contains("// mon terminal\nterminal"), "{text}");
        assert!(text.contains("// mes écrans\noutput"), "{text}");
        let c = e.config().unwrap();
        assert_eq!(c.terminal, ["alacritty"]);
        let dp = c.output("DP-1").unwrap();
        assert_eq!(dp.scale, Some(1.5));
        assert_eq!(dp.transform, Some(OutputTransform::Rotate90));
        assert_eq!(dp.mode.unwrap().refresh_mhz, 59_950);
    }

    #[test]
    fn atomic_write_keeps_symlink_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-atomic-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dots")).unwrap();
        let real = dir.join("dots/waystep.kdl");
        std::fs::write(&real, "terminal \"a\"\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("waystep.kdl");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, "terminal \"b\"\n").unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "terminal \"b\"\n");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_dir(dir.join("dots")).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hot_corners_and_ints() {
        let mut e = editor("terminal \"foot\"\n");
        e.set_hot_corner("top-left", Some("workspace-next"))
            .unwrap();
        e.set_hot_corner("bottom-right", Some("spawn \"foot\""))
            .unwrap();
        e.set_hot_corner_delay(400).unwrap();
        e.set_int("raise-delay", 250).unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.hot_corners.delay, 400);
        assert_eq!(c.hot_corners.actions[0], Some(crate::Action::WorkspaceNext));
        assert!(c.hot_corners.actions[3].is_some());
        assert_eq!(c.raise_delay, 250);
        e.set_hot_corner("top-left", None).unwrap();
        assert!(e.config().unwrap().hot_corners.actions[0].is_none());
        // Retirer d'un bloc absent : rien à faire.
        let mut e = editor("");
        e.set_hot_corner("top-left", None).unwrap();
        assert!(!e.text().contains("hot-corners"));
    }

    #[test]
    fn binds_are_merged() {
        let mut e = editor("// mes raccourcis\nbinds {\n    \"Super+Q\" { close; }\n    \"Alt+1\" { workspace 3; }\n}\n");
        e.set_bind("Alt+1", "workspace 1").unwrap();
        e.set_bind("Alt+Ctrl+Right", "workspace-next").unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.binds.len(), 3);
        assert!(e.text().contains("// mes raccourcis"));
        assert!(
            e.text()
                .contains("    Alt+Ctrl+Right { workspace-next; }\n}"),
            "{}",
            e.text()
        );
        assert!(c
            .binds
            .iter()
            .any(|b| b.action == crate::Action::Workspace(0)));
        let mut e = editor("terminal \"foot\"\n");
        e.set_bind("Super+M", "miniaturize").unwrap();
        assert_eq!(e.config().unwrap().binds.len(), 1);
        e.put_node(None, "menu \"WM\" {\n    workspaces\n}")
            .unwrap();
        assert_eq!(e.config().unwrap().menu.title, "WM");
    }

    #[test]
    fn adjacent_nodes_stay_separate() {
        let mut e = editor("xwayland #false\nedge-snapping #true\nterminal \"foot\"\n");
        e.set_bool("xwayland", true).unwrap();
        e.set_bool("edge-snapping", false).unwrap();
        let c = e.config().unwrap();
        assert!(c.xwayland);
        assert!(!c.edge_snapping);
        assert_eq!(c.terminal, ["foot"]);
        // Nœuds en double : la lecture retient le dernier, l'édition aussi.
        let mut e = editor("terminal \"a\"\nterminal \"b\"\n");
        e.set_strings("terminal", &["c".into()]).unwrap();
        assert_eq!(e.config().unwrap().terminal, ["c"]);
    }

    #[test]
    fn adds_missing_nodes() {
        let mut e = editor("terminal \"foot\"\n");
        e.set_keyboard(&Keyboard {
            layout: "fr".into(),
            variant: "oss".into(),
            options: Some("compose:ralt".into()),
            repeat_delay: 300,
            repeat_rate: 40,
        })
        .unwrap();
        let mut locale = Locale::default();
        locale.set("lang", Some("fr_FR.UTF-8".into()));
        locale.set("paper", Some("fr_FR.UTF-8".into()));
        e.set_locale(&locale).unwrap();
        e.set_language(Language::En).unwrap();
        e.set_workspaces(&["Un".into(), "Deux".into()]).unwrap();
        e.set_bool("xwayland", false).unwrap();
        e.set_placement(Placement::Center).unwrap();
        e.set_dock(
            &[Launcher {
                app_id: None,
                command: vec!["firefox".into(), "--new-window".into()],
                icon: Some("firefox".into()),
                drawer: None,
            }],
            &[vec!["waystep-clock".into()]],
        )
        .unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.keyboard.layout, "fr");
        assert_eq!(c.keyboard.repeat_rate, 40);
        assert_eq!(
            c.locale.variables(),
            [("LANG", "fr_FR.UTF-8"), ("LC_PAPER", "fr_FR.UTF-8")]
        );
        assert_eq!(c.language, Language::En);
        assert_eq!(c.workspaces, ["Un", "Deux"]);
        assert!(!c.xwayland);
        assert_eq!(c.placement, Placement::Center);
        assert_eq!(c.dock[0].command, ["firefox", "--new-window"]);
        assert_eq!(c.dockapps, [vec!["waystep-clock".to_owned()]]);
        // Supprimer les réglages d'une sortie.
        e.set_output(&OutputConfig {
            name: "X".into(),
            scale: Some(2.0),
            mode: None,
            transform: None,
            position: None,
        })
        .unwrap();
        assert!(e.config().unwrap().output("X").is_some());
        e.set_output(&OutputConfig {
            name: "X".into(),
            scale: None,
            mode: None,
            transform: None,
            position: None,
        })
        .unwrap();
        assert!(e.config().unwrap().output("X").is_none());
    }

    #[test]
    fn quoting_survives_special_characters() {
        let mut e = editor("");
        e.set_strings(
            "terminal",
            &["sh".into(), "-c".into(), "echo \"a\\b\"".into()],
        )
        .unwrap();
        assert_eq!(e.config().unwrap().terminal[2], "echo \"a\\b\"");
    }

    #[test]
    fn save_writes_valid_file() {
        let dir = std::env::temp_dir().join(format!("waystep-edit-{}", std::process::id()));
        let path = dir.join("sub/waystep.kdl");
        let mut e = ConfigEditor::open(&path).unwrap();
        // Fichier absent : on part de la configuration par défaut.
        assert_eq!(e.config().unwrap().workspaces.len(), 4);
        e.set_workspaces(&["A".into()]).unwrap();
        e.save().unwrap();
        assert_eq!(Config::load_from(&path).unwrap().workspaces, ["A"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
