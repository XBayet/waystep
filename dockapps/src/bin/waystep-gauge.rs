// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-gauge` : jauge générique.

use waystep_dockapps::{gauge::Gauge, launch, sources::Sys};

fn main() {
    launch(
        "waystep-gauge",
        "jauge à aiguille d'une valeur lue dans un fichier (charge moyenne par défaut).",
        "waystep-gauge [--file FICHIER] [--min N] [--max N]",
        |args, _| {
            let opt = |flag: &str| {
                args.iter()
                    .position(|a| a == flag)
                    .and_then(|i| args.get(i + 1))
                    .and_then(|v| v.parse().ok())
            };
            Gauge::new(
                Sys::default(),
                args.iter()
                    .position(|a| a == "--file")
                    .and_then(|i| args.get(i + 1))
                    .cloned(),
                opt("--min").unwrap_or(0.0),
                opt("--max").unwrap_or(4.0),
            )
        },
    );
}
