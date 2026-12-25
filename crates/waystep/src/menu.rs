// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep menus: root menu (right click on the desktop), window list
//! (middle click) and window menu (right click on the title bar).
//!
//! As in Window Maker, the menu opens under the pointer; an entry is chosen
//! by releasing the button over it (drag) or by a click. Submenus open on
//! hover. Keyboard: arrows, Enter, Escape.
//!
//! # Role in the whole
//!
//! This module describes menus (types [`Menu`], [`Entry`], [`Command`]),
//! builds them from the configuration and the current state (windows,
//! workspaces, dock), manages their stack on screen and runs the chosen
//! command. It draws nothing: `render.rs` asks each open menu for its view
//! ([`OpenMenu::view`]) and hands it to `waystep_render::menu`. Events come
//! from `input.rs` (pointer, wheel, keyboard) through the `menu_*` methods
//! of `Waystep`.
//!
//! Open menus form a stack `state.menus`: index 0 for the starting menu,
//! then one submenu per level (the "depth"). Opening a submenu truncates the
//! stack at the parent's level then pushes the new menu; there are never
//! two submenus open at the same level.
//!
//! A menu's contents are frozen when it opens (window list,
//! applications…): a window closed in the meantime stays in the menu, hence
//! the `alive()` checks before acting on it.
//!
//! # Notions found here
//!
//! - `enum` with data (sum type): [`Command`] says what an entry does, and a
//!   `match` on its value runs it.
//! - `#[derive(Debug, Clone, …)]`: attribute asking the compiler to write
//!   the debug formatting, copying and comparison itself.
//! - `impl Waystep { … }` spread over several modules: in Rust, a type's
//!   methods can be defined in several files of the same crate; these ones
//!   concern menus.
//! - calloop timer: calloop is Waystep's event loop; a "source" is
//!   registered in it with a closure called on every expiry.
//! - Wayland serial: an increasing number the compositor attaches to
//!   events, so that client requests can refer to them.

use smithay::{
    desktop::Window,
    reexports::wayland_server::Resource,
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};
use waystep_config::{Action, MenuItem, SnapZone};
use waystep_render::{MenuEntryView, MenuIcon, MenuView, ScrollArrow};

use crate::{
    apps,
    i18n::{tr, workspace_name},
    shell::{title_and_app_id, window_data, Cached},
    Waystep,
};

/// Window menu operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
///
/// `Copy` allows duplicating the value by a plain bit copy (it owns no
/// resource); `PartialEq, Eq` allow `==`.
pub enum WindowOp {
    Maximize,
    MaximizeVertical,
    MaximizeHorizontal,
    MoveResize,
    Fullscreen,
    Miniaturize,
    Shade,
    Close,
    Kill,
    KeepOnTop,
    KeepAtBottom,
    Omnipresent,
    NoTitlebar,
    SkipWindowList,
    RememberAttributes,
    ForgetAttributes,
}

// Each variant carries what it needs to run later, when the entry is
// chosen. Variants that carry a `Window` keep a copy of it: `Window`
// (Smithay) is a reference-counted shared pointer, copying it does not
// duplicate the window.
/// What an entry does.
#[derive(Debug, Clone)]
pub enum Command {
    Action(Action),
    /// Launches an application (`terminal`: inside the configured terminal).
    Launch {
        exec: Vec<String>,
        terminal: bool,
    },
    /// Gives focus to a window (restores it if it is miniaturized).
    Focus(Window),
    Window(WindowOp, Window),
    /// Snaps a window (`None`: releases it).
    Snap(Window, Option<waystep_config::SnapZone>),
    Workspace(usize),
    MoveToWorkspace(Window, usize),
    /// Launches the application of the dock tile.
    LaunchTile(usize),
    /// Removes the tile from the dock.
    RemoveTile(usize),
    /// Keeps the window's application in the dock.
    KeepInDock(Window),
    /// Action on a running application (identifier of its windows).
    App(crate::appicons::AppOp, String),
    /// Row icons (Clip, drawers).
    RowLaunch(crate::rows::Row, usize),
    RowRemove(crate::rows::Row, usize),
    /// Persistent desktop icons.
    DesktopLaunch(usize),
    DesktopRemove(usize),
    /// Copy a dock tile (or a row icon from the Clip or a drawer) onto
    /// the desktop as a persistent icon.
    DesktopFromTile(usize),
    DesktopFromRow(crate::rows::Row, usize),
    /// Application attracted by the Clip: kept in it.
    RowKeep(usize),
    /// New drawer after the dock tile.
    NewDrawer(usize),
    ToggleDrawer(usize),
    ToggleClipCollapsed,
    ToggleClipAttract,
    /// Settings panel of a dock tile (`waystep-prefs --launcher N`).
    TileSettings(usize),
    /// Workspaces on the fly (`workspaces_edit.rs`).
    AddWorkspace,
    RemoveLastWorkspace,
    RenameWorkspace(usize),
    /// Theme chosen in the menu: applied and saved in the configuration.
    Theme(String),
    /// Dock-app of the "Dock-apps" submenu: added to the dock and started,
    /// or removed from it and stopped (`Waystep::toggle_dockapp`).
    ToggleDockApp(String),
    /// Removes the Window Maker theme layer (`wm-theme` of the
    /// configuration): back to the built-in theme alone.
    WmThemeOff,
    /// Miniaturizes every window of the current workspace (Window
    /// Maker's "Iconify All"): `crate::session`.
    IconifyAll,
    /// Hides every application but the focused one (Window Maker's
    /// "Hide Others"): `crate::session`.
    HideOthers,
    /// Sorts the icons of the miniaturized windows (Window Maker's
    /// "Arrange Icons"): `crate::session`.
    ArrangeIcons,
    /// Writes the session `session.kdl` (running applications, positions,
    /// workspaces): `crate::session`.
    SaveSession,
    /// Deletes the session file: the next launch starts empty.
    ClearSession,
    /// Re-reads the configuration (Wayland's stand-in for Window Maker's
    /// "Restart": the process cannot re-execute itself without cutting
    /// the clients).
    Restart,
    /// Leaves Waystep; `save`: write the session first (the entry comes
    /// from a confirmation submenu, so no dialog is needed).
    Exit {
        save: bool,
    },
}

/// Kind of entry: command to run, submenu (contents already built, opened
/// on hover) or greyed-out entry.
#[derive(Debug, Clone)]
pub enum EntryKind {
    Command(Command),
    Submenu(Menu),
    /// Greyed-out entry ("No windows"…).
    Disabled,
}

/// Menu entry: label (already translated), kind, and the application
/// icon drawn in front of the label (`menu-icons`).
#[derive(Debug, Clone)]
pub struct Entry {
    pub icon: Option<MenuIcon>,
    pub label: String,
    pub kind: EntryKind,
}

impl Entry {
    /// The same entry with `icon` in front of its label.
    fn with_icon(mut self, icon: Option<MenuIcon>) -> Self {
        self.icon = icon;
        self
    }
}

/// Icon of a program started by a menu entry: its file name, matched to an
/// application the way dock tiles are (`/usr/bin/foot` → `foot`).
fn program_icon(program: &str) -> Option<MenuIcon> {
    let name = std::path::Path::new(program).file_name()?.to_str()?;
    (!name.is_empty()).then(|| MenuIcon::App(name.to_owned()))
}

/// Description of a menu: its title and its entries. It is pure data,
/// without a position: [`OpenMenu`] adds what concerns display.
#[derive(Debug, Clone)]
pub struct Menu {
    pub title: String,
    pub entries: Vec<Entry>,
}

/// A menu open on screen. If it is taller than the screen, only `rows` rows
/// are shown, with scroll arrows.
///
/// `rect` is in global logical coordinates. The cache keeps the drawn
/// pixmap; `render.rs` redraws it when the highlighted entry, the scroll
/// position or the scale changes.
pub struct OpenMenu {
    pub menu: Menu,
    pub rect: Rectangle<i32, Logical>,
    pub highlighted: Option<usize>,
    /// First entry shown.
    pub scroll: usize,
    /// Rows shown under the title (arrows included).
    pub rows: usize,
    /// Key: (highlighted entry, scroll, scale).
    pub cache: Option<Cached<(Option<usize>, usize, f64)>>,
}

