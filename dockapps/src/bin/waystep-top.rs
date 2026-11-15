// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-top` : processus les plus gourmands.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Top` (module `top`) sur la vraie racine. Ni
//! argument ni langue.

use waystep_dockapps::{launch, sources::Sys, top::Top};

fn main() {
    launch(
        "waystep-top",
        "les trois processus qui consomment le plus ; un clic bascule CPU/mémoire.",
        "waystep-top",
        |_, _| Top::new(Sys::default()),
    );
}
