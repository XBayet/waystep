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
        "stylized globe whose day/night line turns with the time and tilts with the seasons.",
        "waystep-globe",
        |_, _| Globe::new(),
    );
}
