// SPDX-License-Identifier: GPL-3.0-or-later
//! Rangées d'icônes ouvertes à gauche du dock : celle du Clip (icônes
//! retenues sur le bureau courant, et celles qu'il attire) et celle d'un
//! tiroir ouvert. On y glisse des appicons, des tuiles du dock ; une icône
//! lâchée hors de toute rangée est retirée.
//!
//! # Rôle dans l'ensemble
//!
//! Le dock est une colonne de tuiles au bord de l'écran : le logo (rang 0),
//! le Clip (rang 1), puis les lanceurs (voir `dock.rs`). Une rangée s'étend
//! horizontalement vers la gauche depuis le bord gauche du dock, à la
//! hauteur de la tuile qui l'ouvre : le Clip pour la rangée du Clip, la
//! tuile du tiroir pour un tiroir.
//!
//! Ce module donne le contenu des rangées ([`Waystep::row_items`]), leur
//! géométrie (pour le rendu dans `render.rs` et le test de position dans
//! `shell.rs`), et les modifications (insertion, retrait, déplacement)
//! appelées par le glisser-déposer de `dock.rs` et les menus. Les lanceurs
//! retenus par le Clip appartiennent au bureau courant
//! (`workspaces[n].clip`) ; ceux d'un tiroir, au lanceur de la tuile du dock.
//! Chaque modification est écrite dans le fichier d'état (`persist_state`).
//!
//! # Notions repérables ici
//!
//! - Emprunt mutable renvoyé (`Option<&mut Vec<Launcher>>`) : une fonction
//!   donne accès en écriture à une partie de l'état, et le compilateur
//!   interdit de toucher au reste de `self` tant que cet accès est utilisé.
//! - `type` : un alias de type, qui donne un nom court à un type long.
//! - `HashMap` : table de hachage (dictionnaire clé → valeur).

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
///
/// `Row` est `Copy` : elle tient en un entier et se passe par valeur.
pub enum Row {
    Clip,
    /// Tiroir de la tuile du dock `i`.
    Drawer(usize),
}

/// Icône d'une rangée.
#[derive(Debug, Clone, PartialEq)]
///
/// Un lanceur est retenu (enregistré dans la configuration ou l'état) ; une
/// application attirée n'est qu'affichée, tant qu'elle a une fenêtre sur le
/// bureau courant (voir `appicons.rs`).
pub enum RowItem {
    Launcher(Launcher),
    /// Appicon d'application attirée par le Clip (non retenue).
    Attracted(String),
}

impl RowItem {
    /// Identifiant des fenêtres de l'application.
    ///
    /// Pour un lanceur, déduit de sa configuration ; pour une application
    /// attirée, c'est directement l'identifiant. Sert à savoir si
    /// l'application est lancée.
    pub fn window_id(&self) -> String {
        match self {
            RowItem::Launcher(l) => l.window_id(),
            RowItem::Attracted(id) => id.clone(),
        }
    }
}

/// Cache des icônes de rangées : (icône ou commande, lancée, cachée) → pixmap.
///
/// La clé est calculée par `render::row_key` ; la valeur garde le scale
/// auquel le pixmap a été dessiné. Vidée au changement de thème
/// (`set_theme`, dans `ipc.rs`).
pub type RowCache = HashMap<(String, bool, bool), Cached<f64>>;

