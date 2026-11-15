// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-bubble` : bouteille mémoire.

use waystep_dockapps::{bubble::Bubble, launch, sources::Sys};

fn main() {
    launch(
        "waystep-bubble",
        "mémoire et swap en bouteille, bulles d'activité du processeur, canard en surface.",
        "waystep-bubble",
        |_, _| Bubble::new(Sys::default()),
    );
}
