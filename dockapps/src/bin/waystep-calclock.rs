// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-calclock`: calendar clock.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `CalClock` (module `calclock`): a large analog face with the
//! date below it. No arguments; the language is used for the day and month
//! names.

use waystep_dockapps::{calclock::CalClock, launch};

fn main() {
    launch(
        "waystep-calclock",
        "grand cadran analogique bordé, date lisible en dessous.",
        "waystep-calclock",
        |_, lang| CalClock::new(lang),
    );
}
