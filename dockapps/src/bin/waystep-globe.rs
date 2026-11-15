// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-globe` : globe terrestre jour/nuit.

use waystep_dockapps::{globe::Globe, launch};

fn main() {
    launch(
        "waystep-globe",
        "globe stylisé dont la frontière jour/nuit tourne avec l'heure et bascule avec les saisons.",
        "waystep-globe",
        |_, _| Globe::new(),
    );
}
