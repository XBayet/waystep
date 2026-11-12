// SPDX-License-Identifier: GPL-3.0-or-later
//! Menus de Waystep : menu racine (clic droit sur le bureau), liste des
//! fenêtres (clic du milieu) et menu de fenêtre (clic droit sur le titre).
//!
//! Comme dans Window Maker, le menu s'ouvre sous le pointeur ; on choisit une
//! entrée en relâchant le bouton dessus (glisser) ou par un clic. Les
//! sous-menus s'ouvrent au survol. Clavier : flèches, Entrée, Échap.

use smithay::{
    desktop::Window,
    reexports::wayland_server::Resource,
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};
use waystep_config::{Action, MenuItem};
use waystep_render::{MenuEntryView, MenuView};

use crate::{
    apps,
    shell::{title_and_app_id, window_data, Cached},
    Waystep,
};

/// Opération du menu de fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOp {
    Maximize,
    Fullscreen,
    Miniaturize,
    Shade,
    Close,
    Kill,
}

/// Ce que fait une entrée.
#[derive(Debug, Clone)]
pub enum Command {
    Action(Action),
    /// Lance une application (`terminal` : dans le terminal configuré).
    Launch {
        exec: Vec<String>,
        terminal: bool,
    },
    /// Donne le focus à une fenêtre (la restaure si elle est miniaturisée).
    Focus(Window),
    Window(WindowOp, Window),
    Workspace(usize),
    MoveToWorkspace(Window, usize),
}

#[derive(Debug, Clone)]
pub enum EntryKind {
    Command(Command),
    Submenu(Menu),
    /// Entrée grisée (« Aucune fenêtre »…).
    Disabled,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub label: String,
    pub kind: EntryKind,
}

#[derive(Debug, Clone)]
pub struct Menu {
    pub title: String,
    pub entries: Vec<Entry>,
}

/// Un menu ouvert à l'écran.
pub struct OpenMenu {
    pub menu: Menu,
    pub rect: Rectangle<i32, Logical>,
    pub highlighted: Option<usize>,
    pub cache: Option<Cached<(Option<usize>, f64)>>,
}

impl OpenMenu {
    pub fn view(&self) -> MenuView {
        view(&self.menu, self.highlighted)
    }
}

fn view(menu: &Menu, highlighted: Option<usize>) -> MenuView {
    MenuView {
        title: menu.title.clone(),
        entries: menu
            .entries
            .iter()
            .map(|e| MenuEntryView {
                label: e.label.clone(),
                submenu: matches!(e.kind, EntryKind::Submenu(_)),
                disabled: matches!(e.kind, EntryKind::Disabled),
            })
            .collect(),
        highlighted,
    }
}

/// Partie d'un menu ouvert sous le pointeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuHit {
    /// Profondeur (0 : le menu de départ).
    pub depth: usize,
    /// Entrée, ou `None` sur la barre de titre.
    pub entry: Option<usize>,
}

fn command(label: impl Into<String>, command: Command) -> Entry {
    Entry {
        label: label.into(),
        kind: EntryKind::Command(command),
    }
}

impl Waystep {
    pub fn menu_open(&self) -> bool {
        !self.menus.is_empty()
    }

    /// Menu racine d'après la configuration.
    pub fn root_menu(&self) -> Menu {
        Menu {
            title: self.config.menu.title.clone(),
            entries: self.menu_entries(&self.config.menu.items),
        }
    }

    fn menu_entries(&self, items: &[MenuItem]) -> Vec<Entry> {
        items
            .iter()
            .map(|item| match item {
                MenuItem::Action { label, action } => {
                    command(label, Command::Action(action.clone()))
                }
                MenuItem::Submenu { label, items } => Entry {
                    label: label.clone(),
                    kind: EntryKind::Submenu(Menu {
                        title: label.clone(),
                        entries: self.menu_entries(items),
                    }),
                },
                MenuItem::Applications => Entry {
                    label: "Applications".into(),
                    kind: EntryKind::Submenu(applications_menu()),
                },
                MenuItem::Windows => Entry {
                    label: "Fenêtres".into(),
                    kind: EntryKind::Submenu(self.window_list_menu()),
                },
                MenuItem::Workspaces => Entry {
                    label: "Bureaux".into(),
                    kind: EntryKind::Submenu(self.workspaces_menu()),
                },
            })
            .collect()
    }

