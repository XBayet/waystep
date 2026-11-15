// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cpufreq` : fréquence du processeur.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `CpuFreq` (module `cpufreq`) qui lit
//! `/sys` sur la vraie racine. Ni argument ni langue.

use waystep_dockapps::{cpufreq::CpuFreq, launch, sources::Sys};

fn main() {
    launch(
        "waystep-cpufreq",
        "fréquence actuelle du processeur, plage minimale et maximale.",
        "waystep-cpufreq",
        |_, _| CpuFreq::new(Sys::default()),
    );
}
