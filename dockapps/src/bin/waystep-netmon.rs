// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-netmon` : surveillance d'hôtes.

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