/// Contents of a row of an open menu.
///
/// Rows are numbered under the title bar, from 0 to `rows - 1`. Depending
/// on the scroll position, the first or last row may be an arrow rather
/// than an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Entry(usize),
    /// Scroll arrow: -1 up, +1 down.
    Scroll(i32),
}

impl OpenMenu {
    /// Open menu with no highlighted entry, scrolled to the top, no cache.
    fn new(menu: Menu, rect: Rectangle<i32, Logical>, rows: usize) -> Self {
        OpenMenu {
            menu,
            rect,
            highlighted: None,
            scroll: 0,
            rows,
            cache: None,
        }
    }

    /// Up arrow?, first entry, number of entries, down arrow?
    ///
    /// Computes the "window" of visible entries. If everything fits, no
    /// arrow. Otherwise an up arrow appears as soon as the menu has been
    /// scrolled, a down arrow as long as entries remain below, and each
    /// arrow takes the place of one entry.
    fn window(&self) -> (bool, usize, usize, bool) {
        let n = self.menu.entries.len();
        if n <= self.rows {
            return (false, 0, n, false);
        }
        let up = self.scroll > 0;
        let mut count = self.rows - usize::from(up);
        let down = self.scroll + count < n;
        if down {
            count -= 1;
        }
        (up, self.scroll, count, down)
    }

    /// Contents of row `row` (0 under the title), or `None` past the last
    /// occupied row. Used for pointer hit-testing.
    pub fn slot(&self, row: usize) -> Option<Slot> {
        let (up, first, count, down) = self.window();
        let mut row = row;
        if up {
            if row == 0 {
                return Some(Slot::Scroll(-1));
            }
            row -= 1;
        }
        if row < count {
            return Some(Slot::Entry(first + row));
        }
        (down && row == count).then_some(Slot::Scroll(1))
    }

    /// Row where entry `i` is shown, if it is.
    pub fn row_of(&self, i: usize) -> Option<usize> {
        let (up, first, count, _) = self.window();
        (first..first + count)
            .contains(&i)
            .then(|| i - first + usize::from(up))
    }

    /// Maximum scroll: the last entry occupies the last row.
    fn max_scroll(&self) -> usize {
        let n = self.menu.entries.len();
        if n <= self.rows {
            0
        } else {
            // At the bottom: only the up arrow, rows - 1 entries.
            n - (self.rows - 1)
        }
    }

    /// Scrolls by `delta` entries; returns true if anything moved.
    pub fn scroll_by(&mut self, delta: i32) -> bool {
        // Computed in signed `i64`: `usize` is unsigned and a negative scroll
        // below zero would overflow.
        let next = (self.scroll as i64 + delta as i64).clamp(0, self.max_scroll() as i64) as usize;
        let changed = next != self.scroll;
        self.scroll = next;
        changed
    }

    /// Scrolls just enough for entry `i` to be visible.
    ///
    /// Used for keyboard navigation. The loop stops if the scroll no longer
    /// moves, which guarantees it terminates even for an index outside the
    /// menu.
    pub fn reveal(&mut self, i: usize) {
        while self.row_of(i).is_none() {
            let (_, first, _, _) = self.window();
            if !self.scroll_by(if i < first { -1 } else { 1 }) {
                break;
            }
        }
    }

    /// View to draw: title, visible rows (arrows included) and highlighted
    /// row. Called by `render.rs` when the menu's cache is stale.
    /// `self.menu.entries[first..first + count]` is a slice: a borrowed view
    /// of part of the vector, without copying.
    pub fn view(&self) -> MenuView {
        let (up, first, count, down) = self.window();
        let mut entries = Vec::with_capacity(self.rows);
        if up {
            entries.push(MenuEntryView::arrow(ScrollArrow::Up));
        }
        entries.extend(
            self.menu.entries[first..first + count]
                .iter()
                .map(entry_view),
        );
        if down {
            entries.push(MenuEntryView::arrow(ScrollArrow::Down));
        }
        MenuView {
            title: self.menu.title.clone(),
            entries,
            highlighted: self.highlighted.and_then(|i| self.row_of(i)),
        }
    }
}

/// View of an entry for `waystep_render`. `matches!` is a macro that tests
/// whether a value matches a pattern, without extracting its contents.
fn entry_view(e: &Entry) -> MenuEntryView {
    MenuEntryView {
        label: e.label.clone(),
        submenu: matches!(e.kind, EntryKind::Submenu(_)),
        disabled: matches!(e.kind, EntryKind::Disabled),
        scroll: None,
        icon: e.icon.clone(),
    }
}

/// View of a whole menu, without scrolling: only used to measure its natural
/// size (see `menu_size`).
fn view(menu: &Menu, highlighted: Option<usize>) -> MenuView {
    MenuView {
        title: menu.title.clone(),
        entries: menu.entries.iter().map(entry_view).collect(),
        highlighted,
    }
}

/// Part of an open menu under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuHit {
    /// Depth (0: the starting menu).
    pub depth: usize,
    /// Entry, or `None` on the title bar or an arrow.
    pub entry: Option<usize>,
    /// Scroll arrow under the pointer (-1 up, +1 down, 0 none).
    pub scroll: i32,
}

/// Entry that runs `command`. `impl Into<String>` accepts anything that
/// converts into a `String` (`&str`, `String`…), which lightens the calls.
fn command(label: impl Into<String>, command: Command) -> Entry {
    Entry {
        icon: None,
        label: label.into(),
        kind: EntryKind::Command(command),
    }
}

/// Checkable entry: "✓" in front when the option is on.
fn toggle(label: &str, on: bool, cmd: Command) -> Entry {
    command(format!("{}{label}", if on { "✓ " } else { "" }), cmd)
}

/// Entries of a window's "Snap" (snap) submenu (current zone greyed out).
fn snap_entries(
    window: &Window,
    current: Option<SnapZone>,
    axis: Option<crate::layout::MaxAxis>,
) -> Vec<Entry> {
    use crate::layout::MaxAxis;
    let zones = [
        ("Left half", SnapZone::Left),
        ("Right half", SnapZone::Right),
        ("Top half", SnapZone::Top),
        ("Bottom half", SnapZone::Bottom),
        ("Top-left quarter", SnapZone::TopLeft),
        ("Top-right quarter", SnapZone::TopRight),
        ("Bottom-left quarter", SnapZone::BottomLeft),
        ("Bottom-right quarter", SnapZone::BottomRight),
    ];
    // Each zone becomes an entry; the zone where the window is already
    // snapped is greyed out. "Unsnap" (release) only appears if it is
    // snapped.
    // First the partial maximizations (Window Maker's "Other
    // maximization"), checked when active; then the snap zones.
    let mut entries: Vec<Entry> = [
        (
            "Maximize vertically",
            MaxAxis::Vertical,
            WindowOp::MaximizeVertical,
        ),
        (
            "Maximize horizontally",
            MaxAxis::Horizontal,
            WindowOp::MaximizeHorizontal,
        ),
    ]
    .into_iter()
    .map(|(label, a, op)| {
        toggle(
            tr(label),
            axis == Some(a),
            Command::Window(op, window.clone()),
        )
    })
    .collect();
    entries.extend(zones.into_iter().map(|(label, zone)| Entry {
        icon: None,
        label: tr(label).into(),
        kind: if current == Some(zone) {
            EntryKind::Disabled
        } else {
            EntryKind::Command(Command::Snap(window.clone(), Some(zone)))
        },
    }));
    if current.is_some() {
        entries.push(command(tr("Unsnap"), Command::Snap(window.clone(), None)));
    }
    entries
}

