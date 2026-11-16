// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-top`: most demanding processes.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Top` (module `top`) on the real root. No
//! arguments and no language.

use waystep_dockapps::{launch, sources::Sys, top::Top};

fn main() {
    launch(
        "waystep-top",
        "les trois processus qui consomment le plus ; un clic bascule CPU/mémoire.",
        "waystep-top",
        |_, _| Top::new(Sys::default()),
    );
}
