// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mem`: memory and swap in use.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Memory` (module `monitors`) on the real root.
//! No arguments and no language.

use waystep_dockapps::{launch, monitors::Memory, sources::Sys};

fn main() {
    launch(
        "waystep-mem",
        "mémoire et swap utilisés.",
        "waystep-mem",
        |_, _| Memory::new(Sys::default()),
    );
}
