// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-sysmon` : moniteur système.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `SysMon` (module `sysmon`) sur la vraie
//! racine. Ni argument ni langue.

use waystep_dockapps::{launch, sources::Sys, sysmon::SysMon};

fn main() {
    launch(
        "waystep-sysmon",
        "temps de fonctionnement, mémoire, swap, interruptions et charge moyenne.",
        "waystep-sysmon",
        |_, _| SysMon::new(Sys::default()),
    );
}
