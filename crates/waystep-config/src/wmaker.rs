// SPDX-License-Identifier: GPL-3.0-or-later
//! Import of Window Maker's settings (`~/GNUstep/Defaults`):
//!
//! - `WindowMaker`: window placement, keyboard shortcuts;
//! - `WMRootMenu`: root menu (property list format);
//! - `WMState`: dock contents, workspace names.
//!
//! Read-only: Window Maker's files are never modified. Whatever has no
//! equivalent in Waystep is listed in the report.
//!
//! Flow, in two separate stages:
//! 1. [`import`] reads the files (through [`crate::plist`]) and fills an
//!    [`Import`] structure: settings translated to KDL, launchers, list of
//!    what was left out. Nothing is written.
//! 2. [`Import::apply`] writes that result into the configuration
//!    (through [`ConfigEditor`], which keeps the comments) and into the
//!    state ([`State`]: dock and Clip). The caller then saves both.
//!
//! This split lets `waystep import-wmaker` offer a dry run (show without
//! writing) and lets the compositor run the import automatically on first
//! launch, when no Waystep configuration exists yet (see
//! `crates/waystep/src/main.rs`).
//!
//! The settings are translated into KDL text fragments (`"focus-mode
//! \"sloppy\""`) rather than into typed values: they are passed as is to
//! `ConfigEditor::put_node`, and the final re-parse by `Config::parse`
//! (in `ConfigEditor::save`) validates them.
//!
//! Rust notions met here: `Option` and the `?` operator in a function
//! that returns `Option` (it returns `None`), `let … else`, local
//! closures, `match` patterns on pairs, iterators (`map`, `filter_map`,
//! `collect`), the generic parameter
//! `impl Iterator<Item = &'a Plist>`.

use std::path::{Path, PathBuf};

use crate::{
    edit::quote,
    plist::{self, Plist},
    ConfigEditor, ConfigError, Launcher, Placement, State,
};

/// What the import found, ready to be written.
///
/// The `Option` fields are `None` when the source file said nothing: the
/// existing configuration is then left as it is on that point.
/// `#[derive(Default)]` gives an empty `Import`, filled in as parsing goes
/// on.
#[derive(Debug, Default)]
pub struct Import {
    /// Window placement (`WindowPlacement` from `WindowMaker`).
    pub placement: Option<Placement>,
    /// (combination, KDL action).
    pub binds: Vec<(String, String)>,
    /// Complete `menu` node.
    pub menu: Option<String>,
    /// Workspace names (`Workspaces` from `WMState`).
    pub workspaces: Option<Vec<String>>,
    /// Dock launchers, top to bottom; meant for `state.kdl`.
    pub launchers: Option<Vec<Launcher>>,
    /// Dock-apps of the dock (command and arguments); meant for `state.kdl`.
    pub dockapps: Option<Vec<Vec<String>>>,
    /// Launched at startup (`AutoLaunch = Yes`).
    pub autostart: Vec<Vec<String>>,
    /// Icons kept by the Clip, per workspace.
    pub clip: Option<Vec<Vec<Launcher>>>,
    /// Simple settings (complete root KDL node: `focus-mode "sloppy"`).
    pub settings: Vec<String>,
    /// Per-application attributes (`WMWindowAttributes`).
    pub apps: Vec<crate::AppAttributes>,
    /// Wallpapers per workspace (`Backdrops` domain, written by `wmsetbg`).
    pub backdrops: Vec<crate::Backdrop>,
    /// Files read.
    pub read: Vec<PathBuf>,
    /// What was not carried over, and why.
    pub skipped: Vec<String>,
}

