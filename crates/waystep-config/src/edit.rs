// SPDX-License-Identifier: GPL-3.0-or-later
//! Modification du fichier de configuration par programme (outil de
//! préférences), en gardant les commentaires et la mise en forme de ce que
//! l'on ne touche pas.
//!
//! Qui s'en sert : l'outil de préférences (`waystep-prefs`, en ligne de
//! commande et en GTK4), le menu du compositeur (choix d'un thème,
//! attraction du Clip : appliqués puis enregistrés) et l'import Window Maker
//! ([`crate::wmaker`]). Tous passent par [`ConfigEditor`].
//!
//! Principe : le fichier n'est pas regénéré à partir de [`Config`]. On
//! garde le document KDL tel qu'il a été lu (la bibliothèque `kdl` conserve
//! les commentaires et les espaces de chaque nœud) et l'on remplace
//! seulement le nœud concerné, écrit sous forme de petit fragment KDL. Ce
//! qui n'est pas modifié reste octet pour octet ; les commentaires placés
//! avant un nœud remplacé sont reportés sur le nouveau.
//!
//! Avant d'écrire, [`ConfigEditor::save`] relit le résultat avec
//! [`Config::parse`] : on n'enregistre jamais un fichier que Waystep ne
//! saurait pas charger. L'écriture elle-même est atomique
//! (`write_atomic`), aussi utilisée par `state.rs`.
//!
//! Notions Rust rencontrées ici : `&mut self` (méthodes qui modifient
//! l'objet), `Option<&str>` en paramètre (argument facultatif), fermetures
//! appelées immédiatement pour regrouper des `?`, `pub(crate)` (visible
//! dans la crate, pas au-dehors), `use` local à une fonction.

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlValue};

use crate::{
    Config, ConfigError, Keyboard, Language, Launcher, Locale, OutputConfig, OutputTransform,
    Placement, DEFAULT_CONFIG,
};

/// Valeur KDL d'une chaîne, guillemets et échappements compris.
///
/// On délègue à la bibliothèque `kdl` plutôt que d'ajouter des guillemets
/// à la main : une commande contenant `"` ou `\` reste ainsi correctement
/// échappée. Toutes les chaînes écrites dans les fragments passent par ici.
pub fn quote(s: &str) -> String {
    KdlValue::String(s.to_owned()).to_string()
}

/// Inverse de `OutputTransform::from_str` (dans `lib.rs`) : le nom à écrire
/// dans le fichier. `&'static str` : chaîne littérale, valable pendant
/// toute l'exécution du programme, donc renvoyable sans propriétaire.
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
///
/// Les champs sont privés (pas de `pub`) : on ne modifie le document que
/// par les méthodes `set_…`, qui produisent toujours du KDL valide. Rien
/// n'est écrit sur disque avant [`ConfigEditor::save`].
pub struct ConfigEditor {
    /// Document KDL en mémoire, avec ses commentaires et sa mise en forme.
    doc: KdlDocument,
    /// Fichier d'origine, où `save` écrira.
    path: PathBuf,
}

impl ConfigEditor {
    /// Ouvre le fichier ; s'il n'existe pas, part de la configuration par
    /// défaut (commentée), qui sera écrite à l'enregistrement.
    ///
    /// `Self` désigne le type de l'`impl`, ici `ConfigEditor`. La garde
    /// `if e.kind() == NotFound` distingue le fichier absent (cas normal à
    /// la première utilisation) des vraies erreurs de lecture.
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
    ///
    /// `ok_or_else` transforme l'`Option` de `user_path` en `Result` : si
    /// aucun chemin ne peut être déterminé, on fabrique une erreur
    /// d'entrée-sortie explicite plutôt que de paniquer.
    pub fn open_user() -> Result<Self, ConfigError> {
        let path = Config::user_path().ok_or_else(|| ConfigError::Io {
            path: PathBuf::from("~/.config/waystep/waystep.kdl"),
            source: std::io::Error::other("ni XDG_CONFIG_HOME ni HOME"),
        })?;
        Self::open(&path)
    }

