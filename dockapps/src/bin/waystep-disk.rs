// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-disk` : occupation des disques ; un clic passe au point de montage suivant.
//!
//! Programme minimal construit sur `launch` ; le motif commun est expliqué
//! dans `waystep-clock.rs`.
//!
//! Construit un `Disk` (module `monitors`). Chaque argument est
//! un point de montage : `map(PathBuf::from)` convertit chaque chaîne en
//! chemin, `collect()` en fait un vecteur. Sans argument, le vecteur est vide
//! et `Disk` prend `/`, plus `/home` s'il est sur une autre partition.

use waystep_dockapps::{launch, monitors::Disk};

fn main() {
    launch(
        "waystep-disk",
        "occupation des disques ; un clic passe au point de montage suivant.",
        "waystep-disk [POINT_DE_MONTAGE…]   (par défaut : / et /home)",
        |args, lang| Disk::new(args.iter().map(std::path::PathBuf::from).collect(), lang),
    );
}
