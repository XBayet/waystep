// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-life`: Game of Life.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Life` (module `life`), Conway's Game of Life animated on the
//! tile. No arguments and no language.

use waystep_dockapps::{launch, life::Life};

fn main() {
    launch(
        "waystep-life",
        "jeu de la vie de Conway ; clic gauche relance une soupe aléatoire, clic droit met en pause.",
        "waystep-life",
        |_, _| Life::new(),
    );
}
