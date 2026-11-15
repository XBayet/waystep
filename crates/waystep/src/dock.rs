// SPDX-License-Identifier: GPL-3.0-or-later
//! Dock interactif : ancrer une application (glisser son appicon sur le
//! dock, ou « Garder dans le dock »), réordonner et retirer les tuiles,
//! témoin « lancée », et mémoire du tout dans `state.kdl`.
//!
//! # Place dans l'ensemble
//!
//! Le dock est la colonne de tuiles au bord droit de l'écran principal. Ses
//! tuiles (`self.dock`, construites par `Waystep::build_dock` dans
//! `shell.rs`) sont rangées ainsi : rang 0, le logo ; rang 1, le Clip ;
//! à partir de [`FIRST_LAUNCHER`], les lanceurs (dont les tiroirs) ; puis
//! les dock-apps (`dockapp.rs`). Ce fichier gère le contenu du dock :
//!
//! - lecture et écriture de `state.kdl` (dock, dock-apps, Clip, bureau
//!   courant), via `waystep_config::State` ;
//! - ancrage, retrait et réordonnancement des lanceurs ;
//! - glisser-déposer des tuiles, appicons et icônes des rangées (Clip,
//!   tiroirs, voir `rows.rs`), par un grab du pointeur ([`DockDragGrab`]).
//!
//! Le dessin du dock est dans `render.rs`, la géométrie des tuiles
//! (`dock_tile_rect`) dans `shell.rs`, les menus des tuiles dans `menu.rs`.
//!
//! # Notions Rust rencontrées ici
//!
//! - `#[derive(Debug, Clone, PartialEq)]` : le compilateur écrit
//!   l'affichage de débogage, la copie et la comparaison du type.
//! - `enum` dont les variantes portent des données (`Tile(usize)`,
//!   `AppIcon(Window)`), et `match` sur un triplet avec gardes `if` pour
//!   traiter chaque combinaison de cas.
//! - `Option` et ses méthodes (`map`, `and_then`, `unwrap_or`,
//!   `is_some_and`, `then_some`) ; `checked_sub` et `saturating_sub`,
//!   soustractions qui ne passent jamais sous zéro.
//! - Fermetures `move` confiées à la boucle d'événements (`insert_idle`).
//! - Tests unitaires : `#[cfg(test)] mod tests` n'est compilé que par
//!   `cargo test`.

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
use waystep_config::{Launcher, State};

use crate::{
    shell::{title_and_app_id, window_data},
    Waystep,
};

/// Rang du premier lanceur : avant lui, le logo et le Clip.
pub const FIRST_LAUNCHER: usize = 2;

/// Distance (points) au-delà de laquelle un appui devient un glisser.
const DRAG_DISTANCE: f64 = 6.0;

/// Ce qu'on fait glisser.
#[derive(Debug, Clone, PartialEq)]
pub enum DragSource {
    /// Tuile du dock `i` (un lanceur).
    Tile(usize),
    /// Appicon `i` (fenêtre miniaturisée).
    ///
    /// La variante porte la fenêtre elle-même, pas un rang : c'est d'elle
    /// que [`Waystep::launcher_for`] tire le lanceur à créer.
    AppIcon(Window),
    /// Icône `k` d'une rangée (Clip, tiroir).
    Row(crate::rows::Row, usize),
}

/// Glisser en cours, pour l'affichage.
#[derive(Debug, Clone)]
pub struct DockDrag {
    pub source: DragSource,
    /// Coin haut gauche de la tuile qui suit le pointeur.
    pub at: Point<i32, Logical>,
    /// Rang d'insertion dans le dock (`None` : hors du dock).
    pub slot: Option<usize>,
}

/// Où va une tuile lâchée au rang `slot` quand elle venait du rang `from`.
///
/// `slot` est un rang d'insertion (« avant la tuile `slot` ») compté avec la
/// tuile encore en place. Une fois celle-ci retirée, les rangs situés après
/// elle reculent d'une case, d'où le `- 1`.
pub fn move_index(from: usize, slot: usize) -> usize {
    if slot > from {
        slot - 1
    } else {
        slot
    }
}

