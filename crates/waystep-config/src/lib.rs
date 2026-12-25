// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep's KDL configuration.
//!
//! The file is read from `$XDG_CONFIG_HOME/waystep/waystep.kdl`
//! (`~/.config/waystep/waystep.kdl` as a fallback). When it does not
//! exist, the embedded configuration [`DEFAULT_CONFIG`] applies.
//!
//! Role in the whole: this library (crate `waystep-config`) is shared by
//! the compositor (`crates/waystep`) and the preferences tool
//! (`crates/waystep-prefs`). It depends neither on Wayland nor on
//! rendering: it turns a text file into a typed [`Config`] structure, and
//! back again (module [`edit`]).
//!
//! Layout:
//! - this file (`lib.rs`): the configuration types and how they are read
//!   from KDL (`Config::parse` and the `parse_…` functions);
//! - [`edit`]: editing the file while keeping its comments;
//! - [`state`]: `state.kdl`, what Waystep remembers between two sessions
//!   (dock, Clip, current workspace);
//! - [`plist`] and [`wmaker`]: importing Window Maker's settings.
//!
//! KDL is a configuration language made of nodes: a name, arguments
//! (`terminal "foot" "-e"`), properties (`icon="firefox"`) and an optional
//! block of children between braces. The `kdl` library does the syntax
//! analysis; this file checks the meaning (known node names, value types
//! and bounds) and produces error messages (in French, the base language)
//! that name the offending node.
//!
//! Rust notions met here:
//! - modules: `pub mod edit;` includes the file `edit.rs` as a public
//!   submodule; `pub use` re-exports an item so that it can be written
//!   `waystep_config::State` instead of
//!   `waystep_config::state::State`;
//! - `struct` and `enum`, `#[derive(…)]`, standard traits (`Default`,
//!   `FromStr`) implemented by hand when the automatic behaviour does not
//!   fit;
//! - `Result` and the `?` operator everywhere in the parsing: the first
//!   error encountered is propagated up to the caller;
//! - `match` with slice patterns (`[entry]`), guards (`if …`) and
//!   `let … else`;
//! - unit tests in a `#[cfg(test)]` module at the end of the file.

use std::path::{Path, PathBuf};

pub mod dockapps;
pub mod edit;
pub mod plist;
pub mod session;
pub mod state;
pub mod wmaker;
pub mod wmexport;
pub use edit::ConfigEditor;
pub use state::State;

use kdl::{KdlDocument, KdlNode, KdlValue};

/// Embedded configuration, used when no file exists.
///
/// `include_str!` is a macro evaluated at compile time: the contents of
/// `default.kdl` are copied into the program as a `&'static str` string
/// (valid for the whole run). No file is therefore needed at
/// run time.
pub const DEFAULT_CONFIG: &str = include_str!("default.kdl");

/// Waystep's complete configuration.
///
/// A value of this type is produced by [`Config::parse`] and read by the
/// whole compositor (shortcuts, dock, outputs, theme…). Each field
/// matches a root node of the file; the default values of fields missing
/// from the file are set in `Config::parse`.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Terminal command (program, then arguments); empty: the first
    /// installed terminal ([`Config::terminal_command`]).
    pub terminal: Vec<String>,
    /// Opening the terminal at startup when no saved session is restored
    /// (`startup-terminal #false`: start on an empty desktop, as Window
    /// Maker does).
    pub startup_terminal: bool,
    /// Commands launched at startup.
    pub autostart: Vec<Vec<String>>,
    /// Keyboard shortcuts.
    pub binds: Vec<Bind>,
    /// Dock launchers, top to bottom (after the header tile).
    pub dock: Vec<Launcher>,
    /// Dock-apps launched at startup; each one takes a tile below the launchers.
    pub dockapps: Vec<Vec<String>>,
    /// Per-output (per-screen) settings.
    pub outputs: Vec<OutputConfig>,
    /// Keyboard layout and key repeat.
    pub keyboard: Keyboard,
    /// Icon theme to try first (otherwise Adwaita, breeze, hicolor).
    pub icon_theme: Option<String>,
    /// Built-in appearance theme: `next` (default) or `brushed-metal`.
    pub theme: String,
    /// Window Maker theme to load over the built-in one: a `Name.themed`
    /// directory (containing a `style` file and its images) or a `.style`
    /// file. Keys the style sets override the built-in colors; the rest is
    /// unchanged. See `waystep_render::wmtheme`.
    pub wm_theme: Option<String>,
    /// Placement of new windows.
    pub placement: Placement,
    /// Root menu (right click on the desktop).
    pub menu: Menu,
    /// Names of the virtual workspaces (at least one).
    pub workspaces: Vec<String>,
    /// Start XWayland for X11 applications and wm* dock-apps.
    pub xwayland: bool,
    /// Snap windows to the screen edges while moving them.
    pub edge_snapping: bool,
    /// Focus on click, or on hover (Window Maker's "sloppy").
    pub focus_mode: FocusMode,
    /// Focus on hover: delay (ms) before raising the window;
    /// 0 = it stays where it is.
    pub raise_delay: u32,
    /// Longest interval (ms) between the two clicks of a double click
    /// (title bars, dock, Clip, appicons): Window Maker's DoubleClickTime.
    pub double_click_delay: u32,
    /// Animation when switching workspaces.
    pub workspace_animation: WorkspaceAnimation,
    /// Distance (pt) at which a moved window sticks to the edges of the
    /// usable area and of other windows; 0 = never.
    pub edge_resistance: u32,
    /// Pushing a window (or the pointer) against the left or right edge
    /// switches workspace after this delay (ms); 0 = never.
    pub edge_workspace_delay: u32,
    /// Hot corners: action when the pointer stays in a corner.
    pub hot_corners: HotCorners,
    /// Help balloons (truncated titles, dock tiles, appicons).
    pub balloons: bool,
    /// Invisible strips along the left and right sides of decorated
    /// windows resize them in width (Window Maker only resizes through the
    /// bottom bar; `side-resize #false` restores that).
    pub side_resize: bool,
    /// The Clip attracts the appicons of applications launched on its workspace.
    pub clip_attract: bool,
    /// Application icons in front of the menu entries that start or show
    /// an application (Applications, Windows, launch entries); `#false`
    /// keeps Window Maker's text-only menus.
    pub menu_icons: bool,
    /// Saving the session by leaving (bind or `quit`), the equivalent of
    /// Window Maker's "Save session on exit": write `session.kdl` before
    /// stopping. The menu keeps asking (its `Exit` submenu offers the
    /// two choices explicitly).
    pub save_session_on_exit: bool,
    /// Desktop wallpapers ([`Backdrop`]), in file order.
    pub backdrops: Vec<Backdrop>,
    /// What shows behind a workspace without a wallpaper image.
    pub background: Background,
    /// Per-application attributes (Window Maker's "Attributes" inspector),
    /// in file order.
    pub apps: Vec<AppAttributes>,
    /// Language of Waystep's user interface.
    pub language: Language,
    /// Locale passed to the programs launched by Waystep.
    pub locale: Locale,
}

/// What shows behind a workspace without a wallpaper image
/// (`background`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Background {
    /// A gradient in the colors of the distribution (the default): the
    /// theme's distribution, or with a theme tied to none (NeXT, brushed
    /// metal), the installed one.
    #[default]
    Gradient,
    /// The plain background color.
    Plain,
}

/// Animation when switching workspaces (`workspace-animation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspaceAnimation {
    /// The new workspace shows at once (the default, like Window Maker).
    #[default]
    None,
    /// The windows of the new workspace slide in from the side of the
    /// switch (from the right when going to the next workspace).
    Slide,
}

/// Desktop wallpaper of a workspace (Window Maker's per-workspace
/// backdrops, the domain of `wmsetbg`).
///
/// The path points to an image file (PNG, XPM, SVG, JPEG or TIFF—however
/// the `image` crate is configured); it is scaled to *cover* the output,
/// like `wmsetbg -c` (centered, cropped). A wall without its own entry
/// uses the `backdrop` node without a number; without any, the plain
/// background colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    /// Workspace concerned (from 0; written from 1). `None`: all the
    /// workspaces that have no entry of their own.
    pub workspace: Option<usize>,
    /// Image file path.
    pub path: String,
}

impl Config {
    /// Wallpaper configured for workspace `ws`, if any: the per-workspace
    /// entry first (the last one written wins), then the one without a
    /// workspace number.
    pub fn backdrop_of(&self, ws: usize) -> Option<&str> {
        self.backdrops
            .iter()
            .rev()
            .find(|b| b.workspace == Some(ws))
            .or_else(|| self.backdrops.iter().rev().find(|b| b.workspace.is_none()))
            .map(|b| b.path.as_str())
    }
}

/// Attributes of one application, applied to each of its windows when it
/// appears — the equivalent of Window Maker's "Attributes" inspector.
///
/// `id` is compared, ignoring case, with the window's identifier: the
/// `app_id` of a Wayland window, the class (or instance) of an X11 window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppAttributes {
    pub id: String,
    /// Neither titlebar nor resizebar drawn by Waystep.
    pub no_titlebar: bool,
    pub keep_on_top: bool,
    pub keep_at_bottom: bool,
    /// Shown on every workspace.
    pub omnipresent: bool,
    /// Workspace where the windows open (from 0; written from 1).
    pub workspace: Option<usize>,
    pub start_miniaturized: bool,
    pub start_maximized: bool,
    /// Left out of the window list menu and of the Alt-Tab switcher.
    pub skip_window_list: bool,
    /// No application appicon at the bottom of the screen.
    pub no_appicon: bool,
    /// The close (X) button is not drawn (Window Maker's `NoCloseButton`).
    pub no_close_button: bool,
    /// The miniaturize button is not drawn (`NoMiniaturizeButton`).
    pub no_miniaturize_button: bool,
    /// Both titlebar buttons are not drawn (`NoTitlebarButtons`); implies
    /// the two flags above.
    pub no_titlebar_buttons: bool,
    /// The resizebar is not drawn (`NoResizebar`); the titlebar stays.
    pub no_resizebar: bool,
    /// Opens miniaturized, like `start_miniaturized` (Window Maker's
    /// `StartHidden`); kept apart so the name matches Window Maker's
    /// attribute files on import and export.
    pub start_hidden: bool,
    /// Left out of the Alt-Tab switcher, but kept in the window list
    /// (`SkipFocus`).
    pub skip_focus: bool,
    /// Maximized windows cover the whole output, ignoring the dock and
    /// the layer-shell bars (`FullMaximize`).
    pub full_maximize: bool,
    /// `EmulateAppIcon`. In Window Maker, it gives an appicon to an
    /// application that does not provide one; Waystep already gives one to
    /// every application, so the flag means here: when nothing else gives
    /// an icon (no `icon` attribute, nothing in the icon theme), build it
    /// from the window itself — for an X11 window, its `_NET_WM_ICON`
    /// property.
    pub emulate_app_icon: bool,
    /// Icon name used for the appicons of this application.
    pub icon: Option<String>,
}

impl AppAttributes {
    /// Nothing set: the block can be removed.
    pub fn is_empty(&self) -> bool {
        *self
            == AppAttributes {
                id: self.id.clone(),
                ..Default::default()
            }
    }

