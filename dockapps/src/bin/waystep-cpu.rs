// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cpu` : occupation du processeur ; un clic affiche une jauge par cœur.

use waystep_dockapps::{launch, monitors::Cpu, sources::Sys};

fn main() {
    launch(
        "waystep-cpu",
        "occupation du processeur ; un clic affiche une jauge par cœur.",
        "waystep-cpu",
        |_, _| Cpu::new(Sys::default()),
    );
}