/// Confirmation submenu of "Exit". Plain data, no state: the same
/// entries every time; writing the session happens if and only if the
/// caller picks "Save session and exit" (`crate::session`).
fn exit_menu() -> Menu {
    Menu {
        title: tr("Exit Waystep?").into(),
        entries: vec![
            command(tr("Save session and exit"), Command::Exit { save: true }),
            command(tr("Exit without saving"), Command::Exit { save: false }),
        ],
    }
}

/// "Power" submenu: suspend and, when the system can (`hibernate`),
/// hibernate at once; reboot and power off each confirmed in a submenu of
/// their own, as leaving Waystep is (a click outside closes the menus
/// without doing anything).
fn power_menu(hibernate: bool) -> Menu {
    let confirm = |label: &str, title: &str, now: &str, action: Action| Entry {
        icon: None,
        label: tr(label).into(),
        kind: EntryKind::Submenu(Menu {
            title: tr(title).into(),
            entries: vec![command(tr(now), Command::Action(action))],
        }),
    };
    let mut entries = vec![command(tr("Suspend"), Command::Action(Action::Suspend))];
    if hibernate {
        entries.push(command(tr("Hibernate"), Command::Action(Action::Hibernate)));
    }
    entries.extend([
        confirm(
            "Reboot",
            "Reboot the computer?",
            "Reboot now",
            Action::Reboot,
        ),
        confirm(
            "Shut Down",
            "Shut down the computer?",
            "Shut down now",
            Action::PowerOff,
        ),
    ]);
    Menu {
        title: tr("Power").into(),
        entries,
    }
}

// `Waystep` methods related to menus. `&self`: a method that reads the
// state; `&mut self`: a method that modifies it. The compiler guarantees
// that no read happens during a modification.
impl Waystep {
    /// True if at least one menu is open: `input.rs` then sends it pointer
    /// and keyboard events first.
    pub fn menu_open(&self) -> bool {
        !self.menus.is_empty()
    }

    /// Root menu according to the configuration.
    pub fn root_menu(&mut self) -> Menu {
        // Pipe menus: their programs run now, in the background; the
        // submenus show the last results meanwhile.
        self.refresh_pipe_menus();
        self.build_root_menu()
    }

    /// The root menu from the configuration and the known pipe menu
    /// results, without starting anything.
    fn build_root_menu(&self) -> Menu {
        Menu {
            title: tr(&self.config.menu.title).into(),
            entries: self.menu_entries(&self.config.menu.items),
        }
    }

