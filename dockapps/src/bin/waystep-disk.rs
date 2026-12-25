// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-disk`: disk usage; a click moves to the next mount point.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Disk` (module `monitors`). Each argument is
//! a mount point: `map(PathBuf::from)` converts each string into a
//! path, `collect()` turns them into a vector. Without arguments, the vector
//! is empty and `Disk` takes every mounted disk partition, `/` first.

use waystep_dockapps::{launch, monitors::Disk};

fn main() {
    launch(
        "waystep-disk",
        "waystep-disk [MOUNT_POINT…]   (default: every mounted disk partition)",
        |args, lang| Disk::new(args.iter().map(std::path::PathBuf::from).collect(), lang),
    );
}
