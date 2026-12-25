// SPDX-License-Identifier: GPL-3.0-or-later
//! Command line: `waystep-prefs list …`, `waystep-prefs set …`.
//!
//! This module is called by `main.rs` as soon as the tool receives
//! arguments. Without a window, it offers what the GTK interface
//! (`gui.rs`) does: list outputs, keyboard layouts, locales and printers,
//! and change a setting. A change always follows the same path: open the
//! session's KDL file with `ConfigEditor` (crate `waystep-config`), change
//! a node, re-validate, save, then ask the compositor to re-read its
//! configuration (`session::reload`).
//!
//! Rust notions met here: `Result<(), String>` and the `?` operator to
//! propagate errors up to `main`, `match` with slice patterns (`[v]`,
//! `[x, y]`) and guards (`k if …`), explicit lifetimes (`'a`), generics
//! bounded by a trait (`T: FromStr`), closures.

use waystep_config::{
    ConfigEditor, Keyboard, Language, OutputConfig, OutputMode, OutputTransform, Placement,
};
use waystep_prefs::{locales, outputs, printers, session, wallpapers, xkb};

/// Help text, printed by `--help` and returned as an error on incorrect
/// usage. A `&str` in a constant implicitly has the `'static` lifetime:
/// the text is embedded in the executable. The `\` right after the opening
/// quote removes the first line break.
pub const USAGE: &str = "\
Usage:
  waystep-prefs                       open the preferences window
  waystep-prefs list outputs|layouts|locales|printers|wallpapers
  waystep-prefs set <setting> <value…>    save and apply at once
  waystep-prefs default-printer <name>

Settings:
  keyboard.layout fr[,us]   keyboard.variant oss   keyboard.options compose:ralt
  keyboard.repeat-delay 300  keyboard.repeat-rate 40
  output.<name>.mode 1920x1080[@60]  output.<name>.transform normal|90|180|270
  output.<name>.scale 1.5            output.<name>.position <x> <y>
  language auto|fr|en|de|it|es|pt
                            locale.lang|time|numeric|monetary|paper|measurement <locale>
  workspaces <name…>        placement smart|cascade|center
  terminal <command…>       icon-theme <theme>
  theme next|brushed-metal|fedora|debian|ubuntu|mint|manjaro|arch
  xwayland true|false       edge-snapping true|false
  focus-mode click|sloppy   raise-delay <ms>     balloons true|false
  double-click-delay <ms>   workspace-animation none|slide
  background gradient|plain
  side-resize true|false    menu-icons true|false
  edge-resistance <pt>      edge-workspace-delay <ms>   clip-attract true|false
  hot-corner.top-left|top-right|bottom-left|bottom-right <action KDL>|none
  hot-corner.delay <ms>";

/// Dispatches on the first argument (the subcommand).
///
/// `args` is a borrowed slice (`&[String]`): the function reads the
/// arguments without taking ownership of them. Any error goes back up to
/// `main` as a message.
pub fn run(args: &[String]) -> Result<(), String> {
    // `first()` returns an `Option<&String>` (empty if there are no
    // arguments); `map(String::as_str)` converts it into an `Option<&str>`
    // so it can be compared with literals. The `if …` guards after a
    // pattern add a condition (argument count); `"-h" | "--help"` accepts
    // several values in a single arm; `_` catches everything else.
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

/// `waystep-prefs list …`: prints a list, one entry per line, fields
/// separated by tabs to ease processing by other tools (`cut`, `awk`).
fn list(what: &str) -> Result<(), String> {
    match what {
        // Outputs: one summary line per output, then its modes, indented.
        // `outputs::list()?` can fail (no Wayland session): `?` then returns
        // the error to the caller.
        "outputs" => {
            for h in outputs::list()? {
                let current = h.current.map(|m| m.label()).unwrap_or_default();
                println!(
                    "{}\t{}\t{}\trotation {}\tscale {}\tposition {},{}",
                    h.name,
                    h.description,
                    current,
                    outputs::transform_name(h.transform),
                    h.scale,
                    h.position.0,
                    h.position.1
                );
                // `&h.modes` walks the modes by reference, without
                // consuming them.
                for m in &h.modes {
                    println!(
                        "  {}{}",
                        m.label(),
                        if m.preferred { " (preferred)" } else { "" }
                    );
                }
            }
        }
        // Keyboard layouts known to XKB: code and description.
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
                    if p.default { "\t(default)" } else { "" }
                );
            }
        }
        // Installed wallpapers: name and path.
        "wallpapers" => {
            for w in wallpapers::installed() {
                println!("{}\t{}", w.name, w.path.display());
            }
        }
        _ => return Err(USAGE.to_owned()),
    }
    Ok(())
}

