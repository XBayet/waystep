// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-fortune`: fortunes.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Fortune` (module `fortune`). The optional `--file FILE`
//! option is parsed inline: `position` finds the index of the flag (an
//! `Option<usize>`), `and_then(|i| args.get(i + 1))` takes the following
//! argument if there is one, and `map(PathBuf::from)` turns it into a path.
//! Any step that finds nothing yields `None`, and `Fortune` then tries the
//! usual fortune file paths. The language is used for the "no fortune" label.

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
