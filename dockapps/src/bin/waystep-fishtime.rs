// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-fishtime`: fish clock.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `FishTime` (module `fishtime`): an analog clock with fish
//! swimming behind the face. No arguments and no language.

use waystep_dockapps::{fishtime::FishTime, launch};

fn main() {
    launch(
        "waystep-fishtime",
        "horloge analogique entourée de poissons qui nagent derrière le cadran.",
        "waystep-fishtime",
        |_, _| FishTime::new(),
    );
}
