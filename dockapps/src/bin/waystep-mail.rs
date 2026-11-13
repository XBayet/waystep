// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mail` : messages non lus de la boîte aux lettres.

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
