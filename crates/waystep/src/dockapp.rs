// SPDX-License-Identifier: GPL-3.0-or-later
//! Côté compositeur du protocole `waystep-dockapp-v1` : chaque dock-app
//! connectée occupe une tuile du dock, sous les lanceurs.
//!
//! # Place dans l'ensemble
//!
//! Une dock-app est un petit programme (horloge, moniteur de charge…) qui
//! dessine en continu le contenu d'une tuile carrée. Elle est un client
//! Wayland comme un autre, mais au lieu de créer une fenêtre, elle donne à
//! sa surface le rôle `waystep_dockapp_v1` par le protocole maison décrit
//! dans le crate `waystep-protocols`. Le compositeur lui envoie la taille de
//! tuile et range la dock-app dans `Waystep::dockapps` ; le rendu
//! (`render.rs`) et la géométrie du dock (`shell.rs`, `layout.rs`) lisent
//! cette liste.
//!
//! Les dock-apps X11 de Window Maker (via XWayland) aboutissent dans la même
//! liste, sous la forme [`DockAppSource::X11`] ; elles sont détectées dans
//! `xwayland.rs`.
//!
//! # Un protocole sans macro de délégation
//!
//! Pour les protocoles standard, Smithay fournit un trait `*Handler` et une
//! macro `delegate_*!` qui écrit le code de réception des messages (voir
//! `handlers/mod.rs`). Pour un protocole maison, ce code est écrit à la
//! main, avec les deux traits de `wayland-server` :
//!
//! - `GlobalDispatch` : un *global* est un objet annoncé à tous les clients
//!   à leur connexion (ici le gestionnaire `waystep_dockapp_manager_v1`) ;
//!   `bind` est appelé quand un client décide de l'utiliser ;
//! - `Dispatch` : `request` est appelé pour chaque requête reçue sur un
//!   objet du type donné, `destroyed` quand l'objet disparaît (destruction
//!   explicite ou déconnexion du client).
//!
//! Le second paramètre de type (`()` ici) est la donnée attachée à chaque
//! objet ; ce protocole n'en a pas besoin.
//!
//! # Notions Rust rencontrées ici
//!
//! - `enum` à variantes avec champs nommés (`Native { resource, surface }`)
//!   et `match` qui les extrait ; `..` ignore les champs non cités.
//! - `#[allow(clippy::large_enum_variant)]` : attribut qui fait taire un
//!   avertissement de l'outil d'analyse Clippy, ici sur la différence de
//!   taille entre les variantes.
//! - `create_global::<Waystep, WaystepDockappManagerV1, ()>` : appel d'une
//!   fonction générique en précisant ses types (syntaxe « turbofish » `::<>`).
//! - `matches!(valeur, motif if condition)` : macro qui renvoie vrai si la
//!   valeur correspond au motif.

use smithay::{
    reexports::wayland_server::{
        backend::ClientId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch,
        DisplayHandle, GlobalDispatch, New, Resource,
    },
    utils::SERIAL_COUNTER,
    wayland::compositor,
};
use waystep_protocols::server::dockapp::{
    waystep_dockapp_manager_v1::{self, WaystepDockappManagerV1},
    waystep_dockapp_v1::{self, WaystepDockappV1},
};

use crate::Waystep;

/// Rôle de surface attribué par `get_dockapp`.
///
/// Une surface Wayland n'a qu'un rôle dans sa vie : une surface déjà
/// fenêtre ou menu ne peut pas devenir dock-app.
pub const ROLE: &str = "waystep_dockapp_v1";

/// Dock-app connectée : native (protocole Waystep) ou d'origine X11
/// (fenêtre-icône d'une dock-app Window Maker, via XWayland).
pub struct DockApp {
    pub source: DockAppSource,
    pub app_id: String,
    /// Rang dans le dock : celui de la ligne `dockapp` de la configuration pour
    /// une dock-app lancée par Waystep, après toutes les autres sinon.
    pub slot: usize,
}

/// Origine d'une dock-app et objets qui la représentent.
#[allow(clippy::large_enum_variant)]
pub enum DockAppSource {
    /// Dock-app Wayland : l'objet du protocole et la surface à afficher.
    Native {
        resource: WaystepDockappV1,
        surface: WlSurface,
    },
    X11 {
        /// Fenêtre principale (« withdrawn », jamais affichée).
        main: smithay::xwayland::X11Surface,
        /// Fenêtre-icône affichée dans la tuile.
        icon: smithay::xwayland::X11Surface,
    },
}

impl DockApp {
    /// Surface à afficher (absente tant qu'XWayland ne l'a pas associée).
    pub fn surface(&self) -> Option<WlSurface> {
        match &self.source {
            DockAppSource::Native { surface, .. } => Some(surface.clone()),
            DockAppSource::X11 { icon, .. } => icon.wl_surface(),
        }
    }

