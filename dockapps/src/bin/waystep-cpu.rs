// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cpu`: CPU usage; a click shows one gauge per core.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Cpu` (module `monitors`) on the real root
//! (`Sys::default()`). No arguments and no language: both closure
//! parameters are ignored (`|_, _|`).

use waystep_dockapps::{launch, monitors::Cpu, sources::Sys};

fn main() {
    launch(
        "waystep-cpu",
        "occupation du processeur ; un clic affiche une jauge par cœur.",
        "waystep-cpu",
        |_, _| Cpu::new(Sys::default()),
    );
}
