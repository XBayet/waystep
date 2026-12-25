// SPDX-License-Identifier: GPL-3.0-or-later
//! Rows of icons opened to the left of the dock: the Clip's row (icons kept
//! on the current workspace, and those it attracts) and that of an open
//! drawer. Appicons and dock tiles can be dragged into them; an icon dropped
//! outside any row is removed.
//!
//! # Role in the whole
//!
//! The dock is a column of tiles along the screen edge: the logo (index 0),
//! the Clip (index 1), then the launchers (see `dock.rs`). A row extends
//! horizontally to the left from the dock's left edge, at the height of the
//! tile that opens it: the Clip for the Clip's row, the drawer's tile for a
//! drawer.
//!
//! This module provides the rows' contents ([`Waystep::row_items`]), their
//! geometry (for rendering in `render.rs` and hit-testing in `shell.rs`),
//! and the modifications (insertion, removal, move) called by `dock.rs`'s
//! drag and drop and by the menus. Launchers kept by the Clip belong to the
//! current workspace (`workspaces[n].clip`); those of a drawer, to the
//! launcher of the dock tile. Every modification is written to the state
//! file (`persist_state`).
//!
//! # Notions found here
//!
//! - Returned mutable borrow (`Option<&mut Vec<Launcher>>`): a function
//!   gives write access to part of the state, and the compiler forbids
//!   touching the rest of `self` while that access is in use.
//! - `type`: a type alias, which gives a short name to a long type.
//! - `HashMap`: hash table (key → value dictionary).

use std::collections::HashMap;

use smithay::{
    desktop::Window,
    utils::{Logical, Point, Rectangle},
};
use waystep_config::{Drawer, Launcher};

use crate::{
    dock::{move_index, FIRST_LAUNCHER},
    shell::Cached,
    Waystep,
};

/// Row of icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
///
/// `Row` is `Copy`: it fits in an integer and is passed by value.
pub enum Row {
    Clip,
    /// Drawer of dock tile `i`.
    Drawer(usize),
}

/// Icon of a row.
#[derive(Debug, Clone, PartialEq)]
///
/// A launcher is kept (saved in the configuration or the state); an
/// attracted application is only shown, as long as it has a window on the
/// current workspace (see `appicons.rs`).
pub enum RowItem {
    Launcher(Launcher),
    /// Appicon of an application attracted by the Clip (not kept).
    Attracted(String),
}

impl RowItem {
    /// Identifier of the application's windows.
    ///
    /// For a launcher, derived from its configuration; for an attracted
    /// application, it is the identifier itself. Used to know whether the
    /// application is running.
    pub fn window_id(&self) -> String {
        match self {
            RowItem::Launcher(l) => l.window_id(),
            RowItem::Attracted(id) => id.clone(),
        }
    }
}

/// Cache of row icons: (icon or command, running, hidden) → pixmap.
///
/// The key is computed by `render::row_key`; the value keeps the scale at
/// which the pixmap was drawn. Emptied on theme change (`set_theme`, in
/// `ipc.rs`).
pub type RowCache = HashMap<(String, bool, bool), Cached<f64>>;

impl Waystep {
    /// Icons of the row.
    ///
    /// Collapsed Clip: empty row. Expanded Clip: its kept launchers, then
    /// the attracted applications. Drawer: its launchers (empty if the tile
    /// is no longer a drawer). The guard `if self.clip_collapsed` in the
    /// `match` pattern is tested before the general `Row::Clip` case.
    /// Returns a fresh vector (a copy): the caller can then modify the state
    /// without a borrow conflict.
    pub fn row_items(&self, row: Row) -> Vec<RowItem> {
        match row {
            Row::Clip if self.clip_collapsed => Vec::new(),
            Row::Clip => self
                .clip_launchers()
                .iter()
                .cloned()
                .map(RowItem::Launcher)
                .chain(self.clip_attracted.iter().cloned().map(RowItem::Attracted))
                .collect(),
            Row::Drawer(i) => self
                .drawer_of(i)
                .map(|d| d.items.iter().cloned().map(RowItem::Launcher).collect())
                .unwrap_or_default(),
        }
    }

