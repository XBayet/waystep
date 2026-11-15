// SPDX-License-Identifier: GPL-3.0-or-later
//! `state.kdl` : ce que Waystep retient d'une session à l'autre (contenu du
//! dock, bureau courant), écrit par Waystep lui-même à côté de
//! `waystep.kdl` — l'équivalent du `WMState` de Window Maker.
//!
//! Le dock de `state.kdl` prime : celui de `waystep.kdl` ne sert qu'à le
//! remplir tant que `state.kdl` n'en a pas.
//!
//! Pourquoi deux fichiers : `waystep.kdl` appartient à l'utilisateur (il
//! l'écrit, le commente, le versionne parfois), alors que le contenu du
//! dock change à chaque glisser-déposer d'appicon. Écrire ces changements
//! dans un fichier séparé évite de réécrire sans cesse la configuration.
//!
//! Qui s'en sert :
//! - le compositeur (`crates/waystep/src/dock.rs`) lit l'état au démarrage
//!   et le réécrit quand le dock, le Clip ou le bureau courant changent ;
//! - l'outil de préférences (`waystep-prefs`) le lit et le modifie pour
//!   éditer le dock ;
//! - l'import Window Maker ([`crate::wmaker`]) y range le dock et le Clip
//!   importés.
//!
//! Le format est du KDL, comme la configuration : les fonctions de lecture
//! d'un lanceur (`parse_launcher`, dans `lib.rs`) et d'écriture
//! (`dock_node`, `launcher_line`, dans `edit.rs`) sont partagées.
//!
//! Notions Rust rencontrées ici : `use crate::…` (importer des éléments
//! d'autres modules de la même bibliothèque, y compris ceux marqués
//! `pub(crate)`, visibles dans la crate seulement), `Option` employé pour
//! distinguer « pas encore retenu » de « vide », durées de vie (`'a`) sur
//! des emprunts renvoyés, motifs de tranche (`[e]`).

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlValue};

use crate::{
    command_args, edit::dock_node, invalid, parse_launcher, Config, ConfigError, Launcher,
};

/// Nom du fichier, dans le dossier de la configuration.
pub const FILE_NAME: &str = "state.kdl";

/// Contenu de `state.kdl` une fois lu.
///
/// `dock` et `dockapps` sont des `Option` : `None` veut dire « l'état ne
/// dit rien, prendre ceux de la configuration », alors que `Some(vec![])`
/// veut dire « l'utilisateur a vidé le dock ». Une simple liste vide ne
/// permettrait pas de distinguer ces deux cas.
///
/// `#[derive(Default)]` fournit `State::default()` : chaque champ prend sa
/// valeur par défaut (`None`, `0`, liste vide, `false`), c'est-à-dire
/// l'état d'une première session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Lanceurs du dock, dans l'ordre ; `None` : pas encore retenus.
    pub dock: Option<Vec<Launcher>>,
    /// Dock-apps lancées au démarrage, dans l'ordre.
    pub dockapps: Option<Vec<Vec<String>>>,
    /// Bureau affiché à la fermeture (à partir de 0).
    pub workspace: usize,
    /// Lanceurs retenus par le Clip, par bureau.
    ///
    /// L'indice extérieur est le numéro du bureau. La liste peut être plus
    /// courte que le nombre de bureaux : le compositeur retire les bureaux
    /// vides en fin de liste avant d'écrire.
    pub clip: Vec<Vec<Launcher>>,
    /// Clip replié (ses icônes masquées).
    pub clip_collapsed: bool,
}

impl State {
    /// `state.kdl` à côté du fichier de configuration `config`.
    ///
    /// `&Path` est un chemin emprunté (en lecture), `PathBuf` un chemin
    /// possédé, renvoyé à l'appelant : même relation qu'entre `&str` et
    /// `String`. Un chemin sans dossier parent donne `state.kdl` dans le
    /// dossier courant.
    pub fn path_for(config: &Path) -> PathBuf {
        config
            .parent()
            .map(|d| d.join(FILE_NAME))
            .unwrap_or_else(|| PathBuf::from(FILE_NAME))
    }

