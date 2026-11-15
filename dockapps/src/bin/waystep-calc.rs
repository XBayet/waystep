// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-calc` : calculatrice.

use waystep_dockapps::{calc::Calc, launch};

fn main() {
    launch(
        "waystep-calc",
        "calculatrice à quatre opérations ; un clic sur l'afficheur remet à zéro.",
        "waystep-calc",
        |_, _| Calc::new(),
    );
}
