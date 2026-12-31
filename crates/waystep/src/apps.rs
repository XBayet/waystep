// SPDX-License-Identifier: GPL-3.0-or-later
//! Installed applications, read from `.desktop` files (freedesktop "Desktop
//! Entry" specification), for the "Applications" submenu.
//!
//! # Place in the whole
//!
//! A module with no dependency on the compositor: it reads text files and
//! returns plain values, which makes it easy to test. It is used in two
//! places:
//!
//! - `menu.rs` builds the "Applications" submenu with [`scan`] and
//!   [`by_category`];
//! - `dock.rs` finds, for a window being attached to the dock, the command
//!   of its application ([`App::matches`]).
//!
//! # The `.desktop` format in brief
//!
//! A text file made of `[Name]` sections and `Key=Value` lines. Only the
//! `[Desktop Entry]` section matters to us: `Type`, `Name` (and its
//! translations `Name[fr]`…), `Exec` (the command), `Categories`, `Icon`,
//! etc. The files are looked up in the `applications/` folders of the XDG
//! data directories, from highest to lowest priority.
//!
//! # Rust notions met here
//!
//! - `&'static str`: a string whose lifetime is that of the program (here,
//!   the hard-coded category labels), which can therefore be kept anywhere
//!   without copying.
//! - Iterator chains (`filter_map`, `find_map`, `chain`…) and `Option` as a
//!   "maybe absent" value.
//! - `BTreeMap` (sorted map) and `HashSet` (set without duplicates).
//! - Character-by-character parsing with `chars()` and `peekable()`.
//! - Recursion (directory walk), `#[cfg(test)]` unit tests.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

/// A launchable application.
///
/// `#[derive(Debug, Clone, PartialEq, Eq)]`: debug formatting, deep copy
/// with `.clone()`, comparison with `==` (useful in tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// Command, with field codes (`%f`, `%U`…) removed.
    pub exec: Vec<String>,
    /// To be run in a terminal.
    pub terminal: bool,
    /// Main category, French menu label (the i18n base language).
    pub category: &'static str,
    /// File identifier (`org.gnome.Nautilus` for
    /// `org.gnome.Nautilus.desktop`).
    pub id: String,
    /// Icon (`Icon=`).
    pub icon: Option<String>,
    /// Window class (`StartupWMClass=`).
    pub wm_class: Option<String>,
}

impl App {
    /// Does this application open the windows with identifier `window_id`
    /// (Wayland app_id or X11 class)?
    ///
    /// Case-insensitive comparison, in three ways: full `.desktop`
    /// identifier, `StartupWMClass`, or last segment of the identifier
    /// (`org.gnome.Nautilus` matches `nautilus`). An empty window identifier
    /// matches nothing.
    pub fn matches(&self, window_id: &str) -> bool {
        let w = window_id.to_lowercase();
        let id = self.id.to_lowercase();
        !w.is_empty()
            && (id == w
                || self
                    .wm_class
                    .as_ref()
                    .is_some_and(|c| c.to_lowercase() == w)
                || id.rsplit('.').next() == Some(w.as_str()))
    }
}

/// Main freedesktop categories → menu labels, in order of priority: an
/// application that declares several goes under the first one here (the
/// most specific: Games before Internet, Development before Accessories,
/// Office before Graphics, Settings before Internet and System).
///
/// Constant array of pairs (`&[(…)]`: a slice of tuples), walked in order;
/// several categories may share a label.
const CATEGORIES: &[(&str, &str)] = &[
    ("Game", "Games"),
    ("Development", "Development"),
    ("Office", "Office"),
    ("Graphics", "Graphics"),
    ("AudioVideo", "Multimedia"),
    ("Audio", "Multimedia"),
    ("Video", "Multimedia"),
    ("Education", "Education"),
    ("Science", "Science"),
    ("Settings", "Settings"),
    ("Network", "Internet"),
    ("System", "System"),
    ("Utility", "Accessories"),
];
/// Label of applications without a recognized main category.
const OTHER: &str = "Other";

/// `applications/` folders in order of priority ($XDG_DATA_HOME first).
///
/// Follows the XDG Base Directory specification: `XDG_DATA_HOME` (if it is
/// absolute) or `~/.local/share`, then each folder of `XDG_DATA_DIRS`
/// (`/usr/local/share:/usr/share` by default).
pub fn application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    // `Option::into_iter` yields 0 or 1 element: the personal folder, if it
    // exists, goes to the front of the list.
    home.into_iter()
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .map(|d| d.join("applications"))
        .collect()
}

