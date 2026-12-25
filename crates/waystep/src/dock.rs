// SPDX-License-Identifier: GPL-3.0-or-later
//! Interactive dock: docking an application (dragging its appicon onto the
//! dock, or "Keep in dock"), reordering and removing tiles, "running"
//! indicator, and remembering all of it in `state.kdl`.
//!
//! # Place in the whole
//!
//! The dock is the column of tiles at the right edge of the primary screen.
//! Its tiles (`self.dock`, built by `Waystep::build_dock` in `shell.rs`)
//! are laid out as follows: rank 0, the logo; rank 1, the Clip; from
//! [`FIRST_LAUNCHER`] on, the launchers (drawers included); then the
//! dock-apps (`dockapp.rs`). This file manages the content of the dock:
//!
//! - reading and writing `state.kdl` (dock, dock-apps, Clip, current
//!   workspace), through `waystep_config::State`;
//! - docking, removing and reordering launchers; reordering dock-apps
//!   (Alt + drag, their own clicks staying theirs);
//! - drag-and-drop of tiles, appicons and row icons (Clip, drawers, see
//!   `rows.rs`), through a pointer grab ([`DockDragGrab`]).
//!
//! Drawing the dock is in `render.rs`, tile geometry (`dock_tile_rect`) in
//! `shell.rs`, tile menus in `menu.rs`.
//!
//! # Rust notions met here
//!
//! - `#[derive(Debug, Clone, PartialEq)]`: the compiler writes the debug
//!   display, copying and comparison of the type.
//! - `enum` whose variants carry data (`Tile(usize)`, `AppIcon(Window)`),
//!   and `match` on a triple with `if` guards to handle each combination of
//!   cases.
//! - `Option` and its methods (`map`, `and_then`, `unwrap_or`,
//!   `is_some_and`, `then_some`); `checked_sub` and `saturating_sub`,
//!   subtractions that never go below zero.
//! - `move` closures handed to the event loop (`insert_idle`).
//! - Unit tests: `#[cfg(test)] mod tests` is only compiled by `cargo test`.

use smithay::{
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
        GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    utils::{Logical, Point, Rectangle},
};
use waystep_config::{app_ids_match, Launcher, State};

use crate::{
    shell::{title_and_app_id, window_data},
    Waystep,
};

/// Rank of the first launcher: before it come the logo and the Clip.
pub const FIRST_LAUNCHER: usize = 2;

/// Distance (points) beyond which a press becomes a drag.
const DRAG_DISTANCE: f64 = 6.0;

/// What is being dragged.
#[derive(Debug, Clone, PartialEq)]
pub enum DragSource {
    /// Dock tile `i` (a launcher).
    Tile(usize),
    /// An appicon (miniaturized window).
    ///
    /// The variant carries the window itself, not a rank: it is from the
    /// window that [`Waystep::launcher_for`] derives the launcher to create.
    AppIcon(Window),
    /// Icon `k` of a row (Clip, drawer).
    Row(crate::rows::Row, usize),
    /// Persistent desktop icon `i` of the displayed workspace.
    Desktop(usize),
    /// Dock-app of rank `i` in the dock-app list (`dockapp_commands`),
    /// moved with Alt + drag.
    DockApp(usize),
}

/// Drag in progress, for display.
#[derive(Debug, Clone)]
pub struct DockDrag {
    pub source: DragSource,
    /// Top-left corner of the tile that follows the pointer.
    pub at: Point<i32, Logical>,
    /// Insertion rank in the dock (`None`: outside the dock).
    pub slot: Option<usize>,
}

/// Where a tile dropped at rank `slot` goes when it came from rank `from`.
///
/// `slot` is an insertion rank ("before tile `slot`") counted with the tile
/// still in place. Once that tile is removed, the ranks after it move back
/// by one, hence the `- 1`.
pub fn move_index(from: usize, slot: usize) -> usize {
    if slot > from {
        slot - 1
    } else {
        slot
    }
}

/// Window identifier (Wayland app_id, X11 class).
///
/// This is what links a window to its launcher and its appicon; it may be
/// empty if the application does not declare one.
pub fn window_id(window: &Window) -> String {
    title_and_app_id(window).1
}

