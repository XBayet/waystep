// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-fortune` : fortunes.

use std::path::PathBuf;

use waystep_dockapps::{fortune::Fortune, launch};

fn main() {
    launch(
        "waystep-fortune",
        "phrases tirées d'un fichier de fortunes classique ; un clic gauche en montre une autre.",
        "waystep-fortune [--file FICHIER]",
        |args, lang| {
            let file = args
                .iter()
                .position(|a| a == "--file")
                .and_then(|i| args.get(i + 1))
                .map(PathBuf::from);
            Fortune::new(file, lang)
        },
    );
}
