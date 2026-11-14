// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-tz` : heures du monde.

use waystep_dockapps::{
    launch,
    tz::{zones_from_args, Tz},
};

fn main() {
    launch(
        "waystep-tz",
        "heure de plusieurs fuseaux à décalage fixe (UTC, New York, Tokyo par défaut).",
        "waystep-tz [--zone \"Nom=décalage\"]…",
        |args, _| Tz::new(zones_from_args(args)),
    );
}
