// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-tz`: world clock.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Tz` (module `tz`). Parsing of the repeatable `--zone` option
//! and of `--city` is delegated to `tz::zones_from_args`, which supplies
//! default zones when none is given; the language is ignored.

use waystep_dockapps::{
    launch,
    tz::{zones_from_args, Tz},
};

fn main() {
    launch(
        "waystep-tz",
        "waystep-tz [--zone \"Label=Area/City\" | --zone Area/City | --zone \"Label=hours\"]… [--city ZONE]\n\
         Default rows: UTC, New York, Tokyo and the local time zone; --city replaces the fourth.",
        |args, _| Tz::new(zones_from_args(args)),
    );
}
