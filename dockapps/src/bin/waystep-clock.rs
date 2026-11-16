// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-clock`: clock; a click toggles between digits and hands.
//!
//! # The pattern shared by every `waystep-*` binary
//!
//! Each file in `src/bin/` becomes a separate executable (Cargo detects
//! them by itself); Waystep launches these executables to populate the dock
//! with dock-apps. They all have the same shape, detailed here once:
//!
//! - `use waystep_dockapps::{launch, time::Clock};` imports two names from
//!   the crate's library (`src/lib.rs`). The binary is a separate crate
//!   that can only reach the `pub` items of the library.
//! - `main` merely calls `launch(name, description, usage, build)`.
//!   The three strings are used for the help printed by `--help` and for
//!   error messages. `launch` reads the command line, determines the
//!   language, connects to the compositor, and runs the dock-app until
//!   Waystep removes it.
//! - `build` is a *closure* (anonymous function) written `|args, lang| …`:
//!   `args` is the list of arguments (`&[String]`, a borrowed slice),
//!   `lang` the detected language. It returns the built dock-app; Rust
//!   infers the parameter types from the signature of `launch`. An unused
//!   parameter is written `_` (e.g. `|_, _| …` when the application has
//!   neither options nor translated text).
//!
//! Thus each binary only contains what is specific to it: how to turn its
//! options into a dock-app. Options are either simple (presence of a flag,
//! as here), or handed to a `…_from_args` function of the relevant module
//! when they take a value.
//!
//! Here, `args.iter().any(|a| a == "--analog")` is true if one of the
//! arguments is `--analog`: the clock then starts in hands mode.

use waystep_dockapps::{launch, time::Clock};

fn main() {
    launch(
        "waystep-clock",
        "horloge ; un clic bascule entre chiffres et aiguilles.",
        "waystep-clock [--analog]",
        |args, lang| Clock::new(args.iter().any(|a| a == "--analog"), lang),
    );
}
