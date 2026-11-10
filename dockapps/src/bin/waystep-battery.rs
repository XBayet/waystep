// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-battery` : niveau et état de la batterie.

use waystep_dockapps::{launch, monitors::BatteryApp, sources::Sys};

fn main() {
    launch(
        "waystep-battery",
        "niveau et état de la batterie.",
        "waystep-battery",
        |_, lang| BatteryApp::new(Sys::default(), lang),
    );
}
