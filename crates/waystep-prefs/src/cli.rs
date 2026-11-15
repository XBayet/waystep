// SPDX-License-Identifier: GPL-3.0-or-later
//! Ligne de commande : `waystep-prefs list …`, `waystep-prefs set …`.
//!
//! Ce module est appelé par `main.rs` dès que l'outil reçoit des arguments.
//! Il offre, sans fenêtre, ce que propose l'interface GTK (`gui.rs`) :
//! lister les écrans, dispositions clavier, locales et imprimantes, et
//! modifier un réglage. Une modification suit toujours le même trajet :
//! ouvrir le fichier KDL de la session avec `ConfigEditor` (crate
//! `waystep-config`), changer un nœud, revalider, enregistrer, puis
//! demander au compositeur de relire sa configuration (`session::reload`).
//!
//! Notions Rust rencontrées : `Result<(), String>` et l'opérateur `?` pour
//! propager les erreurs jusqu'à `main`, `match` avec motifs de tranches
//! (`[v]`, `[x, y]`) et gardes (`k if …`), durées de vie explicites (`'a`),
//! génériques contraints par un trait (`T: FromStr`), fermetures.

use waystep_config::{
    ConfigEditor, Keyboard, Language, OutputConfig, OutputMode, OutputTransform, Placement,
};
use waystep_prefs::{locales, outputs, printers, session, xkb};

/// Texte d'aide, affiché par `--help` et renvoyé comme erreur en cas
/// d'usage incorrect. `&str` dans une constante a implicitement la durée
/// de vie `'static` : le texte est inclus dans l'exécutable. Le `\` qui
/// suit le guillemet ouvrant supprime le premier saut de ligne.
pub const USAGE: &str = "\
Usage :
  waystep-prefs                       ouvre la fenêtre des préférences
  waystep-prefs list outputs|layouts|locales|printers
  waystep-prefs set <réglage> <valeur…>   enregistre et applique aussitôt
  waystep-prefs default-printer <nom>

Réglages :
  keyboard.layout fr[,us]   keyboard.variant oss   keyboard.options compose:ralt
  keyboard.repeat-delay 300  keyboard.repeat-rate 40
  output.<nom>.mode 1920x1080[@60]   output.<nom>.transform normal|90|180|270
  output.<nom>.scale 1.5             output.<nom>.position <x> <y>
  language auto|fr|en|de|it|es|pt
                            locale.lang|time|numeric|monetary|paper|measurement <locale>
  workspaces <nom…>         placement smart|cascade|center
  terminal <commande…>      icon-theme <thème>
  theme next|brushed-metal|fedora|debian|ubuntu|mint|manjaro|arch
  xwayland true|false       edge-snapping true|false
  focus-mode click|sloppy   raise-delay <ms>     balloons true|false
  edge-resistance <pt>      edge-workspace-delay <ms>   clip-attract true|false
  hot-corner.top-left|top-right|bottom-left|bottom-right <action KDL>|none
  hot-corner.delay <ms>";