    /// La dock-app existe-t-elle encore ? Une dock-app X11 est morte dès
    /// que l'une de ses deux fenêtres l'est.
    pub fn alive(&self) -> bool {
        // `use` à l'intérieur d'une fonction : le trait `IsAlive` (qui
        // fournit `.alive()`) n'est importé que là où il sert.
        use smithay::utils::IsAlive;
        match &self.source {
            DockAppSource::Native { surface, .. } => surface.alive(),
            DockAppSource::X11 { icon, main } => icon.alive() && main.alive(),
        }
    }
}

/// Annonce le global `waystep_dockapp_manager_v1` (version 1) aux clients.
/// Appelé une fois au démarrage du compositeur.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, WaystepDockappManagerV1, ()>(1, ());
}

/// Liaison d'un client au gestionnaire de dock-apps.
impl GlobalDispatch<WaystepDockappManagerV1, ()> for Waystep {
    /// Invisible aux applications isolées (voir [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    /// Le client crée son objet gestionnaire : rien à préparer, on
    /// l'initialise sans donnée.
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<WaystepDockappManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

/// Requêtes sur le gestionnaire : `get_dockapp` crée une dock-app.
impl Dispatch<WaystepDockappManagerV1, ()> for Waystep {
    fn request(
        state: &mut Self,
        client: &Client,
        manager: &WaystepDockappManagerV1,
        request: waystep_dockapp_manager_v1::Request,
        _data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            waystep_dockapp_manager_v1::Request::GetDockapp {
                id,
                surface,
                app_id,
            } => {
                // L'objet doit toujours être initialisé, même en cas d'erreur :
                // wayland-server panique sinon, et un client fautif ferait
                // tomber le compositeur.
                let resource = data_init.init(id, ());
                // Étape 1 : réserver le rôle de la surface. Si elle en a déjà
                // un, c'est une erreur de protocole : le client sera
                // déconnecté.
                if compositor::give_role(&surface, ROLE).is_err() {
                    manager.post_error(
                        waystep_dockapp_manager_v1::Error::Role,
                        "la surface a déjà un rôle",
                    );
                    return;
                }
                // Étape 2 : donner au client la taille de tuile (carrée) et
                // lui indiquer sur quelle sortie il s'affiche, pour qu'il
                // choisisse son échelle.
                let size = state.theme.tile_size.round() as u32;
                resource.configure(SERIAL_COUNTER.next_serial().into(), size, size);
                if let Some(output) = state.space.outputs().next() {
                    output.enter(&surface);
                }
                // Étape 3 : trouver son rang et l'ajouter à la liste triée.
                // Les dock-apps démarrent en parallèle : on les range d'après
                // la configuration, pas d'après leur ordre de connexion.
                // `dockapp_slots` associe le PID de chaque dock-app lancée
                // par Waystep à son rang ; les autres vont à la fin
                // (`usize::MAX`).
                let slot = client
                    .get_credentials(dh)
                    .ok()
                    .and_then(|c| state.dockapp_slots.get(&(c.pid as u32)).copied())
                    .unwrap_or(usize::MAX);
                tracing::info!(%app_id, slot, "dock-app connectée");
                state.dockapps.push(DockApp {
                    source: DockAppSource::Native { resource, surface },
                    app_id,
                    slot,
                });
                state.dockapps.sort_by_key(|d| d.slot);
            }
            waystep_dockapp_manager_v1::Request::Destroy => {}
            // Les énumérations générées pour les protocoles sont marquées
            // « non exhaustives » : `_` couvre d'éventuelles requêtes futures.
            _ => {}
        }
    }
}

/// Requêtes et destruction d'une dock-app.
impl Dispatch<WaystepDockappV1, ()> for Waystep {
    /// Aucune requête n'appelle de réaction : l'accusé de réception d'un
    /// configure n'a pas d'effet ici, et la destruction est traitée dans
    /// `destroyed`.
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &WaystepDockappV1,
        request: waystep_dockapp_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            waystep_dockapp_v1::Request::AckConfigure { .. } => {}
            waystep_dockapp_v1::Request::Destroy => {}
            _ => {}
        }
    }

    /// L'objet dock-app disparaît (requête `destroy` ou client fermé) : sa
    /// tuile est retirée. Les dock-apps X11 ne passent pas par ici.
    fn destroyed(state: &mut Self, _client: ClientId, resource: &WaystepDockappV1, _data: &()) {
        state.dockapps.retain(|d| {
            let keep = !matches!(&d.source, DockAppSource::Native { resource: r, .. } if r.id() == resource.id());
            if !keep {
                tracing::info!(app_id = %d.app_id, "dock-app retirée");
            }
            keep
        });
    }
}
