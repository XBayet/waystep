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
use waystep_config::{Action, MenuItem, SnapZone};
use waystep_render::{MenuEntryView, MenuView, ScrollArrow};

use crate::{
    apps,
    i18n::{tr, workspace_name},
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
    KeepOnTop,
    KeepAtBottom,
    Omnipresent,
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
    /// Ancre une fenêtre (`None` : la libère).
    Snap(Window, Option<waystep_config::SnapZone>),
    Workspace(usize),
    MoveToWorkspace(Window, usize),
    /// Lance l'application de la tuile du dock.
    LaunchTile(usize),
    /// Retire la tuile du dock.
    RemoveTile(usize),
    /// Ancre l'application de la fenêtre dans le dock.
    KeepInDock(Window),
    /// Action sur une application lancée (identifiant de ses fenêtres).
    App(crate::appicons::AppOp, String),
    /// Icônes des rangées (Clip, tiroirs).
    RowLaunch(crate::rows::Row, usize),
    RowRemove(crate::rows::Row, usize),
    /// Application attirée par le Clip : y est retenue.
    RowKeep(usize),
    /// Nouveau tiroir après la tuile du dock.
    NewDrawer(usize),
    ToggleDrawer(usize),
    ToggleClipCollapsed,
    ToggleClipAttract,
    /// Thème choisi dans le menu : appliqué et retenu dans la configuration.
    Theme(String),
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

/// Un menu ouvert à l'écran. S'il est plus haut que l'écran, seules
/// `rows` rangées sont affichées, avec des flèches de défilement.
pub struct OpenMenu {
    pub menu: Menu,
    pub rect: Rectangle<i32, Logical>,
    pub highlighted: Option<usize>,
    /// Première entrée affichée.
    pub scroll: usize,
    /// Rangées affichées sous le titre (flèches comprises).
    pub rows: usize,
    /// Clé : (entrée en évidence, défilement, scale).
    pub cache: Option<Cached<(Option<usize>, usize, f64)>>,
}

/// Contenu d'une rangée d'un menu ouvert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Entry(usize),
    /// Flèche de défilement : -1 vers le haut, +1 vers le bas.
    Scroll(i32),
}

impl OpenMenu {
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

    /// Flèche du haut ?, première entrée, nombre d'entrées, flèche du bas ?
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

    /// Rangée où est affichée l'entrée `i`, si elle l'est.
    pub fn row_of(&self, i: usize) -> Option<usize> {
        let (up, first, count, _) = self.window();
        (first..first + count)
            .contains(&i)
            .then(|| i - first + usize::from(up))
    }

    fn max_scroll(&self) -> usize {
        let n = self.menu.entries.len();
        if n <= self.rows {
            0
        } else {
            // En bas : flèche du haut seule, rows - 1 entrées.
            n - (self.rows - 1)
        }
    }

    /// Fait défiler de `delta` entrées ; renvoie vrai si quelque chose a bougé.
    pub fn scroll_by(&mut self, delta: i32) -> bool {
        let next = (self.scroll as i64 + delta as i64).clamp(0, self.max_scroll() as i64) as usize;
        let changed = next != self.scroll;
        self.scroll = next;
        changed
    }

    /// Fait défiler juste assez pour que l'entrée `i` soit visible.
    pub fn reveal(&mut self, i: usize) {
        while self.row_of(i).is_none() {
            let (_, first, _, _) = self.window();
            if !self.scroll_by(if i < first { -1 } else { 1 }) {
                break;
            }
        }
    }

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

fn entry_view(e: &Entry) -> MenuEntryView {
    MenuEntryView {
        label: e.label.clone(),
        submenu: matches!(e.kind, EntryKind::Submenu(_)),
        disabled: matches!(e.kind, EntryKind::Disabled),
        scroll: None,
    }
}

fn view(menu: &Menu, highlighted: Option<usize>) -> MenuView {
    MenuView {
        title: menu.title.clone(),
        entries: menu.entries.iter().map(entry_view).collect(),
        highlighted,
    }
}

/// Partie d'un menu ouvert sous le pointeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuHit {
    /// Profondeur (0 : le menu de départ).
    pub depth: usize,
    /// Entrée, ou `None` sur la barre de titre ou une flèche.
    pub entry: Option<usize>,
    /// Flèche de défilement sous le pointeur (-1 haut, +1 bas, 0 aucune).
    pub scroll: i32,
}

fn command(label: impl Into<String>, command: Command) -> Entry {
    Entry {
        label: label.into(),
        kind: EntryKind::Command(command),
    }
}

/// Entrée à cocher : « ✓ » devant quand l'option est active.
fn toggle(label: &str, on: bool, cmd: Command) -> Entry {
    command(format!("{}{label}", if on { "✓ " } else { "" }), cmd)
}