/// GNUstep settings directory: `$GNUSTEP_USER_ROOT/Defaults`, otherwise
/// `~/GNUstep/Defaults`.
///
/// `None` only if `HOME` is not set. `var_os` returns the environment
/// variable without requiring it to be valid UTF-8 (a Unix path may
/// contain any bytes).
pub fn defaults_dir() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("GNUSTEP_USER_ROOT").filter(|r| !r.is_empty()) {
        return Some(PathBuf::from(root).join("Defaults"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("GNUstep/Defaults"))
}

/// Are there Window Maker settings to import in `dir`?
///
/// Used on first launch to decide on an automatic import: it is enough
/// for one of the three files to exist.
pub fn present(dir: &Path) -> bool {
    [
        "WindowMaker",
        "WMRootMenu",
        "WMState",
        "WMWindowAttributes",
        "Backdrops",
    ]
    .iter()
    .any(|f| dir.join(f).is_file())
}

/// Reads and parses the file `name` in `dir`.
///
/// The return type `Result<Option<Plist>, _>` distinguishes three cases:
/// unreadable or missing file (`Ok(None)`, we simply move on to the next
/// one), file present but malformed (`Err`, the import stops because the
/// result would be incomplete without the user knowing), file read
/// (`Ok(Some(…))`, added to the report's list of files read).
fn read(dir: &Path, name: &str, import: &mut Import) -> Result<Option<Plist>, ConfigError> {
    let path = dir.join(name);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let value = plist::parse(&text).map_err(|e| ConfigError::Invalid {
        node: name.to_owned(),
        message: e.to_string(),
    })?;
    import.read.push(path);
    Ok(Some(value))
}

/// Reads Window Maker's settings from `dir`.
///
/// Entry point of the import: each file present is handed to its
/// translation function. `&mut im` lends the `Import` mutably to each
/// function, which adds what it finds; `im` stays owned by this
/// function, which returns it at the end.
pub fn import(dir: &Path) -> Result<Import, ConfigError> {
    let mut im = Import::default();
    if let Some(defaults) = read(dir, "WindowMaker", &mut im)? {
        import_defaults(&defaults, &mut im);
    }
    if let Some(menu) = read(dir, "WMRootMenu", &mut im)? {
        import_menu(&menu, dir, &mut im)?;
    }
    if let Some(state) = read(dir, "WMState", &mut im)? {
        import_state(&state, &mut im);
    }
    if let Some(bd) = read(dir, "Backdrops", &mut im)? {
        import_backdrops(&bd, &mut im);
    }
    // After WMState: workspace names given by name in StartWorkspace are
    // resolved against the imported workspaces.
    if let Some(attrs) = read(dir, "WMWindowAttributes", &mut im)? {
        import_window_attributes(&attrs, &mut im);
    }
    Ok(im)
}

// --- WMWindowAttributes ------------------------------------------------------

/// Translates `WMWindowAttributes`, the file written by Window Maker's
/// "Attributes" inspector: one dictionary per window, keyed by
/// `instance.class`, `class` or `instance`, into `app` blocks.
///
/// Waystep matches an `app` block against the `app_id` or the X11 class
/// or instance, so `instance.class` keeps the class only. The special
/// keys (`*`, `Logo.WMDock`…) describe Window Maker itself and are skipped.
/// Icons are image files (TIFF, XPM) in Window Maker, whereas Waystep
/// takes icon theme names: they are not carried over, which the report
/// says.
fn import_window_attributes(d: &Plist, im: &mut Import) {
    let Plist::Dict(pairs) = d else {
        return;
    };
    let mut icons = 0;
    for (key, value) in pairs {
        if key == "*" || key.starts_with("Logo.") || key.starts_with("WM") {
            continue;
        }
        let id = key.rsplit('.').next().unwrap_or(key).to_owned();
        if id.is_empty() {
            continue;
        }
        let mut a = crate::AppAttributes {
            id,
            no_titlebar: value.bool_of("NoTitlebar"),
            keep_on_top: value.bool_of("KeepOnTop"),
            keep_at_bottom: value.bool_of("KeepOnBottom"),
            omnipresent: value.bool_of("Omnipresent"),
            start_miniaturized: value.bool_of("StartMiniaturized"),
            start_maximized: value.bool_of("StartMaximized"),
            skip_window_list: value.bool_of("SkipWindowList"),
            no_appicon: value.bool_of("NoAppIcon"),
            no_close_button: value.bool_of("NoCloseButton"),
            no_miniaturize_button: value.bool_of("NoMiniaturizeButton"),
            no_titlebar_buttons: value.bool_of("NoTitlebarButtons"),
            no_resizebar: value.bool_of("NoResizebar"),
            start_hidden: value.bool_of("StartHidden"),
            skip_focus: value.bool_of("SkipFocus"),
            full_maximize: value.bool_of("FullMaximize"),
            emulate_app_icon: value.bool_of("EmulateAppIcon"),
            ..Default::default()
        };
        if a.keep_on_top && a.keep_at_bottom {
            a.keep_at_bottom = false;
        }
        // StartWorkspace: a number counted from 1, or a workspace name.
        if let Some(ws) = value.str_of("StartWorkspace") {
            a.workspace = match ws.trim().parse::<usize>() {
                Ok(n) if (1..=64).contains(&n) => Some(n - 1),
                _ => im
                    .workspaces
                    .as_ref()
                    .and_then(|names| names.iter().position(|n| n == ws)),
            };
        }
        if value.get("Icon").is_some() {
            icons += 1;
        }
        if !a.is_empty() {
            im.apps.retain(|b| !b.id.eq_ignore_ascii_case(&a.id));
            im.apps.push(a);
        }
    }
    if icons > 0 {
        im.skipped.push(format!(
            "{icons} application icon(s) (Window Maker image files): choose them with icon in the app blocks"
        ));
    }
}

// --- WindowMaker -------------------------------------------------------------

/// Window Maker shortcuts that have an equivalent.
///
/// Receives the name of a setting (`CloseKey`) and returns Waystep's KDL
/// action (`close`), or `None` if there is no equivalent. Fixed names are
/// listed one by one; numbered shortcuts (`Workspace3Key`,
/// `MoveToWorkspace3Key`) are recognised in the last arm. The whole
/// `match` is wrapped in `Some(…)`; an arm can still return `None`
/// thanks to `?`.
fn bind_action(key: &str) -> Option<String> {
    Some(match key {
        "MiniaturizeKey" => "miniaturize".into(),
        "CloseKey" => "close".into(),
        "MaximizeKey" => "maximize".into(),
        "VMaximizeKey" => "maximize-vertical".into(),
        "HMaximizeKey" => "maximize-horizontal".into(),
        "MoveResizeKey" => "move-resize".into(),
        "NextWorkspaceKey" => "workspace-next".into(),
        "FocusNextKey" => "focus-next".into(),
        "KeepOnTopKey" => "keep-on-top".into(),
        "KeepAtBottomKey" => "keep-at-bottom".into(),
        "OmnipresentKey" => "omnipresent".into(),
        "FocusPrevKey" => "focus-previous".into(),
        "PrevWorkspaceKey" => "workspace-previous".into(),
        "LHMaximizeKey" => "snap \"left\"".into(),
        "RHMaximizeKey" => "snap \"right\"".into(),
        "THMaximizeKey" => "snap \"top\"".into(),
        "BHMaximizeKey" => "snap \"bottom\"".into(),
        "TLCMaximizeKey" => "snap \"top-left\"".into(),
        "TRCMaximizeKey" => "snap \"top-right\"".into(),
        "BLCMaximizeKey" => "snap \"bottom-left\"".into(),
        "BRCMaximizeKey" => "snap \"bottom-right\"".into(),
        // Numbered shortcuts. The closure `n` extracts the number between a
        // prefix and the `Key` suffix, if it lies between 1 and 32 (Waystep's
        // maximum number of workspaces). It captures `k` from the enclosing
        // function. `n("MoveToWorkspace")?`: if this is not a move shortcut
        // either, the whole function returns
        // `None`.
        k => {
            let n = |prefix: &str| {
                k.strip_prefix(prefix)
                    .and_then(|r| r.strip_suffix("Key"))
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|n| (1..=32).contains(n))
            };
            match n("Workspace") {
                Some(n) => format!("workspace {n}"),
                None => format!("move-to-workspace {}", n("MoveToWorkspace")?),
            }
        }
    })
}