/// Identifiant de fenêtre (app_id Wayland, classe X11).
///
/// C'est lui qui relie une fenêtre à son lanceur et à son appicon ; il peut
/// être vide si l'application n'en déclare pas.
pub fn window_id(window: &Window) -> String {
    title_and_app_id(window).1
}

/// Contenu du dock et glisser-déposer. Un même type (`Waystep`) peut avoir
/// plusieurs blocs `impl` répartis dans plusieurs fichiers : chaque module
/// y ajoute les méthodes de son domaine.
impl Waystep {
    /// Lanceurs du dock, dans l'ordre.
    ///
    /// Les tuiles sans lanceur (logo, Clip) sont écartées : `filter_map` ne
    /// garde que les `Some`.
    pub fn launchers(&self) -> Vec<Launcher> {
        self.dock
            .iter()
            .filter_map(|t| t.launcher.clone())
            .collect()
    }

    /// Lit `state.kdl` (à côté de la configuration) : dock, dock-apps et
    /// bureau de la dernière session.
    ///
    /// Appelé au démarrage. Un fichier illisible n'empêche pas de démarrer :
    /// on repart des valeurs de la configuration. Sans chemin de
    /// configuration, rien n'est lu ni, plus tard, écrit (`state_path` reste
    /// vide).
    pub fn load_persisted_state(&mut self) {
        let Some(path) = self.config_path().map(|c| State::path_for(&c)) else {
            return;
        };
        // `match` sur un `Result` : `Ok` porte la valeur lue, `Err` l'erreur.
        let state = match State::load(&path) {
            Ok(state) => state,
            Err(err) => {
                tracing::warn!(%err, "state.kdl illisible : dock de la configuration");
                State::default()
            }
        };
        // Dock et dock-apps : ceux de `state.kdl` s'ils y figurent, sinon
        // ceux de la configuration (choix fait par `State::launchers`).
        self.dock = Waystep::build_dock(state.launchers(&self.config));
        self.dockapp_commands = state.dockapps(&self.config).to_vec();
        // Contenu du Clip de chaque bureau. `zip` parcourt les deux listes
        // en parallèle et s'arrête à la plus courte.
        for (ws, clip) in self.workspaces.iter_mut().zip(state.clip.iter()) {
            ws.clip = clip.clone();
        }
        self.clip_collapsed = state.clip_collapsed;
        if state.workspace < self.workspaces.len() {
            self.switch_workspace(state.workspace);
        }
        self.state_path = Some(path);
    }

    /// Écrit `state.kdl`. Le dock y est retenu dès qu'il a été modifié.
    ///
    /// Tant que le dock est identique à celui de la configuration et n'a
    /// jamais été enregistré, il n'est pas écrit : une modification
    /// ultérieure de la configuration reste alors prise en compte. Le
    /// fichier n'est réécrit que si son contenu change.
    pub fn persist_state(&self) {
        let Some(path) = &self.state_path else {
            return;
        };
        let previous = State::load(path).unwrap_or_default();
        let launchers = self.launchers();
        let edited = previous.dock.is_some() || launchers != self.config.dock;
        // `edited.then_some(x)` vaut `Some(x)` si `edited` est vrai, `None`
        // sinon ; `then(|| …)` fait de même mais ne calcule la valeur que si
        // nécessaire.
        let state = State {
            dock: edited.then_some(launchers),
            dockapps: (edited || previous.dockapps.is_some())
                .then(|| self.dockapp_commands.clone()),
            workspace: self.current_workspace,
            // Un bloc `{ … }` est une expression : sa dernière ligne est sa
            // valeur. Les Clips vides en fin de liste ne sont pas écrits.
            clip: {
                let mut clip: Vec<Vec<Launcher>> =
                    self.workspaces.iter().map(|w| w.clip.clone()).collect();
                while clip.last().is_some_and(|c| c.is_empty()) {
                    clip.pop();
                }
                clip
            },
            clip_collapsed: self.clip_collapsed,
        };
        if state != previous {
            if let Err(err) = state.save(path) {
                tracing::warn!(%err, "écriture de state.kdl");
            }
        }
    }

