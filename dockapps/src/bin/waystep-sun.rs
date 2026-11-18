// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-sun`: sunrise and sunset times.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `SunApp` (module `sun`). The position (`--lat`,
//! `--lon`) is read by `sun::place_from_args`; the language is ignored.

use waystep_dockapps::{
    launch,
    sun::{place_from_args, SunApp},
};

fn main() {
    launch(
        "waystep-sun",
        "today's sunrise and sunset, on an arc of sky.",
        "waystep-sun [--lat DEGREES] [--lon DEGREES]",
        |args, _| SunApp::new(place_from_args(args)),
    );
}
