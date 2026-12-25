// SPDX-License-Identifier: GPL-3.0-or-later
//! Application appicons, as in Window Maker: every running application that
//! has no tile in the dock (nor in the Clip) gets its icon at the bottom of
//! the screen, before the icons of miniaturized windows. Double click: the
//! application comes back to the foreground (shown if it was hidden). Right
//! click: Launch, Hide / Show, Hide others, Keep in dock, Close windows.
//!
//! "Hide" removes all of the application's windows from the screen (and
//! from the other workspaces) without miniaturizing them; they come back
//! where they were.
//!
//! # Role in the whole
//!
//! An application is identified by the identifier of its windows
//! (`dock::window_id`: the Wayland app_id or the X11 class), compared
//! case-insensitively. This module:
//! - keeps up to date the list `state.app_icons` of applications running
//!   without a tile, and the list `state.clip_attracted` of applications the
//!   Clip attracts ([`Waystep::refresh_app_icons`], called by `render.rs`
//!   before each render of the primary output);
//! - hides and shows applications (`state.hidden`);
//! - provides the menu entries shared by appicons, dock tiles and row icons
//!   ([`Waystep::app_entries`]).
//!
//! Appicons are rendered in `render.rs`, and positioned in `shell.rs`
//! (`icon_slot_rect`).
//!
//! Reminder: a window can be in four places. In the Smithay "space"
//! (`state.space`), which holds the shown windows of the current workspace;
//! in another workspace's list (`workspaces[i].windows`); among the
//! miniaturized ones; or among the hidden ones. Hiding removes the window
//! from the space (`unmap_elem`) without destroying it: the client knows
//! nothing about it, apart from losing the "activated" state.
//!
//! Rust notions: iterators chained over several sources (`chain`,
//! `flat_map`), `retain` (in-place filtering of a vector), `std::mem::take`
//! (take a field's contents while leaving an empty value in it, so that it
//! can be consumed then put back), `partition` (split a list in two
//! according to a criterion).

use smithay::{
    desktop::Window,
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::{
    dock::window_id,
    menu::{Command, Entry, EntryKind, Menu},
    shell::{close_window, set_activated, window_data, Cached},
    Waystep,
};
use waystep_config::app_ids_match;

/// Icon of a running application.
///
/// The cache is keyed by (scale, hidden): a hidden application has its
/// appicon dimmed.
pub struct AppIcon {
    /// Identifier of the windows (lowercase).
    pub id: String,
    pub cache: Option<Cached<(f64, bool)>>,
}

/// Window of a hidden application.
///
/// Keeps what is needed to put the window back exactly where it was: its
/// position and its workspace.
pub struct HiddenWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
    /// Workspace it was on.
    pub workspace: usize,
}

/// What to do with an application from its menu.
///
/// Carried by `menu::Command::App` together with the application's
/// identifier; run by [`Waystep::app_op`].
#[derive(Debug, Clone)]
pub enum AppOp {
    Launch,
    Hide,
    Show,
    HideOthers,
    KeepInDock,
    CloseAll,
}

impl Waystep {
    /// Windows of an application, wherever they are (shown, on another
    /// workspace, miniaturized, hidden).
    ///
    /// The four sources are chained into a single iterator, filtered (live,
    /// managed windows, case-insensitively equal identifier), then copied
    /// into a vector. `flat_map` flattens each workspace's window list into
    /// a single sequence.
    pub fn app_windows(&self, id: &str) -> Vec<Window> {
        self.space
            .elements()
            .chain(
                self.workspaces
                    .iter()
                    .flat_map(|w| w.windows.iter().map(|(w, _)| w)),
            )
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .chain(self.hidden.iter().map(|h| &h.window))
            .filter(|w| w.alive() && !window_data(w).borrow().unmanaged)
            .filter(|w| app_ids_match(id, &window_id(w)))
            .cloned()
            .collect()
    }