/// `Mod1+Control+Right` → `Alt+Ctrl+Right`; `None` if a modifier has no
/// equivalent (Mod2, Mod3, Mod5).
///
/// The result follows Waystep's shortcut syntax (see `parse_combo` in
/// `lib.rs`); the final key is kept as is, since X11 and XKB key names
/// are the same.
pub fn convert_combo(wm: &str) -> Option<String> {
    // `split_last` separates the last element (the key) from the previous
    // ones (the modifiers); `?` returns `None` for an empty string.
    let parts: Vec<&str> = wm.split('+').map(str::trim).collect();
    let (key, mods) = parts.split_last()?;
    if key.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for m in mods {
        out.push(match m.to_ascii_lowercase().as_str() {
            "mod1" | "alt" | "meta" => "Alt",
            "mod4" | "super" | "hyper" => "Super",
            "control" | "ctrl" => "Ctrl",
            "shift" => "Shift",
            _ => return None,
        });
    }
    out.push(key);
    Some(out.join("+"))
}

/// Translates the `WindowMaker` file (dictionary of general settings).
///
/// Three steps: window placement, simple settings (`import_settings`),
/// then all the keyboard shortcuts, recognised by their name ending in
/// `…Key`.
fn import_defaults(d: &Plist, im: &mut Import) {
    // Step 1: placement. Window Maker policies without an equivalent
    // (`random`, `manual`…) are reported and the default placement stays.
    if let Some(p) = d.str_of("WindowPlacement") {
        im.placement = match p.to_ascii_lowercase().as_str() {
            "auto" | "smart" => Some(Placement::Smart),
            "cascade" => Some(Placement::Cascade),
            "center" => Some(Placement::Center),
            other => {
                im.skipped.push(format!(
                    "WindowPlacement = {other}: no equivalent, smart placement kept"
                ));
                None
            }
        };
    }
    // Step 2: simple settings (focus, edges, linked workspaces, hot corners),
    // and the desktop backgrounds set in WPrefs.
    import_settings(d, im);
    import_workspace_back(d, im, &background_path());
    // Step 3: shortcuts. `let Plist::Dict(pairs) = d else { … }` requires
    // the file to be a dictionary; otherwise we stop here.
    // `ModifierKey` has a `…Key` name but designates the modifier for
    // mouse actions, not a shortcut. `None` disables a shortcut.
    // The `match` on the (action, combination) pair explains why a
    // shortcut is left out.
    let Plist::Dict(pairs) = d else {
        return;
    };
    for (key, value) in pairs {
        if !key.ends_with("Key") || key == "ModifierKey" {
            continue;
        }
        let Some(combo) = value.as_str().filter(|v| !v.eq_ignore_ascii_case("none")) else {
            continue;
        };
        match (bind_action(key), convert_combo(combo)) {
            (Some(action), Some(combo)) => im.binds.push((combo, action)),
            (Some(_), None) => im
                .skipped
                .push(format!("{key} = {combo}: modifier without equivalent")),
            (None, _) => im
                .skipped
                .push(format!("{key} = {combo}: action without equivalent")),
        }
    }
}

/// Focus, edges, linked workspaces, hot corners.
///
/// Each recognised setting becomes a complete root KDL node in
/// `im.settings`. Numeric values are brought within the bounds that
/// `Config::parse` accepts (`clamp`), so that the written configuration
/// stays valid.
fn import_settings(d: &Plist, im: &mut Import) {
    if let Some(f) = d.str_of("FocusMode") {
        match f.to_ascii_lowercase().as_str() {
            "manual" | "clicktofocus" => im.settings.push("focus-mode \"click\"".into()),
            "sloppy" | "semiauto" | "auto" => im.settings.push("focus-mode \"sloppy\"".into()),
            other => im
                .skipped
                .push(format!("FocusMode = {other}: unknown value")),
        }
    }
    // Integer of a key (plists only have strings). `parse::<i64>()` states
    // the target type; `.ok()` turns a conversion failure into `None`: an
    // unreadable value is ignored.
    let int = |key: &str| d.str_of(key).and_then(|v| v.trim().parse::<i64>().ok());
    if let Some(ms) = int("RaiseDelay") {
        im.settings
            .push(format!("raise-delay {}", ms.clamp(0, 10_000)));
    }
    if let Some(ms) = int("DoubleClickTime") {
        im.settings
            .push(format!("double-click-delay {}", ms.clamp(100, 2_000)));
    }
    if let Some(px) = int("EdgeResistance") {
        im.settings
            .push(format!("edge-resistance {}", px.clamp(0, 64)));
    }
    // Linked workspaces: pushing a window against the edge switches
    // workspace. Window Maker phrases the setting negatively:
    // `DontLinkWorkspaces = NO` means "linked workspaces", translated into
    // a 300 ms delay.
    if let Some(v) = d.str_of("DontLinkWorkspaces") {
        let linked = matches!(v.to_ascii_lowercase().as_str(), "no" | "n" | "false" | "0");
        im.settings.push(format!(
            "edge-workspace-delay {}",
            if linked { 300 } else { 0 }
        ));
    }
    if d.str_of("HotCorners").is_some() || d.get("HotCornerActions").is_some() {
        im.skipped.push(
            "hot corners: their actions (commands) are not imported, set them in \
             hot-corners"
                .into(),
        );
    }
}

// --- WMRootMenu --------------------------------------------------------------

/// Splits a command the way Window Maker does (quotes, `\`).
///
/// Small state machine: `quote` remembers the open quote (`"` or `'`),
/// and `started` tells that an argument is in progress, which allows
/// keeping an empty argument written `""`. Whitespace outside quotes
/// separates arguments; `\` protects the next character, including inside
/// quotes.
pub fn split_command(cmd: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (_, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    started = true;
                }
            }
            // End of argument. `std::mem::take` moves the string out of
            // `cur`, leaving an empty string behind: no copy, and `cur`
            // stays usable for the next argument.
            (None, c) if c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (_, c) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(cur);
    }
    args
}

