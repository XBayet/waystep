// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-net` : débit réseau ; un clic passe à l'interface suivante.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Net` (module `monitors`) enveloppé dans un
//! `NetApp`, qui mesure le temps entre deux relevés. Le premier argument
//! éventuel est le nom de l'interface : `args.first()` renvoie une
//! `Option<&String>` (rien si la liste est vide) et `cloned()` en fait une
//! `Option<String>` possédée, que `Net` peut garder.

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
