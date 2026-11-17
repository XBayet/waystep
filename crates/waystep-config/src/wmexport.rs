//! Export of Waystep's settings as Window Maker files — the reverse of
//! [`crate::wmaker`], which reads them.
//!
//! Role in the whole: the `waystep export-wmaker` sub-command writes two
//! files into a GNUstep `Defaults` directory, so that a Window Maker
//! session can pick up what Waystep remembered, and so that Waystep's
//! settings can be checked against the original format (a "round trip":
//! import, export, import again must give back the same dock).
//!
//! - `WMState`: the dock (logo tile, launchers, dock-apps), the workspace
//!   names and the icons kept by the Clip on each workspace;
//! - `WMWindowAttributes`: the per-application attributes (no titlebar,
//!   workspace, …).
//!
//! Both files are *merged*, not replaced: what Waystep manages is
//! rewritten, what the existing files hold beyond it — the icon of each
//! application, the settings of the user's dock and Clip — is kept. For
//! a key both sides set, Waystep's wins; tiles and application blocks
//! are matched by name.
//!
//! What has no Window Maker equivalent (drawers, custom icon names,
//! themes…) is not written: it is listed in [`Export::skipped`] and shown
//! to the user, exactly like the import's own `skipped` list.
//!
//! Structure: `build` assembles the two texts in memory as [`Plist`]
//! trees, serialized by [`crate::plist::write`] (a pure function: nothing
//! touches the disk); `write` puts them into the directory. The command
//! layer (`main.rs` of the compositor) does the rest: options, backup of
//! the previous files, report.
//!
//! Rust notions met here:
//! - building a tree bottom-up, with `Vec`s of `Plist::Dict` /
//!   `Plist::Array` values;
//! - slice patterns (`if let [a, b, c] = …`) to recognize a
//!   three-element command;
//! - iterators over `enumerate()` to number the dock tiles and the
//!   workspaces.

use std::path::{Path, PathBuf};

use crate::plist::{self, Plist};
use crate::state::State;
use crate::{Config, ConfigError};

/// The export, ready to be shown (`--dry-run`) or written on disk.
#[derive(Debug, Default)]
pub struct Export {
    /// Text of the `WMState` file (dock, dock-apps, workspaces, Clip).
    pub wm_state: String,
    /// Text of the `WMWindowAttributes` file (per-application attributes).
    pub wm_window_attributes: String,
    /// Launchers written into the dock (dock-apps not counted).
    pub launchers: usize,
    /// Dock-apps written into the dock.
    pub dockapps: usize,
    /// Per-application attribute blocks written.
    pub apps: usize,
    /// What was left out, and why (same spirit as the import's list).
    pub skipped: Vec<String>,
}

/// Builds the two Window Maker files from Waystep's settings.
///
/// Pure: nothing is read from disk and nothing is written; [`write`] does
/// the latter. This separation lets `--dry-run` show the exact texts
/// without touching anything.
pub fn build(config: &Config, state: &State) -> Export {
    let mut export = Export::default();
    let wm_state = build_state(config, state, &mut export);
    export.wm_window_attributes = build_attributes(config, &mut export);
    export.wm_state = wm_state;
    export
}