/// Command to launch: split into words, or handed to `sh -c` if it uses
/// the shell (pipes, redirections, `||`…).
///
/// Waystep launches its programs directly, without a shell: a command
/// such as `xosview || xload` would not work split into words. As soon as
/// a shell special character appears (or for a `SHEXEC`), the whole
/// command is therefore handed to `sh -c`.
fn command(cmd: &str, shell: bool) -> Vec<String> {
    let needs_shell = shell || cmd.contains(['|', '>', '<', '&', ';', '$', '`', '*', '~']);
    if needs_shell {
        vec!["sh".into(), "-c".into(), cmd.into()]
    } else {
        split_command(cmd)
    }
}

/// A root menu entry in KDL, `None` if it has no equivalent.
///
/// In `WMRootMenu`, an entry is an array `("Title", COMMAND, parameter)`,
/// possibly with `SHORTCUT, "key"` inserted after the title; a submenu is
/// an array `("Title", (entry), (entry)…)`. `depth` sets the indentation
/// of the produced KDL (four spaces per level). The function is recursive
/// for submenus.
fn menu_entry(item: &[Plist], depth: usize, im: &mut Import) -> Option<String> {
    let indent = "    ".repeat(depth);
    let title = item.first()?.as_str()?;
    // Submenu: the second element is a list.
    if item.get(1).and_then(Plist::as_array).is_some() {
        let mut body = String::new();
        for child in &item[1..] {
            if let Some(child) = child.as_array() {
                if let Some(line) = menu_entry(child, depth + 1, im) {
                    body += &line;
                }
            }
        }
        return Some(format!(
            "{indent}submenu {} {{\n{body}{indent}}}\n",
            quote(title)
        ));
    }
    // Plain entry. The entry's own keyboard shortcut is not carried over:
    // `SHORTCUT` and its key are skipped (`get(2..)` gives an empty slice
    // rather than panicking if the entry is truncated).
    let mut rest = &item[1..];
    if rest.first().and_then(Plist::as_str) == Some("SHORTCUT") {
        rest = rest.get(2..).unwrap_or_default();
    }
    let kind = rest.first().and_then(Plist::as_str).unwrap_or_default();
    let param = rest.get(1).and_then(Plist::as_str);
    // Closure that builds the line `item "Title" { action; }`. It
    // deliberately shadows the `item` parameter, no longer needed here.
    let item = |action: String| Some(format!("{indent}item {} {{ {action}; }}\n", quote(title)));
    // Translation according to the Window Maker command. The order of the
    // arms matters: commands containing `%` (input requested from the
    // user, X11 selection) are left out before the general case.
    match (kind, param) {
        ("EXEC" | "SHEXEC", Some(cmd)) if cmd.contains('%') => {
            im.skipped.push(format!(
                "menu \"{title}\": \"{cmd}\" asks for input or the selection (%…)"
            ));
            None
        }
        ("EXEC", Some(cmd)) | ("SHEXEC", Some(cmd)) => {
            let args = command(cmd, kind == "SHEXEC");
            if args.is_empty() {
                return None;
            }
            let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
            item(format!("spawn {}", args.join(" ")))
        }
        ("EXIT" | "SHUTDOWN", _) => item("quit".into()),
        ("WORKSPACE_MENU", _) => Some(format!("{indent}workspaces\n")),
        // Pipe menu: the program prints a property-list menu.
        ("OPEN_PLMENU", Some(cmd)) => {
            let args: Vec<String> = command(cmd, false).iter().map(|a| quote(a)).collect();
            Some(format!(
                "{indent}pipe {} {}\n",
                quote(title),
                args.join(" ")
            ))
        }
        ("WINDOWS_MENU", _) => Some(format!("{indent}windows\n")),
        (other, _) => {
            im.skipped
                .push(format!("menu \"{title}\": {other} without equivalent"));
            None
        }
    }
}

/// Entries of a property-list menu printed by a pipe menu's program
/// (`OPEN_PLMENU`): the same translation as the root menu import, read
/// back as Waystep menu items. Entries without an equivalent are left out.
pub fn plmenu_items(text: &str) -> Result<Vec<crate::MenuItem>, ConfigError> {
    let menu = plist::parse(text).map_err(|e| crate::invalid("plmenu", e.to_string()))?;
    let Plist::Array(items) = menu else {
        return Err(crate::invalid("plmenu", "a menu (array) is expected"));
    };
    let mut im = Import::default();
    let mut body = String::new();
    // The first element is the menu's title, the rest its entries.
    for item in items.iter().skip(1) {
        if let Some(item) = item.as_array() {
            body += &menu_entry(item, 0, &mut im).unwrap_or_default();
        }
    }
    crate::parse_menu_fragment(&body)
}