/// Message language (`fr_FR.UTF-8` → `fr_FR`), for the `Name[xx]` keys.
///
/// First non-empty variable among `LC_ALL`, `LC_MESSAGES`, `LANG`; the
/// neutral locales `C` and `POSIX` are ignored. The charset (`.UTF-8`) and
/// the modifier (`@euro`) are removed.
pub fn locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty() && v != "C" && v != "POSIX")
        .map(|v| v.split(['.', '@']).next().unwrap_or_default().to_owned())
}

/// All visible applications, sorted by name. A given identifier
/// (`org.example.App.desktop`) is only kept from the highest-priority folder.
///
/// Folders are read in the given order; `seen` remembers the identifiers
/// already met (`insert` returns `false` for a duplicate). An unreadable or
/// hidden file is simply skipped, but its identifier stays "seen": it masks
/// the files with the same name in lower-priority folders, as the
/// specification requires.
pub fn scan(dirs: &[PathBuf], locale: Option<&str>) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect_desktop_files(dir, dir, &mut files);
        files.sort();
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(mut app) = parse_desktop(&text, locale) {
                app.id = id.strip_suffix(".desktop").unwrap_or(&id).to_owned();
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Applications grouped by category (alphabetical order, "Other" last).
///
/// The sort key is the pair ("is it Other?", label): since `false` sorts
/// before `true`, "Other" comes after every other category, and a
/// `BTreeMap` keeps its keys sorted. Labels are ordered by their UTF-8
/// bytes (an accented initial sorts after the unaccented letters).
/// Applications keep the order of the list received.
pub fn by_category(apps: Vec<App>) -> Vec<(&'static str, Vec<App>)> {
    let mut map: BTreeMap<(bool, &'static str), Vec<App>> = BTreeMap::new();
    for app in apps {
        // `entry(…).or_default()`: the category's list, created empty if needed.
        map.entry((app.category == OTHER, app.category))
            .or_default()
            .push(app);
    }
    map.into_iter().map(|((_, c), apps)| (c, apps)).collect()
}

/// Appends to `out` the `.desktop` files of `dir` and its subfolders, with
/// their freedesktop identifier (computed relative to `root`).
///
/// Read errors (missing folder, permissions) are silent: a non-existent
/// XDG folder is a normal case.
fn collect_desktop_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // `flatten()` skips the unreadable entries (`Err`) of the iterator.
    for entry in entries.flatten() {
        let path = entry.path();
        // Real subfolders only, down to 4 levels: a symbolic link to a parent
        // folder would make the walk loop forever.
        let is_real_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let depth = path
            .strip_prefix(root)
            .map_or(0, |p| p.components().count());
        if is_real_dir && depth <= 4 {
            collect_desktop_files(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            // Identifier: relative path, with "/" replaced by "-".
            let id = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('/', "-");
            out.push((id, path));
        }
    }
}

/// Parses a `.desktop` file; `None` if it must not appear in the menu.
///
/// Excluded: anything that is not `Type=Application` (links, folders),
/// `NoDisplay=true` or `Hidden=true`, entries reserved for certain
/// environments (`OnlyShowIn`), a `TryExec` that cannot be found, an empty
/// command or a missing name. The `id` is left empty: [`scan`] fills it in
/// from the file name.
pub fn parse_desktop(text: &str, locale: Option<&str>) -> Option<App> {
    let mut in_entry = false;
    let mut name = None;
    // Best translated name found: (rank in `wanted`, text). A lower rank is
    // a more precise match.
    let mut localized: Option<(usize, String)> = None;
    let mut exec = None;
    let mut terminal = false;
    let mut categories = String::new();
    let mut is_app = false;
    let mut try_exec = None;
    let mut icon = None;
    let mut wm_class = None;

    // Accepted localized keys, from most to least precise.
    // For `fr_CA`: `Name[fr_CA]`, then `Name[fr]`.
    let wanted: Vec<String> = locale
        .map(|l| {
            let mut v = vec![l.to_owned()];
            if let Some((lang, _)) = l.split_once('_') {
                v.push(lang.to_owned());
            }
            v
        })
        .unwrap_or_default();

    // Line-by-line reading. A `[…]` header switches section; only the lines
    // of `[Desktop Entry]` count (the `[Desktop Action …]` sections describe
    // secondary actions, ignored here).
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), unescape(value.trim()));
        // A `match` on strings: each known key fills its variable.
        // The `"NoDisplay" | "Hidden" if …` arm combines two patterns and a
        // guard; if the guard is false, matching moves on to the next arms.
        match key {
            "Type" => is_app = value == "Application",
            "Name" => name = Some(value),
            "Exec" => exec = Some(value),
            "TryExec" => try_exec = Some(value),
            "Terminal" => terminal = value == "true",
            "Categories" => categories = value,
            "Icon" => icon = Some(value),
            "StartupWMClass" => wm_class = Some(value),
            "NoDisplay" | "Hidden" if value == "true" => return None,
            // Reserved for other environments.
            "OnlyShowIn" => return None,
            _ => {
                if let Some(lang) = key.strip_prefix("Name[").and_then(|k| k.strip_suffix(']')) {
                    if let Some(rank) = wanted.iter().position(|w| w == lang) {
                        if localized.as_ref().is_none_or(|(r, _)| rank < *r) {
                            localized = Some((rank, value));
                        }
                    }
                }
            }
        }
    }
    // Final checks, then assembly. `exec?` and the final `?` on the name
    // make the function return `None` if the corresponding key was missing.
    if !is_app {
        return None;
    }
    if try_exec.is_some_and(|t| !in_path(&t)) {
        return None;
    }
    let exec = parse_exec(&exec?);
    if exec.is_empty() {
        return None;
    }
    // The known main category of the list that comes first in
    // `CATEGORIES`, whatever its place in the file: Steam
    // (`Network;FileTransfer;Game;`) goes to Games, not to Internet.
    let listed: Vec<&str> = categories.split(';').collect();
    let category = CATEGORIES
        .iter()
        .find(|(k, _)| listed.contains(k))
        .map_or(OTHER, |(_, l)| *l);
    Some(App {
        name: localized.map(|(_, n)| n).or(name)?,
        exec,
        terminal,
        category,
        id: String::new(),
        icon,
        wm_class,
    })
}

