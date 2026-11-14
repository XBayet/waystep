// SPDX-License-Identifier: GPL-3.0-or-later
//! `state.kdl` : ce que Waystep retient d'une session à l'autre (contenu du
//! dock, bureau courant), écrit par Waystep lui-même à côté de
//! `waystep.kdl` — l'équivalent du `WMState` de Window Maker.
//!
//! Le dock de `state.kdl` prime : celui de `waystep.kdl` ne sert qu'à le
//! remplir tant que `state.kdl` n'en a pas.

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlValue};

use crate::{
    command_args, edit::dock_node, invalid, parse_launcher, Config, ConfigError, Launcher,
};

/// Nom du fichier, dans le dossier de la configuration.
pub const FILE_NAME: &str = "state.kdl";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Lanceurs du dock, dans l'ordre ; `None` : pas encore retenus.
    pub dock: Option<Vec<Launcher>>,
    /// Dock-apps lancées au démarrage, dans l'ordre.
    pub dockapps: Option<Vec<Vec<String>>>,
    /// Bureau affiché à la fermeture (à partir de 0).
    pub workspace: usize,
    /// Lanceurs retenus par le Clip, par bureau.
    pub clip: Vec<Vec<Launcher>>,
    /// Clip replié (ses icônes masquées).
    pub clip_collapsed: bool,
}

impl State {
    /// `state.kdl` à côté du fichier de configuration `config`.
    pub fn path_for(config: &Path) -> PathBuf {
        config
            .parent()
            .map(|d| d.join(FILE_NAME))
            .unwrap_or_else(|| PathBuf::from(FILE_NAME))
    }

    pub fn parse(text: &str) -> Result<State, ConfigError> {
        let doc: KdlDocument = text.parse()?;
        let mut state = State::default();
        for node in doc.nodes() {
            match node.name().value() {
                "dock" => {
                    let (mut launchers, mut dockapps) = (Vec::new(), Vec::new());
                    for item in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        if item.name().value() == "dockapp" {
                            dockapps.push(command_args(item)?);
                        } else {
                            launchers.push(parse_launcher(item)?);
                        }
                    }
                    state.dock = Some(launchers);
                    state.dockapps = Some(dockapps);
                }
                "workspace" => match node.entries() {
                    [e] if e.name().is_none() => match e.value() {
                        KdlValue::Integer(i) if *i >= 0 => state.workspace = *i as usize,
                        _ => return Err(invalid("workspace", "un entier positif est attendu")),
                    },
                    _ => return Err(invalid("workspace", "un entier positif est attendu")),
                },
                "clip" => {
                    state.clip_collapsed = node
                        .get("collapsed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    for ws in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        let mut items = Vec::new();
                        for item in ws.children().map(|c| c.nodes()).unwrap_or_default() {
                            items.push(parse_launcher(item)?);
                        }
                        state.clip.push(items);
                    }
                }
                // Clés d'une version plus récente : ignorées.
                _ => {}
            }
        }
        Ok(state)
    }

    /// Lit `path` ; un fichier absent donne un état vide.
    pub fn load(path: &Path) -> Result<State, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => State::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Lanceurs en usage : ceux de l'état, sinon ceux de la configuration.
    pub fn launchers<'a>(&'a self, config: &'a Config) -> &'a [Launcher] {
        self.dock.as_deref().unwrap_or(&config.dock)
    }

    /// Dock-apps en usage : celles de l'état, sinon celles de la configuration.
    pub fn dockapps<'a>(&'a self, config: &'a Config) -> &'a [Vec<String>] {
        self.dockapps.as_deref().unwrap_or(&config.dockapps)
    }

    pub fn to_kdl(&self) -> String {
        let mut text = String::from(
            "// Écrit par Waystep : contenu du dock et bureau courant. Modifiable\n\
             // à la main quand Waystep ne tourne pas ; le dock d'ici prime sur\n\
             // celui de waystep.kdl.\n",
        );
        if self.dock.is_some() || self.dockapps.is_some() {
            text += &dock_node(
                self.dock.as_deref().unwrap_or_default(),
                self.dockapps.as_deref().unwrap_or_default(),
            );
            text.push('\n');
        }
        if self.clip.iter().any(|c| !c.is_empty()) || self.clip_collapsed {
            text += &format!("clip collapsed=#{} {{\n", self.clip_collapsed);
            for ws in &self.clip {
                text += "    workspace {\n";
                for l in ws {
                    text += &crate::edit::launcher_line(l, "        ");
                }
                text += "    }\n";
            }
            text += "}\n";
        }
        text += &format!("workspace {}\n", self.workspace);
        text
    }

    /// Écrit le fichier (remplacement atomique, droits et lien symbolique
    /// éventuel conservés).
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        crate::edit::write_atomic(path, &self.to_kdl())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let state = State {
            dock: Some(vec![Launcher {
                command: vec!["foot".into(), "-e".into(), "htop \"x\"".into()],
                icon: Some("utilities-terminal".into()),
                app_id: Some("foot".into()),
                drawer: None,
            }]),
            dockapps: Some(vec![vec!["waystep-clock".into()]]),
            workspace: 2,
            clip: vec![
                vec![],
                vec![Launcher {
                    icon: Some("folder".into()),
                    drawer: Some(crate::Drawer {
                        name: "Outils".into(),
                        items: vec![Launcher {
                            command: vec!["gimp".into()],
                            ..Default::default()
                        }],
                    }),
                    ..Default::default()
                }],
            ],
            clip_collapsed: true,
        };
        assert_eq!(State::parse(&state.to_kdl()).unwrap(), state);
        let empty = State::default();
        assert_eq!(State::parse(&empty.to_kdl()).unwrap(), empty);
    }

    #[test]
    fn state_dock_takes_precedence() {
        let config =
            Config::parse(r#"dock { launcher "foot"; dockapp "waystep-clock"; }"#).unwrap();
        let none = State::default();
        assert_eq!(none.launchers(&config)[0].command, ["foot"]);
        assert_eq!(none.dockapps(&config).len(), 1);
        let emptied = State::parse("dock {\n}\n").unwrap();
        assert!(emptied.launchers(&config).is_empty());
        assert!(emptied.dockapps(&config).is_empty());
        assert!(State::parse("workspace -1").is_err());
        assert_eq!(
            Launcher {
                command: vec!["/usr/bin/foot".into()],
                icon: None,
                app_id: None,
                drawer: None
            }
            .window_id(),
            "foot"
        );
    }
}
