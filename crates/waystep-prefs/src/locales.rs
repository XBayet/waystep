// SPDX-License-Identifier: GPL-3.0-or-later
//! Available locales (`locale -a`), in UTF-8.
//!
//! A locale (`fr_FR.UTF-8`) sets the language and conventions (dates,
//! numbers) of programs. This module provides the list offered by the
//! "Language" page of `gui.rs` and by the `locales` command of `cli.rs`.
//! Only UTF-8 locales are kept, and their various spellings (`utf8`,
//! `UTF-8`) are unified so that each locale shows up only once.
//!
//! Rust notions met here: `Option` and the `?` operator (early return when
//! a value is missing), `match` on an `Option`, the `format!` macro,
//! chained iterators (`lines().filter_map(…)`), and a test module.

use std::process::Command;

/// Normalizes `fr_FR.utf8` into `fr_FR.UTF-8`; `None` for C, POSIX and
/// non-UTF-8 locales.
///
/// A locale name has the form `base.codeset@modifier`, the modifier being
/// optional (`ca_ES.utf8@valencia`). A name without a dot (`de_DE@euro`,
/// `C`) has no explicit codeset and is discarded.
pub fn normalize(raw: &str) -> Option<String> {
    let raw = raw.trim();
    // `split_once` returns an `Option`: `None` if there is no dot. The `?`
    // operator then returns `None` from the function; otherwise it unwraps
    // the `(base, rest)` pair.
    let (base, rest) = raw.split_once('.')?;
    // The `@…` modifier is split off the codeset. `match` examines both
    // possible shapes of the `Option` and turns them into a pair.
    let (codeset, modifier) = match rest.split_once('@') {
        Some((c, m)) => (c, Some(m)),
        None => (rest, None),
    };
    // Discard C and POSIX (minimal locales, with no language) and any
    // codeset other than UTF-8, whatever its case.
    if base == "C"
        || base == "POSIX"
        || !codeset.eq_ignore_ascii_case("utf8") && !codeset.eq_ignore_ascii_case("utf-8")
    {
        return None;
    }
    // Rebuild in the canonical `UTF-8` form, keeping the modifier.
    // `format!` builds a `String` like `printf`.
    Some(match modifier {
        Some(m) => format!("{base}.UTF-8@{m}"),
        None => format!("{base}.UTF-8"),
    })
}

/// Installed UTF-8 locales, sorted, without duplicates.
///
/// If `locale` cannot be found or fails, the list is simply empty: the
/// interface then shows an empty list rather than an error.
pub fn available() -> Vec<String> {
    // `output()` runs the command and waits for it to finish; it returns a
    // `Result`. `map` turns standard output into text (non-UTF-8 bytes are
    // replaced, hence `lossy`); `unwrap_or_default` gives "" on failure.
    // `|o| …` is a closure: an anonymous function.
    let out = Command::new("locale")
        .arg("-a")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    parse(&out)
}

/// Turns the raw output of `locale -a` (one locale per line) into a
/// normalized, sorted and deduplicated list.
///
/// Kept separate from [`available`] so it can be tested without running a
/// command. `filter_map` applies `normalize` to each line and keeps only
/// the `Some`s. Sorting comes before `dedup`, which only removes adjacent
/// duplicates: `fr_FR.utf8` and `fr_FR.UTF-8` become identical and adjacent.
pub fn parse(output: &str) -> Vec<String> {
    let mut v: Vec<String> = output.lines().filter_map(normalize).collect();
    v.sort();
    v.dedup();
    v
}

/// Unit tests. `#[cfg(test)]` only compiles this module for `cargo test`;
/// `use super::*` imports everything from the parent module.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks in a single input set: exclusion of C, POSIX and locales
    /// without a codeset, `utf8`/`UTF-8` unification (a single `fr_FR`
    /// entry), keeping the modifier, and sorting.
    #[test]
    fn normalizes_and_filters() {
        assert_eq!(
            parse("C\nC.utf8\nPOSIX\nfr_FR.utf8\nfr_FR.UTF-8\nen_US.utf8\nde_DE@euro\nca_ES.utf8@valencia\n"),
            ["ca_ES.UTF-8@valencia", "en_US.UTF-8", "fr_FR.UTF-8"]
        );
    }
}
