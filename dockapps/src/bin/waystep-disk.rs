// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-disk`: disk usage; a click moves to the next mount point.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Disk` (module `monitors`). Each argument is
//! a mount point: `map(PathBuf::from)` converts each string into a
//! path, `collect()` turns them into a vector. Without arguments, the vector
//! is empty and `Disk` takes `/`, plus `/home` if it is on another partition.

use waystep_dockapps::{launch, monitors::Disk};

fn main() {
    launch(
        "waystep-disk",
        "occupation des disques ; un clic passe au point de montage suivant.",
        "waystep-disk [POINT_DE_MONTAGE…]   (par défaut : / et /home)",
        |args, lang| Disk::new(args.iter().map(std::path::PathBuf::from).collect(), lang),
    );
}
