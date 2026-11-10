// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-load` : charge moyenne sur 1, 5 et 15 minutes.

use waystep_dockapps::{launch, monitors::Load, sources::Sys};

fn main() {
    launch(
        "waystep-load",
        "charge moyenne sur 1, 5 et 15 minutes.",
        "waystep-load",
        |_, _| Load::new(Sys::default()),
    );
}
