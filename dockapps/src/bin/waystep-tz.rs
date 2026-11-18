// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-tz`: world clock.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Tz` (module `tz`). Parsing of the repeatable
//! `--zone "Name=offset"` option is delegated to `tz::zones_from_args`,
//! which supplies default zones when none is given; the language is
//! ignored.

use waystep_dockapps::{
    launch,
    tz::{zones_from_args, Tz},
};

fn main() {
    launch(
        "waystep-tz",
        "time in several fixed-offset zones (UTC, New York, Tokyo by default).",
        "waystep-tz [--zone \"Name=offset\"]…",
        |args, _| Tz::new(zones_from_args(args)),
    );
}
