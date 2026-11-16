// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-battery`: battery level and state.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `BatteryApp` (module `monitors`) that reads
//! `/sys/class/power_supply` on the real root (`Sys::default()`). No
//! arguments; the language is used for the state labels ("en charge"…).

use waystep_dockapps::{launch, monitors::BatteryApp, sources::Sys};

fn main() {
    launch(
        "waystep-battery",
        "niveau et état de la batterie.",
        "waystep-battery",
        |_, lang| BatteryApp::new(Sys::default(), lang),
    );
}
