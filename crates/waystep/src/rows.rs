// SPDX-License-Identifier: GPL-3.0-or-later
//! Rangées d'icônes ouvertes à gauche du dock : celle du Clip (icônes
//! retenues sur le bureau courant, et celles qu'il attire) et celle d'un
//! tiroir ouvert. On y glisse des appicons, des tuiles du dock ; une icône
//! lâchée hors de toute rangée est retirée.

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

/// Rangée d'icônes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Clip,
    /// Tiroir de la tuile du dock `i`.
    Drawer(usize),
}

/// Icône d'une rangée.
#[derive(Debug, Clone, PartialEq)]
pub enum RowItem {
    Launcher(Launcher),
    /// Appicon d'application attirée par le Clip (non retenue).
    Attracted(String),
}

impl RowItem {
    /// Identifiant des fenêtres de l'application.
    pub fn window_id(&self) -> String {
        match self {
            RowItem::Launcher(l) => l.window_id(),
            RowItem::Attracted(id) => id.clone(),
        }
    }
}

/// Cache des icônes de rangées : (icône ou commande, lancée, cachée) → pixmap.
pub type RowCache = HashMap<(String, bool, bool), Cached<f64>>;

impl Waystep {
    /// Icônes de la rangée.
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

    /// Rangées ouvertes : le Clip, et le tiroir ouvert s'il y en a un.
    pub fn open_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Clip];
        if let Some(i) = self.open_drawer.filter(|&i| self.drawer_of(i).is_some()) {
            rows.push(Row::Drawer(i));
        }
        rows
    }

    pub fn drawer_of(&self, i: usize) -> Option<&Drawer> {
        self.dock.get(i)?.launcher.as_ref()?.drawer.as_ref()
    }

    /// Case `k` d'une rangée : à gauche du dock, à la hauteur de sa tuile.
    pub fn row_rect(&self, row: Row, k: usize) -> Option<Rectangle<i32, Logical>> {
        let anchor = match row {
            Row::Clip => self.dock_tile_rect(1)?,
            Row::Drawer(i) => self.dock_tile_rect(i)?,
        };
        // Bord gauche du dock (plusieurs colonnes quand il est plein).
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

    /// Icône de rangée sous `pos`.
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

    /// Rang d'insertion dans une rangée pendant un glisser : sur une icône
    /// (moitié droite : avant elle, la rangée allant vers la gauche), sur la
    /// case libre au bout, ou sur la tuile du Clip / du tiroir elle-même.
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

    /// Lanceurs (retenus) d'une rangée, modifiables.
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

    /// Une rangée a changé : tuiles du dock (tiroirs) recalculées, état écrit.
    fn rows_changed(&mut self, row: Row) {
        if let Row::Drawer(i) = row {
            if let Some(t) = self.dock.get_mut(i) {
                t.cache = None;
            }
        }
        self.persist_state();
        self.refresh_pointer_focus();
    }

    pub fn insert_in_row(&mut self, row: Row, slot: usize, launcher: Launcher) {
        // Pas de tiroir dans un tiroir ; pas deux fois la même application.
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

    pub fn remove_from_row(&mut self, row: Row, k: usize) -> Option<Launcher> {
        let items = self.row_launchers_mut(row)?;
        if k >= items.len() {
            return None;
        }
        let l = items.remove(k);
        self.rows_changed(row);
        Some(l)
    }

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

    /// Double-clic sur une icône de rangée.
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

    /// Ouvre ou referme le tiroir de la tuile `i`.
    pub fn toggle_drawer(&mut self, i: usize) {
        self.open_drawer = if self.open_drawer == Some(i) {
            None
        } else {
            Some(i)
        };
        self.refresh_pointer_focus();
    }

    /// Crée un tiroir vide après la tuile `i` du dock.
    pub fn new_drawer(&mut self, i: usize) {
        let mut dock = self.launchers();
        let n = dock.iter().filter(|l| l.drawer.is_some()).count() + 1;
        let at = i.saturating_sub(FIRST_LAUNCHER - 1).min(dock.len());
        dock.insert(
            at,
            Launcher {
                icon: Some("folder".into()),
                drawer: Some(Drawer {
                    name: format!("{} {n}", crate::i18n::tr("Tiroir")),
                    items: Vec::new(),
                }),
                ..Default::default()
            },
        );
        self.set_dock(dock);
        self.open_drawer = Some(at + FIRST_LAUNCHER);
    }

    /// Replie ou déplie le Clip.
    pub fn toggle_clip_collapsed(&mut self) {
        self.clip_collapsed = !self.clip_collapsed;
        self.persist_state();
        self.refresh_pointer_focus();
    }

    /// Lanceur pour une icône de rangée (les attirées n'en ont pas encore).
    pub fn row_item_launcher(&self, row: Row, k: usize) -> Option<Launcher> {
        match self.row_items(row).get(k)? {
            RowItem::Launcher(l) => Some(l.clone()),
            RowItem::Attracted(id) => {
                let w: Window = self.app_windows(id).first()?.clone();
                self.launcher_for(&w)
            }
        }
    }

    /// Menu d'une icône de rangée (clic droit).
    pub fn row_item_menu(&self, row: Row, k: usize) -> Option<crate::menu::Menu> {
        use crate::menu::{Command, Entry, EntryKind};
        let item = self.row_items(row).get(k)?.clone();
        let id = item.window_id();
        let tr = crate::i18n::tr;
        let mut entries = Vec::new();
        if let RowItem::Launcher(_) = &item {
            entries.push(Entry {
                label: tr("Lancer").into(),
                kind: EntryKind::Command(Command::RowLaunch(row, k)),
            });
        }
        if !id.is_empty() && !self.app_windows(&id).is_empty() {
            entries.extend(self.app_entries(&id, matches!(item, RowItem::Launcher(_))));
        }
        match (&item, row) {
            (RowItem::Launcher(_), Row::Clip) => entries.push(Entry {
                label: tr("Retirer du Clip").into(),
                kind: EntryKind::Command(Command::RowRemove(row, k)),
            }),
            (RowItem::Launcher(_), Row::Drawer(_)) => entries.push(Entry {
                label: tr("Retirer du tiroir").into(),
                kind: EntryKind::Command(Command::RowRemove(row, k)),
            }),
            (RowItem::Attracted(_), _) => entries.push(Entry {
                label: tr("Garder dans le Clip").into(),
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
