// SPDX-License-Identifier: GPL-3.0-or-later
//! Raccourcis clavier : compilation des noms de touches de la configuration
//! en keysyms XKB, puis correspondance avec les événements clavier.

use smithay::input::keyboard::{xkb, Keysym, ModifiersState};
use waystep_config::{Action, Bind, Modifiers};

/// Raccourci prêt à être comparé aux événements clavier.
#[derive(Debug, Clone)]
pub struct CompiledBind {
    pub mods: Modifiers,
    pub sym: Keysym,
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

fn same_mods(want: Modifiers, have: &ModifiersState) -> bool {
    want.logo == have.logo
        && want.ctrl == have.ctrl
        && want.alt == have.alt
        && want.shift == have.shift
}

/// Cherche l'action correspondant à une touche pressée.
pub fn find(binds: &[CompiledBind], mods: &ModifiersState, sym: Option<Keysym>) -> Option<Action> {
    let sym = sym?;
    binds
        .iter()
        .find(|b| b.sym == sym && same_mods(b.mods, mods))
        .map(|b| b.action.clone())
}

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
