// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-temp`: CPU temperature.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Temperature` (module `monitors`) on the real
//! root; the language is used for the "pas de sonde" (no sensor) label.

use waystep_dockapps::{launch, monitors::Temperature, sources::Sys};

fn main() {
    launch(
        "waystep-temp",
        "température du processeur.",
        "waystep-temp",
        |_, lang| Temperature::new(Sys::default(), lang),
    );
}
