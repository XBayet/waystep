// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-calc`: calculator.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Calc` (module `calc`), a four-operation pocket calculator
//! driven by clicks on its keys. No arguments and no language.

use waystep_dockapps::{calc::Calc, launch};

fn main() {
    launch(
        "waystep-calc",
        "calculatrice à quatre opérations ; un clic sur l'afficheur remet à zéro.",
        "waystep-calc",
        |_, _| Calc::new(),
    );
}
