// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-weather`: local weather.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Weather` (module `weather`).
//! `weather::config_from_args` returns a tuple `(lat, lon, city)` that
//! `let (lat, lon, city) = …` splits into three variables (destructuring).
//! The language is ignored.

use waystep_dockapps::{
    launch,
    weather::{config_from_args, Weather},
};

fn main() {
    launch(
        "waystep-weather",
        "today's weather (open-meteo); a click refreshes the readings.",
        "waystep-weather [--lat DEGREES] [--lon DEGREES] [--city NAME]",
        |args, _| {
            let (lat, lon, city) = config_from_args(args);
            Weather::new(lat, lon, city)
        },
    );
}
