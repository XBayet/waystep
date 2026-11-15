// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-calclock` : horloge-calendrier.

use waystep_dockapps::{calclock::CalClock, launch};

fn main() {
    launch(
        "waystep-calclock",
        "grand cadran analogique bordé, date lisible en dessous.",
        "waystep-calclock",
        |_, lang| CalClock::new(lang),
    );
}
