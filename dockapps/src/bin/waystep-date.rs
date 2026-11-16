// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-date`: date display; a click shows the month grid.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Date` (module `time`). Here the closure has a
//! block body `{ … }`: it creates the dock-app, sets the public field
//! `month_view` according to `--month`, then returns the value (the last
//! expression of the block, without `;`). `let mut` is required because
//! `date` is modified after its creation: in Rust, a variable is immutable
//! by default.

use waystep_dockapps::{launch, time::Date};

fn main() {
    launch(
        "waystep-date",
        "éphéméride ; un clic affiche la grille du mois.",
        "waystep-date [--month]",
        |args, lang| {
            let mut date = Date::new(lang);
            date.month_view = args.iter().any(|a| a == "--month");
            date
        },
    );
}
