// SPDX-License-Identifier: MIT
//! Liaisons Rust des protocoles Wayland propres à Waystep.
//!
//! - `waystep-dockapp-v1` : dock-apps natives HiDPI
//!   (voir `protocols/waystep-dockapp-v1.xml`).
//!
//! Activez la fonctionnalité `server` (compositeur) ou `client` (dock-apps).

#![allow(
    non_upper_case_globals,
    non_camel_case_types,
    clippy::all,
    missing_docs
)]

/// Côté compositeur.
#[cfg(feature = "server")]
pub mod server {
    pub mod dockapp {
        use wayland_server;
        use wayland_server::protocol::*;

        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocols/waystep-dockapp-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocols/waystep-dockapp-v1.xml");
    }
}

/// Côté client.
#[cfg(feature = "client")]
pub mod client {
    pub mod dockapp {
        use wayland_client;
        use wayland_client::protocol::*;

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocols/waystep-dockapp-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocols/waystep-dockapp-v1.xml");
    }
}
