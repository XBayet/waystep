// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuration KDL de Waystep.
//!
//! Le fichier est lu depuis `$XDG_CONFIG_HOME/waystep/waystep.kdl`
//! (`~/.config/waystep/waystep.kdl` à défaut). En son absence, la
//! configuration embarquée [`DEFAULT_CONFIG`] s'applique.
//!
//! Rôle dans l'ensemble : cette bibliothèque (crate `waystep-config`) est
//! partagée par le compositeur (`crates/waystep`) et l'outil de
//! préférences (`crates/waystep-prefs`). Elle ne dépend ni de Wayland ni
//! de l'affichage : elle transforme un fichier texte en une structure
//! [`Config`] typée, et inversement (module [`edit`]).
//!
//! Organisation :
//! - ce fichier (`lib.rs`) : les types de la configuration et leur lecture
//!   depuis le KDL (`Config::parse` et les fonctions `parse_…`) ;
//! - [`edit`] : modification du fichier en gardant les commentaires ;
//! - [`state`] : `state.kdl`, ce que Waystep retient entre deux sessions
//!   (dock, Clip, bureau courant) ;
//! - [`plist`] et [`wmaker`] : import des réglages de Window Maker.
//!
//! KDL est un langage de configuration fait de nœuds : un nom, des
//! arguments (`terminal "foot" "-e"`), des propriétés (`icon="firefox"`)
//! et éventuellement un bloc d'enfants entre accolades. La bibliothèque
//! `kdl` fait l'analyse syntaxique ; ce fichier vérifie le sens (noms de
//! nœuds connus, types et bornes des valeurs) et produit des messages
//! d'erreur en français qui nomment le nœud fautif.
//!
//! Notions Rust rencontrées ici :
//! - modules : `pub mod edit;` inclut le fichier `edit.rs` comme
//!   sous-module public ; `pub use` réexporte un élément pour qu'on
//!   l'écrive `waystep_config::State` au lieu de
//!   `waystep_config::state::State` ;
//! - `struct` et `enum`, `#[derive(…)]`, traits standard (`Default`,
//!   `FromStr`) implémentés à la main quand le comportement automatique ne
//!   convient pas ;
//! - `Result` et l'opérateur `?` partout dans la lecture : la première
//!   erreur rencontrée remonte jusqu'à l'appelant ;
//! - `match` avec motifs de tranche (`[entry]`), gardes (`if …`) et
//!   `let … else` ;
//! - tests unitaires dans un module `#[cfg(test)]` en fin de fichier.

use std::path::{Path, PathBuf};

pub mod edit;
pub mod plist;
pub mod state;
pub mod wmaker;
pub use edit::ConfigEditor;
pub use state::State;

use kdl::{KdlDocument, KdlNode, KdlValue};

/// Configuration embarquée, utilisée quand aucun fichier n'existe.
///
/// `include_str!` est une macro évaluée à la compilation : le contenu de
/// `default.kdl` est copié dans le programme sous forme de chaîne
/// `&'static str` (valable pendant toute l'exécution). Aucun fichier
/// n'est donc nécessaire à l'exécution.
pub const DEFAULT_CONFIG: &str = include_str!("default.kdl");

/// Configuration complète de Waystep.
///
/// Une valeur de ce type est produite par [`Config::parse`] et lue par
/// tout le compositeur (raccourcis, dock, sorties, thème…). Chaque champ
/// correspond à un nœud racine du fichier ; les valeurs par défaut des
/// champs absents du fichier sont fixées dans `Config::parse`.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Commande du terminal (programme puis arguments).
    pub terminal: Vec<String>,
    /// Commandes lancées au démarrage.
    pub autostart: Vec<Vec<String>>,
    /// Raccourcis clavier.
    pub binds: Vec<Bind>,
    /// Lanceurs du dock, de haut en bas (après la tuile d'en-tête).
    pub dock: Vec<Launcher>,
    /// Dock-apps lancées au démarrage ; chacune prend une tuile sous les lanceurs.
    pub dockapps: Vec<Vec<String>>,
    /// Réglages par sortie (écran).
    pub outputs: Vec<OutputConfig>,
    /// Disposition et répétition du clavier.
    pub keyboard: Keyboard,
    /// Thème d'icônes à essayer en premier (sinon Adwaita, breeze, hicolor).
    pub icon_theme: Option<String>,
    /// Thème d'apparence intégré : `next` (défaut) ou `brushed-metal`.
    pub theme: String,
    /// Placement des nouvelles fenêtres.
    pub placement: Placement,
    /// Menu racine (clic droit sur le bureau).
    pub menu: Menu,
    /// Noms des bureaux virtuels (au moins un).
    pub workspaces: Vec<String>,
    /// Lancer XWayland pour les applications X11 et les dock-apps wm*.
    pub xwayland: bool,
    /// Ancrage des fenêtres aux bords de l'écran pendant un déplacement.
    pub edge_snapping: bool,
    /// Focus au clic, ou au survol (« sloppy » de Window Maker).
    pub focus_mode: FocusMode,
    /// Focus au survol : délai (ms) avant de passer la fenêtre au premier
    /// plan ; 0 = elle reste où elle est.
    pub raise_delay: u32,
    /// Distance (pt) à laquelle une fenêtre déplacée se colle aux bords de
    /// la zone utile et des autres fenêtres ; 0 = jamais.
    pub edge_resistance: u32,
    /// Pousser une fenêtre (ou le pointeur) contre le bord gauche ou droit
    /// change de bureau, après ce délai (ms) ; 0 = jamais.
    pub edge_workspace_delay: u32,
    /// Coins actifs : action quand le pointeur reste dans un coin.
    pub hot_corners: HotCorners,
    /// Bulles d'aide (titres tronqués, tuiles du dock, appicons).
    pub balloons: bool,
    /// Le Clip attire les appicons des applications lancées sur son bureau.
    pub clip_attract: bool,
    /// Langue de l'interface de Waystep.
    pub language: Language,
    /// Locale transmise aux programmes lancés par Waystep.
    pub locale: Locale,
}

/// Langue de l'interface de Waystep.
///
/// `Copy` (dans le `derive`) : la valeur est assez petite pour être copiée
/// implicitement à chaque affectation, comme un entier, au lieu d'être
/// déplacée. `#[default]` sur une variante indique celle que renvoie
/// `Language::default()`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    /// D'après la locale (`locale { lang }`, sinon LANG).
    #[default]
    Auto,
    Fr,
    En,
    De,
    It,
    Es,
    Pt,
}

/// Locale de session : variables LANG et LC_* des programmes lancés.
///
/// Chaque champ vaut `None` quand il n'est pas réglé : la variable
/// correspondante n'est alors pas exportée et le programme lancé garde
/// celle héritée de la session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Locale {
    pub lang: Option<String>,
    pub time: Option<String>,
    pub numeric: Option<String>,
    pub monetary: Option<String>,
    pub paper: Option<String>,
    pub measurement: Option<String>,
}

impl Locale {
    /// Couples (variable, valeur) à exporter.
    ///
    /// On construit un tableau de couples (nom, champ), puis une chaîne
    /// d'itérateurs ne garde que les champs renseignés : `filter_map`
    /// combine filtrage et transformation, la fermeture renvoyant `None`
    /// pour écarter un élément. Les noms sont des `&'static str`
    /// (littéraux), les valeurs des emprunts de `self`.
    pub fn variables(&self) -> Vec<(&'static str, &str)> {
        [
            ("LANG", &self.lang),
            ("LC_TIME", &self.time),
            ("LC_NUMERIC", &self.numeric),
            ("LC_MONETARY", &self.monetary),
            ("LC_PAPER", &self.paper),
            ("LC_MEASUREMENT", &self.measurement),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.as_deref().map(|v| (k, v)))
        .collect()
    }

    /// Nœuds KDL de la locale, dans l'ordre du fichier.
    pub const KEYS: [&'static str; 6] = [
        "lang",
        "time",
        "numeric",
        "monetary",
        "paper",
        "measurement",
    ];

    /// Valeur du réglage nommé `key` (un nom de [`Locale::KEYS`]).
    ///
    /// Permet à l'éditeur et aux préférences de parcourir les réglages par
    /// leur nom plutôt que champ par champ. `as_deref` transforme
    /// `&Option<String>` en `Option<&str>`.
    pub fn get(&self, key: &str) -> Option<&str> {
        match key {
            "lang" => self.lang.as_deref(),
            "time" => self.time.as_deref(),
            "numeric" => self.numeric.as_deref(),
            "monetary" => self.monetary.as_deref(),
            "paper" => self.paper.as_deref(),
            "measurement" => self.measurement.as_deref(),
            _ => None,
        }
    }