    /// KDL block, as written in `waystep.kdl`.
    pub fn to_kdl(&self) -> String {
        let mut lines = Vec::new();
        for (on, name) in [
            (self.no_titlebar, "no-titlebar"),
            (self.keep_on_top, "keep-on-top"),
            (self.keep_at_bottom, "keep-at-bottom"),
            (self.omnipresent, "omnipresent"),
            (self.start_miniaturized, "start-miniaturized"),
            (self.start_maximized, "start-maximized"),
            (self.skip_window_list, "skip-window-list"),
            (self.no_appicon, "no-appicon"),
            (self.no_close_button, "no-close-button"),
            (self.no_miniaturize_button, "no-miniaturize-button"),
            (self.no_titlebar_buttons, "no-titlebar-buttons"),
            (self.no_resizebar, "no-resizebar"),
            (self.start_hidden, "start-hidden"),
            (self.skip_focus, "skip-focus"),
            (self.full_maximize, "full-maximize"),
            (self.emulate_app_icon, "emulate-app-icon"),
        ] {
            if on {
                lines.push(name.to_owned());
            }
        }
        if let Some(w) = self.workspace {
            lines.push(format!("workspace {}", w + 1));
        }
        if let Some(i) = &self.icon {
            lines.push(format!("icon {}", edit::quote(i)));
        }
        let mut text = format!("app {} {{\n", edit::quote(&self.id));
        for l in lines {
            text += &format!("    {l}\n");
        }
        text + "}"
    }
}

/// Terminals tried when the configuration names none (or names one that
/// is not installed), in order, with the option that makes each run a
/// command (`terminal-app -e htop`): none for foot and kitty, which take
/// the command after their own options.
pub const TERMINALS: &[(&str, &[&str])] = &[
    ("foot", &[]),
    ("konsole", &["-e"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("gnome-terminal", &["--"]),
    ("xfce4-terminal", &["-x"]),
    ("terminology", &["-e"]),
    ("xterm", &["-e"]),
];

/// Whether `program` can be run: a path to an executable file, or a name
/// found in one of the `PATH` folders.
pub fn installed(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &std::path::Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return runnable(std::path::Path::new(program));
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| runnable(&dir.join(program))))
}

/// The terminal Waystep starts, and the arguments that make it run a
/// command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// Program and its arguments, as for opening a shell.
    pub command: Vec<String>,
    /// Arguments placed between `command` and a command to run in it
    /// (`-e`…); empty for a configured terminal, whose command already
    /// says how (`terminal "alacritty" "-e"`).
    pub run_flag: Vec<String>,
}

impl Terminal {
    /// Command line running `exec` in the terminal (an application with
    /// `Terminal=true`, a menu entry).
    pub fn running(&self, exec: impl IntoIterator<Item = String>) -> Vec<String> {
        self.command
            .iter()
            .chain(&self.run_flag)
            .cloned()
            .chain(exec)
            .collect()
    }
}

impl Config {
    /// The terminal to start: `terminal` from the configuration when its
    /// program is installed; otherwise (none configured, or a program not
    /// found — a mistyped `Konsole` for `konsole`), `$TERMINAL` when set
    /// and installed, then the first installed of [`TERMINALS`]; `xterm` as
    /// a last resort, so that a missing terminal shows in the log as a
    /// failed launch.
    pub fn terminal_command(&self) -> Terminal {
        self.terminal_with(installed, std::env::var("TERMINAL").ok())
    }

    /// [`Config::terminal_command`] with the installation test and
    /// `$TERMINAL` given, for the tests.
    fn terminal_with(&self, installed: impl Fn(&str) -> bool, env: Option<String>) -> Terminal {
        let flag = |name: &str| -> Vec<String> {
            let base = name.rsplit('/').next().unwrap_or(name);
            TERMINALS.iter().find(|(t, _)| *t == base).map_or_else(
                || vec!["-e".to_owned()],
                |(_, f)| f.iter().map(|a| (*a).to_owned()).collect(),
            )
        };
        if let Some(program) = self.terminal.first() {
            if installed(program) {
                return Terminal {
                    command: self.terminal.clone(),
                    run_flag: Vec::new(),
                };
            }
        }
        let chosen = env
            .filter(|t| !t.is_empty() && installed(t))
            .or_else(|| {
                TERMINALS
                    .iter()
                    .map(|(t, _)| (*t).to_owned())
                    .find(|t| installed(t))
            })
            .unwrap_or_else(|| "xterm".to_owned());
        Terminal {
            run_flag: flag(&chosen),
            command: vec![chosen],
        }
    }

    /// Attributes of the application with identifier `id` (any of the
    /// identifiers of a window: `app_id`, X11 class or instance).
    pub fn app_attributes<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Option<&AppAttributes> {
        let ids: Vec<&str> = ids.into_iter().filter(|i| !i.is_empty()).collect();
        self.apps
            .iter()
            .find(|a| ids.iter().any(|i| a.id.eq_ignore_ascii_case(i)))
    }
}

/// Language of Waystep's user interface.
///
/// `Copy` (in the `derive`): the value is small enough to be copied
/// implicitly on each assignment, like an integer, instead of being
/// moved. `#[default]` on a variant marks the one returned by
/// `Language::default()`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    /// From the locale (`locale { lang }`, otherwise LANG).
    #[default]
    Auto,
    Fr,
    En,
    De,
    It,
    Es,
    Pt,
}

/// Session locale: the LANG and LC_* variables of launched programs.
///
/// Each field is `None` when it is not set: the matching variable is then
/// not exported and the launched program keeps the one inherited from the
/// session.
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
    /// (variable, value) pairs to export.
    ///
    /// We build an array of (name, field) pairs, then an iterator chain
    /// keeps only the fields that are set: `filter_map` combines filtering
    /// and mapping, the closure returning `None` to drop an element. The
    /// names are `&'static str` (literals), the values are borrows of
    /// `self`.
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

    /// KDL nodes of the locale, in file order.
    pub const KEYS: [&'static str; 6] = [
        "lang",
        "time",
        "numeric",
        "monetary",
        "paper",
        "measurement",
    ];

    /// Value of the setting named `key` (a name from [`Locale::KEYS`]).
    ///
    /// Lets the editor and the preferences walk the settings by name
    /// rather than field by field. `as_deref` turns `&Option<String>`
    /// into `Option<&str>`.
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

    /// Sets (or clears, with `None`) the setting named `key`; an unknown
    /// name is ignored.
    ///
    /// The `match` picks a mutable borrow (`&mut`) of the right field,
    /// then a single assignment `*slot = value` writes through it (`*`
    /// designates the value pointed to).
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

/// Default workspaces: four of them, named "Workspace 1"… (translated
/// for display by `waystep_i18n::workspace_name`)
///
/// The count is passed as an argument: 4 when the file says nothing, or
/// the one from `workspaces 6`. `(1..=count)` is an inclusive range;
/// `format!("Workspace {i}")` inserts the variable `i` into the text.
pub fn default_workspaces(count: usize) -> Vec<String> {
    (1..=count).map(|i| format!("Workspace {i}")).collect()
}

/// Window Maker's root menu: right click on the desktop.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    /// Title shown in the menu's title bar.
    pub title: String,
    /// Entries, top to bottom.
    pub items: Vec<MenuItem>,
}

/// Root menu entry.
///
/// Variants can carry named fields (`Action { label, action }`) like a
/// small structure. `Submenu` itself contains `MenuItem`s: the type is
/// recursive, which the `Vec` makes possible (its size does not depend on
/// its contents). The last four variants are dynamic submenus, filled in
/// by the compositor when they are opened.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuItem {
    /// Entry that triggers an action (same actions as the shortcuts).
    Action { label: String, action: Action },
    /// Submenu.
    Submenu { label: String, items: Vec<MenuItem> },
    /// "Applications" submenu generated from the `.desktop` files,
    /// sorted by category.
    Applications,
    /// "Windows" submenu: the list of windows, miniaturized ones included.
    Windows,
    /// "Workspaces" submenu: switch to another workspace.
    Workspaces,
    /// "Themes" submenu: the chosen theme applies at once.
    Themes,
    /// "Dock-apps" submenu: the installed dock-apps, checked when in the
    /// dock; a click adds one to the dock (started at once) or removes
    /// it.
    DockApps,
    /// Arranges the icons of the miniaturized windows (Window Maker's
    /// "Arrange Icons").
    ArrangeIcons,
    /// Miniaturizes every window of the current workspace (Window
    /// Maker's "Iconify All").
    IconifyAll,
    /// Hides every application but the focused one (Window Maker's
    /// "Hide Others").
    HideOthers,
    /// Saves the running applications as the session to restore at
    /// startup (`session.kdl`).
    SaveSession,
    /// Deletes the saved session (the next launch starts empty).
    ClearSession,
    /// Re-reads the configuration (Window Maker's "Restart"; under
    /// Wayland the compositor cannot be re-executed without cutting the
    /// clients, so the equivalent is a full configuration reload).
    Restart,
    /// Leaves Waystep, asking whether to save the session first.
    Exit,
    /// "Power" submenu: suspend, hibernate (when the system allows it),
    /// reboot and power off the computer, the last two confirmed in a
    /// submenu of their own.
    Power,
    /// Submenu generated by a program each time the menu is opened (a
    /// "pipe menu", Window Maker's `OPEN_PLMENU`): the program prints the
    /// entries on its standard output, in `format`.
    Pipe {
        label: String,
        command: Vec<String>,
        format: PipeFormat,
    },
}

/// Output format of a pipe menu's program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum PipeFormat {
    /// A Window Maker property-list menu, as `OPEN_PLMENU` programs print
    /// it: `("Title", ("Entry", EXEC, "command"), ("Submenu", …))`.
    #[default]
    Plmenu,
    /// Waystep's own menu items, as inside a `menu` block of the
    /// configuration (`item "Label" { spawn "cmd"; }`, `submenu …`).
    Kdl,
}

/// Built-in themes: name in the configuration, label.
///
/// Fixed-size array (`[T; 8]`) known at compile time. Used both to
/// validate the `theme` node and to fill the "Themes" submenu.
pub const THEMES: [(&str, &str); 8] = [
    ("next", "NeXT"),
    ("brushed-metal", "Brushed metal (Enlightenment)"),
    ("fedora", "Fedora"),
    ("debian", "Debian"),
    ("ubuntu", "Ubuntu"),
    ("mint", "Linux Mint"),
    ("manjaro", "Manjaro"),
    ("arch", "Arch Linux"),
];

// Default menu, used when the file has no `menu` node.
// `impl Default for Menu` implements the `Default` trait by hand (instead
// of `#[derive(Default)]`, which would give an empty menu). The embedded
// configuration describes the same menu (checked by the `root_menu` test).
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
                    label: "Settings".into(),
                    items: vec![
                        MenuItem::Themes,
                        MenuItem::DockApps,
                        MenuItem::Action {
                            label: "Preferences".into(),
                            action: Action::Spawn(vec!["waystep-prefs".into()]),
                        },
                    ],
                },
                MenuItem::Submenu {
                    label: "Session".into(),
                    items: vec![
                        MenuItem::SaveSession,
                        MenuItem::ClearSession,
                        MenuItem::Restart,
                        MenuItem::Exit,
                    ],
                },
                MenuItem::Power,
            ],
        }
    }
}

/// Placement policy for new windows (like Window Maker's
/// `WindowPlacement`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Placement {
    /// First free spot in the usable area, cascading if the screen is full.
    #[default]
    Smart,
    /// Cascading from the top left corner.
    Cascade,
    /// Centered in the usable area.
    Center,
}

