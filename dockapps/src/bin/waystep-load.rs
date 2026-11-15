// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-load` : charge moyenne sur 1, 5 et 15 minutes.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Load` (module `monitors`) sur la vraie racine.
//! Ni argument ni langue.

use waystep_dockapps::{launch, monitors::Load, sources::Sys};

fn main() {
    launch(
        "waystep-load",
        "charge moyenne sur 1, 5 et 15 minutes.",
        "waystep-load",
        |_, _| Load::new(Sys::default()),
    );
}
