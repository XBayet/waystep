//! `xdg_shell` : fenêtres d'application (`xdg_toplevel`) et menus
//! (`xdg_popup`).
//!
//! # Place dans l'ensemble
//!
//! `xdg_shell` est le protocole par lequel une surface Wayland devient une
//! fenêtre ordinaire (titre, maximiser, plein écran, réduire…) ou un menu
//! attaché à une autre surface. Ce fichier implémente
//! [`XdgShellHandler`] selon le modèle de délégation décrit dans
//! `handlers/mod.rs` ; les décisions de placement et d'état sont prises
//! ailleurs (`layout.rs`, `shell.rs`), ce fichier ne fait que traduire les
//! requêtes des clients en appels à ces fonctions.
//!
//! Le dialogue suit un schéma *configure / ack / commit* : le compositeur
//! propose un état (taille, maximisé…) par un `configure`, le client
//! l'accepte, dessine, puis valide par un `commit`. Les fonctions
//! `with_pending_state` + `send_pending_configure` préparent puis envoient
//! cette proposition.
//!
//! Les déplacements et redimensionnements demandés par le client (clic dans
//! une barre de titre dessinée par l'application) démarrent un *grab* du
//! pointeur défini dans `grabs/` : tant qu'il dure, tous les mouvements de
//! la souris lui sont envoyés au lieu d'aller aux clients.
//!
//! # Notions Rust rencontrées ici
//!
//! - `let (Some(a), Some(b)) = (…, …) else { return; }` : motif sur un
//!   couple, qui exige que les deux valeurs soient présentes.
//! - `match` sur un `enum` (`PopupKind::Xdg`, `PopupKind::InputMethod`) :
//!   chaque variante est traitée ; le compilateur refuse un `match` qui en
//!   oublie une.
//! - `let _ = …;` : ignorer volontairement un résultat (ici une erreur sans
//!   conséquence), ce qui fait taire l'avertissement du compilateur.
//! - Visibilité : `fn check_grab` (privée au module) contre
//!   `pub fn handle_commit` (appelée depuis `compositor.rs`).

