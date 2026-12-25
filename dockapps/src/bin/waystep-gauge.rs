// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-gauge`: generic gauge.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Gauge` (module `gauge`) that reads a number from a file
//! (`/proc/loadavg` by default) and shows it between `--min` and `--max`.
//! The local closure `opt` factors out the reading of a numeric option:
//! find the flag, take the next argument, parse it; the type to parse into
//! (`f64`) is inferred by the compiler from the use made of the result
//! (`unwrap_or(0.0)`). `--file` is read the same way but kept as a string
//! (`cloned()` copies the borrowed `&String`), as is `--label`. The language is ignored.

use waystep_dockapps::{gauge::Gauge, launch, sources::Sys};

fn main() {
    launch(
        "waystep-gauge",
        "waystep-gauge [--file FILE] [--label TEXT] [--min N] [--max N]",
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
                args.iter()
                    .position(|a| a == "--label")
                    .and_then(|i| args.get(i + 1))
                    .cloned(),
                opt("--min").unwrap_or(0.0),
                opt("--max").unwrap_or(4.0),
            )
        },
    );
}
