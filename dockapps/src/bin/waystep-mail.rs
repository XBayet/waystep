// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mail` : messages non lus de la boîte aux lettres.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Mail` (module `mail`). L'analyse de
//! `--mbox`/`--maildir` est déléguée à `mail::source_from_args`, testable à
//! part ; la langue est ignorée.

use waystep_dockapps::{
    launch,
    mail::{source_from_args, Mail},
};

fn main() {
    launch(
        "waystep-mail",
        "messages non lus d'une boîte mbox ou d'un Maildir ; un clic relève la boîte.",
        "waystep-mail [--mbox FICHIER] [--maildir DOSSIER]",
        |args, _| Mail::new(source_from_args(args)),
    );
}