    /// Règle (ou efface, avec `None`) le réglage nommé `key` ; un nom
    /// inconnu est ignoré.
    ///
    /// Le `match` choisit un emprunt mutable (`&mut`) vers le bon champ,
    /// puis une seule affectation `*slot = value` écrit à travers lui
    /// (`*` désigne la valeur pointée).
    pub fn set(&mut self, key: &str, value: Option<String>) {
        let slot = match key {
            "lang" => &mut self.lang,
            "time" => &mut self.time,
            "numeric" => &mut self.numeric,
            "monetary" => &mut self.monetary,
            "paper" => &mut self.paper,
            "measurement" => &mut self.measurement,
            _ => return,
        };
        *slot = value;
    }
}

/// Bureaux par défaut : quatre, nommés « Bureau 1 »…
///
/// Le nombre est passé en argument : 4 quand le fichier ne dit rien, ou
/// celui de `workspaces 6`. `(1..=count)` est un intervalle inclusif ;
/// `format!("Bureau {i}")` insère la variable `i` dans le texte.
pub fn default_workspaces(count: usize) -> Vec<String> {
    (1..=count).map(|i| format!("Bureau {i}")).collect()
}

/// Menu racine de Window Maker : clic droit sur le bureau.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    /// Titre affiché dans la barre du menu.
    pub title: String,
    /// Entrées, de haut en bas.
    pub items: Vec<MenuItem>,
}

/// Entrée du menu racine.
///
/// Les variantes peuvent porter des champs nommés (`Action { label,
/// action }`) comme une petite structure. `Submenu` contient lui-même des
/// `MenuItem` : le type est récursif, ce que permet le `Vec` (sa taille ne
/// dépend pas de son contenu). Les quatre dernières variantes sont des
/// sous-menus dynamiques, remplis par le compositeur au moment de
/// l'ouverture.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuItem {
    /// Entrée qui déclenche une action (mêmes actions que les raccourcis).
    Action { label: String, action: Action },
    /// Sous-menu.
    Submenu { label: String, items: Vec<MenuItem> },
    /// Sous-menu « Applications » généré depuis les fichiers `.desktop`,
    /// rangés par catégorie.
    Applications,
    /// Sous-menu « Fenêtres » : la liste des fenêtres, miniaturisées comprises.
    Windows,
    /// Sous-menu « Bureaux » : passer à un autre bureau.
    Workspaces,
    /// Sous-menu « Thèmes » : le thème choisi s'applique aussitôt.
    Themes,
}

/// Thèmes intégrés : nom dans la configuration, libellé.
///
/// Tableau de taille fixe (`[T; 8]`) connu à la compilation. Sert à la
/// fois à valider le nœud `theme` et à remplir le sous-menu « Thèmes ».
pub const THEMES: [(&str, &str); 8] = [
    ("next", "NeXT"),
    ("brushed-metal", "Métal brossé (Enlightenment)"),
    ("fedora", "Fedora"),
    ("debian", "Debian"),
    ("ubuntu", "Ubuntu"),
    ("mint", "Linux Mint"),
    ("manjaro", "Manjaro"),
    ("arch", "Arch Linux"),
];

// Menu par défaut, utilisé quand le fichier n'a pas de nœud `menu`.
// `impl Default for Menu` implémente à la main le trait `Default` (au lieu
// de `#[derive(Default)]`, qui donnerait un menu vide). La configuration
// embarquée décrit le même menu (vérifié par le test `root_menu`).
impl Default for Menu {
    fn default() -> Self {
        Menu {
            title: "Waystep".into(),
            items: vec![
                MenuItem::Action {
                    label: "Terminal".into(),
                    action: Action::Terminal,
                },
                MenuItem::Applications,
                MenuItem::Windows,
                MenuItem::Workspaces,
                MenuItem::Submenu {
                    label: "Réglages".into(),
                    items: vec![
                        MenuItem::Themes,
                        MenuItem::Action {
                            label: "Préférences".into(),
                            action: Action::Spawn(vec!["waystep-prefs".into()]),
                        },
                    ],
                },
                MenuItem::Submenu {
                    label: "Session".into(),
                    items: vec![MenuItem::Action {
                        label: "Quitter Waystep".into(),
                        action: Action::Quit,
                    }],
                },
            ],
        }
    }
}

/// Politique de placement des nouvelles fenêtres (comme `WindowPlacement`
/// de Window Maker).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Placement {
    /// Première place libre dans la zone utile, en cascade si l'écran est plein.
    #[default]
    Smart,
    /// En cascade depuis le coin supérieur gauche.
    Cascade,
    /// Centrée dans la zone utile.
    Center,
}

/// Réglages du clavier. Les champs vides laissent libxkbcommon décider
/// (variables `XKB_DEFAULT_*`, puis disposition « us »).
///
/// libxkbcommon est la bibliothèque qui traduit les codes des touches
/// physiques en symboles selon la disposition (azerty, qwerty…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyboard {
    /// Disposition XKB (`fr`, `us`, `de`…) ; vide : non imposée.
    pub layout: String,
    /// Variante de la disposition (`oss`, `bepo`…) ; vide : aucune.
    pub variant: String,
    /// Options XKB (`compose:ralt`, `ctrl:nocaps`…).
    pub options: Option<String>,
    /// Délai avant répétition (ms).
    pub repeat_delay: i32,
    /// Répétitions par seconde.
    pub repeat_rate: i32,
}

// Valeurs par défaut explicites : un `derive(Default)` donnerait 0 pour
// les délais de répétition, ce qui n'a pas de sens pour un clavier.
impl Default for Keyboard {
    fn default() -> Self {
        Keyboard {
            layout: String::new(),
            variant: String::new(),
            options: None,
            repeat_delay: 600,
            repeat_rate: 25,
        }
    }
}

/// Lanceur du dock (ou tiroir : `drawer` rempli, commande vide).
///
/// Le même type sert au dock, aux tiroirs et au Clip, dans la
/// configuration comme dans `state.kdl`. Plutôt que deux types distincts,
/// un tiroir est un lanceur sans commande dont le champ `drawer` est
/// rempli : cela garde une seule liste ordonnée de tuiles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launcher {
    /// Commande (programme puis arguments).
    pub command: Vec<String>,
    /// Nom d'icône freedesktop ou chemin de fichier ; à défaut, le nom du programme.
    pub icon: Option<String>,
    /// Identifiant des fenêtres de l'application (app_id Wayland, classe
    /// X11), pour le témoin « lancée » ; à défaut, le nom du programme.
    pub app_id: Option<String>,
    /// Tiroir (Window Maker 0.95 : « drawer ») : une tuile qui ouvre une
    /// rangée de lanceurs.
    pub drawer: Option<Drawer>,
}

/// Contenu d'un tiroir du dock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drawer {
    /// Nom du tiroir (bulle d'aide).
    pub name: String,
    /// Lanceurs du tiroir, dans l'ordre d'affichage.
    pub items: Vec<Launcher>,
}

impl Launcher {
    /// Identifiant des fenêtres attendu pour ce lanceur.
    ///
    /// Sert à relier une fenêtre ouverte à son lanceur (témoin « lancée »).
    /// Wayland fournit l'app_id de la fenêtre, X11 sa classe ; à défaut de
    /// réglage explicite, on suppose qu'il vaut le nom du programme sans
    /// son chemin (`/usr/bin/foot` → `foot`). `unwrap_or_else` n'exécute la
    /// fermeture que si `app_id` est `None`.
    pub fn window_id(&self) -> String {
        self.app_id.clone().unwrap_or_else(|| {
            let program = self.command.first().map(String::as_str).unwrap_or_default();
            program.rsplit('/').next().unwrap_or(program).to_owned()
        })
    }
}

/// Réglages d'une sortie, identifiée par son nom (`eDP-1`, `DP-2`, `winit`…).
///
/// Une sortie (output) est un écran tel que le voit le compositeur. Le
/// nom vient du noyau (connecteur DRM : `eDP-1` pour l'écran d'un
/// portable, `DP-2`, `HDMI-A-1`…) ou vaut `winit` quand Waystep tourne
/// dans une fenêtre d'une autre session. Chaque réglage est facultatif :
/// `None` laisse le compositeur choisir.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputConfig {
    /// Nom du connecteur.
    pub name: String,
    /// Facteur d'échelle, entier ou fractionnaire (1.0 à 4.0).
    pub scale: Option<f64>,
    /// Résolution voulue (`mode "2560x1440"` ou `"2560x1440@59.95"`).
    pub mode: Option<OutputMode>,
    /// Rotation (sens des protocoles Wayland : antihoraire).
    pub transform: Option<OutputTransform>,
    /// Position du coin haut gauche dans l'espace global (points).
    pub position: Option<(i32, i32)>,
}

