// SPDX-License-Identifier: GPL-3.0-or-later
//! Protocoles annexes : décorations côté serveur, scale fractionnaire, viewporter.
//!
//! # Place dans l'ensemble
//!
//! Ces protocoles complètent `xdg_shell` et `wl_compositor` sans demander
//! de décision importante à Waystep ; ils suivent le modèle de délégation
//! décrit dans `handlers/mod.rs` (trait `*Handler` + macro `delegate_*!`).
//!
//! - `xdg-decoration` : le client et le compositeur conviennent de qui
//!   dessine la barre de titre et les bords. Waystep impose toujours ses
//!   propres cadres (barre de titre et barre de redimensionnement, dessinées
//!   par `render.rs`).
//! - `fractional-scale` : indique aux clients une échelle non entière
//!   (1,25 ; 1,5…) pour qu'ils dessinent net sur les écrans HiDPI.
//! - `viewporter` : permet à un client de recadrer ou d'étirer son image
//!   (utilisé avec le précédent).
//! - `wp-security-context-v1` : un bac à sable (Flatpak) ouvre un socket
//!   dédié pour ses applications, qui sont alors marquées comme isolées.
//!
//! # Notions Rust rencontrées ici
//!
//! - Fermetures (`|state| { … }`) passées en argument : Smithay les appelle
//!   avec l'état à modifier, ce qui garantit que la modification se fait
//!   sous son contrôle (verrou, envoi au bon moment).
//! - `move` devant une fermeture : elle prend possession des variables
//!   qu'elle utilise (`context`), nécessaire car elle sera appelée plus tard,
//!   après la fin de la fonction qui l'a créée.
//! - `..Default::default()` : remplir les champs non cités d'une structure
//!   avec leurs valeurs par défaut.
//! - `Arc` : pointeur partagé à compteur de références, utilisable entre
//!   fils d'exécution ; `wayland-server` l'exige pour les données de client.

use smithay::{
    delegate_fractional_scale, delegate_viewporter, delegate_xdg_decoration,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    wayland::{
        fractional_scale::FractionalScaleHandler,
        shell::xdg::{decoration::XdgDecorationHandler, ToplevelSurface},
    },
};

use crate::Waystep;

/// Waystep dessine les cadres façon Window Maker : on impose toujours le mode
/// « côté serveur » aux clients qui gèrent le protocole.
///
/// La valeur est d'abord posée dans l'état *en attente* de la fenêtre ; elle
/// n'est envoyée tout de suite (`configure`) que si le premier configure a
/// déjà eu lieu. Sinon, elle partira avec ce premier configure, envoyé au
/// premier commit (voir `xdg_shell::handle_commit`) : le protocole interdit
/// d'en envoyer un plus tôt.
fn force_server_side(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| {
        state.decoration_mode = Some(Mode::ServerSide);
    });
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

/// Toutes les demandes du client (nouvel objet décoration, mode demandé,
/// retour au choix du compositeur) reçoivent la même réponse : côté serveur.
impl XdgDecorationHandler for Waystep {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        force_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: Mode) {
        force_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        force_server_side(&toplevel);
    }
}
delegate_xdg_decoration!(Waystep);

// Échelle fractionnaire : comportement par défaut de Smithay, qui annonce
// aux surfaces l'échelle préférée de la sortie où elles se trouvent.
impl FractionalScaleHandler for Waystep {}
delegate_fractional_scale!(Waystep);

// Viewporter : aucun trait à implémenter, la macro suffit.
delegate_viewporter!(Waystep);

// --- wp-security-context-v1 -------------------------------------------------

/// Contexte de sécurité : accueil des applications isolées.
impl smithay::wayland::security_context::SecurityContextHandler for Waystep {
    /// Un bac à sable (Flatpak…) ouvre un socket pour ses applications : leurs
    /// clients portent le contexte et ne voient pas les protocoles sensibles.
    ///
    /// Le socket (`source`) est ajouté à la boucle d'événements *calloop* :
    /// la boucle centrale du compositeur, qui surveille sockets, minuteries et
    /// périphériques, et appelle la fermeture associée quand l'un d'eux est
    /// prêt. Ici, chaque nouvelle connexion devient un client Wayland dont
    /// les données (`ClientState`) portent le contexte ; `state::trusted`
    /// s'en sert ensuite pour cacher les globals sensibles.
    fn context_created(
        &mut self,
        source: smithay::wayland::security_context::SecurityContextListenerSource,
        context: smithay::wayland::security_context::SecurityContext,
    ) {
        let inserted = self
            .loop_handle
            .insert_source(source, move |stream, _, state| {
                let data = crate::state::ClientState {
                    security_context: Some(context.clone()),
                    ..Default::default()
                };
                // `if let Err(err) = …` : ne traiter que le cas d'échec d'un
                // `Result` (succès `Ok` ou erreur `Err`), ici en le journalisant.
                if let Err(err) = state
                    .display_handle
                    .insert_client(stream, std::sync::Arc::new(data))
                {
                    tracing::warn!(%err, "client isolé refusé");
                }
            });
        if let Err(err) = inserted {
            tracing::warn!(%err, "contexte de sécurité");
        }
    }
}
smithay::delegate_security_context!(Waystep);
