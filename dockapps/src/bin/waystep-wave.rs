// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-wave` : signal Wi-Fi.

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
