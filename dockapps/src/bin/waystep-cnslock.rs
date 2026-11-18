// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cnslock`: keyboard lock LEDs, after cnslock.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Port of `cnslock` (https://www.dockapps.net/cnslock): shows the state
//! of the Num Lock, Caps Lock and Scroll Lock keys as three lamps, and
//! switches the lock whose lamp you left-click. The state comes from the
//! compositor's event stream (no privilege needed); everything lives in
//! `waystep_dockapps::leds`, this file only wires the module to the
//! SDK's `launch`.

use waystep_dockapps::{launch, leds::CnsLock};

fn main() {
    launch(
        "waystep-cnslock",
        "state of the num lock, caps lock and scroll lock keys (three lamps), followed through Waystep's events; a left click on a lamp switches that lock.",
        "waystep-cnslock",
        |_args, lang| CnsLock::new(lang),
    );
}