/// Keyboard settings. Empty fields let libxkbcommon decide
/// (`XKB_DEFAULT_*` variables, then the "us" layout).
///
/// libxkbcommon is the library that translates physical key codes into
/// symbols according to the layout (azerty, qwerty…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyboard {
    /// XKB layout (`fr`, `us`, `de`…); empty: not imposed.
    pub layout: String,
    /// Layout variant (`oss`, `bepo`…); empty: none.
    pub variant: String,
    /// XKB options (`compose:ralt`, `ctrl:nocaps`…).
    pub options: Option<String>,
    /// Delay before key repeat starts (ms).
    pub repeat_delay: i32,
    /// Repeats per second.
    pub repeat_rate: i32,
}

// Explicit default values: a `derive(Default)` would give 0 for the
// repeat delays, which makes no sense for a keyboard.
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

/// Dock launcher (or drawer: `drawer` filled in, empty command).
///
/// The same type serves the dock, the drawers and the Clip, in the
/// configuration as well as in `state.kdl`. Rather than two distinct
/// types, a drawer is a launcher without a command whose `drawer` field is
/// filled in: this keeps a single ordered list of tiles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launcher {
    /// Command (program, then arguments).
    pub command: Vec<String>,
    /// freedesktop icon name or file path; otherwise, the program name.
    pub icon: Option<String>,
    /// Identifier of the application's windows (Wayland app_id, X11
    /// class), for the "running" indicator; otherwise, the program name.
    pub app_id: Option<String>,
    /// Drawer (Window Maker 0.95: "drawer"): a tile that opens a row of
    /// launchers.
    pub drawer: Option<Drawer>,
}

/// Contents of a dock drawer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drawer {
    /// Drawer name (help balloon).
    pub name: String,
    /// Launchers of the drawer, in display order.
    pub items: Vec<Launcher>,
}

/// Do two application identifiers name the same application?
///
/// One is usually a launcher's identifier ([`Launcher::window_id`], the
/// program name unless `app-id` is set) and the other a window's (Wayland
/// app_id, X11 class). Case is ignored. Many applications announce a
/// reverse-DNS app_id (`org.kde.konsole`) while their program is
/// `konsole`: an identifier that ends with `.` followed by the other one
/// matches too, in either order. An empty identifier never matches.
///
/// Every comparison between a launcher and a window goes through here
/// (dock, Clip, drawers, appicons, menus), so that they all agree.
pub fn app_ids_match(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    // `long` ends with "." + `short`, case ignored. Byte slicing is safe:
    // the split point is just after an ASCII dot.
    let suffix = |long: &str, short: &str| {
        long.len() > short.len() + 1 && {
            let at = long.len() - short.len();
            long.is_char_boundary(at)
                && long.as_bytes()[at - 1] == b'.'
                && long[at..].eq_ignore_ascii_case(short)
        }
    };
    suffix(a, b) || suffix(b, a)
}

impl Launcher {
    /// Window identifier expected for this launcher.
    ///
    /// Used to link an open window to its launcher ("running" indicator).
    /// Wayland provides the window's app_id, X11 its class; without an
    /// explicit setting, we assume it equals the program name without its
    /// path (`/usr/bin/foot` → `foot`). `unwrap_or_else` only runs the
    /// closure if `app_id` is `None`.
    pub fn window_id(&self) -> String {
        self.app_id.clone().unwrap_or_else(|| {
            let program = self.command.first().map(String::as_str).unwrap_or_default();
            program.rsplit('/').next().unwrap_or(program).to_owned()
        })
    }
}

/// A persistent desktop icon (Window Maker: an appicon dropped on the
/// desktop and kept there).
///
/// It is a launcher that lives on the desktop of one workspace: it
/// survives the closing of the application (double-clicking relaunches
/// the command) and the session (written to `state.kdl`, block `icons`).
/// Same fields as [`Launcher`] plus the position, because the user chose
/// where the icon sits; the `drawer` field of `Launcher` is meaningless
/// here, hence the flattened copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopIcon {
    /// Command (program, then arguments).
    pub command: Vec<String>,
    /// freedesktop icon name or file path; otherwise, the program name.
    pub icon: Option<String>,
    /// Identifier of the application's windows (Wayland app_id, X11
    /// class); otherwise, the program name.
    pub app_id: Option<String>,
    /// Position of the top left corner, in global logical coordinates.
    pub x: i32,
    /// Position of the top left corner, in global logical coordinates.
    pub y: i32,
}

/// Settings of an output, identified by its name (`eDP-1`, `DP-2`, `winit`…).
///
/// An output is a screen as the compositor sees it. The name comes from
/// the kernel (DRM connector: `eDP-1` for a laptop's built-in screen,
/// `DP-2`, `HDMI-A-1`…) or is `winit` when Waystep runs inside a window
/// of another session. Every setting is optional: `None` lets the
/// compositor choose.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputConfig {
    /// Connector name.
    pub name: String,
    /// Scale factor, integer or fractional (1.0 to 4.0).
    pub scale: Option<f64>,
    /// Requested resolution (`mode "2560x1440"` or `"2560x1440@59.95"`).
    pub mode: Option<OutputMode>,
    /// Rotation (in the Wayland protocols' sense: counter-clockwise).
    pub transform: Option<OutputTransform>,
    /// Position of the top left corner in the global space (points).
    pub position: Option<(i32, i32)>,
}

/// Resolution of an output, in pixels; refresh rate in mHz (0: the best one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputMode {
    pub width: i32,
    pub height: i32,
    /// Refresh rate in millihertz (59,950 for 59.95 Hz), the unit used by
    /// Wayland and DRM; an integer avoids comparing floating-point numbers.
    pub refresh_mhz: i32,
}

// `FromStr` is the standard trait for converting from text: once it is
// implemented, `"2560x1440@59.95".parse::<OutputMode>()` works.
// `type Err = String` is an associated type: each implementation picks
// its own error type; here a message, which the caller wraps in a
// `ConfigError` together with the node name.
impl std::str::FromStr for OutputMode {
    type Err = String;
    /// Reads `WIDTHxHEIGHT` or `WIDTHxHEIGHT@Hz`.
    fn from_str(s: &str) -> Result<Self, String> {
        // Step 1: split the size from the optional refresh rate.
        let (size, refresh) = match s.split_once('@') {
            Some((size, r)) => (size, Some(r)),
            None => (s, None),
        };
        // Step 2: width and height, strictly positive integers. The
        // `let (Some(width), Some(height)) = … else` requires both at
        // once in a single statement.
        let (w, h) = size
            .split_once('x')
            .ok_or_else(|| format!("`{s}`: WIDTHxHEIGHT[@Hz] expected"))?;
        let parse = |v: &str| v.trim().parse::<i32>().ok().filter(|v| *v > 0);
        let (Some(width), Some(height)) = (parse(w), parse(h)) else {
            return Err(format!("`{s}`: invalid dimensions"));
        };
        // Step 3: refresh rate in Hz (decimals allowed), converted to mHz;
        // 0 if absent (the compositor will pick the best one).
        let refresh_mhz = match refresh {
            None => 0,
            Some(r) => match r.trim().parse::<f64>() {
                Ok(hz) if hz > 0.0 && hz < 1000.0 => (hz * 1000.0).round() as i32,
                _ => return Err(format!("`{s}`: invalid refresh rate")),
            },
        };
        Ok(OutputMode {
            width,
            height,
            refresh_mhz,
        })
    }
}

/// Rotation of an output (values of `wl_output.transform`).
///
/// `wl_output` is the Wayland protocol object that describes a screen to
/// clients; its transform tells how the image is rotated or flipped
/// (mirrored) before display, for instance for a screen standing in
/// portrait orientation.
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

// Names accepted in `transform "…"`; the reverse direction (writing) is
// in `edit.rs` (`transform_name`).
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
                    "`{s}`: normal, 90, 180, 270, flipped, flipped-90, flipped-180 or flipped-270 expected"
                ))
            }
        })
    }
}

// Convenient access to the output settings. A type may have several
// `impl` blocks; this one groups the queries, another one further down
// the loading.
impl Config {
    /// Settings of an output, if any.
    ///
    /// Called by the compositor when a screen appears. If the file contains
    /// two blocks for the same screen, the last one wins (parsing keeps
    /// only one setting per name, the one the preferences edit).
    pub fn output(&self, name: &str) -> Option<&OutputConfig> {
        self.outputs.iter().find(|o| o.name == name)
    }

    /// Scale configured for an output, if there is one.
    pub fn output_scale(&self, name: &str) -> Option<f64> {
        self.output(name).and_then(|o| o.scale)
    }
}

/// Modifiers of a shortcut.
///
/// `Hash` (in the `derive`) makes the value usable as a key of a hash
/// table (`HashMap`, `HashSet`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    /// "Logo" key (Super, Windows, Mod4).
    pub logo: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A shortcut: modifiers + key → action.
#[derive(Debug, Clone, PartialEq)]
pub struct Bind {
    pub mods: Modifiers,
    /// XKB keysym name as written in the configuration (e.g. `Return`, `Q`).
    pub key: String,
    pub action: Action,
}

/// Action triggered by a shortcut.
///
/// Also used by the root menu entries and the hot corners: a single
/// vocabulary of actions, read by a single function (`parse_action`).
/// Some variants carry data between parentheses (`Spawn(Vec<String>)`,
/// `Workspace(usize)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Launches the configured terminal.
    Terminal,
    /// Launches a command (program, then arguments).
    Spawn(Vec<String>),
    /// Closes the focused window.
    Close,
    /// Quits Waystep.
    Quit,
    /// Maximizes the focused window, or restores it.
    Maximize,
    /// Maximizes the height only (Window Maker's "Maximize vertically"),
    /// or restores it.
    MaximizeVertical,
    /// Maximizes the width only, or restores it.
    MaximizeHorizontal,
    /// Moves and resizes the focused window with the keyboard.
    MoveResize,
    /// Puts the focused window in fullscreen, or takes it out.
    Fullscreen,
    /// Miniaturizes the focused window.
    Miniaturize,
    /// Switches to the workspace at the given index (0 = the first one).
    Workspace(usize),
    /// Sends the focused window to the workspace at the given index.
    MoveToWorkspace(usize),
    /// Next workspace (after the last one: the first one).
    WorkspaceNext,
    /// Previous workspace.
    WorkspacePrevious,
    /// Snaps the focused window to a half or a quarter of the screen.
    Snap(SnapZone),
    /// Window switcher (Alt-Tab): next window.
    FocusNext,
    /// Window switcher: previous window.
    FocusPrevious,
    /// Focused window always on top (or back to normal).
    KeepOnTop,
    /// Focused window always at the bottom (or back to normal).
    KeepAtBottom,
    /// Focused window on every workspace (or only the current one).
    Omnipresent,
    /// Gives the focused window back its free geometry (maximized or snapped).
    Restore,
    /// Suspends the computer to RAM (`systemctl suspend`).
    Suspend,
    /// Saves the computer's memory to disk and turns it off
    /// (`systemctl hibernate`).
    Hibernate,
    /// Restarts the computer (`systemctl reboot`).
    Reboot,
    /// Turns the computer off (`systemctl poweroff`).
    PowerOff,
}

/// Focus policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FocusMode {
    /// Focus follows clicks (Window Maker: "Manual").
    #[default]
    Click,
    /// Focus follows the pointer, and stays on the last hovered window
    /// when the pointer moves over the desktop (Window Maker: "Sloppy").
    Sloppy,
}

/// Hot corners of the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct HotCorners {
    /// Time (ms) the pointer must stay in the corner.
    pub delay: u32,
    /// Action per corner, in the order of [`HotCorners::NAMES`].
    ///
    /// Fixed array of four slots, `None` for an inactive corner.
    pub actions: [Option<Action>; 4],
}

