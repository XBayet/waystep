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
    // Compositor menus
    (
        "Terminal",
        ["Terminal", "Terminal", "Terminale", "Terminal", "Terminal"],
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
        ["Fenêtres", "Fenster", "Finestre", "Ventanas", "Janelas"],
    ),
    (
        "Window",
        ["Fenêtre", "Fenster", "Finestra", "Ventana", "Janela"],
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
        ["Session", "Sitzung", "Sessione", "Sesión", "Sessão"],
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
        ["Enrouler", "Einrollen", "Arrotola", "Enrollar", "Enrolar"],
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
        ["Ancrer", "Einrasten", "Aggancia", "Anclar", "Ancorar"],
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
        ["Libérer", "Lösen", "Rilascia", "Soltar", "Soltar"],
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
        ["Lancer", "Starten", "Avvia", "Iniciar", "Iniciar"],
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
    ("Dock", ["Dock", "Dock", "Dock", "Dock", "Dock"]),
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
    ("Themes", ["Thèmes", "Themen", "Temi", "Temas", "Temas"]),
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
        ["Options", "Optionen", "Opzioni", "Opciones", "Opções"],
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
        ["Montrer", "Zeigen", "Mostra", "Mostrar", "Mostrar"],
    ),
    (
        "Hide",
        ["Cacher", "Verbergen", "Nascondi", "Ocultar", "Ocultar"],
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
        ["Tiroir", "Schublade", "Cassetto", "Cajón", "Gaveta"],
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
        ["Fermer", "Schließen", "Chiudi", "Cerrar", "Fechar"],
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
    ("Games", ["Jeux", "Spiele", "Giochi", "Juegos", "Jogos"]),
    (
        "Graphics",
        ["Graphisme", "Grafik", "Grafica", "Gráficos", "Gráficos"],
    ),
    (
        "Internet",
        ["Internet", "Internet", "Internet", "Internet", "Internet"],
    ),
    (
        "Office",
        ["Bureautique", "Büro", "Ufficio", "Oficina", "Escritório"],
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
        ["Système", "System", "Sistema", "Sistema", "Sistema"],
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
    ("Other", ["Autres", "Andere", "Altro", "Outras", "Outras"]),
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
        ["Écrans", "Bildschirme", "Schermi", "Pantallas", "Ecrãs"],
    ),
    (
        "Keyboard",
        ["Clavier", "Tastatur", "Tastiera", "Teclado", "Teclado"],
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
        "Workspaces & Windows",
        [
            "Bureaux et fenêtres",
            "Arbeitsflächen & Fenster",
            "Aree di lavoro e finestre",
            "Escritorios y ventanas",
            "Áreas de trabalho e janelas",
        ],
    ),
    (
        "Apply",
        ["Appliquer", "Anwenden", "Applica", "Aplicar", "Aplicar"],
    ),
    (
        "Save",
        ["Enregistrer", "Speichern", "Salva", "Guardar", "Guardar"],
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
        "Rotation",
        ["Rotation", "Drehung", "Rotazione", "Rotación", "Rotação"],
    ),
    (
        "Scale",
        ["Échelle", "Skalierung", "Scala", "Escala", "Escala"],
    ),
    (
        "Position",
        ["Position", "Position", "Posizione", "Posición", "Posição"],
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
        "Portrait",
        [
            "Portrait",
            "Hochformat",
            "Verticale",
            "Vertical",
            "Vertical",
        ],
    ),
    (
        "Landscape (flipped)",
        [
            "Paysage retourné",
            "Querformat (gedreht)",
            "Orizzontale (capovolto)",
            "Horizontal (invertido)",
            "Horizontal (invertido)",
        ],
    ),
    (
        "Portrait (flipped)",
        [
            "Portrait retourné",
            "Hochformat (gedreht)",
            "Verticale (capovolto)",
            "Vertical (invertido)",
            "Vertical (invertido)",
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
        ["Variante", "Variante", "Variante", "Variante", "Variante"],
    ),
    (
        "XKB options",
        [
            "Options XKB",
            "XKB-Optionen",
            "Opzioni XKB",
            "Opciones XKB",
            "Opções XKB",
        ],
    ),
    (
        "Repeat delay (ms)",
        [
            "Délai de répétition (ms)",
            "Wiederholungsverzögerung (ms)",
            "Ritardo di ripetizione (ms)",
            "Retardo de repetición (ms)",
            "Atraso de repetição (ms)",
        ],
    ),
    (
        "Repeat rate (/s)",
        [
            "Vitesse de répétition (/s)",
            "Wiederholungsrate (/s)",
            "Velocità di ripetizione (/s)",
            "Velocidad de repetición (/s)",
            "Velocidade de repetição (/s)",
        ],
    ),
    (
        "Test area",
        [
            "Zone d'essai",
            "Testbereich",
            "Area di prova",
            "Área de prueba",
            "Área de teste",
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
        "Automatic (from locale)",
        [
            "Automatique (d'après la locale)",
            "Automatisch (nach Locale)",
            "Automatico (dalla locale)",
            "Automático (según la locale)",
            "Automático (pela locale)",
        ],
    ),
    (
        "Session locale",
        [
            "Locale de session",
            "Sitzungs-Locale",
            "Locale di sessione",
            "Locale de sesión",
            "Locale da sessão",
        ],
    ),
    (
        "Applications language",
        [
            "Langue des applications",
            "Sprache der Anwendungen",
            "Lingua delle applicazioni",
            "Idioma de las aplicaciones",
            "Idioma das aplicações",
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
        ["Nombres", "Zahlen", "Numeri", "Números", "Números"],
    ),
    (
        "Currency",
        ["Monnaie", "Währung", "Valuta", "Moneda", "Moeda"],
    ),
    ("Paper", ["Papier", "Papier", "Carta", "Papel", "Papel"]),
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
        "Same as language",
        [
            "Identique à la langue",
            "Wie Sprache",
            "Come la lingua",
            "Igual que el idioma",
            "Igual ao idioma",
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
        "Set as default",
        [
            "Définir par défaut",
            "Als Standard festlegen",
            "Imposta come predefinita",
            "Establecer como predeterminada",
            "Definir como predefinida",
        ],
    ),
    (
        "Test page",
        [
            "Page de test",
            "Testseite",
            "Pagina di prova",
            "Página de prueba",
            "Página de teste",
        ],
    ),
    (
        "Add or manage…",
        [
            "Ajouter ou gérer…",
            "Hinzufügen oder verwalten …",
            "Aggiungi o gestisci…",
            "Añadir o gestionar…",
            "Adicionar ou gerir…",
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
        "No printers",
        [
            "Aucune imprimante",
            "Keine Drucker",
            "Nessuna stampante",
            "Ninguna impresora",
            "Ninguna impresora",
        ],
    ),
    (
        "CUPS is not installed",
        [
            "CUPS n'est pas installé",
            "CUPS ist nicht installiert",
            "CUPS non è installato",
            "CUPS no está instalado",
            "O CUPS não está instalado",
        ],
    ),
    (
        "Workspace names",
        [
            "Noms des bureaux",
            "Namen der Arbeitsflächen",
            "Nomi delle aree di lavoro",
            "Nombres de los escritorios",
            "Nomes das áreas de trabalho",
        ],
    ),
    (
        "Add workspace",
        [
            "Ajouter un bureau",
            "Arbeitsfläche hinzufügen",
            "Aggiungi area di lavoro",
            "Añadir escritorio",
            "Adicionar área de trabalho",
        ],
    ),
    (
        "Remove last",
        [
            "Retirer le dernier",
            "Letzten entfernen",
            "Rimuovi l'ultimo",
            "Quitar el último",
            "Remover o último",
        ],
    ),
    (
        "New window placement",
        [
            "Placement des nouvelles fenêtres",
            "Platzierung neuer Fenster",
            "Posizionamento delle nuove finestre",
            "Ubicación de las ventanas nuevas",
            "Posicionamento das novas janelas",
        ],
    ),
    (
        "Smart",
        [
            "Intelligent",
            "Intelligent",
            "Intelligente",
            "Inteligente",
            "Inteligente",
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
        ["Centré", "Zentriert", "Centrato", "Centrado", "Centrado"],
    ),
    (
        "Saved and applied",
        [
            "Enregistré et appliqué",
            "Gespeichert und angewendet",
            "Salvato e applicato",
            "Guardado y aplicado",
            "Guardado e aplicado",
        ],
    ),
    (
        "Applied (not saved)",
        [
            "Appliqué (non enregistré)",
            "Angewendet (nicht gespeichert)",
            "Applicato (non salvato)",
            "Aplicado (sin guardar)",
            "Aplicado (não guardado)",
        ],
    ),
    (
        "Waystep is not responding",
        [
            "Waystep ne répond pas",
            "Waystep antwortet nicht",
            "Waystep non risponde",
            "Waystep no responde",
            "O Waystep não responde",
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