/// Builds the text of `WMState`.
///
/// The state takes precedence over the configuration for the dock and the
/// dock-apps (`None` means "nothing remembered, use the configuration") —
/// the same rule the import applies, in reverse.
fn build_state(config: &Config, state: &State, export: &mut Export) -> String {
    let launchers = state.dock.clone().unwrap_or_else(|| config.dock.clone());
    let dockapps = state
        .dockapps
        .clone()
        .unwrap_or_else(|| config.dockapps.clone());

    // The dock: the logo tile first (Window Maker expects it at the top
    // and the import ignores it), then one tile per launcher and per
    // dock-app, top to bottom. `Position` is "column,row"; Waystep's dock
    // is a single column, hence the `0`.
    let mut icons = 0;
    let mut tiles = vec![logo()];
    let mut row = 1;
    for launcher in &launchers {
        // A drawer has no equivalent in `WMState`: it is reported and
        // left out, its contents too.
        if let Some(drawer) = &launcher.drawer {
            export.skipped.push(format!(
                "tiroir « {} » du dock : pas d'équivalent dans WMState",
                drawer.name
            ));
            continue;
        }
        if launcher.command.is_empty() {
            continue;
        }
        if launcher.icon.is_some() {
            icons += 1;
        }
        tiles.push(dock_tile(
            &launcher.window_id(),
            &command_string(&launcher.command),
            row,
            false,
        ));
        export.launchers += 1;
        row += 1;
    }
    for command in &dockapps {
        // `Name = "prog.DockApp"`: the import recognizes a dock-app by
        // its class (`wmaker::is_dockapp`), so the round trip keeps it a
        // dock-app. `AutoLaunch = Yes` makes Window Maker start it.
        let Some(prog) = command.first().map(|c| program(c)) else {
            continue;
        };
        tiles.push(dock_tile(
            &format!("{prog}.DockApp"),
            &command_string(command),
            row,
            true,
        ));
        export.dockapps += 1;
        row += 1;
    }
    if icons > 0 {
        export.skipped.push(format!(
            "{icons} icône(s) personnalisée(s) du dock : Window Maker prend l'icône des attributs d'application"
        ));
    }

    // One entry per workspace, in order, each with its Clip. A workspace
    // without a remembered icon list exports an empty one, so that the
    // index ↔ workspace mapping survives the round trip.
    let workspaces = config
        .workspaces
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut items: Vec<Plist> = Vec::new();
            if let Some(clip) = state.clip.get(i) {
                for (j, launcher) in clip.iter().enumerate() {
                    if launcher.drawer.is_some() || launcher.command.is_empty() {
                        continue;
                    }
                    items.push(dock_tile(
                        &launcher.window_id(),
                        &command_string(&launcher.command),
                        j as i32,
                        false,
                    ));
                }
            }
            Plist::Dict(vec![
                ("Name".to_owned(), Plist::String(name.clone())),
                (
                    "Clip".to_owned(),
                    Plist::Dict(vec![("Applications".to_owned(), Plist::Array(items))]),
                ),
            ])
        })
        .collect();

    let tree = Plist::Dict(vec![
        (
            "Dock".to_owned(),
            Plist::Dict(vec![("Applications".to_owned(), Plist::Array(tiles))]),
        ),
        ("Workspaces".to_owned(), Plist::Array(workspaces)),
    ]);
    plist::write(&tree)
}

/// The dock's header tile. Window Maker keeps its logo there
/// (`Logo.WMDock`, command `-`): the import skips it, the export writes it
/// back so that Window Maker recognizes the file as one of its own.
fn logo() -> Plist {
    dock_tile("Logo.WMDock", "-", 0, false)
}

/// One dock (or Clip) tile: `Name`, `Command`, `Position "col,row"`, plus
/// `AutoLaunch` for dock-apps and `Lock` everywhere (Window Maker then
/// refuses to remove the tile by mistake; the import ignores `Lock`).
fn dock_tile(name: &str, command: &str, row: i32, autolaunch: bool) -> Plist {
    let mut pairs = vec![
        ("Name".to_owned(), Plist::String(name.to_owned())),
        ("Command".to_owned(), Plist::String(command.to_owned())),
        ("Position".to_owned(), Plist::String(format!("0,{row}"))),
    ];
    if autolaunch {
        pairs.push(("AutoLaunch".to_owned(), Plist::String("Yes".to_owned())));
    }
    pairs.push(("Lock".to_owned(), Plist::String("Yes".to_owned())));
    Plist::Dict(pairs)
}

/// Base name of a program: `/usr/bin/foot` → `foot` (the `Name` keys of
/// Window Maker never carry a path).
fn program(cmd: &str) -> &str {
    cmd.rsplit('/').next().unwrap_or(cmd)
}