// Default: no active corner, a 250 ms delay ready for use.
impl Default for HotCorners {
    fn default() -> Self {
        HotCorners {
            delay: 250,
            actions: [None, None, None, None],
        }
    }
}

impl HotCorners {
    /// Corner names in the file; the index in this array is the index in
    /// `actions`. Associated constant of the type: it is written
    /// `HotCorners::NAMES`.
    pub const NAMES: [&'static str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

    /// At least one active corner? (Lets the compositor skip watching the
    /// corners when none is set.) `Option::is_some` is passed directly as
    /// a function, without writing a closure.
    pub fn any(&self) -> bool {
        self.actions.iter().any(Option::is_some)
    }
}

/// Snap zone of a window within the usable area of its screen.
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
    /// All zones, to iterate over them (see `from_str` below).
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

    /// Name in the configuration (`snap "top-left"`). Takes `self` by
    /// value rather than `&self`: the type is `Copy`, copying costs nothing.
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

    /// Edges of the usable area that are touched: (left, right, top, bottom).
    ///
    /// The usable area is the screen minus what the dock and the panels
    /// take up. A left half touches the left, top and bottom edges; a top
    /// left quarter, only the left and top ones. The compositor derives the
    /// snapped window's geometry from this. `use SnapZone::*` allows
    /// writing `Left` instead of `SnapZone::Left` within this function.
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

// Parsing a zone name: we look in `ALL` for the zone whose name matches,
// rather than repeating the list of names. `ok_or_else` turns the `None`
// of `find` into an error.
impl std::str::FromStr for SnapZone {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        SnapZone::ALL
            .into_iter()
            .find(|z| z.name() == s)
            .ok_or_else(|| {
                format!("unknown snap zone \"{s}\" (left, right, top, bottom, top-left…)")
            })
    }
}

/// Error while loading or interpreting the configuration.
///
/// `thiserror::Error` is a `derive` macro provided by the `thiserror`
/// library: it writes the `Display` and `Error` implementations from the
/// `#[error("…")]` attributes, which give each variant's message
/// (`{path}`, `{0}` refer to the fields). `#[from]` additionally
/// generates an automatic conversion: that is what allows writing
/// `text.parse()?` on KDL, the `KdlError` becoming
/// `ConfigError::Syntax` as it goes through the `?`.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Unreadable file (permissions, disk…), with its path.
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Text that is not valid KDL (missing brace…).
    #[error("invalid KDL syntax: {0}")]
    Syntax(#[from] kdl::KdlError),
    /// Valid KDL but wrong meaning: unknown node, wrong type, value out
    /// of bounds. `node` names the offending node.
    #[error("node `{node}`: {message}")]
    Invalid { node: String, message: String },
}

/// Shorthand to build a [`ConfigError::Invalid`].
///
/// `impl Into<String>` accepts a `&str` as well as a `String` (converted
/// by `into()`), which saves `.to_owned()` calls at the call sites.
/// `pub(crate)`: shared with `state.rs` and `edit.rs`, invisible outside
/// the library.
pub(crate) fn invalid(node: &str, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        node: node.to_owned(),
        message: message.into(),
    }
}

// The default configuration is the embedded configuration, parsed like
// any other file: there is a single source of truth.
// `expect` stops the program (panics) with this message if parsing
// fails; that is acceptable because the text is fixed at compile time,
// and the `default_config_parses` test guarantees that it is valid.
impl Default for Config {
    fn default() -> Self {
        Config::parse(DEFAULT_CONFIG).expect("the embedded configuration must be valid")
    }
}

// Loading and parsing the configuration.
impl Config {
    /// Expected path of the user file, if it can be determined.
    ///
    /// Follows the XDG specification: `$XDG_CONFIG_HOME` if it is set and
    /// absolute (the specification says to ignore a relative path),
    /// otherwise `$HOME/.config`. `None` if neither variable is usable.
    /// The final `?` returns from the function with `None` in that case.
    pub fn user_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("waystep").join("waystep.kdl"))
    }

    /// Loads the user file; returns the default configuration if it does not exist.
    ///
    /// Called when the compositor starts. A file that exists but is invalid
    /// gives an error: we do not silently fall back to the default
    /// configuration.
    pub fn load() -> Result<Config, ConfigError> {
        match Self::user_path() {
            Some(path) if path.exists() => Self::load_from(&path),
            _ => Ok(Config::default()),
        }
    }

    /// Loads a specific file.
    ///
    /// `map_err` turns the I/O error into `ConfigError::Io`, attaching the
    /// path, before `?` propagates it.
    pub fn load_from(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_owned(),
            source,
        })?;
        Config::parse(&text)
    }

    /// Interprets a KDL text.
    ///
    /// Central function of the module, used for the user file, the
    /// embedded configuration, the check before saving
    /// (`ConfigEditor::save`) and the tests.
    ///
    /// Rules: an unknown node is an error (a typo does not go unnoticed);
    /// a repeated node replaces the previous one, except those that
    /// accumulate (`autostart`, `output`, the contents of `binds` and of
    /// `dock`); a missing node keeps its default value.
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        // Step 1: KDL syntax analysis. A syntax error becomes
        // `ConfigError::Syntax` thanks to the `#[from]` of `ConfigError`.
        let doc: KdlDocument = text.parse()?;
        // Step 2: default value of each field, written out explicitly here.
        // Not to be confused with `Config::default()`, which parses the
        // embedded configuration (and calls this function).
        let mut config = Config {
            backdrops: Vec::new(),
            terminal: Vec::new(),
            startup_terminal: true,
            autostart: Vec::new(),
            binds: Vec::new(),
            dock: Vec::new(),
            dockapps: Vec::new(),
            outputs: Vec::new(),
            keyboard: Keyboard::default(),
            icon_theme: None,
            wm_theme: None,
            theme: "next".to_owned(),
            placement: Placement::default(),
            menu: Menu::default(),
            workspaces: default_workspaces(4),
            xwayland: true,
            edge_snapping: true,
            focus_mode: FocusMode::Click,
            raise_delay: 0,
            double_click_delay: 400,
            workspace_animation: WorkspaceAnimation::None,
            background: Background::Gradient,
            edge_resistance: 10,
            edge_workspace_delay: 0,
            hot_corners: HotCorners::default(),
            balloons: true,
            side_resize: true,
            clip_attract: false,
            menu_icons: true,
            save_session_on_exit: false,
            apps: Vec::new(),
            language: Language::default(),
            locale: Locale::default(),
        };

        // Step 3: each root node, in file order, updates its field. Simple
        // nodes are read by the small functions `single_string`,
        // `single_bool`, `single_int`; blocks by a dedicated `parse_…`
        // function. Any error stops the parsing.
        for node in doc.nodes() {
            let name = node.name().value();
            match name {
                "terminal" => config.terminal = command_args(node)?,
                "startup-terminal" => config.startup_terminal = single_bool(node)?,
                "autostart" => config.autostart.push(command_args(node)?),
                // Blocks with children: `children()` returns `None` for a
                // node without braces, hence the `if let Some(…)`.
                "binds" => {
                    if let Some(children) = node.children() {
                        for bind in children.nodes() {
                            let bind = parse_bind(bind)?;
                            // A combination already seen is replaced: with
                            // duplicate `binds` blocks, the last one wins —
                            // the same rule as editing from the
                            // preferences, which edits the last block.
                            config
                                .binds
                                .retain(|b| b.mods != bind.mods || b.key != bind.key);
                            config.binds.push(bind);
                        }
                    }
                }
                "dock" => {
                    // A second `dock` block replaces the first one (last
                    // wins): otherwise the preferences, which rewrite the
                    // last block, would seem to have no effect against the
                    // first one, still parsed.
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
                    // Two blocks for the same screen: the last one wins
                    // (editing from the preferences also replaces the last
                    // one). Only one setting per screen is thus kept in
                    // memory, read and written in the same place.
                    let o = parse_output(node)?;
                    config.outputs.retain(|x| x.name != o.name);
                    config.outputs.push(o);
                }
                "keyboard" => config.keyboard = parse_keyboard(node)?,
                "icon-theme" => config.icon_theme = Some(single_string(node)?),
                "backdrop" => {
                    // `backdrop "path"` (all the workspaces), or
                    // `backdrop N "path"` for workspace N (written from 1).
                    let args: Vec<_> = node
                        .entries()
                        .iter()
                        .filter(|e| e.name().is_none())
                        .collect();
                    let (first, path) = match args.as_slice() {
                        [p] => (None, p),
                        [n, p] => (Some(*n), p),
                        _ => {
                            return Err(invalid(
                                "backdrop",
                                "backdrop [workspace] \"image path\" expected",
                            ))
                        }
                    };
                    let workspace = match first.map(|e| e.value()) {
                        None => None,
                        Some(KdlValue::Integer(i)) => {
                            // Same range as the `workspace` attribute of the
                            // `app` blocks.
                            if !(1..=64).contains(i) {
                                return Err(invalid(
                                    "backdrop",
                                    "workspace number between 1 and 64 expected",
                                ));
                            }
                            Some(*i as usize - 1)
                        }
                        Some(_) => {
                            return Err(invalid("backdrop", "a workspace number is expected"))
                        }
                    };
                    match path.value() {
                        KdlValue::String(p) if !p.trim().is_empty() => {
                            // A second setting for the same workspace
                            // replaces the first (last wins, everywhere else).
                            config.backdrops.retain(|b| b.workspace != workspace);
                            config.backdrops.push(Backdrop {
                                workspace,
                                path: p.clone(),
                            });
                        }
                        _ => return Err(invalid("backdrop", "an image path is expected")),
                    }
                }
                // Theme: the name must appear in `THEMES`; the error
                // message lists the allowed names.
                "theme" => {
                    let s = single_string(node)?;
                    match s.as_str() {
                        t if THEMES.iter().any(|(n, _)| *n == t) => config.theme = s,
                        other => {
                            let names: Vec<&str> = THEMES.iter().map(|(n, _)| *n).collect();
                            return Err(invalid(
                                name,
                                format!("`{other}`: {} expected", names.join(", ")),
                            ));
                        }
                    }
                }
                // Window Maker theme: a filesystem path, no validation
                // here (a missing file is reported at startup, and the
                // built-in theme keeps the session usable).
                "wm-theme" => config.wm_theme = Some(single_string(node)?),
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
                                format!("`{other}`: auto, fr, en, de, it, es or pt expected"),
                            ))
                        }
                    }
                }
                // Locale: one child per variable. `map(|c| c.nodes())
                // .unwrap_or_default()` gives the list of children, or an
                // empty list if there is no block (an idiom repeated
                // throughout the file).
                "locale" => {
                    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        let key = child.name().value();
                        if !Locale::KEYS.contains(&key) {
                            return Err(invalid(
                                key,
                                "lang, time, numeric, monetary, paper or measurement expected",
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
                                format!("`{other}`: click or sloppy expected"),
                            ))
                        }
                    }
                }
                // Delays and distances: bounded by `single_int`, then
                // converted by `as` to an unsigned integer (safe, since the
                // lower bound is 0). `10_000`: the `_` separates the
                // thousands for readability.
                "raise-delay" => config.raise_delay = single_int(node, 0, 10_000)? as u32,
                "double-click-delay" => {
                    config.double_click_delay = single_int(node, 100, 2_000)? as u32
                }
                "workspace-animation" => {
                    config.workspace_animation = match single_string(node)?.as_str() {
                        "none" => WorkspaceAnimation::None,
                        "slide" => WorkspaceAnimation::Slide,
                        other => {
                            return Err(invalid(other, "`none` or `slide` expected"));
                        }
                    }
                }
                "background" => {
                    config.background = match single_string(node)?.as_str() {
                        "gradient" => Background::Gradient,
                        "plain" => Background::Plain,
                        other => {
                            return Err(invalid(other, "`gradient` or `plain` expected"));
                        }
                    }
                }
                "edge-resistance" => config.edge_resistance = single_int(node, 0, 64)? as u32,
                "edge-workspace-delay" => {
                    config.edge_workspace_delay = single_int(node, 0, 10_000)? as u32
                }
                "balloons" => config.balloons = single_bool(node)?,
                "side-resize" => config.side_resize = single_bool(node)?,
                "clip-attract" => config.clip_attract = single_bool(node)?,
                "menu-icons" => config.menu_icons = single_bool(node)?,
                "save-session-on-exit" => config.save_session_on_exit = single_bool(node)?,
                "hot-corners" => config.hot_corners = parse_hot_corners(node)?,
                "app" => {
                    let attrs = parse_app(node)?;
                    // A second block for the same application replaces the first.
                    config
                        .apps
                        .retain(|a| !a.id.eq_ignore_ascii_case(&attrs.id));
                    config.apps.push(attrs);
                }
                // `menu "Title" { … }`: the title as argument, the entries
                // as children (read recursively).
                "menu" => {
                    config.menu = Menu {
                        title: single_string(node)?,
                        items: parse_menu_items(node, 0)?,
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
                                format!("`{other}`: smart, cascade or center expected"),
                            ))
                        }
                    }
                }
                other => return Err(invalid(other, "unknown node")),
            }
        }
        Ok(config)
    }
}

