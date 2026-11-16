// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mixer`: audio volume.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Mixer` (module `mixer`). No arguments and no
//! language.

use waystep_dockapps::{launch, mixer::Mixer};

fn main() {
    launch(
        "waystep-mixer",
        "volume du système ; clic gauche pour couper, clic droit/milieu pour régler.",
        "waystep-mixer",
        |_, _| Mixer::new(),
    );
}
