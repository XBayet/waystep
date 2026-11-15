// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mounts` : volumes et montage.

use waystep_dockapps::{launch, mounts::Mounts, sources::Sys};

fn main() {
    launch(
        "waystep-mounts",
        "volumes montés avec leur taux d'occupation et partitions à monter ; le dock se déroule au clic gauche, un clic droit sur un volume le monte ou le démonte.",
        "waystep-mounts",
        |_, _| Mounts::new(Sys::default()),
    );
}