/// Where an unreadable `state.kdl` is set aside before a new one is
/// written: `state.kdl.unreadable`, next to it.
fn unreadable_copy(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".unreadable");
    path.with_file_name(name)
}

/// Dock content and drag-and-drop. One type (`Waystep`) may have several
/// `impl` blocks spread across several files: each module adds the methods
/// of its own area.
impl Waystep {
    /// Launchers of the dock, in order.
    ///
    /// Tiles without a launcher (logo, Clip) are skipped: `filter_map` keeps
    /// only the `Some`s.
    pub fn launchers(&self) -> Vec<Launcher> {
        self.dock
            .iter()
            .filter_map(|t| t.launcher.clone())
            .collect()
    }

    /// Reads `state.kdl` (next to the configuration): dock, dock-apps and
    /// workspace of the last session.
    ///
    /// Called at startup. An unreadable file does not prevent starting: we
    /// fall back to the configuration's values. Without a configuration
    /// path, nothing is read nor, later, written (`state_path` stays empty).
    pub fn load_persisted_state(&mut self) {
        let Some(path) = self.config_path().map(|c| State::path_for(&c)) else {
            return;
        };
        // `match` on a `Result`: `Ok` carries the value read, `Err` the
        // error.
        let state = match State::load(&path) {
            Ok(state) => state,
            Err(err) => {
                tracing::warn!(%err, "unreadable state.kdl: dock from the configuration");
                State::default()
            }
        };
        // Dock and dock-apps: those of `state.kdl` if present there,
        // otherwise those of the configuration (choice made by
        // `State::launchers`).
        self.dock = Waystep::build_dock(state.launchers(&self.config));
        self.dockapp_commands = state.dockapps(&self.config).to_vec();
        // Clip content of each workspace. `zip` walks both lists in
        // parallel and stops at the shorter one.
        for (ws, clip) in self.workspaces.iter_mut().zip(state.clip.iter()) {
            ws.clip = clip.clone();
        }
        // Persistent desktop icons of each workspace (same principle).
        for (ws, icons) in self.workspaces.iter_mut().zip(state.icons.iter()) {
            ws.icons = icons
                .iter()
                .map(crate::workspace::DesktopIconState::from_recorded)
                .collect();
        }
        // A hand-edited `state.kdl`, or a session closed on a larger
        // screen, may leave icons off the visible area.
        self.clamp_desktop_icons();
        self.clip_collapsed = state.clip_collapsed;
        if state.workspace < self.workspaces.len() {
            self.switch_workspace(state.workspace);
        }
        self.state_path = Some(path);
    }

    /// Writes `state.kdl`. The dock is recorded there as soon as it has been
    /// modified.
    ///
    /// As long as the dock is identical to the configuration's and has never
    /// been saved, it is not written: a later change to the configuration is
    /// then still taken into account. The file is only rewritten if its
    /// content changes.
    pub fn persist_state(&self) {
        let Some(path) = &self.state_path else {
            return;
        };
        let previous = match State::load(path) {
            Ok(state) => state,
            // An unreadable file (a hand edit gone wrong) is set aside
            // rather than overwritten, so the edit is not lost.
            Err(err) => {
                let aside = unreadable_copy(path);
                tracing::warn!(%err, aside = %aside.display(), "unreadable state.kdl set aside");
                if let Err(err) = std::fs::rename(path, &aside) {
                    tracing::warn!(%err, "setting state.kdl aside");
                    return;
                }
                State::default()
            }
        };
        let launchers = self.launchers();
        let edited = previous.dock.is_some() || launchers != self.config.dock;
        // `edited.then_some(x)` is `Some(x)` if `edited` is true, `None`
        // otherwise; `then(|| …)` does the same but only computes the value
        // when needed.
        // The dock-apps alone may have changed (the "Dock-apps" submenu).
        let apps_edited =
            edited || previous.dockapps.is_some() || self.dockapp_commands != self.config.dockapps;
        let state = State {
            dock: edited.then_some(launchers),
            dockapps: apps_edited.then(|| self.dockapp_commands.clone()),
            workspace: self.current_workspace,
            // A block `{ … }` is an expression: its last line is its value.
            // Empty Clips at the end of the list are not written.
            clip: {
                let mut clip: Vec<Vec<Launcher>> =
                    self.workspaces.iter().map(|w| w.clip.clone()).collect();
                while clip.last().is_some_and(|c| c.is_empty()) {
                    clip.pop();
                }
                clip
            },
            // Same trimming as the Clip: the empty workspaces at the end
            // of the list are not written, so that the position of each
            // `workspace` block stays the workspace number.
            icons: {
                let mut icons: Vec<Vec<waystep_config::DesktopIcon>> = self
                    .workspaces
                    .iter()
                    .map(|w| w.icons.iter().map(|d| d.recorded()).collect())
                    .collect();
                while icons.last().is_some_and(|w| w.is_empty()) {
                    icons.pop();
                }
                icons
            },
            clip_collapsed: self.clip_collapsed,
        };
        if state != previous {
            if let Err(err) = state.save(path) {
                tracing::warn!(%err, "writing state.kdl");
            }
        }
    }

