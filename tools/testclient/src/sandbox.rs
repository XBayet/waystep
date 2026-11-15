// SPDX-License-Identifier: GPL-3.0-or-later
//! `globals` : liste les globales visibles ; `sandbox` : relance `globals`
//! derrière un contexte `wp-security-context-v1`, comme un bac à sable
//! (Flatpak), pour vérifier ce qu'une application isolée voit.
//!
//! ## Rôle dans les tests
//!
//! La section « Applications isolées » de `scripts/features.sh` compare les
//! deux listes : un client ordinaire doit voir les protocoles sensibles
//! (verrouillage, capture d'écran, layer-shell, gestion des fenêtres…), un
//! client isolé ne doit en voir aucun. Waystep filtre en effet les globales
//! annoncées selon le contexte de sécurité de la connexion.
//!
//! ## Le protocole wp-security-context-v1
//!
//! Un gestionnaire de bac à sable (Flatpak) ouvre lui-même un **socket
//! d'écoute** et le confie au compositeur avec des métadonnées (moteur de bac
//! à sable, identifiant d'application). Toute connexion arrivant par ce
//! socket est marquée « isolée ». Un second descripteur (`close_fd`) sert de
//! signal de fin : quand le gestionnaire le ferme, le compositeur cesse
//! d'écouter.
//!
//! ## wayland-client sans SCTK
//!
//! Contrairement à `main.rs`, ce module utilise `wayland-client` seul : il
//! faut donc implémenter soi-même le trait `Dispatch<Interface, DonnéesUtilisateur>`
//! pour chaque type d'objet dont on peut recevoir des événements. Ici aucun
//! événement n'est utile, d'où des corps vides ; ces implémentations sont
//! néanmoins exigées à la compilation, car `wayland-client` doit savoir où
//! livrer tout événement.

// `AsFd` : trait qui donne accès au descripteur de fichier d'un socket,
// pour le transmettre au compositeur dans une requête.
use std::os::fd::AsFd;

use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry,
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::security_context::v1::client::{
    wp_security_context_manager_v1::WpSecurityContextManagerV1,
    wp_security_context_v1::WpSecurityContextV1,
};

/// État de l'application : vide, mais `wayland-client` exige un type qui
/// reçoive les événements. Une structure sans champ ne coûte rien.
struct State;

/// Événements du registre. `registry_queue_init` gère lui-même la liste des
/// globales (`GlobalListContents`, les données associées au registre) ; les
/// annonces ultérieures sont ignorées.
///
/// `Dispatch<I, U>` est un trait générique : `I` est l'interface de l'objet
/// Wayland, `U` le type des données utilisateur attachées à cet objet à sa
/// création. On peut donc implémenter `Dispatch` plusieurs fois pour le même
/// `State`, une fois par interface.
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Le gestionnaire de contextes de sécurité n'envoie aucun événement ;
/// l'implémentation est exigée par le type. `<X as Proxy>::Event` désigne le
/// type associé `Event` du trait `Proxy` pour l'interface `X`.
impl Dispatch<WpSecurityContextManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextManagerV1,
        _: <WpSecurityContextManagerV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Idem pour le contexte lui-même, qui n'a pas d'événement non plus.
impl Dispatch<WpSecurityContextV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextV1,
        _: <WpSecurityContextV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Une ligne `global <interface>` par globale annoncée.
///
/// La connexion suit `WAYLAND_DISPLAY` : le socket ordinaire de Waystep pour
/// la sous-commande `globals`, le socket du bac à sable quand c'est
/// `run_sandboxed` qui relance ce programme. `::<State>` (« turbofish »)
/// précise le paramètre générique que le compilateur ne peut pas déduire.
pub fn print_globals() {
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, _queue) = registry_queue_init::<State>(&conn).expect("registre");
    for g in globals.contents().clone_list() {
        println!("global {}", g.interface);
    }
}

/// Crée un contexte de sécurité, relance `globals` à travers lui, et rend le
/// code de sortie de ce client isolé.
///
/// `pub` rend la fonction visible depuis `main.rs` ; sans lui, elle serait
/// privée au module.
pub fn run_sandboxed() {
    // Étape 1 : connexion ordinaire et liaison du gestionnaire de contextes
    // (version 1 exactement). Absent : le compositeur ne gère pas le protocole.
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registre");
    let qh = queue.handle();
    let Ok(manager) = globals.bind::<WpSecurityContextManagerV1, _, _>(&qh, 1..=1, ()) else {
        println!("error no-security-context");
        std::process::exit(3);
    };
    // Étape 2 : socket d'écoute du bac à sable, propre à ce processus (pid
    // dans le nom), dans `XDG_RUNTIME_DIR` comme le socket de Waystep.
    let dir = std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    let path = format!("{dir}/waystep-sandbox-{}.sock", std::process::id());
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("socket du bac à sable");
    // Étape 3 : confier le socket au compositeur avec ses métadonnées, puis
    // `commit` pour activer le contexte. L'aller-retour (`roundtrip`) attend
    // que le compositeur ait traité ces requêtes avant de lancer le client.
    // Fermer `close_write` (à la fin du client isolé) ferme le contexte.
    let (close_read, close_write) =
        std::os::unix::net::UnixStream::pair().expect("paire de sockets");
    let context = manager.create_listener(listener.as_fd(), close_read.as_fd(), &qh, ());
    context.set_sandbox_engine("org.waystep.test".into());
    context.set_app_id("org.waystep.Sandboxed".into());
    context.commit();
    queue.roundtrip(&mut State).expect("aller-retour");
    // Étape 4 : relancer ce même exécutable en `globals`, connecté au socket
    // du bac à sable (un chemin absolu est accepté dans `WAYLAND_DISPLAY`).
    // `status()` attend la fin du processus enfant.
    let exe = std::env::current_exe().expect("exécutable");
    let status = std::process::Command::new(exe)
        .arg("globals")
        .env("WAYLAND_DISPLAY", &path)
        .status()
        .expect("client isolé");
    // Étape 5 : nettoyage. `drop` libère la valeur tout de suite (ici, ferme
    // le descripteur) au lieu d'attendre la fin de la portée ;
    // `process::exit` n'exécuterait pas les destructeurs restants.
    drop(close_write);
    let _ = std::fs::remove_file(&path);
    std::process::exit(status.code().unwrap_or(1));
}
