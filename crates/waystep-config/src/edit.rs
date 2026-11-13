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
        let mut body = String::new();
        for l in launchers {
            let args: Vec<String> = l.command.iter().map(|a| quote(a)).collect();
            let icon = l
                .icon
                .as_deref()
                .map(|i| format!(" icon={}", quote(i)))
                .unwrap_or_default();
            body += &format!("    launcher {}{icon}\n", args.join(" "));
        }
        for d in dockapps {
            let args: Vec<String> = d.iter().map(|a| quote(a)).collect();
            body += &format!("    dockapp {}\n", args.join(" "));
        }
        self.put("dock", None, &format!("dock {{\n{body}}}"))
    }

    /// Vérifie puis écrit le fichier (remplacement atomique).
    pub fn save(&self) -> Result<(), ConfigError> {
        let mut text = self.text();
        Config::parse(&text)?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let io = |source| ConfigError::Io {
            path: self.path.clone(),
            source,
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = self.path.with_extension("kdl.tmp");
        std::fs::write(&tmp, text).map_err(io)?;
        std::fs::rename(&tmp, &self.path).map_err(io)?;
        Ok(())
    }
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
                command: vec!["firefox".into(), "--new-window".into()],
                icon: Some("firefox".into()),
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
