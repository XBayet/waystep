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
/// - an argument containing whitespace or a quote cannot be written in
///   the word-separated form: the whole command goes through `sh -c "…"`,
///   with the inner quotes protected;
/// - otherwise the arguments are joined with spaces, which the import
///   splits back into the same words.
fn command_string(args: &[String]) -> String {
    if let [prog, flag, inner] = args {
        if prog == "sh" && flag == "-c" {
            return inner.clone();
        }
    }
    if args.iter().any(|a| {
        a.chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\'')
    }) {
        let cmd = args.join(" ");
        return format!(
            "sh -c \"{}\"",
            cmd.replace('\\', "\\\\").replace('"', "\\\"")
        );
    }
    args.join(" ")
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
        std::fs::write(&path, text).map_err(|source| ConfigError::Io {
            path: path.clone(),
            source,
        })?;
        files.push(path);
    }
    Ok(files)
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
