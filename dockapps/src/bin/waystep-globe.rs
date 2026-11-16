// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-globe`: day/night globe.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Globe` (module `globe`): a stylized Earth whose day/night
//! boundary follows the time and the seasons. No arguments and no
//! language.

use waystep_dockapps::{globe::Globe, launch};

fn main() {
    launch(
        "waystep-globe",
        "globe stylisé dont la frontière jour/nuit tourne avec l'heure et bascule avec les saisons.",
        "waystep-globe",
        |_, _| Globe::new(),
    );
}