/// Entrées du sous-menu « Ancrer » d'une fenêtre (zone actuelle grisée).
fn snap_entries(window: &Window, current: Option<SnapZone>) -> Vec<Entry> {
    let zones = [
        ("Moitié gauche", SnapZone::Left),
        ("Moitié droite", SnapZone::Right),
        ("Moitié haute", SnapZone::Top),
        ("Moitié basse", SnapZone::Bottom),
        ("Quart haut gauche", SnapZone::TopLeft),
        ("Quart haut droit", SnapZone::TopRight),
        ("Quart bas gauche", SnapZone::BottomLeft),
        ("Quart bas droit", SnapZone::BottomRight),
    ];
    let mut entries: Vec<Entry> = zones
        .into_iter()
        .map(|(label, zone)| Entry {
            label: tr(label).into(),
            kind: if current == Some(zone) {
                EntryKind::Disabled
            } else {
                EntryKind::Command(Command::Snap(window.clone(), Some(zone)))
            },
        })
        .collect();
    if current.is_some() {
        entries.push(command(tr("Libérer"), Command::Snap(window.clone(), None)));
    }
    entries
}

impl Waystep {
    pub fn menu_open(&self) -> bool {
        !self.menus.is_empty()
    }

    /// Menu racine d'après la configuration.
    pub fn root_menu(&self) -> Menu {
        Menu {
            title: tr(&self.config.menu.title).into(),
            entries: self.menu_entries(&self.config.menu.items),
        }
    }

