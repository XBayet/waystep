// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mem` : mémoire et swap utilisés.

use waystep_dockapps::{launch, monitors::Memory, sources::Sys};

fn main() {
    launch(
        "waystep-mem",
        "mémoire et swap utilisés.",
        "waystep-mem",
        |_, _| Memory::new(Sys::default()),
    );
}
