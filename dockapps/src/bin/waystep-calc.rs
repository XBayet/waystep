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
        "four-operation calculator; a click on the display clears it.",
        "waystep-calc",
        |_, _| Calc::new(),
    );
}