use smithay::{
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKeyboardGrab, PopupKind,
        PopupManager, PopupPointerGrab, PopupUngrabStrategy, Space, Window,
    },
    input::{
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            protocol::{wl_output, wl_seat, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::{IsAlive, Rectangle, Serial, SERIAL_COUNTER},
    wayland::shell::xdg::{
        PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
    },
};

use crate::{
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
    shell::toplevel_surface,
    Waystep,
};

/// Réactions de Waystep aux fenêtres et menus `xdg_shell`.
impl XdgShellHandler for Waystep {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    /// Une application crée une fenêtre. Elle n'a encore ni contenu ni
    /// taille : on l'ajoute à l'espace (`Space`, l'ensemble des fenêtres
    /// affichées avec leur position) et on attend son premier commit.
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let window = Window::new_wayland_window(surface);
        // Position provisoire : la vraie place est choisie au premier
        // affichage, quand la taille de la fenêtre est connue.
        let title = self.theme.title_height.round() as i32;
        self.space.map_element(window, (48, 48 + title), false);

        // Comme Window Maker, la nouvelle fenêtre recevra le focus à son premier affichage.
        // (voir `handlers/compositor.rs`, `commit`).
        self.pending_focus.push(wl_surface);
    }

    /// Un menu est créé : on le recadre dans l'écran et on le confie au
    /// `PopupManager` de Smithay, qui suit l'arbre des menus imbriqués.
    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    /// Le client demande à replacer un menu existant (nouveau *positioner*,
    /// les règles de placement relatives au parent). `token` identifie la
    /// demande dans la réponse `repositioned`.
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    /// La fenêtre est détruite par son client : on l'oublie partout où elle
    /// peut se trouver (en attente de focus, miniaturisée, sur un autre
    /// bureau, à l'écran).
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        // Étape 1 : listes annexes.
        self.pending_focus.retain(|s| *s != wl_surface);
        self.miniaturized
            .retain(|m| toplevel_surface(&m.window).as_ref() != Some(&wl_surface));
        self.forget_hidden_window(&wl_surface);
        // Étape 2 : fenêtre affichée. Si elle n'est pas à l'écran, rien de
        // plus à faire.
        let Some(window) = self.window_for(&wl_surface) else {
            return;
        };
        // Avait-elle le focus clavier ? (Un focus déjà mort compte aussi :
        // le client a pu détruire la surface avant l'objet fenêtre.)
        let had_focus = self
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| f.surface().as_ref() == Some(&wl_surface) || !f.alive());
        self.space.unmap_elem(&window);
        // Comme Window Maker : le focus passe à la fenêtre la plus haute restante.
        if had_focus {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer_focus();
    }

    // Les requêtes d'état suivantes (maximiser, plein écran, réduire) ne
    // concernent que les fenêtres affichées ; les autres sont ignorées.

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.set_maximized(&window, true);
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.set_maximized(&window, false);
        }
    }

    /// Plein écran, sur la sortie demandée par le client s'il en nomme une.
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        output: Option<wl_output::WlOutput>,
    ) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            let output = output.as_ref().and_then(Output::from_resource);
            self.set_fullscreen(&window, true, output);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.set_fullscreen(&window, false, None);
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        // Bouton « réduire » des applications qui dessinent leurs propres décorations.
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.miniaturize(&window, SERIAL_COUNTER.next_serial());
        }
    }

    /// Le client demande un déplacement interactif (appui dans sa propre
    /// barre de titre). Accepté seulement si le bouton est encore enfoncé
    /// (voir [`check_grab`]) ; on lance alors le grab de déplacement.
    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            // Une requête pour une fenêtre non affichée (miniaturisée…) est ignorée :
            // un client ne doit pas pouvoir faire tomber le compositeur.
            let (Some(pointer), Some(window)) = (seat.get_pointer(), self.window_for(wl_surface))
            else {
                return;
            };
            // Plein écran : pas de déplacement (voir `shell.rs`).
            if !self.can_move_or_resize(&window, true) {
                return;
            }
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };

            let grab = MoveSurfaceGrab::new(start_data, window, initial_window_location);

            // `Focus::Clear` : pendant le grab, aucun client n'a le focus du
            // pointeur.
            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    /// Le client demande un redimensionnement interactif par le bord
    /// `edges`. Même vérification que pour le déplacement ; la fenêtre est
    /// en plus prévenue qu'elle entre dans l'état « Resizing ».
    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let (Some(pointer), Some(window)) = (seat.get_pointer(), self.window_for(wl_surface))
            else {
                return;
            };
            if !self.can_move_or_resize(&window, false) {
                return;
            }
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };
            let initial_window_size = window.geometry().size;

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });

            surface.send_pending_configure();

            // `edges.into()` convertit le bord du protocole en
            // `ResizeEdge` de Waystep, grâce à `impl From` dans
            // `grabs/resize_grab.rs`.
            let grab = ResizeSurfaceGrab::start(
                start_data,
                window,
                edges.into(),
                Rectangle::new(initial_window_location, initial_window_size),
            );

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    /// Menu ou liste déroulante d'une application : tant qu'il est ouvert, le
    /// clavier lui est réservé et un clic hors de l'application le ferme.
    ///
    /// Le protocole n'accepte un tel grab qu'en réponse à une action récente
    /// de l'utilisateur, identifiée par `serial` ; s'il ne correspond pas au
    /// grab en cours, le menu est fermé aussitôt.
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Self>::from_resource(&seat) else {
            return;
        };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        // Seules les fenêtres affichées (et plus tard les surfaces layer-shell)
        // peuvent ouvrir un menu avec grab.
        // Session verrouillée : aucun menu ne doit prendre le clavier (la
        // saisie du mot de passe irait au client).
        if self.is_locked() || !self.can_grab_popup(&root) {
            let _ = PopupManager::dismiss_popup(&root, &kind);
            return;
        }
        let Ok(mut grab) = self.popups.grab_popup(root.into(), kind, &seat, serial) else {
            return;
        };
        // Clavier : un autre grab est actif et ce menu n'en est pas la suite
        // (ni le même sérial, ni celui du menu parent) ? On renonce. Sinon le
        // menu prend le focus et le grab du clavier.
        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        // Pointeur : même règle ; `Focus::Keep` laisse le pointeur sur la
        // surface où il est.
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }
}