    /// Turns the configuration's menu items into entries. Submenus are built
    /// recursively; special items (Applications, Windows, Workspaces,
    /// Themes) are generated from the state at the time the root menu is
    /// built. `&[MenuItem]` is a borrowed slice: the function reads the list
    /// without copying it.
    fn menu_entries(&self, items: &[MenuItem]) -> Vec<Entry> {
        items
            .iter()
            .map(|item| match item {
                // A launch entry shows the icon of its program.
                MenuItem::Action { label, action } => {
                    let icon = match action {
                        Action::Spawn(cmd) => cmd.first().and_then(|p| program_icon(p)),
                        Action::Terminal => self
                            .config
                            .terminal_command()
                            .command
                            .first()
                            .and_then(|p| program_icon(p)),
                        _ => None,
                    };
                    command(tr(label), Command::Action(action.clone()))
                        .with_icon(icon.filter(|_| self.config.menu_icons))
                }
                MenuItem::Submenu { label, items } => Entry {
                    icon: None,
                    label: tr(label).into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr(label).into(),
                        entries: self.menu_entries(items),
                    }),
                },
                MenuItem::Applications => Entry {
                    icon: None,
                    label: tr("Applications").into(),
                    kind: EntryKind::Submenu(applications_menu(self.config.menu_icons)),
                },
                MenuItem::Windows => Entry {
                    icon: None,
                    label: tr("Windows").into(),
                    kind: EntryKind::Submenu(self.window_list_menu()),
                },
                MenuItem::Workspaces => Entry {
                    icon: None,
                    label: tr("Workspaces").into(),
                    kind: EntryKind::Submenu(self.workspaces_menu()),
                },
                MenuItem::Themes => Entry {
                    icon: None,
                    label: tr("Themes").into(),
                    kind: EntryKind::Submenu(self.themes_menu()),
                },
                MenuItem::DockApps => Entry {
                    icon: None,
                    label: tr("Dock-apps").into(),
                    kind: EntryKind::Submenu(self.dockapps_menu()),
                },
                MenuItem::ArrangeIcons => command(tr("Arrange Icons"), Command::ArrangeIcons),
                MenuItem::IconifyAll => command(tr("Iconify All"), Command::IconifyAll),
                MenuItem::HideOthers => command(tr("Hide Others"), Command::HideOthers),
                MenuItem::SaveSession => command(tr("Save Session"), Command::SaveSession),
                MenuItem::ClearSession => command(tr("Clear Session"), Command::ClearSession),
                MenuItem::Restart => command(tr("Restart"), Command::Restart),
                // The confirmation is a submenu (the menus are already
                // dismissed by clicking outside): saving is opt-in.
                MenuItem::Pipe {
                    label,
                    command,
                    format,
                } => {
                    let entries = match self.pipes.results.get(&(command.clone(), *format)) {
                        Some(items) if !items.is_empty() => self.menu_entries(items),
                        Some(_) => vec![Entry {
                            icon: None,
                            label: tr("Empty").into(),
                            kind: EntryKind::Disabled,
                        }],
                        None => vec![Entry {
                            icon: None,
                            label: tr("Loading…").into(),
                            kind: EntryKind::Disabled,
                        }],
                    };
                    Entry {
                        icon: None,
                        label: tr(label).into(),
                        kind: EntryKind::Submenu(Menu {
                            title: tr(label).into(),
                            entries,
                        }),
                    }
                }
                MenuItem::Power => Entry {
                    icon: None,
                    label: tr("Power").into(),
                    kind: EntryKind::Submenu(power_menu(crate::session::can_hibernate())),
                },
                MenuItem::Exit => Entry {
                    icon: None,
                    label: tr("Exit").into(),
                    kind: EntryKind::Submenu(exit_menu()),
                },
            })
            .collect()
    }

    /// Built-in themes; the one in use is checked. A Window Maker theme
    /// (`wm-theme` in the configuration) gets its own entry: selecting it
    /// re-applies it over the currently chosen built-in theme — and
    /// selecting a built-in theme keeps the layer (it is charged over the
    /// built-in one, see `theme_from_config`).
    pub fn themes_menu(&self) -> Menu {
        let mut entries: Vec<Entry> = waystep_config::THEMES
            .iter()
            .map(|(name, label)| {
                toggle(
                    tr(label),
                    self.config.theme == *name,
                    Command::Theme((*name).into()),
                )
            })
            .collect();
        if let Some(path) = &self.config.wm_theme {
            // Only the file name in the label: the path rarely fits.
            let file = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            // Checked while loaded; choosing it removes the layer (the
            // path is set again in waystep-prefs).
            entries.push(toggle(
                &format!("{} ({file})", tr("Window Maker theme")),
                true,
                Command::WmThemeOff,
            ));
        }
        Menu {
            title: tr("Themes").into(),
            entries,
        }
    }

    /// Installed dock-apps (`waystep_config::dockapps`): Waystep's, then
    /// Window Maker's X11 ones, those in the dock checked. Read from the
    /// disk each time the menu opens, so that a newly installed dock-app
    /// shows up at once.
    pub fn dockapps_menu(&self) -> Menu {
        let own = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(std::path::Path::to_path_buf));
        let mut entries: Vec<Entry> = waystep_config::dockapps::installed(own.as_deref())
            .into_iter()
            .map(|d| {
                let label = if d.x11 {
                    format!("{} (X11)", d.command)
                } else {
                    d.command.clone()
                };
                toggle(
                    &label,
                    self.dockapp_in_dock(&d.command),
                    Command::ToggleDockApp(d.command),
                )
            })
            .collect();
        if entries.is_empty() {
            entries.push(Entry {
                icon: None,
                label: tr("No installed dock-app found").into(),
                kind: EntryKind::Disabled,
            });
        }
        Menu {
            title: tr("Dock-apps").into(),
            entries,
        }
    }

    /// List of windows, from topmost to bottommost, then the miniaturized
    /// windows.
    pub fn window_list_menu(&self) -> Menu {
        // Label of a window: title, otherwise app_id, otherwise "(untitled)".
        // The `match` on a pair of booleans covers the four cases; `_`
        // accepts any value.
        let label = |w: &Window| {
            let (title, app_id) = title_and_app_id(w);
            match (title.is_empty(), app_id.is_empty()) {
                (false, _) => title,
                (true, false) => app_id,
                (true, true) => tr("(untitled)").into(),
            }
        };
        // Windows of the current workspace, from the top of the stack down.
        // Windows marked "skip window list" (application attribute) are left out.
        let listed = |w: &Window| !window_data(w).borrow().skip_window_list;
        // Icon of a window's application, as on its appicon.
        let icons = self.config.menu_icons;
        let icon = |w: &Window| {
            let id = crate::dock::window_id(w);
            (icons && !id.is_empty()).then_some(MenuIcon::App(id))
        };
        let mut entries: Vec<Entry> = self
            .space
            .elements()
            .rev()
            .filter(|w| listed(w))
            .map(|w| command(label(w), Command::Focus(w.clone())).with_icon(icon(w)))
            .collect();
        // Windows of the other workspaces.
        for (i, ws) in self.workspaces.iter().enumerate() {
            if i == self.current_workspace {
                continue;
            }
            entries.extend(
                ws.windows
                    .iter()
                    .rev()
                    .filter(|(w, _)| listed(w))
                    .map(|(w, _)| {
                        command(
                            format!("{} ({})", label(w), workspace_name(&ws.name)),
                            Command::Focus(w.clone()),
                        )
                        .with_icon(icon(w))
                    }),
            );
        }
        entries.extend(
            self.miniaturized
                .iter()
                .filter(|m| listed(&m.window))
                .map(|m| {
                    command(
                        format!("{} {}", label(&m.window), tr("(miniaturized)")),
                        Command::Focus(m.window.clone()),
                    )
                    .with_icon(icon(&m.window))
                }),
        );
        if entries.is_empty() {
            entries.push(Entry {
                icon: None,
                label: tr("No windows").into(),
                kind: EntryKind::Disabled,
            });
        }
        // Window Maker's window operations, at the end of the list menu
        // (they are also available as menu items in the configuration:
        // `iconify-all`, `hide-others`, `arrange-icons`).
        entries.push(command(tr("Iconify All"), Command::IconifyAll));
        entries.push(command(tr("Hide Others"), Command::HideOthers));
        entries.push(command(tr("Arrange Icons"), Command::ArrangeIcons));
        Menu {
            title: tr("Windows").into(),
            entries,
        }
    }

    /// Workspaces: the current one is marked with a bullet.
    pub fn workspaces_menu(&self) -> Menu {
        let mut entries: Vec<Entry> = self
            .workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| {
                let mark = if i == self.current_workspace {
                    "• "
                } else {
                    ""
                };
                command(
                    format!("{mark}{}", workspace_name(&ws.name)),
                    Command::Workspace(i),
                )
            })
            .collect();
        // Clip options, after the workspaces.
        entries.push(command(
            tr(if self.clip_collapsed {
                "Expand icons"
            } else {
                "Collapse icons"
            }),
            Command::ToggleClipCollapsed,
        ));
        entries.push(toggle(
            tr("Autoattract icons"),
            self.config.clip_attract,
            Command::ToggleClipAttract,
        ));
        // Workspaces on the fly (Window Maker's Clip menu).
        let n = self.workspaces.len();
        let can = |ok: bool, label: &str, cmd: Command| {
            if ok {
                command(tr(label), cmd)
            } else {
                Entry {
                    icon: None,
                    label: tr(label).into(),
                    kind: EntryKind::Disabled,
                }
            }
        };
        entries.push(can(
            n < crate::workspaces_edit::MAX_WORKSPACES,
            "New workspace",
            Command::AddWorkspace,
        ));
        entries.push(can(
            n > 1,
            "Remove last workspace",
            Command::RemoveLastWorkspace,
        ));
        entries.push(command(
            tr("Rename workspace…"),
            Command::RenameWorkspace(self.current_workspace),
        ));
        Menu {
            title: tr("Workspaces").into(),
            entries,
        }
    }

    /// Menu of a window (right click on its title bar).
    pub fn window_menu(&self, window: &Window) -> Menu {
        let (title, _) = title_and_app_id(window);
        // The window's data (maximized, shaded, snapped…) picks the labels of
        // the toggles. `op` is a closure that builds an "operation on this
        // window" entry; `vec![…]` is the macro that builds a literal vector.
        let data = window_data(window).borrow();
        let op = |label: &str, op| command(tr(label), Command::Window(op, window.clone()));
        Menu {
            title: if title.is_empty() {
                tr("Window").into()
            } else {
                title
            },
            entries: vec![
                op(
                    if data.maximized {
                        "Unmaximize"
                    } else {
                        "Maximize"
                    },
                    WindowOp::Maximize,
                ),
                op(
                    if data.fullscreen.is_some() {
                        "Leave fullscreen"
                    } else {
                        "Fullscreen"
                    },
                    WindowOp::Fullscreen,
                ),
                op("Miniaturize", WindowOp::Miniaturize),
                op(
                    if data.shaded { "Unshade" } else { "Shade" },
                    WindowOp::Shade,
                ),
                Entry {
                    icon: None,
                    label: tr("Move to").into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr("Move to").into(),
                        entries: self
                            .workspaces
                            .iter()
                            .enumerate()
                            .map(|(i, ws)| Entry {
                                icon: None,
                                label: workspace_name(&ws.name),
                                kind: if i == self.current_workspace {
                                    EntryKind::Disabled
                                } else {
                                    EntryKind::Command(Command::MoveToWorkspace(window.clone(), i))
                                },
                            })
                            .collect(),
                    }),
                },
                Entry {
                    icon: None,
                    label: tr("Snap").into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr("Snap").into(),
                        entries: snap_entries(window, data.snap, data.axis_max),
                    }),
                },
                Entry {
                    icon: None,
                    label: tr("Options").into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr("Options").into(),
                        entries: vec![
                            toggle(
                                tr("Always on top"),
                                data.stacking > 0,
                                Command::Window(WindowOp::KeepOnTop, window.clone()),
                            ),
                            toggle(
                                tr("Always at bottom"),
                                data.stacking < 0,
                                Command::Window(WindowOp::KeepAtBottom, window.clone()),
                            ),
                            toggle(
                                tr("On all workspaces"),
                                data.omnipresent,
                                Command::Window(WindowOp::Omnipresent, window.clone()),
                            ),
                            toggle(
                                tr("No titlebar"),
                                data.no_titlebar,
                                Command::Window(WindowOp::NoTitlebar, window.clone()),
                            ),
                            toggle(
                                tr("Skip window list"),
                                data.skip_window_list,
                                Command::Window(WindowOp::SkipWindowList, window.clone()),
                            ),
                            command(
                                tr("Remember for this application"),
                                Command::Window(WindowOp::RememberAttributes, window.clone()),
                            ),
                            if self.attributes_of(window).is_some() {
                                command(
                                    tr("Forget application attributes"),
                                    Command::Window(WindowOp::ForgetAttributes, window.clone()),
                                )
                            } else {
                                Entry {
                                    icon: None,
                                    label: tr("Forget application attributes").into(),
                                    kind: EntryKind::Disabled,
                                }
                            },
                        ],
                    }),
                },
                if self.is_docked(window) {
                    Entry {
                        icon: None,
                        label: tr("Keep in dock").into(),
                        kind: EntryKind::Disabled,
                    }
                } else {
                    command(tr("Keep in dock"), Command::KeepInDock(window.clone()))
                },
                op("Move / resize", WindowOp::MoveResize),
                op("Close", WindowOp::Close),
                op("Kill application", WindowOp::Kill),
            ],
        }
    }

    /// Menu of a dock tile (right click).
    ///
    /// For a drawer: open or close it, create another one, remove it. For
    /// another tile: launch, then the application entries if it has windows
    /// (see `appicons.rs`), then new drawer and removal. The title is the
    /// program's name (last element of the command's path, `rsplit('/')`).
    pub fn dock_tile_menu(&self, i: usize) -> Menu {
        if let Some(d) = self.drawer_of(i) {
            let label = if self.open_drawer == Some(i) {
                "Close drawer"
            } else {
                "Open drawer"
            };
            return Menu {
                title: d.name.clone(),
                entries: vec![
                    command(tr(label), Command::ToggleDrawer(i)),
                    command(tr("New drawer"), Command::NewDrawer(i)),
                    command(tr("Settings…"), Command::TileSettings(i)),
                    command(tr("Remove from dock"), Command::RemoveTile(i)),
                ],
            };
        }
        let title = self
            .dock
            .get(i)
            .and_then(|t| t.launcher.as_ref())
            .and_then(|l| l.command.first())
            .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
            .unwrap_or_else(|| tr("Dock").into());
        let mut entries = vec![command(tr("Launch"), Command::LaunchTile(i))];
        // Running application: its entries (Hide, Hide others…).
        if let Some(id) = self
            .dock
            .get(i)
            .and_then(|t| t.launcher.as_ref())
            .map(|l| l.window_id())
            .filter(|id| !self.app_windows(id).is_empty())
        {
            entries.extend(self.app_entries(&id, true));
        }
        entries.push(command(tr("New drawer"), Command::NewDrawer(i)));
        entries.push(command(tr("Settings…"), Command::TileSettings(i)));
        entries.push(command(tr("Remove from dock"), Command::RemoveTile(i)));
        // Last entry: the tile menu is read top down, and the delete
        // actions would not keep a stable place otherwise.
        entries.push(command(tr("Pin to desktop"), Command::DesktopFromTile(i)));
        Menu { title, entries }
    }

    /// Menu of a persistent desktop icon: launch, or remove from the
    /// desktop (dragging it onto the dock or a row also works). The title
    /// is the program's name, like the dock tiles.
    pub fn desktop_icon_menu(&self, i: usize) -> Menu {
        let title = self
            .desktop_icons()
            .get(i)
            .and_then(|d| d.launcher.command.first())
            .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| tr("Desktop").into());
        Menu {
            title,
            entries: vec![
                command(tr("Launch"), Command::DesktopLaunch(i)),
                command(tr("Remove from desktop"), Command::DesktopRemove(i)),
            ],
        }
    }

    /// Opens a menu under the pointer: its title bar centred on `pos`, the
    /// whole menu kept inside the output.
    ///
    /// Replaces the whole stack of already-open menus and hides the help
    /// balloon. The menu is limited to the screen height; beyond that, it
    /// scrolls.
    pub fn open_menu(&mut self, menu: Menu, pos: Point<f64, Logical>) {
        self.hide_balloon();
        let (w, h, rows) = self.fitted_menu_size(&menu, pos);
        let th = self.theme.title_height.round() as i32;
        let loc = Point::<i32, Logical>::from((pos.x as i32 - w / 2, pos.y as i32 - th / 2));
        let rect = self.clamp_rect(Rectangle::new(loc, (w, h).into()), pos);
        tracing::debug!(?rect, rows, "menu open");
        self.menus = vec![OpenMenu::new(menu, rect, rows)];
        self.menu_autoscroll = None;
    }

    /// Size of a menu limited to the height of the output under `anchor`,
    /// and number of rows shown.
    fn fitted_menu_size(&mut self, menu: &Menu, anchor: Point<f64, Logical>) -> (i32, i32, usize) {
        let (w, _) = self.menu_size(menu);
        let th = self.theme.title_height;
        let ih = self.theme.menu_item_height;
        let out_h = self
            .space
            .output_under(anchor)
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .or_else(|| self.primary_output_geometry())
            .map_or(i32::MAX, |g| g.size.h);
        // Without a known output, no limit (`i32::MAX`). At least three rows,
        // so that one entry remains between the two arrows.
        let fit = (((out_h as f64 - th) / ih).floor().max(3.0)) as usize;
        let rows = menu.entries.len().min(fit);
        (w, (th + rows as f64 * ih).round() as i32, rows)
    }

    /// A pipe menu got a new result while the root menu may be open: the
    /// root menu (first open menu with the root's title) is rebuilt, and
    /// the open submenus are refreshed from it, level by level, matched by
    /// title; each keeps its place, the sizes follow the new contents.
    pub fn rebuild_open_root_menu(&mut self) {
        let root = self.build_root_menu();
        if self
            .menus
            .first()
            .is_none_or(|m| m.menu.title != root.title)
        {
            return;
        }
        let mut fresh = root;
        for level in 0..self.menus.len() {
            let menu = fresh.clone();
            let anchor = self.menus[level].rect.loc.to_f64();
            let (w, h, rows) = self.fitted_menu_size(&menu, anchor);
            let open = &mut self.menus[level];
            open.menu = menu;
            open.rect.size = (w, h).into();
            open.rows = rows;
            open.scroll = 0;
            open.highlighted = open.highlighted.filter(|&i| i < open.menu.entries.len());
            open.cache = None;
            // The next level: the submenu with the same title as the open one.
            let Some(next) = self.menus.get(level + 1).map(|m| m.menu.title.clone()) else {
                break;
            };
            let sub = fresh.entries.iter().find_map(|e| match &e.kind {
                EntryKind::Submenu(m) if m.title == next => Some(m.clone()),
                _ => None,
            });
            match sub {
                Some(m) => fresh = m,
                None => break,
            }
        }
    }

    /// Closes all menus and stops auto-scrolling.
    pub fn close_menus(&mut self) {
        self.menus.clear();
        self.menu_autoscroll = None;
    }

    /// Natural size of a menu, measured by `waystep_render` (width of the
    /// longest label). `&mut self` because text measurement goes through the
    /// text engine, which keeps a cache.
    fn menu_size(&mut self, menu: &Menu) -> (i32, i32) {
        let (w, h) = waystep_render::menu_size(&self.theme, &mut self.text, &view(menu, None));
        (w.ceil() as i32, h.round() as i32)
    }

    /// Keeps a rectangle inside the output that contains `anchor`.
    ///
    /// The output used is the one under `anchor` (otherwise the primary
    /// output). The rectangle is pushed inwards; if it is larger than the
    /// output, its top-left corner stays inside the output.
    fn clamp_rect(
        &self,
        mut rect: Rectangle<i32, Logical>,
        anchor: Point<f64, Logical>,
    ) -> Rectangle<i32, Logical> {
        let out = self
            .space
            .output_under(anchor)
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .or_else(|| self.primary_output_geometry());
        if let Some(out) = out {
            rect.loc.x = rect
                .loc
                .x
                .min(out.loc.x + out.size.w - rect.size.w)
                .max(out.loc.x);
            rect.loc.y = rect
                .loc
                .y
                .min(out.loc.y + out.size.h - rect.size.h)
                .max(out.loc.y);
        }
        rect
    }

    /// Part of an open menu under `pos` (deepest first).
    ///
    /// Since submenus may overlap their parent, the stack is walked in
    /// reverse to give priority to the deepest. The vertical position under
    /// the title bar, divided by an entry's height, gives the row number,
    /// then translated by [`OpenMenu::slot`].
    pub fn menu_at(&self, pos: Point<f64, Logical>) -> Option<MenuHit> {
        let th = self.theme.title_height;
        let ih = self.theme.menu_item_height;
        self.menus.iter().enumerate().rev().find_map(|(depth, m)| {
            if !m.rect.to_f64().contains(pos) {
                return None;
            }
            let y = pos.y - m.rect.loc.y as f64 - th;
            let slot = (y >= 0.0).then(|| m.slot((y / ih) as usize)).flatten();
            Some(match slot {
                Some(Slot::Entry(i)) => MenuHit {
                    depth,
                    entry: Some(i),
                    scroll: 0,
                },
                Some(Slot::Scroll(d)) => MenuHit {
                    depth,
                    entry: None,
                    scroll: d,
                },
                None => MenuHit {
                    depth,
                    entry: None,
                    scroll: 0,
                },
            })
        })
    }

    /// Hover: highlights the entry and opens its submenu.
    ///
    /// Called by `input.rs` on every pointer motion while a menu is open. On
    /// an arrow, starts continuous scrolling (only once per hovered arrow);
    /// outside the menus, stops it without touching the selection.
    pub fn menu_hover(&mut self, pos: Point<f64, Logical>) {
        let Some(hit) = self.menu_at(pos) else {
            self.menu_autoscroll = None;
            return;
        };
        if hit.scroll != 0 {
            // Arrow: the menu scrolls as long as the pointer stays on it.
            if self.menu_autoscroll != Some((hit.depth, hit.scroll)) {
                self.menu_autoscroll = Some((hit.depth, hit.scroll));
                self.scroll_menu(hit.depth, hit.scroll);
                self.start_menu_autoscroll();
            }
            return;
        }
        self.menu_autoscroll = None;
        self.select(hit.depth, hit.entry);
    }

    /// Scrolls menu `depth`; its submenus close. Since the highlighted entry
    /// may no longer be visible, it is cleared.
    pub fn scroll_menu(&mut self, depth: usize, delta: i32) {
        let Some(m) = self.menus.get_mut(depth) else {
            return;
        };
        if m.scroll_by(delta) {
            m.highlighted = None;
            self.menus.truncate(depth + 1);
        }
    }

    /// Wheel over a menu: it scrolls. Returns true if consumed.
    ///
    /// One wheel notch is worth about 15 units: a number of entries (at
    /// least one) is derived from it, in the direction of motion. Hover is
    /// recomputed, since the entry under the pointer has changed.
    pub fn menu_wheel(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        let Some(hit) = self.menu_at(pos) else {
            return false;
        };
        if amount != 0.0 {
            let steps = (amount.abs() / 15.0).round().max(1.0) as i32;
            self.scroll_menu(hit.depth, steps * amount.signum() as i32);
            self.menu_hover(pos);
        }
        true
    }

    /// Continuous scrolling timer (every 80 ms while the pointer is on an
    /// arrow).
    ///
    /// The timer is a calloop source: its closure receives `state` on every
    /// expiry and decides to re-arm (`ToDuration`) or to go away (`Drop`). It
    /// keeps going as long as `menu_autoscroll` points to a menu that is
    /// still open; `menu_hover` resets that field to `None` when the pointer
    /// leaves the arrow. The `menu_autoscroll_timer` flag avoids stacking
    /// several timers. `move` makes the closure capture `period` by value,
    /// because the closure lives longer than this function. `udev::wake`
    /// restarts rendering of idle screens.
    fn start_menu_autoscroll(&mut self) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        if self.menu_autoscroll_timer {
            return;
        }
        self.menu_autoscroll_timer = true;
        let period = std::time::Duration::from_millis(80);
        let _ = self
            .loop_handle
            .insert_source(Timer::from_duration(period), move |_, _, state| match state
                .menu_autoscroll
            {
                Some((depth, dir)) if state.menus.len() > depth => {
                    state.scroll_menu(depth, dir);
                    crate::udev::wake(state);
                    TimeoutAction::ToDuration(period)
                }
                _ => {
                    state.menu_autoscroll_timer = false;
                    TimeoutAction::Drop
                }
            });
    }

    /// Selects entry `entry` of menu `depth`: closes the deeper menus, then
    /// opens the entry's submenu if it has one.
    ///
    /// Nothing is done if the state is already right (same entry, submenu
    /// open if and only if it should be): hover calls this function on every
    /// motion, and reopening the submenu would close it along with its own
    /// submenus.
    fn select(&mut self, depth: usize, entry: Option<usize>) {
        let is_submenu = entry.is_some_and(|i| {
            matches!(
                self.menus[depth].menu.entries[i].kind,
                EntryKind::Submenu(_)
            )
        });
        let open_below = self.menus.len() > depth + 1;
        let unchanged = self.menus[depth].highlighted == entry && (is_submenu == open_below);
        if unchanged {
            return;
        }
        // Step 1: close the deeper menus, highlight the entry; stop if it is
        // not a submenu.
        self.menus.truncate(depth + 1);
        self.menus[depth].highlighted = entry;
        let Some(i) = entry else {
            return;
        };
        let EntryKind::Submenu(sub) = &self.menus[depth].menu.entries[i].kind else {
            return;
        };
        // Step 2: place the submenu. The contents are cloned to release the
        // borrow on `self.menus` before pushing the new menu onto it.
        let sub = sub.clone();
        let parent = self.menus[depth].rect;
        let row = self.menus[depth].row_of(i).unwrap_or(0);
        let (w, h, rows) = self.fitted_menu_size(&sub, parent.loc.to_f64());
        let ih = self.theme.menu_item_height;
        // To the right of the parent, first entry facing the chosen entry; to
        // the left if there is not enough room.
        let y = parent.loc.y + (row as f64 * ih).round() as i32;
        let mut x = parent.loc.x + parent.size.w;
        let anchor = parent.loc.to_f64();
        let out = self
            .space
            .output_under(anchor)
            .next()
            .and_then(|o| self.space.output_geometry(o));
        if out.is_some_and(|o| x + w > o.loc.x + o.size.w) {
            x = parent.loc.x - w;
        }
        let rect = self.clamp_rect(Rectangle::new((x, y).into(), (w, h).into()), anchor);
        tracing::debug!(title = %sub.title, x = rect.loc.x, y = rect.loc.y, "submenu open");
        self.menus.push(OpenMenu::new(sub, rect, rows));
    }

    /// Button released over a menu: runs the entry under the pointer.
    ///
    /// This is the Window Maker gesture: button pressed to open, drag,
    /// release on the entry. The pattern `MenuHit { entry: Some(i), .. }`
    /// destructures the struct and keeps only the cases where an entry is
    /// targeted; `..` ignores the other fields.
    pub fn menu_release(&mut self, pos: Point<f64, Logical>) {
        if let Some(MenuHit {
            depth,
            entry: Some(i),
            ..
        }) = self.menu_at(pos)
        {
            self.activate(depth, i);
        }
    }

    /// Button pressed while a menu is open: outside the menus, it closes them.
    pub fn menu_press(&mut self, pos: Point<f64, Logical>) {
        if self.menu_at(pos).is_none() {
            self.close_menus();
        }
    }

    /// Runs entry `i` of menu `depth`: closes all menus, then runs the
    /// command. Menus are closed first, because the command may open others
    /// or change the focus.
    fn activate(&mut self, depth: usize, i: usize) {
        let EntryKind::Command(cmd) = self.menus[depth].menu.entries[i].kind.clone() else {
            // Submenu: hover has already opened it; greyed-out entry: nothing.
            return;
        };
        self.close_menus();
        self.run_command(cmd);
    }

    /// Runs a menu command.
    ///
    /// The `match` dispatches to methods defined in the other modules (dock,
    /// rows, workspaces, windows…). Commands that target a window first check
    /// that it still exists and that it is in the space (on the current
    /// workspace). The serial is used for miniaturization. Finally, the
    /// pointer focus is recomputed, since the surface under the pointer may
    /// have changed.
    fn run_command(&mut self, cmd: Command) {
        let serial = SERIAL_COUNTER.next_serial();
        match cmd {
            Command::Action(action) => self.run_action(action),
            Command::Launch { exec, terminal } => {
                let cmd = if terminal {
                    self.config.terminal_command().running(exec)
                } else {
                    exec
                };
                crate::spawn(&cmd);
            }
            Command::Focus(window) => self.show_window(&window),
            Command::Workspace(i) => self.switch_workspace(i),
            Command::MoveToWorkspace(window, i) => {
                if window.alive() {
                    self.move_to_workspace(&window, i);
                }
            }
            Command::LaunchTile(i) => self.launch_tile(i),
            Command::App(op, id) => self.app_op(op, &id),
            Command::RowLaunch(row, k) => {
                if let Some(crate::rows::RowItem::Launcher(l)) = self.row_items(row).get(k) {
                    crate::spawn(&l.command);
                }
            }
            Command::RowRemove(row, k) => {
                self.remove_from_row(row, k);
            }
            Command::DesktopLaunch(i) => {
                if let Some(icon) = self.desktop_icons().get(i) {
                    crate::spawn(&icon.launcher.command);
                }
            }
            Command::DesktopRemove(i) => {
                self.remove_desktop_icon(i);
            }
            // Deliberate creation of a desktop icon: from a dock tile or a
            // row icon, always by an explicit menu entry. Dragging a
            // running application's icon on the desktop does nothing (its
            // appicon already belongs to the app and cannot outlive it,
            // just as in Window Maker).
            Command::DesktopFromTile(i) => {
                if let Some(l) = self.dock.get(i).and_then(|t| t.launcher.clone()) {
                    self.add_desktop_icon(l, self.default_desktop_pos());
                }
            }
            Command::DesktopFromRow(row, k) => {
                if let Some(l) = self.row_item_launcher(row, k) {
                    self.add_desktop_icon(l, self.default_desktop_pos());
                }
            }
            Command::RowKeep(k) => {
                if let Some(l) = self.row_item_launcher(crate::rows::Row::Clip, k) {
                    let n = self.clip_launchers().len();
                    self.insert_in_row(crate::rows::Row::Clip, n, l);
                }
            }
            Command::NewDrawer(i) => self.new_drawer(i),
            Command::ToggleDrawer(i) => self.toggle_drawer(i),
            Command::ToggleClipCollapsed => self.toggle_clip_collapsed(),
            // Theme: applied right away, then written to the configuration
            // file. `ConfigEditor::open(…).and_then(|mut e| { …? })` chains
            // operations that can fail: the `?` operator returns the first
            // error, and a single `if let Err` logs it.
            Command::Theme(name) => {
                if waystep_render::Theme::built_in(&name).is_some() {
                    self.config.theme = name.clone();
                    if let Some(path) = self.config_path() {
                        let saved = waystep_config::ConfigEditor::open(&path).and_then(|mut e| {
                            e.set_strings("theme", std::slice::from_ref(&name))?;
                            e.save()
                        });
                        if let Err(err) = saved {
                            tracing::warn!(%err, "theme not saved in the configuration");
                        }
                    }
                    // The Window Maker layer (`wm-theme`), when the
                    // configuration has one, stays applied over the newly
                    // chosen built-in theme (same rule as on reload).
                    let wm = self.config.wm_theme.clone();
                    self.set_theme(crate::state::theme_from_config(&name, wm.as_deref()));
                }
            }
            Command::ToggleDockApp(command) => self.toggle_dockapp(&command),
            Command::WmThemeOff => {
                self.config.wm_theme = None;
                if let Some(path) = self.config_path() {
                    let saved = waystep_config::ConfigEditor::open(&path).and_then(|mut e| {
                        e.remove("wm-theme", None);
                        e.save()
                    });
                    if let Err(err) = saved {
                        tracing::warn!(%err, "Window Maker theme not removed from the configuration");
                    }
                }
                let name = self.config.theme.clone();
                self.set_theme(crate::state::theme_from_config(&name, None));
            }
            Command::IconifyAll => self.iconify_all(),
            Command::HideOthers => self.hide_others(),
            Command::ArrangeIcons => self.arrange_icons(),
            Command::SaveSession => self.save_session(),
            Command::ClearSession => self.clear_session(),
            Command::Restart => {
                // Window Maker's "Restart" re-runs the window manager.
                // Under Wayland that would cut every client (the socket
                // dies with the process), so the equivalent is a full
                // re-read of the configuration, like `waystep msg reload`.
                if let Err(err) = self.reload_config() {
                    tracing::warn!(%err, "restart: configuration reload failed");
                }
            }
            Command::Exit { save } => {
                // The submenu is an explicit choice: it overrides the
                // `save-session-on-exit` preference (which applies to the
                // `quit` shortcut only).
                if save {
                    self.save_session();
                }
                self.loop_signal.stop();
            }
            Command::TileSettings(i) => {
                // Position of the tile's launcher among the dock launchers
                // (the logo and the Clip have none).
                let n = self.dock[..i.min(self.dock.len())]
                    .iter()
                    .filter(|t| t.launcher.is_some())
                    .count();
                crate::spawn(&[
                    "waystep-prefs".to_owned(),
                    "--launcher".to_owned(),
                    n.to_string(),
                ]);
            }
            Command::AddWorkspace => self.add_workspace(),
            Command::RemoveLastWorkspace => self.remove_last_workspace(),
            Command::RenameWorkspace(i) => self.start_rename_workspace(i),
            Command::ToggleClipAttract => {
                self.config.clip_attract = !self.config.clip_attract;
                // Saved in the configuration (harmless if there is none).
                if let Some(path) = self.config_path() {
                    if let Ok(mut e) = waystep_config::ConfigEditor::open(&path) {
                        let _ = e
                            .set_bool("clip-attract", self.config.clip_attract)
                            .and_then(|()| e.save());
                    }
                }
            }
            Command::RemoveTile(i) => self.remove_from_dock(i),
            Command::KeepInDock(window) => {
                if window.alive() {
                    self.keep_in_dock(&window, None);
                }
            }
            Command::Snap(window, zone) => {
                if window.alive() && self.space.element_location(&window).is_some() {
                    self.set_snap(&window, zone);
                }
            }
            Command::Window(op, window) => {
                if !window.alive() || self.space.element_location(&window).is_none() {
                    return;
                }
                match op {
                    WindowOp::Maximize => {
                        let on = !window_data(&window).borrow().maximized;
                        self.set_maximized(&window, on);
                    }
                    WindowOp::Fullscreen => {
                        let on = window_data(&window).borrow().fullscreen.is_none();
                        self.set_fullscreen(&window, on, None);
                    }
                    WindowOp::Miniaturize => self.miniaturize(&window, serial),
                    WindowOp::Shade => self.toggle_shade(&window),
                    WindowOp::KeepOnTop => self.set_stacking(&window, 1),
                    WindowOp::KeepAtBottom => self.set_stacking(&window, -1),
                    WindowOp::Omnipresent => self.toggle_omnipresent(&window),
                    WindowOp::MoveResize => self.start_key_move(&window),
                    WindowOp::MaximizeVertical => {
                        self.toggle_axis_maximized(&window, crate::layout::MaxAxis::Vertical)
                    }
                    WindowOp::MaximizeHorizontal => {
                        self.toggle_axis_maximized(&window, crate::layout::MaxAxis::Horizontal)
                    }
                    WindowOp::NoTitlebar => self.toggle_titlebar(&window),
                    WindowOp::SkipWindowList => self.toggle_skip_window_list(&window),
                    WindowOp::RememberAttributes => self.remember_attributes(&window),
                    WindowOp::ForgetAttributes => self.forget_attributes(&window),
                    WindowOp::Close => crate::shell::close_window(&window),
                    WindowOp::Kill => {
                        // Like XKillClient: the client's connection is cut.
                        // The protocol error goes out immediately, which makes
                        // a responsive client quit; a stuck client is
                        // disconnected on the next pass of the loop.
                        // X11: no equivalent exposed here, the window is
                        // asked to close.
                        if let Some(t) = window.toplevel() {
                            t.xdg_toplevel()
                                .post_error(0u32, "connection cut from the window menu");
                        } else {
                            crate::shell::close_window(&window);
                        }
                    }
                }
            }
        }
        self.refresh_pointer_focus();
    }

    /// Key pressed while a menu is open (raw `keysym`).
    ///
    /// A keysym is the key code after applying the keyboard layout (XKB).
    /// Only the deepest menu reacts: up and down arrows to move (wrapping
    /// around), right or Enter to open a submenu and enter it, Enter to run,
    /// left to go back to the parent, Escape to close everything.
    /// `checked_sub(1)` returns `None` instead of going below zero when no
    /// menu is open.
    pub fn menu_key(&mut self, keysym: u32) {
        use smithay::input::keyboard::keysyms as k;
        let Some(depth) = self.menus.len().checked_sub(1) else {
            return;
        };
        let count = self.menus[depth].menu.entries.len();
        let current = self.menus[depth].highlighted;
        match keysym {
            k::KEY_Escape => self.close_menus(),
            k::KEY_Down | k::KEY_Up => {
                if count == 0 {
                    return;
                }
                // Next or previous index, wrapping to the start or the end;
                // without a selection, start from the first or the last.
                let next = match (keysym == k::KEY_Down, current) {
                    (true, None) => 0,
                    (true, Some(i)) => (i + 1) % count,
                    (false, None) => count - 1,
                    (false, Some(i)) => (i + count - 1) % count,
                };
                // With the keyboard, the submenu only opens with → or Enter.
                self.menus[depth].highlighted = Some(next);
                self.menus[depth].reveal(next);
            }
            k::KEY_Right | k::KEY_Return | k::KEY_KP_Enter => {
                let Some(i) = current.filter(|&i| i < self.menus[depth].menu.entries.len()) else {
                    return;
                };
                match self.menus[depth].menu.entries[i].kind {
                    EntryKind::Submenu(_) => {
                        self.menus[depth].highlighted = None;
                        self.select(depth, Some(i));
                        // An empty submenu (accepted by the configuration)
                        // has no entry to highlight.
                        if let Some(sub) = self
                            .menus
                            .get_mut(depth + 1)
                            .filter(|m| !m.menu.entries.is_empty())
                        {
                            sub.highlighted = Some(0);
                        }
                    }
                    EntryKind::Command(_) if keysym != k::KEY_Right => self.activate(depth, i),
                    _ => {}
                }
            }
            k::KEY_Left if depth > 0 => {
                self.menus.truncate(depth);
            }
            _ => {}
        }
    }
}