// --- Reading nodes -----------------------------------------------------------
//
// Small reading functions, one per node shape. They take the node by
// borrow (`&KdlNode`): they read it without becoming its owner, and copy
// (`clone`) only the strings they keep.

/// Positional string arguments of a node, at least one.
///
/// Shape of commands: `terminal "foot" "-e" "fish"`, `autostart …`,
/// `spawn …`, `dockapp …`. The NUL character is rejected because it
/// cannot appear in a Unix program argument (C strings). The first
/// argument (the program) must not be empty.
pub(crate) fn command_args(node: &KdlNode) -> Result<Vec<String>, ConfigError> {
    let name = node.name().value();
    let mut args = Vec::new();
    for entry in node.entries() {
        if entry.name().is_some() {
            return Err(invalid(name, "named properties are not supported"));
        }
        match entry.value() {
            KdlValue::String(s) if s.contains('\0') => {
                return Err(invalid(name, "null character not allowed"))
            }
            KdlValue::String(s) => args.push(s.clone()),
            _ => return Err(invalid(name, "every argument must be a string")),
        }
    }
    if args.first().is_none_or(|a| a.trim().is_empty()) {
        return Err(invalid(name, "a command is expected"));
    }
    Ok(args)
}

/// Single string argument of a node.
///
/// The slice pattern `[entry]` only matches a list of exactly one
/// element; the guard `if entry.name().is_none()` excludes a property
/// (`key=value`). Any other case falls into the `_` arm.
fn single_string(node: &KdlNode) -> Result<String, ConfigError> {
    let name = node.name().value();
    match node.entries() {
        [entry] if entry.name().is_none() => match entry.value() {
            KdlValue::String(s) if s.contains('\0') => {
                Err(invalid(name, "null character not allowed"))
            }
            KdlValue::String(s) => Ok(s.clone()),
            _ => Err(invalid(name, "a string is expected")),
        },
        _ => Err(invalid(name, "exactly one string is expected")),
    }
}

/// Single integer argument of a node, bounded.
///
/// The `kdl` library represents integers as `i128`: we compare in that
/// type before converting to `i32`, so that a huge value is rejected
/// instead of being truncated by the conversion.
fn single_int(node: &KdlNode, min: i32, max: i32) -> Result<i32, ConfigError> {
    let name = node.name().value();
    match node.entries() {
        [entry] if entry.name().is_none() => match entry.value() {
            KdlValue::Integer(i) if (min as i128..=max as i128).contains(i) => Ok(*i as i32),
            _ => Err(invalid(
                name,
                format!("an integer between {min} and {max} is expected"),
            )),
        },
        _ => Err(invalid(name, "exactly one integer is expected")),
    }
}

/// `keyboard { layout "fr"; repeat-delay 300; … }`: we start from the
/// default values and each child present replaces one of them.
fn parse_keyboard(node: &KdlNode) -> Result<Keyboard, ConfigError> {
    let mut kb = Keyboard::default();
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        match child.name().value() {
            "layout" => kb.layout = single_string(child)?,
            "variant" => kb.variant = single_string(child)?,
            "options" => kb.options = Some(single_string(child)?),
            "repeat-delay" => kb.repeat_delay = single_int(child, 100, 5000)?,
            "repeat-rate" => kb.repeat_rate = single_int(child, 1, 100)?,
            other => return Err(invalid(other, "unknown keyboard setting")),
        }
    }
    Ok(kb)
}

/// `drawer "Internet" icon="folder" { launcher "firefox"; … }`
///
/// A drawer only contains launchers (no drawer inside a drawer, no
/// dock-app). The result is a [`Launcher`] without a command, whose
/// `drawer` field is filled in.
fn parse_drawer(node: &KdlNode) -> Result<Launcher, ConfigError> {
    // Step 1: the node's arguments. Each entry is examined as a pair
    // (optional property name, value): `(None, string)` is a positional
    // argument (the name, accepted only once), `(Some("icon"), string)`
    // the `icon=` property.
    let mut name = None;
    let mut icon = None;
    for entry in node.entries() {
        match (entry.name().map(|n| n.value()), entry.value()) {
            (None, KdlValue::String(s)) if name.is_none() => name = Some(s.clone()),
            (Some("icon"), KdlValue::String(s)) => icon = Some(s.clone()),
            _ => {
                return Err(invalid(
                    "drawer",
                    "drawer \"name\" [icon=\"…\"] { launcher … } expected",
                ))
            }
        }
    }
    // Step 2: the name is mandatory, then the launchers of the block.
    let name = name.ok_or_else(|| invalid("drawer", "a name is expected"))?;
    let mut items = Vec::new();
    for item in node.children().map(|c| c.nodes()).unwrap_or_default() {
        if item.name().value() != "launcher" {
            return Err(invalid("drawer", "only `launcher` nodes go in a drawer"));
        }
        items.push(parse_launcher(item)?);
    }
    Ok(Launcher {
        icon,
        drawer: Some(Drawer { name, items }),
        ..Default::default()
    })
}

/// An item of the dock or of the Clip: `launcher "prog" "arg" icon="…"
/// app-id="…"`, or a drawer (delegated to `parse_drawer`).
///
/// Shared with `state.rs`, which reads the dock and the Clip back from
/// `state.kdl` with the same syntax. `dockapp` nodes are sorted out by
/// the caller before reaching this point.
pub(crate) fn parse_launcher(node: &KdlNode) -> Result<Launcher, ConfigError> {
    let name = node.name().value();
    if name == "drawer" {
        return parse_drawer(node);
    }
    if name != "launcher" {
        return Err(invalid(
            name,
            "only `launcher`, `drawer` and `dockapp` are allowed in `dock`",
        ));
    }
    // Same principle as for drawers: positional arguments for the command,
    // `icon` and `app-id` properties. The arms are tried in order: the
    // first one rejects the NUL character whatever the entry (`_` accepts
    // any name).
    let mut command = Vec::new();
    let mut icon = None;
    let mut app_id = None;
    for entry in node.entries() {
        match (entry.name().map(|n| n.value()), entry.value()) {
            (_, KdlValue::String(s)) if s.contains('\0') => {
                return Err(invalid(name, "null character not allowed"))
            }
            (None, KdlValue::String(s)) => command.push(s.clone()),
            (Some("icon"), KdlValue::String(s)) => icon = Some(s.clone()),
            (Some("app-id"), KdlValue::String(s)) => app_id = Some(s.clone()),
            (Some(other), _) => return Err(invalid(name, format!("unknown property `{other}`"))),
            _ => return Err(invalid(name, "every argument must be a string")),
        }
    }
    if command.is_empty() {
        return Err(invalid(name, "a command is expected"));
    }
    if command[0].trim().is_empty() {
        return Err(invalid(name, "a command is expected"));
    }
    Ok(Launcher {
        command,
        icon,
        app_id,
        drawer: None,
    })
}

/// An icon of the desktop: `icon "prog" "arg" icon="…" app-id="…" x=… y=…`.
///
/// Read from the `icons` block of `state.kdl` only (see `state.rs`):
/// desktop icons are not part of the user's configuration. Same shape as
/// [`parse_launcher`], plus the `x` and `y` position properties; the
/// inverse (writing) is `desktop_icon_line` (`edit.rs`).
pub(crate) fn parse_desktop_icon(node: &KdlNode) -> Result<DesktopIcon, ConfigError> {
    let name = node.name().value();
    if name != "icon" {
        return Err(invalid(name, "only `icon` is allowed in `icons`"));
    }
    let mut icon = DesktopIcon::default();
    for entry in node.entries() {
        match (entry.name().map(|n| n.value()), entry.value()) {
            (_, KdlValue::String(s)) if s.contains('\0') => {
                return Err(invalid(name, "null character not allowed"))
            }
            (None, KdlValue::String(s)) => icon.command.push(s.clone()),
            (Some("icon"), KdlValue::String(s)) => icon.icon = Some(s.clone()),
            (Some("app-id"), KdlValue::String(s)) => icon.app_id = Some(s.clone()),
            (Some("x"), KdlValue::Integer(i)) => icon.x = *i as i32,
            (Some("y"), KdlValue::Integer(i)) => icon.y = *i as i32,
            (Some(other), _) => return Err(invalid(name, format!("unknown property `{other}`"))),
            _ => return Err(invalid(name, "every argument must be a string")),
        }
    }
    if icon.command.is_empty() || icon.command[0].trim().is_empty() {
        return Err(invalid(name, "a command is expected"));
    }
    Ok(icon)
}

/// `output "DP-1" { scale 2; mode "2560x1440@59.95"; transform "90";
/// position x=0 y=0; }`
///
/// The scale factor enlarges the whole display for high-density (HiDPI)
/// screens; it is limited to 1.0–4.0 and can be written as an integer
/// (`2`) or a decimal (`1.5`). The position places the screen in the
/// space shared by all screens, in points (pixels divided by the scale
/// factor).
fn parse_output(node: &KdlNode) -> Result<OutputConfig, ConfigError> {
    // Step 1: the output name, the single mandatory argument.
    let [entry] = node.entries() else {
        return Err(invalid(
            "output",
            "an output name is expected: output \"eDP-1\" { … }",
        ));
    };
    let KdlValue::String(name) = entry.value() else {
        return Err(invalid("output", "the output name must be a string"));
    };
    let mut out = OutputConfig {
        name: name.clone(),
        scale: None,
        mode: None,
        transform: None,
        position: None,
    };
    // Step 2: the settings, one child each.
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        match child.name().value() {
            "scale" => {
                let scale = match child.entries().first().map(|e| e.value()) {
                    Some(KdlValue::Float(f)) => *f,
                    Some(KdlValue::Integer(i)) => *i as f64,
                    _ => return Err(invalid("scale", "a number is expected")),
                };
                if !(1.0..=4.0).contains(&scale) {
                    return Err(invalid("scale", "value expected between 1.0 and 4.0"));
                }
                out.scale = Some(scale);
            }
            // `.parse()` calls the `FromStr` implementation (the target
            // type is inferred from the field); `map_err` puts its message
            // into a `ConfigError` that names the node.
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
            // `position x=… y=…`: two integer properties, in any order.
            // `i32::try_from` fails (→ `None`) for a value outside the
            // range of an `i32`. Other entries are ignored.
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
                    return Err(invalid("position", "position x=… y=… expected"));
                };
                out.position = Some((x, y));
            }
            other => return Err(invalid(other, "unknown output setting")),
        }
    }
    Ok(out)
}