    /// Remplace le contenu du dock.
    pub fn set_dock(&mut self, dock: Vec<Launcher>) {
        self.dock_changed(dock);
    }

    /// Le dock a changé : tuiles et zone utile recalculées, état écrit.
    ///
    /// Le nombre de tuiles peut changer le nombre de colonnes du dock, donc
    /// la zone utile des fenêtres maximisées (`refit_windows`), et ce qui se
    /// trouve sous le pointeur. Un tiroir ouvert est refermé : ses rangs ne
    /// sont plus valables.
    fn dock_changed(&mut self, dock: Vec<Launcher>) {
        self.open_drawer = None;
        self.dock = Waystep::build_dock(&dock);
        self.persist_state();
        self.refit_windows();
        self.refresh_pointer_focus();
    }

    /// Lanceur pour l'application d'une fenêtre : d'après son fichier
    /// `.desktop`, sinon d'après la ligne de commande de son processus.
    ///
    /// Renvoie `None` si aucune commande n'a pu être trouvée (pas de
    /// `.desktop` correspondant, processus inconnu ou ligne de commande
    /// vide).
    pub fn launcher_for(&self, window: &Window) -> Option<Launcher> {
        let id = window_id(window);
        // Cas 1 : un fichier `.desktop` installé correspond à l'identifiant.
        // Une application à lancer dans un terminal (`Terminal=true`) voit
        // sa commande préfixée par le terminal de la configuration.
        if let Some(app) = crate::apps::scan(
            &crate::apps::application_dirs(),
            crate::apps::locale().as_deref(),
        )
        .into_iter()
        .find(|a| a.matches(&id))
        {
            let command = if app.terminal {
                self.config
                    .terminal
                    .iter()
                    .cloned()
                    .chain(app.exec)
                    .collect()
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
        // Cas 2 : retrouver le processus de la fenêtre (PID donné par X11,
        // ou par les identifiants de la connexion Wayland du client), puis
        // relire sa ligne de commande dans `/proc/PID/cmdline`, où les
        // arguments sont séparés par des octets nuls. Chaque `?` abandonne
        // (renvoie `None`) dès qu'une information manque.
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

    /// L'application de cette fenêtre a-t-elle déjà une tuile ?
    ///
    /// Comparaison sans tenir compte de la casse ; une fenêtre sans
    /// identifiant n'est jamais considérée comme ancrée.
    pub fn is_docked(&self, window: &Window) -> bool {
        let id = window_id(window).to_lowercase();
        !id.is_empty()
            && self
                .launchers()
                .iter()
                .any(|l| l.window_id().to_lowercase() == id)
    }

    /// Ancre l'application de `window` dans le dock, au rang `slot` (à la
    /// fin si `None`).
    ///
    /// Les rangs du dock comptent le logo et le Clip ; la liste des
    /// lanceurs non : d'où la soustraction de [`FIRST_LAUNCHER`] pour
    /// passer de l'un à l'autre (ici et dans les fonctions suivantes).
    pub fn keep_in_dock(&mut self, window: &Window, slot: Option<usize>) {
        if self.is_docked(window) {
            return;
        }
        let Some(launcher) = self.launcher_for(window) else {
            tracing::warn!("commande de l'application introuvable : rien d'ancré");
            return;
        };
        let mut dock = self.launchers();
        let at = slot
            .map(|s| s.saturating_sub(FIRST_LAUNCHER).min(dock.len()))
            .unwrap_or(dock.len());
        dock.insert(at, launcher);
        self.dock_changed(dock);
    }

    /// Retire la tuile `i` du dock.
    ///
    /// Sans effet sur le logo et le Clip (`checked_sub` renvoie `None` sous
    /// [`FIRST_LAUNCHER`]) et sur un rang hors de la liste.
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

    /// Déplace la tuile `from` au rang d'insertion `slot`.
    ///
    /// Une tuile lâchée à sa propre place ne déclenche ni écriture ni
    /// recalcul.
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

    /// Lance l'application de la tuile `i`.
    pub fn launch_tile(&self, i: usize) {
        if let Some(l) = self.dock.get(i).and_then(|t| t.launcher.as_ref()) {
            crate::spawn(&l.command);
        }
    }

    /// Double-clic sur une tuile : l'application revient au premier plan si
    /// elle tourne (comme dans Window Maker), sinon elle est lancée.
    ///
    /// Un tiroir n'est pas une application : le double-clic l'ignore.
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

    /// Lanceurs retenus par le Clip du bureau courant.
    pub fn clip_launchers(&self) -> &[Launcher] {
        self.workspaces
            .get(self.current_workspace)
            .map(|w| w.clip.as_slice())
            .unwrap_or_default()
    }

    /// Identifiants (en minuscules) des applications qui ont une fenêtre,
    /// sur n'importe quel bureau ou miniaturisée.
    ///
    /// Sert au témoin « lancée » des tuiles. Les quatre sources de fenêtres
    /// (bureau affiché, autres bureaux, miniaturisées, applications
    /// cachées) sont enchaînées par `chain` en un seul itérateur ; les
    /// fenêtres non gérées (`unmanaged`, menus X11 et autres) sont exclues.
    /// Un `HashSet` est un ensemble sans doublons, à recherche rapide.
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

    /// Rang d'insertion sous le pointeur pendant un glisser (`None` : hors
    /// du dock). Les rangs vont de [`FIRST_LAUNCHER`] à la fin des lanceurs.
    pub fn dock_slot_at(&self, pos: Point<f64, Logical>) -> Option<usize> {
        let last = self.dock.len();
        // Une case de plus que les tuiles : on peut lâcher après la dernière.
        let total = self.dock.len() + self.dockapps.len() + 1;
        (0..total).find_map(|i| {
            let rect = self.dock_tile_rect(i)?;
            if !rect.to_f64().contains(pos) {
                return None;
            }
            // Moitié haute : avant la tuile ; moitié basse : après.
            let after = pos.y >= rect.loc.y as f64 + rect.size.h as f64 / 2.0;
            Some((i + after as usize).clamp(FIRST_LAUNCHER, last))
        })
    }

    /// Commence un glisser depuis une tuile ou une appicon (le grab ne fait
    /// rien tant que le pointeur n'a pas bougé de quelques points).
    ///
    /// Appelé par `handle_left_press` (`shell.rs`) à l'appui du bouton.
    /// `rect` est le rectangle de l'élément saisi : on retient l'écart entre
    /// le pointeur et son coin, pour que la tuile suive la souris sans
    /// sauter.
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

    /// Fin d'un glisser lâché en `pos`.
    ///
    /// Le résultat dépend de l'origine (tuile, appicon, icône de rangée) et
    /// de la destination (rangée ouverte, dock, ou nulle part). Une rangée
    /// ouverte est prioritaire sur le dock. Le `match` sur le triplet
    /// énumère toutes les combinaisons ; `_` accepte n'importe quelle valeur
    /// et une garde `if …` ajoute une condition à un cas.
    fn finish_dock_drag(&mut self, source: DragSource, pos: Point<f64, Logical>) {
        use crate::rows::Row;
        let row_slot = self.row_slot_at(pos);
        let slot = self.dock_slot_at(pos);
        match (source, row_slot, slot) {
            // Vers une rangée (Clip, tiroir ouvert).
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
                // Un tiroir ne va pas dans un tiroir, ni le sien.
                let tile = self.dock.get(i).and_then(|t| t.launcher.clone());
                if let Some(l) = tile.filter(|l| l.drawer.is_none() || to == Row::Clip) {
                    if to != Row::Drawer(i) {
                        // La tuile quitte le dock : les tiroirs situés après
                        // elle reculent d'un rang, la destination aussi.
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
            // Vers le dock.
            (DragSource::Tile(i), None, Some(slot)) => self.move_in_dock(i, slot),
            (DragSource::Row(from, k), None, Some(slot)) => {
                // L'icône quitte sa rangée ; elle n'est ajoutée au dock que
                // si l'application n'y a pas déjà une tuile.
                if let Some(l) = self.row_item_launcher(from, k) {
                    self.remove_from_row(from, k);
                    let mut dock = self.launchers();
                    if !dock
                        .iter()
                        .any(|d| d.drawer.is_none() && d.window_id() == l.window_id())
                    {
                        let at = slot.saturating_sub(FIRST_LAUNCHER).min(dock.len());
                        dock.insert(at, l);
                        self.set_dock(dock);
                    }
                }
            }
            (DragSource::AppIcon(window), None, Some(slot)) => {
                self.keep_in_dock(&window, Some(slot))
            }
            // Lâchée hors de tout : retirée, comme dans Window Maker.
            (DragSource::Tile(i), None, None) => self.remove_from_dock(i),
            (DragSource::Row(from, k), None, None) => {
                self.remove_from_row(from, k);
            }
            // Une appicon lâchée hors de tout reste où elle est.
            (DragSource::AppIcon(_), None, None) => {}
        }
    }

    /// Clic sans glisser sur une tuile ou une icône saisie.
    ///
    /// Seul cas traité ici : un clic sur la tuile d'un tiroir l'ouvre ou le
    /// ferme. `if let Motif = valeur` exécute le bloc seulement si la valeur
    /// correspond au motif.
    fn click_dock_source(&mut self, source: DragSource) {
        if let DragSource::Tile(i) = source {
            if self.drawer_of(i).is_some() {
                self.toggle_drawer(i);
            }
        }
    }
}

/// Grab du pointeur pendant un glisser depuis le dock, une appicon ou une
/// rangée.
///
/// Un *grab* capte tous les événements du pointeur jusqu'à sa fin (voir
/// `grabs/mod.rs`). Celui-ci ne déplace rien lui-même : il tient à jour
/// `Waystep::dock_drag`, que le rendu dessine, puis applique le résultat au
/// relâchement.
pub struct DockDragGrab {
    start_data: GrabStartData<Waystep>,
    source: DragSource,
    /// Point saisi dans la tuile.
    offset: Point<f64, Logical>,
    /// Le pointeur s'est éloigné de plus de [`DRAG_DISTANCE`] : c'est un
    /// glisser, et non un simple clic.
    moved: bool,
}

/// Comportement du grab : seules `motion`, `button` et `unset` ont une
/// logique propre ; les autres fonctions transmettent l'événement tel quel.
impl PointerGrab<Waystep> for DockDragGrab {
    /// Le pointeur bouge : passé le seuil, la tuile fantôme suit le pointeur
    /// et le rang d'insertion sous lui est recalculé.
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

    /// Tous les boutons relâchés : fin du grab, et dépôt (ou clic) traité
    /// juste après.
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
            // Après le grab : la modification du dock rafraîchit le focus
            // du pointeur, dont le verrou est tenu ici.
            data.loop_handle.insert_idle(move |state| {
                if moved {
                    state.finish_dock_drag(source, pos);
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

    /// Fin du grab, quelle qu'en soit la cause : la tuile fantôme disparaît.
    fn unset(&mut self, data: &mut Waystep) {
        data.dock_drag = None;
    }
}

/// Tests unitaires du calcul de rang (fonction pure, sans compositeur).
/// `use super::*` importe tout ce que le module parent définit.
#[cfg(test)]
mod tests {
    use super::*;

    /// Garantit que le rang final tient compte du retrait de la tuile
    /// déplacée (voir [`move_index`]).
    #[test]
    fn move_index_accounts_for_removal() {
        // Lanceurs a b c (rangs 2 3 4) : a lâché après c (rang 5) → fin.
        assert_eq!(move_index(0, 3), 2);
        assert_eq!(move_index(2, 0), 0);
        assert_eq!(move_index(1, 1), 1);
        assert_eq!(move_index(1, 2), 1);
    }
}
