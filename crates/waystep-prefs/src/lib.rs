// SPDX-License-Identifier: GPL-3.0-or-later
//! Data and actions of the preferences tool, without any graphical interface:
//! keyboard layouts, locales, printers, outputs (screens), reloading
//! Waystep. Used by both the GTK interface and the command line.
//!
//! This file is the root of the *library* of the `waystep-prefs` crate.
//! The crate also contains an executable (`main.rs`): in Rust, one package
//! can provide both a library (`lib.rs`) and a binary (`main.rs`). The
//! binary uses the library like any other crate, under the name
//! `waystep_prefs::…`. Splitting the logic (here, testable without a
//! screen) from the interface (`gui.rs`, `cli.rs`) this way lets us test
//! the data handling without starting GTK.
//!
//! Rust notion: `pub mod name;` declares a module whose code lives in
//! `name.rs` next to this file, and makes it visible from outside (`pub`).
//! Without `pub`, the module could only be used inside this crate.

/// UTF-8 locales installed on the system (`locale -a`).
pub mod locales;
/// Outputs (screens): reading and writing their settings in the KDL configuration.
pub mod outputs;
/// CUPS printers: list, state, default printer.
pub mod printers;
/// Talking to the running Waystep session through its command socket.
pub mod session;
/// Wallpapers installed on the system.
pub mod wallpapers;
/// Keyboard layouts and variants known to XKB.
pub mod xkb;