/// Résolution d'une sortie, en pixels ; fréquence en mHz (0 : la meilleure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputMode {
    pub width: i32,
    pub height: i32,
    /// Fréquence en millihertz (59 950 pour 59,95 Hz), l'unité de Wayland
    /// et de DRM ; un entier évite les comparaisons de nombres flottants.
    pub refresh_mhz: i32,
}

// `FromStr` est le trait standard de conversion depuis du texte : une fois
// implémenté, `"2560x1440@59.95".parse::<OutputMode>()` fonctionne.
// `type Err = String` est un type associé : chaque implémentation choisit
// son type d'erreur ; ici un message, que l'appelant enveloppe dans
// `ConfigError` avec le nom du nœud.
impl std::str::FromStr for OutputMode {
    type Err = String;
    /// Lit `LARGEURxHAUTEUR` ou `LARGEURxHAUTEUR@Hz`.
    fn from_str(s: &str) -> Result<Self, String> {
        // Étape 1 : séparer la taille de la fréquence facultative.
        let (size, refresh) = match s.split_once('@') {
            Some((size, r)) => (size, Some(r)),
            None => (s, None),
        };
        // Étape 2 : largeur et hauteur, entiers strictement positifs. Le
        // `let (Some(width), Some(height)) = … else` exige les deux à la
        // fois en une seule instruction.
        let (w, h) = size
            .split_once('x')
            .ok_or_else(|| format!("`{s}` : LARGEURxHAUTEUR[@Hz] attendu"))?;
        let parse = |v: &str| v.trim().parse::<i32>().ok().filter(|v| *v > 0);
        let (Some(width), Some(height)) = (parse(w), parse(h)) else {
            return Err(format!("`{s}` : dimensions invalides"));
        };
        // Étape 3 : fréquence en Hz (décimale permise), convertie en mHz ;
        // 0 si absente (le compositeur prendra la meilleure).
        let refresh_mhz = match refresh {
            None => 0,
            Some(r) => match r.trim().parse::<f64>() {
                Ok(hz) if hz > 0.0 && hz < 1000.0 => (hz * 1000.0).round() as i32,
                _ => return Err(format!("`{s}` : fréquence invalide")),
            },
        };
        Ok(OutputMode {
            width,
            height,
            refresh_mhz,
        })
    }
}

/// Rotation d'une sortie (valeurs de `wl_output.transform`).
///
/// `wl_output` est l'objet du protocole Wayland qui décrit un écran aux
/// clients ; sa transformation indique comment l'image est tournée ou
/// retournée (miroir) avant affichage, par exemple pour un écran posé en
/// portrait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputTransform {
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

// Noms acceptés dans `transform "…"` ; l'écriture inverse est dans
// `edit.rs` (`transform_name`).
impl std::str::FromStr for OutputTransform {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Ok(match s {
            "normal" | "0" => OutputTransform::Normal,
            "90" => OutputTransform::Rotate90,
            "180" => OutputTransform::Rotate180,
            "270" => OutputTransform::Rotate270,
            "flipped" => OutputTransform::Flipped,
            "flipped-90" => OutputTransform::Flipped90,
            "flipped-180" => OutputTransform::Flipped180,
            "flipped-270" => OutputTransform::Flipped270,
            _ => {
                return Err(format!(
                    "`{s}` : normal, 90, 180, 270, flipped, flipped-90, flipped-180 ou flipped-270 attendu"
                ))
            }
        })
    }
}

// Accès pratiques aux réglages des sorties. Un type peut avoir plusieurs
// blocs `impl` ; celui-ci regroupe les requêtes, un autre plus bas le
// chargement.
impl Config {
    /// Réglages d'une sortie, s'il y en a.
    ///
    /// Appelée par le compositeur quand un écran apparaît. Si le fichier
    /// contient deux blocs pour le même écran, le dernier gagne (la lecture
    /// ne garde qu'un réglage par nom, celui que les préférences modifient).
    pub fn output(&self, name: &str) -> Option<&OutputConfig> {
        self.outputs.iter().find(|o| o.name == name)
    }

    /// Scale configuré pour une sortie, s'il y en a un.
    pub fn output_scale(&self, name: &str) -> Option<f64> {
        self.output(name).and_then(|o| o.scale)
    }
}

/// Modificateurs d'un raccourci.
///
/// `Hash` (dans le `derive`) rend la valeur utilisable comme clé d'une
/// table de hachage (`HashMap`, `HashSet`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    /// Touche « logo » (Super, Windows, Mod4).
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
///
/// Également utilisée par les entrées du menu racine et les coins actifs :
/// un seul vocabulaire d'actions, lu par une seule fonction
/// (`parse_action`). Certaines variantes portent une donnée entre
/// parenthèses (`Spawn(Vec<String>)`, `Workspace(usize)`).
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
    /// Maximise la fenêtre qui a le focus, ou la restaure.
    Maximize,
    /// Passe la fenêtre qui a le focus en plein écran, ou l'en sort.
    Fullscreen,
    /// Miniaturise la fenêtre qui a le focus.
    Miniaturize,
    /// Passe au bureau d'indice donné (0 = le premier).
    Workspace(usize),
    /// Envoie la fenêtre qui a le focus sur le bureau d'indice donné.
    MoveToWorkspace(usize),
    /// Bureau suivant (après le dernier : le premier).
    WorkspaceNext,
    /// Bureau précédent.
    WorkspacePrevious,
    /// Ancre la fenêtre qui a le focus sur une moitié ou un quart de l'écran.
    Snap(SnapZone),
    /// Sélecteur de fenêtres (Alt-Tab) : fenêtre suivante.
    FocusNext,
    /// Sélecteur de fenêtres : fenêtre précédente.
    FocusPrevious,
    /// Fenêtre qui a le focus toujours au-dessus (ou à nouveau normale).
    KeepOnTop,
    /// Fenêtre qui a le focus toujours en dessous (ou à nouveau normale).
    KeepAtBottom,
    /// Fenêtre qui a le focus sur tous les bureaux (ou seulement le courant).
    Omnipresent,
    /// Rend sa géométrie libre à la fenêtre qui a le focus (maximisée ou ancrée).
    Restore,
}

/// Politique de focus.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FocusMode {
    /// Le focus suit le clic (Window Maker : « Manual »).
    #[default]
    Click,
    /// Le focus suit le pointeur, et reste sur la dernière fenêtre survolée
    /// quand le pointeur passe sur le bureau (Window Maker : « Sloppy »).
    Sloppy,
}

/// Coins actifs de l'écran.
#[derive(Debug, Clone, PartialEq)]
pub struct HotCorners {
    /// Temps (ms) que le pointeur doit rester dans le coin.
    pub delay: u32,
    /// Action par coin, dans l'ordre de [`HotCorners::NAMES`].
    ///
    /// Tableau fixe de quatre cases, `None` pour un coin inactif.
    pub actions: [Option<Action>; 4],
}

// Par défaut : aucun coin actif, délai de 250 ms prêt à servir.
impl Default for HotCorners {
    fn default() -> Self {
        HotCorners {
            delay: 250,
            actions: [None, None, None, None],
        }
    }
}

impl HotCorners {
    /// Noms des coins dans le fichier ; l'indice dans ce tableau est
    /// l'indice dans `actions`. Constante associée au type : on l'écrit
    /// `HotCorners::NAMES`.
    pub const NAMES: [&'static str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

    /// Au moins un coin actif ? (Permet au compositeur de ne pas surveiller
    /// les coins quand aucun n'est réglé.) `Option::is_some` est passé
    /// directement comme fonction, sans écrire de fermeture.
    pub fn any(&self) -> bool {
        self.actions.iter().any(Option::is_some)
    }
}

/// Zone d'ancrage d'une fenêtre dans la zone utile de son écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapZone {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl SnapZone {
    /// Toutes les zones, pour les parcourir (voir `from_str` plus bas).
    pub const ALL: [SnapZone; 8] = [
        SnapZone::Left,
        SnapZone::Right,
        SnapZone::Top,
        SnapZone::Bottom,
        SnapZone::TopLeft,
        SnapZone::TopRight,
        SnapZone::BottomLeft,
        SnapZone::BottomRight,
    ];

