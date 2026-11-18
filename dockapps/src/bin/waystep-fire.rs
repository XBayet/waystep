// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-fire`: animated fire.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Fire` (module `fire`), a self-contained animation with no
//! text and no external data. No arguments and no language.

use waystep_dockapps::{fire::Fire, launch};

fn main() {
    launch(
        "waystep-fire",
        "animated fire, no text nor external data.",
        "waystep-fire",
        |_, _| Fire::new(),
    );
}
