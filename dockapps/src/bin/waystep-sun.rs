// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-sun` : heures de lever et coucher du Soleil.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `SunApp` (module `sun`). La position (`--lat`,
//! `--lon`) est lue par `sun::place_from_args` ; la langue est ignorée.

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
