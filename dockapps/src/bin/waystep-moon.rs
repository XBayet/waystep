// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-moon`: phase of the Moon.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `MoonApp` (module `moon`). No arguments and no
//! language.

use waystep_dockapps::{launch, moon::MoonApp};

fn main() {
    launch(
        "waystep-moon",
        "Moon phase; a click switches between illumination and age of the lunation.",
        "waystep-moon",
        |_, _| MoonApp::new(),
    );
}