/// Text of a `Command` key — the reverse of `wmaker::command`.
///
/// Three cases:
/// - a command imported with shell characters (`xosview || xload`) comes
///   back as the three arguments `sh`, `-c`, `…`: the inner command is
///   written as is, and the import will hand it to the shell again (a
///   nested `sh -c "sh -c …"` would run the shell twice);
/// - otherwise each argument is quoted individually by [`shell_word`], so
///   that Window Maker (which runs the line through a shell) and the
///   import (which re-splits it with `split_command`, quotes aware)
///   both read back the original arguments: `foot -e "htop -d 5"` stays
///   three arguments, not five words.
fn command_string(args: &[String]) -> String {
    if let [prog, flag, inner] = args {
        if prog == "sh" && flag == "-c" {
            return inner.clone();
        }
    }
    args.iter()
        .map(|a| shell_word(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One command argument, quoted so that a shell and
/// [`crate::wmaker::split_command`] read it back as one argument.
///
/// A word made only of characters a shell leaves alone (letters, digits
/// and the common punctuation of program paths and options) is written
/// as is; anything else — whitespace, quote, shell substitutions — is
/// wrapped in double quotes with the four characters a double-quoted
/// string still interprets escaped: backslash, the quote itself, `$`
/// and the backtick.
fn shell_word(arg: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_-./+=:@%^,".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for c in arg.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Builds the text of `WMWindowAttributes`: one block per application
/// that has at least one attribute. Only the attributes that are set are
/// written (Window Maker's files have no `No` counterpart: a key left out
/// means "off"). `StartWorkspace` counts from 1 there, from 0 in Waystep.
/// Custom icons have no automatic equivalent: they are reported.
fn build_attributes(config: &Config, export: &mut Export) -> String {
    let mut pairs = Vec::new();
    for a in &config.apps {
        if a.icon.is_some() {
            export.skipped.push(format!(
                "icône de {} : Window Maker attend un fichier XPM dans WMWindowAttributes",
                a.id
            ));
        }
        let mut block = Vec::new();
        for (on, name) in [
            (a.no_titlebar, "NoTitlebar"),
            (a.keep_on_top, "KeepOnTop"),
            (a.keep_at_bottom, "KeepOnBottom"),
            (a.omnipresent, "Omnipresent"),
            (a.start_miniaturized, "StartMiniaturized"),
            (a.start_maximized, "StartMaximized"),
            (a.skip_window_list, "SkipWindowList"),
            (a.no_appicon, "NoAppIcon"),
        ] {
            if on {
                block.push((name.to_owned(), Plist::String("Yes".to_owned())));
            }
        }
        if let Some(w) = a.workspace {
            block.push((
                "StartWorkspace".to_owned(),
                Plist::String((w + 1).to_string()),
            ));
        }
        if !block.is_empty() {
            export.apps += 1;
            pairs.push((a.id.clone(), Plist::Dict(block)));
        }
    }
    plist::write(&Plist::Dict(pairs))
}

/// Writes the two files into `dir` (created if needed) and returns their
/// paths. Backing up the previous files is the caller's job (`main.rs`
/// copies them to `*.avant-export` first).
///
/// The writing is a *merge* (see [`merged_text`]): what Waystep manages
/// is rewritten, what the existing file holds beyond it (application
/// icons, dock settings…) is kept.
pub fn write(dir: &Path, export: &Export) -> Result<Vec<PathBuf>, ConfigError> {
    std::fs::create_dir_all(dir).map_err(|source| ConfigError::Io {
        path: dir.to_owned(),
        source,
    })?;
    let mut files = Vec::new();
    for (name, text) in [
        ("WMState", export.wm_state.as_str()),
        ("WMWindowAttributes", export.wm_window_attributes.as_str()),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, merged_text(dir, name, text)).map_err(|source| ConfigError::Io {
            path: path.clone(),
            source,
        })?;
        files.push(path);
    }
    Ok(files)
}

/// The text to write for one file: the fresh export merged into the
/// existing file of `dir`, or the fresh export alone when there is no
/// readable previous version.
///
/// Why a merge: the export used to replace `WMState` and
/// `WMWindowAttributes` entirely, losing everything Waystep does not
/// manage — the `Icon` of each application and dock tile, and any other
/// setting from a real Window Maker session. The backup is still made by
/// the caller; with the merge it is only a precaution.
fn merged_text(dir: &Path, name: &str, fresh: &str) -> String {
    let fresh = match plist::parse(fresh) {
        Ok(p) => p,
        // Unreachable in practice (`build` serializes a tree it built),
        // but writing the text as is is the safest fallback anyway.
        Err(_) => return fresh.to_owned(),
    };
    let old = std::fs::read_to_string(dir.join(name))
        .ok()
        .and_then(|t| plist::parse(&t).ok());
    match old {
        None => plist::write(&fresh),
        Some(old) => plist::write(&match name {
            "WMState" => merge_state(&old, &fresh),
            _ => merge_attributes(&old, &fresh),
        }),
    }
}

// --- Merging helpers ----------------------------------------------------
//
// The rule everywhere: Waystep's values win for what it writes; anything
// the existing file holds (extra keys, unknown tiles) is kept.

/// The `(key, value)` pairs of a dictionary, `None` for any other value.
fn dict_pairs(p: &Plist) -> Option<&[(String, Plist)]> {
    match p {
        Plist::Dict(d) => Some(d),
        _ => None,
    }
}

/// The items of an array, `None` for any other value.
fn array_items(p: &Plist) -> Option<&[Plist]> {
    match p {
        Plist::Array(a) => Some(a),
        _ => None,
    }
}

/// String value of one key of a dictionary (last occurrence, like the
/// parser's own `get`).
fn key_str<'a>(p: &'a Plist, key: &str) -> Option<&'a str> {
    dict_pairs(p)?
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| match v {
            Plist::String(s) => Some(s.as_str()),
            _ => None,
        })
}