/// A shortcut of the `binds` block: `"Super+Q" { close; }`.
///
/// The node name is the key combination; its single child is the
/// action. `let [action] = actions else { … }` checks that there is
/// exactly one child and names it in a single statement.
fn parse_bind(node: &KdlNode) -> Result<Bind, ConfigError> {
    let combo = node.name().value();
    let (mods, key) = parse_combo(combo)?;

    let actions = node.children().map(|c| c.nodes()).unwrap_or_default();
    let [action] = actions else {
        return Err(invalid(combo, "exactly one action is expected"));
    };

    let action = parse_action(action, combo)?;

    Ok(Bind { mods, key, action })
}

/// `hot-corners { delay 250; top-left { workspace-previous; } … }`
///
/// `delay` is handled separately (then `continue` moves on to the next
/// child); any other child must be a corner name, whose position in
/// `HotCorners::NAMES` gives the slot in the `actions` array.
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
                "unknown corner: top-left, top-right, bottom-left, bottom-right or delay",
            ));
        };
        let actions = child.children().map(|c| c.nodes()).unwrap_or_default();
        let [action] = actions else {
            return Err(invalid(name, "exactly one action is expected"));
        };
        hc.actions[corner] = Some(parse_action(action, name)?);
    }
    Ok(hc)
}

/// `app "id" { … }`: attributes of one application. A flag written alone
/// (`keep-on-top`) means `#true`; `keep-on-top #false` is accepted too.
fn parse_app(node: &KdlNode) -> Result<AppAttributes, ConfigError> {
    let id = single_string(node)?;
    if id.trim().is_empty() {
        return Err(invalid("app", "empty application identifier"));
    }
    let mut a = AppAttributes {
        id,
        ..Default::default()
    };
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let name = child.name().value();
        // A flag: no argument, or a single boolean.
        let flag = || -> Result<bool, ConfigError> {
            if child.entries().is_empty() {
                Ok(true)
            } else {
                single_bool(child)
            }
        };
        match name {
            "no-titlebar" => a.no_titlebar = flag()?,
            "keep-on-top" => a.keep_on_top = flag()?,
            "keep-at-bottom" => a.keep_at_bottom = flag()?,
            "omnipresent" => a.omnipresent = flag()?,
            "start-miniaturized" => a.start_miniaturized = flag()?,
            "start-maximized" => a.start_maximized = flag()?,
            "skip-window-list" => a.skip_window_list = flag()?,
            "no-appicon" => a.no_appicon = flag()?,
            "no-close-button" => a.no_close_button = flag()?,
            "no-miniaturize-button" => a.no_miniaturize_button = flag()?,
            "no-titlebar-buttons" => a.no_titlebar_buttons = flag()?,
            "no-resizebar" => a.no_resizebar = flag()?,
            "start-hidden" => a.start_hidden = flag()?,
            "skip-focus" => a.skip_focus = flag()?,
            "full-maximize" => a.full_maximize = flag()?,
            "emulate-app-icon" => a.emulate_app_icon = flag()?,
            "workspace" => a.workspace = Some(single_int(child, 1, 64)? as usize - 1),
            "icon" => a.icon = Some(single_string(child)?),
            other => {
                return Err(invalid(
                    other,
                    "unknown attribute: no-titlebar, keep-on-top, keep-at-bottom, omnipresent, \
                     workspace, start-miniaturized, start-maximized, skip-window-list, \
                     no-appicon, no-close-button, no-miniaturize-button, no-titlebar-buttons, \
                     no-resizebar, start-hidden, skip-focus, full-maximize, emulate-app-icon \
                     or icon",
                ))
            }
        }
    }
    if a.keep_on_top && a.keep_at_bottom {
        return Err(invalid(
            "app",
            "keep-on-top and keep-at-bottom do not go together",
        ));
    }
    Ok(a)
}

/// Single boolean argument of a node: `#true` or `#false` (KDL 2 syntax).
fn single_bool(node: &KdlNode) -> Result<bool, ConfigError> {
    match node.entries() {
        [e] if e.name().is_none() => match e.value() {
            KdlValue::Bool(b) => Ok(*b),
            _ => Err(invalid(node.name().value(), "#true or #false expected")),
        },
        _ => Err(invalid(node.name().value(), "#true or #false expected")),
    }
}

/// Action described by a node (`terminal`, `spawn "cmd"`…); `context`
/// names the parent node in error messages.
///
/// Shared by the shortcuts, the menu and the hot corners. Workspace
/// numbers are written starting from 1 in the file (more natural for the
/// user) and stored starting from 0 (array index), hence the `- 1`. The
/// whole `match` is wrapped in `Ok(…)`; the error arm leaves early
/// through `return`.
fn parse_action(action: &KdlNode, context: &str) -> Result<Action, ConfigError> {
    Ok(match action.name().value() {
        "terminal" => Action::Terminal,
        "close" => Action::Close,
        "quit" => Action::Quit,
        "maximize" => Action::Maximize,
        "maximize-vertical" => Action::MaximizeVertical,
        "maximize-horizontal" => Action::MaximizeHorizontal,
        "move-resize" => Action::MoveResize,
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
        // The `|e: String|` annotation states the error type of `parse`,
        // which the compiler cannot infer on its own here.
        "snap" => {
            let zone = single_string(action)?;
            Action::Snap(zone.parse().map_err(|e: String| invalid(context, e))?)
        }
        "restore" => Action::Restore,
        "suspend" => Action::Suspend,
        "hibernate" => Action::Hibernate,
        "reboot" => Action::Reboot,
        "power-off" => Action::PowerOff,
        other => return Err(invalid(context, format!("unknown action `{other}`"))),
    })
}

/// `workspaces 4` (a count) or `workspaces "Main" "Web" …` (names).
///
/// The form is recognised from the type of the first argument: a single
/// integer gives default names, otherwise strings are expected (read like
/// a command, at least one). In both cases, at most 32 workspaces.
fn parse_workspaces(node: &KdlNode) -> Result<Vec<String>, ConfigError> {
    let name = node.name().value();
    if let [entry] = node.entries() {
        if let KdlValue::Integer(_) = entry.value() {
            return Ok(default_workspaces(single_int(node, 1, 32)? as usize));
        }
    }
    let names = command_args(node)?;
    if names.len() > 32 {
        return Err(invalid(name, "32 workspaces at most"));
    }
    Ok(names)
}

/// Entries of a menu or submenu.
///
/// Recursive: a `submenu` reads its own children through a new call, one
/// level deeper (`depth`). The depth is bounded: the text may come from an
/// untrusted pipe-menu program, and an unbounded recursion would exhaust
/// the stack and kill the process.
/// For `item`, the label serves as context for the action's errors.
fn parse_menu_items(node: &KdlNode, depth: usize) -> Result<Vec<MenuItem>, ConfigError> {
    if depth > MAX_MENU_DEPTH {
        return Err(invalid(
            node.name().value(),
            "menu nested too deeply (16 levels at most)",
        ));
    }
    let mut items = Vec::new();
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let name = child.name().value();
        items.push(match name {
            "item" => {
                let label = single_string(child)?;
                let actions = child.children().map(|c| c.nodes()).unwrap_or_default();
                let [action] = actions else {
                    return Err(invalid(&label, "exactly one action is expected"));
                };
                // `action` is read before `label` is moved into the
                // structure: the order of the fields in the expression
                // matters, because `parse_action` still borrows `label`.
                MenuItem::Action {
                    action: parse_action(action, &label)?,
                    label,
                }
            }
            "submenu" => MenuItem::Submenu {
                label: single_string(child)?,
                items: parse_menu_items(child, depth + 1)?,
            },
            "applications" => MenuItem::Applications,
            "windows" => MenuItem::Windows,
            "workspaces" => MenuItem::Workspaces,
            "themes" => MenuItem::Themes,
            "dockapps" => MenuItem::DockApps,
            "arrange-icons" => MenuItem::ArrangeIcons,
            "iconify-all" => MenuItem::IconifyAll,
            "hide-others" => MenuItem::HideOthers,
            "save-session" => MenuItem::SaveSession,
            "clear-session" => MenuItem::ClearSession,
            "restart" => MenuItem::Restart,
            "exit" => MenuItem::Exit,
            "power" => MenuItem::Power,
            // `pipe "Label" "program" "args"… format="plmenu"|"kdl"`.
            "pipe" => {
                let mut words = child
                    .entries()
                    .iter()
                    .filter(|e| e.name().is_none())
                    .map(|e| match e.value() {
                        KdlValue::String(s) => Ok(s.clone()),
                        _ => Err(invalid("pipe", "every argument must be a string")),
                    })
                    .collect::<Result<Vec<String>, ConfigError>>()?
                    .into_iter();
                let label = words
                    .next()
                    .ok_or_else(|| invalid("pipe", "a label is expected"))?;
                let command: Vec<String> = words.collect();
                if command.first().is_none_or(|c| c.trim().is_empty()) {
                    return Err(invalid(&label, "a command is expected"));
                }
                let format = match child.get("format").map(|v| v.as_string()) {
                    None | Some(Some("plmenu")) => PipeFormat::Plmenu,
                    Some(Some("kdl")) => PipeFormat::Kdl,
                    _ => return Err(invalid(&label, "format=\"plmenu\" or \"kdl\" expected")),
                };
                MenuItem::Pipe {
                    label,
                    command,
                    format,
                }
            }
            other => {
                return Err(invalid(
                    other,
                    "item, submenu, pipe, applications, windows, workspaces, themes, power… expected in a menu",
                ))
            }
        });
    }
    Ok(items)
}

/// Deepest menu nesting accepted. The root menu plus its submenus: a
/// window-manager menu never goes deeper, and the bound keeps a hostile
/// pipe-menu output from exhausting the stack.
const MAX_MENU_DEPTH: usize = 16;

/// Menu items written as inside a `menu` block (the output of a pipe
/// menu in the `kdl` format): `item "Label" { spawn "cmd"; }` lines,
/// `submenu`, and the other menu nodes.
///
/// Before handing the text to the KDL parser (which also recurses per
/// nesting level), the nesting itself is bounded by [`nesting_depth`]:
/// the KDL parser's own recursion is then bounded in turn.
pub fn parse_menu_fragment(text: &str) -> Result<Vec<MenuItem>, ConfigError> {
    if nesting_depth(text) > MAX_MENU_DEPTH {
        return Err(invalid(
            "pipe",
            "menu nested too deeply (16 levels at most)",
        ));
    }
    let doc: KdlDocument = format!("menu \"pipe\" {{\n{text}\n}}").parse()?;
    match doc.nodes().first() {
        Some(node) => parse_menu_items(node, 0),
        None => Ok(Vec::new()),
    }
}

