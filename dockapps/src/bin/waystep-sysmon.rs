// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-sysmon`: system monitor.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `SysMon` (module `sysmon`) on the real
//! root. No arguments and no language.

use waystep_dockapps::{launch, sources::Sys, sysmon::SysMon};

fn main() {
    launch(
        "waystep-sysmon",
        "temps de fonctionnement, mémoire, swap, interruptions et charge moyenne.",
        "waystep-sysmon",
        |_, _| SysMon::new(Sys::default()),
    );
}