    /// Nom dans la configuration (`snap "top-left"`). Prend `self` par
    /// valeur et non `&self` : le type est `Copy`, la copie ne coûte rien.
    pub fn name(self) -> &'static str {
        match self {
            SnapZone::Left => "left",
            SnapZone::Right => "right",
            SnapZone::Top => "top",
            SnapZone::Bottom => "bottom",
            SnapZone::TopLeft => "top-left",
            SnapZone::TopRight => "top-right",
            SnapZone::BottomLeft => "bottom-left",
            SnapZone::BottomRight => "bottom-right",
        }
    }

    /// Bords de la zone utile touchés : (gauche, droite, haut, bas).
    ///
    /// La zone utile est l'écran moins ce qu'occupent le dock et les
    /// panneaux. Une moitié gauche touche les bords gauche, haut et bas ; un
    /// quart supérieur gauche, seulement gauche et haut. Le compositeur en
    /// déduit la géométrie de la fenêtre ancrée. `use SnapZone::*` permet
    /// d'écrire `Left` au lieu de `SnapZone::Left` dans cette fonction.
    pub fn edges(self) -> (bool, bool, bool, bool) {
        use SnapZone::*;
        (
            matches!(self, Left | Top | Bottom | TopLeft | BottomLeft),
            matches!(self, Right | Top | Bottom | TopRight | BottomRight),
            matches!(self, Left | Right | Top | TopLeft | TopRight),
            matches!(self, Left | Right | Bottom | BottomLeft | BottomRight),
        )
    }
}

// Lecture d'un nom de zone : on cherche dans `ALL` la zone dont le nom
// correspond, plutôt que de répéter la liste des noms. `ok_or_else`
// transforme le `None` de `find` en erreur.
impl std::str::FromStr for SnapZone {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        SnapZone::ALL
            .into_iter()
            .find(|z| z.name() == s)
            .ok_or_else(|| {
                format!("zone d'ancrage inconnue « {s} » (left, right, top, bottom, top-left…)")
            })
    }
}

/// Erreur de chargement ou d'interprétation de la configuration.
///
/// `thiserror::Error` est une macro `derive` fournie par la bibliothèque
/// `thiserror` : elle écrit les implémentations de `Display` et de `Error`
/// à partir des attributs `#[error("…")]`, qui donnent le message de chaque
/// variante (`{path}`, `{0}` renvoient aux champs). `#[from]` génère en
/// plus une conversion automatique : c'est elle qui permet d'écrire
/// `text.parse()?` sur du KDL, l'erreur `KdlError` devenant
/// `ConfigError::Syntax` au passage du `?`.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Fichier illisible (droits, disque…), avec son chemin.
    #[error("lecture de {path} impossible : {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Texte qui n'est pas du KDL valide (accolade manquante…).
    #[error("syntaxe KDL invalide : {0}")]
    Syntax(#[from] kdl::KdlError),
    /// KDL valide mais sens incorrect : nœud inconnu, mauvais type, valeur
    /// hors bornes. `node` nomme le nœud en cause.
    #[error("nœud `{node}` : {message}")]
    Invalid { node: String, message: String },
}

/// Raccourci pour fabriquer un [`ConfigError::Invalid`].
///
/// `impl Into<String>` accepte un `&str` comme une `String` (convertis
/// par `into()`), ce qui évite des `.to_owned()` chez les appelants.
/// `pub(crate)` : partagé avec `state.rs` et `edit.rs`, invisible hors de
/// la bibliothèque.
pub(crate) fn invalid(node: &str, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        node: node.to_owned(),
        message: message.into(),
    }
}

// La configuration par défaut est la configuration embarquée, lue comme
// n'importe quel fichier : il n'y a qu'une seule source de vérité.
// `expect` arrête le programme (panique) avec ce message si la lecture
// échoue ; c'est acceptable car le texte est fixé à la compilation, et le
// test `default_config_parses` garantit qu'il est valide.
impl Default for Config {
    fn default() -> Self {
        Config::parse(DEFAULT_CONFIG).expect("la configuration embarquée doit être valide")
    }
}