/// Merge of two dictionaries: `fresh`'s keys override `old`'s, `old`'s
/// extra keys are kept. A side that is not a dictionary returns `fresh`.
fn merge_dict(old: &Plist, fresh: &Plist) -> Plist {
    let Some(o) = dict_pairs(old) else {
        return fresh.clone();
    };
    let Some(f) = dict_pairs(fresh) else {
        return fresh.clone();
    };
    let mut out = o.to_vec();
    for (k, v) in f {
        match out.iter_mut().find(|(key, _)| key == k) {
            Some(slot) => slot.1 = v.clone(),
            None => out.push((k.clone(), v.clone())),
        }
    }
    Plist::Dict(out)
}

/// `Name` of a dock tile (the merge key: two exports of the same
/// application match by name, the logo by `Logo.WMDock`).
fn tile_name(t: &Plist) -> Option<&str> {
    key_str(t, "Name")
}

/// Merge of two tile lists (dock, Clip): old tiles kept — with fresh
/// values for those whose name matches — fresh tiles appended.
///
/// Returns the merged list and the ranks of the *appended* tiles, whose
/// position may need fixing (see `merge_state`).
fn merge_tiles(old: &[Plist], fresh: &[Plist]) -> (Vec<Plist>, Vec<usize>) {
    let mut out = old.to_vec();
    let mut appended = Vec::new();
    for f in fresh {
        let pos = tile_name(f).and_then(|n| out.iter().position(|t| tile_name(t) == Some(n)));
        match pos {
            Some(i) => {
                let base = out[i].clone();
                out[i] = merge_dict(&base, f);
            }
            None => {
                appended.push(out.len());
                out.push(f.clone());
            }
        }
    }
    (out, appended)
}

/// The `Applications` array of the dock dict (`Dock = {Applications = (…); }`).
fn dock_apps(p: &Plist) -> Option<&[Plist]> {
    dict_pairs(p)?
        .iter()
        .rev()
        .find(|(k, _)| k == "Applications")
        .and_then(|(_, v)| array_items(v))
}

