// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-temp` : température du processeur.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Temperature` (module `monitors`) sur la vraie
//! racine ; la langue sert au libellé « pas de sonde ».

use waystep_dockapps::{launch, monitors::Temperature, sources::Sys};

fn main() {
    launch(
        "waystep-temp",
        "température du processeur.",
        "waystep-temp",
        |_, lang| Temperature::new(Sys::default(), lang),
    );
}