/// Translates `WMRootMenu` into a complete `menu` node.
///
/// The file contains either the menu itself (an array whose first element
/// is the title), or the path of another menu file. A menu in the legacy
/// format (cpp preprocessor) is not read: this is reported in the report,
/// without an error.
fn import_menu(menu: &Plist, dir: &Path, im: &mut Import) -> Result<(), ConfigError> {
    // Step 1: get the list of entries. `items.clone()` copies the array so
    // that both arms of the `match` give the same type (an owned
    // `Vec`).
    let items = match menu {
        Plist::Array(items) => items.clone(),
        // Path to a menu: property list, or old (cpp) format.
        Plist::String(path) => {
            let path = path.replace("$HOME", &std::env::var("HOME").unwrap_or_default());
            let path = match path.strip_prefix("~/") {
                Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
                None if Path::new(&path).is_relative() => dir.join(&path),
                None => PathBuf::from(&path),
            };
            match std::fs::read_to_string(&path)
                .ok()
                .map(|t| plist::parse(&t))
            {
                Some(Ok(Plist::Array(items))) => {
                    im.read.push(path);
                    items
                }
                _ => {
                    im.skipped.push(format!(
                        "root menu {}: only the property list format is read",
                        path.display()
                    ));
                    return Ok(());
                }
            }
        }
        _ => return Ok(()),
    };
    // Step 2: title, then entries; an entry without an equivalent gives
    // `None`, replaced by an empty string (`unwrap_or_default`).
    let title = items
        .first()
        .and_then(Plist::as_str)
        .unwrap_or("Window Maker");
    let mut body = String::new();
    for item in items.iter().skip(1) {
        if let Some(item) = item.as_array() {
            body += &menu_entry(item, 1, im).unwrap_or_default();
        }
    }
    im.menu = Some(format!("menu {} {{\n{body}}}", quote(title)));
    Ok(())
}

// --- WMState -----------------------------------------------------------------

/// `xterm.XTerm` → (`xterm`, `XTerm`).
///
/// Window Maker identifies an application by "instance.class" (the two
/// parts of the X11 `WM_CLASS` property). Without a dot, the class is
/// empty.
fn split_name(name: &str) -> (&str, &str) {
    name.split_once('.').unwrap_or((name, ""))
}

/// A Window Maker dock-app (wmclock, wmcpuload…) rather than an application?
///
/// Heuristic: class `DockApp`, or instance and class both starting with
/// "wm". A dock-app takes a dock tile in which it draws by itself;
/// Waystep launches it at startup instead of making it a launcher.
fn is_dockapp(name: &str) -> bool {
    let (instance, class) = split_name(name);
    class == "DockApp"
        || (instance.starts_with("wm") && class.to_ascii_lowercase().starts_with("wm"))
}

/// Translates the desktop backgrounds of the preferences: `WorkspaceBack`
/// (every workspace) and `WorkspaceSpecificBack` (one texture per
/// workspace, in workspace order; an empty one keeps the common
/// background).
///
/// A Waystep wallpaper is an image: the image textures (`tpixmap`,
/// `spixmap`, `cpixmap`, `mpixmap`, `fpixmap`) become `backdrop` nodes,
/// with their file found where Window Maker looks for it (`search`).
/// Colors and gradients have no `backdrop` equivalent: they are reported
/// (a Window Maker theme, `wm-theme`, draws them). The `Backdrops` domain
/// is read afterwards and wins for the workspaces it sets, as `wmsetbg`'s
/// choice does in Window Maker.
fn import_workspace_back(d: &Plist, im: &mut Import, search: &[PathBuf]) {
    let mut one = |texture: &Plist, workspace: Option<usize>, key: &str| {
        let Some(args) = texture.as_array().filter(|a| !a.is_empty()) else {
            return;
        };
        let kind = args[0].as_str().unwrap_or_default().to_ascii_lowercase();
        let image = matches!(
            kind.as_str(),
            "tpixmap" | "spixmap" | "cpixmap" | "mpixmap" | "fpixmap"
        );
        let file = args
            .get(1)
            .and_then(Plist::as_str)
            .map(str::trim)
            .unwrap_or_default();
        match (image, find_background(file, search)) {
            (true, Some(path)) => im.backdrops.push(crate::Backdrop {
                workspace,
                path: path.to_string_lossy().into_owned(),
            }),
            (true, None) => im
                .skipped
                .push(format!("{key} = {kind} {file}: image not found")),
            (false, _) => im.skipped.push(format!(
                "{key} = {kind}: only images become wallpapers (a Window Maker theme draws colors and gradients)"
            )),
        }
    };
    if let Some(t) = d.get("WorkspaceBack") {
        one(t, None, "WorkspaceBack");
    }
    if let Some(list) = d.get("WorkspaceSpecificBack").and_then(Plist::as_array) {
        for (i, t) in list.iter().enumerate() {
            one(t, Some(i), &format!("WorkspaceSpecificBack[{}]", i + 1));
        }
    }
}

/// Window Maker's background directories: the user's, then the system's.
fn background_path() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join("GNUstep/Library/WindowMaker/Backgrounds"));
        dirs.push(home.join("GNUstep/Library/WindowMaker/Pixmaps"));
    }
    for system in [
        "/usr/share/WindowMaker/Backgrounds",
        "/usr/share/WindowMaker/Pixmaps",
        "/usr/local/share/WindowMaker/Backgrounds",
        "/usr/local/share/WindowMaker/Pixmaps",
    ] {
        dirs.push(system.into());
    }
    dirs
}

/// The file of a background image: an absolute or `~/` path as is when it
/// exists, a bare name looked up in `search`. `None` if nothing is found.
fn find_background(file: &str, search: &[PathBuf]) -> Option<PathBuf> {
    if file.is_empty() {
        return None;
    }
    let expanded = match (file.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(file),
    };
    if expanded.is_absolute() {
        return expanded.is_file().then_some(expanded);
    }
    search
        .iter()
        .map(|d| d.join(&expanded))
        .find(|p| p.is_file())
}

/// Translates the `Backdrops` domain (the file `wmsetbg` maintains): a
/// `Pixmap` per workspace, in the order of the `Workspaces` array. The
/// workspace is identified by its position (Window Maker itself
/// identifies its workspaces by position), index 0 first; an entry
/// without a `Pixmap` is skipped.
fn import_backdrops(d: &Plist, im: &mut Import) {
    if let Some(ws) = d.get("Workspaces").and_then(Plist::as_array) {
        for (i, w) in ws.iter().enumerate() {
            if let Some(p) = w
                .get("Backdrop")
                .and_then(|b| b.str_of("Pixmap"))
                .map(str::trim)
                .filter(|p| !p.is_empty())
            {
                // `i` counts from 0, as `Backdrop.workspace`.
                im.backdrops.push(crate::Backdrop {
                    workspace: Some(i),
                    path: p.to_owned(),
                });
            }
        }
    }
}