/// "Applications" submenu: one entry per category.
///
/// The `.desktop` files of the application directories are reread every
/// time the root menu is built, which reflects recent installations. An
/// application's label is already translated by `apps` according to the
/// locale. With `icons`, each application shows its icon.
fn applications_menu(icons: bool) -> Menu {
    let apps = apps::scan(&apps::application_dirs(), apps::locale().as_deref());
    let mut entries: Vec<Entry> = apps::by_category(apps)
        .into_iter()
        .map(|(category, apps)| Entry {
            icon: None,
            label: tr(category).into(),
            kind: EntryKind::Submenu(Menu {
                title: tr(category).into(),
                entries: apps
                    .into_iter()
                    .map(|a| {
                        // The `.desktop` file's icon, otherwise one found
                        // from its identifier.
                        let icon = match a.icon {
                            Some(name) => MenuIcon::Name(name),
                            None => MenuIcon::App(a.id),
                        };
                        command(
                            a.name,
                            Command::Launch {
                                exec: a.exec,
                                terminal: a.terminal,
                            },
                        )
                        .with_icon(icons.then_some(icon))
                    })
                    .collect(),
            }),
        })
        .collect();
    if entries.is_empty() {
        entries.push(Entry {
            icon: None,
            label: tr("No applications").into(),
            kind: EntryKind::Disabled,
        });
    }
    Menu {
        title: tr("Applications").into(),
        entries,
    }
}