    /// True if at least one window of the application is hidden.
    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden
            .iter()
            .any(|h| app_ids_match(id, &window_id(&h.window)))
    }

    /// Updates the row of appicons: one per application running without a
    /// tile, in order of appearance. Returns true if it changed.
    ///
    /// Called by `render.rs` on every frame of the primary output; the
    /// returned value is not used there.
    pub fn refresh_app_icons(&mut self) -> bool {
        // Step 1: forget hidden windows whose client has gone, then collect
        // the identifiers already represented by a tile: dock, Clip of the
        // current workspace, and drawer contents. `std::iter::once` builds a
        // one-item iterator, which allows putting each launcher followed by
        // its possible drawer into a single sequence.
        self.hidden.retain(|h| h.window.alive());
        let docked: Vec<String> = self
            .launchers()
            .iter()
            .chain(self.clip_launchers())
            .flat_map(|l| std::iter::once(l).chain(l.drawer.iter().flat_map(|d| d.items.iter())))
            .map(|l| l.window_id().to_lowercase())
            .filter(|id| !id.is_empty())
            .collect();
        // Step 2: applications running without a tile, without duplicates, in
        // the stable order of `running_ids_ordered`.
        let mut running: Vec<String> = Vec::new();
        for id in self.running_ids_ordered() {
            if !docked.iter().any(|d| app_ids_match(d, &id)) && !running.contains(&id) {
                running.push(id);
            }
        }
        // Attracting Clip: applications open on this workspace go into its
        // row rather than at the bottom of the screen.
        let attracted: Vec<String> = if self.config.clip_attract {
            running
                .iter()
                .filter(|id| {
                    self.space
                        .elements()
                        .any(|w| app_ids_match(id, &window_id(w)))
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        // Step 3: attracted applications leave the bottom row.
        running.retain(|id| !attracted.contains(id));
        // Applications whose `app` block says `no-appicon`.
        running.retain(|id| !self.attributes_for_id(id).is_some_and(|a| a.no_appicon));
        let changed_attracted = attracted != self.clip_attracted;
        self.clip_attracted = attracted;
        // Step 4: update `app_icons` while keeping the existing entries (and
        // their cache), and compare the list before and after.
        let before: Vec<String> = self.app_icons.iter().map(|a| a.id.clone()).collect();
        // Order of appearance kept; new ones at the end.
        self.app_icons.retain(|a| running.contains(&a.id));
        for id in running {
            if !self.app_icons.iter().any(|a| a.id == id) {
                self.app_icons.push(AppIcon { id, cache: None });
            }
        }
        let after: Vec<String> = self.app_icons.iter().map(|a| a.id.clone()).collect();
        before != after || changed_attracted
    }

    /// Identifiers of running applications, in a stable order (that of the
    /// space, then the workspaces, miniaturized, hidden).
    fn running_ids_ordered(&self) -> Vec<String> {
        self.space
            .elements()
            .chain(
                self.workspaces
                    .iter()
                    .flat_map(|w| w.windows.iter().map(|(w, _)| w)),
            )
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .chain(self.hidden.iter().map(|h| &h.window))
            .filter(|w| w.alive() && !window_data(w).borrow().unmanaged)
            .map(|w| window_id(w).to_lowercase())
            .filter(|id| !id.is_empty())
            .collect()
    }

    /// Rectangle of application appicon `j` (before the miniaturized ones).
    pub fn app_icon_rect(&self, j: usize) -> Option<Rectangle<i32, Logical>> {
        self.icon_slot_rect(j)
    }

    /// Hides all windows of application `id`.
    ///
    /// Step 1: shown windows are removed from the space, lose the
    /// "activated" state, and are remembered with their position. Step 2:
    /// those of the other workspaces are removed from their list in the same
    /// way. Step 3: if the active window was hidden, focus moves to the top
    /// window of the remaining stack. Miniaturized windows are not touched.
    ///
    /// `hid_focus |= …` is a cumulative "or": it becomes true as soon as one
    /// of the hidden windows had the focus. Shown windows are first copied
    /// into `shown`, because the space cannot be modified while it is being
    /// iterated.
    pub fn hide_app(&mut self, id: &str) {
        let focused = self.focused_window();
        let mut hid_focus = false;
        let shown: Vec<Window> = self
            .space
            .elements()
            .filter(|w| app_ids_match(id, &window_id(w)))
            .cloned()
            .collect();
        for w in shown {
            let Some(location) = self.space.element_location(&w) else {
                continue;
            };
            hid_focus |= focused.as_ref() == Some(&w);
            self.space.unmap_elem(&w);
            set_activated(&w, false);
            self.hidden.push(HiddenWindow {
                window: w,
                location,
                workspace: self.current_workspace,
            });
        }
        for (i, ws) in self.workspaces.iter_mut().enumerate() {
            let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut ws.windows)
                .into_iter()
                .partition(|(w, _)| app_ids_match(id, &window_id(w)));
            ws.windows = kept;
            self.hidden
                .extend(gone.into_iter().map(|(window, location)| HiddenWindow {
                    window,
                    location,
                    workspace: i,
                }));
        }
        if hid_focus {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer_focus();
    }

    /// Puts the hidden windows of application `id` back in place.
    ///
    /// Each window goes back to its workspace: into the space if it is the
    /// current workspace (or if its workspace no longer exists), otherwise
    /// into that workspace's list. `restack` then puts the layers back in
    /// order (always-on-top or always-below windows).
    pub fn show_app(&mut self, id: &str) {
        let (back, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.hidden)
            .into_iter()
            .partition(|h| app_ids_match(id, &window_id(&h.window)));
        self.hidden = kept;
        for h in back {
            if h.workspace == self.current_workspace || h.workspace >= self.workspaces.len() {
                self.space.map_element(h.window, h.location, false);
            } else {
                self.workspaces[h.workspace]
                    .windows
                    .push((h.window, h.location));
            }
        }
        self.restack();
    }

    /// Brings the application back to the foreground: shown if it was
    /// hidden, then its most recent window takes the focus (on its
    /// workspace, restored if it is miniaturized).
    ///
    /// The most recent window is the topmost in the space; failing that
    /// (application on another workspace or miniaturized), the first one
    /// found by `app_windows`. `show_window` switches workspace or restores
    /// as needed.
    pub fn raise_app(&mut self, id: &str) {
        if self.is_hidden(id) {
            self.show_app(id);
        }
        let shown = self
            .space
            .elements()
            .rev()
            .find(|w| app_ids_match(id, &window_id(w)))
            .cloned();
        if let Some(w) = shown.or_else(|| self.app_windows(id).into_iter().next()) {
            self.show_window(&w);
        }
    }

    /// A hidden window that someone wants to see (task bar…): its
    /// application comes back.
    ///
    /// Used by `workspace.rs` when a specific window must be shown. Returns
    /// false if the window was not hidden. The whole application comes back,
    /// not just this window.
    pub fn unhide_window(&mut self, window: &Window) -> bool {
        if !self.hidden.iter().any(|h| &h.window == window) {
            return false;
        }
        let id = window_id(window);
        self.show_app(&id);
        true
    }

    /// Runs an operation from the application menu.
    ///
    /// "Launch" starts a new instance from the launcher derived from one of
    /// its windows. "Hide others" hides the applications shown on the
    /// current workspace (and their windows on the other workspaces), then
    /// brings this one back. "Close windows" politely asks each window to
    /// close (the client may refuse, for example to offer to save).
    pub fn app_op(&mut self, op: AppOp, id: &str) {
        match op {
            AppOp::Launch => {
                if let Some(l) = self
                    .app_windows(id)
                    .first()
                    .and_then(|w| self.launcher_for(w))
                {
                    crate::spawn(&l.command);
                }
            }
            AppOp::Hide => self.hide_app(id),
            AppOp::Show => self.raise_app(id),
            AppOp::HideOthers => {
                let others: Vec<String> = self
                    .space
                    .elements()
                    .map(|w| window_id(w).to_lowercase())
                    .filter(|w| !w.is_empty() && !app_ids_match(id, w))
                    .collect();
                for other in others {
                    self.hide_app(&other);
                }
                self.raise_app(id);
            }
            AppOp::KeepInDock => {
                if let Some(w) = self.app_windows(id).first().cloned() {
                    self.keep_in_dock(&w, None);
                }
            }
            AppOp::CloseAll => {
                for w in self.app_windows(id) {
                    close_window(&w);
                }
            }
        }
    }

    /// Entries specific to a running application (appicon menu, and menu of
    /// a dock tile whose application is running).
    ///
    /// `docked` true (dock tile, row launcher): "Launch" and "Keep in dock"
    /// are left out, since the caller already has its own entries. The
    /// closure `cmd` captures `id` by reference and builds one entry per
    /// operation.
    pub fn app_entries(&self, id: &str, docked: bool) -> Vec<Entry> {
        let tr = crate::i18n::tr;
        let cmd = |label: &str, op: AppOp| Entry {
            icon: None,
            label: tr(label).into(),
            kind: EntryKind::Command(Command::App(op, id.to_owned())),
        };
        let mut entries = Vec::new();
        if !docked {
            entries.push(cmd("Launch", AppOp::Launch));
        }
        entries.push(if self.is_hidden(id) {
            cmd("Unhide", AppOp::Show)
        } else {
            cmd("Hide", AppOp::Hide)
        });
        entries.push(cmd("Hide others", AppOp::HideOthers));
        if !docked {
            entries.push(cmd("Keep in dock", AppOp::KeepInDock));
        }
        entries.push(cmd("Close windows", AppOp::CloseAll));
        entries
    }

    /// Menu of application appicon `j`.
    ///
    /// The title is the app_id of one of its windows, otherwise the
    /// appicon's lowercase identifier.
    pub fn app_icon_menu(&self, j: usize) -> Option<Menu> {
        let id = &self.app_icons.get(j)?.id;
        let title = self
            .app_windows(id)
            .first()
            .map(|w| crate::shell::title_and_app_id(w).1)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| id.clone());
        Some(Menu {
            title,
            entries: self.app_entries(id, false),
        })
    }
}