/// Translates `WMState`: dock contents, then workspaces and Clip.
///
/// In `WMState`, each dock icon has a `Position` "column,row" and the
/// list is not necessarily sorted. We therefore sort by row to get the
/// top-to-bottom order back; an icon without a readable position goes
/// last (`i32::MAX`). The sort (`sort_by_key`) is stable: for equal rows,
/// the file order is preserved.
fn import_state(state: &Plist, im: &mut Import) {
    if let Some(apps) = state
        .get("Dock")
        .and_then(|d| d.get("Applications"))
        .and_then(Plist::as_array)
    {
        let mut placed: Vec<(i32, &Plist)> = apps
            .iter()
            .map(|a| {
                let row = a
                    .str_of("Position")
                    .and_then(|p| p.split(',').nth(1))
                    .and_then(|y| y.trim().parse().ok())
                    .unwrap_or(i32::MAX);
                (row, a)
            })
            .collect();
        placed.sort_by_key(|(row, _)| *row);
        let (launchers, dockapps) = parse_apps(placed.into_iter().map(|(_, a)| a), im);
        im.launchers = Some(launchers);
        im.dockapps = Some(dockapps);
    }
    import_workspaces(state, im);
}

/// Launchers and dock-apps of an `Applications` list (dock, Clip).
///
/// Generic over the source: `impl Iterator<Item = &'a Plist>` accepts any
/// iterator of `Plist` borrows (the dock's sorted list as well as a Clip's
/// raw list) without imposing a collection type. `'a` ties the lifetime
/// of those borrows to their source. The result is a pair (launchers,
/// dock-apps). Side effect: applications marked `AutoLaunch` are added to
/// `im.autostart`.
fn parse_apps<'a>(
    apps: impl Iterator<Item = &'a Plist>,
    im: &mut Import,
) -> (Vec<Launcher>, Vec<Vec<String>>) {
    let (mut launchers, mut dockapps) = (Vec::new(), Vec::new());
    for app in apps {
        let name = app.str_of("Name").unwrap_or_default();
        let Some(cmd) = app.str_of("Command").map(str::trim) else {
            continue;
        };
        // Dock logo (WPrefs) and entries without a command.
        if cmd.is_empty() || cmd == "-" || cmd.starts_with('#') || name.starts_with("Logo.") {
            continue;
        }
        let args = command(cmd, false);
        if args.is_empty() {
            continue;
        }
        if is_dockapp(name) {
            dockapps.push(args);
            continue;
        }
        if app.bool_of("AutoLaunch") {
            im.autostart.push(args.clone());
        }
        // Window identifier: preferably the X11 class, otherwise the
        // instance, otherwise nothing (Waystep will use the program name).
        let (instance, class) = split_name(name);
        launchers.push(Launcher {
            command: args,
            icon: None,
            app_id: [class, instance]
                .into_iter()
                .find(|s| !s.is_empty())
                .map(str::to_owned),
            drawer: None,
        });
    }
    (launchers, dockapps)
}

/// Workspace names and the Clip contents of each one (`Workspaces` from
/// `WMState`).
///
/// The Clip is Window Maker's paper-clip icon that keeps appicons specific
/// to each workspace. One list per workspace is kept, even empty, to
/// preserve the index ↔ workspace mapping; nothing is kept if all the
/// Clips are empty.
fn import_workspaces(state: &Plist, im: &mut Import) {
    if let Some(ws) = state.get("Workspaces").and_then(Plist::as_array) {
        let names: Vec<String> = ws
            .iter()
            .filter_map(|w| w.str_of("Name").map(str::to_owned))
            .collect();
        if !names.is_empty() {
            im.workspaces = Some(names);
        }
        let clip: Vec<Vec<Launcher>> = ws
            .iter()
            .map(|w| {
                let apps = w
                    .get("Clip")
                    .and_then(|c| c.get("Applications"))
                    .and_then(Plist::as_array)
                    .unwrap_or_default();
                // No dock-apps in Waystep's Clip.
                parse_apps(apps.iter(), im).0
            })
            .collect();
        if clip.iter().any(|c| !c.is_empty()) {
            im.clip = Some(clip);
        }
    }
}

impl Import {
    /// Nothing to write?
    ///
    /// `dockapps` and `autostart` are not tested: they are only filled in
    /// together with `launchers` or `clip`.
    pub fn is_empty(&self) -> bool {
        self.placement.is_none()
            && self.binds.is_empty()
            && self.menu.is_none()
            && self.workspaces.is_none()
            && self.launchers.is_none()
            && self.clip.is_none()
            && self.settings.is_empty()
            && self.apps.is_empty()
            && self.backdrops.is_empty()
    }

    /// Writes the import into the configuration (`editor`) and the state
    /// (`state`).
    ///
    /// Everything happens in memory: the caller then decides to save
    /// (`editor.save()`, `state.save(…)`) or only to display the result.
    /// Each setting replaces its equivalent in the configuration; what
    /// Window Maker did not provide stays intact. The dock and the Clip go
    /// into the state, which takes precedence over the configuration for
    /// those two items. Programs launched at startup are identified by
    /// their program (`cmd[0]`): running the import again replaces the
    /// matching `autostart` node instead of adding a second one.
    pub fn apply(&self, editor: &mut ConfigEditor, state: &mut State) -> Result<(), ConfigError> {
        if let Some(p) = self.placement {
            editor.set_placement(p)?;
        }
        for (combo, action) in &self.binds {
            editor.set_bind(combo, action)?;
        }
        for s in &self.settings {
            editor.put_node(None, s)?;
        }
        for a in &self.apps {
            editor.set_app(a)?;
        }
        if let Some(c) = &self.clip {
            state.clip = c.clone();
        }
        if let Some(menu) = &self.menu {
            editor.put_node(None, menu)?;
        }
        if let Some(names) = &self.workspaces {
            editor.set_workspaces(names)?;
        }
        for b in &self.backdrops {
            editor.set_backdrop(b.workspace, Some(&b.path))?;
        }
        for cmd in &self.autostart {
            let args: Vec<String> = cmd.iter().map(|a| quote(a)).collect();
            editor.put_node(Some(&cmd[0]), &format!("autostart {}", args.join(" ")))?;
        }
        if let Some(l) = &self.launchers {
            state.dock = Some(l.clone());
        }
        if let Some(d) = &self.dockapps {
            state.dockapps = Some(d.clone());
        }
        Ok(())
    }

