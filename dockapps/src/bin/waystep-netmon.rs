// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-netmon`: host monitoring.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `NetMon` (module `netmon`). Parsing of the repeatable
//! `--host` option is delegated to `netmon::hosts_from_args`, which also
//! supplies default hosts; the language is ignored.

use waystep_dockapps::{
    launch,
    netmon::{hosts_from_args, NetMon},
};

fn main() {
    launch(
        "waystep-netmon",
        "une lumière verte par hôte joignable, rouge sinon (connexion TCP) ; un clic relance la vérification.",
        "waystep-netmon [--host HOTE[:PORT]]…",
        |args, _| NetMon::new(hosts_from_args(args)),
    );
}
