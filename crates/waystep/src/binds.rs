// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard shortcuts: compiling the configuration's key names into XKB
//! keysyms, then matching them against keyboard events.
//!
//! # Place in the whole
//!
//! The configuration (`waystep_config`) describes shortcuts by name
//! (`Mod4+Return`, `Alt+Tab`). At startup and on every reload, these names
//! are resolved once and for all (`compile`) and stored in
//! `Waystep::binds`. On every key press, the keyboard filter in `input.rs`
//! calls `find`: if an action matches, the key is intercepted and does not
//! reach the client.
//!
//! # Notions
//!
//! - *XKB*: the keyboard library of X11 and Wayland. It translates the
//!   physical code of a key (*keycode*) into a *keysym*, the symbol produced
//!   (`q`, `Return`, `F1`) according to the layout (azerty, qwerty…).
//! - `filter_map`: transforms each element and keeps only the `Some`s.
//! - `then_some`: `condition.then_some(v)` is `Some(v)` if the condition is
//!   true, `None` otherwise.

use smithay::input::keyboard::{xkb, Keysym, ModifiersState};
use waystep_config::{Action, Bind, Modifiers};

/// Shortcut ready to be compared with keyboard events.
#[derive(Debug, Clone)]
pub struct CompiledBind {
    /// Required modifiers (Logo, Ctrl, Alt, Shift), no more, no less.
    pub mods: Modifiers,
    /// Key, already resolved into a keysym.
    pub sym: Keysym,
    /// What the shortcut does (launch, close, switch workspace…).
    pub action: Action,
}

/// Converts the configuration's shortcuts; ignores (with a warning) those
/// whose key is unknown to XKB.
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

/// Resolves a key name. Letters are lowercased, because the comparison is
/// done on the raw keysym (level 0) of the Latin layout.
///
/// Three successive attempts: the lowercase name, the name as is (for names
/// such as `Return` whose lowercase form does not exist), then a
/// case-insensitive lookup.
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

/// Exact equality of the four modifiers: `Alt+Tab` does not fire with
/// `Ctrl+Alt+Tab`. Caps Lock and Num Lock are ignored.
fn same_mods(want: Modifiers, have: &ModifiersState) -> bool {
    want.logo == have.logo
        && want.ctrl == have.ctrl
        && want.alt == have.alt
        && want.shift == have.shift
}

/// Looks up the action matching a pressed key.
///
/// `sym` is the key's raw keysym (`None` if there is none); the first
/// matching shortcut wins. The action is cloned, because the shortcut list
/// remains the owner of the original.
pub fn find(binds: &[CompiledBind], mods: &ModifiersState, sym: Option<Keysym>) -> Option<Action> {
    let sym = sym?;
    binds
        .iter()
        .find(|b| b.sym == sym && same_mods(b.mods, mods))
        .map(|b| b.action.clone())
}

// Tests: the default shortcuts must all resolve, and uppercase letter names
// must give the same key as lowercase ones.
#[cfg(test)]
mod tests {
    use super::*;

    /// Every shortcut of the default configuration compiles.
    #[test]
    fn default_binds_compile() {
        let config = waystep_config::Config::default();
        let compiled = compile(&config.binds);
        assert_eq!(compiled.len(), config.binds.len());
    }

    /// An uppercase letter resolves to its lowercase keysym; special names
    /// resolve as is; unknown names give `None`.
    #[test]
    fn letters_resolve_to_lowercase() {
        assert_eq!(keysym("Q").unwrap().raw(), xkb::keysyms::KEY_q);
        assert_eq!(keysym("Return").unwrap().raw(), xkb::keysyms::KEY_Return);
        assert!(keysym("NotAKey").is_none());
    }
}
