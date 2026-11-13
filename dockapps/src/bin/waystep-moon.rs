// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-moon` : phase de la Lune.

use waystep_dockapps::{launch, moon::MoonApp};

fn main() {
    launch(
        "waystep-moon",
        "phase de la Lune ; un clic bascule entre éclairement et âge de la lunaison.",
        "waystep-moon",
        |_, _| MoonApp::new(),
    );
}
