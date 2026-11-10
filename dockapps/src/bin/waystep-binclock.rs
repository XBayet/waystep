// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-binclock` : horloge binaire ; un clic change de disposition.

use waystep_dockapps::{binclock::BinClock, launch};

fn main() {
    launch(
        "waystep-binclock",
        "horloge binaire ; un clic bascule entre colonnes (un chiffre par colonne) et rangées (binaire pur).",
        "waystep-binclock [--horizontal]",
        |args, _| BinClock::new(args.iter().any(|a| a == "--horizontal")),
    );
}
