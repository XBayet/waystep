// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cpufreq`: CPU frequency.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `CpuFreq` (module `cpufreq`) that reads
//! `/sys` on the real root. No arguments and no language.

use waystep_dockapps::{cpufreq::CpuFreq, launch, sources::Sys};

fn main() {
    launch(
        "waystep-cpufreq",
        "fréquence actuelle du processeur, plage minimale et maximale.",
        "waystep-cpufreq",
        |_, _| CpuFreq::new(Sys::default()),
    );
}
