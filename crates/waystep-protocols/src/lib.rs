// SPDX-License-Identifier: MIT
//! Rust bindings for Waystep's own Wayland protocols.
//!
//! - `waystep-dockapp-v1`: native HiDPI dock-apps
//!   (see `protocols/waystep-dockapp-v1.xml`).
//!
//! Enable the `server` feature (compositor) or `client` feature (dock-apps).
//!
//! # Role in the whole
//!
//! Wayland is a protocol between **clients** (the applications) and a
//! **compositor** (here Waystep), which displays the windows and dispatches
//! input. The protocol is split into **interfaces** (object types) described
//! in XML; each interface has **requests** (messages from the client to the
//! compositor) and **events** (messages in the other direction). The
//! standard protocols are provided by the `wayland-*` crates; the dock-app
//! one is specific to Waystep: it lets a client ask for one of its surfaces
//! (a rectangular area of pixels) to be placed as a tile in the dock.
//!
//! This crate contains no hand-written code: the `wayland_scanner` macros
//! read the XML file **at compile time** and generate the matching Rust
//! types (one struct per interface, one `enum` for the requests and one for
//! the events). The compositor enables the `server` feature, the dock-app
//! crate the `client` feature; each one thus only compiles its own half.
//!
//! # Rust notions met here
//!
//! - **Cargo features and conditional compilation**:
//!   `#[cfg(feature = "server")]` only includes the following item if the
//!   `server` feature is enabled in the `Cargo.toml` of the crate's user.
//!   The excluded code is not even compiled.
//! - **Procedural macros**: `generate_server_code!(...)` is a macro that
//!   runs during compilation and produces Rust code; the result is inserted
//!   at the call site, as if it had been written there.
//! - **Inline modules**: `pub mod name { ... }` declares a module in the
//!   file itself, instead of a separate file. Here it serves as a namespace
//!   (`waystep_protocols::server::dockapp::...`).
//! - **Inner attributes** (`#![...]`, with `!`): they apply to the item that
//!   contains them, here the whole crate, and not to the following item.

// The generated code follows the XML names (`waystep_dockapp_v1`, lowercase
// constants) and not Rust's naming conventions; the matching warnings,
// Clippy's lints and the documentation requirement are therefore disabled,
// as they do not concern code we do not write.
#![allow(
    non_upper_case_globals,
    non_camel_case_types,
    clippy::all,
    missing_docs
)]

/// Compositor side.
///
/// Both halves follow the same pattern, imposed by `wayland_scanner`: an
/// `__interfaces` submodule holding the low-level descriptions of the
/// interfaces (names, versions, message signatures), then the high-level
/// code built on top of it. The `use` statements placed before the macros
/// make visible the names the generated code assumes to be available: the
/// `wayland_server` crate and the core protocols (`wl_surface`, for example,
/// which the `get_dockapp` request receives as an argument).
#[cfg(feature = "server")]
pub mod server {
    /// `waystep-dockapp-v1` protocol, compositor side: the compositor
    /// receives the dock-apps' requests and sends them `configure` and
    /// `closed`.
    pub mod dockapp {
        use wayland_server;
        use wayland_server::protocol::*;

        /// Low-level descriptions of the interfaces, generated from the XML.
        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocols/waystep-dockapp-v1.xml");
        }
        use self::__interfaces::*;

        // High-level types for the compositor side (the XML path is
        // relative to the crate directory).
        wayland_scanner::generate_server_code!("../../protocols/waystep-dockapp-v1.xml");
    }
}

/// Client side.
///
/// Same construction as the `server` module, with `wayland_client`: used by
/// the dock-apps, which send the requests and receive the events.
#[cfg(feature = "client")]
pub mod client {
    /// `waystep-dockapp-v1` protocol, client side.
    pub mod dockapp {
        use wayland_client;
        use wayland_client::protocol::*;

        /// Low-level descriptions of the interfaces, generated from the XML.
        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocols/waystep-dockapp-v1.xml");
        }
        use self::__interfaces::*;

        // High-level types for the client side.
        wayland_scanner::generate_client_code!("../../protocols/waystep-dockapp-v1.xml");
    }
}
