// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuration KDL de Waystep.
//!
//! Le fichier est lu depuis `$XDG_CONFIG_HOME/waystep/waystep.kdl`
//! (`~/.config/waystep/waystep.kdl` à défaut). En son absence, la
//! configuration embarquée [`DEFAULT_CONFIG`] s'applique.

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlNode, KdlValue};

/// Configuration embarquée, utilisée quand aucun fichier n'existe.
pub const DEFAULT_CONFIG: &str = include_str!("default.kdl");

/// Configuration complète de Waystep.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Commande du terminal (programme puis arguments).
    pub terminal: Vec<String>,
    /// Commandes lancées au démarrage.
    pub autostart: Vec<Vec<String>>,
    /// Raccourcis clavier.
    pub binds: Vec<Bind>,
}

/// Modificateurs d'un raccourci.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub logo: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Un raccourci : modificateurs + touche → action.
#[derive(Debug, Clone, PartialEq)]
pub struct Bind {
    pub mods: Modifiers,
    /// Nom de keysym XKB tel qu'écrit dans la configuration (ex. `Return`, `Q`).
    pub key: String,
    pub action: Action,
}

/// Action déclenchée par un raccourci.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Lance le terminal configuré.
    Terminal,
    /// Lance une commande (programme puis arguments).
    Spawn(Vec<String>),
    /// Ferme la fenêtre qui a le focus.
    Close,
    /// Quitte Waystep.
    Quit,
}

/// Erreur de chargement ou d'interprétation de la configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("lecture de {path} impossible : {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("syntaxe KDL invalide : {0}")]
    Syntax(#[from] kdl::KdlError),
    #[error("nœud `{node}` : {message}")]
    Invalid { node: String, message: String },
}

fn invalid(node: &str, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        node: node.to_owned(),
        message: message.into(),
    }
}

impl Default for Config {
    fn default() -> Self {
        Config::parse(DEFAULT_CONFIG).expect("la configuration embarquée doit être valide")
    }
}

impl Config {
    /// Chemin attendu du fichier utilisateur, s'il peut être déterminé.
    pub fn user_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("waystep").join("waystep.kdl"))
    }

    /// Charge le fichier utilisateur ; renvoie la configuration par défaut s'il n'existe pas.
    pub fn load() -> Result<Config, ConfigError> {
        match Self::user_path() {
            Some(path) if path.exists() => Self::load_from(&path),
            _ => Ok(Config::default()),
        }
    }

    /// Charge un fichier précis.
    pub fn load_from(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_owned(),
            source,
        })?;
        Config::parse(&text)
    }

    /// Interprète un texte KDL.
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let doc: KdlDocument = text.parse()?;
        let mut config = Config {
            terminal: vec!["foot".to_owned()],
            autostart: Vec::new(),
            binds: Vec::new(),
        };

        for node in doc.nodes() {
            let name = node.name().value();
            match name {
                "terminal" => config.terminal = command_args(node)?,
                "autostart" => config.autostart.push(command_args(node)?),
                "binds" => {
                    if let Some(children) = node.children() {
                        for bind in children.nodes() {
                            config.binds.push(parse_bind(bind)?);
                        }
                    }
                }
                other => return Err(invalid(other, "nœud inconnu")),
            }
        }
        Ok(config)
    }
}

/// Arguments positionnels chaînes d'un nœud, au moins un.
fn command_args(node: &KdlNode) -> Result<Vec<String>, ConfigError> {
    let name = node.name().value();
    let mut args = Vec::new();
    for entry in node.entries() {
        if entry.name().is_some() {
            return Err(invalid(
                name,
                "les propriétés nommées ne sont pas prises en charge",
            ));
        }
        match entry.value() {
            KdlValue::String(s) => args.push(s.clone()),
            _ => return Err(invalid(name, "chaque argument doit être une chaîne")),
        }
    }
    if args.is_empty() {
        return Err(invalid(name, "une commande est attendue"));
    }
    Ok(args)
}

fn parse_bind(node: &KdlNode) -> Result<Bind, ConfigError> {
    let combo = node.name().value();
    let (mods, key) = parse_combo(combo)?;

    let actions = node.children().map(|c| c.nodes()).unwrap_or_default();
    let [action] = actions else {
        return Err(invalid(combo, "exactement une action est attendue"));
    };

    let action = match action.name().value() {
        "terminal" => Action::Terminal,
        "close" => Action::Close,
        "quit" => Action::Quit,
        "spawn" => Action::Spawn(command_args(action)?),
        other => return Err(invalid(combo, format!("action inconnue `{other}`"))),
    };

    Ok(Bind { mods, key, action })
}

/// Découpe `Super+Shift+E` en modificateurs et touche.
pub fn parse_combo(combo: &str) -> Result<(Modifiers, String), ConfigError> {
    let mut parts: Vec<&str> = combo.split('+').map(str::trim).collect();
    let key = parts.pop().filter(|k| !k.is_empty());
    let Some(key) = key else {
        return Err(invalid(combo, "touche manquante"));
    };

    let mut mods = Modifiers::default();
    for m in parts {
        match m.to_ascii_lowercase().as_str() {
            "super" | "mod4" | "logo" => mods.logo = true,
            "ctrl" | "control" => mods.ctrl = true,
            "alt" | "mod1" => mods.alt = true,
            "shift" => mods.shift = true,
            _ => return Err(invalid(combo, format!("modificateur inconnu `{m}`"))),
        }
    }
    Ok((mods, key.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses() {
        let c = Config::default();
        assert_eq!(c.terminal, vec!["foot"]);
        assert!(c.binds.iter().any(|b| b.action == Action::Quit));
    }

    #[test]
    fn combo_parsing() {
        let (m, k) = parse_combo("Super+Shift+E").unwrap();
        assert!(m.logo && m.shift && !m.ctrl && !m.alt);
        assert_eq!(k, "E");
        assert!(parse_combo("Super+").is_err());
        assert!(parse_combo("Hyper+X").is_err());
    }

    #[test]
    fn full_document() {
        let c = Config::parse(
            r#"
            terminal "alacritty" "-e" "fish"
            autostart "waybar"
            binds {
                "Ctrl+Alt+T" { spawn "kitty"; }
                "Super+Q" { close; }
            }
            "#,
        )
        .unwrap();
        assert_eq!(c.terminal, vec!["alacritty", "-e", "fish"]);
        assert_eq!(c.autostart, vec![vec!["waybar".to_owned()]]);
        assert_eq!(c.binds.len(), 2);
        assert_eq!(c.binds[0].action, Action::Spawn(vec!["kitty".into()]));
        assert!(c.binds[0].mods.ctrl && c.binds[0].mods.alt);
    }

    #[test]
    fn errors_are_reported() {
        assert!(matches!(
            Config::parse("bogus 1"),
            Err(ConfigError::Invalid { .. })
        ));
        assert!(matches!(
            Config::parse(r#"binds { "Super+Q" { explode; } }"#),
            Err(ConfigError::Invalid { .. })
        ));
        assert!(matches!(
            Config::parse("terminal {"),
            Err(ConfigError::Syntax(_))
        ));
    }
}
