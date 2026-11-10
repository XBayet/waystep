// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-temp` : température du processeur.

use waystep_dockapps::{launch, monitors::Temperature, sources::Sys};

fn main() {
    launch(
        "waystep-temp",
        "température du processeur.",
        "waystep-temp",
        |_, lang| Temperature::new(Sys::default(), lang),
    );
}
