// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-load`: load average over 1, 5 and 15 minutes.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Load` (module `monitors`) on the real root.
//! No arguments and no language.

use waystep_dockapps::{launch, monitors::Load, sources::Sys};

fn main() {
    launch(
        "waystep-load",
        "load average over 1, 5 and 15 minutes.",
        "waystep-load",
        |_, _| Load::new(Sys::default()),
    );
}
