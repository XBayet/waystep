// SPDX-License-Identifier: GPL-3.0-or-later
//! Raccourcis clavier : compilation des noms de touches de la configuration
//! en keysyms XKB, puis correspondance avec les événements clavier.
//!
//! # Place dans l'ensemble
//!
//! La configuration (`waystep_config`) décrit les raccourcis par des noms
//! (`Mod4+Return`, `Alt+Tab`). Au démarrage et à chaque rechargement, ces
//! noms sont résolus une fois pour toutes (`compile`) et rangés dans
//! `Waystep::binds`. À chaque appui de touche, le filtre clavier de
//! `input.rs` appelle `find` : si une action correspond, la touche est
//! interceptée et n'atteint pas le client.
//!
//! # Notions
//!
//! - *XKB* : bibliothèque de clavier de X11 et Wayland. Elle traduit le code
//!   physique d'une touche (*keycode*) en *keysym*, le symbole produit
//!   (`q`, `Return`, `F1`) selon la disposition (azerty, qwerty…).
//! - `filter_map` : transforme chaque élément et ne garde que les `Some`.
//! - `then_some` : `condition.then_some(v)` vaut `Some(v)` si la condition
//!   est vraie, `None` sinon.

use smithay::input::keyboard::{xkb, Keysym, ModifiersState};
use waystep_config::{Action, Bind, Modifiers};

/// Raccourci prêt à être comparé aux événements clavier.
#[derive(Debug, Clone)]
pub struct CompiledBind {
    /// Modificateurs exigés (Logo, Ctrl, Alt, Maj), ni plus ni moins.
    pub mods: Modifiers,
    /// Touche, déjà résolue en keysym.
    pub sym: Keysym,
    /// Ce que fait le raccourci (lancer, fermer, changer de bureau…).
    pub action: Action,
}

/// Convertit les raccourcis de la configuration ; ignore (avec un avertissement)
/// ceux dont la touche est inconnue de XKB.
pub fn compile(binds: &[Bind]) -> Vec<CompiledBind> {
    binds
        .iter()
        .filter_map(|b| match keysym(&b.key) {
            Some(sym) => Some(CompiledBind {
                mods: b.mods,
                sym,
                action: b.action.clone(),
            }),
            None => {
                tracing::warn!(key = %b.key, "touche inconnue de XKB, raccourci ignoré");
                None
            }
        })
        .collect()
}

/// Résout un nom de touche. Les lettres sont ramenées en minuscules, car la
/// comparaison se fait sur le keysym brut (niveau 0) de la disposition latine.
///
/// Trois essais successifs : le nom en minuscules, le nom tel quel (pour
/// des noms comme `Return` dont la minuscule n'existe pas), puis une
/// recherche insensible à la casse.
fn keysym(name: &str) -> Option<Keysym> {
    let lower = xkb::keysym_from_name(&name.to_lowercase(), xkb::KEYSYM_NO_FLAGS);
    if lower.raw() != xkb::keysyms::KEY_NoSymbol {
        return Some(lower);
    }
    let exact = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
    if exact.raw() != xkb::keysyms::KEY_NoSymbol {
        return Some(exact);
    }
    let any = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
    (any.raw() != xkb::keysyms::KEY_NoSymbol).then_some(any)
}

/// Égalité exacte des quatre modificateurs : `Alt+Tab` ne se déclenche pas
/// avec `Ctrl+Alt+Tab`. Verr. Maj et Verr. Num sont ignorés.
fn same_mods(want: Modifiers, have: &ModifiersState) -> bool {
    want.logo == have.logo
        && want.ctrl == have.ctrl
        && want.alt == have.alt
        && want.shift == have.shift
}

/// Cherche l'action correspondant à une touche pressée.
///
/// `sym` est le keysym brut de la touche (`None` s'il n'y en a pas) ; le
/// premier raccourci qui correspond l'emporte. L'action est clonée, car la
/// liste des raccourcis reste propriétaire de l'original.
pub fn find(binds: &[CompiledBind], mods: &ModifiersState, sym: Option<Keysym>) -> Option<Action> {
    let sym = sym?;
    binds
        .iter()
        .find(|b| b.sym == sym && same_mods(b.mods, mods))
        .map(|b| b.action.clone())
}

// Tests : les raccourcis par défaut doivent tous se résoudre, et les noms de
// lettres en majuscules donner la même touche qu'en minuscules.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_binds_compile() {
        let config = waystep_config::Config::default();
        let compiled = compile(&config.binds);
        assert_eq!(compiled.len(), config.binds.len());
    }

    #[test]
    fn letters_resolve_to_lowercase() {
        assert_eq!(keysym("Q").unwrap().raw(), xkb::keysyms::KEY_q);
        assert_eq!(keysym("Return").unwrap().raw(), xkb::keysyms::KEY_Return);
        assert!(keysym("NotAKey").is_none());
    }
}
