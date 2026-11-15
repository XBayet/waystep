// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cpu` : occupation du processeur ; un clic affiche une jauge par cœur.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Cpu` (module `monitors`) sur la vraie racine
//! (`Sys::default()`). Ni argument ni langue : les deux paramètres de la
//! fermeture sont ignorés (`|_, _|`).

use waystep_dockapps::{launch, monitors::Cpu, sources::Sys};

fn main() {
    launch(
        "waystep-cpu",
        "occupation du processeur ; un clic affiche une jauge par cœur.",
        "waystep-cpu",
        |_, _| Cpu::new(Sys::default()),
    );
}
