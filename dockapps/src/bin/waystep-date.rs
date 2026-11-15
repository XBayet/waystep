// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-date` : éphéméride ; un clic affiche la grille du mois.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Date` (module `time`). La fermeture a ici un
//! corps en bloc `{ … }` : elle crée la dock-app, règle le champ public
//! `month_view` selon `--month`, puis renvoie la valeur (dernière expression
//! du bloc, sans `;`). `let mut` est nécessaire car on modifie `date` après
//! sa création : en Rust, une variable est non modifiable par défaut.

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
