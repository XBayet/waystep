// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mixer` : volume audio.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Mixer` (module `mixer`). Ni argument ni
//! langue.

use waystep_dockapps::{launch, mixer::Mixer};

fn main() {
    launch(
        "waystep-mixer",
        "volume du système ; clic gauche pour couper, clic droit/milieu pour régler.",
        "waystep-mixer",
        |_, _| Mixer::new(),
    );
}
