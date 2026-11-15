// SPDX-License-Identifier: MIT
//! Liaisons Rust des protocoles Wayland propres à Waystep.
//!
//! - `waystep-dockapp-v1` : dock-apps natives HiDPI
//!   (voir `protocols/waystep-dockapp-v1.xml`).
//!
//! Activez la fonctionnalité `server` (compositeur) ou `client` (dock-apps).
//!
//! # Rôle dans l'ensemble
//!
//! Wayland est un protocole entre des **clients** (les applications) et un
//! **compositeur** (ici Waystep), qui affiche les fenêtres et distribue les
//! entrées. Ce protocole est découpé en **interfaces** (des types d'objets)
//! décrites en XML ; chaque interface a des **requêtes** (messages du client
//! vers le compositeur) et des **événements** (messages en sens inverse).
//! Les protocoles standard sont fournis par les crates `wayland-*` ; celui
//! des dock-apps est propre à Waystep : il permet à un client de demander
//! qu'une de ses surfaces (une zone rectangulaire de pixels) soit placée
//! comme tuile dans le dock.
//!
//! Ce crate ne contient aucun code écrit à la main : les macros de
//! `wayland_scanner` lisent le fichier XML **à la compilation** et génèrent
//! les types Rust correspondants (une structure par interface, une `enum`
//! pour les requêtes et une pour les événements). Le compositeur active la
//! fonctionnalité `server`, le crate des dock-apps la fonctionnalité
//! `client` ; chacun ne compile ainsi que sa moitié.
//!
//! # Notions Rust rencontrées ici
//!
//! - **Fonctionnalités Cargo et compilation conditionnelle** :
//!   `#[cfg(feature = "server")]` n'inclut l'élément qui suit que si la
//!   fonctionnalité `server` est activée dans le `Cargo.toml` de l'utilisateur
//!   du crate. Le code exclu n'est même pas compilé.
//! - **Macros procédurales** : `generate_server_code!(...)` est une macro
//!   qui s'exécute pendant la compilation et produit du code Rust ; le
//!   résultat est inséré à l'endroit de l'appel, comme s'il avait été écrit
//!   là.
//! - **Modules en ligne** : `pub mod nom { ... }` déclare un module dans le
//!   fichier même, au lieu d'un fichier séparé. Il sert ici d'espace de noms
//!   (`waystep_protocols::server::dockapp::...`).
//! - **Attributs internes** (`#![...]`, avec `!`) : ils s'appliquent à
//!   l'élément qui les contient, ici le crate entier, et non à l'élément
//!   suivant.

// Le code généré suit les noms du XML (`waystep_dockapp_v1`, constantes en
// minuscules) et non les conventions de nommage de Rust ; on désactive donc
// les avertissements correspondants, ceux de Clippy et l'exigence de
// documentation, qui ne concernent pas du code que l'on n'écrit pas.
#![allow(
    non_upper_case_globals,
    non_camel_case_types,
    clippy::all,
    missing_docs
)]

/// Côté compositeur.
///
/// Les deux moitiés suivent le même schéma, imposé par `wayland_scanner` :
/// un sous-module `__interfaces` qui contient les descriptions bas niveau
/// des interfaces (noms, versions, signatures des messages), puis le code
/// de haut niveau qui s'appuie dessus. Les `use` placés avant les macros
/// rendent visibles les noms que le code généré suppose disponibles : la
/// crate `wayland_server` et les protocoles de base (`wl_surface`, par
/// exemple, que la requête `get_dockapp` reçoit en argument).
#[cfg(feature = "server")]
pub mod server {
    /// Protocole `waystep-dockapp-v1`, côté compositeur : le compositeur
    /// reçoit les requêtes des dock-apps et leur envoie `configure` et
    /// `closed`.
    pub mod dockapp {
        use wayland_server;
        use wayland_server::protocol::*;

        /// Descriptions bas niveau des interfaces, générées depuis le XML.
        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocols/waystep-dockapp-v1.xml");
        }
        use self::__interfaces::*;

        // Types de haut niveau du côté compositeur (le chemin du XML est
        // relatif au dossier du crate).
        wayland_scanner::generate_server_code!("../../protocols/waystep-dockapp-v1.xml");
    }
}

/// Côté client.
///
/// Même construction que le module `server`, avec `wayland_client` : utilisé par
/// les dock-apps, qui envoient les requêtes et reçoivent les événements.
#[cfg(feature = "client")]
pub mod client {
    /// Protocole `waystep-dockapp-v1`, côté client.
    pub mod dockapp {
        use wayland_client;
        use wayland_client::protocol::*;

        /// Descriptions bas niveau des interfaces, générées depuis le XML.
        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocols/waystep-dockapp-v1.xml");
        }
        use self::__interfaces::*;

        // Types de haut niveau du côté client.
        wayland_scanner::generate_client_code!("../../protocols/waystep-dockapp-v1.xml");
    }
}
