// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-cnslock`: keyboard lock LEDs, after cnslock.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Port of `cnslock` (https://www.dockapps.net/cnslock): shows the state
//! of the Num Lock, Caps Lock and Scroll Lock keys as three lamps, and
//! toggles the lamp you left-click (best effort: the kernel only accepts
//! the LED write from privileged processes). Everything — the evdev
//! reading, the background threads, the `/sys/class/leds` writes — lives
//! in `waystep_dockapps::leds`; this file only wires the module to the
//! SDK's `launch`, exactly like `waystep-netmon.rs` does for the
//! network monitor.

use waystep_dockapps::{launch, leds::CnsLock};

fn main() {
    launch(
        "waystep-cnslock",
        "l'état des touches num lock, caps lock et scroll lock (trois voyants) ; un clic gauche sur un voyant tente de changer l'état (nécessite les droits sur /sys/class/leds), le clavier est écouté par évènements, sans interrogation.",
        "waystep-cnslock",
        |_args, lang| CnsLock::new(lang),
    );
}
