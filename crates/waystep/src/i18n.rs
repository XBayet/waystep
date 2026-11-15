// SPDX-License-Identifier: GPL-3.0-or-later
//! Langue de l'interface et locale transmise aux programmes lancés.
//!
//! Les traductions elles-mêmes sont dans la crate `waystep_i18n`. Ce module
//! fait le lien avec la configuration : `apply` est appelée par `main` après
//! le chargement de la configuration, et de nouveau à chaque rechargement
//! (`ipc.rs`). `pub use` réexporte `tr` (traduction d'un texte) et
//! `workspace_name`, pour que les autres modules écrivent `crate::i18n::tr`.

use waystep_config::{Config, Language};
use waystep_i18n::Lang;
pub use waystep_i18n::{tr, workspace_name};

/// Exporte la locale configurée (LANG, LC_*) pour les programmes lancés
/// ensuite, puis choisit la langue de l'interface.
///
/// Les variables d'environnement du compositeur sont héritées par chaque
/// programme qu'il lance. En mode `Auto`, la langue suit la locale
/// configurée, puis l'environnement, et à défaut le français.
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
            .unwrap_or(Lang::Fr),
    };
    waystep_i18n::set(lang);
}
