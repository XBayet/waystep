// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-binclock`: binary clock; a click switches the layout.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `BinClock` (module `binclock`). `--horizontal`
//! selects the initial row layout; the language is ignored (`_`),
//! since the tile shows no translated text.

use waystep_dockapps::{binclock::BinClock, launch};

fn main() {
    launch(
        "waystep-binclock",
        "binary clock; a click switches between columns (one digit per column) and rows (pure binary).",
        "waystep-binclock [--horizontal]",
        |args, _| BinClock::new(args.iter().any(|a| a == "--horizontal")),
    );
}