    /// Chemin du fichier édité.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Texte KDL actuel du document, modifications comprises.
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
    ///
    /// C'est le cœur du module : presque toutes les méthodes `set_…`
    /// construisent un fragment de texte puis appellent `put`. Passer par
    /// du texte KDL, relu par la bibliothèque, garantit un nœud bien formé
    /// et lisible, sans construire l'arbre à la main.
    fn put(
        &mut self,
        name: &str,
        first_arg: Option<&str>,
        snippet: &str,
    ) -> Result<(), ConfigError> {
        // Étape 1 : analyser le fragment et en extraire le nœud. `expect`
        // arrête le programme avec ce message si le fragment est vide :
        // c'est une erreur de programmation (les appelants fournissent
        // toujours un nœud), pas une erreur de l'utilisateur.
        let parsed: KdlDocument = snippet.parse()?;
        let mut node = parsed
            .nodes()
            .first()
            .cloned()
            .expect("fragment KDL d'un seul nœud");
        // Étape 2 : chercher le nœud à remplacer, puis emprunter la liste
        // des nœuds en écriture. L'ordre compte : `find` emprunte `self`
        // en lecture, ce qui est impossible tant que `nodes` (emprunt en
        // écriture) est vivant. Le compilateur interdit ce chevauchement.
        let index = self.find(name, first_arg);
        let nodes = self.doc.nodes_mut();
        // Étape 3 : remplacement sur place, ou ajout en fin de document.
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
            // Nœud nouveau : précédé d'une ligne vide, pour le séparer
            // visuellement de ce qui précède.
            None => {
                if let Some(f) = node.format_mut() {
                    f.leading = "\n".into();
                }
                nodes.push(node);
            }
        }
        Ok(())
    }

    /// Indice du nœud racine `name` (dont le premier argument chaîne vaut
    /// `first_arg`, si donné), ou `None`.
    ///
    /// `is_none_or` : vrai si aucun `first_arg` n'est demandé, sinon on
    /// applique la condition. Le motif `Some(KdlValue::String(s)) if s == a`
    /// dans `matches!` ouvre deux niveaux d'enveloppe d'un coup.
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
    ///
    /// Variante publique de `put` : le nom du nœud est lu dans le fragment
    /// lui-même. Utilisée par l'import Window Maker et l'éditeur de menu.
    /// Un fragment vide donne une erreur `ConfigError::Invalid`.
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
    ///
    /// La combinaison est comparée telle qu'écrite (`Alt+1` et `Mod1+1`
    /// sont deux nœuds différents). `format!` : `{action}` insère la
    /// variable du même nom, `{{` et `}}` donnent des accolades littérales.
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
    ///
    /// Sert aux blocs dont chaque enfant est un réglage indépendant :
    /// `binds` (un enfant par combinaison) et `hot-corners` (un enfant par
    /// coin, plus `delay`). Le nom de la variable `bind` vient du premier
    /// usage, mais l'enfant peut être n'importe lequel.
    fn set_child(
        &mut self,
        block: &str,
        child: &str,
        snippet: Option<&str>,
    ) -> Result<(), ConfigError> {
        // Étape 1 : analyser le fragment de l'enfant, s'il y en a un
        // (`None` : retirer l'enfant).
        let mut bind = match snippet {
            Some(s) => {
                let parsed: KdlDocument = s.parse()?;
                Some(parsed.nodes()[0].clone())
            }
            None => None,
        };
        // Étape 2 : s'assurer que le bloc parent existe. Retirer un enfant
        // d'un bloc absent n'a rien à faire ; en ajouter un crée d'abord le
        // bloc vide.
        if self.find(block, None).is_none() {
            if bind.is_none() {
                return Ok(());
            }
            self.put(block, None, &format!("{block} {{\n}}"))?;
        }
        // Étape 3 : accéder aux enfants du bloc (`ensure_children` crée la
        // partie `{ }` si le nœud n'en avait pas).
        let i = self.find(block, None).expect("bloc présent");
        let binds = &mut self.doc.nodes_mut()[i];
        let children = binds.ensure_children();
        let nodes = children.nodes_mut();
        // Étape 4 : suppression. `take()` sort la valeur de l'`Option` en y
        // laissant `None` ; `retain` garde les enfants qui ne portent pas
        // ce nom.
        let Some(mut bind) = bind.take() else {
            nodes.retain(|n| n.name().value() != child);
            return Ok(());
        };
        // Étape 5 : ajout ou remplacement. Mise en forme d'un nouvel
        // enfant : indenté de quatre espaces, une ligne par enfant.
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
        // Un enfant du même nom existe : il est remplacé à sa place, avec
        // sa mise en forme (et donc ses commentaires). Sinon, ajout en fin.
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
    ///
    /// `args.iter().map(…).collect()` : on transforme chaque argument en
    /// chaîne KDL échappée et l'on rassemble le tout dans un nouveau `Vec`,
    /// que `join` assemble avec des espaces.
    pub fn set_strings(&mut self, name: &str, args: &[String]) -> Result<(), ConfigError> {
        let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
        self.put(name, None, &format!("{name} {}", args.join(" ")))
    }

    /// Booléen racine : `xwayland #true`. En KDL 2, les booléens s'écrivent
    /// `#true` et `#false`.
    pub fn set_bool(&mut self, name: &str, value: bool) -> Result<(), ConfigError> {
        self.put(
            name,
            None,
            &format!("{name} {}", if value { "#true" } else { "#false" }),
        )
    }

    /// Placement des nouvelles fenêtres. Le `match` est exhaustif : si une
    /// variante est ajoutée à `Placement`, le compilateur signale cet oubli.
    pub fn set_placement(&mut self, p: Placement) -> Result<(), ConfigError> {
        let v = match p {
            Placement::Smart => "smart",
            Placement::Cascade => "cascade",
            Placement::Center => "center",
        };
        self.set_strings("placement", &[v.to_owned()])
    }

    /// Noms des bureaux (toujours écrits sous forme de noms, jamais de
    /// simple nombre).
    pub fn set_workspaces(&mut self, names: &[String]) -> Result<(), ConfigError> {
        self.set_strings("workspaces", names)
    }

    /// Bloc `keyboard` complet. Les champs vides (disposition, variante,
    /// options) ne sont pas écrits : libxkbcommon choisit alors seul. Les
    /// délais de répétition sont toujours écrits.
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
    ///
    /// Une sortie (output) est un écran branché ; elle est désignée par son
    /// nom (`eDP-1`, `DP-2`…), d'où `first_arg = Some(&o.name)` pour ne
    /// toucher que le bloc de cet écran. Sans aucun réglage, le bloc est
    /// supprimé plutôt que laissé vide.
    pub fn set_output(&mut self, o: &OutputConfig) -> Result<(), ConfigError> {
        // Corps du bloc : une ligne par réglage renseigné. `if let Some(m)`
        // n'exécute la branche que si l'`Option` contient une valeur.
        let mut body = String::new();
        // Fréquence stockée en mHz (59950), écrite en Hz (`@59.95`).
        if let Some(m) = o.mode {
            let refresh = if m.refresh_mhz > 0 {
                format!("@{}", m.refresh_mhz as f64 / 1000.0)
            } else {
                String::new()
            };
            body += &format!("    mode \"{}x{}{refresh}\"\n", m.width, m.height);
        }
        // `{s:?}` (format de débogage) écrit toujours une décimale pour un
        // `f64` (`2.0` et non `2`) : la valeur reste un nombre décimal KDL.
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
    ///
    /// On parcourt les clés dans l'ordre fixe de `Locale::KEYS` et l'on
    /// ne garde que celles qui ont une valeur (`filter_map`). `collect()`
    /// vers une `String` concatène directement les lignes. Sans aucune
    /// valeur, le bloc `locale` est retiré.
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
    ///
    /// Remplace tout le bloc `dock`, commentaires d'en-tête conservés. Le
    /// dock en usage est d'ordinaire celui de `state.kdl` (voir
    /// `state.rs`) ; ce bloc ne sert que tant que l'état n'en a pas.
    pub fn set_dock(
        &mut self,
        launchers: &[Launcher],
        dockapps: &[Vec<String>],
    ) -> Result<(), ConfigError> {
        self.put("dock", None, &dock_node(launchers, dockapps))
    }

    /// Vérifie puis écrit le fichier (remplacement atomique).
    ///
    /// La vérification relit le texte comme le ferait Waystep au
    /// démarrage : une erreur arrête l'enregistrement (par `?`) et le
    /// fichier sur disque reste intact. On ajoute aussi un retour à la
    /// ligne final s'il manque.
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
///
/// Pourquoi : si Waystep ou la machine s'arrête au milieu d'une écriture
/// directe, le fichier serait tronqué. Un renommage, lui, est atomique sur
/// un même système de fichiers : on voit soit l'ancien fichier, soit le
/// nouveau, jamais un mélange. Le nom temporaire contient le numéro de
/// processus, pour que deux programmes (compositeur et préférences)
/// n'écrivent pas dans le même fichier temporaire.
///
/// `pub(crate)` : utilisable par `state.rs`, mais pas exporté hors de la
/// bibliothèque.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), ConfigError> {
    // `use` placé dans la fonction : le trait `Write` (qui fournit
    // `write_all`) n'est importé qu'ici. En Rust, une méthode de trait
    // n'est appelable que si le trait est importé.
    use std::io::Write;
    // Étape 1 : résoudre un éventuel lien symbolique. `canonicalize`
    // échoue si le fichier n'existe pas encore ; on garde alors le chemin
    // tel quel.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    // Fermeture qui habille une erreur d'entrée-sortie avec le chemin
    // concerné ; passée à `map_err` plus bas.
    let io = |source| ConfigError::Io {
        path: target.clone(),
        source,
    };
    // Étape 2 : créer le dossier (première configuration).
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Étape 3 : écrire le fichier temporaire caché (`.waystep.kdl.1234.tmp`)
    // à côté de la cible, avec les droits de l'ancien fichier, le forcer sur
    // disque (`sync_all`), puis le renommer par-dessus la cible.
    //
    // Les opérations sont regroupées dans une fermeture appelée aussitôt
    // (`(|| { … })()`) : chaque `?` y quitte seulement la fermeture, ce qui
    // permet de récupérer l'erreur dans `result` et de faire le ménage
    // avant de la renvoyer.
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
    // Étape 4 : en cas d'échec, supprimer le fichier temporaire. `let _ =`
    // ignore volontairement le résultat de ce nettoyage.
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(io)
}

/// Nœud `dock { launcher …; dockapp …; }` (configuration et state.kdl).
///
/// Les lanceurs d'abord, puis les dock-apps : c'est aussi l'ordre
/// d'affichage dans le dock, les dock-apps occupant les tuiles sous les
/// lanceurs.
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
///
/// Fonction récursive : un tiroir écrit chacun de ses lanceurs en
/// s'appelant elle-même avec quatre espaces d'indentation de plus. Les
/// propriétés `icon=` et `app-id=` ne sont écrites que si elles sont
/// renseignées. Inverse de `parse_launcher` et `parse_drawer` (`lib.rs`).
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

// Tests de l'édition : préservation des commentaires, remplacement sur
// place, ajout des nœuds absents, écriture atomique. Compilés seulement par
// `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputMode;

    /// Éditeur sur un texte en mémoire, sans fichier (le chemin n'est
    /// jamais utilisé tant qu'on n'appelle pas `save`). Le module de test
    /// étant à l'intérieur de `edit`, il peut remplir les champs privés.
    fn editor(text: &str) -> ConfigEditor {
        ConfigEditor {
            doc: text.parse().unwrap(),
            path: PathBuf::from("/nonexistent"),
        }
    }

    /// Les commentaires au-dessus des nœuds remplacés restent collés à
    /// leur nœud, et les nouvelles valeurs se relisent correctement.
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

    /// Cas des dotfiles : la configuration est un lien symbolique vers un
    /// fichier en `0600`. Après écriture, le lien est toujours un lien, sa
    /// cible a le nouveau contenu et les mêmes droits, et aucun fichier
    /// temporaire ne traîne dans le dossier.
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

    /// Création du bloc `hot-corners` à la volée, ajout et retrait d'un
    /// coin, délai, entier racine.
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

    /// `set_bind` remplace le raccourci de même combinaison, ajoute les
    /// autres sur leur propre ligne avant l'accolade fermante, et crée le
    /// bloc `binds` s'il manque.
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

    /// Régression : un nœud remplacé garde sa fin de ligne, sinon il se
    /// collerait au nœud suivant et le fichier deviendrait invalide.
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

    /// Chaque méthode `set_…` sait ajouter son nœud quand il est absent ;
    /// une sortie sans réglage voit son bloc supprimé.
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

    /// Guillemets et barres obliques inverses dans un argument : `quote`
    /// les échappe et la relecture redonne la chaîne d'origine.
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

    /// Première utilisation : fichier et dossier absents. L'éditeur part de
    /// la configuration embarquée, crée le dossier et écrit un fichier que
    /// `Config::load_from` relit.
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
