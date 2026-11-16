// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mail`: unread messages in the mailbox.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Mail` (module `mail`). Parsing of
//! `--mbox`/`--maildir` is delegated to `mail::source_from_args`, which can be
//! tested separately; the language is ignored.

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
