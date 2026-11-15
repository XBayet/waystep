// SPDX-License-Identifier: GPL-3.0-or-later
//! XWayland : applications X11, gérées comme les fenêtres Wayland (cadre,
//! placement, focus, bureaux…), et pont pour les dock-apps Window Maker
//! d'origine : leur fenêtre-icône prend une tuile du dock.
//!
//! # Place dans l'ensemble
//!
//! **XWayland** est un serveur X11 qui tourne lui-même comme client
//! Wayland de Waystep : les vieilles applications X11 s'y connectent comme
//! à un serveur X ordinaire, et chacune de leurs fenêtres devient une
//! surface Wayland que Waystep affiche. Pour décider où et comment ces
//! fenêtres apparaissent, Waystep joue aussi le rôle de **gestionnaire de
//! fenêtres X11 (WM)** : c'est `X11Wm` de Smithay, qui reçoit les requêtes
//! X11 (afficher, déplacer, maximiser…) et les transmet aux méthodes du
//! trait `XwmHandler` implémenté ici.
//!
//! Une fois enveloppée dans un `smithay::desktop::Window`, une fenêtre X11
//! est traitée par le reste du compositeur (`layout.rs`, `focus.rs`,
//! `workspace.rs`, `render.rs`) comme une fenêtre Wayland. Les dock-apps
//! X11 de Window Maker (wmclock, wmcpu…) sont l'exception : elles vont dans
//! `self.dockapps`, comme les dock-apps natives de `dockapp.rs`, et occupent
//! une tuile du dock.
//!
//! # Notions rencontrées
//!
//! - **fenêtre « override-redirect »** : fenêtre X11 que le WM ne doit pas
//!   gérer (menus déroulants, bulles d'aide) ; elle se place elle-même.
//! - **WM_HINTS** : propriété X11 où une application indique notamment son
//!   état initial et sa « fenêtre-icône ». Les dock-apps de Window Maker
//!   démarrent à l'état « withdrawn » (invisibles) avec une fenêtre-icône
//!   que le dock affiche.
//! - **sérial** : numéro croissant que Wayland associe aux événements
//!   d'entrée et de focus ; `SERIAL_COUNTER.next_serial()` en fournit un
//!   nouveau.
//! - **grab du pointeur** : pendant un déplacement ou un redimensionnement,
//!   le pointeur est « capturé » par une opération ; on n'en démarre pas une
//!   seconde (`is_grabbed`).
//! - Rust : `impl Trait for Type` (Waystep implémente `XwmHandler`),
//!   `Option` et `?` dans une fonction qui renvoie `Option`, `matches!` avec
//!   garde, `retain` (filtrer un `Vec` sur place), `#[derive(Default)]`.

use std::{process::Stdio, time::Duration};

use smithay::{
    delegate_xwayland_shell,
    desktop::Window,
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        xwm::{Reorder, ResizeEdge as X11ResizeEdge, WmWindowProperty, XwmId},
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
    },
};

use crate::{
    dockapp::{DockApp, DockAppSource},
    grabs::resize_grab::ResizeEdge,
    shell::{toplevel_surface, window_data},
    CalloopData, Waystep,
};

/// État XWayland du compositeur.
///
/// `#[derive(Default)]` génère une valeur « vide » (tous les `Option` à
/// `None`, liste vide) : c'est l'état avant le démarrage de XWayland, et
/// celui qu'on rétablit s'il s'arrête.
#[derive(Default)]
pub struct XState {
    /// Gestionnaire de fenêtres X11 de Smithay, présent une fois XWayland prêt.
    pub wm: Option<X11Wm>,
    /// Fenêtres X11 connues (créées, pas forcément affichées).
    pub surfaces: Vec<X11Surface>,
    /// Numéro d'affichage X (le `N` de `DISPLAY=:N`).
    pub display: Option<u32>,
    /// Connexion X11 à nous, pour lire les propriétés brutes.
    pub conn: Option<x11rb::rust_connection::RustConnection>,
}