/// Deepest `{` nesting of `text`, read as KDL v2 so that braces inside
/// strings and comments do not count: an **upper bound** of how deep the
/// KDL parser will recurse (children blocks are its only nesting).
///
/// The bound must hold for any input the parser accepts, hostile ones
/// included: a lexer that mistook where a string ends would let braces
/// through uncounted. Every KDL v2 string form is therefore recognized —
/// quoted with escapes (`"a\"b"`), multi-line (`"""…"""`), raw with any
/// number of `#` (`#"…"#`, `##"…"##`, where `\` escapes nothing) and raw
/// multi-line — as well as `//` and nested `/* */` comments. Where the
/// lexer is unsure (an unterminated string), it errs on counting, never on
/// skipping. The `nesting_bound_is_sound` test checks the bound against
/// the real parser on generated inputs.
fn nesting_depth(text: &str) -> usize {
    let b = text.as_bytes();
    let (mut i, mut depth, mut max) = (0usize, 0usize, 0usize);
    // Position just after the end of the string starting at `i` (on its
    // opening `"`), or `None` when it never ends; `hashes` is the number
    // of `#` before a raw string, `raw` whether escapes are disabled.
    let string_end = |i: usize, hashes: usize, raw: bool| -> Option<usize> {
        let multi = b[i..].starts_with(b"\"\"\"");
        let quote: &[u8] = if multi { b"\"\"\"" } else { b"\"" };
        let mut j = i + quote.len();
        while j < b.len() {
            if !raw && b[j] == b'\\' {
                j += 2;
                continue;
            }
            if b[j..].starts_with(quote)
                && b[j + quote.len()..]
                    .iter()
                    .take(hashes)
                    .filter(|&&c| c == b'#')
                    .count()
                    == hashes
            {
                return Some(j + quote.len() + hashes);
            }
            j += 1;
        }
        None
    };
    while i < b.len() {
        match b[i] {
            b'"' => match string_end(i, 0, false) {
                Some(end) => i = end,
                // Unterminated: the rest is not counted as a string.
                None => i += 1,
            },
            b'#' => {
                let hashes = b[i..].iter().take_while(|&&c| c == b'#').count();
                let quote = i + hashes;
                match (b.get(quote) == Some(&b'"'))
                    .then(|| string_end(quote, hashes, true))
                    .flatten()
                {
                    Some(end) => i = end,
                    // A keyword (`#true`), or an unterminated raw string.
                    None => i += hashes,
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                // Nested block comment; unterminated: counted as text.
                let (mut j, mut level) = (i + 2, 1usize);
                while j < b.len() && level > 0 {
                    if b[j..].starts_with(b"/*") {
                        level += 1;
                        j += 2;
                    } else if b[j..].starts_with(b"*/") {
                        level -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                i = if level == 0 { j } else { i + 2 };
            }
            b'{' => {
                depth += 1;
                max = max.max(depth);
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    max
}

/// Splits `Super+Shift+E` into modifiers and key.
///
/// The key is the last element; the previous ones are modifiers,
/// recognised case-insensitively and under their common or X11 names
/// (`Mod4` = Super, `Mod1` = Alt). The key is kept as is: it is an XKB
/// keysym name, resolved later by the compositor.
pub fn parse_combo(combo: &str) -> Result<(Modifiers, String), ConfigError> {
    let mut parts: Vec<&str> = combo.split('+').map(str::trim).collect();
    let key = parts.pop().filter(|k| !k.is_empty());
    let Some(key) = key else {
        return Err(invalid(combo, "missing key"));
    };

    let mut mods = Modifiers::default();
    for m in parts {
        match m.to_ascii_lowercase().as_str() {
            "super" | "mod4" | "logo" => mods.logo = true,
            "ctrl" | "control" => mods.ctrl = true,
            "alt" | "mod1" => mods.alt = true,
            "shift" => mods.shift = true,
            _ => return Err(invalid(combo, format!("unknown modifier `{m}`"))),
        }
    }
    Ok((mods, key.to_owned()))
}

// Configuration parsing tests. `#[cfg(test)]`: module compiled only by
// `cargo test`. Each `#[test]` function runs in isolation; `unwrap()`
// there makes the test fail if parsing fails, and `is_err()` conversely
// checks that a faulty configuration is rejected. The KDL texts are raw
// strings `r#"…"#`, in which quotes need no escaping.
#[cfg(test)]
mod tests {
    use super::*;

    /// A launcher named after its program matches the reverse-DNS app_id
    /// of its windows, in either order and whatever the case; a mere
    /// common ending does not.
    #[test]
    fn app_ids_match_reverse_dns() {
        assert!(app_ids_match("foot", "foot"));
        assert!(app_ids_match("Firefox", "firefox"));
        assert!(app_ids_match("konsole", "org.kde.konsole"));
        assert!(app_ids_match("org.kde.konsole", "konsole"));
        assert!(app_ids_match("nautilus", "org.gnome.Nautilus"));
        assert!(app_ids_match("org.kde.konsole", "ORG.KDE.KONSOLE"));
        // Not after a dot: another application.
        assert!(!app_ids_match("sole", "org.kde.konsole"));
        assert!(!app_ids_match("konsole", "org.kde.yakonsole"));
        // A different prefix is not enough either.
        assert!(!app_ids_match("org.kde.konsole", "org.kde.dolphin"));
        // Empty identifiers never match, not even each other.
        assert!(!app_ids_match("", ""));
        assert!(!app_ids_match("", "org.kde.konsole"));
        assert!(!app_ids_match(".konsole", ""));
        // A lone dot before the name is not a reverse-DNS id.
        assert!(!app_ids_match(".konsole", "konsole"));
        // Non-ASCII characters do not panic.
        assert!(app_ids_match("org.exemple.éditeur", "éditeur"));
        assert!(!app_ids_match("é", "aé"));
    }

    /// The launcher of `konsole` (no `app-id`) is linked to the window
    /// announced as `org.kde.konsole`.
    #[test]
    fn launcher_matches_reverse_dns_window() {
        let l = Launcher {
            command: vec!["/usr/bin/konsole".into()],
            ..Default::default()
        };
        assert_eq!(l.window_id(), "konsole");
        assert!(app_ids_match(&l.window_id(), "org.kde.konsole"));
    }

    #[test]
    fn startup_terminal_setting() {
        assert!(Config::parse("").unwrap().startup_terminal);
        assert!(
            !Config::parse("startup-terminal #false")
                .unwrap()
                .startup_terminal
        );
        assert!(Config::parse("startup-terminal 1").is_err());
    }

    #[test]
    fn side_resize_setting() {
        assert!(Config::parse("").unwrap().side_resize);
        assert!(!Config::parse("side-resize #false").unwrap().side_resize);
    }

    #[test]
    fn app_blocks() {
        let c = Config::parse(
            r#"app "Firefox" { keep-on-top; workspace 2; skip-window-list #true; }
               app "foot" { no-titlebar; icon "utilities-terminal"; }
               app "foot" { omnipresent; }"#,
        )
        .unwrap();
        let ff = c.app_attributes(["firefox"]).unwrap();
        assert!(ff.keep_on_top && ff.skip_window_list && !ff.no_titlebar);
        assert_eq!(ff.workspace, Some(1));
        // The second block for foot replaces the first.
        let foot = c.app_attributes(["", "FOOT"]).unwrap();
        assert!(foot.omnipresent && !foot.no_titlebar && foot.icon.is_none());
        assert_eq!(Config::parse(&ff.to_kdl()).unwrap().apps[0], *ff);
        assert!(Config::parse(r#"app "x" { keep-on-top; keep-at-bottom; }"#).is_err());
        assert!(Config::parse(r#"app "x" { workspace 0; }"#).is_err());
        assert!(Config::parse(r#"app "x" { flying; }"#).is_err());
        assert!(Config::parse(r#"app "" { omnipresent; }"#).is_err());
    }

    /// The new Window Maker flags: parsed as bare nodes or `#true`, all
    /// round-tripped through `to_kdl`, and written back under Window
    /// Maker's names by the export.
    #[test]
    fn wmaker_attribute_flags() {
        let c = Config::parse(
            r#"app "Xyz" {
                 no-close-button; no-miniaturize-button; no-titlebar-buttons;
                 no-resizebar; start-hidden; skip-focus; full-maximize;
                 emulate-app-icon;
               }"#,
        )
        .unwrap();
        let a = c.app_attributes(["xyz"]).unwrap();
        assert!(
            a.no_close_button
                && a.no_miniaturize_button
                && a.no_titlebar_buttons
                && a.no_resizebar
                && a.start_hidden
                && a.skip_focus
                && a.full_maximize
                && a.emulate_app_icon
        );
        assert_eq!(Config::parse(&a.to_kdl()).unwrap().apps[0], *a);
        // With an explicit `#false`, the flag is stored as false.
        let c = Config::parse(r#"app "Xyz" { no-resizebar #false; }"#).unwrap();
        assert!(!c.app_attributes(["xyz"]).unwrap().no_resizebar);
    }

    /// The embedded configuration parses without error (otherwise
    /// `Config::default()` would panic at startup) and allows quitting.
    #[test]
    fn default_config_parses() {
        let c = Config::default();
        // No terminal written: the first installed one is used.
        assert!(c.terminal.is_empty());
        assert!(c.binds.iter().any(|b| b.action == Action::Quit));
    }

    #[test]
    fn terminal_choice() {
        let only = |names: &'static [&'static str]| move |p: &str| names.contains(&p);
        let auto = Config::parse("").unwrap();
        // Nothing configured: the first installed of the list.
        let t = auto.terminal_with(only(&["xterm", "konsole"]), None);
        assert_eq!(t.command, ["konsole"]);
        assert_eq!(t.running(["htop".to_owned()]), ["konsole", "-e", "htop"]);
        let t = auto.terminal_with(only(&["foot"]), None);
        assert_eq!(t.running(["htop".to_owned()]), ["foot", "htop"]);
        // $TERMINAL first when installed; unknown ones take -e.
        let t = auto.terminal_with(only(&["foot", "st"]), Some("st".into()));
        assert_eq!(t.running(["htop".to_owned()]), ["st", "-e", "htop"]);
        let t = auto.terminal_with(only(&["foot"]), Some("missing".into()));
        assert_eq!(t.command, ["foot"]);
        // Nothing installed: xterm, to show up as a failed launch.
        assert_eq!(auto.terminal_with(only(&[]), None).command, ["xterm"]);
        // Configured and installed: as written, no flag added.
        let c = Config::parse(r#"terminal "alacritty" "-e""#).unwrap();
        let t = c.terminal_with(only(&["alacritty", "foot"]), None);
        assert_eq!(t.running(["htop".to_owned()]), ["alacritty", "-e", "htop"]);
        // Configured but not installed (wrong case): an installed one.
        let c = Config::parse(r#"terminal "Konsole""#).unwrap();
        assert_eq!(
            c.terminal_with(only(&["konsole"]), None).command,
            ["konsole"]
        );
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

    /// Dock (launchers and dock-apps kept apart), then outputs: integer
    /// or decimal scale, mode with or without refresh rate, rotation,
    /// position, and rejection of malformed values.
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

    /// Duplicate root blocks (`output`, `dock`, `binds`): the last one
    /// wins, like the block the preferences edit — otherwise an applied
    /// setting would seem to have no effect.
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
        // A single setting per screen, and it is the last one.
        assert_eq!(c.outputs.len(), 1);
        assert_eq!(c.output_scale("DP-1"), Some(2.0));
        // The second `dock` block replaced the first one.
        assert_eq!(c.dock.len(), 1);
        assert_eq!(c.dock[0].command, vec!["firefox"]);
        assert_eq!(c.dockapps, vec![vec!["waystep-clock".to_owned()]]);
        // The duplicated combination appears only once, with the action
        // of the last block; the other combination is kept.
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
        // Default values: libxkbcommon decides the layout.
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

    /// The default menu written in Rust (`Menu::default`) and the one in
    /// the embedded configuration must stay identical. Also checks a
    /// custom menu with a submenu, and the rejections (entry without an
    /// action, unknown node, menu without a title).
    /// Power actions in shortcuts and the menu, the `power` menu node,
    /// and `menu-icons` (on unless turned off).
    #[test]
    fn power_actions_and_menu_icons() {
        let c = Config::parse(
            r#"
            binds {
                "XF86Sleep" { suspend; }
                "Super+Shift+H" { hibernate; }
                "Super+Shift+R" { reboot; }
                "Super+Shift+P" { power-off; }
            }
            menu "Root" {
                item "Off" { power-off; }
                power
            }
            "#,
        )
        .unwrap();
        let actions: Vec<_> = c.binds.iter().map(|b| b.action.clone()).collect();
        assert_eq!(
            actions,
            [
                Action::Suspend,
                Action::Hibernate,
                Action::Reboot,
                Action::PowerOff
            ]
        );
        assert_eq!(
            c.menu.items,
            [
                MenuItem::Action {
                    label: "Off".into(),
                    action: Action::PowerOff
                },
                MenuItem::Power
            ]
        );
        assert!(Menu::default().items.contains(&MenuItem::Power));
        assert!(c.menu_icons);
        assert!(!Config::parse("menu-icons #false").unwrap().menu_icons);
        assert!(Config::parse("menu-icons 1").is_err());
    }

    #[test]
    fn root_menu() {
        assert_eq!(Config::parse("").unwrap().menu, Menu::default());
        // The embedded configuration describes the default menu.
        assert_eq!(Config::default().menu, Menu::default());
        let c = Config::parse(
            r#"
            menu "Root" {
                item "Browser" { spawn "firefox" "--new-window"; }
                submenu "Tools" {
                    item "Monitor" { spawn "foot" "htop"; }
                    windows
                }
                applications
            }
            "#,
        )
        .unwrap();
        assert_eq!(c.menu.title, "Root");
        assert_eq!(
            c.menu.items,
            [
                MenuItem::Action {
                    label: "Browser".into(),
                    action: Action::Spawn(vec!["firefox".into(), "--new-window".into()]),
                },
                MenuItem::Submenu {
                    label: "Tools".into(),
                    items: vec![
                        MenuItem::Action {
                            label: "Monitor".into(),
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

    /// Workspaces (count or names, number 1 → index 0 in the actions),
    /// then, in the same test, the boolean and numeric behaviour settings
    /// and the hot corners.
    #[test]
    fn workspaces() {
        assert_eq!(Config::parse("").unwrap().workspaces.len(), 4);
        assert_eq!(Config::parse("").unwrap().workspaces[0], "Workspace 1");
        assert_eq!(
            Config::parse("workspaces 2").unwrap().workspaces,
            ["Workspace 1", "Workspace 2"]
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

    /// Wallpapers: with or without a workspace number, replacement of a
    /// scope (last wins), rejection of anything malformed, and lookup by
    /// `backdrop_of` (the workspace entry in front of the global one).
    /// Pipe menus: label, command, format; the KDL fragment parser.
    #[test]
    fn pipe_menus() {
        let c = Config::parse(
            r#"menu "M" {
                pipe "Recent" "recent-files" "--plmenu"
                pipe "Mine" "sh" "-c" "echo" format="kdl"
            }"#,
        )
        .unwrap();
        assert_eq!(
            c.menu.items,
            [
                MenuItem::Pipe {
                    label: "Recent".into(),
                    command: vec!["recent-files".into(), "--plmenu".into()],
                    format: PipeFormat::Plmenu,
                },
                MenuItem::Pipe {
                    label: "Mine".into(),
                    command: vec!["sh".into(), "-c".into(), "echo".into()],
                    format: PipeFormat::Kdl,
                },
            ]
        );
        assert!(Config::parse(r#"menu "M" { pipe "Nothing"; }"#).is_err());
        assert!(Config::parse(r#"menu "M" { pipe "X" "y" format="xml"; }"#).is_err());
        let items = parse_menu_fragment(r#"item "A" { spawn "a"; }"#).unwrap();
        assert_eq!(items.len(), 1);
    }

    /// A pipe-menu output nested more than 16 levels is refused before
    /// the KDL parser sees it: its own recursion is bounded in turn.
    #[test]
    fn menu_fragment_too_deeply_nested_is_refused() {
        // 15 submenus plus the item's braces: at the limit, legal.
        let deep = format!(
            "{}item \"leaf\" {{ spawn \"x\"; }}{}",
            "submenu \"s\" {\n".repeat(15),
            "}\n".repeat(15)
        );
        assert!(parse_menu_fragment(&deep).is_ok());
        // One more level: refused, with the bound in the message.
        let deeper = format!(
            "{}item \"leaf\" {{ spawn \"x\"; }}{}",
            "submenu \"s\" {\n".repeat(16),
            "}\n".repeat(16)
        );
        let err = parse_menu_fragment(&deeper).unwrap_err();
        assert!(err.to_string().contains("nested too deeply"), "{err}");
    }

    /// `nesting_depth` skips braces inside every KDL string form and
    /// comment, and counts the others.
    #[test]
    fn nesting_depth_reads_strings_and_comments() {
        assert_eq!(nesting_depth("a { b { } }"), 2);
        assert_eq!(nesting_depth(r#"item "a { b" // { {"#), 0);
        assert_eq!(nesting_depth(r#"a "x \" {" { }"#), 1);
        // Raw strings: `\` escapes nothing, so `#"\"#` ends right there
        // and the braces after it count (the bypass of the first version).
        assert_eq!(nesting_depth("a #\"\\\"# { b { } }"), 2);
        assert_eq!(nesting_depth(r###"a ##"x "# {"## { }"###), 1);
        assert_eq!(nesting_depth("a \"\"\"\n{ \" {\n\"\"\" { }"), 1);
        assert_eq!(nesting_depth("/* { /* { */ { */ a { }"), 1);
        assert_eq!(nesting_depth("a #true { }"), 1);
        assert_eq!(nesting_depth(""), 0);
    }

    /// Depth of the children blocks of a parsed document.
    fn tree_depth(doc: &KdlDocument) -> usize {
        doc.nodes()
            .iter()
            .map(|n| n.children().map_or(0, |c| 1 + tree_depth(c)))
            .max()
            .unwrap_or(0)
    }

    /// Soundness of the pre-check: on generated inputs mixing every
    /// string form, escapes, comments and braces, whenever the real KDL
    /// parser accepts the text, its tree is never deeper than what
    /// `nesting_depth` measured. A lexer mistake (a string believed to
    /// last longer than it does) would show up here as a deeper tree.
    #[test]
    fn nesting_bound_is_sound() {
        const PIECES: &[&str] = &[
            "a",
            " ",
            "\n",
            "{",
            "}",
            ";",
            "\"",
            "\\",
            "#",
            "##",
            "/",
            "*",
            "x {",
            "}\n",
            "\"\"\"",
            "#\"",
            "\"#",
            "//",
            "/*",
            "*/",
            "#true",
            // Whole tokens the parser accepts, so that strings and
            // comments appear complete often enough.
            "#\"\\\"#",
            "\"\\\"\"",
            "##\"\"#\"##",
            "\"x\"",
            "/* { */",
            "#\"\"\"\n{\n\"\"\"#",
        ];
        // A small deterministic generator (xorshift): reproducible runs.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut accepted = 0;
        for _ in 0..60_000 {
            let len = 1 + next() as usize % 24;
            let text: String = (0..len)
                .map(|_| PIECES[next() as usize % PIECES.len()])
                .collect();
            if let Ok(doc) = text.parse::<KdlDocument>() {
                accepted += 1;
                assert!(
                    tree_depth(&doc) <= nesting_depth(&text),
                    "depth {} > bound {} for {text:?}",
                    tree_depth(&doc),
                    nesting_depth(&text)
                );
            }
        }
        // The generator must reach the parser, or the test proves nothing.
        assert!(accepted > 1_000, "only {accepted} inputs parsed");
    }

    /// The bypass of the first version: a raw string ending in `\`, then
    /// thousands of levels without any quote. Refused before parsing (on a
    /// small stack, an overflow would abort the whole test process).
    #[test]
    fn raw_string_cannot_hide_nesting() {
        let n = 100_000;
        let text = format!(
            "item #\"\\\"#\n{}item leaf {{ spawn x; }}\n{}",
            "submenu s {\n".repeat(n),
            "}\n".repeat(n)
        );
        let refused = std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || parse_menu_fragment(&text).is_err())
            .unwrap()
            .join()
            .unwrap();
        assert!(refused);
    }

    #[test]
    fn double_click_and_animation() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.double_click_delay, 400);
        assert_eq!(c.workspace_animation, WorkspaceAnimation::None);
        let c = Config::parse("double-click-delay 250\nworkspace-animation \"slide\"").unwrap();
        assert_eq!(c.double_click_delay, 250);
        assert_eq!(c.workspace_animation, WorkspaceAnimation::Slide);
        assert!(Config::parse("double-click-delay 50").is_err());
        assert!(Config::parse("workspace-animation \"zoom\"").is_err());
        assert_eq!(Config::default().background, Background::Gradient);
        let c = Config::parse("background \"plain\"").unwrap();
        assert_eq!(c.background, Background::Plain);
        assert!(Config::parse("background \"photo\"").is_err());
    }

    #[test]
    fn backdrops() {
        assert!(Config::parse("").unwrap().backdrops.is_empty());
        let c = Config::parse(
            r#"backdrop "/global.png"
               backdrop 1 "/first.png"
               backdrop 2 "/second.png""#,
        )
        .unwrap();
        assert_eq!(
            c.backdrops,
            [
                Backdrop {
                    workspace: None,
                    path: "/global.png".into()
                },
                Backdrop {
                    workspace: Some(0),
                    path: "/first.png".into()
                },
                Backdrop {
                    workspace: Some(1),
                    path: "/second.png".into()
                }
            ]
        );
        assert_eq!(c.backdrop_of(0), Some("/first.png"));
        assert_eq!(c.backdrop_of(1), Some("/second.png"));
        assert_eq!(c.backdrop_of(2), Some("/global.png"));
        // A second setting for the same workspace replaces the first.
        let c = Config::parse(r#"backdrop 1 "a.png"; backdrop 1 "b.png""#).unwrap();
        assert_eq!(c.backdrops.len(), 1);
        assert_eq!(c.backdrop_of(0), Some("b.png"));
        // Out of range, wrong types, empty paths: refused.
        assert!(Config::parse(r#"backdrop 65 "x.png""#).is_err());
        assert!(Config::parse(r#"backdrop 0 "x.png""#).is_err());
        assert!(Config::parse(r#"backdrop "a" "b.png""#).is_err());
        assert!(Config::parse(r#"backdrop 1"#).is_err());
        assert!(Config::parse(r#"backdrop 1 """#).is_err());
        assert!(Config::parse(r#"backdrop"#).is_err());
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

    /// Each kind of error lands in the right `ConfigError` variant.
    /// `matches!(…, Err(ConfigError::Invalid { .. }))` tests the variant
    /// without looking at its fields (`..`).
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
