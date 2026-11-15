// SPDX-License-Identifier: GPL-3.0-or-later
//! Ligne de commande : `waystep-prefs list …`, `waystep-prefs set …`.

use waystep_config::{
    ConfigEditor, Keyboard, Language, OutputConfig, OutputMode, OutputTransform, Placement,
};
use waystep_prefs::{locales, outputs, printers, session, xkb};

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

pub fn run(args: &[String]) -> Result<(), String> {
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

fn list(what: &str) -> Result<(), String> {
    match what {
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
                for m in &h.modes {
                    println!(
                        "  {}{}",
                        m.label(),
                        if m.preferred { " (préféré)" } else { "" }
                    );
                }
            }
        }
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

fn one<'a>(values: &'a [String], key: &str) -> Result<&'a str, String> {
    match values {
        [v] => Ok(v),
        _ => Err(format!("{key} : une valeur attendue")),
    }
}

fn number<T: std::str::FromStr>(v: &str, key: &str) -> Result<T, String> {
    v.parse()
        .map_err(|_| format!("{key} : nombre attendu, pas « {v} »"))
}

/// Modifie un réglage, enregistre la configuration et la fait relire.
pub fn set(key: &str, values: &[String]) -> Result<(), String> {
    let path = session::config_path().ok_or("chemin de configuration introuvable")?;
    let mut editor = ConfigEditor::open(&path).map_err(|e| e.to_string())?;
    let config = editor.config().map_err(|e| e.to_string())?;
    let err = |e: waystep_config::ConfigError| e.to_string();
    match key {
        k if k.starts_with("keyboard.") => {
            let mut kb: Keyboard = config.keyboard.clone();
            let v = one(values, key)?;
            match &k["keyboard.".len()..] {
                "layout" => kb.layout = v.to_owned(),
                "variant" => kb.variant = v.to_owned(),
                "options" => kb.options = (!v.is_empty()).then(|| v.to_owned()),
                "repeat-delay" => kb.repeat_delay = number(v, key)?,
                "repeat-rate" => kb.repeat_rate = number(v, key)?,
                _ => return Err(format!("réglage inconnu : {key}")),
            }
            editor.set_keyboard(&kb).map_err(err)?;
        }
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
        "theme" => {
            let v = one(values, key)?;
            if !waystep_config::THEMES.iter().any(|(n, _)| *n == v) {
                let names: Vec<&str> = waystep_config::THEMES.iter().map(|(n, _)| *n).collect();
                return Err(format!("theme : {}, pas « {v} »", names.join(", ")));
            }
            editor.set_strings("theme", &[v.to_owned()]).map_err(err)?;
        }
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
        "focus-mode" => {
            let v = one(values, key)?;
            if v != "click" && v != "sloppy" {
                return Err(format!("focus-mode : click ou sloppy, pas « {v} »"));
            }
            editor.set_strings(key, &[v.to_owned()]).map_err(err)?;
        }
        "raise-delay" | "edge-resistance" | "edge-workspace-delay" => {
            let v: u32 = number(one(values, key)?, key)?;
            editor.set_int(key, v.into()).map_err(err)?;
        }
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
        "xwayland" | "edge-snapping" | "balloons" | "clip-attract" => editor
            .set_bool(key, number::<bool>(one(values, key)?, key)?)
            .map_err(err)?,
        _ => return Err(format!("réglage inconnu : {key}\n\n{USAGE}")),
    }
    // Rien d'invalide n'est écrit (action inconnue, valeur hors bornes).
    editor.config().map_err(err)?;
    editor.save().map_err(err)?;
    match session::reload() {
        Ok(()) => println!("{key} enregistré et appliqué"),
        Err(e) => println!(
            "{key} enregistré ({}) ; appliqué au prochain démarrage : {e}",
            path.display()
        ),
    }
    Ok(())
}
