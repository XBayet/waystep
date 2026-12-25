// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-sun`: sunrise and sunset times.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `SunApp` (module `sun`). The position (`--lat`,
//! `--lon`) is read by `sun::place_from_args`, by default the place of the
//! local time zone; the language is ignored.

use waystep_dockapps::{
    launch,
    sun::{place_from_args, Place, SunApp},
};

fn main() {
    launch(
        "waystep-sun",
        "waystep-sun [--lat DEGREES] [--lon DEGREES]  (default: the local time zone)",
        |args, _| SunApp::new(place_from_args(args, Place::local())),
    );
}