    /// Replaces the content of the dock.
    pub fn set_dock(&mut self, dock: Vec<Launcher>) {
        self.dock_changed(dock);
    }

    /// The dock has changed: tiles and usable area recomputed, state
    /// written.
    ///
    /// The number of tiles may change the number of dock columns, hence the
    /// usable area of maximized windows (`refit_windows`), and what is under
    /// the pointer. An open drawer is closed: its ranks are no longer valid.
    fn dock_changed(&mut self, dock: Vec<Launcher>) {
        self.open_drawer = None;
        self.dock = Waystep::build_dock(&dock);
        self.persist_state();
        self.refit_windows();
        self.refresh_pointer_focus();
    }

    /// Launcher for a window's application: from its `.desktop` file,
    /// otherwise from its process's command line.
    ///
    /// Returns `None` if no command could be found (no matching `.desktop`,
    /// unknown process or empty command line).
    pub fn launcher_for(&self, window: &Window) -> Option<Launcher> {
        let id = window_id(window);
        // Case 1: an installed `.desktop` file matches the identifier. An
        // application meant to run in a terminal (`Terminal=true`) gets its
        // command prefixed with the configured terminal.
        if let Some(app) = crate::apps::scan(
            &crate::apps::application_dirs(),
            crate::apps::locale().as_deref(),
        )
        .into_iter()
        .find(|a| a.matches(&id))
        {
            let command = if app.terminal {
                self.config.terminal_command().running(app.exec)
            } else {
                app.exec
            };
            return Some(Launcher {
                command,
                icon: app.icon.or_else(|| (!id.is_empty()).then(|| id.clone())),
                app_id: (!id.is_empty()).then_some(id),
                drawer: None,
            });
        }
        // Case 2: find the window's process (PID given by X11, or by the
        // credentials of the client's Wayland connection), then read its
        // command line back from `/proc/PID/cmdline`, where arguments are
        // separated by null bytes. Each `?` gives up (returns `None`) as soon
        // as a piece of information is missing.
        let pid = if let Some(x) = window.x11_surface() {
            x.pid()
        } else {
            let surface = window.toplevel()?.wl_surface().clone();
            let client = smithay::reexports::wayland_server::Resource::client(&surface)?;
            client
                .get_credentials(&self.display_handle)
                .ok()
                .map(|c| c.pid as u32)
        }?;
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let command: Vec<String> = cmdline
            .split(|&b| b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        if command.is_empty() {
            return None;
        }
        Some(Launcher {
            command,
            icon: (!id.is_empty()).then(|| id.clone()),
            app_id: (!id.is_empty()).then_some(id),
            drawer: None,
        })
    }

    /// Does this window's application already have a tile?
    ///
    /// Compared with [`app_ids_match`] (case ignored, `org.kde.konsole`
    /// matches `konsole`); a window without an identifier is never
    /// considered docked.
    pub fn is_docked(&self, window: &Window) -> bool {
        let id = window_id(window);
        self.launchers()
            .iter()
            .any(|l| app_ids_match(&l.window_id(), &id))
    }

    /// Docks the application of `window` in the dock, at rank `slot` (at
    /// the end if `None`).
    ///
    /// Dock ranks count the logo and the Clip; the launcher list does not:
    /// hence subtracting [`FIRST_LAUNCHER`] to go from one to the other
    /// (here and in the following functions).
    pub fn keep_in_dock(&mut self, window: &Window, slot: Option<usize>) {
        if self.is_docked(window) {
            return;
        }
        let Some(launcher) = self.launcher_for(window) else {
            tracing::warn!("application command not found: nothing docked");
            return;
        };
        let mut dock = self.launchers();
        let at = slot
            .map(|s| s.saturating_sub(FIRST_LAUNCHER).min(dock.len()))
            .unwrap_or(dock.len());
        dock.insert(at, launcher);
        self.dock_changed(dock);
    }

    /// Removes tile `i` from the dock.
    ///
    /// No effect on the logo and the Clip (`checked_sub` returns `None`
    /// below [`FIRST_LAUNCHER`]) or on a rank outside the list.
    pub fn remove_from_dock(&mut self, i: usize) {
        let Some(at) = i.checked_sub(FIRST_LAUNCHER) else {
            return;
        };
        let mut dock = self.launchers();
        if at < dock.len() {
            dock.remove(at);
            self.dock_changed(dock);
        }
    }

    /// Moves tile `from` to insertion rank `slot`.
    ///
    /// A tile dropped at its own place triggers neither a write nor a
    /// recomputation.
    pub fn move_in_dock(&mut self, from: usize, slot: usize) {
        let mut dock = self.launchers();
        let Some(from) = from.checked_sub(FIRST_LAUNCHER) else {
            return;
        };
        if from >= dock.len() {
            return;
        }
        let slot = slot.saturating_sub(FIRST_LAUNCHER).min(dock.len());
        let to = move_index(from, slot);
        if to == from {
            return;
        }
        let l = dock.remove(from);
        dock.insert(to, l);
        self.dock_changed(dock);
    }

    /// Insertion rank in the dock-app list for a drop at `pos`: before the
    /// dock-app under the pointer (upper half of its tile) or after it
    /// (lower half), counted in `dockapp_commands`; one tile past the last
    /// one drops at the end. `None` away from the dock-apps.
    pub fn dockapp_rank_at(&self, pos: Point<f64, Logical>) -> Option<usize> {
        let shown = self.dockapps.len();
        // The tiles show the connected dock-apps, sorted by rank; their
        // `slot` is their rank in the command list.
        let rank_of = |k: usize| match self.dockapps.get(k) {
            Some(d) => d.slot.min(self.dockapp_commands.len()),
            None => self.dockapp_commands.len(),
        };
        (0..=shown).find_map(|k| {
            let rect = self.dock_tile_rect(self.dock.len() + k)?;
            if !rect.to_f64().contains(pos) {
                return None;
            }
            let after = k < shown && pos.y >= rect.loc.y as f64 + rect.size.h as f64 / 2.0;
            Some(rank_of(k + after as usize))
        })
    }

    /// Moves the dock-app of rank `from` to insertion rank `slot` (same
    /// counting as [`move_index`]); the running dock-apps keep running,
    /// only their tiles change places, and the new order is saved.
    pub fn move_dockapp(&mut self, from: usize, slot: usize) {
        if let Some(apps) = waystep_config::state::moved(&self.dockapp_commands, from, slot) {
            self.sync_dockapps(apps);
            self.persist_state();
        }
    }

    /// Launches the application of tile `i`.
    pub fn launch_tile(&self, i: usize) {
        if let Some(l) = self.dock.get(i).and_then(|t| t.launcher.as_ref()) {
            crate::spawn(&l.command);
        }
    }

    /// Double click on a tile: the application comes back to the front if
    /// it is running (as in Window Maker), otherwise it is launched.
    ///
    /// A drawer is not an application: the double click ignores it.
    pub fn activate_tile(&mut self, i: usize) {
        let Some(l) = self.dock.get(i).and_then(|t| t.launcher.clone()) else {
            return;
        };
        if l.drawer.is_some() {
            return;
        }
        let id = l.window_id();
        if self.app_windows(&id).is_empty() {
            crate::spawn(&l.command);
        } else {
            self.raise_app(&id);
        }
    }

    /// Launchers kept by the Clip of the current workspace.
    pub fn clip_launchers(&self) -> &[Launcher] {
        self.workspaces
            .get(self.current_workspace)
            .map(|w| w.clip.as_slice())
            .unwrap_or_default()
    }

    /// Adds a persistent desktop icon on the displayed workspace, at `at`
    /// (top left corner), and records it in `state.kdl`.
    pub fn add_desktop_icon(&mut self, launcher: Launcher, at: Point<i32, Logical>) {
        // Clamped first: `ws` below borrows `self` mutably, the clamp reads
        // it — the two must not overlap.
        let at = self.clamp_desktop_pos(at);
        let Some(ws) = self.workspaces.get_mut(self.current_workspace) else {
            return;
        };
        ws.icons.push(crate::workspace::DesktopIconState {
            launcher,
            at,
            cache: None,
        });
        self.persist_state();
    }

    /// Removes desktop icon `i` from the displayed workspace and returns
    /// its launcher (`None`: rank no longer valid).
    pub fn remove_desktop_icon(&mut self, i: usize) -> Option<Launcher> {
        let ws = self.workspaces.get_mut(self.current_workspace)?;
        if i >= ws.icons.len() {
            return None;
        }
        let launcher = ws.icons.remove(i).launcher;
        self.persist_state();
        Some(launcher)
    }

    /// Moves desktop icon `i` to `at` (top left corner) and records it.
    pub fn move_desktop_icon(&mut self, i: usize, at: Point<i32, Logical>) {
        // Clamped before the mutable borrow, as in `add_desktop_icon`.
        let at = self.clamp_desktop_pos(at);
        let Some(ws) = self.workspaces.get_mut(self.current_workspace) else {
            return;
        };
        let Some(icon) = ws.icons.get_mut(i) else {
            return;
        };
        icon.at = at;
        self.persist_state();
    }

    /// Brings every desktop icon (all workspaces) back inside the visible
    /// area of the primary output. Called after `state.kdl` is loaded and
    /// whenever the usable area changes (`refit_windows`). Only the
    /// positions in memory change; the file follows at the next save.
    pub fn clamp_desktop_icons(&mut self) {
        if self.dock_zone().is_none() {
            return;
        }
        let positions: Vec<Vec<Point<i32, Logical>>> = self
            .workspaces
            .iter()
            .map(|ws| {
                ws.icons
                    .iter()
                    .map(|i| self.clamp_desktop_pos(i.at))
                    .collect()
            })
            .collect();
        for (ws, at) in self.workspaces.iter_mut().zip(positions) {
            for (icon, at) in ws.icons.iter_mut().zip(at) {
                icon.at = at;
            }
        }
    }

    /// Bounds a drop position inside the visible area of the primary
    /// output (the one the shell is drawn on), one tile edge in.
    ///
    /// The hit tests use global coordinates, but the shell's drawing pass
    /// only covers each output it belongs to: an icon left on a secondary
    /// screen would be invisible there yet still clickable (since this
    /// compositor draws its shell, dock and desktop on the primary output
    /// like Window Maker does on its screen). Clamping here is cheaper
    /// and clearer than special-casing the drawing.
    fn clamp_desktop_pos(&self, at: Point<i32, Logical>) -> Point<i32, Logical> {
        let Some(zone) = self.dock_zone() else {
            return at;
        };
        let s = self.tile_size();
        // `max` on the upper bounds: an output smaller than one tile would
        // otherwise give a range whose start is after its end.
        let x =
            at.x.clamp(zone.loc.x, (zone.loc.x + zone.size.w - s).max(zone.loc.x));
        let y =
            at.y.clamp(zone.loc.y, (zone.loc.y + zone.size.h - s).max(zone.loc.y));
        Point::new(x, y)
    }

    /// Default position of a desktop icon created from a menu: a grid of
    /// tiles above the appicon row, at the lower left of the primary
    /// output, one place per icon already on the desktop (wrapping into
    /// the rows above, so icons never stack).
    pub fn default_desktop_pos(&self) -> Point<i32, Logical> {
        let Some(zone) = self.dock_zone() else {
            return Point::new(0, 0);
        };
        let s = self.tile_size();
        let n = self.desktop_icons().len() as i32;
        let columns = (zone.size.w / s).max(1);
        let col = n % columns;
        let row = n / columns;
        // `+ 1` skips the appicon row of miniaturized windows.
        Point::new(
            zone.loc.x + s * col,
            zone.loc.y + zone.size.h - s * (row + 2),
        )
    }

    /// Identifiers (lowercase) of the applications that have a window, on
    /// any workspace or miniaturized.
    ///
    /// Used for the tiles' "running" indicator. The four sources of windows
    /// (displayed workspace, other workspaces, miniaturized, hidden
    /// applications) are joined by `chain` into a single iterator;
    /// unmanaged windows (`unmanaged`, X11 menus and the like) are excluded.
    /// A `HashSet` is a set without duplicates, with fast lookup.
    pub fn running_ids(&self) -> std::collections::HashSet<String> {
        self.space
            .elements()
            .chain(
                self.workspaces
                    .iter()
                    .flat_map(|w| w.windows.iter().map(|(w, _)| w)),
            )
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .chain(self.hidden.iter().map(|h| &h.window))
            .filter(|w| !window_data(w).borrow().unmanaged)
            .map(|w| window_id(w).to_lowercase())
            .filter(|id| !id.is_empty())
            .collect()
    }

    /// Insertion rank under the pointer during a drag (`None`: outside the
    /// dock). Ranks go from [`FIRST_LAUNCHER`] to the end of the launchers.
    pub fn dock_slot_at(&self, pos: Point<f64, Logical>) -> Option<usize> {
        let last = self.dock.len();
        // One more cell than there are tiles: one can drop after the last one.
        let total = self.dock.len() + self.dockapps.len() + 1;
        (0..total).find_map(|i| {
            let rect = self.dock_tile_rect(i)?;
            if !rect.to_f64().contains(pos) {
                return None;
            }
            // Upper half: before the tile; lower half: after.
            let after = pos.y >= rect.loc.y as f64 + rect.size.h as f64 / 2.0;
            Some((i + after as usize).clamp(FIRST_LAUNCHER, last))
        })
    }

    /// Starts a drag from a tile or an appicon (the grab does nothing until
    /// the pointer has moved a few points).
    ///
    /// Called by `handle_left_press` (`shell.rs`) when the button is
    /// pressed. `rect` is the rectangle of the grabbed element: we remember
    /// the offset between the pointer and its corner, so that the tile
    /// follows the mouse without jumping.
    pub fn start_dock_drag(
        &mut self,
        source: DragSource,
        rect: Rectangle<i32, Logical>,
        pos: Point<f64, Logical>,
        button: u32,
        serial: smithay::utils::Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        // Short label: the `Debug` form of a window is pages long.
        let kind = match &source {
            DragSource::Tile(i) => format!("tile {i}"),
            DragSource::Row(_, k) => format!("row icon {k}"),
            DragSource::AppIcon(w) => format!("appicon {}", window_id(w)),
            DragSource::Desktop(i) => format!("desktop icon {i}"),
            DragSource::DockApp(i) => format!("dock-app {i}"),
        };
        tracing::debug!(source = %kind, ?pos, "dock drag started");
        let grab = DockDragGrab {
            start_data: GrabStartData {
                focus: None,
                button,
                location: pos,
            },
            source,
            offset: pos - rect.loc.to_f64(),
            moved: false,
        };
        pointer.set_grab(self, grab, serial, smithay::input::pointer::Focus::Clear);
    }

    /// End of a drag dropped at `pos`.
    ///
    /// `at` is the top left corner where the dragged tile was drawn (the
    /// drop position minus the grabbed offset): it is where a desktop
    /// icon is created or moved. The result depends on the origin (tile,
    /// appicon, row icon, desktop icon) and on the destination (open row,
    /// dock, desktop, or nowhere). An open row takes priority over the
    /// dock. The `match` on the triple enumerates every combination; `_`
    /// accepts any value and an `if …` guard adds a condition to a case.
    fn finish_dock_drag(
        &mut self,
        source: DragSource,
        pos: Point<f64, Logical>,
        at: Point<i32, Logical>,
    ) {
        use crate::rows::Row;
        let row_slot = self.row_slot_at(pos);
        let slot = self.dock_slot_at(pos);
        if let DragSource::DockApp(from) = source {
            // A dock-app only moves among the dock-apps; dropped anywhere
            // else, it stays where it was (removing goes through its menu).
            if let Some(rank) = self.dockapp_rank_at(pos) {
                self.move_dockapp(from, rank);
            }
            return;
        }
        match (source, row_slot, slot) {
            // Onto a row (Clip, open drawer).
            (DragSource::Row(from, k), Some((to, s)), _) if from == to => {
                self.move_in_row(from, k, s)
            }
            (DragSource::Row(from, k), Some((to, s)), _) => {
                if let Some(l) = self.row_item_launcher(from, k) {
                    self.remove_from_row(from, k);
                    self.insert_in_row(to, s, l);
                }
            }
            (DragSource::Tile(i), Some((to, s)), _) => {
                // A drawer does not go into a drawer, nor into its own.
                let tile = self.dock.get(i).and_then(|t| t.launcher.clone());
                if let Some(l) = tile.filter(|l| l.drawer.is_none() || to == Row::Clip) {
                    if to != Row::Drawer(i) {
                        // The tile leaves the dock: the drawers after it move
                        // back by one rank, and so does the destination.
                        self.remove_from_dock(i);
                        let to = match to {
                            Row::Drawer(d) if d > i => Row::Drawer(d - 1),
                            other => other,
                        };
                        self.insert_in_row(to, s, l);
                    }
                }
            }
            (DragSource::AppIcon(window), Some((to, s)), _) => {
                if let Some(l) = self.launcher_for(&window) {
                    self.insert_in_row(to, s, l);
                }
            }
            // From the desktop onto a row: the icon leaves the desktop.
            (DragSource::Desktop(i), Some((to, s)), _) => {
                if let Some(l) = self.remove_desktop_icon(i) {
                    self.insert_in_row(to, s, l);
                }
            }
            // Onto the dock.
            (DragSource::Tile(i), None, Some(slot)) => self.move_in_dock(i, slot),
            (DragSource::Row(from, k), None, Some(slot)) => {
                // The icon leaves its row; it is only added to the dock if
                // the application does not already have a tile there.
                if let Some(l) = self.row_item_launcher(from, k) {
                    self.remove_from_row(from, k);
                    let mut dock = self.launchers();
                    if !dock
                        .iter()
                        .any(|d| d.drawer.is_none() && d.window_id() == l.window_id())
                    {
                        let rank = slot.saturating_sub(FIRST_LAUNCHER).min(dock.len());
                        dock.insert(rank, l);
                        self.set_dock(dock);
                    }
                }
            }
            (DragSource::AppIcon(window), None, Some(slot)) => {
                self.keep_in_dock(&window, Some(slot))
            }
            // From the desktop onto the dock: same rule as a row icon
            // (no duplicate tile for an application already docked).
            (DragSource::Desktop(i), None, Some(slot)) => {
                if let Some(l) = self.remove_desktop_icon(i) {
                    let mut dock = self.launchers();
                    if !dock
                        .iter()
                        .any(|d| d.drawer.is_none() && d.window_id() == l.window_id())
                    {
                        let rank = slot.saturating_sub(FIRST_LAUNCHER).min(dock.len());
                        dock.insert(rank, l);
                        self.set_dock(dock);
                    }
                }
            }
            // Dropped outside everything: removed, as in Window Maker.
            (DragSource::Tile(i), None, None) => self.remove_from_dock(i),
            (DragSource::Row(from, k), None, None) => {
                self.remove_from_row(from, k);
            }
            // A desktop icon dropped outside everything (still on the
            // desktop) just moves to where it was dropped.
            (DragSource::Desktop(i), None, None) => self.move_desktop_icon(i, at),
            // An appicon dropped on the bare desktop: nothing to do. In
            // Window Maker an appicon stays where it is dropped, but never
            // becomes a launcher — it still belongs to the application, and
            // disappears when the app exits. Persistent desktop icons are a
            // Waystep extension, created only from a dock tile, a drawer, a
            // Clip icon's menu ("Pin to desktop"); they are not
            // created by dragging a running application's icon around,
            // which would pin a launcher at every drop by accident.
            (DragSource::AppIcon(_), None, None) => {}
            // Handled before the `match`.
            (DragSource::DockApp(_), _, _) => {}
        }
    }

    /// Click without a drag on a grabbed tile or icon.
    ///
    /// Only case handled here: a click on a drawer's tile opens or closes
    /// it. `if let Pattern = value` runs the block only if the value matches
    /// the pattern.
    fn click_dock_source(&mut self, source: DragSource) {
        if let DragSource::Tile(i) = source {
            if self.drawer_of(i).is_some() {
                self.toggle_drawer(i);
            }
        }
    }
}

/// Pointer grab during a drag from the dock, an appicon or a row.
///
/// A *grab* captures every pointer event until it ends (see
/// `grabs/mod.rs`). This one moves nothing by itself: it keeps
/// `Waystep::dock_drag` up to date, which the renderer draws, then applies
/// the result on release.
pub struct DockDragGrab {
    start_data: GrabStartData<Waystep>,
    source: DragSource,
    /// Point grabbed within the tile.
    offset: Point<f64, Logical>,
    /// The pointer has moved further than [`DRAG_DISTANCE`]: this is a drag,
    /// not a simple click.
    moved: bool,
}

/// Behavior of the grab: only `motion`, `button` and `unset` have their own
/// logic; the other functions forward the event unchanged.
impl PointerGrab<Waystep> for DockDragGrab {
    /// The pointer moves: past the threshold, the ghost tile follows the
    /// pointer and the insertion rank under it is recomputed.
    fn motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        _focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        handle.motion(data, None, event);
        let delta = event.location - self.start_data.location;
        if !self.moved && delta.x.hypot(delta.y) < DRAG_DISTANCE {
            return;
        }
        if !self.moved {
            tracing::debug!(location = ?event.location, "dock drag past the threshold");
        }
        self.moved = true;
        let at = event.location - self.offset;
        data.dock_drag = Some(DockDrag {
            source: self.source.clone(),
            at: (at.x.round() as i32, at.y.round() as i32).into(),
            slot: data.dock_slot_at(event.location),
        });
    }

