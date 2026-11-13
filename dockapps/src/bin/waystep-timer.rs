// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-timer` : chronomètre ou compte à rebours.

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