/// Escapes in string values: `\s`, `\n`, `\t`, `\r`, `\\`.
///
/// An unknown escape is kept as is (backslash included), which leaves the
/// `Exec`-specific escapes (`\"`, `\$`…) to [`parse_exec`].
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Splits an `Exec=` line into arguments: double quotes, escapes `\"`,
/// `` \` ``, `\$`, `\\` inside quotes; field codes removed, `%%` → `%`.
///
/// A small state machine: `quoted` tells whether we are inside quotes,
/// `current` accumulates the argument being built, `has_arg` tells whether
/// it must be kept even when empty (the `""` case). A blank outside quotes
/// ends the argument. No shell is invoked: the command is launched directly
/// with these arguments.
pub fn parse_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_arg = false;
    let mut quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has_arg = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ' ' | '\t' if !quoted => {
                if has_arg {
                    // `mem::take` returns the current string and leaves an
                    // empty string in its place, without copying.
                    args.push(std::mem::take(&mut current));
                    has_arg = false;
                }
            }
            '%' => {
                // %% gives %, any other field code (%f, %U, %i…) is removed.
                if let Some('%') = chars.next() {
                    current.push('%');
                }
                has_arg = has_arg || !current.is_empty();
            }
            _ => {
                current.push(c);
                has_arg = true;
            }
        }
    }
    if has_arg {
        args.push(current);
    }
    args.retain(|a| !a.is_empty());
    args
}

/// Does the program exist (absolute path, or in the PATH)?
///
/// Used for the `TryExec` check. A name containing `/` is tested as is;
/// otherwise a file with that name is searched in each folder of `PATH`.
fn in_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).exists();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Tests of the module: command splitting, `.desktop` file parsing, and
/// walking real folders created in the temporary directory.
#[cfg(test)]
mod tests {
    use super::*;

