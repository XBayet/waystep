// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-life` : jeu de la vie.

use waystep_dockapps::{launch, life::Life};

fn main() {
    launch(
        "waystep-life",
        "jeu de la vie de Conway ; clic gauche relance une soupe aléatoire, clic droit met en pause.",
        "waystep-life",
        |_, _| Life::new(),
    );
}