    /// Readable report.
    ///
    /// Shown by `waystep import-wmaker`: files read, what was carried
    /// over, then what was not and why ("not imported" line).
    pub fn report(&self) -> String {
        let mut r = String::new();
        for p in &self.read {
            r += &format!("read: {}\n", p.display());
        }
        if self.placement.is_some() {
            r += "window placement imported\n";
        }
        if !self.binds.is_empty() {
            r += &format!("{} shortcut(s) imported\n", self.binds.len());
        }
        for s in &self.settings {
            r += &format!("setting: {s}\n");
        }
        if let Some(c) = &self.clip {
            r += &format!(
                "Clip: {} icon(s) kept\n",
                c.iter().map(Vec::len).sum::<usize>()
            );
        }
        if !self.apps.is_empty() {
            r += &format!(
                "attributes of {} application(s) imported\n",
                self.apps.len()
            );
        }
        if !self.backdrops.is_empty() {
            r += &format!("{} backdrop(s) imported\n", self.backdrops.len());
        }
        if self.menu.is_some() {
            r += "root menu imported\n";
        }
        if let Some(w) = &self.workspaces {
            r += &format!("{} workspace(s): {}\n", w.len(), w.join(", "));
        }
        if let Some(l) = &self.launchers {
            r += &format!("dock: {} launcher(s)", l.len());
            if let Some(d) = &self.dockapps {
                r += &format!(", {} dock-app(s)", d.len());
            }
            r += "\n";
        }
        if !self.autostart.is_empty() {
            r += &format!("{} program(s) launched at startup\n", self.autostart.len());
        }
        r += "themes (.themed, styles): not supported by the import yet\n";
        for s in &self.skipped {
            r += &format!("not imported: {s}\n");
        }
        r
    }
}

// Import tests: elementary conversions, then a complete import of a fake
// GNUstep directory, applied to a configuration and parsed back.
#[cfg(test)]
mod tests {
    use super::*;

