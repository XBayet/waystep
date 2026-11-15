// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-battery` : niveau et état de la batterie.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `BatteryApp` (module `monitors`) qui lit
//! `/sys/class/power_supply` sur la vraie racine (`Sys::default()`). Aucun
//! argument ; la langue sert aux libellés d'état (« en charge »…).

use waystep_dockapps::{launch, monitors::BatteryApp, sources::Sys};

fn main() {
    launch(
        "waystep-battery",
        "niveau et état de la batterie.",
        "waystep-battery",
        |_, lang| BatteryApp::new(Sys::default(), lang),
    );
}