/// The `Applications` array of a workspace's Clip.
fn clip_apps(clip: &Plist) -> Option<&[Plist]> {
    dict_pairs(clip)?
        .iter()
        .rev()
        .find(|(k, _)| k == "Applications")
        .and_then(|(_, v)| array_items(v))
}

/// `Position` of a tile, as `(column, row)` (`"0,4"`).
fn position_of(t: &Plist) -> Option<(i64, i64)> {
    let (col, row) = key_str(t, "Position")?.split_once(',')?;
    Some((col.trim().parse().ok()?, row.trim().parse().ok()?))
}

/// Writes `(col, row)` into a tile's `Position` key.
fn set_position(t: &mut Plist, col: i64, row: i64) {
    if let Plist::Dict(d) = t {
        let value = Plist::String(format!("{col},{row}"));
        match d.iter_mut().rev().find(|(k, _)| k == "Position") {
            Some(slot) => slot.1 = value,
            None => d.push(("Position".to_owned(), value)),
        }
    }
}

/// Merge of the two `WMState` trees.
///
/// Top level: the keys Waystep writes (`Dock`, `Workspaces`) are merged
/// section by section; every other key of the existing file (Window
/// Maker keeps several there) is kept. The dock is positional: tiles
/// appended without a free cell are placed on the first free row of the
/// first column, below the used cells.
fn merge_state(old: &Plist, fresh: &Plist) -> Plist {
    let Some(o) = dict_pairs(old) else {
        return fresh.clone();
    };
    let Some(f) = dict_pairs(fresh) else {
        return fresh.clone();
    };
    let mut out = o.to_vec();
    for (k, v) in f {
        let merged = match k.as_str() {
            "Dock" => merge_dock(o.iter().find(|(key, _)| key == k).map(|(_, val)| val), v),
            "Workspaces" => match (o.iter().find(|(key, _)| key == k).map(|(_, val)| val), v) {
                (Some(old), Plist::Array(fw)) => match array_items(old) {
                    Some(ow) => Plist::Array(merge_workspaces(ow, fw)),
                    None => v.clone(),
                },
                _ => v.clone(),
            },
            _ => v.clone(),
        };
        match out.iter_mut().find(|(key, _)| key == k) {
            Some(slot) => slot.1 = merged,
            None => out.push((k.clone(), merged)),
        }
    }
    Plist::Dict(out)
}

/// Merge of the `Dock` section: the dict merged, then the tile list,
/// then the positions of the tiles Waystep appends repaired.
fn merge_dock(old: Option<&Plist>, fresh: &Plist) -> Plist {
    let mut out = match old {
        Some(o) => merge_dict(o, fresh),
        None => fresh.clone(),
    };
    if let (Some(oa), Some(fa)) = (old.and_then(dock_apps), dock_apps(fresh)) {
        let (mut tiles, appended) = merge_tiles(oa, fa);
        // The existing tiles keep their cells. An appended tile whose
        // own position is free keeps it; otherwise it lands on the first
        // free row of the first column, below the used cells (the
        // Waystep dock is one column; Window Maker reflows its own tiles
        // as needed). The `used` set grows as tiles are placed, so that
        // two appended tiles never share a cell.
        let mut used: Vec<(i64, i64)> = tiles
            .iter()
            .enumerate()
            .filter(|(i, _)| !appended.contains(i))
            .filter_map(|(_, t)| position_of(t))
            .collect();
        for &i in &appended {
            let Some(t) = tiles.get_mut(i) else {
                continue;
            };
            match position_of(t) {
                Some(p) if !used.contains(&p) => used.push(p),
                _ => {
                    let mut row = used.iter().map(|(_, r)| *r).max().unwrap_or(0) + 1;
                    while used.contains(&(0, row)) {
                        row += 1;
                    }
                    set_position(t, 0, row);
                    used.push((0, row));
                }
            }
        }
        if let Plist::Dict(d) = &mut out {
            if let Some(slot) = d.iter_mut().rev().find(|(k, _)| k == "Applications") {
                slot.1 = Plist::Array(tiles);
            }
        }
    }
    out
}

