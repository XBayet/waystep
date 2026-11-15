// SPDX-License-Identifier: GPL-3.0-or-later
//! Locales disponibles (`locale -a`), en UTF-8.
//!
//! Une locale (`fr_FR.UTF-8`) fixe la langue et les conventions (dates,
//! nombres) des programmes. Ce module fournit la liste proposée par la page
//! « Langue » de `gui.rs` et par la commande `locales` de `cli.rs`. Seules
//! les locales UTF-8 sont retenues, et leurs graphies variées (`utf8`,
//! `UTF-8`) sont unifiées pour ne présenter qu'une entrée par locale.
//!
//! Notions Rust rencontrées : `Option` et l'opérateur `?` (sortie anticipée
//! quand une valeur manque), `match` sur un `Option`, la macro `format!`,
//! les itérateurs chaînés (`lines().filter_map(…)`), et un module de tests.

use std::process::Command;

/// Normalise `fr_FR.utf8` en `fr_FR.UTF-8` ; `None` pour C, POSIX et les
/// locales non UTF-8.
///
/// Le nom d'une locale a la forme `base.jeu_de_caractères@modificateur`, le
/// modificateur étant facultatif (`ca_ES.utf8@valencia`). Un nom sans point
/// (`de_DE@euro`, `C`) n'a pas de jeu de caractères explicite et est écarté.
pub fn normalize(raw: &str) -> Option<String> {
    let raw = raw.trim();
    // `split_once` renvoie un `Option` : `None` s'il n'y a pas de point.
    // L'opérateur `?` fait alors sortir la fonction avec `None` ; sinon il
    // déballe la paire `(base, reste)`.
    let (base, rest) = raw.split_once('.')?;
    // Le modificateur `@…` est séparé du jeu de caractères. `match` examine
    // les deux formes possibles de l'`Option` et en tire un couple.
    let (codeset, modifier) = match rest.split_once('@') {
        Some((c, m)) => (c, Some(m)),
        None => (rest, None),
    };
    // On écarte C et POSIX (locales minimales, sans langue) et tout jeu de
    // caractères autre qu'UTF-8, quelle qu'en soit la casse.
    if base == "C"
        || base == "POSIX"
        || !codeset.eq_ignore_ascii_case("utf8") && !codeset.eq_ignore_ascii_case("utf-8")
    {
        return None;
    }
    // Reconstruction sous la forme canonique `UTF-8`, en conservant le
    // modificateur. `format!` construit une `String` comme `printf`.
    Some(match modifier {
        Some(m) => format!("{base}.UTF-8@{m}"),
        None => format!("{base}.UTF-8"),
    })
}

/// Locales UTF-8 installées, triées, sans doublon.
///
/// Si `locale` est introuvable ou échoue, la liste est simplement vide :
/// l'interface affiche alors une liste vide plutôt qu'une erreur.
pub fn available() -> Vec<String> {
    // `output()` lance la commande et attend sa fin ; il renvoie un `Result`.
    // `map` convertit la sortie standard en texte (les octets non UTF-8 sont
    // remplacés, d'où `lossy`) ; `unwrap_or_default` donne "" en cas d'échec.
    // `|o| …` est une fermeture (closure) : une fonction anonyme.
    let out = Command::new("locale")
        .arg("-a")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    parse(&out)
}

/// Transforme la sortie brute de `locale -a` (une locale par ligne) en liste
/// normalisée, triée et dédoublonnée.
///
/// Séparée de [`available`] pour être testable sans lancer de commande.
/// `filter_map` applique `normalize` à chaque ligne et ne garde que les
/// `Some`. Le tri précède `dedup`, qui ne retire que les doublons voisins :
/// `fr_FR.utf8` et `fr_FR.UTF-8` deviennent identiques et adjacents.
pub fn parse(output: &str) -> Vec<String> {
    let mut v: Vec<String> = output.lines().filter_map(normalize).collect();
    v.sort();
    v.dedup();
    v
}

/// Tests unitaires. `#[cfg(test)]` n'inclut ce module que lors de
/// `cargo test` ; `use super::*` importe tout le module parent.
#[cfg(test)]
mod tests {
    use super::*;

    /// Vérifie en un seul jeu d'entrée : l'exclusion de C, POSIX et des
    /// locales sans jeu de caractères, l'unification `utf8`/`UTF-8` (une
    /// seule entrée `fr_FR`), la conservation du modificateur et le tri.
    #[test]
    fn normalizes_and_filters() {
        assert_eq!(
            parse("C\nC.utf8\nPOSIX\nfr_FR.utf8\nfr_FR.UTF-8\nen_US.utf8\nde_DE@euro\nca_ES.utf8@valencia\n"),
            ["ca_ES.UTF-8@valencia", "en_US.UTF-8", "fr_FR.UTF-8"]
        );
    }
}