    /// Interprète le texte de `state.kdl`.
    ///
    /// Étape 1 : analyse syntaxique KDL par la bibliothèque `kdl`
    /// (`text.parse()` choisit l'analyseur d'après le type annoncé,
    /// `KdlDocument`). Une erreur de syntaxe remonte par `?` ; elle est
    /// convertie automatiquement en `ConfigError::Syntax` (voir `lib.rs`).
    ///
    /// Étape 2 : chaque nœud racine connu remplit son champ. Contrairement
    /// à la configuration, un nœud inconnu est ignoré : un `state.kdl` écrit
    /// par une version plus récente de Waystep reste lisible.
    pub fn parse(text: &str) -> Result<State, ConfigError> {
        let doc: KdlDocument = text.parse()?;
        let mut state = State::default();
        for node in doc.nodes() {
            match node.name().value() {
                // `dock { launcher …; drawer …; dockapp …; }` : même syntaxe
                // que le dock de la configuration. Un bloc `dock` présent,
                // même vide, donne `Some` : le dock a été retenu.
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
                // `workspace 2` : exactement un argument (motif de tranche
                // `[e]`), sans nom, entier positif. Le `if` après un motif
                // est une garde : condition supplémentaire pour que la
                // branche s'applique.
                "workspace" => match node.entries() {
                    [e] if e.name().is_none() => match e.value() {
                        KdlValue::Integer(i) if *i >= 0 => state.workspace = *i as usize,
                        _ => return Err(invalid("workspace", "un entier positif est attendu")),
                    },
                    _ => return Err(invalid("workspace", "un entier positif est attendu")),
                },
                // `clip collapsed=#true { workspace { launcher …; } … }` :
                // un bloc enfant par bureau, dans l'ordre ; le nom des blocs
                // enfants n'est pas vérifié, seule leur position compte.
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
    ///
    /// Le `match` trie les résultats de la lecture : succès, fichier absent
    /// (cas normal à la première session, pas une erreur), autre erreur
    /// d'entrée-sortie (droits, disque), renvoyée avec le chemin en cause.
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
    ///
    /// C'est ici que s'applique la règle « le dock de `state.kdl` prime ».
    /// La durée de vie `'a` dit au compilateur que la tranche renvoyée
    /// emprunte soit `self`, soit `config` : elle ne doit survivre à aucun
    /// des deux. `as_deref` transforme `&Option<Vec<T>>` en
    /// `Option<&[T]>`, sans copier la liste.
    pub fn launchers<'a>(&'a self, config: &'a Config) -> &'a [Launcher] {
        self.dock.as_deref().unwrap_or(&config.dock)
    }

    /// Dock-apps en usage : celles de l'état, sinon celles de la configuration.
    pub fn dockapps<'a>(&'a self, config: &'a Config) -> &'a [Vec<String>] {
        self.dockapps.as_deref().unwrap_or(&config.dockapps)
    }

    /// Texte KDL complet de l'état, relisible par [`State::parse`].
    ///
    /// Les blocs ne sont écrits que s'ils portent une information : `dock`
    /// seulement s'il a été retenu (sinon la configuration continue de
    /// s'appliquer), `clip` seulement s'il contient une icône ou est replié.
    /// Le bureau courant est toujours écrit.
    pub fn to_kdl(&self) -> String {
        // En-tête explicatif pour qui ouvrirait le fichier. Le `\` en fin
        // de ligne continue la chaîne littérale sur la ligne suivante, en
        // supprimant l'indentation du code source.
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
        // Clip : un bloc `workspace` par bureau, y compris les bureaux
        // vides, pour que la position de chaque bloc reste le numéro du
        // bureau. Dans `format!`, `{{` produit une accolade littérale.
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

// Tests (compilés seulement par `cargo test`) : l'écriture et la relecture
// de l'état, et la règle de priorité entre état et configuration.
#[cfg(test)]
mod tests {
    use super::*;

    /// Aller-retour : ce que `to_kdl` écrit, `parse` le relit à l'identique,
    /// y compris les guillemets dans une commande, un tiroir dans le Clip,
    /// un bureau vide en tête du Clip et l'état entièrement vide.
    /// `..Default::default()` complète les champs non cités d'une structure.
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

    /// Sans dock dans l'état, ceux de la configuration s'appliquent ; un
    /// bloc `dock` vide dans l'état les masque (dock vidé volontairement).
    /// Vérifie aussi le refus d'un bureau négatif, et que l'identifiant de
    /// fenêtre d'un lanceur sans `app-id` est le nom du programme, sans son
    /// chemin.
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
