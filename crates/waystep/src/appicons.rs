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
//!
//! # Rôle dans l'ensemble
//!
//! Une application est désignée par l'identifiant de ses fenêtres
//! (`dock::window_id` : l'app_id Wayland ou la classe X11), comparé sans
//! tenir compte de la casse. Ce module :
//! - tient à jour la liste `state.app_icons` des applications lancées sans
//!   tuile, et la liste `state.clip_attracted` des applications que le Clip
//!   attire ([`Waystep::refresh_app_icons`], appelée par `render.rs` avant
//!   chaque rendu de la sortie principale) ;
//! - cache et montre les applications (`state.hidden`) ;
//! - fournit les entrées de menu communes aux appicons, aux tuiles du dock
//!   et aux icônes de rangée ([`Waystep::app_entries`]).
//!
//! Le rendu des appicons est dans `render.rs`, leur position dans `shell.rs`
//! (`icon_slot_rect`).
//!
//! Rappel : une fenêtre peut se trouver à quatre endroits. Dans l'« espace »
//! Smithay (`state.space`), qui contient les fenêtres affichées du bureau
//! courant ; dans la liste d'un autre bureau (`workspaces[i].windows`) ;
//! parmi les miniaturisées ; ou parmi les cachées. Cacher retire la fenêtre
//! de l'espace (`unmap_elem`) sans la détruire : le client n'en sait rien,
//! à part la perte de l'état « activée ».
//!
//! Notions Rust : itérateurs chaînés sur plusieurs sources (`chain`,
//! `flat_map`), `retain` (filtrage d'un vecteur sur place),
//! `std::mem::take` (prendre le contenu d'un champ en y laissant une valeur
//! vide, pour pouvoir le consommer puis le remettre), `partition` (couper
//! une liste en deux selon un critère).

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
///
/// Le cache a pour clé (scale, cachée) : une application cachée a son
/// appicon atténuée.
pub struct AppIcon {
    /// Identifiant des fenêtres (en minuscules).
    pub id: String,
    pub cache: Option<Cached<(f64, bool)>>,
}

/// Fenêtre d'une application cachée.
///
/// Garde ce qu'il faut pour remettre la fenêtre exactement où elle était :
/// sa position et son bureau.
pub struct HiddenWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
    /// Bureau où elle se trouvait.
    pub workspace: usize,
}

/// Ce qu'on fait d'une application depuis son menu.
///
/// Portée par `menu::Command::App` avec l'identifiant de l'application ;
/// exécutée par [`Waystep::app_op`].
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
    ///
    /// Les quatre sources sont enchaînées en un seul itérateur, filtrées
    /// (fenêtres vivantes et gérées, identifiant égal sans casse), puis
    /// copiées dans un vecteur. `flat_map` aplatit la liste des fenêtres de
    /// chaque bureau en une seule suite.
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

    /// Vrai si au moins une fenêtre de l'application est cachée.
    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden
            .iter()
            .any(|h| window_id(&h.window).eq_ignore_ascii_case(id))
    }

    /// Met à jour la rangée d'appicons : une par application lancée sans
    /// tuile, dans l'ordre d'apparition. Rend vrai si elle a changé.
    ///
    /// Appelée par `render.rs` à chaque trame de la sortie principale ; la
    /// valeur rendue n'y est pas utilisée.
    pub fn refresh_app_icons(&mut self) -> bool {
        // Étape 1 : oublier les fenêtres cachées dont le client est parti,
        // puis relever les identifiants déjà représentés par une tuile : dock,
        // Clip du bureau courant, et contenu des tiroirs. `std::iter::once`
        // fabrique un itérateur d'un seul élément, ce qui permet de mettre
        // chaque lanceur suivi de son tiroir éventuel dans une même suite.
        self.hidden.retain(|h| h.window.alive());
        let docked: Vec<String> = self
            .launchers()
            .iter()
            .chain(self.clip_launchers())
            .flat_map(|l| std::iter::once(l).chain(l.drawer.iter().flat_map(|d| d.items.iter())))
            .map(|l| l.window_id().to_lowercase())
            .filter(|id| !id.is_empty())
            .collect();
        // Étape 2 : applications lancées sans tuile, sans doublon, dans
        // l'ordre stable de `running_ids_ordered`.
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
        // Étape 3 : les applications attirées quittent la rangée du bas.
        running.retain(|id| !attracted.contains(id));
        let changed_attracted = attracted != self.clip_attracted;
        self.clip_attracted = attracted;
        // Étape 4 : mettre à jour `app_icons` en gardant les entrées
        // existantes (et leur cache), et comparer la liste avant et après.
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
    ///
    /// Étape 1 : les fenêtres affichées sont retirées de l'espace, perdent
    /// l'état « activée », et sont mémorisées avec leur position. Étape 2 :
    /// celles des autres bureaux sont retirées de leur liste de la même
    /// façon. Étape 3 : si la fenêtre active a été cachée, le focus passe à
    /// la fenêtre du haut de la pile restante. Les fenêtres miniaturisées
    /// ne sont pas touchées.
    ///
    /// `hid_focus |= …` est un « ou » cumulatif : il devient vrai dès qu'une
    /// des fenêtres cachées avait le focus. Les fenêtres affichées sont
    /// d'abord copiées dans `shown`, car on ne peut pas modifier l'espace
    /// pendant qu'on l'itère.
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
    ///
    /// Chaque fenêtre revient sur son bureau : dans l'espace si c'est le
    /// bureau courant (ou si son bureau n'existe plus), sinon dans la liste de
    /// ce bureau. `restack` remet ensuite les couches en ordre (fenêtres
    /// toujours au-dessus ou en dessous).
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
    ///
    /// La fenêtre la plus récente est la plus haute dans l'espace ; à défaut
    /// (application sur un autre bureau ou miniaturisée), la première trouvée
    /// par `app_windows`. `show_window` change de bureau ou restaure au besoin.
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
    ///
    /// Utilisée par `workspace.rs` quand une fenêtre précise doit être
    /// montrée. Rend faux si la fenêtre n'était pas cachée. Toute
    /// l'application revient, pas seulement cette fenêtre.
    pub fn unhide_window(&mut self, window: &Window) -> bool {
        if !self.hidden.iter().any(|h| &h.window == window) {
            return false;
        }
        let id = window_id(window);
        self.show_app(&id);
        true
    }

    /// Exécute une opération du menu d'application.
    ///
    /// « Lancer » démarre une nouvelle instance d'après le lanceur déduit de
    /// l'une de ses fenêtres. « Cacher les autres » cache les applications
    /// affichées sur le bureau courant (et leurs fenêtres des autres bureaux),
    /// puis ramène celle-ci. « Fermer les fenêtres » demande poliment à chaque
    /// fenêtre de se fermer (le client peut refuser, par exemple pour
    /// proposer d'enregistrer).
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
    ///
    /// `docked` vrai (tuile du dock, lanceur de rangée) : « Lancer » et
    /// « Garder dans le dock » sont omis, l'appelant ayant déjà ses propres
    /// entrées. La fermeture `cmd` capture `id` par référence et fabrique une
    /// entrée par opération.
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
    ///
    /// Le titre est l'app_id de l'une de ses fenêtres, sinon l'identifiant
    /// en minuscules de l'appicon.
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