    /// OPEN_PLMENU entries become pipe menus; a plmenu printed by such a
    /// program reads back as menu items.
    #[test]
    fn plmenu_pipes() {
        let mut im = Import::default();
        let line = menu_entry(
            &[
                Plist::String("Recent".into()),
                Plist::String("OPEN_PLMENU".into()),
                Plist::String("recent-files --plmenu".into()),
            ],
            1,
            &mut im,
        )
        .unwrap();
        assert_eq!(line, "    pipe Recent recent-files --plmenu\n");
        let items =
            plmenu_items(r#"("Recent", ("Notes", EXEC, "foot"), ("Gone", INFO_PANEL))"#).unwrap();
        assert_eq!(items.len(), 1);
    }

    /// Creates a temporary directory containing the given files (name,
    /// contents). The name includes the process ID so as not to collide
    /// with another run of the tests.
    fn dir_with(files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "waystep-wmaker-{}-{}",
            std::process::id(),
            files.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    /// `WorkspaceBack` and `WorkspaceSpecificBack`: images become
    /// wallpapers (found in the search path, or by absolute path), colors
    /// and gradients and missing images are reported.
    #[test]
    fn workspace_backgrounds() {
        let dir = std::env::temp_dir().join(format!("waystep-wmaker-back-{}", std::process::id()));
        let backgrounds = dir.join("Backgrounds");
        std::fs::create_dir_all(&backgrounds).unwrap();
        std::fs::write(backgrounds.join("sky.png"), b"png").unwrap();
        std::fs::write(dir.join("abs.jpg"), b"jpg").unwrap();
        let d = plist::parse(&format!(
            r##"{{
                WorkspaceBack = (spixmap, "sky.png", black);
                WorkspaceSpecificBack = (
                    (),
                    (tpixmap, "{}", "#000000"),
                    (solid, "#203040"),
                    (cpixmap, "missing.png", black)
                );
            }}"##,
            dir.join("abs.jpg").display()
        ))
        .unwrap();
        let mut im = Import::default();
        import_workspace_back(&d, &mut im, &[dir.join("Pixmaps"), backgrounds.clone()]);
        let got: Vec<(Option<usize>, String)> = im
            .backdrops
            .iter()
            .map(|b| (b.workspace, b.path.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (None, backgrounds.join("sky.png").display().to_string()),
                (Some(1), dir.join("abs.jpg").display().to_string()),
            ]
        );
        assert_eq!(im.skipped.len(), 2, "{:?}", im.skipped);
        assert!(im.skipped[0].starts_with("WorkspaceSpecificBack[3] = solid"));
        assert!(im.skipped[1].contains("missing.png: image not found"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Conversion of combinations (modifier without an equivalent
    /// rejected), splitting of a command with single and double quotes,
    /// going through `sh -c` for `||`, numbered shortcuts recognised beyond 9.
    #[test]
    fn combos_and_commands() {
        assert_eq!(
            convert_combo("Mod1+Control+Right").as_deref(),
            Some("Alt+Ctrl+Right")
        );
        assert_eq!(
            convert_combo("Mod4+Return").as_deref(),
            Some("Super+Return")
        );
        assert_eq!(convert_combo("F12").as_deref(), Some("F12"));
        assert_eq!(convert_combo("Mod5+a"), None);
        assert_eq!(
            split_command(r###"xterm -T "Mon terminal" -e 'top -d 1'"###),
            ["xterm", "-T", "Mon terminal", "-e", "top -d 1"]
        );
        assert_eq!(command("xosview || xload", false)[0], "sh");
        assert_eq!(
            bind_action("Workspace10Key").as_deref(),
            Some("workspace 10")
        );
        assert_eq!(
            bind_action("MoveToWorkspace3Key").as_deref(),
            Some("move-to-workspace 3")
        );
        assert_eq!(bind_action("RootMenuKey"), None);
    }

    /// End-to-end import. The directory contains the three files, with
    /// cases to leave out (`None` shortcut, action without an equivalent,
    /// `%a` input, `INFO_PANEL`), an unsorted dock with a logo, a dock-app
    /// and `AutoLaunch`, and a Clip on the second workspace only. We check
    /// the resulting `Import`, then the configuration and the state after
    /// `apply`, and finally that `save` accepts the result.
    #[test]
    fn full_import() {
        let dir = dir_with(&[
            (
                "WindowMaker",
                r###"{ WindowPlacement = cascade; ModifierKey = Mod1; FocusMode = Sloppy;
                     RaiseDelay = 200; EdgeResistance = 30; DontLinkWorkspaces = NO;
                     NextWorkspaceKey = "Mod1+Control+Right"; Workspace1Key = "Mod1+1";
                     RootMenuKey = F12; CloseKey = None; }"###,
            ),
            (
                "WMRootMenu",
                r###"("Applications",
                     ("Terminal X", EXEC, "xterm -sb"),
                     ("Démarrer...", SHEXEC, "%a(Démarrer)"),
                     ("Charge", SHORTCUT, "Mod1+L", SHEXEC, "xosview || xload"),
                     ("Bureau", WORKSPACE_MENU),
                     ("Infos", ("Panneau", INFO_PANEL), ("Top", EXEC, "xterm -e top")),
                     ("Quitter", EXIT))"###,
            ),
            (
                "WMState",
                r###"{ Dock = { Applications = (
                      { Command = "#wprefs#"; Name = Logo.WMDock; Position = "0,0"; },
                      { Command = "firefox"; Name = Navigator.firefox; Position = "0,2"; AutoLaunch = Yes; },
                      { Command = xterm; Name = xterm.XTerm; Position = "0,1"; },
                      { Command = "wmcpuload -bl"; Name = wmcpuload.DockApp; Position = "0,3"; }
                    ); };
                    Workspaces = ( { Name = "Main"; }, { Name = Web; Clip = { Applications = ( { Command = x; } ); }; } ); }"###,
            ),
            (
                "WMWindowAttributes",
                r###"{ "*" = { Icon = defaultAppIcon.tiff; };
                     Logo.WMDock = { Icon = GNUstepGlow.tiff; };
                     xterm.XTerm = { NoTitlebar = Yes; KeepOnTop = YES; StartWorkspace = 2; Icon = xterm.xpm; };
                     Navigator.firefox = { StartWorkspace = Web; SkipWindowList = Yes; };
                     gimp = { Omnipresent = No; }; }"###,
            ),
        ]);
        let im = import(&dir).unwrap();
        assert_eq!(im.placement, Some(Placement::Cascade));
        assert!(im
            .binds
            .contains(&("Alt+Ctrl+Right".into(), "workspace-next".into())));
        assert!(im.binds.contains(&("Alt+1".into(), "workspace 1".into())));
        assert_eq!(im.binds.len(), 2);
        let launchers = im.launchers.clone().unwrap();
        assert_eq!(launchers[0].command, ["xterm"]);
        assert_eq!(launchers[0].app_id.as_deref(), Some("XTerm"));
        assert_eq!(launchers[1].command, ["firefox"]);
        assert_eq!(
            im.dockapps.clone().unwrap(),
            [vec!["wmcpuload".to_owned(), "-bl".into()]]
        );
        assert_eq!(im.autostart, [vec!["firefox".to_owned()]]);
        assert_eq!(im.workspaces.clone().unwrap(), ["Main", "Web"]);
        assert!(im.skipped.iter().any(|s| s.contains("INFO_PANEL")));
        assert!(im.skipped.iter().any(|s| s.contains("%")));
        let clip = im.clip.clone().unwrap();
        assert!(clip[0].is_empty());
        assert_eq!(clip[1][0].command, ["x"]);

        // Writes into an existing configuration: the result parses back.
        let mut editor = ConfigEditor::open(&dir.join("waystep.kdl")).unwrap();
        let mut state = State::default();
        im.apply(&mut editor, &mut state).unwrap();
        let config = editor.config().unwrap();
        assert_eq!(config.placement, Placement::Cascade);
        assert_eq!(config.focus_mode, crate::FocusMode::Sloppy);
        assert_eq!(config.raise_delay, 200);
        assert_eq!(config.edge_resistance, 30);
        assert_eq!(config.edge_workspace_delay, 300);
        assert_eq!(state.clip[1].len(), 1);
        let xterm = config.app_attributes(["xterm"]).unwrap();
        assert!(xterm.no_titlebar && xterm.keep_on_top);
        assert_eq!(xterm.workspace, Some(1));
        let ff = config.app_attributes(["firefox"]).unwrap();
        assert!(ff.skip_window_list);
        assert_eq!(ff.workspace, Some(1));
        // Nothing set for gimp: no block.
        assert!(config.app_attributes(["gimp"]).is_none());
        assert!(im.skipped.iter().any(|s| s.contains("icon")));
        assert_eq!(config.menu.title, "Applications");
        assert_eq!(config.workspaces.len(), 2);
        assert_eq!(config.autostart, [vec!["firefox".to_owned()]]);
        let text = editor.text();
        assert!(text.contains(r#"spawn sh -c "xosview || xload""#), "{text}");
        assert!(text.contains("item Quitter { quit; }"), "{text}");
        assert_eq!(state.dock.unwrap().len(), 2);
        editor.save().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