/// WM_HINTS brut : (fenêtre-icône, état initial « withdrawn »).
///
/// Lit directement la propriété sur le serveur X (requête bloquante). Les
/// constantes et indices suivent la structure WM_HINTS de l'ICCCM : mot 0 =
/// drapeaux, mot 2 = état initial (0 = withdrawn), mot 4 = fenêtre-icône.
/// Renvoie `None` si la propriété est absente ou illisible ; chaque `?`
/// sort alors immédiatement avec `None`.
fn raw_wm_hints(
    conn: &x11rb::rust_connection::RustConnection,
    window: u32,
) -> Option<(Option<u32>, bool)> {
    // `use` local : ces noms ne servent que dans cette fonction.
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    const STATE_HINT: u32 = 1 << 1;
    const ICON_WINDOW_HINT: u32 = 1 << 3;
    let reply = conn
        .get_property(false, window, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, 0, 9)
        .ok()?
        .reply()
        .ok()?;
    let v: Vec<u32> = reply.value32()?.collect();
    let flags = *v.first()?;
    // Chaque champ n'est valide que si son drapeau est présent.
    let withdrawn = flags & STATE_HINT != 0 && v.get(2) == Some(&0);
    // `bool::then(|| …)` donne `Some(…)` si la condition est vraie, sinon `None`.
    let icon = (flags & ICON_WINDOW_HINT != 0)
        .then(|| v.get(4).copied())
        .flatten();
    Some((icon.filter(|i| *i != 0), withdrawn))
}

/// Lance XWayland ; `on_ready` est appelé quand il est prêt, ou s'il n'a pas
/// pu démarrer, ou au bout de 5 s au plus tard.
///
/// Concrètement, ce « on_ready » est `launch_startup_programs` (dans
/// `state.rs`) : les programmes de démarrage et les dock-apps attendent
/// XWayland pour que les applications X11 trouvent `DISPLAY`. Cette
/// fonction ne s'exécute qu'une fois même si elle est appelée plusieurs
/// fois (elle consomme la liste avec `take()`), ce qui permet d'empiler
/// sans risque les différents cas ci-dessous.
pub fn start(event_loop: &mut EventLoop<'static, CalloopData>, state: &mut Waystep) {
    // Étape 1 : lancement du processus Xwayland, sorties standard ignorées.
    // XWayland démarre en arrière-plan ; on sera prévenu par un événement.
    let spawned = XWayland::spawn(
        &state.display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        Stdio::null(),
        Stdio::null(),
        |_| {},
    );
    let (xwayland, client) = match spawned {
        Ok(x) => x,
        Err(err) => {
            tracing::warn!(%err, "XWayland n'a pas pu être lancé");
            state.launch_startup_programs();
            return;
        }
    };
    // Étape 2 : à l'événement « prêt », démarrage du WM X11 sur le socket
    // fourni, ouverture d'une seconde connexion X11 en lecture (pour
    // `raw_wm_hints`) et publication de `DISPLAY` pour les programmes
    // lancés ensuite. Prêt ou en erreur, les programmes de démarrage partent.
    let handle = event_loop.handle();
    let inserted = event_loop
        .handle()
        .insert_source(xwayland, move |event, _, data| {
            match event {
                XWaylandEvent::Ready {
                    x11_socket,
                    display_number,
                } => match X11Wm::start_wm(handle.clone(), x11_socket, client.clone()) {
                    Ok(wm) => {
                        data.xstate.wm = Some(wm);
                        data.xstate.display = Some(display_number);
                        data.xstate.conn = x11rb::rust_connection::RustConnection::connect(Some(
                            &format!(":{display_number}"),
                        ))
                        .map(|(c, _)| c)
                        .map_err(|err| tracing::warn!(%err, "connexion X11 de lecture"))
                        .ok();
                        std::env::set_var("DISPLAY", format!(":{display_number}"));
                        tracing::info!(display_number, "XWayland prêt");
                    }
                    Err(err) => tracing::warn!(%err, "gestionnaire X11 impossible"),
                },
                XWaylandEvent::Error => tracing::warn!("XWayland s'est arrêté au démarrage"),
            }
            data.launch_startup_programs();
        });
    if let Err(err) = inserted {
        tracing::warn!(%err, "source XWayland");
        state.launch_startup_programs();
        return;
    }
    // Filet de sécurité : ne jamais retenir les programmes de démarrage.
    let _ = event_loop.handle().insert_source(
        Timer::from_duration(Duration::from_secs(5)),
        |_, _, data| {
            data.launch_startup_programs();
            TimeoutAction::Drop
        },
    );
}

