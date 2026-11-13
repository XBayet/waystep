// SPDX-License-Identifier: GPL-3.0-or-later
//! Traductions de l'interface de Waystep. Le français est la langue source :
//! `tr("Fenêtres")` rend « Windows » quand l'anglais est choisi, et le texte
//! d'origine pour toute chaîne inconnue (libellés de l'utilisateur…).

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Fr,
    }
}

/// Langue d'après une locale (`fr_FR.UTF-8`, `en_GB`…) : français pour
/// `fr*`, anglais pour toute autre langue ; `None` si la locale est vide
/// ou neutre (C, POSIX).
pub fn from_locale(locale: &str) -> Option<Lang> {
    let l = locale.trim();
    if l.is_empty() || l == "C" || l.starts_with("C.") || l == "POSIX" {
        return None;
    }
    Some(if l.starts_with("fr") {
        Lang::Fr
    } else {
        Lang::En
    })
}

/// Langue des messages de l'environnement (LC_ALL, LC_MESSAGES, LANG).
pub fn from_env() -> Option<Lang> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .and_then(|v| from_locale(&v))
}

/// Traduction d'un texte français de l'interface.
pub fn tr(fr: &str) -> &str {
    match current() {
        Lang::Fr => fr,
        Lang::En => english(fr).unwrap_or(fr),
    }
}

/// Nom d'un bureau : les noms par défaut (« Bureau 3 ») suivent la langue.
pub fn workspace_name(name: &str) -> String {
    match (current(), name.strip_prefix("Bureau ")) {
        (Lang::En, Some(n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
            format!("Desktop {n}")
        }
        _ => name.to_owned(),
    }
}

/// Table français → anglais.
const TABLE: &[(&str, &str)] = &[
    // Menus du compositeur
    ("Terminal", "Terminal"),
    ("Applications", "Applications"),
    ("Aucune application", "No applications"),
    ("Fenêtres", "Windows"),
    ("Fenêtre", "Window"),
    ("Aucune fenêtre", "No windows"),
    ("(sans titre)", "(untitled)"),
    ("(miniaturisée)", "(miniaturized)"),
    ("Bureaux", "Workspaces"),
    ("Session", "Session"),
    ("Quitter Waystep", "Exit Waystep"),
    ("Maximiser", "Maximize"),
    ("Restaurer", "Unmaximize"),
    ("Plein écran", "Fullscreen"),
    ("Quitter le plein écran", "Leave fullscreen"),
    ("Miniaturiser", "Miniaturize"),
    ("Enrouler", "Shade"),
    ("Dérouler", "Unshade"),
    ("Déplacer vers", "Move to"),
    ("Ancrer", "Snap"),
    ("Moitié gauche", "Left half"),
    ("Moitié droite", "Right half"),
    ("Moitié haute", "Top half"),
    ("Moitié basse", "Bottom half"),
    ("Quart haut gauche", "Top-left quarter"),
    ("Quart haut droit", "Top-right quarter"),
    ("Quart bas gauche", "Bottom-left quarter"),
    ("Quart bas droit", "Bottom-right quarter"),
    ("Libérer", "Unsnap"),
    ("Fermer", "Close"),
    ("Tuer l'application", "Kill application"),
    ("Préférences", "Preferences"),
    // Catégories d'applications
    ("Multimédia", "Multimedia"),
    ("Développement", "Development"),
    ("Éducation", "Education"),
    ("Jeux", "Games"),
    ("Graphisme", "Graphics"),
    ("Internet", "Internet"),
    ("Bureautique", "Office"),
    ("Sciences", "Science"),
    ("Réglages", "Settings"),
    ("Système", "System"),
    ("Accessoires", "Accessories"),
    ("Autres", "Other"),
    // Outil de préférences
    ("Préférences de Waystep", "Waystep Preferences"),
    ("Écrans", "Displays"),
    ("Clavier", "Keyboard"),
    ("Langue et région", "Language & Region"),
    ("Imprimantes", "Printers"),
    ("Bureaux et fenêtres", "Workspaces & Windows"),
    ("Appliquer", "Apply"),
    ("Enregistrer", "Save"),
    ("Annuler", "Revert"),
    ("Résolution", "Resolution"),
    ("Rotation", "Rotation"),
    ("Échelle", "Scale"),
    ("Position", "Position"),
    ("Paysage", "Landscape"),
    ("Portrait", "Portrait"),
    ("Paysage retourné", "Landscape (flipped)"),
    ("Portrait retourné", "Portrait (flipped)"),
    ("Disposition", "Layout"),
    ("Variante", "Variant"),
    ("Options XKB", "XKB options"),
    ("Délai de répétition (ms)", "Repeat delay (ms)"),
    ("Vitesse de répétition (/s)", "Repeat rate (/s)"),
    ("Zone d'essai", "Test area"),
    ("Langue de Waystep", "Waystep language"),
    ("Automatique (d'après la locale)", "Automatic (from locale)"),
    ("Locale de session", "Session locale"),
    ("Langue des applications", "Applications language"),
    ("Dates et heures", "Dates and times"),
    ("Nombres", "Numbers"),
    ("Monnaie", "Currency"),
    ("Papier", "Paper"),
    ("Unités de mesure", "Measurement units"),
    ("Identique à la langue", "Same as language"),
    ("Imprimante par défaut", "Default printer"),
    ("Définir par défaut", "Set as default"),
    ("Page de test", "Test page"),
    ("Ajouter ou gérer…", "Add or manage…"),
    ("Actualiser", "Refresh"),
    ("Aucune imprimante", "No printers"),
    ("CUPS n'est pas installé", "CUPS is not installed"),
    ("Noms des bureaux", "Workspace names"),
    ("Ajouter un bureau", "Add workspace"),
    ("Retirer le dernier", "Remove last"),
    ("Placement des nouvelles fenêtres", "New window placement"),
    ("Intelligent", "Smart"),
    ("En cascade", "Cascade"),
    ("Centré", "Centered"),
    ("Enregistré et appliqué", "Saved and applied"),
    ("Appliqué (non enregistré)", "Applied (not saved)"),
    ("Waystep ne répond pas", "Waystep is not responding"),
];

fn english(fr: &str) -> Option<&'static str> {
    TABLE.iter().find(|(f, _)| *f == fr).map(|(_, e)| *e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_no_duplicates() {
        let mut keys: Vec<_> = TABLE.iter().map(|(f, _)| *f).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    #[test]
    fn translate_and_fallback() {
        set(Lang::En);
        assert_eq!(tr("Fenêtres"), "Windows");
        assert_eq!(tr("Mon libellé"), "Mon libellé");
        assert_eq!(workspace_name("Bureau 3"), "Desktop 3");
        assert_eq!(workspace_name("Web"), "Web");
        set(Lang::Fr);
        assert_eq!(tr("Fenêtres"), "Fenêtres");
        assert_eq!(workspace_name("Bureau 3"), "Bureau 3");
    }

    #[test]
    fn locales() {
        assert_eq!(from_locale("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(from_locale("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(from_locale("de_DE"), Some(Lang::En));
        assert_eq!(from_locale("C.UTF-8"), None);
        assert_eq!(from_locale(""), None);
    }
}