// Chargement et lecture de la configuration.
impl Config {
    /// Chemin attendu du fichier utilisateur, s'il peut être déterminé.
    ///
    /// Suit la spécification XDG : `$XDG_CONFIG_HOME` s'il est défini et
    /// absolu (la spécification demande d'ignorer un chemin relatif), sinon
    /// `$HOME/.config`. `None` si aucune des deux variables n'est
    /// utilisable. Le `?` final sort de la fonction avec `None` dans ce cas.
    pub fn user_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("waystep").join("waystep.kdl"))
    }

    /// Charge le fichier utilisateur ; renvoie la configuration par défaut s'il n'existe pas.
    ///
    /// Appelée au démarrage du compositeur. Un fichier présent mais
    /// invalide donne une erreur : on ne retombe pas en silence sur la
    /// configuration par défaut.
    pub fn load() -> Result<Config, ConfigError> {
        match Self::user_path() {
            Some(path) if path.exists() => Self::load_from(&path),
            _ => Ok(Config::default()),
        }
    }

    /// Charge un fichier précis.
    ///
    /// `map_err` convertit l'erreur d'entrée-sortie en `ConfigError::Io`
    /// en y joignant le chemin, avant que `?` ne la propage.
    pub fn load_from(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_owned(),
            source,
        })?;
        Config::parse(&text)
    }

    /// Interprète un texte KDL.
    ///
    /// Fonction centrale du module, utilisée pour le fichier utilisateur,
    /// la configuration embarquée, la vérification avant enregistrement
    /// (`ConfigEditor::save`) et les tests.
    ///
    /// Règles : un nœud inconnu est une erreur (une faute de frappe ne
    /// passe pas inaperçue) ; un nœud répété remplace le précédent, sauf
    /// ceux qui s'accumulent (`autostart`, `output`, le contenu de `binds`
    /// et de `dock`) ; un nœud absent garde la valeur par défaut.
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        // Étape 1 : analyse syntaxique KDL. Une erreur de syntaxe devient
        // `ConfigError::Syntax` grâce au `#[from]` de `ConfigError`.
        let doc: KdlDocument = text.parse()?;
        // Étape 2 : valeurs par défaut de chaque champ, écrites ici
        // explicitement. Ne pas confondre avec `Config::default()`, qui lit
        // la configuration embarquée (et appelle cette fonction).
        let mut config = Config {
            terminal: vec!["foot".to_owned()],
            autostart: Vec::new(),
            binds: Vec::new(),
            dock: Vec::new(),
            dockapps: Vec::new(),
            outputs: Vec::new(),
            keyboard: Keyboard::default(),
            icon_theme: None,
            theme: "next".to_owned(),
            placement: Placement::default(),
            menu: Menu::default(),
            workspaces: default_workspaces(4),
            xwayland: true,
            edge_snapping: true,
            focus_mode: FocusMode::Click,
            raise_delay: 0,
            edge_resistance: 10,
            edge_workspace_delay: 0,
            hot_corners: HotCorners::default(),
            balloons: true,
            clip_attract: false,
            language: Language::default(),
            locale: Locale::default(),
        };

        // Étape 3 : chaque nœud racine, dans l'ordre du fichier, met à jour
        // son champ. Les nœuds simples sont lus par les petites fonctions
        // `single_string`, `single_bool`, `single_int` ; les blocs par une
        // fonction `parse_…` dédiée. Toute erreur interrompt la lecture.
        for node in doc.nodes() {
            let name = node.name().value();
            match name {
                "terminal" => config.terminal = command_args(node)?,
                "autostart" => config.autostart.push(command_args(node)?),
                // Blocs à enfants : `children()` renvoie `None` pour un nœud
                // sans accolades, d'où le `if let Some(…)`.
                "binds" => {
                    if let Some(children) = node.children() {
                        for bind in children.nodes() {
                            let bind = parse_bind(bind)?;
                            // Une combinaison déjà vue est remplacée : en
                            // cas de blocs `binds` en double, le dernier
                            // gagne — même règle que l'édition par les
                            // préférences, qui modifie le dernier bloc.
                            config
                                .binds
                                .retain(|b| b.mods != bind.mods || b.key != bind.key);
                            config.binds.push(bind);
                        }
                    }
                }
                "dock" => {
                    // Un second bloc `dock` remplace le premier (dernier
                    // gagne) : sinon les préférences, qui réécrivent le
                    // dernier bloc, sembleraient sans effet face au
                    // premier, encore lu.
                    config.dock.clear();
                    config.dockapps.clear();
                    if let Some(children) = node.children() {
                        for item in children.nodes() {
                            if item.name().value() == "dockapp" {
                                config.dockapps.push(command_args(item)?);
                            } else {
                                config.dock.push(parse_launcher(item)?);
                            }
                        }
                    }
                }
                "output" => {
                    // Deux blocs pour le même écran : le dernier gagne
                    // (l'édition par les préférences remplace aussi le
                    // dernier). Un seul réglage par écran reste donc en
                    // mémoire, lu et écrit au même endroit.
                    let o = parse_output(node)?;
                    config.outputs.retain(|x| x.name != o.name);
                    config.outputs.push(o);
                }
                "keyboard" => config.keyboard = parse_keyboard(node)?,
                "icon-theme" => config.icon_theme = Some(single_string(node)?),
                // Thème : le nom doit figurer dans `THEMES` ; le message
                // d'erreur liste les noms permis.
                "theme" => {
                    let s = single_string(node)?;
                    match s.as_str() {
                        t if THEMES.iter().any(|(n, _)| *n == t) => config.theme = s,
                        other => {
                            let names: Vec<&str> = THEMES.iter().map(|(n, _)| *n).collect();
                            return Err(invalid(
                                name,
                                format!("`{other}` : {} attendu", names.join(", ")),
                            ));
                        }
                    }
                }
                "workspaces" => config.workspaces = parse_workspaces(node)?,
                "language" => {
                    config.language = match single_string(node)?.as_str() {
                        "auto" => Language::Auto,
                        "fr" => Language::Fr,
                        "en" => Language::En,
                        "de" => Language::De,
                        "it" => Language::It,
                        "es" => Language::Es,
                        "pt" => Language::Pt,
                        other => {
                            return Err(invalid(
                                name,
                                format!("`{other}` : auto, fr, en, de, it, es ou pt attendu"),
                            ))
                        }
                    }
                }
                // Locale : un enfant par variable. `map(|c| c.nodes())
                // .unwrap_or_default()` donne la liste des enfants, ou une
                // liste vide s'il n'y a pas de bloc (idiome répété dans tout
                // le fichier).
                "locale" => {
                    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        let key = child.name().value();
                        if !Locale::KEYS.contains(&key) {
                            return Err(invalid(
                                key,
                                "lang, time, numeric, monetary, paper ou measurement attendu",
                            ));
                        }
                        config.locale.set(key, Some(single_string(child)?));
                    }
                }
                "xwayland" => config.xwayland = single_bool(node)?,
                "edge-snapping" => config.edge_snapping = single_bool(node)?,
                "focus-mode" => {
                    config.focus_mode = match single_string(node)?.as_str() {
                        "click" => FocusMode::Click,
                        "sloppy" => FocusMode::Sloppy,
                        other => {
                            return Err(invalid(
                                name,
                                format!("`{other}` : click ou sloppy attendu"),
                            ))
                        }
                    }
                }
                // Délais et distances : bornés par `single_int`, puis
                // convertis par `as` en entier non signé (sans risque, la
                // borne basse étant 0). `10_000` : le `_` sépare les
                // milliers pour la lisibilité.
                "raise-delay" => config.raise_delay = single_int(node, 0, 10_000)? as u32,
                "edge-resistance" => config.edge_resistance = single_int(node, 0, 64)? as u32,
                "edge-workspace-delay" => {
                    config.edge_workspace_delay = single_int(node, 0, 10_000)? as u32
                }
                "balloons" => config.balloons = single_bool(node)?,
                "clip-attract" => config.clip_attract = single_bool(node)?,
                "hot-corners" => config.hot_corners = parse_hot_corners(node)?,
                // `menu "Titre" { … }` : le titre en argument, les entrées
                // en enfants (lus récursivement).
                "menu" => {
                    config.menu = Menu {
                        title: single_string(node)?,
                        items: parse_menu_items(node)?,
                    }
                }
                "placement" => {
                    config.placement = match single_string(node)?.as_str() {
                        "smart" => Placement::Smart,
                        "cascade" => Placement::Cascade,
                        "center" => Placement::Center,
                        other => {
                            return Err(invalid(
                                name,
                                format!("`{other}` : smart, cascade ou center attendu"),
                            ))
                        }
                    }
                }
                other => return Err(invalid(other, "nœud inconnu")),
            }
        }
        Ok(config)
    }
}

// --- Lecture des nœuds -------------------------------------------------------
//
// Petites fonctions de lecture, chacune pour une forme de nœud. Elles
// prennent le nœud par emprunt (`&KdlNode`) : elles le lisent sans en
// devenir propriétaires, et copient (`clone`) seulement les chaînes
// qu'elles gardent.

/// Arguments positionnels chaînes d'un nœud, au moins un.
///
/// Forme des commandes : `terminal "foot" "-e" "fish"`, `autostart …`,
/// `spawn …`, `dockapp …`. Le caractère nul est refusé car il ne peut pas
/// figurer dans un argument de programme Unix (chaînes C). Le premier
/// argument (le programme) ne doit pas être vide.
pub(crate) fn command_args(node: &KdlNode) -> Result<Vec<String>, ConfigError> {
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
            KdlValue::String(s) if s.contains('\0') => {
                return Err(invalid(name, "caractère nul interdit"))
            }
            KdlValue::String(s) => args.push(s.clone()),
            _ => return Err(invalid(name, "chaque argument doit être une chaîne")),
        }
    }
    if args.first().is_none_or(|a| a.trim().is_empty()) {
        return Err(invalid(name, "une commande est attendue"));
    }
    Ok(args)
}

/// Unique argument chaîne d'un nœud.
///
/// Le motif de tranche `[entry]` ne correspond qu'à une liste d'exactement
/// un élément ; la garde `if entry.name().is_none()` exclut une propriété
/// (`clé=valeur`). Tout autre cas tombe dans la branche `_`.
fn single_string(node: &KdlNode) -> Result<String, ConfigError> {
    let name = node.name().value();
    match node.entries() {
        [entry] if entry.name().is_none() => match entry.value() {
            KdlValue::String(s) if s.contains('\0') => Err(invalid(name, "caractère nul interdit")),
            KdlValue::String(s) => Ok(s.clone()),
            _ => Err(invalid(name, "une chaîne est attendue")),
        },
        _ => Err(invalid(name, "exactement une chaîne est attendue")),
    }
}

/// Unique argument entier d'un nœud, borné.
///
/// La bibliothèque `kdl` représente les entiers en `i128` : on compare
/// dans ce type avant de convertir en `i32`, pour qu'une valeur énorme
/// soit refusée au lieu d'être tronquée par la conversion.
fn single_int(node: &KdlNode, min: i32, max: i32) -> Result<i32, ConfigError> {
    let name = node.name().value();
    match node.entries() {
        [entry] if entry.name().is_none() => match entry.value() {
            KdlValue::Integer(i) if (min as i128..=max as i128).contains(i) => Ok(*i as i32),
            _ => Err(invalid(
                name,
                format!("un entier entre {min} et {max} est attendu"),
            )),
        },
        _ => Err(invalid(name, "exactement un entier est attendu")),
    }
}

/// `keyboard { layout "fr"; repeat-delay 300; … }` : on part des valeurs
/// par défaut et chaque enfant présent en remplace une.
fn parse_keyboard(node: &KdlNode) -> Result<Keyboard, ConfigError> {
    let mut kb = Keyboard::default();
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        match child.name().value() {
            "layout" => kb.layout = single_string(child)?,
            "variant" => kb.variant = single_string(child)?,
            "options" => kb.options = Some(single_string(child)?),
            "repeat-delay" => kb.repeat_delay = single_int(child, 100, 5000)?,
            "repeat-rate" => kb.repeat_rate = single_int(child, 1, 100)?,
            other => return Err(invalid(other, "réglage de clavier inconnu")),
        }
    }
    Ok(kb)
}

