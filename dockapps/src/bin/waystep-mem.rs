// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mem` : mémoire et swap utilisés.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Memory` (module `monitors`) sur la vraie racine.
//! Ni argument ni langue.

use waystep_dockapps::{launch, monitors::Memory, sources::Sys};

fn main() {
    launch(
        "waystep-mem",
        "mémoire et swap utilisés.",
        "waystep-mem",
        |_, _| Memory::new(Sys::default()),
    );
}