// Xdg Shell
// Génère les `Dispatch` de `xdg_wm_base`, `xdg_surface`, `xdg_toplevel`,
// `xdg_popup`, `xdg_positioner` (voir `handlers/mod.rs`).
delegate_xdg_shell!(Waystep);

/// Vérifie qu'une demande de déplacement ou de redimensionnement répond bien
/// à un appui en cours sur une surface du même client, et renvoie les
/// données de départ du grab implicite du bouton.
///
/// Quand un bouton est enfoncé, Smithay ouvre un grab « clic » qui envoie
/// les événements à la surface appuyée jusqu'au relâchement. Un client ne
/// peut demander un déplacement que pendant ce grab, avec son sérial ; cela
/// empêche une application de s'emparer du pointeur à tout moment.
fn check_grab(
    seat: &Seat<Waystep>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<PointerGrabStartData<Waystep>> {
    let pointer = seat.get_pointer()?;

    // Check that this surface has a click grab.
    if !pointer.has_grab(serial) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let (focus, _) = start_data.focus.as_ref()?;
    // If the focus was for a different surface, ignore the request.
    // (En pratique, on compare les clients : une sous-surface du même client
    // suffit.)
    if !smithay::wayland::seat::WaylandFocus::same_client_as(focus, &surface.id()) {
        return None;
    }

    Some(start_data)
}

/// Should be called on `WlSurface::commit`
///
/// Envoie le premier `configure` d'une fenêtre ou d'un menu à son premier
/// commit : le protocole veut que le client ait d'abord validé son rôle
/// avant de recevoir son état initial. Appelé par
/// `handlers/compositor.rs` pour chaque commit.
pub fn handle_commit(popups: &mut PopupManager, space: &Space<Window>, surface: &WlSurface) {
    // Handle toplevel commits.
    // `filter_map` garde les fenêtres Wayland (les fenêtres X11 n'ont pas
    // de `toplevel()`) et en extrait l'objet `xdg_toplevel`.
    if let Some(toplevel) = space
        .elements()
        .filter_map(|w| w.toplevel())
        .find(|t| t.wl_surface() == surface)
    {
        if !toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }

    // Handle popup commits.
    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    if let Err(err) = xdg.send_configure() {
                        tracing::warn!(?err, "configure initial d'une popup");
                    }
                }
            }
            // Popups des méthodes de saisie : rien à configurer ici.
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

/// Aides propres aux menus d'application.
impl Waystep {
    /// La surface racine d'un menu peut-elle en prendre le grab ?
    fn can_grab_popup(&self, root: &WlSurface) -> bool {
        self.window_for(root).is_some() || self.placed_layer_for(root).is_some()
    }

    /// Recadre un menu pour qu'il tienne dans l'écran.
    ///
    /// Smithay sait déplacer ou retourner un menu selon les règles de son
    /// *positioner* (`get_unconstrained_geometry`), à condition de lui
    /// donner la zone autorisée dans le repère de la fenêtre parente. Le
    /// calcul ci-dessous fait ce changement de repère.
    pub fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self.window_for(&root) else {
            // Menu d'une barre layer-shell : contraint à la sortie de la barre.
            if let Some(mut target) = self.layer_popup_target(&root) {
                target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
                popup.with_pending_state(|state| {
                    state.geometry = state.positioner.get_unconstrained_geometry(target);
                });
            }
            return;
        };
        // Sortie qui contient la fenêtre, à défaut la première.
        let Some(window_geo) = self.space.element_geometry(&window) else {
            return;
        };
        let Some(output_geo) = self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .find(|g| g.overlaps(window_geo))
            .or_else(|| self.primary_output_geometry())
        else {
            return;
        };

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
