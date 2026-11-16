// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-wave`: Wi-Fi signal.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Wave` (module `wave`) on the real root. The optional first
//! argument names the interface; `filter` drops it if it looks like an
//! option (starts with `-`), so that `Wave` then follows the first
//! interface it finds. The language is ignored.

use waystep_dockapps::{launch, sources::Sys, wave::Wave};

fn main() {
    launch(
        "waystep-wave",
        "qualité du signal Wi-Fi (graphe et jauge) ; un clic passe à l'interface suivante.",
        "waystep-wave [interface]",
        |args, _| {
            let iface = args.first().cloned().filter(|a| !a.starts_with('-'));
            Wave::new(Sys::default(), iface)
        },
    );
}
