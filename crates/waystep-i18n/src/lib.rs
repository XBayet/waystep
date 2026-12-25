// SPDX-License-Identifier: GPL-3.0-or-later
//! Translations of Waystep's user interface. English is the source
//! language: `tr("Windows")` returns "Fenêtres", "Fenster", "Finestre",
//! "Ventanas" or "Janelas" depending on the chosen language, and the
//! original text for any unknown string (user labels…).
//!
//! # Role in the whole
//!
//! Waystep's code writes its texts directly in English and passes them
//! through [`tr`] when displaying them. There are no external translation
//! files: all translations live in the `TABLE` table, compiled into the
//! executable. The compositor (module `i18n` of the `waystep` crate) and
//! `waystep-prefs` choose the language at startup (and the compositor on
//! every configuration reload) with [`set`]: either the language forced by
//! the configuration, or the one derived from the locale ([`from_locale`],
//! [`from_env`]), English by default.
//!
//! Texts written by earlier versions, whose source language was French
//! (menu labels and workspace names saved in a configuration), are still
//! recognized: [`tr`] also looks them up in the French column.
//!
//! # Rust notions met here
//!
//! - **Atomic global variable**: the current language is stored in a
//!   `static` of type `AtomicU8`. Rust forbids modifying an ordinary global
//!   variable without `unsafe`, since several threads could access it at the
//!   same time; an atomic type makes these reads and writes safe without a
//!   lock.
//! - **Converting an `enum` to an integer** (`lang as u8`): each variant of
//!   an `enum` without data has a number, assigned in declaration order
//!   starting from 0.
//! - **Lifetime elision**: `fn tr(text: &str) -> &str` does not spell out a
//!   lifetime; the compiler assumes the result may live as long as the
//!   argument. That holds here: the function returns either the argument or
//!   a `'static` text from the table, which lives longer.
//! - **`Mutex`** (in the tests): mutual exclusion lock; only one thread at a
//!   time can hold the lock, the others wait.

use std::sync::atomic::{AtomicU8, Ordering};

/// Interface languages. `En` is the source language: its texts are the
/// keys of the table and do not need to be translated there.
///
/// The order of the variants matters: it fixes the number stored by [`set`]
/// and read back by [`current`] (0, the default, is English).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Fr,
    De,
    It,
    Es,
    Pt,
}

impl Lang {
    /// Translation column in the table (0: French…), `None` for the source
    /// language.
    fn column(self) -> Option<usize> {
        match self {
            Lang::En => None,
            Lang::Fr => Some(0),
            Lang::De => Some(1),
            Lang::It => Some(2),
            Lang::Es => Some(3),
            Lang::Pt => Some(4),
        }
    }
}

/// Current language, as the number of the [`Lang`] variant (0: English).
/// Global to the program: every call to [`tr`] uses it.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Changes the interface language for the whole program.
///
/// `Ordering::Relaxed`: no ordering guarantee with respect to other memory
/// accesses is requested; only the value of the language itself matters.
/// Texts already displayed are not retranslated: it is up to the caller to
/// redraw them.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Current language. An unknown number (impossible when going through
/// [`set`]) falls back to English.
pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::Fr,
        2 => Lang::De,
        3 => Lang::It,
        4 => Lang::Es,
        5 => Lang::Pt,
        _ => Lang::En,
    }
}

/// Language from a locale (`fr_FR.UTF-8`, `de_DE`…): two-letter prefix,
/// case-insensitive; English for any unknown language; `None` if the locale
/// is empty or neutral (C, POSIX).
///
/// Only the language code matters: the region (`_BR`), the encoding
/// (`.UTF-8`) and the modifier (`@euro`) are ignored. `get(..2)` returns
/// `None` if the string is shorter than two bytes, instead of raising an
/// error as direct indexing `l[..2]` would.
pub fn from_locale(locale: &str) -> Option<Lang> {
    let l = locale.trim();
    if l.is_empty() || l == "C" || l.starts_with("C.") || l == "POSIX" {
        return None;
    }
    let prefix = l
        .get(..2)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    Some(match prefix.as_str() {
        "fr" => Lang::Fr,
        "de" => Lang::De,
        "it" => Lang::It,
        "es" => Lang::Es,
        "pt" => Lang::Pt,
        _ => Lang::En,
    })
}

/// Message language from the environment (LC_ALL, LC_MESSAGES, LANG).
///
/// The variables are checked in POSIX priority order: the first one that is
/// set and non-empty decides, even if it names a neutral locale (`C`), in
/// which case the result is `None`.
pub fn from_env() -> Option<Lang> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .and_then(|v| from_locale(&v))
}

/// Translation of an English interface text.
///
/// The row whose key is exactly `text` is looked up; failing that, the row
/// whose *French* cell is `text` (a label saved by an earlier, French-source
/// version). A text missing from the table (a workspace name or a label
/// chosen by the user, for example) is returned as is. An empty cell falls
/// back to English. The lookup scans the whole table, which stays fast for
/// a few hundred rows.
pub fn tr(text: &str) -> &str {
    translate(text, current()).unwrap_or(text)
}

/// Looks up the translation of `text` in `lang`; `None` if the text is not
/// in the table (as an English key or a French cell).
fn translate(text: &str, lang: Lang) -> Option<&'static str> {
    let (key, row) = TABLE
        .iter()
        .find(|(k, _)| *k == text)
        .or_else(|| TABLE.iter().find(|(_, r)| r[0] == text))?;
    let Some(col) = lang.column() else {
        return Some(key);
    };
    let cell = row[col];
    Some(if cell.is_empty() { key } else { cell })
}

/// Default name of workspace `n` (counted from 1): "Workspace 3" — the
/// form [`workspace_name`] translates.
pub fn default_workspace_name(n: usize) -> String {
    format!("Workspace {n}")
}

/// Name of a workspace: the default names ("Workspace 3") follow the
/// language.
///
/// Only names of the exact form "Workspace" + space + digits are
/// translated (and "Bureau" + digits, the default of earlier, French-source
/// versions); a name chosen by the user ("Web") is returned as is. The
/// number does not go through the table, hence a dedicated function rather
/// than a call to [`tr`]. `let ... else` leaves the function when the
/// pattern does not match.
pub fn workspace_name(name: &str) -> String {
    let Some(n) = name
        .strip_prefix("Workspace ")
        .or_else(|| name.strip_prefix("Bureau "))
    else {
        return name.to_owned();
    };
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
        return name.to_owned();
    }
    match current() {
        Lang::En => format!("Workspace {n}"),
        Lang::Fr => format!("Bureau {n}"),
        Lang::De => format!("Arbeitsfläche {n}"),
        Lang::It => format!("Scrivania {n}"),
        Lang::Es => format!("Escritorio {n}"),
        Lang::Pt => format!("Área de trabalho {n}"),
    }
}

/// Translations of an English text: [French, German, Italian, Spanish,
/// Portuguese]. English, the source language, is the key.
type Row = (&'static str, [&'static str; 5]);