/// `drawer "Internet" icon="folder" { launcher "firefox"; … }`
///
/// Un tiroir ne contient que des lanceurs (pas de tiroir dans un tiroir,
/// pas de dock-app). Le résultat est un [`Launcher`] sans commande, dont
/// le champ `drawer` est rempli.
fn parse_drawer(node: &KdlNode) -> Result<Launcher, ConfigError> {
    // Étape 1 : arguments du nœud. On examine chaque entrée sous forme de
    // couple (nom de propriété éventuel, valeur) : `(None, chaîne)` est
    // un argument positionnel (le nom, accepté une seule fois),
    // `(Some("icon"), chaîne)` la propriété `icon=`.
    let mut name = None;
    let mut icon = None;
    for entry in node.entries() {
        match (entry.name().map(|n| n.value()), entry.value()) {
            (None, KdlValue::String(s)) if name.is_none() => name = Some(s.clone()),
            (Some("icon"), KdlValue::String(s)) => icon = Some(s.clone()),
            _ => {
                return Err(invalid(
                    "drawer",
                    "drawer \"nom\" [icon=\"…\"] { launcher … } attendu",
                ))
            }
        }
    }
    // Étape 2 : le nom est obligatoire, puis les lanceurs du bloc.
    let name = name.ok_or_else(|| invalid("drawer", "un nom est attendu"))?;
    let mut items = Vec::new();
    for item in node.children().map(|c| c.nodes()).unwrap_or_default() {
        if item.name().value() != "launcher" {
            return Err(invalid(
                "drawer",
                "seuls des `launcher` vont dans un tiroir",
            ));
        }
        items.push(parse_launcher(item)?);
    }
    Ok(Launcher {
        icon,
        drawer: Some(Drawer { name, items }),
        ..Default::default()
    })
}

/// Un élément du dock ou du Clip : `launcher "prog" "arg" icon="…"
/// app-id="…"`, ou un tiroir (délégué à `parse_drawer`).
///
/// Partagée avec `state.rs`, qui relit le dock et le Clip de `state.kdl`
/// avec la même syntaxe. Les `dockapp` sont triés par l'appelant avant
/// d'arriver ici.
pub(crate) fn parse_launcher(node: &KdlNode) -> Result<Launcher, ConfigError> {
    let name = node.name().value();
    if name == "drawer" {
        return parse_drawer(node);
    }
    if name != "launcher" {
        return Err(invalid(
            name,
            "seuls `launcher`, `drawer` et `dockapp` sont permis dans `dock`",
        ));
    }
    // Même principe que pour les tiroirs : arguments positionnels pour la
    // commande, propriétés `icon` et `app-id`. Les branches sont essayées
    // dans l'ordre : la première refuse le caractère nul quelle que soit
    // l'entrée (`_` accepte tout nom).
    let mut command = Vec::new();
    let mut icon = None;
    let mut app_id = None;
    for entry in node.entries() {
        match (entry.name().map(|n| n.value()), entry.value()) {
            (_, KdlValue::String(s)) if s.contains('\0') => {
                return Err(invalid(name, "caractère nul interdit"))
            }
            (None, KdlValue::String(s)) => command.push(s.clone()),
            (Some("icon"), KdlValue::String(s)) => icon = Some(s.clone()),
            (Some("app-id"), KdlValue::String(s)) => app_id = Some(s.clone()),
            (Some(other), _) => return Err(invalid(name, format!("propriété inconnue `{other}`"))),
            _ => return Err(invalid(name, "chaque argument doit être une chaîne")),
        }
    }
    if command.is_empty() {
        return Err(invalid(name, "une commande est attendue"));
    }
    if command[0].trim().is_empty() {
        return Err(invalid(name, "une commande est attendue"));
    }
    Ok(Launcher {
        command,
        icon,
        app_id,
        drawer: None,
    })
}

/// `output "DP-1" { scale 2; mode "2560x1440@59.95"; transform "90";
/// position x=0 y=0; }`
///
/// Le facteur d'échelle (scale) agrandit tout l'affichage pour les écrans
/// à haute densité (HiDPI) ; il est limité à 1.0–4.0 et peut être écrit
/// en entier (`2`) ou en décimal (`1.5`). La position place l'écran dans
/// l'espace commun à tous les écrans, en points (pixels divisés par le
/// facteur d'échelle).
fn parse_output(node: &KdlNode) -> Result<OutputConfig, ConfigError> {
    // Étape 1 : le nom de la sortie, unique argument obligatoire.
    let [entry] = node.entries() else {
        return Err(invalid(
            "output",
            "un nom de sortie est attendu : output \"eDP-1\" { … }",
        ));
    };
    let KdlValue::String(name) = entry.value() else {
        return Err(invalid("output", "le nom de sortie doit être une chaîne"));
    };
    let mut out = OutputConfig {
        name: name.clone(),
        scale: None,
        mode: None,
        transform: None,
        position: None,
    };
    // Étape 2 : les réglages, un enfant chacun.
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        match child.name().value() {
            "scale" => {
                let scale = match child.entries().first().map(|e| e.value()) {
                    Some(KdlValue::Float(f)) => *f,
                    Some(KdlValue::Integer(i)) => *i as f64,
                    _ => return Err(invalid("scale", "un nombre est attendu")),
                };
                if !(1.0..=4.0).contains(&scale) {
                    return Err(invalid("scale", "valeur attendue entre 1.0 et 4.0"));
                }
                out.scale = Some(scale);
            }
            // `.parse()` appelle l'implémentation de `FromStr` (le type
            // visé est déduit du champ) ; `map_err` place son message
            // dans un `ConfigError` qui nomme le nœud.
            "mode" => {
                out.mode = Some(
                    single_string(child)?
                        .parse()
                        .map_err(|e| invalid("mode", e))?,
                )
            }
            "transform" => {
                out.transform = Some(
                    single_string(child)?
                        .parse()
                        .map_err(|e| invalid("transform", e))?,
                )
            }
            // `position x=… y=…` : deux propriétés entières, dans
            // n'importe quel ordre. `i32::try_from` échoue (→ `None`) pour
            // une valeur hors de l'intervalle d'un `i32`. Les autres
            // entrées sont ignorées.
            "position" => {
                let mut x = None;
                let mut y = None;
                for e in child.entries() {
                    let v = match e.value() {
                        KdlValue::Integer(i) => i32::try_from(*i).ok(),
                        _ => None,
                    };
                    match e.name().map(|n| n.value()) {
                        Some("x") => x = v,
                        Some("y") => y = v,
                        _ => {}
                    }
                }
                let (Some(x), Some(y)) = (x, y) else {
                    return Err(invalid("position", "position x=… y=… attendu"));
                };
                out.position = Some((x, y));
            }
            other => return Err(invalid(other, "réglage de sortie inconnu")),
        }
    }
    Ok(out)
}

/// Un raccourci du bloc `binds` : `"Super+Q" { close; }`.
///
/// Le nom du nœud est la combinaison de touches ; son unique enfant est
/// l'action. `let [action] = actions else { … }` vérifie qu'il y a
/// exactement un enfant et le nomme en une seule instruction.
fn parse_bind(node: &KdlNode) -> Result<Bind, ConfigError> {
    let combo = node.name().value();
    let (mods, key) = parse_combo(combo)?;

    let actions = node.children().map(|c| c.nodes()).unwrap_or_default();
    let [action] = actions else {
        return Err(invalid(combo, "exactement une action est attendue"));
    };

    let action = parse_action(action, combo)?;

    Ok(Bind { mods, key, action })
}

/// `hot-corners { delay 250; top-left { workspace-previous; } … }`
///
/// `delay` est traité à part (puis `continue` passe à l'enfant suivant) ;
/// tout autre enfant doit être un nom de coin, dont la position dans
/// `HotCorners::NAMES` donne la case du tableau `actions`.
fn parse_hot_corners(node: &KdlNode) -> Result<HotCorners, ConfigError> {
    let mut hc = HotCorners::default();
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let name = child.name().value();
        if name == "delay" {
            hc.delay = single_int(child, 0, 10_000)? as u32;
            continue;
        }
        let Some(corner) = HotCorners::NAMES.iter().position(|n| *n == name) else {
            return Err(invalid(
                name,
                "coin inconnu : top-left, top-right, bottom-left, bottom-right ou delay",
            ));
        };
        let actions = child.children().map(|c| c.nodes()).unwrap_or_default();
        let [action] = actions else {
            return Err(invalid(name, "exactement une action est attendue"));
        };
        hc.actions[corner] = Some(parse_action(action, name)?);
    }
    Ok(hc)
}

/// Unique argument booléen d'un nœud : `#true` ou `#false` (syntaxe KDL 2).
fn single_bool(node: &KdlNode) -> Result<bool, ConfigError> {
    match node.entries() {
        [e] if e.name().is_none() => match e.value() {
            KdlValue::Bool(b) => Ok(*b),
            _ => Err(invalid(node.name().value(), "#true ou #false attendu")),
        },
        _ => Err(invalid(node.name().value(), "#true ou #false attendu")),
    }
}