/// Merge of the `Workspaces` section: matched by `Name`, the Clip of a
/// matched workspace merged tile by tile (the icons kept by the user in
/// Window Maker survive), unmatched workspaces kept or appended.
fn merge_workspaces(old: &[Plist], fresh: &[Plist]) -> Vec<Plist> {
    let mut out = old.to_vec();
    for f in fresh {
        let pos =
            key_str(f, "Name").and_then(|n| out.iter().position(|w| key_str(w, "Name") == Some(n)));
        match pos {
            Some(i) => {
                let base = out[i].clone();
                let mut merged = merge_dict(&base, f);
                let (oc, fc) = (key_dict(&base, "Clip"), key_dict(f, "Clip"));
                if let (Some(oc), Some(fc)) = (oc, fc) {
                    if let (Some(oa), Some(fa)) = (clip_apps(oc), clip_apps(fc)) {
                        let (tiles, _) = merge_tiles(oa, fa);
                        let clip =
                            Plist::Dict(vec![("Applications".to_owned(), Plist::Array(tiles))]);
                        if let Plist::Dict(d) = &mut merged {
                            if let Some(slot) = d.iter_mut().rev().find(|(k, _)| k == "Clip") {
                                slot.1 = clip;
                            }
                        }
                    }
                }
                out[i] = merged;
            }
            None => out.push(f.clone()),
        }
    }
    out
}

/// The dictionary value of one key of a dictionary.
fn key_dict<'a>(p: &'a Plist, key: &str) -> Option<&'a Plist> {
    dict_pairs(p)?
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Merge of the two `WMWindowAttributes` trees: a block per application,
/// matched by the top-level key; the `Icon` and the other unmanaged keys
/// of an existing block are kept, Waystep's override theirs.
fn merge_attributes(old: &Plist, fresh: &Plist) -> Plist {
    let Some(o) = dict_pairs(old) else {
        return fresh.clone();
    };
    let Some(f) = dict_pairs(fresh) else {
        return fresh.clone();
    };
    let mut out = o.to_vec();
    for (k, v) in f {
        match out.iter().position(|(key, _)| key == k) {
            Some(i) => {
                let base = out[i].1.clone();
                out[i].1 = merge_dict(&base, v);
            }
            None => out.push((k.clone(), v.clone())),
        }
    }
    Plist::Dict(out)
}

impl Export {
    /// Summary shown to the user, in the style of the import's report.
    pub fn report(&self) -> String {
        let mut r = format!(
            "dock : {} lanceur(s), {} dock-app(s)\n",
            self.launchers, self.dockapps
        );
        if self.apps > 0 {
            r += &format!("attributs de {} application(s)\n", self.apps);
        }
        for s in &self.skipped {
            r += &format!("non exporté : {s}\n");
        }
        r
    }
}

// Export tests. The interesting one is the round trip: export the
// settings, re-read them with the import, and check that everything comes
// back — this is the promise of "round-trip compatibility".
#[cfg(test)]
mod tests {
    use super::*;
    use crate::wmaker;
    use crate::{AppAttributes, Drawer, Launcher};

