// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-puzzle` : taquin 4×4.

use waystep_dockapps::{launch, puzzle::Puzzle};

fn main() {
    launch(
        "waystep-puzzle",
        "taquin 4×4 mélangé ; un clic sur une tuile voisine du trou la fait glisser.",
        "waystep-puzzle",
        |_, _| Puzzle::new(),
    );
}