    /// `Exec` splitting: field codes removed, quotes and escapes, `%%`, path
    /// with a space, blank line.
    #[test]
    fn exec_lines() {
        assert_eq!(parse_exec("firefox %u"), ["firefox"]);
        assert_eq!(
            parse_exec(r#"sh -c "echo \"a b\" \$HOME" %F"#),
            ["sh", "-c", r#"echo "a b" $HOME"#]
        );
        assert_eq!(parse_exec("prog --size=100%%"), ["prog", "--size=100%"]);
        assert_eq!(parse_exec("prog --file=%f x"), ["prog", "--file=", "x"]);
        assert_eq!(
            parse_exec(r#""/opt/My App/run" -x"#),
            ["/opt/My App/run", "-x"]
        );
        assert!(parse_exec("   ").is_empty());
    }

    /// Choice of the most precise translated name, action section ignored,
    /// main category, and exclusion cases (hidden, link, GNOME-only, missing
    /// `TryExec`).
    #[test]
    fn desktop_entries() {
        let text = "\
[Desktop Entry]
Type=Application
Name=Text Editor
Name[fr]=Éditeur de texte
Name[fr_CA]=Éditeur
Exec=gedit %U
Categories=GNOME;GTK;Utility;TextEditor;

[Desktop Action new-window]
Name=New Window
Exec=gedit --new-window
";
        let app = parse_desktop(text, Some("fr_FR")).unwrap();
        assert_eq!(app.name, "Éditeur de texte");
        assert_eq!(app.exec, ["gedit"]);
        assert_eq!(app.category, "Accessories");
        assert!(!app.terminal);
        assert_eq!(parse_desktop(text, Some("fr_CA")).unwrap().name, "Éditeur");
        assert_eq!(parse_desktop(text, None).unwrap().name, "Text Editor");

        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n";
        assert_eq!(parse_desktop(hidden, None), None);
        let link = "[Desktop Entry]\nType=Link\nName=X\nURL=http://x\n";
        assert_eq!(parse_desktop(link, None), None);
        let gnome_only = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nOnlyShowIn=GNOME;\n";
        assert_eq!(parse_desktop(gnome_only, None), None);
        let missing = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nTryExec=/nonexistent/x\n";
        assert_eq!(parse_desktop(missing, None), None);
        let term = "[Desktop Entry]\nType=Application\nName=htop\nExec=htop\nTerminal=true\nCategories=Monitor;\n";
        let htop = parse_desktop(term, None).unwrap();
        assert!(htop.terminal);
        assert_eq!(htop.category, "Other");
    }

    /// With several main categories, the most specific one wins, whatever
    /// the order of the file: Steam goes to Games, a terminal to System,
    /// a document viewer to Office.
    #[test]
    fn main_category_by_priority() {
        let category = |cats: &str| {
            let text =
                format!("[Desktop Entry]\nType=Application\nName=X\nExec=x\nCategories={cats}\n");
            parse_desktop(&text, None).unwrap().category
        };
        assert_eq!(category("Network;FileTransfer;Game;"), "Games");
        assert_eq!(category("Utility;TerminalEmulator;System;"), "System");
        assert_eq!(category("Graphics;Office;Viewer;"), "Office");
        assert_eq!(category("Network;Settings;"), "Settings");
        assert_eq!(category("Utility;Development;"), "Development");
    }

    /// Ensures that the higher-priority folder masks the same identifier in a
    /// lower-priority folder, that subfolders are walked, that sorting by
    /// name ignores case, and that "Other" comes last.
    #[test]
    fn scan_dedupes_and_groups() {
        let tmp = std::env::temp_dir().join(format!("waystep-apps-{}", std::process::id()));
        let (high, low) = (tmp.join("high"), tmp.join("low"));
        std::fs::create_dir_all(high.join("sub")).unwrap();
        std::fs::create_dir_all(&low).unwrap();
        let entry = |name: &str, cat: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=true\nCategories={cat};\n"
            )
        };
        std::fs::write(high.join("a.desktop"), entry("Alpha", "Game")).unwrap();
        std::fs::write(low.join("a.desktop"), entry("Alpha (ignored)", "Game")).unwrap();
        std::fs::write(high.join("sub/b.desktop"), entry("beta", "Office")).unwrap();
        std::fs::write(low.join("c.desktop"), entry("Gamma", "Nothing")).unwrap();
        let apps = scan(&[high, low], None);
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "Gamma"]);
        let groups: Vec<_> = by_category(apps)
            .into_iter()
            .map(|(c, a)| (c, a.len()))
            .collect();
        assert_eq!(groups, [("Games", 1), ("Office", 1), ("Other", 1)]);
        std::fs::remove_dir_all(tmp).unwrap();
    }
}