/// Translation table, grouped by topic (compositor menus, application
/// categories, preferences tool…).
///
/// Each row maps an English text, exactly as written in the code calling
/// [`tr`], to its five translations in the order of [`Row`]. To add a
/// translatable text, add a row here with the very same key (punctuation
/// and capitalization included); the tests check that no key appears twice
/// and that the French cell is filled in (an empty cell in another
/// language falls back to English).
///
/// `&[Row]` is a slice: the length does not have to be written in the type,
/// unlike an array `[Row; N]`. Being a `const`, the table is fully built at
/// compile time.
const TABLE: &[Row] = &[
    (
        "Hibernate",
        [
            "Mettre en hibernation",
            "Ruhezustand",
            "Iberna",
            "Hibernar",
            "Hibernar",
        ],
    ),
    (
        "Hibernate the computer",
        [
            "Mettre l'ordinateur en hibernation",
            "Computer in den Ruhezustand versetzen",
            "Ibernare il computer",
            "Hibernar el equipo",
            "Hibernar o computador",
        ],
    ),
    (
        "Suspend the computer",
        [
            "Mettre l'ordinateur en veille",
            "Computer in Bereitschaft versetzen",
            "Sospendere il computer",
            "Suspender el equipo",
            "Suspender o computador",
        ],
    ),
    (
        "Reboot the computer",
        [
            "Redémarrer l'ordinateur",
            "Computer neu starten",
            "Riavviare il computer",
            "Reiniciar el equipo",
            "Reiniciar o computador",
        ],
    ),
    (
        "Shut down the computer",
        [
            "Éteindre l'ordinateur",
            "Computer ausschalten",
            "Spegnere il computer",
            "Apagar el equipo",
            "Desligar o computador",
        ],
    ),
    (
        "Power",
        [
            "Alimentation",
            "Energie",
            "Alimentazione",
            "Energía",
            "Energia",
        ],
    ),
    (
        "Suspend",
        [
            "Mettre en veille",
            "Bereitschaft",
            "Sospendi",
            "Suspender",
            "Suspender",
        ],
    ),
    (
        "Reboot",
        [
            "Redémarrer",
            "Neu starten",
            "Riavvia",
            "Reiniciar",
            "Reiniciar",
        ],
    ),
    (
        "Shut Down",
        [
            "Éteindre",
            "Ausschalten",
            "Spegni",
            "Apagar",
            "Desligar",
        ],
    ),
    (
        "Reboot the computer?",
        [
            "Redémarrer l'ordinateur ?",
            "Computer neu starten?",
            "Riavviare il computer?",
            "¿Reiniciar el equipo?",
            "Reiniciar o computador?",
        ],
    ),
    (
        "Shut down the computer?",
        [
            "Éteindre l'ordinateur ?",
            "Computer ausschalten?",
            "Spegnere il computer?",
            "¿Apagar el equipo?",
            "Desligar o computador?",
        ],
    ),
    (
        "Reboot now",
        [
            "Redémarrer maintenant",
            "Jetzt neu starten",
            "Riavvia ora",
            "Reiniciar ahora",
            "Reiniciar agora",
        ],
    ),
    (
        "Shut down now",
        [
            "Éteindre maintenant",
            "Jetzt ausschalten",
            "Spegni ora",
            "Apagar ahora",
            "Desligar agora",
        ],
    ),
    (
        "Icons in menus",
        [
            "Icônes dans les menus",
            "Symbole in Menüs",
            "Icone nei menu",
            "Iconos en los menús",
            "Ícones nos menus",
        ],
    ),
    (
        "Application icons in front of the Applications, Windows and launch entries.",
        [
            "Icônes des applications devant les entrées Applications, Fenêtres et de lancement.",
            "Programmsymbole vor den Einträgen von Anwendungen, Fenstern und Startbefehlen.",
            "Icone delle applicazioni davanti alle voci Applicazioni, Finestre e di avvio.",
            "Iconos de las aplicaciones delante de las entradas Aplicaciones, Ventanas y de inicio.",
            "Ícones das aplicações à frente das entradas Aplicações, Janelas e de arranque.",
        ],
    ),
    (
        "Move up",
        [
            "Monter",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Move down",
        [
            "Descendre",
            "",
            "",
            "",
            "",
        ],
    ),
    // Compositor menus
    (
        "Terminal",
        [
            "Terminal",
            "Terminal",
            "Terminale",
            "Terminal",
            "Terminal",
        ],
    ),
    (
        "Applications",
        [
            "Applications",
            "Anwendungen",
            "Applicazioni",
            "Aplicaciones",
            "Aplicações",
        ],
    ),
    (
        "No applications",
        [
            "Aucune application",
            "Keine Anwendungen",
            "Nessuna applicazione",
            "Ninguna aplicación",
            "Nenhuma aplicação",
        ],
    ),
    (
        "Windows",
        [
            "Fenêtres",
            "Fenster",
            "Finestre",
            "Ventanas",
            "Janelas",
        ],
    ),
    (
        "Window",
        [
            "Fenêtre",
            "Fenster",
            "Finestra",
            "Ventana",
            "Janela",
        ],
    ),
    (
        "No windows",
        [
            "Aucune fenêtre",
            "Keine Fenster",
            "Nessuna finestra",
            "Ninguna ventana",
            "Nenhuma janela",
        ],
    ),
    (
        "(untitled)",
        [
            "(sans titre)",
            "(unbenannt)",
            "(senza titolo)",
            "(sin título)",
            "(sem título)",
        ],
    ),
    (
        "(miniaturized)",
        [
            "(miniaturisée)",
            "(miniaturisiert)",
            "(miniaturizzata)",
            "(miniaturizada)",
            "(miniaturizada)",
        ],
    ),
    (
        "Workspaces",
        [
            "Bureaux",
            "Arbeitsflächen",
            "Aree di lavoro",
            "Escritorios",
            "Áreas de trabalho",
        ],
    ),
    (
        "Session",
        [
            "Session",
            "Sitzung",
            "Sessione",
            "Sesión",
            "Sessão",
        ],
    ),
    (
        "Exit Waystep",
        [
            "Quitter Waystep",
            "Waystep beenden",
            "Esci da Waystep",
            "Salir de Waystep",
            "Sair do Waystep",
        ],
    ),
    (
        "Maximize",
        [
            "Maximiser",
            "Maximieren",
            "Ingrandisci",
            "Maximizar",
            "Maximizar",
        ],
    ),
    (
        "Unmaximize",
        [
            "Restaurer",
            "Wiederherstellen",
            "Ripristina",
            "Restaurar",
            "Restaurar",
        ],
    ),
    (
        "Fullscreen",
        [
            "Plein écran",
            "Vollbild",
            "Schermo intero",
            "Pantalla completa",
            "Ecrã inteiro",
        ],
    ),
    (
        "Leave fullscreen",
        [
            "Quitter le plein écran",
            "Vollbild verlassen",
            "Esci da schermo intero",
            "Salir de pantalla completa",
            "Sair do ecrã inteiro",
        ],
    ),
    (
        "Miniaturize",
        [
            "Miniaturiser",
            "Miniaturisieren",
            "Miniaturizza",
            "Miniaturizar",
            "Miniaturizar",
        ],
    ),
    (
        "Shade",
        [
            "Enrouler",
            "Einrollen",
            "Arrotola",
            "Enrollar",
            "Enrolar",
        ],
    ),
    (
        "Unshade",
        [
            "Dérouler",
            "Ausrollen",
            "Srotola",
            "Desenrollar",
            "Desenrolar",
        ],
    ),
    (
        "Move to",
        [
            "Déplacer vers",
            "Verschieben nach",
            "Sposta in",
            "Mover a",
            "Mover para",
        ],
    ),
    (
        "Snap",
        [
            "Ancrer",
            "Einrasten",
            "Aggancia",
            "Anclar",
            "Ancorar",
        ],
    ),
    (
        "Left half",
        [
            "Moitié gauche",
            "Linke Hälfte",
            "Metà sinistra",
            "Mitad izquierda",
            "Metade esquerda",
        ],
    ),
    (
        "Right half",
        [
            "Moitié droite",
            "Rechte Hälfte",
            "Metà destra",
            "Mitad derecha",
            "Metade direita",
        ],
    ),
    (
        "Top half",
        [
            "Moitié haute",
            "Obere Hälfte",
            "Metà superiore",
            "Mitad superior",
            "Metade superior",
        ],
    ),
    (
        "Bottom half",
        [
            "Moitié basse",
            "Untere Hälfte",
            "Metà inferiore",
            "Mitad inferior",
            "Metade inferior",
        ],
    ),
    (
        "Top-left quarter",
        [
            "Quart haut gauche",
            "Oben links",
            "Quarto in alto a sinistra",
            "Cuarto superior izquierdo",
            "Quarto superior esquerdo",
        ],
    ),
    (
        "Top-right quarter",
        [
            "Quart haut droit",
            "Oben rechts",
            "Quarto in alto a destra",
            "Cuarto superior derecho",
            "Quarto superior direito",
        ],
    ),
    (
        "Bottom-left quarter",
        [
            "Quart bas gauche",
            "Unten links",
            "Quarto in basso a sinistra",
            "Cuarto inferior izquierdo",
            "Quarto inferior esquerdo",
        ],
    ),
    (
        "Bottom-right quarter",
        [
            "Quart bas droit",
            "Unten rechts",
            "Quarto in basso a destra",
            "Cuarto inferior derecho",
            "Quarto inferior direito",
        ],
    ),
    (
        "Unsnap",
        [
            "Libérer",
            "Lösen",
            "Rilascia",
            "Soltar",
            "Soltar",
        ],
    ),
    (
        "Keep in dock",
        [
            "Garder dans le dock",
            "Im Dock behalten",
            "Mantieni nel dock",
            "Mantener en el dock",
            "Manter no dock",
        ],
    ),
    (
        "Launch",
        [
            "Lancer",
            "Starten",
            "Avvia",
            "Iniciar",
            "Iniciar",
        ],
    ),
    (
        "Pin to desktop",
        [
            "Poser sur le bureau",
            "Auf den Schreibtisch legen",
            "Posa sulla scrivania",
            "Poner en el escritorio",
            "Colocar na área de trabalho",
        ],
    ),
    (
        "Remove from dock",
        [
            "Retirer du dock",
            "Aus dem Dock entfernen",
            "Rimuovi dal dock",
            "Quitar del dock",
            "Remover do dock",
        ],
    ),
    (
        "Remove from desktop",
        [
            "Retirer du bureau",
            "Vom Schreibtisch entfernen",
            "Rimuovi dalla scrivania",
            "Quitar del escritorio",
            "Remover da área de trabalho",
        ],
    ),
    (
        "Dock",
        [
            "Dock",
            "Dock",
            "Dock",
            "Dock",
            "Dock",
        ],
    ),
    (
        "Desktop",
        [
            "Bureau",
            "Schreibtisch",
            "Scrivania",
            "Escritorio",
            "Área de trabalho",
        ],
    ),
    (
        "Window Maker theme",
        [
            "Thème Window Maker",
            "Window-Maker-Thema",
            "Tema Window Maker",
            "Tema Window Maker",
            "Tema Window Maker",
        ],
    ),
    (
        "Settings…",
        [
            "Réglages…",
            "Einstellungen…",
            "Impostazioni…",
            "Ajustes…",
            "Definições…",
        ],
    ),
    (
        "New workspace",
        [
            "Nouveau bureau",
            "Neue Arbeitsfläche",
            "Nuovo desktop",
            "Nuevo escritorio",
            "Nova área de trabalho",
        ],
    ),
    (
        "Remove last workspace",
        [
            "Supprimer le dernier bureau",
            "Letzte Arbeitsfläche entfernen",
            "Rimuovi l'ultimo desktop",
            "Eliminar el último escritorio",
            "Remover a última área de trabalho",
        ],
    ),
    (
        "Rename workspace…",
        [
            "Renommer le bureau…",
            "Arbeitsfläche umbenennen…",
            "Rinomina il desktop…",
            "Renombrar el escritorio…",
            "Renomear a área de trabalho…",
        ],
    ),
    (
        "Workspace name",
        [
            "Nom du bureau",
            "Name der Arbeitsfläche",
            "Nome del desktop",
            "Nombre del escritorio",
            "Nome da área de trabalho",
        ],
    ),
    (
        "Move / resize",
        [
            "Déplacer / redimensionner",
            "Verschieben / Größe ändern",
            "Sposta / ridimensiona",
            "Mover / redimensionar",
            "Mover / redimensionar",
        ],
    ),
    (
        "Maximize vertically",
        [
            "Maximiser verticalement",
            "Vertikal maximieren",
            "Massimizza verticalmente",
            "Maximizar verticalmente",
            "Maximizar verticalmente",
        ],
    ),
    (
        "Maximize horizontally",
        [
            "Maximiser horizontalement",
            "Horizontal maximieren",
            "Massimizza orizzontalmente",
            "Maximizar horizontalmente",
            "Maximizar horizontalmente",
        ],
    ),
    (
        "No titlebar",
        [
            "Sans barre de titre",
            "Ohne Titelleiste",
            "Senza barra del titolo",
            "Sin barra de título",
            "Sem barra de título",
        ],
    ),
    (
        "Skip window list",
        [
            "Hors de la liste des fenêtres",
            "Nicht in der Fensterliste",
            "Escludi dall'elenco finestre",
            "Fuera de la lista de ventanas",
            "Fora da lista de janelas",
        ],
    ),
    (
        "Remember for this application",
        [
            "Retenir pour cette application",
            "Für diese Anwendung merken",
            "Ricorda per questa applicazione",
            "Recordar para esta aplicación",
            "Lembrar para esta aplicação",
        ],
    ),
    (
        "Forget application attributes",
        [
            "Oublier les attributs de l'application",
            "Anwendungsattribute vergessen",
            "Dimentica gli attributi dell'applicazione",
            "Olvidar los atributos de la aplicación",
            "Esquecer os atributos da aplicação",
        ],
    ),
    (
        "Themes",
        [
            "Thèmes",
            "Themen",
            "Temi",
            "Temas",
            "Temas",
        ],
    ),
    (
        "Brushed metal (Enlightenment)",
        [
            "Métal brossé (Enlightenment)",
            "Gebürstetes Metall (Enlightenment)",
            "Metallo spazzolato (Enlightenment)",
            "Metal cepillado (Enlightenment)",
            "Metal escovado (Enlightenment)",
        ],
    ),
    (
        "Options",
        [
            "Options",
            "Optionen",
            "Opzioni",
            "Opciones",
            "Opções",
        ],
    ),
    (
        "Always on top",
        [
            "Toujours au-dessus",
            "Immer im Vordergrund",
            "Sempre in primo piano",
            "Siempre encima",
            "Sempre por cima",
        ],
    ),
    (
        "Always at bottom",
        [
            "Toujours en dessous",
            "Immer im Hintergrund",
            "Sempre sotto",
            "Siempre debajo",
            "Sempre por baixo",
        ],
    ),
    (
        "On all workspaces",
        [
            "Sur tous les bureaux",
            "Auf allen Arbeitsflächen",
            "Su tutti i desktop",
            "En todos los escritorios",
            "Em todas as áreas de trabalho",
        ],
    ),
    (
        "Unhide",
        [
            "Montrer",
            "Zeigen",
            "Mostra",
            "Mostrar",
            "Mostrar",
        ],
    ),
    (
        "Hide",
        [
            "Cacher",
            "Verbergen",
            "Nascondi",
            "Ocultar",
            "Ocultar",
        ],
    ),
    (
        "Hide others",
        [
            "Cacher les autres",
            "Andere verbergen",
            "Nascondi le altre",
            "Ocultar las demás",
            "Ocultar as outras",
        ],
    ),
    (
        "Close windows",
        [
            "Fermer les fenêtres",
            "Fenster schließen",
            "Chiudi le finestre",
            "Cerrar las ventanas",
            "Fechar as janelas",
        ],
    ),
    (
        "Remove from Clip",
        [
            "Retirer du Clip",
            "Aus dem Clip entfernen",
            "Rimuovi dal Clip",
            "Quitar del Clip",
            "Remover do Clip",
        ],
    ),
    (
        "Keep in Clip",
        [
            "Garder dans le Clip",
            "Im Clip behalten",
            "Mantieni nel Clip",
            "Mantener en el Clip",
            "Manter no Clip",
        ],
    ),
    (
        "Remove from drawer",
        [
            "Retirer du tiroir",
            "Aus der Schublade entfernen",
            "Rimuovi dal cassetto",
            "Quitar del cajón",
            "Remover da gaveta",
        ],
    ),
    (
        "Drawer",
        [
            "Tiroir",
            "Schublade",
            "Cassetto",
            "Cajón",
            "Gaveta",
        ],
    ),
    (
        "New drawer",
        [
            "Nouveau tiroir",
            "Neue Schublade",
            "Nuovo cassetto",
            "Nuevo cajón",
            "Nova gaveta",
        ],
    ),
    (
        "Open drawer",
        [
            "Ouvrir le tiroir",
            "Schublade öffnen",
            "Apri il cassetto",
            "Abrir el cajón",
            "Abrir a gaveta",
        ],
    ),
    (
        "Close drawer",
        [
            "Fermer le tiroir",
            "Schublade schließen",
            "Chiudi il cassetto",
            "Cerrar el cajón",
            "Fechar a gaveta",
        ],
    ),
    (
        "Collapse icons",
        [
            "Replier les icônes",
            "Symbole einklappen",
            "Comprimi le icone",
            "Plegar los iconos",
            "Recolher os ícones",
        ],
    ),
    (
        "Expand icons",
        [
            "Déplier les icônes",
            "Symbole ausklappen",
            "Espandi le icone",
            "Desplegar los iconos",
            "Expandir os ícones",
        ],
    ),
    (
        "Autoattract icons",
        [
            "Attirer les icônes",
            "Symbole anziehen",
            "Attira le icone",
            "Atraer los iconos",
            "Atrair os ícones",
        ],
    ),
    (
        "Close",
        [
            "Fermer",
            "Schließen",
            "Chiudi",
            "Cerrar",
            "Fechar",
        ],
    ),
    (
        "Kill application",
        [
            "Tuer l'application",
            "Anwendung beenden (erzwingen)",
            "Termina applicazione",
            "Forzar cierre",
            "Forçar encerramento",
        ],
    ),
    (
        "Preferences",
        [
            "Préférences",
            "Einstellungen",
            "Preferenze",
            "Preferencias",
            "Preferências",
        ],
    ),
    // Application categories
    (
        "Multimedia",
        [
            "Multimédia",
            "Multimedia",
            "Multimedia",
            "Multimedia",
            "Multimédia",
        ],
    ),
    (
        "Development",
        [
            "Développement",
            "Entwicklung",
            "Sviluppo",
            "Desarrollo",
            "Desenvolvimento",
        ],
    ),
    (
        "Education",
        [
            "Éducation",
            "Bildung",
            "Istruzione",
            "Educación",
            "Educação",
        ],
    ),
    (
        "Games",
        [
            "Jeux",
            "Spiele",
            "Giochi",
            "Juegos",
            "Jogos",
        ],
    ),
    (
        "Graphics",
        [
            "Graphisme",
            "Grafik",
            "Grafica",
            "Gráficos",
            "Gráficos",
        ],
    ),
    (
        "Internet",
        [
            "Internet",
            "Internet",
            "Internet",
            "Internet",
            "Internet",
        ],
    ),
    (
        "Office",
        [
            "Bureautique",
            "Büro",
            "Ufficio",
            "Oficina",
            "Escritório",
        ],
    ),
    (
        "Science",
        [
            "Sciences",
            "Wissenschaft",
            "Scienze",
            "Ciencias",
            "Ciências",
        ],
    ),
    (
        "Settings",
        [
            "Réglages",
            "Einstellungen",
            "Impostazioni",
            "Ajustes",
            "Definições",
        ],
    ),
    (
        "System",
        [
            "Système",
            "System",
            "Sistema",
            "Sistema",
            "Sistema",
        ],
    ),
    (
        "Accessories",
        [
            "Accessoires",
            "Zubehör",
            "Accessori",
            "Accesorios",
            "Acessórios",
        ],
    ),
    (
        "Other",
        [
            "Autres",
            "Andere",
            "Altro",
            "Outras",
            "Outras",
        ],
    ),
    // Preferences tool
    (
        "Waystep Preferences",
        [
            "Préférences de Waystep",
            "Waystep-Einstellungen",
            "Preferenze di Waystep",
            "Preferencias de Waystep",
            "Preferências do Waystep",
        ],
    ),
    (
        "Displays",
        [
            "Écrans",
            "Bildschirme",
            "Schermi",
            "Pantallas",
            "Ecrãs",
        ],
    ),
    (
        "Keyboard",
        [
            "Clavier",
            "Tastatur",
            "Tastiera",
            "Teclado",
            "Teclado",
        ],
    ),
    (
        "Language & Region",
        [
            "Langue et région",
            "Sprache & Region",
            "Lingua e regione",
            "Idioma y región",
            "Idioma e região",
        ],
    ),
    (
        "Printers",
        [
            "Imprimantes",
            "Drucker",
            "Stampanti",
            "Impresoras",
            "Impressoras",
        ],
    ),
    (
        "Apply",
        [
            "Appliquer",
            "Anwenden",
            "Applica",
            "Aplicar",
            "Aplicar",
        ],
    ),
    (
        "Save",
        [
            "Enregistrer",
            "Speichern",
            "Salva",
            "Guardar",
            "Guardar",
        ],
    ),
    (
        "Revert",
        [
            "Annuler",
            "Zurücksetzen",
            "Ripristina",
            "Revertir",
            "Reverter",
        ],
    ),
    (
        "Resolution",
        [
            "Résolution",
            "Auflösung",
            "Risoluzione",
            "Resolución",
            "Resolução",
        ],
    ),
    (
        "Scale",
        [
            "Échelle",
            "Skalierung",
            "Scala",
            "Escala",
            "Escala",
        ],
    ),
    (
        "Position",
        [
            "Position",
            "Position",
            "Posizione",
            "Posición",
            "Posição",
        ],
    ),
    (
        "Landscape",
        [
            "Paysage",
            "Querformat",
            "Orizzontale",
            "Horizontal",
            "Horizontal",
        ],
    ),
    (
        "Layout",
        [
            "Disposition",
            "Belegung",
            "Disposizione",
            "Disposición",
            "Disposição",
        ],
    ),
    (
        "Variant",
        [
            "Variante",
            "Variante",
            "Variante",
            "Variante",
            "Variante",
        ],
    ),
    (
        "Waystep language",
        [
            "Langue de Waystep",
            "Waystep-Sprache",
            "Lingua di Waystep",
            "Idioma de Waystep",
            "Idioma do Waystep",
        ],
    ),
    (
        "Dates and times",
        [
            "Dates et heures",
            "Datum und Uhrzeit",
            "Date e ore",
            "Fecha y hora",
            "Data e hora",
        ],
    ),
    (
        "Numbers",
        [
            "Nombres",
            "Zahlen",
            "Numeri",
            "Números",
            "Números",
        ],
    ),
    (
        "Currency",
        [
            "Monnaie",
            "Währung",
            "Valuta",
            "Moneda",
            "Moeda",
        ],
    ),
    (
        "Measurement units",
        [
            "Unités de mesure",
            "Maßeinheiten",
            "Unità di misura",
            "Unidades de medida",
            "Unidades de medida",
        ],
    ),
    (
        "Default printer",
        [
            "Imprimante par défaut",
            "Standarddrucker",
            "Stampante predefinita",
            "Impresora predeterminada",
            "Impressora predefinida",
        ],
    ),
    (
        "Refresh",
        [
            "Actualiser",
            "Aktualisieren",
            "Aggiorna",
            "Actualizar",
            "Atualizar",
        ],
    ),
    (
        "Cascade",
        [
            "En cascade",
            "Kaskadiert",
            "A cascata",
            "En cascada",
            "Em cascata",
        ],
    ),
    (
        "Centered",
        [
            "Centré",
            "Zentriert",
            "Centrato",
            "Centrado",
            "Centrado",
        ],
    ),
    (
        "Windows & Workspaces",
        [
            "Fenêtres et bureaux",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "General",
        [
            "Général",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Portrait (90°)",
        [
            "Portrait (90°)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Landscape flipped (180°)",
        [
            "Paysage retourné (180°)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Portrait (270°)",
        [
            "Portrait (270°)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Orientation",
        [
            "Orientation",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Horizontal position",
        [
            "Position horizontale",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Vertical position",
        [
            "Position verticale",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Settings apply at once; without confirmation within 15 seconds, the previous ones come back.",
        [
            "Les réglages s'appliquent tout de suite ; sans confirmation dans les 15 secondes, les précédents reviennent.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Keep these display settings?",
        [
            "Garder ces réglages d'écran ?",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Reverting to the previous settings in 15 seconds.",
        [
            "Retour aux réglages précédents dans 15 secondes.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Keep",
        [
            "Garder",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Display settings saved",
        [
            "Réglages d'écran enregistrés",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Previous settings restored",
        [
            "Réglages précédents rétablis",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Switch layout",
        [
            "Changer de disposition",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Compose key",
        [
            "Touche Compose",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Caps Lock",
        [
            "Verrouillage majuscules",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Main layout",
        [
            "Disposition principale",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "None",
        [
            "Aucune",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Secondary layout",
        [
            "Disposition secondaire",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Default",
        [
            "Par défaut",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Repeat",
        [
            "Répétition",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Delay before repeat (ms)",
        [
            "Délai avant répétition (ms)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Repeats per second",
        [
            "Répétitions par seconde",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Try the keyboard here",
        [
            "Essayer le clavier ici",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Paper format",
        [
            "Format de papier",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Automatic (from the applications language)",
        [
            "Automatique (d'après la langue des applications)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "No UTF-8 locale is installed (see locale-gen or the distribution's language packages).",
        [
            "Aucune locale UTF-8 n'est installée (voir locale-gen ou le paquet de langues de la distribution).",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Applies to applications launched after the change.",
        [
            "S'applique aux applications lancées après le changement.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Language",
        [
            "Langue",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "System default",
        [
            "Celle du système",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Formats",
        [
            "Formats",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Dates, numbers, currency, paper, units",
        [
            "Dates, nombres, monnaie, papier, unités",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Same as the language",
        [
            "Comme la langue",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Manage printers…",
        [
            "Gérer les imprimantes…",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "The CUPS printing service is not installed or not running. Install \"cups\", enable the cups service, then come back here.",
        [
            "Le service d'impression CUPS n'est pas installé ou pas démarré. Installez « cups » et activez le service cups, puis revenez ici.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "No printers. \"Manage printers…\" opens the system tool to add one.",
        [
            "Aucune imprimante. « Gérer les imprimantes… » ouvre l'outil du système pour en ajouter.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "The default printer chosen here applies to your account (lpoptions). Adding and configuring printers: system tool.",
        [
            "L'imprimante par défaut choisie ici vaut pour votre compte (lpoptions). Ajout et réglages : outil du système.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Appearance",
        [
            "Apparence",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Theme",
        [
            "Thème",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Applied at once; distribution themes show its logo when installed.",
        [
            "Appliqué aussitôt ; les thèmes de distribution montrent son logo s'il est installé.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Path of a .themed directory or a .style file; empty to load none.",
        [
            "Chemin d'un dossier .themed ou d'un fichier .style ; vide pour n'en charger aucun.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "New windows",
        [
            "Nouvelles fenêtres",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Placement",
        [
            "Placement",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "First free place",
        [
            "Première place libre",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Snapping to screen edges",
        [
            "Ancrage aux bords de l'écran",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Dropped against an edge, a window takes half of the screen; in a corner, a quarter; at the top, the whole screen.",
        [
            "Lâchée contre un bord, une fenêtre occupe la moitié de l'écran ; dans un coin, le quart ; en haut, tout l'écran.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "One name per workspace. The windows of a removed workspace move to the last one.",
        [
            "Un nom par bureau. Les fenêtres d'un bureau retiré passent sur le dernier.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Names, separated by commas",
        [
            "Noms, séparés par des virgules",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "At least one workspace is needed",
        [
            "Il faut au moins un bureau",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Focus and moving",
        [
            "Focus et déplacement",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Focus",
        [
            "Focus",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Click",
        [
            "Au clic",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Hover",
        [
            "Au survol",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Raise on hover after (ms)",
        [
            "Premier plan au survol après (ms)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "0: the hovered window takes the focus without being raised.",
        [
            "0 : la fenêtre survolée prend le focus sans passer devant.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Edge resistance (pt)",
        [
            "Attraction des bords (pt)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "A moved window sticks to the edges of the screen and of the other windows.",
        [
            "Une fenêtre déplacée se colle aux bords de l'écran et des autres fenêtres.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Switch workspace by pushing a window to the edge (ms)",
        [
            "Changer de bureau en poussant une fenêtre au bord (ms)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Delay against the left or right edge; 0: never.",
        [
            "Délai contre le bord gauche ou droit ; 0 : jamais.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Help balloons",
        [
            "Bulles d'aide",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Dock icon names and truncated titles, on hover.",
        [
            "Nom des icônes du dock et titres tronqués, au survol.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "The Clip attracts icons",
        [
            "Le Clip attire les icônes",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Applications opened on a workspace show up next to its Clip.",
        [
            "Les applications ouvertes sur un bureau s'affichent à côté de son Clip.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Hot corners",
        [
            "Coins actifs",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "The pointer pushed into a screen corner triggers an action.",
        [
            "Le pointeur poussé dans un coin de l'écran déclenche une action.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "No action",
        [
            "Aucune action",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Next workspace",
        [
            "Bureau suivant",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Previous workspace",
        [
            "Bureau précédent",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Next window",
        [
            "Fenêtre suivante",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Open a terminal",
        [
            "Ouvrir un terminal",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Miniaturize the window",
        [
            "Miniaturiser la fenêtre",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Top left",
        [
            "En haut à gauche",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Top right",
        [
            "En haut à droite",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Bottom left",
        [
            "En bas à gauche",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Bottom right",
        [
            "En bas à droite",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Delay (ms)",
        [
            "Délai (ms)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Launchers",
        [
            "Lanceurs",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Remove",
        [
            "Retirer",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Add a launcher (command)",
        [
            "Ajouter un lanceur (commande)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Dock-apps",
        [
            "Dock-apps",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Small applications in the dock tiles; additions, removals and moves apply at once. In the dock itself: Alt + drag a dock-app to move it.",
        [
            "Petites applications dans les tuiles du dock ; ajouts, retraits et déplacements s'appliquent aussitôt. Dans le dock même : Alt + glisser une dock-app pour la déplacer.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Installed dock-apps",
        [
            "Dock-apps installées",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Other dock-app (command, e.g. wmclock)",
        [
            "Autre dock-app (commande, ex. wmclock)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Not installed: this dock-app cannot start",
        [
            "Non installée : cette dock-app ne peut pas démarrer",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "\"{}\" is not an installed program",
        [
            "« {} » n'est pas un programme installé",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Close the window",
        [
            "Fermer la fenêtre",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Maximize / restore",
        [
            "Maximiser / restaurer",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Maximize vertically / restore",
        [
            "Maximiser verticalement / restaurer",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Maximize horizontally / restore",
        [
            "Maximiser horizontalement / restaurer",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Move / resize with the keyboard",
        [
            "Déplacer / redimensionner au clavier",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "left half",
        [
            "moitié gauche",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "right half",
        [
            "moitié droite",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "top half",
        [
            "moitié haute",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "bottom half",
        [
            "moitié basse",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "top-left quarter",
        [
            "quart haut gauche",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "top-right quarter",
        [
            "quart haut droit",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "bottom-left quarter",
        [
            "quart bas gauche",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "bottom-right quarter",
        [
            "quart bas droit",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Give the window its free size back",
        [
            "Rendre sa taille libre à la fenêtre",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Next window (switcher)",
        [
            "Fenêtre suivante (sélecteur)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Window always on top",
        [
            "Fenêtre toujours au-dessus",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Window always at the bottom",
        [
            "Fenêtre toujours en dessous",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Window on all workspaces",
        [
            "Fenêtre sur tous les bureaux",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Previous window (switcher)",
        [
            "Fenêtre précédente (sélecteur)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "automatic",
        [
            "automatique",
            "automatisch",
            "automatico",
            "automático",
            "automático",
        ],
    ),
    (
        "Automatic",
        [
            "Automatique",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Dock icon theme",
        [
            "Thème d'icônes du dock",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "X11 applications (XWayland)",
        [
            "Applications X11 (XWayland)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "And original Window Maker dock-apps. Taken into account at the next start.",
        [
            "Et dock-apps Window Maker d'origine. Prise en compte au prochain démarrage.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Keyboard shortcuts",
        [
            "Raccourcis clavier",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "To be changed in the configuration file (binds section).",
        [
            "À modifier dans le fichier de configuration (section binds).",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Shift+",
        [
            "Maj+",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Configuration file",
        [
            "Fichier de configuration",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Open",
        [
            "Ouvrir",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Command",
        [
            "Commande",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Drawer name",
        [
            "Nom du tiroir",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Icon (theme name or image file)",
        [
            "Icône (nom du thème ou fichier image)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Choose an image file…",
        [
            "Choisir un fichier image…",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Window identifier (app_id or X11 class)",
        [
            "Identifiant des fenêtres (app_id ou classe X11)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Launch when Waystep starts",
        [
            "Lancer au démarrage de Waystep",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Cancel",
        [
            "Annuler",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Drawer settings",
        [
            "Réglages du tiroir",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Icon settings",
        [
            "Réglages de l'icône",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Icon",
        [
            "Icône",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Images",
        [
            "Images",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "The command is empty.",
        [
            "La commande est vide.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Dock not saved: {err}",
        [
            "Dock non enregistré : {err}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Saved; will be applied at the next start ({err})",
        [
            "Enregistré ; sera appliqué au prochain démarrage ({err})",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Setting refused: {err}",
        [
            "Réglage refusé : {err}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "unreadable configuration ({}): {err}",
        [
            "configuration illisible ({}) : {err}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Cannot read the displays: {err}",
        [
            "Impossible de lire les écrans : {err}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "{} (recommended)",
        [
            "{} (recommandée)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Reverting to the previous settings in {left} seconds.",
        [
            "Retour aux réglages précédents dans {left} secondes.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Cannot revert: {err}",
        [
            "Retour impossible : {err}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Opening {tool}",
        [
            "Ouverture de {tool}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "{name} is the default printer",
        [
            "{name} est l'imprimante par défaut",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Launch \"{}\"",
        [
            "Lancer « {} »",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Go to workspace {}",
        [
            "Aller au bureau {}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Send the window to workspace {}",
        [
            "Envoyer la fenêtre au bureau {}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Snap the window: {}",
        [
            "Ancrer la fenêtre : {}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Cannot open: {err}",
        [
            "Ouverture impossible : {err}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Not saved: {e}",
        [
            "Non enregistré : {e}",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "idle",
        [
            "prête",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "disabled",
        [
            "désactivée",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "printing",
        [
            "en cours d'impression",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "unknown state",
        [
            "état inconnu",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Double-click a tile to launch it. In the dock itself: drag a tile to move it, out of the dock to remove it, an appicon onto it to dock it. Here: drag a row, or use the arrows, to reorder.",
        [
            "Double-clic sur une tuile pour lancer. Dans le dock même : glisser une tuile pour la déplacer, hors du dock pour la retirer, une appicon dessus pour l'ancrer. Ici : glisser une ligne, ou utiliser les flèches, pour changer l'ordre.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Arrange Icons",
        [
            "Ranger les icônes",
            "Symbole ordnen",
            "Ordina le icone",
            "Ordenar iconos",
            "Organizar íconos",
        ],
    ),
    (
        "Iconify All",
        [
            "Tout iconifier",
            "Alle ikonifizieren",
            "Riduci a icona tutte",
            "Miniaturizar todas",
            "Miniaturizar todas",
        ],
    ),
    (
        "Hide Others",
        [
            "Cacher les autres",
            "Andere ausblenden",
            "Nascondi le altre",
            "Ocultar las otras",
            "Ocultar as outras",
        ],
    ),
    (
        "Save Session",
        [
            "Sauver la session",
            "Sitzung sichern",
            "Salva la sessione",
            "Guardar la sesión",
            "Guardar a sessão",
        ],
    ),
    (
        "Clear Session",
        [
            "Effacer la session",
            "Sitzung löschen",
            "Cancella la sessione",
            "Borrar la sesión",
            "Limpar a sessão",
        ],
    ),
    (
        "Restart",
        [
            "Redémarrer",
            "Neu starten",
            "Riavvia",
            "Reiniciar",
            "Reiniciar",
        ],
    ),
    ("Exit", ["Quitter", "Beenden", "Esci", "Salir", "Sair"]),
    (
        "Exit Waystep?",
        [
            "Quitter Waystep ?",
            "Waystep beenden?",
            "Uscire da Waystep?",
            "¿Salir de Waystep?",
            "Sair do Waystep?",
        ],
    ),
    (
        "Save session and exit",
        [
            "Sauver la session et quitter",
            "Sitzung sichern und beenden",
            "Salva la sessione ed esci",
            "Guardar la sesión y salir",
            "Guardar a sessão e sair",
        ],
    ),
    (
        "Exit without saving",
        [
            "Quitter sans sauver",
            "Beenden ohne zu sichern",
            "Esci senza salvare",
            "Salir sin guardar",
            "Sair sem guardar",
        ],
    ),
    (
        "Installed wallpapers…",
        [
            "Fonds d'écran installés…",
            "Installierte Hintergrundbilder…",
            "Sfondi installati…",
            "Fondos de pantalla instalados…",
            "Papéis de parede instalados…",
        ],
    ),
    (
        "Installed wallpapers",
        [
            "Fonds d'écran installés",
            "Installierte Hintergrundbilder",
            "Sfondi installati",
            "Fondos de pantalla instalados",
            "Papéis de parede instalados",
        ],
    ),
    (
        "No installed wallpaper found",
        [
            "Aucun fond d'écran installé",
            "Keine installierten Hintergrundbilder gefunden",
            "Nessuno sfondo installato trovato",
            "No se encontró ningún fondo de pantalla instalado",
            "Nenhum papel de parede instalado encontrado",
        ],
    ),
    (
        "dark",
        [
            "sombre",
            "dunkel",
            "scuro",
            "oscuro",
            "escuro",
        ],
    ),
    (
        "Gradient in the distribution's colors",
        [
            "Dégradé aux couleurs de la distribution",
            "Farbverlauf in den Farben der Distribution",
            "Sfumatura nei colori della distribuzione",
            "Degradado con los colores de la distribución",
            "Degradê nas cores da distribuição",
        ],
    ),
    (
        "Behind a workspace without an image; otherwise the plain background color.",
        [
            "Derrière un bureau sans image ; sinon la couleur de fond unie.",
            "Hinter einer Arbeitsfläche ohne Bild; sonst die einfarbige Hintergrundfarbe.",
            "Dietro un'area di lavoro senza immagine; altrimenti il colore di sfondo uniforme.",
            "Detrás de un escritorio sin imagen; si no, el color de fondo liso.",
            "Atrás de uma área de trabalho sem imagem; caso contrário, a cor de fundo lisa.",
        ],
    ),
    // Dock-app descriptions (waystep_config::dockapps::NATIVE)
    (
        "battery level and state.",
        [
            "niveau et état de la batterie.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "binary clock; a click switches between columns (one digit per column) and rows (pure binary).",
        [
            "horloge binaire ; un clic bascule entre colonnes (un chiffre par colonne) et lignes (binaire pur).",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "memory and swap in a bottle, CPU activity bubbles, a duck on the surface.",
        [
            "mémoire et swap dans une bouteille, bulles d'activité du processeur, un canard à la surface.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "four-operation calculator; a click on the display clears it.",
        [
            "calculatrice à quatre opérations ; un clic sur l'affichage l'efface.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "large framed analog dial, readable date below.",
        [
            "grand cadran analogique encadré, date lisible en dessous.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "clock; a click switches between digits and hands.",
        [
            "horloge ; un clic bascule entre chiffres et aiguilles.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "state of the num lock, caps lock and scroll lock keys (three lamps), followed through Waystep's events; a left click on a lamp switches that lock.",
        [
            "état des touches Verr. Num, Verr. Maj et Arrêt défil (trois voyants), suivi par les événements de Waystep ; un clic gauche sur un voyant bascule ce verrou.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "CPU usage; a click shows one gauge per core.",
        [
            "charge du processeur ; un clic affiche une jauge par cœur.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "current CPU frequency, minimum and maximum range.",
        [
            "fréquence actuelle du processeur, plage minimale et maximale.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "calendar page; a click shows the month grid.",
        [
            "page de calendrier ; un clic affiche la grille du mois.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "disk usage; a click goes to the next mount point.",
        [
            "occupation des disques ; un clic passe au point de montage suivant.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "SNI notification area: application icons, in a horizontal row in registration order.",
        [
            "zone de notification SNI : icônes des applications, en ligne horizontale dans l'ordre d'enregistrement.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "animated fire, no text nor external data.",
        [
            "feu animé, sans texte ni donnée externe.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "analog clock surrounded by fish swimming behind the dial.",
        [
            "horloge analogique entourée de poissons nageant derrière le cadran.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "sentences drawn from a classic fortune file; a left click shows another one.",
        [
            "phrases tirées d'un fichier fortune classique ; un clic gauche en affiche une autre.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "needle gauge of a value read from a file (load average by default).",
        [
            "jauge à aiguille d'une valeur lue dans un fichier (charge moyenne par défaut).",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "the Earth seen above the local time zone, continents lit by the Sun where it is day.",
        [
            "la Terre vue au-dessus du fuseau horaire local, continents éclairés par le Soleil là où il fait jour.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Conway's game of life; left click restarts a random soup, right click pauses.",
        [
            "jeu de la vie de Conway ; un clic gauche relance une soupe aléatoire, un clic droit met en pause.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "load average over 1, 5 and 15 minutes.",
        [
            "charge moyenne sur 1, 5 et 15 minutes.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "unread messages of an mbox or a Maildir; a click checks the mailbox.",
        [
            "messages non lus d'une mbox ou d'un Maildir ; un clic relève la boîte.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "digital rain of glyphs falling in columns; a click restarts the columns.",
        [
            "pluie numérique de glyphes tombant en colonnes ; un clic relance les colonnes.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "memory and swap used.",
        [
            "mémoire et swap utilisés.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "system volume; left click to mute, right/middle click to adjust.",
        [
            "volume du système ; clic gauche pour couper le son, clic droit ou du milieu pour régler.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Moon phase; a click switches between illumination and age of the lunation.",
        [
            "phase de la Lune ; un clic bascule entre éclairement et âge de la lunaison.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "mounted volumes with their usage and partitions to mount; the tile unfolds on a left click, a right click on a volume mounts or unmounts it.",
        [
            "volumes montés avec leur occupation et partitions à monter ; la tuile se déplie d'un clic gauche, un clic droit sur un volume le monte ou le démonte.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "network throughput; a click goes to the next interface.",
        [
            "débit réseau ; un clic passe à l'interface suivante.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "one row per host, its name beside a light: green when reachable, red otherwise (TCP connection); a click checks again.",
        [
            "une ligne par hôte, son nom à côté d'un voyant : vert s'il est joignable, rouge sinon (connexion TCP) ; un clic vérifie à nouveau.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "shuffled 4×4 sliding puzzle, move count in the hole; a click on a tile next to the hole slides it, a right click starts a new game.",
        [
            "taquin 4×4 mélangé, nombre de coups dans le trou ; un clic sur une case voisine du trou la fait glisser, un clic droit lance une nouvelle partie.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "a vertical gauge per core, memory and swap at the bottom.",
        [
            "une jauge verticale par cœur, mémoire et swap en bas.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "today's sunrise and sunset, on an arc of sky.",
        [
            "lever et coucher du soleil du jour, sur un arc de ciel.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "uptime, memory, swap, interrupts and load average.",
        [
            "temps de fonctionnement, mémoire, swap, interruptions et charge moyenne.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "CPU temperature.",
        [
            "température du processeur.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "stopwatch, or countdown with --minutes/--seconds; left click start/pause, right click reset.",
        [
            "chronomètre, ou compte à rebours avec --minutes/--seconds ; clic gauche marche/pause, clic droit remise à zéro.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "the three processes that use the most; a click switches CPU/memory.",
        [
            "les trois processus les plus gourmands ; un clic bascule processeur/mémoire.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "time in up to four time zones, summer time included (UTC, New York, Tokyo and the local zone by default).",
        [
            "heure dans quatre fuseaux au plus, heure d'été comprise (UTC, New York, Tokyo et le fuseau local par défaut).",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "volume manager: double click to unfold the list (fill ratio per volume), right click to mount/unmount; custom volumes (network drive…) are managed with --add/--remove/--list.",
        [
            "gestionnaire de volumes : double clic pour déplier la liste (taux de remplissage par volume), clic droit pour monter/démonter ; les volumes personnalisés (lecteur réseau…) se gèrent avec --add/--remove/--list.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Wi-Fi signal quality (graph and gauge); a click goes to the next interface.",
        [
            "qualité du signal Wi-Fi (graphe et jauge) ; un clic passe à l'interface suivante.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "today's weather (open-meteo); a click refreshes the readings.",
        [
            "météo du jour (open-meteo) ; un clic actualise les relevés.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "SNI notification area: application icons, in a vertical grid (two columns by default).",
        [
            "zone de notification SNI : icônes des applications, en grille verticale (deux colonnes par défaut).",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "compact SNI notification area: every application icon, shrunk to fit in the tile.",
        [
            "zone de notification SNI compacte : toutes les icônes d'applications, réduites pour tenir dans la tuile.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Window Maker dock-app (X11).",
        [
            "dock-app Window Maker (X11).",
            "Window-Maker-Dock-App (X11).",
            "dock-app di Window Maker (X11).",
            "dock-app de Window Maker (X11).",
            "dock-app do Window Maker (X11).",
        ],
    ),
    (
        "No installed dock-app found",
        [
            "Aucune dock-app installée",
            "Keine installierten Dock-Apps gefunden",
            "Nessuna dock-app installata trovata",
            "No se encontró ninguna dock-app instalada",
            "Nenhuma dock-app instalada encontrada",
        ],
    ),
    (
        "In the dock",
        [
            "Dans le dock",
            "Im Dock",
            "Nel dock",
            "En el dock",
            "No dock",
        ],
    ),
    (
        "Wallpaper",
        [
            "Fond d'écran",
            "Hintergrundbild",
            "Sfondo",
            "Fondo de pantalla",
            "Papel de parede",
        ],
    ),
    (
        "Image for every workspace (PNG, JPEG, SVG, XPM…), scaled to cover the screen; empty for none. One per workspace: backdrop N \"path\" in the configuration.",
        [
            "Image de tous les bureaux (PNG, JPEG, SVG, XPM…), mise à l'échelle pour couvrir l'écran ; vide pour aucune. Une par bureau : backdrop N \"chemin\" dans la configuration.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Double-click delay (ms)",
        [
            "Délai du double-clic (ms)",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Longest interval between the two clicks on a title bar, a tile or an icon.",
        [
            "Intervalle maximal entre les deux clics sur une barre de titre, une tuile ou une icône.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Slide between workspaces",
        [
            "Glissement entre les bureaux",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "The windows of the new workspace slide in from the side.",
        [
            "Les fenêtres du nouveau bureau arrivent en glissant depuis le côté.",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Loading…",
        [
            "Chargement…",
            "Wird geladen…",
            "Caricamento…",
            "Cargando…",
            "A carregar…",
        ],
    ),
    (
        "Empty",
        [
            "Vide",
            "Leer",
            "Vuoto",
            "Vacío",
            "Vazio",
        ],
    ),
    (
        "Resize from the window sides",
        [
            "Redimensionner par les côtés des fenêtres",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        "Besides the bottom bar (Window Maker's only handles); Alt + right drag resizes too.",
        [
            "En plus de la barre du bas (seules poignées de Window Maker) ; Alt + glisser du clic droit redimensionne aussi.",
            "",
            "",
            "",
            "",
        ],
    ),
];

// Tests of the table (uniqueness, completeness), of translation and its
// fallbacks, of workspace names and of locale parsing.
#[cfg(test)]
mod tests {
    use super::*;

    /// The current language is global: the tests that change it run one
    /// after the other.
    ///
    /// `cargo test` runs tests in parallel; each test that calls `set` first
    /// takes this lock. If a test failed while holding it, the lock is said
    /// to be "poisoned": `unwrap_or_else(|e| e.into_inner())` recovers it
    /// anyway, so that the other tests still run.
    static LANG: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A duplicate key would make the second row unreachable, since
    /// `translate` stops at the first one found.
    #[test]
    fn table_has_no_duplicates() {
        let mut keys: Vec<_> = TABLE.iter().map(|(f, _)| *f).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    /// The French cell is always filled in (French is the second language
    /// the project is maintained in); the other languages may fall back to
    /// English, which `translate` handles.
    #[test]
    fn table_has_french() {
        for (en, row) in TABLE {
            assert!(!row[0].is_empty(), "\"{en}\": no French translation");
        }
    }

    /// Translation into each language, French-source labels of earlier
    /// versions, and unknown text returned as is.
    #[test]
    fn translate_and_fallback() {
        let _lang = LANG.lock().unwrap_or_else(|e| e.into_inner());
        set(Lang::Fr);
        assert_eq!(tr("Windows"), "Fenêtres");
        assert_eq!(tr("My label"), "My label");
        set(Lang::De);
        assert_eq!(tr("Windows"), "Fenster");
        assert_eq!(tr("Close"), "Schließen");
        set(Lang::It);
        assert_eq!(tr("Windows"), "Finestre");
        set(Lang::Es);
        assert_eq!(tr("Windows"), "Ventanas");
        set(Lang::Pt);
        assert_eq!(tr("Windows"), "Janelas");
        set(Lang::En);
        assert_eq!(tr("Windows"), "Windows");
        // A French label saved by an earlier version.
        assert_eq!(tr("Fenêtres"), "Windows");
        set(Lang::De);
        assert_eq!(tr("Fenêtres"), "Fenster");
    }

    #[test]
    fn workspace_names() {
        let _lang = LANG.lock().unwrap_or_else(|e| e.into_inner());
        set(Lang::Fr);
        assert_eq!(workspace_name("Workspace 3"), "Bureau 3");
        set(Lang::De);
        assert_eq!(workspace_name("Workspace 3"), "Arbeitsfläche 3");
        set(Lang::It);
        assert_eq!(workspace_name("Workspace 3"), "Scrivania 3");
        set(Lang::Es);
        assert_eq!(workspace_name("Workspace 3"), "Escritorio 3");
        set(Lang::Pt);
        assert_eq!(workspace_name("Workspace 3"), "Área de trabalho 3");
        assert_eq!(workspace_name("Web"), "Web");
        set(Lang::En);
        assert_eq!(workspace_name("Workspace 3"), "Workspace 3");
        // Default name of an earlier, French-source version.
        assert_eq!(workspace_name("Bureau 3"), "Workspace 3");
        assert_eq!(default_workspace_name(2), "Workspace 2");
    }

    /// Region, encoding and modifier ignored; unsupported language →
    /// English; neutral or empty locale → `None`. This test does not touch
    /// the current language, so it does not need the lock.
    #[test]
    fn locales() {
        assert_eq!(from_locale("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(from_locale("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(from_locale("de_DE"), Some(Lang::De));
        assert_eq!(from_locale("de_AT@euro"), Some(Lang::De));
        assert_eq!(from_locale("it_IT.UTF-8"), Some(Lang::It));
        assert_eq!(from_locale("es_MX"), Some(Lang::Es));
        assert_eq!(from_locale("pt_BR.UTF-8"), Some(Lang::Pt));
        assert_eq!(from_locale("nl_BE"), Some(Lang::En));
        assert_eq!(from_locale("C.UTF-8"), None);
        assert_eq!(from_locale(""), None);
    }
}
