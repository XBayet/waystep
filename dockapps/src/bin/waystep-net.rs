// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-net` : débit réseau ; un clic passe à l'interface suivante.

use waystep_dockapps::{
    launch,
    monitors::{Net, NetApp},
    sources::Sys,
};

fn main() {
    launch(
        "waystep-net",
        "débit réseau ; un clic passe à l'interface suivante.",
        "waystep-net [INTERFACE]   (par défaut : la plus active)",
        |args, lang| NetApp::new(Net::new(Sys::default(), args.first().cloned(), lang)),
    );
}
