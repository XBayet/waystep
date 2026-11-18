// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-timer`: stopwatch or countdown.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Timer` (module `timer`). The closure picks
//! one of two constructors with a `match` on the `Option` returned by
//! `timer::limit_from_args`: `Some(limit)` (a duration was given) gives a
//! countdown, `None` a stopwatch. Both arms return the
//! same `Timer` type, as `launch` requires.

use waystep_dockapps::{
    launch,
    timer::{limit_from_args, Timer},
};

fn main() {
    launch(
        "waystep-timer",
        "stopwatch, or countdown with --minutes/--seconds; left click start/pause, right click reset.",
        "waystep-timer [--minutes N] [--seconds N]",
        |args, _| match limit_from_args(args) {
            Some(limit) => Timer::countdown(limit),
            None => Timer::new(),
        },
    );
}
