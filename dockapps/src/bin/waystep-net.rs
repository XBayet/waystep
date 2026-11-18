// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-net`: network throughput; a click moves to the next interface.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Net` (module `monitors`) wrapped in a
//! `NetApp`, which measures the time between two samples. The optional
//! first argument is the interface name: `args.first()` returns an
//! `Option<&String>` (nothing if the list is empty) and `cloned()` turns it
//! into an owned `Option<String>`, which `Net` can keep.

use waystep_dockapps::{
    launch,
    monitors::{Net, NetApp},
    sources::Sys,
};

fn main() {
    launch(
        "waystep-net",
        "network throughput; a click goes to the next interface.",
        "waystep-net [INTERFACE]   (default: the most active)",
        |args, lang| NetApp::new(Net::new(Sys::default(), args.first().cloned(), lang)),
    );
}
