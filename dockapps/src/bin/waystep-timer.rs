// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-timer` : chronomètre ou compte à rebours.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Timer` (module `timer`). La fermeture choisit
//! entre deux constructeurs avec un `match` sur l'`Option` renvoyée par
//! `timer::limit_from_args` : `Some(limit)` (une durée a été donnée) donne un
//! compte à rebours, `None` un chronomètre. Les deux branches renvoient le
//! même type `Timer`, comme l'exige `launch`.

use waystep_dockapps::{
    launch,
    timer::{limit_from_args, Timer},
};

fn main() {
    launch(
        "waystep-timer",
        "chronomètre, ou compte à rebours avec --minutes/--seconds ; clic gauche démarrer/pause, clic droit remise à zéro.",
        "waystep-timer [--minutes N] [--seconds N]",
        |args, _| match limit_from_args(args) {
            Some(limit) => Timer::countdown(limit),
            None => Timer::new(),
        },
    );
}
