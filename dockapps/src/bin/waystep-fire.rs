// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-fire` : feu animé.

use waystep_dockapps::{fire::Fire, launch};

fn main() {
    launch(
        "waystep-fire",
        "feu animé, sans texte ni donnée externe.",
        "waystep-fire",
        |_, _| Fire::new(),
    );
}
