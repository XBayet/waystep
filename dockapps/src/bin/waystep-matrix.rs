// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-matrix`: digital rain.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Matrix` (module `matrix`): columns of falling glyphs. No
//! arguments and no language.

use waystep_dockapps::{launch, matrix::Matrix};

fn main() {
    launch(
        "waystep-matrix",
        "digital rain of glyphs falling in columns; a click restarts the columns.",
        "waystep-matrix",
        |_, _| Matrix::new(),
    );
}