    fn relative_motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    /// All buttons released: end of the grab, and the drop (or click) is
    /// handled right after.
    fn button(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if handle.current_pressed().is_empty() {
            let pos = handle.current_location();
            let source = self.source.clone();
            let moved = self.moved;
            // Corner where the dragged tile was drawn: drop position minus
            // the grabbed offset. Desktop icons are created or moved there.
            let corner = pos - self.offset;
            let at: Point<i32, Logical> = (corner.x.round() as i32, corner.y.round() as i32).into();
            // After the grab: changing the dock refreshes the pointer focus,
            // whose lock is held here.
            tracing::debug!(?pos, moved, "dock drag dropped");
            data.loop_handle.insert_idle(move |state| {
                if moved {
                    state.finish_dock_drag(source, pos, at);
                } else {
                    state.click_dock_source(source);
                }
            });
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        details: AxisFrame,
    ) {
        handle.axis(data, details);
    }

    fn frame(&mut self, data: &mut Waystep, handle: &mut PointerInnerHandle<'_, Waystep>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event);
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event);
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event);
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event);
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event);
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event);
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event);
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event);
    }

    fn start_data(&self) -> &GrabStartData<Waystep> {
        &self.start_data
    }

    /// End of the grab, whatever the cause: the ghost tile disappears.
    fn unset(&mut self, data: &mut Waystep) {
        data.dock_drag = None;
    }
}

/// Unit tests of the rank computation (a pure function, no compositor).
/// `use super::*` imports everything the parent module defines.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_state_is_set_aside_next_to_it() {
        assert_eq!(
            unreadable_copy(std::path::Path::new("/home/u/.config/waystep/state.kdl")),
            std::path::Path::new("/home/u/.config/waystep/state.kdl.unreadable")
        );
    }

    /// Ensures the final rank accounts for removing the moved tile (see
    /// [`move_index`]).
    #[test]
    fn move_index_accounts_for_removal() {
        // Launchers a b c (ranks 2 3 4): a dropped after c (rank 5) → end.
        assert_eq!(move_index(0, 3), 2);
        assert_eq!(move_index(2, 0), 0);
        assert_eq!(move_index(1, 1), 1);
        assert_eq!(move_index(1, 2), 1);
    }
}
