// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-bubble`: memory bottle.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Bubble` (module `bubble`) on the real root (`Sys::default()`):
//! the water level shows memory and swap, the bubbles CPU activity. No
//! arguments and no language: both closure parameters are ignored
//! (`|_, _|`).

use waystep_dockapps::{bubble::Bubble, launch, sources::Sys};

fn main() {
    launch(
        "waystep-bubble",
        "mémoire et swap en bouteille, bulles d'activité du processeur, canard en surface.",
        "waystep-bubble",
        |_, _| Bubble::new(Sys::default()),
    );
}