    /// Liste des fenêtres, de la plus haute à la plus basse, puis les
    /// fenêtres miniaturisées.
    pub fn window_list_menu(&self) -> Menu {
        let label = |w: &Window| {
            let (title, app_id) = title_and_app_id(w);
            match (title.is_empty(), app_id.is_empty()) {
                (false, _) => title,
                (true, false) => app_id,
                (true, true) => "(sans titre)".into(),
            }
        };
        let mut entries: Vec<Entry> = self
            .space
            .elements()
            .rev()
            .map(|w| command(label(w), Command::Focus(w.clone())))
            .collect();
        // Fenêtres des autres bureaux.
        for (i, ws) in self.workspaces.iter().enumerate() {
            if i == self.current_workspace {
                continue;
            }
            entries.extend(ws.windows.iter().rev().map(|(w, _)| {
                command(
                    format!("{} ({})", label(w), ws.name),
                    Command::Focus(w.clone()),
                )
            }));
        }
        entries.extend(self.miniaturized.iter().map(|m| {
            command(
                format!("{} (miniaturisée)", label(&m.window)),
                Command::Focus(m.window.clone()),
            )
        }));
        if entries.is_empty() {
            entries.push(Entry {
                label: "Aucune fenêtre".into(),
                kind: EntryKind::Disabled,
            });
        }
        Menu {
            title: "Fenêtres".into(),
            entries,
        }
    }

    /// Bureaux : le courant est marqué d'une puce.
    pub fn workspaces_menu(&self) -> Menu {
        Menu {
            title: "Bureaux".into(),
            entries: self
                .workspaces
                .iter()
                .enumerate()
                .map(|(i, ws)| {
                    let mark = if i == self.current_workspace {
                        "• "
                    } else {
                        ""
                    };
                    command(format!("{mark}{}", ws.name), Command::Workspace(i))
                })
                .collect(),
        }
    }

    /// Menu d'une fenêtre (clic droit sur sa barre de titre).
    pub fn window_menu(&self, window: &Window) -> Menu {
        let (title, _) = title_and_app_id(window);
        let data = window_data(window).borrow();
        let op = |label: &str, op| command(label, Command::Window(op, window.clone()));
        Menu {
            title: if title.is_empty() {
                "Fenêtre".into()
            } else {
                title
            },
            entries: vec![
                op(
                    if data.maximized {
                        "Restaurer"
                    } else {
                        "Maximiser"
                    },
                    WindowOp::Maximize,
                ),
                op(
                    if data.fullscreen.is_some() {
                        "Quitter le plein écran"
                    } else {
                        "Plein écran"
                    },
                    WindowOp::Fullscreen,
                ),
                op("Miniaturiser", WindowOp::Miniaturize),
                op(
                    if data.shaded { "Dérouler" } else { "Enrouler" },
                    WindowOp::Shade,
                ),
                Entry {
                    label: "Déplacer vers".into(),
                    kind: EntryKind::Submenu(Menu {
                        title: "Déplacer vers".into(),
                        entries: self
                            .workspaces
                            .iter()
                            .enumerate()
                            .map(|(i, ws)| Entry {
                                label: ws.name.clone(),
                                kind: if i == self.current_workspace {
                                    EntryKind::Disabled
                                } else {
                                    EntryKind::Command(Command::MoveToWorkspace(window.clone(), i))
                                },
                            })
                            .collect(),
                    }),
                },
                op("Fermer", WindowOp::Close),
                op("Tuer l'application", WindowOp::Kill),
            ],
        }
    }

    /// Ouvre un menu sous le pointeur : sa barre de titre centrée sur `pos`,
    /// le menu entier gardé dans la sortie.
    pub fn open_menu(&mut self, menu: Menu, pos: Point<f64, Logical>) {
        let (w, h) = self.menu_size(&menu);
        let th = self.theme.title_height.round() as i32;
        let loc = Point::<i32, Logical>::from((pos.x as i32 - w / 2, pos.y as i32 - th / 2));
        let rect = self.clamp_rect(Rectangle::new(loc, (w, h).into()), pos);
        self.menus = vec![OpenMenu {
            menu,
            rect,
            highlighted: None,
            cache: None,
        }];
    }

    pub fn close_menus(&mut self) {
        self.menus.clear();
    }

    fn menu_size(&mut self, menu: &Menu) -> (i32, i32) {
        let (w, h) = waystep_render::menu_size(&self.theme, &mut self.text, &view(menu, None));
        (w.ceil() as i32, h.round() as i32)
    }

    /// Garde un rectangle dans la sortie qui contient `anchor`.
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

    /// Partie d'un menu ouvert sous `pos` (le plus profond d'abord).
    pub fn menu_at(&self, pos: Point<f64, Logical>) -> Option<MenuHit> {
        let th = self.theme.title_height;
        let ih = self.theme.menu_item_height;
        self.menus.iter().enumerate().rev().find_map(|(depth, m)| {
            if !m.rect.to_f64().contains(pos) {
                return None;
            }
            let y = pos.y - m.rect.loc.y as f64 - th;
            let entry = (y >= 0.0)
                .then(|| (y / ih) as usize)
                .filter(|i| *i < m.menu.entries.len());
            Some(MenuHit { depth, entry })
        })
    }

