// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-fishtime` : horloge aux poissons.

use waystep_dockapps::{fishtime::FishTime, launch};

fn main() {
    launch(
        "waystep-fishtime",
        "horloge analogique entourée de poissons qui nagent derrière le cadran.",
        "waystep-fishtime",
        |_, _| FishTime::new(),
    );
}