/// Aiguille selon le premier argument (la sous-commande).
///
/// `args` est une tranche empruntée (`&[String]`) : la fonction lit les
/// arguments sans en prendre possession. Toute erreur remonte à `main`
/// sous forme de message.
pub fn run(args: &[String]) -> Result<(), String> {
    // `first()` renvoie un `Option<&String>` (vide si aucun argument) ;
    // `map(String::as_str)` le convertit en `Option<&str>` pour pouvoir
    // comparer à des littéraux. Les gardes `if …` après un motif ajoutent
    // une condition (nombre d'arguments) ; `"-h" | "--help"` accepte
    // plusieurs valeurs dans un même bras ; `_` attrape tout le reste.
    match args.first().map(String::as_str) {
        Some("list") => list(args.get(1).map(String::as_str).unwrap_or("")),
        Some("set") if args.len() >= 3 => set(&args[1], &args[2..]),
        Some("default-printer") if args.len() == 2 => printers::set_default(&args[1]),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// `waystep-prefs list …` : affiche une liste, une entrée par ligne,
/// champs séparés par des tabulations pour faciliter le traitement par
/// d'autres outils (`cut`, `awk`).
fn list(what: &str) -> Result<(), String> {
    match what {
        // Écrans : une ligne de synthèse par sortie, puis ses modes indentés.
        // `outputs::list()?` peut échouer (pas de session Wayland) : `?`
        // renvoie alors l'erreur à l'appelant.
        "outputs" => {
            for h in outputs::list()? {
                let current = h.current.map(|m| m.label()).unwrap_or_default();
                println!(
                    "{}\t{}\t{}\trotation {}\téchelle {}\tposition {},{}",
                    h.name,
                    h.description,
                    current,
                    outputs::transform_name(h.transform),
                    h.scale,
                    h.position.0,
                    h.position.1
                );
                // `&h.modes` parcourt les modes par référence, sans les
                // consommer.
                for m in &h.modes {
                    println!(
                        "  {}{}",
                        m.label(),
                        if m.preferred { " (préféré)" } else { "" }
                    );
                }
            }
        }
        // Dispositions clavier connues de XKB : code et description.
        "layouts" => {
            for l in xkb::Registry::load().layouts {
                println!("{}\t{}", l.name, l.description);
            }
        }
        "locales" => {
            for l in locales::available() {
                println!("{l}");
            }
        }
        "printers" => {
            for p in printers::list() {
                println!(
                    "{}\t{}{}",
                    p.name,
                    p.status,
                    if p.default { "\t(défaut)" } else { "" }
                );
            }
        }
        _ => return Err(USAGE.to_owned()),
    }
    Ok(())
}

/// Exige exactement une valeur pour le réglage `key` et la renvoie.
///
/// La durée de vie `'a` exprime que la chaîne renvoyée est empruntée à
/// `values` : elle reste valable aussi longtemps que `values`. Le motif
/// `[v]` ne correspond qu'à une tranche d'un seul élément.
fn one<'a>(values: &'a [String], key: &str) -> Result<&'a str, String> {
    match values {
        [v] => Ok(v),
        _ => Err(format!("{key} : une valeur attendue")),
    }
}

/// Convertit un texte en n'importe quel type analysable (`u32`, `f64`,
/// `bool`…), avec un message d'erreur qui nomme le réglage.
///
/// `T: std::str::FromStr` est une contrainte de générique : la fonction
/// accepte tout type `T` qui sait se construire depuis une chaîne. Le type
/// voulu est déduit du contexte d'appel, ou donné avec `number::<bool>`.
fn number<T: std::str::FromStr>(v: &str, key: &str) -> Result<T, String> {
    v.parse()
        .map_err(|_| format!("{key} : nombre attendu, pas « {v} »"))
}

