// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-weather` : météo locale.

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
