// SPDX-License-Identifier: GPL-3.0-or-later
//! Locales disponibles (`locale -a`), en UTF-8.

use std::process::Command;

/// Normalise `fr_FR.utf8` en `fr_FR.UTF-8` ; `None` pour C, POSIX et les
/// locales non UTF-8.
pub fn normalize(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let (base, rest) = raw.split_once('.')?;
    let (codeset, modifier) = match rest.split_once('@') {
        Some((c, m)) => (c, Some(m)),
        None => (rest, None),
    };
    if base == "C"
        || base == "POSIX"
        || !codeset.eq_ignore_ascii_case("utf8") && !codeset.eq_ignore_ascii_case("utf-8")
    {
        return None;
    }
    Some(match modifier {
        Some(m) => format!("{base}.UTF-8@{m}"),
        None => format!("{base}.UTF-8"),
    })
}

/// Locales UTF-8 installées, triées, sans doublon.
pub fn available() -> Vec<String> {
    let out = Command::new("locale")
        .arg("-a")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    parse(&out)
}

pub fn parse(output: &str) -> Vec<String> {
    let mut v: Vec<String> = output.lines().filter_map(normalize).collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_filters() {
        assert_eq!(
            parse("C\nC.utf8\nPOSIX\nfr_FR.utf8\nfr_FR.UTF-8\nen_US.utf8\nde_DE@euro\nca_ES.utf8@valencia\n"),
            ["ca_ES.UTF-8@valencia", "en_US.UTF-8", "fr_FR.UTF-8"]
        );
    }
}
