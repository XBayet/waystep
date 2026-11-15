// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-smpmon` : moniteur multiprocesseur.

use waystep_dockapps::{launch, smpmon::SmpMon, sources::Sys};

fn main() {
    launch(
        "waystep-smpmon",
        "une jauge verticale par cœur, mémoire et swap en bas.",
        "waystep-smpmon",
        |_, _| SmpMon::new(Sys::default()),
    );
}
