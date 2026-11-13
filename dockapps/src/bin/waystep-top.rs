// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-top` : processus les plus gourmands.

use waystep_dockapps::{launch, sources::Sys, top::Top};

fn main() {
    launch(
        "waystep-top",
        "les trois processus qui consomment le plus ; un clic bascule CPU/mémoire.",
        "waystep-top",
        |_, _| Top::new(Sys::default()),
    );
}
