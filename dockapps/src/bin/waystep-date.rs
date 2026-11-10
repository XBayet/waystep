// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-date` : éphéméride ; un clic affiche la grille du mois.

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
