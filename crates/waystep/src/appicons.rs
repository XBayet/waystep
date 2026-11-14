// SPDX-License-Identifier: GPL-3.0-or-later
//! Appicons d'application, comme dans Window Maker : chaque application
//! lancée qui n'a pas de tuile dans le dock (ni dans le Clip) a son icône
//! en bas de l'écran, avant les icônes des fenêtres miniaturisées.
//! Double-clic : l'application revient au premier plan (montrée si elle
//! était cachée). Clic droit : Lancer, Cacher / Montrer, Cacher les autres,
//! Garder dans le dock, Fermer les fenêtres.
//!
//! « Cacher » retire toutes les fenêtres de l'application de l'écran (et
//! des autres bureaux) sans les miniaturiser ; elles reviennent où elles
//! étaient.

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

/// Icône d'une application lancée.
pub struct AppIcon {
    /// Identifiant des fenêtres (en minuscules).
    pub id: String,
    pub cache: Option<Cached<(f64, bool)>>,
}

/// Fenêtre d'une application cachée.
pub struct HiddenWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
    /// Bureau où elle se trouvait.
    pub workspace: usize,
}

/// Ce qu'on fait d'une application depuis son menu.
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
    /// Fenêtres d'une application, où qu'elles soient (affichées, sur un
    /// autre bureau, miniaturisées, cachées).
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
            .filter(|w| window_id(w).eq_ignore_ascii_case(id))
            .cloned()
            .collect()
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden
            .iter()
            .any(|h| window_id(&h.window).eq_ignore_ascii_case(id))
    }

    /// Met à jour la rangée d'appicons : une par application lancée sans
    /// tuile, dans l'ordre d'apparition. Rend vrai si elle a changé.
    pub fn refresh_app_icons(&mut self) -> bool {
        self.hidden.retain(|h| h.window.alive());
        let docked: Vec<String> = self
            .launchers()
            .iter()
            .chain(self.clip_launchers())
            .flat_map(|l| std::iter::once(l).chain(l.drawer.iter().flat_map(|d| d.items.iter())))
            .map(|l| l.window_id().to_lowercase())
            .filter(|id| !id.is_empty())
            .collect();
        let mut running: Vec<String> = Vec::new();
        for id in self.running_ids_ordered() {
            if !docked.contains(&id) && !running.contains(&id) {
                running.push(id);
            }
        }
        // Clip qui attire : les applications ouvertes sur ce bureau vont
        // dans sa rangée plutôt qu'en bas de l'écran.
        let attracted: Vec<String> = if self.config.clip_attract {
            running
                .iter()
                .filter(|id| {
                    self.space
                        .elements()
                        .any(|w| crate::dock::window_id(w).eq_ignore_ascii_case(id))
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        running.retain(|id| !attracted.contains(id));
        let changed_attracted = attracted != self.clip_attracted;
        self.clip_attracted = attracted;
        let before: Vec<String> = self.app_icons.iter().map(|a| a.id.clone()).collect();
        // Ordre d'apparition gardé ; les nouvelles à la fin.
        self.app_icons.retain(|a| running.contains(&a.id));
        for id in running {
            if !self.app_icons.iter().any(|a| a.id == id) {
                self.app_icons.push(AppIcon { id, cache: None });
            }
        }
        let after: Vec<String> = self.app_icons.iter().map(|a| a.id.clone()).collect();
        before != after || changed_attracted
    }

    /// Identifiants des applications lancées, dans un ordre stable (celui
    /// de l'espace, puis des bureaux, miniaturisées, cachées).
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

    /// Rectangle de l'appicon d'application `j` (avant les miniaturisées).
    pub fn app_icon_rect(&self, j: usize) -> Option<Rectangle<i32, Logical>> {
        self.icon_slot_rect(j)
    }

    /// Cache toutes les fenêtres de l'application `id`.
    pub fn hide_app(&mut self, id: &str) {
        let focused = self.focused_window();
        let mut hid_focus = false;
        let shown: Vec<Window> = self
            .space
            .elements()
            .filter(|w| window_id(w).eq_ignore_ascii_case(id))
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
                .partition(|(w, _)| window_id(w).eq_ignore_ascii_case(id));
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

    /// Remet à leur place les fenêtres cachées de l'application `id`.
    pub fn show_app(&mut self, id: &str) {
        let (back, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.hidden)
            .into_iter()
            .partition(|h| window_id(&h.window).eq_ignore_ascii_case(id));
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

    /// Ramène l'application au premier plan : montrée si elle était cachée,
    /// puis sa fenêtre la plus récente prend le focus (sur son bureau,
    /// restaurée si elle est miniaturisée).
    pub fn raise_app(&mut self, id: &str) {
        if self.is_hidden(id) {
            self.show_app(id);
        }
        let shown = self
            .space
            .elements()
            .rev()
            .find(|w| window_id(w).eq_ignore_ascii_case(id))
            .cloned();
        if let Some(w) = shown.or_else(|| self.app_windows(id).into_iter().next()) {
            self.show_window(&w);
        }
    }

    /// Une fenêtre cachée qu'on veut voir (barre des tâches…) : son
    /// application revient.
    pub fn unhide_window(&mut self, window: &Window) -> bool {
        if !self.hidden.iter().any(|h| &h.window == window) {
            return false;
        }
        let id = window_id(window);
        self.show_app(&id);
        true
    }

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
                    .filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case(id))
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

    /// Entrées propres à une application lancée (menu d'appicon, et menu
    /// d'une tuile du dock dont l'application tourne).
    pub fn app_entries(&self, id: &str, docked: bool) -> Vec<Entry> {
        let tr = crate::i18n::tr;
        let cmd = |label: &str, op: AppOp| Entry {
            label: tr(label).into(),
            kind: EntryKind::Command(Command::App(op, id.to_owned())),
        };
        let mut entries = Vec::new();
        if !docked {
            entries.push(cmd("Lancer", AppOp::Launch));
        }
        entries.push(if self.is_hidden(id) {
            cmd("Montrer", AppOp::Show)
        } else {
            cmd("Cacher", AppOp::Hide)
        });
        entries.push(cmd("Cacher les autres", AppOp::HideOthers));
        if !docked {
            entries.push(cmd("Garder dans le dock", AppOp::KeepInDock));
        }
        entries.push(cmd("Fermer les fenêtres", AppOp::CloseAll));
        entries
    }

    /// Menu de l'appicon d'application `j`.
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