/// Méthodes de `Waystep` propres à X11. Un type Rust peut avoir plusieurs
/// blocs `impl` répartis dans différents fichiers : chacun ajoute des
/// méthodes au même type.
impl Waystep {
    /// Fenêtre (de l'espace, d'un autre bureau ou miniaturisée) d'une surface X11.
    ///
    /// On cherche successivement dans les trois endroits où une fenêtre peut
    /// se trouver ; `or_else` n'exécute la recherche suivante que si la
    /// précédente a échoué. `cloned()` rend une copie du `Window` (un
    /// pointeur partagé, la copie est donc peu coûteuse).
    pub fn window_for_x11(&self, x: &X11Surface) -> Option<Window> {
        self.space
            .elements()
            .find(|w| w.x11_surface() == Some(x))
            .cloned()
            .or_else(|| {
                self.workspaces
                    .iter()
                    .flat_map(|ws| ws.windows.iter().map(|(w, _)| w))
                    .find(|w| w.x11_surface() == Some(x))
                    .cloned()
            })
            .or_else(|| {
                self.miniaturized
                    .iter()
                    .map(|m| &m.window)
                    .find(|w| w.x11_surface() == Some(x))
                    .cloned()
            })
    }

    /// Dock-app Window Maker : fenêtre « withdrawn » avec une fenêtre-icône.
    /// Renvoie la fenêtre-icône à placer dans le dock.
    ///
    /// Appelée pour chaque fenêtre X11 qui demande à s'afficher ; `None`
    /// signifie « fenêtre ordinaire ».
    fn legacy_dockapp_icon(&self, window: &X11Surface) -> Option<X11Surface> {
        // État initial « withdrawn » avec une fenêtre-icône, comme le font
        // les dock-apps de Window Maker (libdockapp). x11rb ne sait pas lire
        // cet état : des WM_HINTS lisibles par Smithay ne sont donc pas ceux
        // d'une dock-app, et on évite la lecture brute, bloquante (un client
        // qui tient le serveur X, XGrabServer, la ferait attendre).
        if window.hints().is_some() {
            return None;
        }
        let (icon, withdrawn) = raw_wm_hints(self.xstate.conn.as_ref()?, window.window_id())?;
        let icon = icon?;
        if !withdrawn {
            return None;
        }
        // La fenêtre est sa propre icône : on l'affiche telle quelle.
        if icon == window.window_id() {
            return Some(window.clone());
        }
        // Fenêtre-icône de premier niveau : c'est elle qu'on affiche. Fille
        // de la fenêtre principale (cas courant, wmgeneral) : XWayland ne lui
        // donne pas de surface propre, on affiche alors la fenêtre principale,
        // que ces dock-apps dessinent de la même façon.
        Some(
            self.xstate
                .surfaces
                .iter()
                .find(|s| s.window_id() == icon)
                .cloned()
                .unwrap_or_else(|| window.clone()),
        )
    }

    /// Enregistre une dock-app X11 et lui donne sa tuile.
    ///
    /// L'emplacement (`slot`) vient de `dockapp_slots`, rempli au lancement
    /// des dock-apps de la configuration et indexé par PID : la dock-app
    /// retrouve ainsi sa place dans l'ordre configuré, quel que soit l'ordre
    /// d'arrivée. Une dock-app inconnue va en fin de liste (`usize::MAX`).
    fn add_legacy_dockapp(&mut self, main: X11Surface, icon: X11Surface) {
        // PID du client X11 : via XRes si disponible, sinon la propriété
        // `_NET_WM_PID` déclarée par la fenêtre.
        let pid = main.get_client_pid().ok().or_else(|| main.pid());
        let slot = pid
            .and_then(|p| self.dockapp_slots.get(&p).copied())
            .unwrap_or(usize::MAX);
        let app_id = main.class();
        tracing::info!(%app_id, slot, "dock-app X11 connectée");
        let _ = icon.set_mapped(true);
        self.dockapps.push(DockApp {
            source: DockAppSource::X11 { main, icon },
            app_id,
            slot,
        });
        self.dockapps.sort_by_key(|d| d.slot);
        self.place_x11_dockapps();
    }

