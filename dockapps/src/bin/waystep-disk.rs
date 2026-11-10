// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-disk` : occupation des disques ; un clic passe au point de montage suivant.

use waystep_dockapps::{launch, monitors::Disk};

fn main() {
    launch(
        "waystep-disk",
        "occupation des disques ; un clic passe au point de montage suivant.",
        "waystep-disk [POINT_DE_MONTAGE…]   (par défaut : / et /home)",
        |args, lang| Disk::new(args.iter().map(std::path::PathBuf::from).collect(), lang),
    );
}