    fn menu_entries(&self, items: &[MenuItem]) -> Vec<Entry> {
        items
            .iter()
            .map(|item| match item {
                MenuItem::Action { label, action } => {
                    command(tr(label), Command::Action(action.clone()))
                }
                MenuItem::Submenu { label, items } => Entry {
                    label: tr(label).into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr(label).into(),
                        entries: self.menu_entries(items),
                    }),
                },
                MenuItem::Applications => Entry {
                    label: tr("Applications").into(),
                    kind: EntryKind::Submenu(applications_menu()),
                },
                MenuItem::Windows => Entry {
                    label: tr("Fenêtres").into(),
                    kind: EntryKind::Submenu(self.window_list_menu()),
                },
                MenuItem::Workspaces => Entry {
                    label: tr("Bureaux").into(),
                    kind: EntryKind::Submenu(self.workspaces_menu()),
                },
                MenuItem::Themes => Entry {
                    label: tr("Thèmes").into(),
                    kind: EntryKind::Submenu(self.themes_menu()),
                },
            })
            .collect()
    }

    /// Thèmes intégrés ; celui en usage est coché.
    pub fn themes_menu(&self) -> Menu {
        Menu {
            title: tr("Thèmes").into(),
            entries: waystep_config::THEMES
                .iter()
                .map(|(name, label)| {
                    toggle(
                        tr(label),
                        self.config.theme == *name,
                        Command::Theme((*name).into()),
                    )
                })
                .collect(),
        }
    }

    /// Liste des fenêtres, de la plus haute à la plus basse, puis les
    /// fenêtres miniaturisées.
    pub fn window_list_menu(&self) -> Menu {
        let label = |w: &Window| {
            let (title, app_id) = title_and_app_id(w);
            match (title.is_empty(), app_id.is_empty()) {
                (false, _) => title,
                (true, false) => app_id,
                (true, true) => tr("(sans titre)").into(),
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
                    format!("{} ({})", label(w), workspace_name(&ws.name)),
                    Command::Focus(w.clone()),
                )
            }));
        }
        entries.extend(self.miniaturized.iter().map(|m| {
            command(
                format!("{} {}", label(&m.window), tr("(miniaturisée)")),
                Command::Focus(m.window.clone()),
            )
        }));
        if entries.is_empty() {
            entries.push(Entry {
                label: tr("Aucune fenêtre").into(),
                kind: EntryKind::Disabled,
            });
        }
        Menu {
            title: tr("Fenêtres").into(),
            entries,
        }
    }

    /// Bureaux : le courant est marqué d'une puce.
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
        // Options du Clip, après les bureaux.
        entries.push(command(
            tr(if self.clip_collapsed {
                "Déplier les icônes"
            } else {
                "Replier les icônes"
            }),
            Command::ToggleClipCollapsed,
        ));
        entries.push(toggle(
            tr("Attirer les icônes"),
            self.config.clip_attract,
            Command::ToggleClipAttract,
        ));
        Menu {
            title: tr("Bureaux").into(),
            entries,
        }
    }

    /// Menu d'une fenêtre (clic droit sur sa barre de titre).
    pub fn window_menu(&self, window: &Window) -> Menu {
        let (title, _) = title_and_app_id(window);
        let data = window_data(window).borrow();
        let op = |label: &str, op| command(tr(label), Command::Window(op, window.clone()));
        Menu {
            title: if title.is_empty() {
                tr("Fenêtre").into()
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
                    label: tr("Déplacer vers").into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr("Déplacer vers").into(),
                        entries: self
                            .workspaces
                            .iter()
                            .enumerate()
                            .map(|(i, ws)| Entry {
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
                    label: tr("Ancrer").into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr("Ancrer").into(),
                        entries: snap_entries(window, data.snap),
                    }),
                },
                Entry {
                    label: tr("Options").into(),
                    kind: EntryKind::Submenu(Menu {
                        title: tr("Options").into(),
                        entries: vec![
                            toggle(
                                tr("Toujours au-dessus"),
                                data.stacking > 0,
                                Command::Window(WindowOp::KeepOnTop, window.clone()),
                            ),
                            toggle(
                                tr("Toujours en dessous"),
                                data.stacking < 0,
                                Command::Window(WindowOp::KeepAtBottom, window.clone()),
                            ),
                            toggle(
                                tr("Sur tous les bureaux"),
                                data.omnipresent,
                                Command::Window(WindowOp::Omnipresent, window.clone()),
                            ),
                        ],
                    }),
                },
                if self.is_docked(window) {
                    Entry {
                        label: tr("Garder dans le dock").into(),
                        kind: EntryKind::Disabled,
                    }
                } else {
                    command(
                        tr("Garder dans le dock"),
                        Command::KeepInDock(window.clone()),
                    )
                },
                op("Fermer", WindowOp::Close),
                op("Tuer l'application", WindowOp::Kill),
            ],
        }
    }

    /// Ouvre un menu sous le pointeur : sa barre de titre centrée sur `pos`,
    /// le menu entier gardé dans la sortie.
    /// Menu d'une tuile du dock (clic droit).
    pub fn dock_tile_menu(&self, i: usize) -> Menu {
        if let Some(d) = self.drawer_of(i) {
            let label = if self.open_drawer == Some(i) {
                "Fermer le tiroir"
            } else {
                "Ouvrir le tiroir"
            };
            return Menu {
                title: d.name.clone(),
                entries: vec![
                    command(tr(label), Command::ToggleDrawer(i)),
                    command(tr("Nouveau tiroir"), Command::NewDrawer(i)),
                    command(tr("Retirer du dock"), Command::RemoveTile(i)),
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
        let mut entries = vec![command(tr("Lancer"), Command::LaunchTile(i))];
        // Application lancée : ses entrées (Cacher, Cacher les autres…).
        if let Some(id) = self
            .dock
            .get(i)
            .and_then(|t| t.launcher.as_ref())
            .map(|l| l.window_id())
            .filter(|id| !self.app_windows(id).is_empty())
        {
            entries.extend(self.app_entries(&id, true));
        }
        entries.push(command(tr("Nouveau tiroir"), Command::NewDrawer(i)));
        entries.push(command(tr("Retirer du dock"), Command::RemoveTile(i)));
        Menu { title, entries }
    }

    pub fn open_menu(&mut self, menu: Menu, pos: Point<f64, Logical>) {
        self.hide_balloon();
        let (w, h, rows) = self.fitted_menu_size(&menu, pos);
        let th = self.theme.title_height.round() as i32;
        let loc = Point::<i32, Logical>::from((pos.x as i32 - w / 2, pos.y as i32 - th / 2));
        let rect = self.clamp_rect(Rectangle::new(loc, (w, h).into()), pos);
        tracing::debug!(?rect, rows, "menu ouvert");
        self.menus = vec![OpenMenu::new(menu, rect, rows)];
        self.menu_autoscroll = None;
    }

    /// Taille d'un menu limitée à la hauteur de la sortie sous `anchor`, et
    /// nombre de rangées affichées.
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
        let fit = (((out_h as f64 - th) / ih).floor().max(3.0)) as usize;
        let rows = menu.entries.len().min(fit);
        (w, (th + rows as f64 * ih).round() as i32, rows)
    }

    pub fn close_menus(&mut self) {
        self.menus.clear();
        self.menu_autoscroll = None;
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

    /// Survol : met l'entrée en évidence et ouvre son sous-menu.
    pub fn menu_hover(&mut self, pos: Point<f64, Logical>) {
        let Some(hit) = self.menu_at(pos) else {
            self.menu_autoscroll = None;
            return;
        };
        if hit.scroll != 0 {
            // Flèche : le menu défile tant que le pointeur reste dessus.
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

    /// Fait défiler le menu `depth` ; ses sous-menus se ferment.
    pub fn scroll_menu(&mut self, depth: usize, delta: i32) {
        let Some(m) = self.menus.get_mut(depth) else {
            return;
        };
        if m.scroll_by(delta) {
            m.highlighted = None;
            self.menus.truncate(depth + 1);
        }
    }

    /// Molette au-dessus d'un menu : il défile. Renvoie vrai si consommée.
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

    /// Minuterie de défilement continu (toutes les 80 ms tant que le
    /// pointeur est sur une flèche).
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
        let row = self.menus[depth].row_of(i).unwrap_or(0);
        let (w, h, rows) = self.fitted_menu_size(&sub, parent.loc.to_f64());
        let ih = self.theme.menu_item_height;
        // À droite du parent, première entrée en face de l'entrée choisie ;
        // à gauche s'il n'y a pas la place.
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
        self.menus.push(OpenMenu::new(sub, rect, rows));
    }

    /// Bouton relâché sur un menu : exécute l'entrée sous le pointeur.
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
            Command::RowKeep(k) => {
                if let Some(l) = self.row_item_launcher(crate::rows::Row::Clip, k) {
                    let n = self.clip_launchers().len();
                    self.insert_in_row(crate::rows::Row::Clip, n, l);
                }
            }
            Command::NewDrawer(i) => self.new_drawer(i),
            Command::ToggleDrawer(i) => self.toggle_drawer(i),
            Command::ToggleClipCollapsed => self.toggle_clip_collapsed(),
            Command::Theme(name) => {
                if let Some(theme) = waystep_render::Theme::built_in(&name) {
                    self.set_theme(theme);
                    self.config.theme = name.clone();
                    if let Some(path) = self.config_path() {
                        let saved = waystep_config::ConfigEditor::open(&path).and_then(|mut e| {
                            e.set_strings("theme", &[name])?;
                            e.save()
                        });
                        if let Err(err) = saved {
                            tracing::warn!(%err, "thème non retenu dans la configuration");
                        }
                    }
                }
            }
            Command::ToggleClipAttract => {
                self.config.clip_attract = !self.config.clip_attract;
                // Retenu dans la configuration (sans gêner si elle est absente).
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
                    WindowOp::Close => crate::shell::close_window(&window),
                    WindowOp::Kill => {
                        // Comme XKillClient : la connexion du client est coupée.
                        // L'erreur protocolaire part aussitôt, ce qui fait
                        // quitter un client réactif ; un client bloqué est
                        // déconnecté au prochain passage de la boucle.
                        // X11 : pas d'équivalent exposé ici, la fenêtre est
                        // priée de se fermer.
                        if let Some(t) = window.toplevel() {
                            t.xdg_toplevel()
                                .post_error(0u32, "connexion coupée depuis le menu de fenêtre");
                        } else {
                            crate::shell::close_window(&window);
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
                        // Un sous-menu vide (accepté par la configuration)
                        // n'a pas d'entrée à mettre en évidence.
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

/// Sous-menu « Applications » : une entrée par catégorie.
fn applications_menu() -> Menu {
    let apps = apps::scan(&apps::application_dirs(), apps::locale().as_deref());
    let mut entries: Vec<Entry> = apps::by_category(apps)
        .into_iter()
        .map(|(category, apps)| Entry {
            label: tr(category).into(),
            kind: EntryKind::Submenu(Menu {
                title: tr(category).into(),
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
            label: tr("Aucune application").into(),
            kind: EntryKind::Disabled,
        });
    }
    Menu {
        title: tr("Applications").into(),
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(n: usize, rows: usize) -> OpenMenu {
        let entries = (0..n)
            .map(|i| Entry {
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

    #[test]
    fn short_menu_has_no_arrows() {
        let m = open(3, 5);
        assert_eq!(m.slot(0), Some(Slot::Entry(0)));
        assert_eq!(m.slot(2), Some(Slot::Entry(2)));
        assert_eq!(m.slot(3), None);
        assert_eq!(m.view().entries.len(), 3);
    }

    #[test]
    fn long_menu_scrolls_between_arrows() {
        // 10 entrées, 4 rangées.
        let mut m = open(10, 4);
        // En haut : 3 entrées puis la flèche du bas.
        assert_eq!(m.slot(0), Some(Slot::Entry(0)));
        assert_eq!(m.slot(3), Some(Slot::Scroll(1)));
        assert!(m.scroll_by(1));
        // Au milieu : flèche, 2 entrées, flèche.
        assert_eq!(m.slot(0), Some(Slot::Scroll(-1)));
        assert_eq!(m.slot(1), Some(Slot::Entry(1)));
        assert_eq!(m.slot(2), Some(Slot::Entry(2)));
        assert_eq!(m.slot(3), Some(Slot::Scroll(1)));
        // En bas : flèche du haut puis les 3 dernières entrées.
        assert!(m.scroll_by(100));
        assert_eq!(m.scroll, 7);
        assert_eq!(m.slot(0), Some(Slot::Scroll(-1)));
        assert_eq!(m.slot(3), Some(Slot::Entry(9)));
        assert!(!m.scroll_by(1));
        // Révéler une entrée du haut au clavier.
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