    /// Les fenêtres-icônes X11 suivent leur tuile (ordre, colonnes).
    ///
    /// Les dock-apps se rangent dans le dock après les appicons : la `j`-ième
    /// dock-app occupe la tuile `dock.len() + j`. On n'envoie une
    /// configuration X11 que si la géométrie change, pour éviter un
    /// aller-retour inutile avec le client.
    pub fn place_x11_dockapps(&self) {
        let tile = self.theme.tile_size.round() as i32;
        for (j, d) in self.dockapps.iter().enumerate() {
            if let DockAppSource::X11 { icon, .. } = &d.source {
                if let Some(rect) = self.dock_tile_rect(self.dock.len() + j) {
                    let target = Rectangle::new(rect.loc, (tile, tile).into());
                    if icon.geometry() != target {
                        let _ = icon.configure(target);
                    }
                }
            }
        }
    }

    /// Oublie une fenêtre X11 masquée ou détruite : retrait des dock-apps,
    /// de l'espace, des fenêtres miniaturisées et de tous les bureaux.
    ///
    /// Si elle avait le focus, celui-ci passe à la fenêtre gérée la plus
    /// haute restante (les fenêtres non gérées, menus et bulles, sont
    /// ignorées).
    fn forget_x11(&mut self, window: &X11Surface) {
        self.dockapps.retain(|d| {
            !matches!(&d.source, DockAppSource::X11 { main, icon } if main == window || icon == window)
        });
        if let Some(w) = self.window_for_x11(window) {
            let had_focus = self.focused_window().as_ref() == Some(&w);
            self.space.unmap_elem(&w);
            self.miniaturized.retain(|m| m.window != w);
            for ws in &mut self.workspaces {
                ws.windows.retain(|(x, _)| *x != w);
            }
            if had_focus {
                let next = self
                    .space
                    .elements()
                    .rev()
                    .find(|w| !window_data(w).borrow().unmanaged)
                    .cloned();
                self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
            }
            self.refresh_pointer_focus();
        }
    }
}

/// Traduit un bord de redimensionnement X11 en celui de Waystep
/// (`grabs/resize_grab.rs`). Le `match` doit couvrir toutes les variantes :
/// le compilateur refuse un oubli.
fn resize_edge(edge: X11ResizeEdge) -> ResizeEdge {
    match edge {
        X11ResizeEdge::Top => ResizeEdge::TOP,
        X11ResizeEdge::Bottom => ResizeEdge::BOTTOM,
        X11ResizeEdge::Left => ResizeEdge::LEFT,
        X11ResizeEdge::Right => ResizeEdge::RIGHT,
        X11ResizeEdge::TopLeft => ResizeEdge::TOP_LEFT,
        X11ResizeEdge::TopRight => ResizeEdge::TOP_RIGHT,
        X11ResizeEdge::BottomLeft => ResizeEdge::BOTTOM_LEFT,
        X11ResizeEdge::BottomRight => ResizeEdge::BOTTOM_RIGHT,
    }
}

