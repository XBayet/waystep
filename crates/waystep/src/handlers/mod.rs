//! Gestionnaires de protocoles Wayland : ce que Waystep répond aux requêtes
//! des clients.
//!
//! # Place dans l'ensemble
//!
//! Un *client* Wayland (une application) dialogue avec le *compositeur*
//! (Waystep) par des *protocoles* : des ensembles d'objets et de messages
//! décrits en XML (`wl_surface`, `xdg_toplevel`, `zwlr_layer_surface_v1`…).
//! La bibliothèque Smithay décode ces messages et tient l'état de chaque
//! protocole ; ce dossier contient la partie propre à Waystep, c'est-à-dire
//! les décisions : où placer une fenêtre, à qui donner le clavier, quand
//! confirmer un verrouillage, etc.
//!
//! Répartition des fichiers :
//!
//! - ce fichier : le *seat* (clavier et pointeur), le presse-papiers et
//!   le glisser-déposer entre clients (`wl_data_device`), les sorties
//!   (`wl_output`, `xdg_output`) ;
//! - `compositor` : `wl_compositor` (surfaces, *commit*) et `wl_shm`
//!   (tampons d'image en mémoire partagée) ;
//! - `xdg_shell` : fenêtres d'application (`xdg_toplevel`) et menus
//!   (`xdg_popup`) ;
//! - `layer_shell` : barres, fonds d'écran, notifications (`wlr-layer-shell`) ;
//! - `session` : verrouillage, inactivité, inhibition de la veille ;
//! - `protocols` : décorations côté serveur, scale fractionnaire,
//!   viewporter, contexte de sécurité.
//!
//! # Le modèle « délégation » de Smithay
//!
//! Tout l'état du compositeur vit dans une seule structure, [`Waystep`]
//! (définie dans `state.rs`). Smithay ne connaît pas ce type ; pour qu'il
//! puisse l'appeler, chaque protocole repose sur trois pièces :
//!
//! 1. Un **état de protocole** fourni par Smithay (`SeatState`,
//!    `CompositorState`, `XdgShellState`…), rangé dans un champ de
//!    `Waystep`. Il garde la liste des objets créés par les clients.
//! 2. Un **trait `*Handler`** (`SeatHandler`, `CompositorHandler`,
//!    `XdgShellHandler`…). Un trait est une liste de fonctions qu'un type
//!    s'engage à fournir, comme une interface en Java ou en C#. On écrit
//!    `impl XdgShellHandler for Waystep { … }` : c'est là que Waystep
//!    décide quoi faire (« une nouvelle fenêtre arrive », « le client
//!    demande à être maximisé »…). Le trait exige presque toujours un
//!    accesseur vers l'état de protocole (`fn xdg_shell_state(&mut self)`),
//!    pour que Smithay retrouve ses données dans `Waystep`. Les fonctions
//!    du trait qui ont un comportement par défaut peuvent être omises :
//!    `impl OutputHandler for Waystep {}` accepte tout le comportement
//!    standard.
//! 3. Une **macro `delegate_*!`** (`delegate_seat!(Waystep)`…). Côté
//!    `wayland-server`, chaque type d'objet Wayland exige des
//!    implémentations des traits `Dispatch` (« une requête arrive sur cet
//!    objet ») et `GlobalDispatch` (« un client se lie à ce global »). Les
//!    écrire à la main serait long et répétitif ; la macro les génère pour
//!    `Waystep` en renvoyant chaque message vers le code de Smithay, qui à
//!    son tour appelle notre `*Handler`. D'où le nom : `Waystep` *délègue*
//!    le décodage à Smithay et ne garde que les décisions.
//!
//! Une macro Rust (nom suivi de `!`) produit du code à la compilation ; ici,
//! elle évite des centaines de lignes identiques d'un protocole à l'autre.
//! Le protocole maison `waystep-dockapp-v1` n'a pas de macro Smithay : ses
//! `Dispatch` sont écrits à la main dans `dockapp.rs`, ce qui montre ce que
//! les macros cachent.
//!
//! # Notions Rust rencontrées ici
//!
//! - `mod x;` déclare un sous-module (fichier `x.rs`) privé ; `pub mod`
//!   le rend visible du reste du crate ; `pub use session::Lock` réexporte
//!   un type pour qu'on écrive `handlers::Lock`.
//! - `use crate::…` : chemin depuis la racine du crate (le programme).
//! - Types associés (`type KeyboardFocus = …;`) : un trait peut laisser
//!   l'implémenteur choisir certains types ; ici, ce qui peut recevoir le
//!   focus clavier ou pointeur.

