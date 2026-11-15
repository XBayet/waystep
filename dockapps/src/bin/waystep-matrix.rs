// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-matrix` : pluie numérique.

use waystep_dockapps::{launch, matrix::Matrix};

fn main() {
    launch(
        "waystep-matrix",
        "pluie numérique de glyphes qui tombent en colonnes ; un clic relance les colonnes.",
        "waystep-matrix",
        |_, _| Matrix::new(),
    );
}
