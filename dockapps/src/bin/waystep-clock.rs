// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-clock` : horloge ; un clic bascule entre chiffres et aiguilles.

use waystep_dockapps::{launch, time::Clock};

fn main() {
    launch(
        "waystep-clock",
        "horloge ; un clic bascule entre chiffres et aiguilles.",
        "waystep-clock [--analog]",
        |args, lang| Clock::new(args.iter().any(|a| a == "--analog"), lang),
    );
}