/// Action décrite par un nœud (`terminal`, `spawn "cmd"`…) ; `context`
/// nomme le nœud parent dans les messages d'erreur.
///
/// Partagée par les raccourcis, le menu et les coins actifs. Les numéros
/// de bureau sont écrits à partir de 1 dans le fichier (plus naturel pour
/// l'utilisateur) et stockés à partir de 0 (indice de tableau), d'où le
/// `- 1`. Le `match` entier est enveloppé dans `Ok(…)` ; la branche
/// d'erreur en sort plus tôt par `return`.
fn parse_action(action: &KdlNode, context: &str) -> Result<Action, ConfigError> {
    Ok(match action.name().value() {
        "terminal" => Action::Terminal,
        "close" => Action::Close,
        "quit" => Action::Quit,
        "maximize" => Action::Maximize,
        "fullscreen" => Action::Fullscreen,
        "miniaturize" => Action::Miniaturize,
        "spawn" => Action::Spawn(command_args(action)?),
        "workspace" => Action::Workspace(single_int(action, 1, 32)? as usize - 1),
        "move-to-workspace" => Action::MoveToWorkspace(single_int(action, 1, 32)? as usize - 1),
        "workspace-next" => Action::WorkspaceNext,
        "focus-next" => Action::FocusNext,
        "keep-on-top" => Action::KeepOnTop,
        "keep-at-bottom" => Action::KeepAtBottom,
        "omnipresent" => Action::Omnipresent,
        "focus-previous" => Action::FocusPrevious,
        "workspace-previous" => Action::WorkspacePrevious,
        // L'annotation `|e: String|` précise le type de l'erreur de
        // `parse`, que le compilateur ne peut pas deviner seul ici.
        "snap" => {
            let zone = single_string(action)?;
            Action::Snap(zone.parse().map_err(|e: String| invalid(context, e))?)
        }
        "restore" => Action::Restore,
        other => return Err(invalid(context, format!("action inconnue `{other}`"))),
    })
}

/// `workspaces 4` (nombre) ou `workspaces "Principal" "Web" …` (noms).
///
/// La forme est reconnue au type du premier argument : un entier seul
/// donne des noms par défaut, sinon on attend des chaînes (lues comme une
/// commande, au moins une). Dans les deux cas, 32 bureaux au plus.
fn parse_workspaces(node: &KdlNode) -> Result<Vec<String>, ConfigError> {
    let name = node.name().value();
    if let [entry] = node.entries() {
        if let KdlValue::Integer(_) = entry.value() {
            return Ok(default_workspaces(single_int(node, 1, 32)? as usize));
        }
    }
    let names = command_args(node)?;
    if names.len() > 32 {
        return Err(invalid(name, "32 bureaux au plus"));
    }
    Ok(names)
}

/// Entrées d'un menu ou sous-menu.
///
/// Récursive : un `submenu` relit ses propres enfants par un nouvel appel.
/// Pour `item`, le libellé sert de contexte aux erreurs de l'action.
fn parse_menu_items(node: &KdlNode) -> Result<Vec<MenuItem>, ConfigError> {
    let mut items = Vec::new();
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let name = child.name().value();
        items.push(match name {
            "item" => {
                let label = single_string(child)?;
                let actions = child.children().map(|c| c.nodes()).unwrap_or_default();
                let [action] = actions else {
                    return Err(invalid(&label, "exactement une action est attendue"));
                };
                // `action` est lu avant que `label` ne soit déplacé dans la
                // structure : l'ordre des champs dans l'expression compte,
                // car `parse_action` emprunte encore `label`.
                MenuItem::Action {
                    action: parse_action(action, &label)?,
                    label,
                }
            }
            "submenu" => MenuItem::Submenu {
                label: single_string(child)?,
                items: parse_menu_items(child)?,
            },
            "applications" => MenuItem::Applications,
            "windows" => MenuItem::Windows,
            "workspaces" => MenuItem::Workspaces,
            "themes" => MenuItem::Themes,
            other => return Err(invalid(
                other,
                "item, submenu, applications, windows, workspaces ou themes attendu dans un menu",
            )),
        });
    }
    Ok(items)
}

/// Découpe `Super+Shift+E` en modificateurs et touche.
///
/// La touche est le dernier élément ; les précédents sont des
/// modificateurs, reconnus sans tenir compte de la casse et sous leurs
/// noms courants ou X11 (`Mod4` = Super, `Mod1` = Alt). La touche est
/// gardée telle quelle : c'est un nom de keysym XKB, résolu plus tard par
/// le compositeur.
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

// Tests de lecture de la configuration. `#[cfg(test)]` : module compilé
// seulement par `cargo test`. Chaque fonction `#[test]` est exécutée
// isolément ; `unwrap()` y fait échouer le test si la lecture échoue, et
// `is_err()` vérifie au contraire qu'une configuration fautive est
// refusée. Les textes KDL sont des chaînes brutes `r#"…"#`, où les
// guillemets n'ont pas à être échappés.
#[cfg(test)]
mod tests {
    use super::*;

    /// La configuration embarquée se lit sans erreur (sinon
    /// `Config::default()` paniquerait au démarrage) et permet de quitter.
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

