// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-binclock` : horloge binaire ; un clic change de disposition.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `BinClock` (module `binclock`). `--horizontal`
//! choisit la disposition initiale en rangées ; la langue est ignorée (`_`),
//! car la tuile n'affiche aucun texte traduit.

use waystep_dockapps::{binclock::BinClock, launch};

fn main() {
    launch(
        "waystep-binclock",
        "horloge binaire ; un clic bascule entre colonnes (un chiffre par colonne) et rangées (binaire pur).",
        "waystep-binclock [--horizontal]",
        |args, _| BinClock::new(args.iter().any(|a| a == "--horizontal")),
    );
}
