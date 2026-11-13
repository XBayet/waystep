// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-sun` : heures de lever et coucher du Soleil.

use waystep_dockapps::{
    launch,
    sun::{place_from_args, SunApp},
};

fn main() {
    launch(
        "waystep-sun",
        "lever et coucher du Soleil du jour, sur un arc de ciel.",
        "waystep-sun [--lat DEGRÉS] [--lon DEGRÉS]",
        |args, _| SunApp::new(place_from_args(args)),
    );
}