    /// Survol : met l'entrée en évidence et ouvre son sous-menu.
    pub fn menu_hover(&mut self, pos: Point<f64, Logical>) {
        let Some(hit) = self.menu_at(pos) else {
            return;
        };
        self.select(hit.depth, hit.entry);
    }

    /// Sélectionne l'entrée `entry` du menu `depth` : ferme les menus plus
    /// profonds, puis ouvre le sous-menu de l'entrée s'il y en a un.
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
        self.menus.truncate(depth + 1);
        self.menus[depth].highlighted = entry;
        let Some(i) = entry else {
            return;
        };
        let EntryKind::Submenu(sub) = &self.menus[depth].menu.entries[i].kind else {
            return;
        };
        let sub = sub.clone();
        let parent = self.menus[depth].rect;
        let (w, h) = self.menu_size(&sub);
        let ih = self.theme.menu_item_height;
        // À droite du parent, première entrée en face de l'entrée choisie ;
        // à gauche s'il n'y a pas la place.
        let y = parent.loc.y + (i as f64 * ih).round() as i32;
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
        self.menus.push(OpenMenu {
            menu: sub,
            rect,
            highlighted: None,
            cache: None,
        });
    }

    /// Bouton relâché sur un menu : exécute l'entrée sous le pointeur.
    pub fn menu_release(&mut self, pos: Point<f64, Logical>) {
        if let Some(MenuHit {
            depth,
            entry: Some(i),
        }) = self.menu_at(pos)
        {
            self.activate(depth, i);
        }
    }

    /// Bouton enfoncé alors qu'un menu est ouvert : hors des menus, il les ferme.
    pub fn menu_press(&mut self, pos: Point<f64, Logical>) {
        if self.menu_at(pos).is_none() {
            self.close_menus();
        }
    }

    fn activate(&mut self, depth: usize, i: usize) {
        let EntryKind::Command(cmd) = self.menus[depth].menu.entries[i].kind.clone() else {
            // Sous-menu : le survol l'a déjà ouvert ; entrée grisée : rien.
            return;
        };
        self.close_menus();
        self.run_command(cmd);
    }

    fn run_command(&mut self, cmd: Command) {
        let serial = SERIAL_COUNTER.next_serial();
        match cmd {
            Command::Action(action) => self.run_action(action),
            Command::Launch { exec, terminal } => {
                let cmd = if terminal {
                    self.config.terminal.iter().cloned().chain(exec).collect()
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
                    WindowOp::Close => {
                        if let Some(t) = window.toplevel() {
                            t.send_close();
                        }
                    }
                    WindowOp::Kill => {
                        // Comme XKillClient : la connexion du client est coupée.
                        // L'erreur protocolaire part aussitôt, ce qui fait
                        // quitter un client réactif ; un client bloqué est
                        // déconnecté au prochain passage de la boucle.
                        if let Some(t) = window.toplevel() {
                            t.xdg_toplevel()
                                .post_error(0u32, "connexion coupée depuis le menu de fenêtre");
                        }
                    }
                }
            }
        }
        self.refresh_pointer_focus();
    }

    /// Touche pressée alors qu'un menu est ouvert (`keysym` brut).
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
                let next = match (keysym == k::KEY_Down, current) {
                    (true, None) => 0,
                    (true, Some(i)) => (i + 1) % count,
                    (false, None) => count - 1,
                    (false, Some(i)) => (i + count - 1) % count,
                };
                // Au clavier, le sous-menu ne s'ouvre qu'avec → ou Entrée.
                self.menus[depth].highlighted = Some(next);
            }
            k::KEY_Right | k::KEY_Return | k::KEY_KP_Enter => {
                let Some(i) = current else {
                    return;
                };
                match self.menus[depth].menu.entries[i].kind {
                    EntryKind::Submenu(_) => {
                        self.menus[depth].highlighted = None;
                        self.select(depth, Some(i));
                        if let Some(sub) = self.menus.get_mut(depth + 1) {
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

/// Sous-menu « Applications » : une entrée par catégorie.
fn applications_menu() -> Menu {
    let apps = apps::scan(&apps::application_dirs(), apps::locale().as_deref());
    let mut entries: Vec<Entry> = apps::by_category(apps)
        .into_iter()
        .map(|(category, apps)| Entry {
            label: category.into(),
            kind: EntryKind::Submenu(Menu {
                title: category.into(),
                entries: apps
                    .into_iter()
                    .map(|a| {
                        command(
                            a.name,
                            Command::Launch {
                                exec: a.exec,
                                terminal: a.terminal,
                            },
                        )
                    })
                    .collect(),
            }),
        })
        .collect();
    if entries.is_empty() {
        entries.push(Entry {
            label: "Aucune application".into(),
            kind: EntryKind::Disabled,
        });
    }
    Menu {
        title: "Applications".into(),
        entries,
    }
}