    /// Temporary directory, unique per test and per run (process id).
    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("waystep-wmexport-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A small but complete configuration: two workspaces, one launcher,
    /// one dock-app, one application with attributes.
    fn config() -> Config {
        let mut config = Config::parse(crate::DEFAULT_CONFIG).unwrap();
        config.workspaces = vec!["Main".to_owned(), "Web".to_owned()];
        config.dock = vec![Launcher {
            command: vec!["xterm".to_owned()],
            ..Default::default()
        }];
        config.dockapps = vec![vec!["wmcpuload".to_owned()]];
        config.apps = vec![AppAttributes {
            id: "xterm".to_owned(),
            no_titlebar: true,
            workspace: Some(1),
            ..Default::default()
        }];
        config
    }

    /// The matching state: the dock remembered (it takes precedence), and
    /// one icon kept by the Clip of the second workspace.
    fn state() -> State {
        State {
            dock: Some(vec![Launcher {
                command: vec!["xterm".to_owned()],
                ..Default::default()
            }]),
            dockapps: Some(vec![vec!["wmcpuload".to_owned()]]),
            clip: vec![
                vec![],
                vec![Launcher {
                    command: vec!["firefox".to_owned(), "--new-window".to_owned()],
                    app_id: Some("firefox".to_owned()),
                    ..Default::default()
                }],
            ],
            ..Default::default()
        }
    }

    /// Export → import: the dock, the dock-apps, the workspaces, the Clip
    /// and the attributes come back (up to the details Window Maker itself
    /// imposes: an app_id is re-derived from the `Name` key).
    #[test]
    fn round_trip() {
        let (config, state) = (config(), state());
        let export = build(&config, &state);
        let dir = temp_dir("round-trip");
        let files = write(&dir, &export).unwrap();
        assert_eq!(files.len(), 2);
        let imported = wmaker::import(&dir).unwrap();
        assert_eq!(
            imported.workspaces.as_deref(),
            Some(&["Main".to_owned(), "Web".to_owned()][..])
        );
        let launchers = imported.launchers.unwrap();
        assert_eq!(launchers.len(), 1);
        assert_eq!(launchers[0].command, ["xterm".to_owned()]);
        assert_eq!(launchers[0].app_id.as_deref(), Some("xterm"));
        assert_eq!(
            imported.dockapps.as_deref(),
            Some(&[vec!["wmcpuload".to_owned()]][..])
        );
        let clip = imported.clip.unwrap();
        assert_eq!(clip.len(), 2);
        assert_eq!(
            clip[1][0].command,
            ["firefox".to_owned(), "--new-window".to_owned()]
        );
        assert_eq!(clip[1][0].app_id.as_deref(), Some("firefox"));
        assert_eq!(imported.apps.len(), 1);
        assert_eq!(imported.apps[0].id, "xterm");
        assert!(imported.apps[0].no_titlebar);
        assert_eq!(imported.apps[0].workspace, Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command imported with shell characters is written back as is and
    /// recognized again; the report mentions nothing for it.
    #[test]
    fn shell_commands_survive() {
        let mut config = config();
        config.dock = vec![Launcher {
            command: vec![
                "sh".to_owned(),
                "-c".to_owned(),
                "xosview || xload".to_owned(),
            ],
            ..Default::default()
        }];
        let state = State {
            dock: Some(config.dock.clone()),
            dockapps: Some(vec![]),
            ..state()
        };
        let export = build(&config, &state);
        assert!(export.wm_state.contains("xosview || xload"));
        let dir = temp_dir("shell");
        write(&dir, &export).unwrap();
        let imported = wmaker::import(&dir).unwrap();
        assert_eq!(
            imported.launchers.unwrap()[0].command,
            [
                "sh".to_owned(),
                "-c".to_owned(),
                "xosview || xload".to_owned()
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An argument holding spaces stays one argument: written quoted in
    /// the `Command`, read back as one word by the import.
    #[test]
    fn arguments_with_spaces_round_trip() {
        let mut config = config();
        config.dock = vec![Launcher {
            command: vec!["foot".to_owned(), "-e".to_owned(), "htop -d 5".to_owned()],
            ..Default::default()
        }];
        let state = State {
            dock: Some(config.dock.clone()),
            dockapps: Some(vec![]),
            ..state()
        };
        let export = build(&config, &state);
        // The Command carries the quotes (escaped by the plist writer as
        // `\"`, the raw string below matches them); a shell would run
        // the same three arguments.
        assert!(export.wm_state.contains(r#"foot -e \"htop -d 5\""#));
        let dir = temp_dir("spaces");
        write(&dir, &export).unwrap();
        let imported = wmaker::import(&dir).unwrap();
        assert_eq!(
            imported.launchers.unwrap()[0].command,
            ["foot".to_owned(), "-e".to_owned(), "htop -d 5".to_owned()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The existing files are merged, not replaced: an application icon
    /// (`Icon` of a WMWindowAttributes block, of a WMState tile) and a
    /// dock tile unknown to Waystep survive the export.
    #[test]
    fn export_merges_with_existing_files() {
        let dir = temp_dir("merge");
        // A previous Window Maker session: an icon for xterm, an extra
        // dock tile (xeyes), a second dock column.
        std::fs::write(
            dir.join("WMWindowAttributes"),
            "{ xterm = { Icon = \"xterm.xpm\"; }; xeyes = { Icon = \"xeyes.xpm\"; KeepOnTop = Yes; }; }",
        )
        .unwrap();
        std::fs::write(
            dir.join("WMState"),
            "{ Dock = { Applications = ( {Name = Logo.WMDock; Command = -; Position = \"0,0\"; }, \
              {Name = xeyes.XEyes; Command = xeyes; Position = \"1,0\"; Icon = \"xeyes.xpm\"; } ); }; \
              Workspaces = ( {Name = Main; Clip = {Applications = (); }; } ); }",
        )
        .unwrap();
        let (config, state) = (config(), state());
        write(&dir, &build(&config, &state)).unwrap();
        let wm_state =
            plist::parse(&std::fs::read_to_string(dir.join("WMState")).unwrap()).unwrap();
        let attrs = plist::parse(&std::fs::read_to_string(dir.join("WMWindowAttributes")).unwrap())
            .unwrap();
        // The attribute block of xterm: Waystep's keys (NoTitlebar), and
        // the icon of the previous session kept. The xeyes block, which
        // Waystep knows nothing about, is intact.
        assert_eq!(wmaker::import(&dir).unwrap().apps.len(), 2);
        let xterm_app = key_dict(&attrs, "xterm").unwrap();
        assert_eq!(key_str(xterm_app, "Icon"), Some("xterm.xpm"));
        let xeyes_app = key_dict(&attrs, "xeyes").unwrap();
        assert_eq!(key_str(xeyes_app, "Icon"), Some("xeyes.xpm"));
        assert_eq!(key_str(xeyes_app, "KeepOnTop"), Some("Yes"));
        let dock = key_dict(&wm_state, "Dock").unwrap();
        let apps = dock_apps(dock).unwrap();
        // Merged with the icon kept for the xeyes tile kept too.
        assert!(apps.iter().any(|t| tile_name(t) == Some("xeyes.XEyes")));
        // The xterm tile is appended: its (0, row) cell is not taken by
        // an existing tile (xeyes sits on column 1 there).
        let xterm = apps.iter().find(|t| tile_name(t) == Some("xterm")).unwrap();
        assert_eq!(position_of(xterm), Some((0, 1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What has no equivalent (drawers, custom icons) is reported, not
    /// silently dropped.
    #[test]
    fn drawers_and_icons_are_reported() {
        let mut config = config();
        config.dock = vec![Launcher {
            command: vec!["xterm".to_owned()],
            icon: Some("terminal".to_owned()),
            drawer: Some(Drawer {
                name: "Terminaux".to_owned(),
                items: vec![],
            }),
            ..Default::default()
        }];
        config.apps.push(AppAttributes {
            id: "foo".to_owned(),
            icon: Some("foo.xpm".to_owned()),
            ..Default::default()
        });
        let state = State {
            dock: Some(config.dock.clone()),
            ..state()
        };
        let export = build(&config, &state);
        assert!(export.skipped.iter().any(|s| s.contains("tiroir")));
        assert!(export.skipped.iter().any(|s| s.contains("icône")));
        // The drawer's launcher is not in the dock: only the dock-app is
        // left, next to the logo.
        assert_eq!(export.launchers, 0);
        assert_eq!(export.dockapps, 1);
    }
}
