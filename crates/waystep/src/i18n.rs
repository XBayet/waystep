// SPDX-License-Identifier: GPL-3.0-or-later
//! Interface language and locale passed on to launched programs.
//!
//! The translations themselves live in the `waystep_i18n` crate. This module
//! connects it to the configuration: `apply` is called by `main` after the
//! configuration is loaded, and again on every reload (`ipc.rs`). `pub use`
//! re-exports `tr` (translation of a text) and `workspace_name`, so that the
//! other modules can write `crate::i18n::tr`.

use waystep_config::{Config, Language};
use waystep_i18n::Lang;
pub use waystep_i18n::{tr, workspace_name};

/// Exports the configured locale (LANG, LC_*) for programs launched
/// afterwards, then picks the interface language.
///
/// The compositor's environment variables are inherited by every program it
/// launches. In `Auto` mode, the language follows the configured locale,
/// then the environment, and English as a last resort.
pub fn apply(config: &Config) {
    for (var, value) in config.locale.variables() {
        std::env::set_var(var, value);
    }
    let lang = match config.language {
        Language::Fr => Lang::Fr,
        Language::En => Lang::En,
        Language::De => Lang::De,
        Language::It => Lang::It,
        Language::Es => Lang::Es,
        Language::Pt => Lang::Pt,
        Language::Auto => config
            .locale
            .lang
            .as_deref()
            .and_then(waystep_i18n::from_locale)
            .or_else(waystep_i18n::from_env)
            .unwrap_or(Lang::En),
    };
    waystep_i18n::set(lang);
}