/// Réponses de Waystep, en tant que gestionnaire de fenêtres X11, aux
/// requêtes des applications X11.
///
/// Smithay appelle ces méthodes depuis la boucle d'événements quand le
/// serveur XWayland transmet une requête. Presque toutes commencent par
/// `crate::udev::wake` : une fenêtre X11 qui apparaît, bouge ou disparaît
/// change l'écran, il faut réveiller le rendu à la demande du backend TTY.
impl XwmHandler for Waystep {
    /// Accès au WM X11. `expect` arrête le programme avec ce message si
    /// l'`Option` est vide ; Smithay n'appelle ces méthodes qu'une fois le
    /// WM démarré, ce cas ne devrait donc pas se produire.
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        self.xstate.wm.as_mut().expect("gestionnaire X11 démarré")
    }

    fn new_window(&mut self, _: XwmId, window: X11Surface) {
        self.xstate.surfaces.push(window);
    }

    fn new_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        self.xstate.surfaces.push(window);
    }

    /// Une fenêtre X11 gérée demande à s'afficher.
    ///
    /// Dock-app Window Maker → tuile du dock. Sinon, la fenêtre est placée
    /// comme une fenêtre Wayland (d'abord à une position provisoire sous la
    /// barre de titre, puis par `place_new_window` si sa taille est déjà
    /// connue), passée au premier plan côté X11 et reçoit le focus.
    fn map_window_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        tracing::debug!(id = window.window_id(), class = %window.class(), "fenêtre X11 à afficher");
        if let Some(icon) = self.legacy_dockapp_icon(&window) {
            self.add_legacy_dockapp(window, icon);
            return;
        }
        // Déjà gérée (affichée, sur un autre bureau ou miniaturisée) : rien à faire.
        if self.window_for_x11(&window).is_some() {
            return;
        }
        let _ = window.set_mapped(true);
        let w = Window::new_x11_window(window.clone());
        let geo = window.geometry();
        let title = self.theme.title_height.round() as i32;
        self.space.map_element(w.clone(), (48, 48 + title), false);
        if geo.size.w > 0 && geo.size.h > 0 {
            self.place_new_window(&w);
        }
        self.sync_x11_geometry(&w);
        if let Some(wm) = self.xstate.wm.as_mut() {
            let _ = wm.raise_window(&window);
        }
        self.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
    }

    fn mapped_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        // Menus, bulles d'aide… : à leur place, au-dessus, sans cadre ni focus.
        let w = Window::new_x11_window(window.clone());
        window_data(&w).borrow_mut().unmanaged = true;
        self.space.map_element(w, window.geometry().loc, false);
        self.refresh_pointer_focus();
    }

    /// La fenêtre a été masquée par son application : on l'oublie (elle
    /// pourra redemander à s'afficher plus tard).
    fn unmapped_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        self.forget_x11(&window);
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        self.forget_x11(&window);
        self.xstate.surfaces.retain(|s| *s != window);
    }

    /// Une application X11 demande une position ou une taille.
    ///
    /// Waystep reste maître du placement : la taille demandée est accordée,
    /// la position seulement pour une fenêtre pas encore gérée. Une fenêtre
    /// maximisée, plein écran ou aimantée (`snap`) garde sa géométrie, et une
    /// fenêtre-icône de dock-app garde la taille de sa tuile.
    fn configure_request(
        &mut self,
        _: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _: Option<Reorder>,
    ) {
        crate::udev::wake(self);
        // Fenêtre-icône d'une dock-app : sa taille est celle de la tuile.
        if self
            .dockapps
            .iter()
            .any(|d| matches!(&d.source, DockAppSource::X11 { icon, .. } if *icon == window))
        {
            self.place_x11_dockapps();
            return;
        }
        let mut geo = window.geometry();
        if let Some(w) = w {
            geo.size.w = w as i32;
        }
        if let Some(h) = h {
            geo.size.h = h as i32;
        }
        match self.window_for_x11(&window) {
            // Fenêtre gérée et affichée : la taille est accordée, la position
            // reste celle choisie par Waystep (sauf maximisée / plein écran).
            Some(win) => {
                // `borrow()` emprunte en lecture les données de fenêtre
                // (stockées dans un `RefCell`) ; `drop(data)` rend l'emprunt
                // avant d'appeler d'autres méthodes qui pourraient les modifier.
                let data = window_data(&win).borrow();
                if data.maximized || data.snap.is_some() || data.fullscreen.is_some() {
                    return;
                }
                drop(data);
                if let Some(loc) = self.space.element_location(&win) {
                    geo.loc = loc;
                }
                let _ = window.configure(geo);
            }
            // Fenêtre pas encore gérée : position et taille accordées telles quelles.
            None => {
                if let Some(x) = x {
                    geo.loc.x = x;
                }
                if let Some(y) = y {
                    geo.loc.y = y;
                }
                let _ = window.configure(geo);
            }
        }
    }

    /// Une fenêtre X11 a effectivement changé de géométrie. Seules les
    /// fenêtres override-redirect (qui se placent elles-mêmes) sont suivies ;
    /// pour les autres, c'est Waystep qui décide de la position.
    fn configure_notify(
        &mut self,
        _: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _: Option<u32>,
    ) {
        crate::udev::wake(self);
        if !window.is_override_redirect() {
            return;
        }
        if let Some(w) = self.window_for_x11(&window) {
            self.space.map_element(w, geometry.loc, false);
        }
    }

    fn property_notify(&mut self, _: XwmId, _: X11Surface, _: WmWindowProperty) {}

    // Demandes d'état (maximiser, plein écran, miniaturiser) : relayées aux
    // mêmes fonctions que pour les fenêtres Wayland.

    fn maximize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_maximized(&w, true);
        }
    }

    fn unmaximize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_maximized(&w, false);
        }
    }

    fn fullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_fullscreen(&w, true, None);
        }
    }

    fn unfullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_fullscreen(&w, false, None);
        }
    }

    fn minimize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.miniaturize(&w, SERIAL_COUNTER.next_serial());
        }
    }

    /// L'application demande un redimensionnement interactif (clic sur un
    /// bord qu'elle dessine elle-même). Ignoré si la fenêtre est inconnue,
    /// s'il n'y a pas de pointeur, ou si une autre opération tient déjà le
    /// pointeur.
    fn resize_request(&mut self, _: XwmId, window: X11Surface, button: u32, edge: X11ResizeEdge) {
        // `let (…) = (…) else { … }` : on exige les deux `Some` à la fois.
        let (Some(w), Some(pointer)) = (self.window_for_x11(&window), self.seat.get_pointer())
        else {
            return;
        };
        if !pointer.is_grabbed() {
            let pos = pointer.current_location();
            self.start_resize(
                w,
                resize_edge(edge),
                pos,
                button,
                SERIAL_COUNTER.next_serial(),
            );
        }
    }

    /// Déplacement interactif demandé par l'application (même logique que
    /// `resize_request`).
    fn move_request(&mut self, _: XwmId, window: X11Surface, button: u32) {
        let (Some(w), Some(pointer)) = (self.window_for_x11(&window), self.seat.get_pointer())
        else {
            return;
        };
        if !pointer.is_grabbed() {
            let pos = pointer.current_location();
            self.start_move(w, pos, button, SERIAL_COUNTER.next_serial());
        }
    }

    /// Le serveur XWayland s'est arrêté (plantage ou fin) : on remet l'état
    /// X11 à zéro et on retire partout les fenêtres X11, puis le focus passe
    /// à la fenêtre gérée la plus haute restante.
    fn disconnected(&mut self, _: XwmId) {
        crate::udev::wake(self);
        tracing::warn!("XWayland déconnecté");
        self.xstate = XState::default();
        // Fenêtres et dock-apps X11 : mortes avec le serveur, retirées tout de
        // suite (sinon leurs tuiles et cadres resteraient affichés).
        let dead: Vec<Window> = self
            .space
            .elements()
            .filter(|w| w.x11_surface().is_some())
            .cloned()
            .collect();
        for w in &dead {
            self.space.unmap_elem(w);
        }
        for ws in &mut self.workspaces {
            ws.windows.retain(|(w, _)| w.x11_surface().is_none());
        }
        self.miniaturized
            .retain(|m| m.window.x11_surface().is_none());
        self.dockapps
            .retain(|d| !matches!(d.source, DockAppSource::X11 { .. }));
        let top = self
            .space
            .elements()
            .rev()
            .find(|w| !window_data(w).borrow().unmanaged)
            .cloned();
        self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
        self.refit_windows();
    }
}

/// Protocole `xwayland_shell` : relie une fenêtre X11 à la surface Wayland
/// que XWayland crée pour elle. Cette association arrive parfois après la
/// demande d'affichage ; c'est pourquoi le focus est rattrapé ici.
impl XWaylandShellHandler for Waystep {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _: XwmId, _: WlSurface, window: X11Surface) {
        // La fenêtre a maintenant une surface : le focus clavier peut la suivre.
        if let Some(w) = self.window_for_x11(&window) {
            if self.focused_window().is_none() && toplevel_surface(&w).is_some() {
                self.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
            }
        }
        self.refresh_pointer_focus();
    }
}
// Branche les messages du protocole `xwayland_shell` sur l'implémentation ci-dessus.
delegate_xwayland_shell!(Waystep);
