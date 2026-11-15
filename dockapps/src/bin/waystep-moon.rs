// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-moon` : phase de la Lune.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `MoonApp` (module `moon`). Ni argument ni
//! langue.

use waystep_dockapps::{launch, moon::MoonApp};

fn main() {
    launch(
        "waystep-moon",
        "phase de la Lune ; un clic bascule entre éclairement et âge de la lunaison.",
        "waystep-moon",
        |_, _| MoonApp::new(),
    );
}