/// Modifie un réglage, enregistre la configuration et la fait relire.
///
/// `key` est le nom du réglage (voir [`USAGE`]) et `values` ses valeurs
/// (plusieurs pour `workspaces`, `terminal`, `position` ou une action de
/// coin actif). Le fichier modifié est celui de la session en cours
/// (`session::config_path`). Si Waystep ne tourne pas, la modification
/// est quand même enregistrée et sera prise en compte au prochain
/// démarrage.
pub fn set(key: &str, values: &[String]) -> Result<(), String> {
    // Étape 1 : ouvrir le fichier de configuration et en lire l'état
    // actuel. `ConfigEditor` modifie le document KDL en conservant ses
    // commentaires ; `config()` en donne une vue typée (`Config`) qui sert
    // à partir des valeurs existantes.
    let path = session::config_path().ok_or("chemin de configuration introuvable")?;
    let mut editor = ConfigEditor::open(&path).map_err(|e| e.to_string())?;
    let config = editor.config().map_err(|e| e.to_string())?;
    // Fermeture réutilisée par tous les `map_err` qui suivent : convertit
    // une erreur de configuration en message.
    let err = |e: waystep_config::ConfigError| e.to_string();
    // Étape 2 : appliquer le réglage demandé au document. Les réglages
    // composés (`keyboard.*`, `output.*`, `locale.*`, `hot-corner.*`) sont
    // reconnus par leur préfixe grâce aux gardes `k if …`.
    match key {
        // Clavier : on copie le bloc actuel, on change un champ, puis on
        // réécrit tout le bloc `keyboard`. `&k["keyboard.".len()..]` est la
        // sous-chaîne qui suit le préfixe.
        k if k.starts_with("keyboard.") => {
            let mut kb: Keyboard = config.keyboard.clone();
            let v = one(values, key)?;
            match &k["keyboard.".len()..] {
                "layout" => kb.layout = v.to_owned(),
                "variant" => kb.variant = v.to_owned(),
                // Une valeur vide supprime les options (`None`).
                "options" => kb.options = (!v.is_empty()).then(|| v.to_owned()),
                "repeat-delay" => kb.repeat_delay = number(v, key)?,
                "repeat-rate" => kb.repeat_rate = number(v, key)?,
                _ => return Err(format!("réglage inconnu : {key}")),
            }
            editor.set_keyboard(&kb).map_err(err)?;
        }
        // Écran : `output.<nom>.<champ>`. Le nom de sortie pouvant contenir
        // des points, on coupe au *dernier* point (`rsplit_once`). Si la
        // sortie n'a pas encore de bloc dans la configuration, on part d'un
        // bloc vide (tous les champs à `None`, c'est-à-dire « automatique »).
        k if k.starts_with("output.") => {
            let rest = &k["output.".len()..];
            let (name, field) = rest
                .rsplit_once('.')
                .ok_or("output.<nom>.<réglage> attendu")?;
            let mut out = config.output(name).cloned().unwrap_or(OutputConfig {
                name: name.to_owned(),
                scale: None,
                mode: None,
                transform: None,
                position: None,
            });
            // `parse::<OutputMode>()` s'appuie sur l'implémentation du trait
            // `FromStr` fournie par `waystep-config` pour ce type.
            match field {
                "mode" => out.mode = Some(one(values, key)?.parse::<OutputMode>()?),
                "transform" => out.transform = Some(one(values, key)?.parse::<OutputTransform>()?),
                "scale" => out.scale = Some(number(one(values, key)?, key)?),
                "position" => match values {
                    [x, y] => out.position = Some((number(x, key)?, number(y, key)?)),
                    _ => return Err("position <x> <y> attendu".into()),
                },
                _ => return Err(format!("réglage inconnu : {key}")),
            }
            editor.set_output(&out).map_err(err)?;
        }
        // Locale par catégorie (`locale.time`, `locale.paper`…). La liste
        // des catégories admises vient de `waystep-config`. Une valeur vide
        // retire la catégorie (elle suit alors la langue générale).
        k if k.starts_with("locale.") => {
            let mut locale = config.locale.clone();
            let field = &k["locale.".len()..];
            if !waystep_config::Locale::KEYS.contains(&field) {
                return Err(format!("réglage inconnu : {key}"));
            }
            let v = one(values, key)?;
            locale.set(field, (!v.is_empty()).then(|| v.to_owned()));
            editor.set_locale(&locale).map_err(err)?;
        }
        // Langue de l'interface : traduction du code en variante d'`enum`.
        // Le `match` interne est une expression dont la valeur est passée
        // directement à `set_language` ; le bras `v => return …` sort de la
        // fonction pour une langue inconnue.
        "language" => editor
            .set_language(match one(values, key)? {
                "auto" => Language::Auto,
                "fr" => Language::Fr,
                "en" => Language::En,
                "de" => Language::De,
                "it" => Language::It,
                "es" => Language::Es,
                "pt" => Language::Pt,
                v => {
                    return Err(format!(
                        "language : auto, fr, en, de, it, es ou pt, pas « {v} »"
                    ))
                }
            })
            .map_err(err)?,
        // Thème : le nom doit figurer dans la table `THEMES` (couples nom,
        // libellé). En cas d'erreur, la liste des noms valides est
        // construite à partir de la même table.
        "theme" => {
            let v = one(values, key)?;
            if !waystep_config::THEMES.iter().any(|(n, _)| *n == v) {
                let names: Vec<&str> = waystep_config::THEMES.iter().map(|(n, _)| *n).collect();
                return Err(format!("theme : {}, pas « {v} »", names.join(", ")));
            }
            editor.set_strings("theme", &[v.to_owned()]).map_err(err)?;
        }
        // Réglages à liste de chaînes : noms des bureaux, commande du
        // terminal, thème d'icônes.
        "workspaces" => editor.set_workspaces(values).map_err(err)?,
        "placement" => editor
            .set_placement(match one(values, key)? {
                "smart" => Placement::Smart,
                "cascade" => Placement::Cascade,
                "center" => Placement::Center,
                v => return Err(format!("placement : smart, cascade ou center, pas « {v} »")),
            })
            .map_err(err)?,
        "terminal" => editor.set_strings("terminal", values).map_err(err)?,
        "icon-theme" => editor.set_strings("icon-theme", values).map_err(err)?,
        // Mode de focus : clic, ou focus qui suit la souris (`sloppy`).
        "focus-mode" => {
            let v = one(values, key)?;
            if v != "click" && v != "sloppy" {
                return Err(format!("focus-mode : click ou sloppy, pas « {v} »"));
            }
            editor.set_strings(key, &[v.to_owned()]).map_err(err)?;
        }
        // Réglages entiers positifs, écrits sous le nom du réglage. Le type
        // `u32` annoté sur `v` choisit la variante de `number`.
        "raise-delay" | "edge-resistance" | "edge-workspace-delay" => {
            let v: u32 = number(one(values, key)?, key)?;
            editor.set_int(key, v.into()).map_err(err)?;
        }
        // Coins actifs : délai d'abord (sinon `hot-corner.delay` serait pris
        // pour un nom de coin par le bras suivant), puis action d'un coin.
        // L'action est un fragment KDL qui peut tenir en plusieurs
        // arguments : on les recolle. `none` supprime l'action.
        "hot-corner.delay" => editor
            .set_hot_corner_delay(number(one(values, key)?, key)?)
            .map_err(err)?,
        k if k.starts_with("hot-corner.") => {
            let corner = &k["hot-corner.".len()..];
            if !waystep_config::HotCorners::NAMES.contains(&corner) {
                return Err(format!("coin inconnu : {corner}\n\n{USAGE}"));
            }
            let action = values.join(" ");
            let action = (action != "none").then_some(action);
            editor
                .set_hot_corner(corner, action.as_deref())
                .map_err(err)?;
        }
        // Réglages booléens : `true` ou `false`, analysés par `FromStr`.
        "xwayland" | "edge-snapping" | "balloons" | "clip-attract" => editor
            .set_bool(key, number::<bool>(one(values, key)?, key)?)
            .map_err(err)?,
        _ => return Err(format!("réglage inconnu : {key}\n\n{USAGE}")),
    }
    // Étape 3 : revalider le document modifié, puis l'enregistrer.
    // Rien d'invalide n'est écrit (action inconnue, valeur hors bornes).
    editor.config().map_err(err)?;
    editor.save().map_err(err)?;
    // Étape 4 : demander au compositeur de relire. Un échec ici n'est pas
    // une erreur de la commande : le réglage est enregistré, il sera
    // simplement appliqué au prochain démarrage.
    match session::reload() {
        Ok(()) => println!("{key} enregistré et appliqué"),
        Err(e) => println!(
            "{key} enregistré ({}) ; appliqué au prochain démarrage : {e}",
            path.display()
        ),
    }
    Ok(())
}
