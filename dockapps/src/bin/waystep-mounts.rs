// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-mounts`: volumes and mounting.
//!
//! Minimal program built on `launch`; the common pattern is explained
//! in `waystep-clock.rs`.
//!
//! Builds a `Mounts` (module `mounts`) on the real root (`Sys::default()`):
//! it reads the mounted volumes and the partitions that could be mounted.
//! No arguments and no language.

use waystep_dockapps::{launch, mounts::Mounts, sources::Sys};

fn main() {
    launch(
        "waystep-mounts",
        "mounted volumes with their usage and partitions to mount; the tile unfolds on a left click, a right click on a volume mounts or unmounts it.",
        "waystep-mounts",
        |_, _| Mounts::new(Sys::default()),
    );
}
