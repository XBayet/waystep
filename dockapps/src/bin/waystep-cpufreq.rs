// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cpufreq` : fréquence du processeur.

use waystep_dockapps::{cpufreq::CpuFreq, launch, sources::Sys};

fn main() {
    launch(
        "waystep-cpufreq",
        "fréquence actuelle du processeur, plage minimale et maximale.",
        "waystep-cpufreq",
        |_, _| CpuFreq::new(Sys::default()),
    );
}
