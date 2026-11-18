// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-smpmon`: multiprocessor monitor.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `SmpMon` (module `smpmon`) on the real root: one vertical
//! gauge per core, memory and swap at the bottom. No arguments and no
//! language.

use waystep_dockapps::{launch, smpmon::SmpMon, sources::Sys};

fn main() {
    launch(
        "waystep-smpmon",
        "a vertical gauge per core, memory and swap at the bottom.",
        "waystep-smpmon",
        |_, _| SmpMon::new(Sys::default()),
    );
}