mod compositor;
pub mod layer_shell;
mod session;
pub use session::Lock;
mod protocols;
mod xdg_shell;

use crate::Waystep;

//
// Wl Seat
//
// Un *seat* (« poste ») regroupe les périphériques d'un utilisateur : un
// clavier, un pointeur, un écran tactile. Les clients reçoivent les
// événements d'entrée par lui. Smithay gère l'envoi des événements ; Waystep
// choisit les types de focus et réagit aux changements.
//

use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::data_device::{
    set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
    ServerDndGrabHandler,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::{delegate_data_device, delegate_output, delegate_seat};

/// Réactions de Waystep aux événements du seat.
///
/// Les trois types associés disent ce qui peut avoir le focus : pour le
/// clavier et le pointeur, une [`crate::focus::FocusTarget`] (surface
/// Wayland ordinaire ou fenêtre X11 via XWayland) ; pour le tactile, une
/// simple `WlSurface`.
impl SeatHandler for Waystep {
    type KeyboardFocus = crate::focus::FocusTarget;
    type PointerFocus = crate::focus::FocusTarget;
    type TouchFocus = WlSurface;

    /// Accès à l'état du seat tenu par Smithay. `&mut` est un *emprunt
    /// mutable* : Smithay peut modifier ce champ, mais seulement pendant
    /// l'appel, et personne d'autre n'y touche en même temps (garantie
    /// vérifiée par le compilateur).
    fn seat_state(&mut self) -> &mut SeatState<Waystep> {
        &mut self.seat_state
    }

    /// Un client demande une image de curseur (ou de le cacher) : on la
    /// retient, le rendu la dessinera à la position du pointeur.
    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        self.cursor_status = image;
    }

    /// Le focus clavier change : le presse-papiers suit. Seul le client qui
    /// a le focus peut lire la sélection courante, comme l'exige
    /// `wl_data_device`.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&crate::focus::FocusTarget>) {
        let dh = &self.display_handle;
        // Chaîne d'`Option` : `and_then` n'appelle la fermeture (`|f| …`)
        // que si la valeur précédente existe, et propage `None` sinon. On
        // passe ainsi de la cible de focus à sa surface, puis au client
        // propriétaire, sans tester chaque étape à la main.
        let client = focused
            .and_then(|f| f.surface())
            .and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

// Génère les `Dispatch`/`GlobalDispatch` de `wl_seat`, `wl_keyboard`,
// `wl_pointer`, `wl_touch` pour `Waystep` (voir l'en-tête du fichier).
delegate_seat!(Waystep);

//
// Wl Data Device
//
// Copier-coller et glisser-déposer entre applications. Smithay fait tout le
// travail ; les traits ci-dessous n'ajoutent rien au comportement par défaut.
//

/// Sélection (presse-papiers) : aucune donnée propre à Waystep n'est
/// attachée aux sélections, d'où le type `()` (« unité », l'équivalent de
/// `void`).
impl SelectionHandler for Waystep {
    type SelectionUserData = ();
}

/// Accès à l'état `wl_data_device` tenu par Smithay.
impl DataDeviceHandler for Waystep {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

// Glisser-déposer lancé par un client ou par le compositeur : comportement
// par défaut de Smithay (corps vides).
impl ClientDndGrabHandler for Waystep {}
impl ServerDndGrabHandler for Waystep {}

delegate_data_device!(Waystep);

//
// Wl Output & Xdg Output
//
// Une *sortie* (output) est un écran. Les clients découvrent sa taille, sa
// position et son échelle par `wl_output` et `xdg_output` ; Smithay publie
// ces informations à partir des objets `Output` créés par les backends.
//

impl OutputHandler for Waystep {}
delegate_output!(Waystep);