// Tests of long-menu scrolling: they work on `OpenMenu` alone, without a
// compositor, thanks to the `open` constructor that builds a menu of `n`
// greyed-out entries shown on `rows` rows.
#[cfg(test)]
mod tests {
    use super::*;

    /// Suspend runs at once; reboot and shut down open a confirmation
    /// submenu whose only entry runs the action.
    #[test]
    fn power_menu_confirms_reboot_and_shut_down() {
        let menu = power_menu(false);
        assert!(matches!(
            menu.entries[0].kind,
            EntryKind::Command(Command::Action(Action::Suspend))
        ));
        assert_eq!(menu.entries.len(), 3);
        // Hibernate, when allowed, comes second and runs at once.
        let with = power_menu(true);
        assert!(matches!(
            with.entries[1].kind,
            EntryKind::Command(Command::Action(Action::Hibernate))
        ));
        for (entry, action) in menu.entries[1..]
            .iter()
            .zip([Action::Reboot, Action::PowerOff])
        {
            let EntryKind::Submenu(confirm) = &entry.kind else {
                panic!("{} is not confirmed", entry.label);
            };
            assert_eq!(confirm.entries.len(), 1);
            assert!(matches!(
                &confirm.entries[0].kind,
                EntryKind::Command(Command::Action(a)) if *a == action
            ));
        }
    }