impl Waystep {
    /// Icônes de la rangée.
    ///
    /// Clip replié : rangée vide. Clip déplié : ses lanceurs retenus, puis
    /// les applications attirées. Tiroir : ses lanceurs (vide si la tuile
    /// n'est plus un tiroir). La garde `if self.clip_collapsed` dans le
    /// motif du `match` est testée avant le cas général `Row::Clip`.
    /// Renvoie un vecteur neuf (copie) : l'appelant peut ensuite modifier
    /// l'état sans conflit d'emprunt.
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
    ///
    /// `open_drawer` peut désigner une tuile qui n'est plus un tiroir (dock
    /// modifié entre-temps) : `filter` l'écarte.
    pub fn open_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Clip];
        if let Some(i) = self.open_drawer.filter(|&i| self.drawer_of(i).is_some()) {
            rows.push(Row::Drawer(i));
        }
        rows
    }

    /// Tiroir de la tuile `i` du dock, si cette tuile en est un. Chaque `?`
    /// abandonne avec `None` au premier maillon manquant (tuile absente, pas
    /// de lanceur, lanceur sans tiroir). Le résultat est un emprunt dans
    /// `self`, valable tant que `self` n'est pas modifié.
    pub fn drawer_of(&self, i: usize) -> Option<&Drawer> {
        self.dock.get(i)?.launcher.as_ref()?.drawer.as_ref()
    }

    /// Case `k` d'une rangée : à gauche du dock, à la hauteur de sa tuile.
    ///
    /// La case 0 est la plus proche du dock ; les suivantes s'éloignent vers
    /// la gauche. Les cases ont la taille d'une tuile.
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
    ///
    /// Utilisée par `shell.rs` pour savoir ce qu'il y a sous le pointeur.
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
    ///
    /// Pour le Clip, seuls les lanceurs retenus comptent (`n`) : on ne
    /// s'insère pas parmi les applications attirées. Lâcher sur la tuile du
    /// Clip ou du tiroir ajoute à la fin. `0..=n` est une plage incluant `n`,
    /// la case libre au bout de la rangée.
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
    ///
    /// Clip : les lanceurs retenus du bureau courant. Tiroir : ceux de la
    /// tuile. `None` si la rangée n'existe plus.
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
    ///
    /// Le cache de la tuile du tiroir est vidé pour qu'elle soit redessinée.
    /// Le focus du pointeur est recalculé, ce qui est sous lui ayant changé.
    fn rows_changed(&mut self, row: Row) {
        if let Row::Drawer(i) = row {
            if let Some(t) = self.dock.get_mut(i) {
                t.cache = None;
            }
        }
        self.persist_state();
        self.refresh_pointer_focus();
    }

    /// Insère un lanceur au rang `slot` d'une rangée (ramené à la fin s'il
    /// dépasse). Appelée au dépôt d'une tuile ou d'une appicon, et par
    /// « Garder dans le Clip ». Refusé silencieusement pour un tiroir dans un
    /// tiroir, ou une application déjà présente (comparaison d'identifiants
    /// sans casse).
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

    /// Retire l'icône `k` d'une rangée et rend son lanceur (pour qu'un
    /// glisser puisse le déposer ailleurs). `None` si l'indice ne désigne pas
    /// un lanceur retenu.
    pub fn remove_from_row(&mut self, row: Row, k: usize) -> Option<Launcher> {
        let items = self.row_launchers_mut(row)?;
        if k >= items.len() {
            return None;
        }
        let l = items.remove(k);
        self.rows_changed(row);
        Some(l)
    }

    /// Déplace une icône au sein de sa rangée, de `from` vers le rang
    /// d'insertion `slot`. `move_index` corrige le rang quand l'icône venait
    /// d'avant (le retrait décale les suivantes d'un cran).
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
    ///
    /// Application lancée : elle revient au premier plan. Sinon, le lanceur
    /// est exécuté. `.cloned()` copie l'élément pour ne pas garder d'emprunt
    /// sur la liste pendant que l'état est modifié.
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
    ///
    /// Le dock est reconstruit à partir de la liste de ses lanceurs : la
    /// tuile `i` du dock est le lanceur `i - FIRST_LAUNCHER`, on insère donc
    /// juste après, au rang `i - FIRST_LAUNCHER + 1` (0 pour le logo ou le
    /// Clip). Le tiroir est numéroté d'après le nombre de tiroirs existants et
    /// s'ouvre aussitôt. `..Default::default()` remplit les autres champs du
    /// lanceur avec leur valeur par défaut.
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
    ///
    /// Pour une application attirée, le lanceur est déduit de l'une de ses
    /// fenêtres (fichier `.desktop` ou ligne de commande, voir `dock.rs`).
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
    ///
    /// Entrées : « Lancer » pour un lanceur, entrées d'application si elle
    /// tourne (voir `appicons.rs`), puis retrait ou « Garder dans le Clip »
    /// selon la nature de l'icône. Le titre est le nom du programme ou
    /// l'identifiant de l'application attirée. `let tr = crate::i18n::tr;`
    /// range une fonction dans une variable, pour abréger les appels.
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