    /// Open rows: the Clip, and the open drawer if there is one.
    ///
    /// `open_drawer` may refer to a tile that is no longer a drawer (dock
    /// modified in the meantime): `filter` discards it.
    pub fn open_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Clip];
        if let Some(i) = self.open_drawer.filter(|&i| self.drawer_of(i).is_some()) {
            rows.push(Row::Drawer(i));
        }
        rows
    }

    /// Drawer of dock tile `i`, if that tile is one. Each `?` gives up with
    /// `None` at the first missing link (no tile, no launcher, launcher
    /// without a drawer). The result is a borrow into `self`, valid as long
    /// as `self` is not modified.
    pub fn drawer_of(&self, i: usize) -> Option<&Drawer> {
        self.dock.get(i)?.launcher.as_ref()?.drawer.as_ref()
    }

    /// Slot `k` of a row: to the left of the dock, at the height of its tile.
    ///
    /// Slot 0 is the closest to the dock; the following ones move away to
    /// the left. Slots are the size of a tile.
    pub fn row_rect(&self, row: Row, k: usize) -> Option<Rectangle<i32, Logical>> {
        let anchor = match row {
            Row::Clip => self.dock_tile_rect(1)?,
            Row::Drawer(i) => self.dock_tile_rect(i)?,
        };
        // Left edge of the dock (several columns when it is full).
        let left = (0..self.dock.len() + self.dockapps.len())
            .filter_map(|j| self.dock_tile_rect(j))
            .map(|r| r.loc.x)
            .min()
            .unwrap_or(anchor.loc.x);
        let s = anchor.size.w;
        Some(Rectangle::new(
            (left - s * (k as i32 + 1), anchor.loc.y).into(),
            anchor.size,
        ))
    }

    /// Row icon under `pos`.
    ///
    /// Used by `shell.rs` to know what is under the pointer.
    pub fn row_item_at(&self, pos: Point<f64, Logical>) -> Option<(Row, usize)> {
        self.open_rows().into_iter().find_map(|row| {
            (0..self.row_items(row).len())
                .find(|&k| {
                    self.row_rect(row, k)
                        .is_some_and(|r| r.to_f64().contains(pos))
                })
                .map(|k| (row, k))
        })
    }

    /// Insertion index in a row during a drag: over an icon (right half:
    /// before it, since the row runs to the left), over the free slot at the
    /// end, or over the Clip / drawer tile itself.
    ///
    /// For the Clip, only kept launchers count (`n`): nothing is inserted
    /// among the attracted applications. Dropping on the Clip or drawer tile
    /// appends at the end. `0..=n` is a range that includes `n`, the free
    /// slot at the end of the row.
    pub fn row_slot_at(&self, pos: Point<f64, Logical>) -> Option<(Row, usize)> {
        self.open_rows().into_iter().find_map(|row| {
            let n = match row {
                Row::Clip => self.clip_launchers().len(),
                Row::Drawer(_) => self.row_items(row).len(),
            };
            let anchor = match row {
                Row::Clip => self.dock_tile_rect(1)?,
                Row::Drawer(i) => self.dock_tile_rect(i)?,
            };
            if anchor.to_f64().contains(pos) {
                return Some((row, n));
            }
            (0..=n).find_map(|k| {
                let rect = self.row_rect(row, k)?;
                if !rect.to_f64().contains(pos) {
                    return None;
                }
                let before = pos.x >= rect.loc.x as f64 + rect.size.w as f64 / 2.0;
                Some((row, if before { k } else { (k + 1).min(n) }))
            })
        })
    }

    // --- Modifications -------------------------------------------------------

    /// (Kept) launchers of a row, modifiable.
    ///
    /// Clip: the kept launchers of the current workspace. Drawer: those of
    /// the tile. `None` if the row no longer exists.
    fn row_launchers_mut(&mut self, row: Row) -> Option<&mut Vec<Launcher>> {
        match row {
            Row::Clip => {
                let n = self.current_workspace;
                self.workspaces.get_mut(n).map(|w| &mut w.clip)
            }
            Row::Drawer(i) => self
                .dock
                .get_mut(i)?
                .launcher
                .as_mut()?
                .drawer
                .as_mut()
                .map(|d| &mut d.items),
        }
    }

    /// A row changed: dock tiles (drawers) recomputed, state written.
    ///
    /// The drawer tile's cache is emptied so that it gets redrawn. The
    /// pointer focus is recomputed, since what is under it has changed.
    fn rows_changed(&mut self, row: Row) {
        if let Row::Drawer(i) = row {
            if let Some(t) = self.dock.get_mut(i) {
                t.cache = None;
            }
        }
        self.persist_state();
        self.refresh_pointer_focus();
    }

    /// Inserts a launcher at index `slot` of a row (clamped to the end if it
    /// goes past). Called when a tile or an appicon is dropped, and by "Keep
    /// in the Clip". Silently refused for a drawer inside a drawer, or for an
    /// application already present (case-insensitive identifier
    /// comparison).
    pub fn insert_in_row(&mut self, row: Row, slot: usize, launcher: Launcher) {
        // No drawer inside a drawer; not the same application twice.
        if launcher.drawer.is_some() && matches!(row, Row::Drawer(_)) {
            return;
        }
        let id = launcher.window_id().to_lowercase();
        let Some(items) = self.row_launchers_mut(row) else {
            return;
        };
        if launcher.drawer.is_none()
            && !id.is_empty()
            && items.iter().any(|l| l.window_id().to_lowercase() == id)
        {
            return;
        }
        let at = slot.min(items.len());
        items.insert(at, launcher);
        self.rows_changed(row);
    }

    /// Removes icon `k` from a row and returns its launcher (so that a drag
    /// can drop it elsewhere). `None` if the index does not refer to a kept
    /// launcher.
    pub fn remove_from_row(&mut self, row: Row, k: usize) -> Option<Launcher> {
        let items = self.row_launchers_mut(row)?;
        if k >= items.len() {
            return None;
        }
        let l = items.remove(k);
        self.rows_changed(row);
        Some(l)
    }

    /// Moves an icon within its row, from `from` to insertion index `slot`.
    /// `move_index` corrects the index when the icon came from before (the
    /// removal shifts the following ones by one).
    pub fn move_in_row(&mut self, row: Row, from: usize, slot: usize) {
        let Some(items) = self.row_launchers_mut(row) else {
            return;
        };
        if from >= items.len() {
            return;
        }
        let to = move_index(from, slot.min(items.len()));
        if to == from {
            return;
        }
        let l = items.remove(from);
        items.insert(to, l);
        self.rows_changed(row);
    }

    /// Double click on a row icon.
    ///
    /// Running application: it comes back to the foreground. Otherwise, the
    /// launcher is run. `.cloned()` copies the item so as not to keep a
    /// borrow on the list while the state is modified.
    pub fn activate_row_item(&mut self, row: Row, k: usize) {
        let Some(item) = self.row_items(row).get(k).cloned() else {
            return;
        };
        let id = item.window_id();
        if !id.is_empty() && !self.app_windows(&id).is_empty() {
            self.raise_app(&id);
        } else if let RowItem::Launcher(l) = item {
            crate::spawn(&l.command);
        }
    }

    /// Opens or closes the drawer of tile `i`.
    pub fn toggle_drawer(&mut self, i: usize) {
        self.open_drawer = if self.open_drawer == Some(i) {
            None
        } else {
            Some(i)
        };
        self.refresh_pointer_focus();
    }

    /// Creates an empty drawer after dock tile `i`.
    ///
    /// The dock is rebuilt from the list of its launchers: dock tile `i` is
    /// launcher `i - FIRST_LAUNCHER`, so the drawer is inserted right after,
    /// at index `i - FIRST_LAUNCHER + 1` (0 for the logo or the Clip). The
    /// drawer is numbered from the count of existing drawers and opens right
    /// away. `..Default::default()` fills the launcher's other fields with
    /// their default values.
    pub fn new_drawer(&mut self, i: usize) {
        let mut dock = self.launchers();
        let n = dock.iter().filter(|l| l.drawer.is_some()).count() + 1;
        let at = i.saturating_sub(FIRST_LAUNCHER - 1).min(dock.len());
        dock.insert(
            at,
            Launcher {
                icon: Some("folder".into()),
                drawer: Some(Drawer {
                    name: format!("{} {n}", crate::i18n::tr("Drawer")),
                    items: Vec::new(),
                }),
                ..Default::default()
            },
        );
        self.set_dock(dock);
        self.open_drawer = Some(at + FIRST_LAUNCHER);
    }

    /// Collapses or expands the Clip.
    pub fn toggle_clip_collapsed(&mut self) {
        self.clip_collapsed = !self.clip_collapsed;
        self.persist_state();
        self.refresh_pointer_focus();
    }

    /// Launcher for a row icon (attracted ones do not have one yet).
    ///
    /// For an attracted application, the launcher is derived from one of its
    /// windows (`.desktop` file or command line, see `dock.rs`).
    pub fn row_item_launcher(&self, row: Row, k: usize) -> Option<Launcher> {
        match self.row_items(row).get(k)? {
            RowItem::Launcher(l) => Some(l.clone()),
            RowItem::Attracted(id) => {
                let w: Window = self.app_windows(id).first()?.clone();
                self.launcher_for(&w)
            }
        }
    }

    /// Menu of a row icon (right click).
    ///
    /// Entries: "Launch" (launch) for a launcher, application entries if it
    /// is running (see `appicons.rs`), then removal or "Keep in Clip"
    /// (keep in the Clip) depending on the kind of icon. The title is the
    /// program's name or the attracted application's identifier.
    /// `let tr = crate::i18n::tr;` stores a function in a variable, to
    /// shorten the calls.
    pub fn row_item_menu(&self, row: Row, k: usize) -> Option<crate::menu::Menu> {
        use crate::menu::{Command, Entry, EntryKind};
        let item = self.row_items(row).get(k)?.clone();
        let id = item.window_id();
        let tr = crate::i18n::tr;
        let mut entries = Vec::new();
        if let RowItem::Launcher(_) = &item {
            entries.push(Entry {
                icon: None,
                label: tr("Launch").into(),
                kind: EntryKind::Command(Command::RowLaunch(row, k)),
            });
            entries.push(Entry {
                icon: None,
                label: tr("Pin to desktop").into(),
                kind: EntryKind::Command(Command::DesktopFromRow(row, k)),
            });
        }
        if !id.is_empty() && !self.app_windows(&id).is_empty() {
            entries.extend(self.app_entries(&id, matches!(item, RowItem::Launcher(_))));
        }
        match (&item, row) {
            (RowItem::Launcher(_), Row::Clip) => entries.push(Entry {
                icon: None,
                label: tr("Remove from Clip").into(),
                kind: EntryKind::Command(Command::RowRemove(row, k)),
            }),
            (RowItem::Launcher(_), Row::Drawer(_)) => entries.push(Entry {
                icon: None,
                label: tr("Remove from drawer").into(),
                kind: EntryKind::Command(Command::RowRemove(row, k)),
            }),
            (RowItem::Attracted(_), _) => entries.push(Entry {
                icon: None,
                label: tr("Keep in Clip").into(),
                kind: EntryKind::Command(Command::RowKeep(k)),
            }),
        }
        let title = match &item {
            RowItem::Launcher(l) => l
                .command
                .first()
                .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
                .unwrap_or_default(),
            RowItem::Attracted(id) => id.clone(),
        };
        Some(crate::menu::Menu { title, entries })
    }
}