    /// A launch entry's icon comes from its program's file name.
    #[test]
    fn program_icons_from_file_names() {
        assert_eq!(
            program_icon("/usr/bin/foot"),
            Some(MenuIcon::App("foot".into()))
        );
        assert_eq!(
            program_icon("firefox"),
            Some(MenuIcon::App("firefox".into()))
        );
        assert_eq!(program_icon(""), None);
        assert_eq!(program_icon("/"), None);
    }

    fn open(n: usize, rows: usize) -> OpenMenu {
        let entries = (0..n)
            .map(|i| Entry {
                icon: None,
                label: format!("{i}"),
                kind: EntryKind::Disabled,
            })
            .collect();
        OpenMenu::new(
            Menu {
                title: "t".into(),
                entries,
            },
            Rectangle::default(),
            rows,
        )
    }

    /// A menu that fits without scrolling has no arrow, and no row exists
    /// after the last entry.
    #[test]
    fn short_menu_has_no_arrows() {
        let m = open(3, 5);
        assert_eq!(m.slot(0), Some(Slot::Entry(0)));
        assert_eq!(m.slot(2), Some(Slot::Entry(2)));
        assert_eq!(m.slot(3), None);
        assert_eq!(m.view().entries.len(), 3);
    }

    /// Scrolling a long menu: arrows that appear and disappear at the ends,
    /// a stop at the bottom, and `reveal` bringing an entry back into view.
    #[test]
    fn long_menu_scrolls_between_arrows() {
        // 10 entries, 4 rows.
        let mut m = open(10, 4);
        // At the top: 3 entries then the down arrow.
        assert_eq!(m.slot(0), Some(Slot::Entry(0)));
        assert_eq!(m.slot(3), Some(Slot::Scroll(1)));
        assert!(m.scroll_by(1));
        // In the middle: arrow, 2 entries, arrow.
        assert_eq!(m.slot(0), Some(Slot::Scroll(-1)));
        assert_eq!(m.slot(1), Some(Slot::Entry(1)));
        assert_eq!(m.slot(2), Some(Slot::Entry(2)));
        assert_eq!(m.slot(3), Some(Slot::Scroll(1)));
        // At the bottom: up arrow then the last 3 entries.
        assert!(m.scroll_by(100));
        assert_eq!(m.scroll, 7);
        assert_eq!(m.slot(0), Some(Slot::Scroll(-1)));
        assert_eq!(m.slot(3), Some(Slot::Entry(9)));
        assert!(!m.scroll_by(1));
        // Reveal an entry at the top with the keyboard.
        m.reveal(0);
        assert_eq!(m.scroll, 0);
        assert_eq!(m.row_of(0), Some(0));
        m.reveal(9);
        assert_eq!(m.row_of(9), Some(3));
        let v = m.view();
        assert_eq!(v.entries.len(), 4);
        assert_eq!(v.entries[0].scroll, Some(ScrollArrow::Up));
    }
}
