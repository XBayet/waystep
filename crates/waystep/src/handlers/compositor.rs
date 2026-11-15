//! `wl_compositor` et `wl_shm` : création des surfaces et réception de leur
//! contenu.
//!
//! # Place dans l'ensemble
//!
//! Une *surface* (`wl_surface`) est un rectangle d'image appartenant à un
//! client ; elle ne devient une fenêtre, un menu ou une barre qu'une fois
//! qu'un autre protocole lui donne un *rôle* (`xdg_toplevel`,
//! `xdg_popup`, `layer_surface`…). Le client prépare l'état de sa surface
//! (tampon d'image, zone abîmée, taille…) puis l'applique d'un coup par un
//! *commit*. Ce fichier reçoit tous les commits et les redistribue :
//! fenêtres (`shell.rs`, `layout.rs`), surfaces layer-shell
//! (`layer_shell.rs`), menus (`xdg_shell.rs`), redimensionnement en cours
//! (`grabs/resize_grab.rs`).
//!
//! `wl_shm` (*shared memory*) permet aux clients de fournir leurs images
//! dans une mémoire partagée avec le compositeur ; Smithay s'en charge.
//!
//! Ce fichier suit le modèle de délégation de Smithay décrit dans
//! `handlers/mod.rs` : trait `*Handler` + macro `delegate_*!`.
//!
//! # Notions Rust rencontrées ici
//!
//! - Durée de vie `'a` dans `client_compositor_state<'a>` : la référence
//!   renvoyée est valable aussi longtemps que le `client` reçu, pas plus.
//! - `if let Some(x) = …` et `while let` : exécuter un bloc seulement si
//!   une valeur optionnelle est présente (motif).
//! - Génériques explicites `on_commit_buffer_handler::<Self>` : on précise
//!   le type pour lequel la fonction générique est appelée.

use crate::{grabs::resize_grab, shell::toplevel_surface, state::ClientState, Waystep};
use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler,
            CompositorState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use super::xdg_shell;

/// Réactions de Waystep aux surfaces et à leurs commits.
impl CompositorHandler for Waystep {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    /// Données de compositeur propres à un client. Chaque client porte des
    /// données attachées à sa connexion : celles des clients XWayland sont
    /// d'un autre type (`XWaylandClientData`) que celles des clients
    /// Wayland ordinaires (`ClientState`), d'où les deux essais.
    ///
    /// Le `unwrap()` final suppose que tout client non XWayland a été
    /// enregistré avec un `ClientState` (c'est le cas dans `state.rs` et
    /// pour les clients isolés de `protocols.rs`) ; sinon le programme
    /// s'arrêterait (*panic*).
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    /// Un client a validé l'état de l'une de ses surfaces. Appelé par
    /// Smithay pour chaque `wl_surface.commit`, quel que soit le rôle de la
    /// surface.
    fn commit(&mut self, surface: &WlSurface) {
        // Étape 1 : prendre en compte le nouveau tampon d'image (Smithay le
        // garde pour le rendu).
        on_commit_buffer_handler::<Self>(surface);
        // Étape 2 : fenêtres. Une sous-surface synchronisée n'applique son
        // état qu'avec le commit de son parent ; on attend donc celui-ci.
        if !is_sync_subsurface(surface) {
            // Remonter jusqu'à la surface racine (celle de la fenêtre) : une
            // fenêtre peut être faite de plusieurs sous-surfaces empilées.
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            // Y compris les fenêtres miniaturisées ou sur un autre bureau, absentes de l'espace.
            // `or_else` n'évalue la recherche suivante que si la précédente
            // n'a rien donné ; `cloned()` copie le `Window` trouvé (un
            // pointeur partagé, la copie est peu coûteuse) pour ne pas
            // garder d'emprunt sur `self`.
            if let Some(window) = self.window_for(&root).or_else(|| {
                self.miniaturized
                    .iter()
                    .map(|m| &m.window)
                    .find(|w| toplevel_surface(w).as_ref() == Some(&root))
                    .cloned()
                    .or_else(|| self.hidden_window_for(&root).map(|(_, w)| w))
            }) {
                window.on_commit();
            }

            // Premier commit avec contenu d'une nouvelle fenêtre : lui donner le focus.
            // `pending_focus` est rempli par `new_toplevel` (xdg_shell.rs) ;
            // tant que la fenêtre n'a pas de taille, sa place définitive ne
            // peut pas être choisie, on attend donc un commit suivant.
            if let Some(idx) = self.pending_focus.iter().position(|s| *s == root) {
                let window = self.window_for(&root).filter(|w| w.geometry().size.w > 0);
                if let Some(window) = window {
                    self.pending_focus.swap_remove(idx);
                    self.place_new_window(&window);
                    self.focus_window(Some(&window), smithay::utils::SERIAL_COUNTER.next_serial());
                    self.refresh_pointer_focus();
                }
            }
        };

        // Étape 3 : les autres rôles possibles. Chaque fonction vérifie
        // elle-même si la surface la concerne et ne fait rien sinon.
        self.layer_commit(surface);
        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        resize_grab::handle_commit(&mut self.space, surface);
    }
}

/// Tampons d'image : rien à faire quand un client en détruit un.
impl BufferHandler for Waystep {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

/// Accès à l'état `wl_shm` (formats de pixels annoncés, pools de mémoire).
impl ShmHandler for Waystep {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

// Génère les `Dispatch` de `wl_compositor`, `wl_surface`, `wl_subsurface`,
// `wl_region`, `wl_shm`… (voir `handlers/mod.rs`).
delegate_compositor!(Waystep);
delegate_shm!(Waystep);
