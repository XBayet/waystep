// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-weather` : météo locale.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Weather` (module `weather`).
//! `weather::config_from_args` renvoie un tuple `(lat, lon, city)` que
//! `let (lat, lon, city) = …` décompose en trois variables (déstructuration).
//! La langue est ignorée.

use waystep_dockapps::{
    launch,
    weather::{config_from_args, Weather},
};

fn main() {
    launch(
        "waystep-weather",
        "météo du jour (open-meteo) ; un clic rafraîchit les relevés.",
        "waystep-weather [--lat DEGRÉS] [--lon DEGRÉS] [--city NOM]",
        |args, _| {
            let (lat, lon, city) = config_from_args(args);
            Weather::new(lat, lon, city)
        },
    );
}