    /// Dock (lanceurs et dock-apps séparés), puis sorties : échelle
    /// entière ou décimale, mode avec ou sans fréquence, rotation,
    /// position, et refus des valeurs mal formées.
    #[test]
    fn dock_and_outputs() {
        let c = Config::parse(
            r#"
            dock {
                launcher "foot"
                launcher "firefox" "--new-window" icon="firefox"
                dockapp "waystep-clock"
            }
            output "winit" { scale 1.5; }
            output "DP-1" { scale 2; }
            "#,
        )
        .unwrap();
        assert_eq!(c.dock.len(), 2);
        assert_eq!(c.dock[1].command, vec!["firefox", "--new-window"]);
        assert_eq!(c.dock[1].icon.as_deref(), Some("firefox"));
        assert_eq!(c.dockapps, vec![vec!["waystep-clock".to_owned()]]);
        assert_eq!(c.output_scale("winit"), Some(1.5));
        assert_eq!(c.output_scale("DP-1"), Some(2.0));
        assert_eq!(c.output_scale("HDMI-A-1"), None);
        assert!(Config::parse(r#"output "x" { scale 9.0; }"#).is_err());
        let c = Config::parse(
            r#"
            output "DP-1" { mode "2560x1440@59.95"; position x=0 y=0; }
            output "HDMI-A-1" { mode "1920x1080"; transform "90"; position x=2560 y=0; }
            "#,
        )
        .unwrap();
        let dp = c.output("DP-1").unwrap();
        assert_eq!(
            dp.mode,
            Some(OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 59950
            })
        );
        let hdmi = c.output("HDMI-A-1").unwrap();
        assert_eq!(hdmi.transform, Some(OutputTransform::Rotate90));
        assert_eq!(hdmi.position, Some((2560, 0)));
        assert_eq!(hdmi.mode.unwrap().refresh_mhz, 0);
        assert!(Config::parse(r#"output "x" { mode "1920*1080"; }"#).is_err());
        assert!(Config::parse(r#"output "x" { transform "45"; }"#).is_err());
        assert!(Config::parse(r#"output "x" { position x=1; }"#).is_err());
        assert!(Config::parse(r#"dock { launcher icon="x"; }"#).is_err());
    }

    /// Blocs racine en double (`output`, `dock`, `binds`) : le dernier
    /// gagne, comme le bloc que les préférences modifient — sinon un
    /// réglage appliqué semblerait sans effet.
    #[test]
    fn duplicate_blocks_last_one_wins() {
        let c = Config::parse(
            r#"
            output "DP-1" { scale 1; }
            output "DP-1" { scale 2; }
            dock {
                launcher "foot"
            }
            dock {
                launcher "firefox"
                dockapp "waystep-clock"
            }
            binds {
                "Super+Q" { close; }
            }
            binds {
                "Super+Q" { spawn "foot"; }
                "Super+X" { quit; }
            }
            "#,
        )
        .unwrap();
        // Un seul réglage par écran, et c'est le dernier.
        assert_eq!(c.outputs.len(), 1);
        assert_eq!(c.output_scale("DP-1"), Some(2.0));
        // Le second bloc `dock` a remplacé le premier.
        assert_eq!(c.dock.len(), 1);
        assert_eq!(c.dock[0].command, vec!["firefox"]);
        assert_eq!(c.dockapps, vec![vec!["waystep-clock".to_owned()]]);
        // La combinaison en double n'apparaît qu'une fois, avec l'action
        // du dernier bloc ; l'autre combinaison est gardée.
        assert_eq!(c.binds.len(), 2);
        let q = c.binds.iter().find(|b| b.key == "Q").unwrap();
        assert_eq!(q.action, Action::Spawn(vec!["foot".into()]));
    }

    #[test]
    fn keyboard_and_icon_theme() {
        let c = Config::parse(
            r#"
            keyboard {
                layout "fr"
                variant "oss"
                options "compose:ralt"
                repeat-delay 300
                repeat-rate 40
            }
            icon-theme "Papirus"
            "#,
        )
        .unwrap();
        assert_eq!(c.keyboard.layout, "fr");
        assert_eq!(c.keyboard.variant, "oss");
        assert_eq!(c.keyboard.options.as_deref(), Some("compose:ralt"));
        assert_eq!((c.keyboard.repeat_delay, c.keyboard.repeat_rate), (300, 40));
        assert_eq!(c.icon_theme.as_deref(), Some("Papirus"));
        // Valeurs par défaut : libxkbcommon décide de la disposition.
        assert_eq!(Config::parse("").unwrap().keyboard, Keyboard::default());
        assert!(Config::parse("keyboard { repeat-rate 0; }").is_err());
        assert!(Config::parse("keyboard { layout 3; }").is_err());
    }

    #[test]
    fn placement_and_window_actions() {
        assert_eq!(Config::parse("").unwrap().placement, Placement::Smart);
        let c = Config::parse(
            r#"
            placement "cascade"
            binds {
                "Super+Up" { maximize; }
                "Super+F" { fullscreen; }
                "Super+M" { miniaturize; }
            }
            "#,
        )
        .unwrap();
        assert_eq!(c.placement, Placement::Cascade);
        let actions: Vec<_> = c.binds.iter().map(|b| b.action.clone()).collect();
        assert_eq!(
            actions,
            [Action::Maximize, Action::Fullscreen, Action::Miniaturize]
        );
        assert!(Config::parse(r#"placement "random""#).is_err());
        let c =
            Config::parse(r#"binds { "Super+H" { snap "top-left"; }; "Super+J" { restore; }; }"#)
                .unwrap();
        assert_eq!(c.binds[0].action, Action::Snap(SnapZone::TopLeft));
        assert_eq!(c.binds[1].action, Action::Restore);
        assert!(Config::parse(r#"binds { "Super+H" { snap "middle"; }; }"#).is_err());
    }

    /// Le menu par défaut écrit en Rust (`Menu::default`) et celui de la
    /// configuration embarquée doivent rester identiques. Vérifie aussi un
    /// menu personnalisé avec sous-menu, et les refus (entrée sans action,
    /// nœud inconnu, menu sans titre).
    #[test]
    fn root_menu() {
        assert_eq!(Config::parse("").unwrap().menu, Menu::default());
        // La configuration embarquée décrit le menu par défaut.
        assert_eq!(Config::default().menu, Menu::default());
        let c = Config::parse(
            r#"
            menu "Racine" {
                item "Navigateur" { spawn "firefox" "--new-window"; }
                submenu "Outils" {
                    item "Moniteur" { spawn "foot" "htop"; }
                    windows
                }
                applications
            }
            "#,
        )
        .unwrap();
        assert_eq!(c.menu.title, "Racine");
        assert_eq!(
            c.menu.items,
            [
                MenuItem::Action {
                    label: "Navigateur".into(),
                    action: Action::Spawn(vec!["firefox".into(), "--new-window".into()]),
                },
                MenuItem::Submenu {
                    label: "Outils".into(),
                    items: vec![
                        MenuItem::Action {
                            label: "Moniteur".into(),
                            action: Action::Spawn(vec!["foot".into(), "htop".into()]),
                        },
                        MenuItem::Windows,
                    ],
                },
                MenuItem::Applications,
            ]
        );
        assert!(Config::parse(r#"menu "M" { item "x"; }"#).is_err());
        assert!(Config::parse(r#"menu "M" { truc; }"#).is_err());
        assert!(Config::parse(r#"menu { windows; }"#).is_err());
    }

    /// Bureaux (nombre ou noms, numéros 1 → indice 0 dans les actions),
    /// puis, dans le même test, les réglages booléens et numériques de
    /// comportement et les coins actifs.
    #[test]
    fn workspaces() {
        assert_eq!(Config::parse("").unwrap().workspaces.len(), 4);
        assert_eq!(Config::parse("").unwrap().workspaces[0], "Bureau 1");
        assert_eq!(
            Config::parse("workspaces 2").unwrap().workspaces,
            ["Bureau 1", "Bureau 2"]
        );
        assert_eq!(
            Config::parse(r#"workspaces "Principal" "Web""#)
                .unwrap()
                .workspaces,
            ["Principal", "Web"]
        );
        assert!(Config::parse("workspaces 0").is_err());
        assert!(Config::parse("workspaces").is_err());
        let c = Config::parse(
            r#"
            binds {
                "Super+2" { workspace 2; }
                "Super+Shift+2" { move-to-workspace 2; }
                "Super+Right" { workspace-next; }
                "Super+Left" { workspace-previous; }
            }
            "#,
        )
        .unwrap();
        let actions: Vec<_> = c.binds.iter().map(|b| b.action.clone()).collect();
        assert_eq!(
            actions,
            [
                Action::Workspace(1),
                Action::MoveToWorkspace(1),
                Action::WorkspaceNext,
                Action::WorkspacePrevious
            ]
        );
        assert!(Config::parse(r#"binds { "Super+0" { workspace 0; } }"#).is_err());
        assert!(Config::parse("").unwrap().xwayland);
        assert!(!Config::parse("xwayland #false").unwrap().xwayland);
        assert!(Config::parse("xwayland 1").is_err());
        assert!(Config::parse(r#"terminal """#).is_err());
        assert!(Config::parse(r#"locale { lang "a\u{0}"; }"#).is_err());
        assert!(Config::parse("").unwrap().edge_snapping);
        let c = Config::parse(
            r#"focus-mode "sloppy"; raise-delay 300; edge-resistance 0; edge-workspace-delay 800
               balloons #false; clip-attract #true
               hot-corners { delay 100; top-left { focus-next; }; bottom-right { spawn "foot"; }; }"#,
        )
        .unwrap();
        assert_eq!(c.focus_mode, FocusMode::Sloppy);
        assert_eq!(
            (c.raise_delay, c.edge_resistance, c.edge_workspace_delay),
            (300, 0, 800)
        );
        assert!(!c.balloons && c.clip_attract);
        assert_eq!(c.hot_corners.delay, 100);
        assert_eq!(c.hot_corners.actions[0], Some(Action::FocusNext));
        assert!(c.hot_corners.actions[1].is_none());
        assert!(Config::parse("hot-corners { middle { quit; }; }").is_err());
        assert!(Config::parse(r#"focus-mode "auto""#).is_err());
        assert!(!Config::parse("edge-snapping #false").unwrap().edge_snapping);
    }

    #[test]
    fn language_and_locale() {
        let c = Config::parse(
            r#"
            language "en"
            locale {
                lang "en_US.UTF-8"
                time "fr_FR.UTF-8"
            }
            "#,
        )
        .unwrap();
        assert_eq!(c.language, Language::En);
        assert_eq!(
            c.locale.variables(),
            [("LANG", "en_US.UTF-8"), ("LC_TIME", "fr_FR.UTF-8")]
        );
        assert_eq!(Config::parse("").unwrap().language, Language::Auto);
        for (code, expected) in [
            ("fr", Language::Fr),
            ("en", Language::En),
            ("de", Language::De),
            ("it", Language::It),
            ("es", Language::Es),
            ("pt", Language::Pt),
        ] {
            assert_eq!(
                Config::parse(&format!("language \"{code}\""))
                    .unwrap()
                    .language,
                expected
            );
        }
        assert!(Config::parse(r#"language "zz""#).is_err());
        assert_eq!(
            Config::parse(r#"theme "brushed-metal""#).unwrap().theme,
            "brushed-metal"
        );
        assert_eq!(Config::parse("").unwrap().theme, "next");
        assert!(Config::parse(r#"theme "bogus""#).is_err());
        assert!(Config::parse(r#"locale { couleur "x"; }"#).is_err());
    }

    /// Chaque sorte d'erreur arrive dans la bonne variante de
    /// `ConfigError`. `matches!(…, Err(ConfigError::Invalid { .. }))`
    /// teste la variante sans regarder ses champs (`..`).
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