/// Requires exactly one value for the `key` setting and returns it.
///
/// The `'a` lifetime expresses that the returned string is borrowed from
/// `values`: it stays valid as long as `values` does. The `[v]` pattern
/// only matches a slice of exactly one element.
fn one<'a>(values: &'a [String], key: &str) -> Result<&'a str, String> {
    match values {
        [v] => Ok(v),
        _ => Err(format!("{key}: a value expected")),
    }
}

/// Converts a text into any parsable type (`u32`, `f64`, `bool`…), with an
/// error message naming the setting.
///
/// `T: std::str::FromStr` is a generic bound: the function accepts any
/// type `T` that can build itself from a string. The wanted type is
/// inferred from the call site, or given with `number::<bool>`.
fn number<T: std::str::FromStr>(v: &str, key: &str) -> Result<T, String> {
    v.parse()
        .map_err(|_| format!("{key}: number expected, not \"{v}\""))
}

/// Changes a setting, saves the configuration and has it re-read.
///
/// `key` is the setting name (see [`USAGE`]) and `values` its values
/// (several for `workspaces`, `terminal`, `position` or a hot-corner
/// action). The file changed is the running session's one
/// (`session::config_path`). If Waystep is not running, the change is
/// still saved and will be applied at the next start.
pub fn set(key: &str, values: &[String]) -> Result<(), String> {
    // Step 1: open the configuration file and read its current state.
    // `ConfigEditor` edits the KDL document while keeping its comments;
    // `config()` gives a typed view of it (`Config`) used to start from
    // the existing values.
    let path = session::config_path().ok_or("configuration path not found")?;
    let mut editor = ConfigEditor::open(&path).map_err(|e| e.to_string())?;
    let config = editor.config().map_err(|e| e.to_string())?;
    // Closure reused by all the following `map_err`s: turns a
    // configuration error into a message.
    let err = |e: waystep_config::ConfigError| e.to_string();
    // Step 2: apply the requested setting to the document. Compound
    // settings (`keyboard.*`, `output.*`, `locale.*`, `hot-corner.*`) are
    // recognized by their prefix thanks to the `k if …` guards.
    match key {
        // Keyboard: copy the current block, change one field, then rewrite
        // the whole `keyboard` block. `&k["keyboard.".len()..]` is the
        // substring following the prefix.
        k if k.starts_with("keyboard.") => {
            let mut kb: Keyboard = config.keyboard.clone();
            let v = one(values, key)?;
            match &k["keyboard.".len()..] {
                "layout" => kb.layout = v.to_owned(),
                "variant" => kb.variant = v.to_owned(),
                // An empty value removes the options (`None`).
                "options" => kb.options = (!v.is_empty()).then(|| v.to_owned()),
                "repeat-delay" => kb.repeat_delay = number(v, key)?,
                "repeat-rate" => kb.repeat_rate = number(v, key)?,
                _ => return Err(format!("unknown setting: {key}")),
            }
            editor.set_keyboard(&kb).map_err(err)?;
        }
        // Output: `output.<name>.<field>`. Since the output name may contain
        // dots, we split at the *last* dot (`rsplit_once`). If the output
        // has no block in the configuration yet, we start from an empty
        // block (all fields `None`, meaning "automatic").
        k if k.starts_with("output.") => {
            let rest = &k["output.".len()..];
            let (name, field) = rest
                .rsplit_once('.')
                .ok_or("output.<name>.<setting> expected")?;
            let mut out = config.output(name).cloned().unwrap_or(OutputConfig {
                name: name.to_owned(),
                scale: None,
                mode: None,
                transform: None,
                position: None,
            });
            // `parse::<OutputMode>()` relies on the `FromStr` trait
            // implementation that `waystep-config` provides for this type.
            match field {
                "mode" => out.mode = Some(one(values, key)?.parse::<OutputMode>()?),
                "transform" => out.transform = Some(one(values, key)?.parse::<OutputTransform>()?),
                "scale" => out.scale = Some(number(one(values, key)?, key)?),
                "position" => match values {
                    [x, y] => out.position = Some((number(x, key)?, number(y, key)?)),
                    _ => return Err("position <x> <y> expected".into()),
                },
                _ => return Err(format!("unknown setting: {key}")),
            }
            editor.set_output(&out).map_err(err)?;
        }
        // Locale per category (`locale.time`, `locale.paper`…). The list of
        // allowed categories comes from `waystep-config`. An empty value
        // removes the category (it then follows the general language).
        k if k.starts_with("locale.") => {
            let mut locale = config.locale.clone();
            let field = &k["locale.".len()..];
            if !waystep_config::Locale::KEYS.contains(&field) {
                return Err(format!("unknown setting: {key}"));
            }
            let v = one(values, key)?;
            locale.set(field, (!v.is_empty()).then(|| v.to_owned()));
            editor.set_locale(&locale).map_err(err)?;
        }
        // Interface language: the code is translated into an `enum`
        // variant. The inner `match` is an expression whose value is passed
        // straight to `set_language`; the `v => return …` arm leaves the
        // function for an unknown language.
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
                        "language: auto, fr, en, de, it, es or pt, not \"{v}\""
                    ))
                }
            })
            .map_err(err)?,
        // Theme: the name must appear in the `THEMES` table (name, label
        // pairs). On error, the list of valid names is built from the same
        // table.
        "theme" => {
            let v = one(values, key)?;
            if !waystep_config::THEMES.iter().any(|(n, _)| *n == v) {
                let names: Vec<&str> = waystep_config::THEMES.iter().map(|(n, _)| *n).collect();
                return Err(format!("theme: {}, not \"{v}\"", names.join(", ")));
            }
            editor.set_strings("theme", &[v.to_owned()]).map_err(err)?;
        }
        // String-list settings: workspace names, terminal command, icon
        // theme.
        "workspaces" => editor.set_workspaces(values).map_err(err)?,
        "placement" => editor
            .set_placement(match one(values, key)? {
                "smart" => Placement::Smart,
                "cascade" => Placement::Cascade,
                "center" => Placement::Center,
                v => return Err(format!("placement: smart, cascade or center, not \"{v}\"")),
            })
            .map_err(err)?,
        "terminal" => editor.set_strings("terminal", values).map_err(err)?,
        "icon-theme" => editor.set_strings("icon-theme", values).map_err(err)?,
        // Focus mode: click, or focus follows the mouse (`sloppy`).
        "focus-mode" => {
            let v = one(values, key)?;
            if v != "click" && v != "sloppy" {
                return Err(format!("focus-mode: click or sloppy, not \"{v}\""));
            }
            editor.set_strings(key, &[v.to_owned()]).map_err(err)?;
        }
        // Positive integer settings, written under the setting's name. The
        // `u32` type annotated on `v` picks the instance of `number`.
        "background" => {
            let v = one(values, key)?;
            if v != "gradient" && v != "plain" {
                return Err(format!("background: gradient or plain, not \"{v}\""));
            }
            editor.set_strings(key, &[v.to_owned()]).map_err(err)?;
        }
        "workspace-animation" => {
            let v = one(values, key)?;
            if v != "none" && v != "slide" {
                return Err(format!("workspace-animation: none or slide, not \"{v}\""));
            }
            editor.set_strings(key, &[v.to_owned()]).map_err(err)?;
        }
        "raise-delay" | "edge-resistance" | "edge-workspace-delay" | "double-click-delay" => {
            let v: u32 = number(one(values, key)?, key)?;
            editor.set_int(key, v.into()).map_err(err)?;
        }
        // Hot corners: delay first (otherwise `hot-corner.delay` would be
        // taken for a corner name by the next arm), then a corner's action.
        // The action is a KDL fragment that may span several arguments: we
        // glue them back together. `none` removes the action.
        "hot-corner.delay" => editor
            .set_hot_corner_delay(number(one(values, key)?, key)?)
            .map_err(err)?,
        k if k.starts_with("hot-corner.") => {
            let corner = &k["hot-corner.".len()..];
            if !waystep_config::HotCorners::NAMES.contains(&corner) {
                return Err(format!("unknown corner: {corner}\n\n{USAGE}"));
            }
            let action = values.join(" ");
            let action = (action != "none").then_some(action);
            editor
                .set_hot_corner(corner, action.as_deref())
                .map_err(err)?;
        }
        // Boolean settings: `true` or `false`, parsed through `FromStr`.
        "xwayland" | "edge-snapping" | "balloons" | "clip-attract" | "side-resize"
        | "menu-icons" => editor
            .set_bool(key, number::<bool>(one(values, key)?, key)?)
            .map_err(err)?,
        _ => return Err(format!("unknown setting: {key}\n\n{USAGE}")),
    }
    // Step 3: re-validate the edited document, then save it. Nothing
    // invalid is written (unknown action, out-of-range value).
    editor.config().map_err(err)?;
    editor.save().map_err(err)?;
    // Step 4: ask the compositor to re-read. A failure here is not an error
    // of the command: the setting is saved and will simply be applied at
    // the next start.
    match session::reload() {
        Ok(()) => println!("{key} saved and applied"),
        Err(e) => println!(
            "{key} saved ({}); applied at next start: {e}",
            path.display()
        ),
    }
    Ok(())
}
