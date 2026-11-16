// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-puzzle`: 4×4 sliding puzzle.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Puzzle` (module `puzzle`), shuffled at startup. No arguments
//! and no language.

use waystep_dockapps::{launch, puzzle::Puzzle};

fn main() {
    launch(
        "waystep-puzzle",
        "taquin 4×4 mélangé ; un clic sur une tuile voisine du trou la fait glisser.",
        "waystep-puzzle",
        |_, _| Puzzle::new(),
    );
}
