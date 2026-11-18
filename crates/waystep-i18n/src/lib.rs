// SPDX-License-Identifier: GPL-3.0-or-later
//! Translations of Waystep's user interface. French is the source language:
//! `tr("Fenêtres")` returns "Windows", "Fenster", "Finestre", "Ventanas" or
//! "Janelas" depending on the chosen language, and the original text for any
//! unknown string (user labels…).
//!
//! # Role in the whole
//!
//! Waystep's code writes its texts directly in French and passes them
//! through [`tr`] when displaying them. There are no external translation
//! files: all translations live in the `TABLE` table, compiled into the
//! executable. The compositor (module `i18n` of the `waystep` crate) chooses
//! the language at startup and on every configuration reload with [`set`]:
//! either the language forced by the configuration, or the one derived from
//! the locale ([`from_locale`], [`from_env`]), French by default.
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
//! - **Lifetime elision**: `fn tr(fr: &str) -> &str` does not spell out a
//!   lifetime; the compiler assumes the result may live as long as the
//!   argument. That holds here: the function returns either the argument or
//!   a `'static` text from the table, which lives longer.
//! - **`Mutex`** (in the tests): mutual exclusion lock; only one thread at a
//!   time can hold the lock, the others wait.

use std::sync::atomic::{AtomicU8, Ordering};

/// Interface languages. `Fr` is the source language: its texts are the keys
/// of the table and do not need to be translated there.
///
/// The order of the variants matters: it fixes the number stored by [`set`]
/// and read back by [`current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
    De,
    It,
    Es,
    Pt,
}

impl Lang {
    /// Translation column in the table (0: English…), `None` for the source
    /// language.
    fn column(self) -> Option<usize> {
        match self {
            Lang::Fr => None,
            Lang::En => Some(0),
            Lang::De => Some(1),
            Lang::It => Some(2),
            Lang::Es => Some(3),
            Lang::Pt => Some(4),
        }
    }
}

/// Current language, as the number of the [`Lang`] variant (0: French).
/// Global to the program: every call to [`tr`] uses it.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Changes the interface language for the whole program.
///
/// `Ordering::Relaxed`: no ordering guarantee with respect to other memory
/// accesses is requested; only the value of the language itself matters.
/// Texts already displayed are not retranslated: it is up to the compositor
/// to redraw them.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Current language. An unknown number (impossible when going through
/// [`set`]) falls back to French.
pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::De,
        3 => Lang::It,
        4 => Lang::Es,
        5 => Lang::Pt,
        _ => Lang::Fr,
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

/// Translation of a French interface text. An empty cell falls back to
/// English.
///
/// In French, the text is returned as is, without any lookup. Otherwise the
/// row whose key is exactly `fr` is looked up; a text missing from the table
/// (a workspace name or a label chosen by the user, for example) is
/// returned as is. The lookup scans the whole table, which stays fast for a
/// few hundred rows.
pub fn tr(fr: &str) -> &str {
    match current() {
        Lang::Fr => fr,
        lang => translate(fr, lang).unwrap_or(fr),
    }
}

/// Looks up the translation of `fr` in `lang`. `None` if the language is
/// French or if the text is not in the table: the two `?` stop the function
/// as soon as a step yields nothing.
fn translate(fr: &str, lang: Lang) -> Option<&'static str> {
    let col = lang.column()?;
    let row = TABLE.iter().find(|(f, _)| *f == fr)?.1;
    let cell = row[col];
    if cell.is_empty() {
        Some(row[0])
    } else {
        Some(cell)
    }
}

/// Name of a workspace: the default names ("Bureau 3") follow the language.
///
/// Only names of the exact form "Bureau" + space + digits are translated; a
/// name chosen by the user ("Web") is returned as is. The number does not go
/// through the table, hence a dedicated function rather than a call to
/// [`tr`]. `let ... else` leaves the function when the pattern does not
/// match.
pub fn workspace_name(name: &str) -> String {
    let Some(n) = name.strip_prefix("Bureau ") else {
        return name.to_owned();
    };
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
        return name.to_owned();
    }
    match current() {
        Lang::Fr => name.to_owned(),
        Lang::En => format!("Desktop {n}"),
        Lang::De => format!("Arbeitsfläche {n}"),
        Lang::It => format!("Scrivania {n}"),
        Lang::Es => format!("Escritorio {n}"),
        Lang::Pt => format!("Área de trabalho {n}"),
    }
}

/// Translations of a French text: [English, German, Italian, Spanish,
/// Portuguese]. French, the source language, is the key.
type Row = (&'static str, [&'static str; 5]);

/// Translation table, grouped by topic (compositor menus, application
/// categories, preferences tool…).
///
/// Each row maps a French text, exactly as written in the code calling
/// [`tr`], to its five translations in the order of [`Row`]. To add a
/// translatable text, add a row here with the very same key (punctuation
/// and capitalization included); the tests check that no key appears twice
/// and that no cell is empty.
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
        "Aucune application",
        [
            "No applications",
            "Keine Anwendungen",
            "Nessuna applicazione",
            "Ninguna aplicación",
            "Nenhuma aplicação",
        ],
    ),
    (
        "Fenêtres",
        ["Windows", "Fenster", "Finestre", "Ventanas", "Janelas"],
    ),
    (
        "Fenêtre",
        ["Window", "Fenster", "Finestra", "Ventana", "Janela"],
    ),
    (
        "Aucune fenêtre",
        [
            "No windows",
            "Keine Fenster",
            "Nessuna finestra",
            "Ninguna ventana",
            "Nenhuma janela",
        ],
    ),
    (
        "(sans titre)",
        [
            "(untitled)",
            "(unbenannt)",
            "(senza titolo)",
            "(sin título)",
            "(sem título)",
        ],
    ),
    (
        "(miniaturisée)",
        [
            "(miniaturized)",
            "(miniaturisiert)",
            "(miniaturizzata)",
            "(miniaturizada)",
            "(miniaturizada)",
        ],
    ),
    (
        "Bureaux",
        [
            "Workspaces",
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
        "Quitter Waystep",
        [
            "Exit Waystep",
            "Waystep beenden",
            "Esci da Waystep",
            "Salir de Waystep",
            "Sair do Waystep",
        ],
    ),
    (
        "Maximiser",
        [
            "Maximize",
            "Maximieren",
            "Ingrandisci",
            "Maximizar",
            "Maximizar",
        ],
    ),
    (
        "Restaurer",
        [
            "Unmaximize",
            "Wiederherstellen",
            "Ripristina",
            "Restaurar",
            "Restaurar",
        ],
    ),
    (
        "Plein écran",
        [
            "Fullscreen",
            "Vollbild",
            "Schermo intero",
            "Pantalla completa",
            "Ecrã inteiro",
        ],
    ),
    (
        "Quitter le plein écran",
        [
            "Leave fullscreen",
            "Vollbild verlassen",
            "Esci da schermo intero",
            "Salir de pantalla completa",
            "Sair do ecrã inteiro",
        ],
    ),
    (
        "Miniaturiser",
        [
            "Miniaturize",
            "Miniaturisieren",
            "Miniaturizza",
            "Miniaturizar",
            "Miniaturizar",
        ],
    ),
    (
        "Enrouler",
        ["Shade", "Einrollen", "Arrotola", "Enrollar", "Enrolar"],
    ),
    (
        "Dérouler",
        [
            "Unshade",
            "Ausrollen",
            "Srotola",
            "Desenrollar",
            "Desenrolar",
        ],
    ),
    (
        "Déplacer vers",
        [
            "Move to",
            "Verschieben nach",
            "Sposta in",
            "Mover a",
            "Mover para",
        ],
    ),
    (
        "Ancrer",
        ["Snap", "Einrasten", "Aggancia", "Anclar", "Ancorar"],
    ),
    (
        "Moitié gauche",
        [
            "Left half",
            "Linke Hälfte",
            "Metà sinistra",
            "Mitad izquierda",
            "Metade esquerda",
        ],
    ),
    (
        "Moitié droite",
        [
            "Right half",
            "Rechte Hälfte",
            "Metà destra",
            "Mitad derecha",
            "Metade direita",
        ],
    ),
    (
        "Moitié haute",
        [
            "Top half",
            "Obere Hälfte",
            "Metà superiore",
            "Mitad superior",
            "Metade superior",
        ],
    ),
    (
        "Moitié basse",
        [
            "Bottom half",
            "Untere Hälfte",
            "Metà inferiore",
            "Mitad inferior",
            "Metade inferior",
        ],
    ),
    (
        "Quart haut gauche",
        [
            "Top-left quarter",
            "Oben links",
            "Quarto in alto a sinistra",
            "Cuarto superior izquierdo",
            "Quarto superior esquerdo",
        ],
    ),
    (
        "Quart haut droit",
        [
            "Top-right quarter",
            "Oben rechts",
            "Quarto in alto a destra",
            "Cuarto superior derecho",
            "Quarto superior direito",
        ],
    ),
    (
        "Quart bas gauche",
        [
            "Bottom-left quarter",
            "Unten links",
            "Quarto in basso a sinistra",
            "Cuarto inferior izquierdo",
            "Quarto inferior esquerdo",
        ],
    ),
    (
        "Quart bas droit",
        [
            "Bottom-right quarter",
            "Unten rechts",
            "Quarto in basso a destra",
            "Cuarto inferior derecho",
            "Quarto inferior direito",
        ],
    ),
    (
        "Libérer",
        ["Unsnap", "Lösen", "Rilascia", "Soltar", "Soltar"],
    ),
    (
        "Garder dans le dock",
        [
            "Keep in dock",
            "Im Dock behalten",
            "Mantieni nel dock",
            "Mantener en el dock",
            "Manter no dock",
        ],
    ),
    (
        "Lancer",
        ["Launch", "Starten", "Avvia", "Iniciar", "Iniciar"],
    ),
    (
        "Poser sur le bureau",
        [
            "Pin to desktop",
            "Auf den Schreibtisch legen",
            "Posa sulla scrivania",
            "Poner en el escritorio",
            "Colocar na área de trabalho",
        ],
    ),
    (
        "Retirer du dock",
        [
            "Remove from dock",
            "Aus dem Dock entfernen",
            "Rimuovi dal dock",
            "Quitar del dock",
            "Remover do dock",
        ],
    ),
    (
        "Retirer du bureau",
        [
            "Remove from desktop",
            "Vom Schreibtisch entfernen",
            "Rimuovi dalla scrivania",
            "Quitar del escritorio",
            "Remover da área de trabalho",
        ],
    ),
    ("Dock", ["Dock", "Dock", "Dock", "Dock", "Dock"]),
    (
        "Bureau",
        [
            "Desktop",
            "Schreibtisch",
            "Scrivania",
            "Escritorio",
            "Área de trabalho",
        ],
    ),
    (
        "Thème Window Maker",
        [
            "Window Maker theme",
            "Window-Maker-Thema",
            "Tema Window Maker",
            "Tema Window Maker",
            "Tema Window Maker",
        ],
    ),
    (
        "Réglages…",
        [
            "Settings…",
            "Einstellungen…",
            "Impostazioni…",
            "Ajustes…",
            "Definições…",
        ],
    ),
    (
        "Nouveau bureau",
        [
            "New workspace",
            "Neue Arbeitsfläche",
            "Nuovo desktop",
            "Nuevo escritorio",
            "Nova área de trabalho",
        ],
    ),
    (
        "Supprimer le dernier bureau",
        [
            "Remove last workspace",
            "Letzte Arbeitsfläche entfernen",
            "Rimuovi l'ultimo desktop",
            "Eliminar el último escritorio",
            "Remover a última área de trabalho",
        ],
    ),
    (
        "Renommer le bureau…",
        [
            "Rename workspace…",
            "Arbeitsfläche umbenennen…",
            "Rinomina il desktop…",
            "Renombrar el escritorio…",
            "Renomear a área de trabalho…",
        ],
    ),
    (
        "Nom du bureau",
        [
            "Workspace name",
            "Name der Arbeitsfläche",
            "Nome del desktop",
            "Nombre del escritorio",
            "Nome da área de trabalho",
        ],
    ),
    (
        "Déplacer / redimensionner",
        [
            "Move / resize",
            "Verschieben / Größe ändern",
            "Sposta / ridimensiona",
            "Mover / redimensionar",
            "Mover / redimensionar",
        ],
    ),
    (
        "Maximiser verticalement",
        [
            "Maximize vertically",
            "Vertikal maximieren",
            "Massimizza verticalmente",
            "Maximizar verticalmente",
            "Maximizar verticalmente",
        ],
    ),
    (
        "Maximiser horizontalement",
        [
            "Maximize horizontally",
            "Horizontal maximieren",
            "Massimizza orizzontalmente",
            "Maximizar horizontalmente",
            "Maximizar horizontalmente",
        ],
    ),
    (
        "Sans barre de titre",
        [
            "No titlebar",
            "Ohne Titelleiste",
            "Senza barra del titolo",
            "Sin barra de título",
            "Sem barra de título",
        ],
    ),
    (
        "Hors de la liste des fenêtres",
        [
            "Skip window list",
            "Nicht in der Fensterliste",
            "Escludi dall'elenco finestre",
            "Fuera de la lista de ventanas",
            "Fora da lista de janelas",
        ],
    ),
    (
        "Retenir pour cette application",
        [
            "Remember for this application",
            "Für diese Anwendung merken",
            "Ricorda per questa applicazione",
            "Recordar para esta aplicación",
            "Lembrar para esta aplicação",
        ],
    ),
    (
        "Oublier les attributs de l'application",
        [
            "Forget application attributes",
            "Anwendungsattribute vergessen",
            "Dimentica gli attributi dell'applicazione",
            "Olvidar los atributos de la aplicación",
            "Esquecer os atributos da aplicação",
        ],
    ),
    ("Thèmes", ["Themes", "Themen", "Temi", "Temas", "Temas"]),
    (
        "Métal brossé (Enlightenment)",
        [
            "Brushed metal (Enlightenment)",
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
        "Toujours au-dessus",
        [
            "Always on top",
            "Immer im Vordergrund",
            "Sempre in primo piano",
            "Siempre encima",
            "Sempre por cima",
        ],
    ),
    (
        "Toujours en dessous",
        [
            "Always at bottom",
            "Immer im Hintergrund",
            "Sempre sotto",
            "Siempre debajo",
            "Sempre por baixo",
        ],
    ),
    (
        "Sur tous les bureaux",
        [
            "On all workspaces",
            "Auf allen Arbeitsflächen",
            "Su tutti i desktop",
            "En todos los escritorios",
            "Em todas as áreas de trabalho",
        ],
    ),
    (
        "Montrer",
        ["Unhide", "Zeigen", "Mostra", "Mostrar", "Mostrar"],
    ),
    (
        "Cacher",
        ["Hide", "Verbergen", "Nascondi", "Ocultar", "Ocultar"],
    ),
    (
        "Cacher les autres",
        [
            "Hide others",
            "Andere verbergen",
            "Nascondi le altre",
            "Ocultar las demás",
            "Ocultar as outras",
        ],
    ),
    (
        "Fermer les fenêtres",
        [
            "Close windows",
            "Fenster schließen",
            "Chiudi le finestre",
            "Cerrar las ventanas",
            "Fechar as janelas",
        ],
    ),
    (
        "Retirer du Clip",
        [
            "Remove from Clip",
            "Aus dem Clip entfernen",
            "Rimuovi dal Clip",
            "Quitar del Clip",
            "Remover do Clip",
        ],
    ),
    (
        "Garder dans le Clip",
        [
            "Keep in Clip",
            "Im Clip behalten",
            "Mantieni nel Clip",
            "Mantener en el Clip",
            "Manter no Clip",
        ],
    ),
    (
        "Retirer du tiroir",
        [
            "Remove from drawer",
            "Aus der Schublade entfernen",
            "Rimuovi dal cassetto",
            "Quitar del cajón",
            "Remover da gaveta",
        ],
    ),
    (
        "Tiroir",
        ["Drawer", "Schublade", "Cassetto", "Cajón", "Gaveta"],
    ),
    (
        "Nouveau tiroir",
        [
            "New drawer",
            "Neue Schublade",
            "Nuovo cassetto",
            "Nuevo cajón",
            "Nova gaveta",
        ],
    ),
    (
        "Ouvrir le tiroir",
        [
            "Open drawer",
            "Schublade öffnen",
            "Apri il cassetto",
            "Abrir el cajón",
            "Abrir a gaveta",
        ],
    ),
    (
        "Fermer le tiroir",
        [
            "Close drawer",
            "Schublade schließen",
            "Chiudi il cassetto",
            "Cerrar el cajón",
            "Fechar a gaveta",
        ],
    ),
    (
        "Replier les icônes",
        [
            "Collapse icons",
            "Symbole einklappen",
            "Comprimi le icone",
            "Plegar los iconos",
            "Recolher os ícones",
        ],
    ),
    (
        "Déplier les icônes",
        [
            "Expand icons",
            "Symbole ausklappen",
            "Espandi le icone",
            "Desplegar los iconos",
            "Expandir os ícones",
        ],
    ),
    (
        "Attirer les icônes",
        [
            "Autoattract icons",
            "Symbole anziehen",
            "Attira le icone",
            "Atraer los iconos",
            "Atrair os ícones",
        ],
    ),
    (
        "Fermer",
        ["Close", "Schließen", "Chiudi", "Cerrar", "Fechar"],
    ),
    (
        "Tuer l'application",
        [
            "Kill application",
            "Anwendung beenden (erzwingen)",
            "Termina applicazione",
            "Forzar cierre",
            "Forçar encerramento",
        ],
    ),
    (
        "Préférences",
        [
            "Preferences",
            "Einstellungen",
            "Preferenze",
            "Preferencias",
            "Preferências",
        ],
    ),
    // Application categories
    (
        "Multimédia",
        [
            "Multimedia",
            "Multimedia",
            "Multimedia",
            "Multimedia",
            "Multimédia",
        ],
    ),
    (
        "Développement",
        [
            "Development",
            "Entwicklung",
            "Sviluppo",
            "Desarrollo",
            "Desenvolvimento",
        ],
    ),
    (
        "Éducation",
        [
            "Education",
            "Bildung",
            "Istruzione",
            "Educación",
            "Educação",
        ],
    ),
    ("Jeux", ["Games", "Spiele", "Giochi", "Juegos", "Jogos"]),
    (
        "Graphisme",
        ["Graphics", "Grafik", "Grafica", "Gráficos", "Gráficos"],
    ),
    (
        "Internet",
        ["Internet", "Internet", "Internet", "Internet", "Internet"],
    ),
    (
        "Bureautique",
        ["Office", "Büro", "Ufficio", "Oficina", "Escritório"],
    ),
    (
        "Sciences",
        ["Science", "Wissenschaft", "Scienze", "Ciencias", "Ciências"],
    ),
    (
        "Réglages",
        [
            "Settings",
            "Einstellungen",
            "Impostazioni",
            "Ajustes",
            "Definições",
        ],
    ),
    (
        "Système",
        ["System", "System", "Sistema", "Sistema", "Sistema"],
    ),
    (
        "Accessoires",
        [
            "Accessories",
            "Zubehör",
            "Accessori",
            "Accesorios",
            "Acessórios",
        ],
    ),
    ("Autres", ["Other", "Andere", "Altro", "Outras", "Outras"]),
    // Preferences tool
    (
        "Préférences de Waystep",
        [
            "Waystep Preferences",
            "Waystep-Einstellungen",
            "Preferenze di Waystep",
            "Preferencias de Waystep",
            "Preferências do Waystep",
        ],
    ),
    (
        "Écrans",
        ["Displays", "Bildschirme", "Schermi", "Pantallas", "Ecrãs"],
    ),
    (
        "Clavier",
        ["Keyboard", "Tastatur", "Tastiera", "Teclado", "Teclado"],
    ),
    (
        "Langue et région",
        [
            "Language & Region",
            "Sprache & Region",
            "Lingua e regione",
            "Idioma y región",
            "Idioma e região",
        ],
    ),
    (
        "Imprimantes",
        [
            "Printers",
            "Drucker",
            "Stampanti",
            "Impresoras",
            "Impressoras",
        ],
    ),
    (
        "Bureaux et fenêtres",
        [
            "Workspaces & Windows",
            "Arbeitsflächen & Fenster",
            "Aree di lavoro e finestre",
            "Escritorios y ventanas",
            "Áreas de trabalho e janelas",
        ],
    ),
    (
        "Appliquer",
        ["Apply", "Anwenden", "Applica", "Aplicar", "Aplicar"],
    ),
    (
        "Enregistrer",
        ["Save", "Speichern", "Salva", "Guardar", "Guardar"],
    ),
    (
        "Annuler",
        [
            "Revert",
            "Zurücksetzen",
            "Ripristina",
            "Revertir",
            "Reverter",
        ],
    ),
    (
        "Résolution",
        [
            "Resolution",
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
        "Échelle",
        ["Scale", "Skalierung", "Scala", "Escala", "Escala"],
    ),
    (
        "Position",
        ["Position", "Position", "Posizione", "Posición", "Posição"],
    ),
    (
        "Paysage",
        [
            "Landscape",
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
        "Paysage retourné",
        [
            "Landscape (flipped)",
            "Querformat (gedreht)",
            "Orizzontale (capovolto)",
            "Horizontal (invertido)",
            "Horizontal (invertido)",
        ],
    ),
    (
        "Portrait retourné",
        [
            "Portrait (flipped)",
            "Hochformat (gedreht)",
            "Verticale (capovolto)",
            "Vertical (invertido)",
            "Vertical (invertido)",
        ],
    ),
    (
        "Disposition",
        [
            "Layout",
            "Belegung",
            "Disposizione",
            "Disposición",
            "Disposição",
        ],
    ),
    (
        "Variante",
        ["Variant", "Variante", "Variante", "Variante", "Variante"],
    ),
    (
        "Options XKB",
        [
            "XKB options",
            "XKB-Optionen",
            "Opzioni XKB",
            "Opciones XKB",
            "Opções XKB",
        ],
    ),
    (
        "Délai de répétition (ms)",
        [
            "Repeat delay (ms)",
            "Wiederholungsverzögerung (ms)",
            "Ritardo di ripetizione (ms)",
            "Retardo de repetición (ms)",
            "Atraso de repetição (ms)",
        ],
    ),
    (
        "Vitesse de répétition (/s)",
        [
            "Repeat rate (/s)",
            "Wiederholungsrate (/s)",
            "Velocità di ripetizione (/s)",
            "Velocidad de repetición (/s)",
            "Velocidade de repetição (/s)",
        ],
    ),
    (
        "Zone d'essai",
        [
            "Test area",
            "Testbereich",
            "Area di prova",
            "Área de prueba",
            "Área de teste",
        ],
    ),
    (
        "Langue de Waystep",
        [
            "Waystep language",
            "Waystep-Sprache",
            "Lingua di Waystep",
            "Idioma de Waystep",
            "Idioma do Waystep",
        ],
    ),
    (
        "Automatique (d'après la locale)",
        [
            "Automatic (from locale)",
            "Automatisch (nach Locale)",
            "Automatico (dalla locale)",
            "Automático (según la locale)",
            "Automático (pela locale)",
        ],
    ),
    (
        "Locale de session",
        [
            "Session locale",
            "Sitzungs-Locale",
            "Locale di sessione",
            "Locale de sesión",
            "Locale da sessão",
        ],
    ),
    (
        "Langue des applications",
        [
            "Applications language",
            "Sprache der Anwendungen",
            "Lingua delle applicazioni",
            "Idioma de las aplicaciones",
            "Idioma das aplicações",
        ],
    ),
    (
        "Dates et heures",
        [
            "Dates and times",
            "Datum und Uhrzeit",
            "Date e ore",
            "Fecha y hora",
            "Data e hora",
        ],
    ),
    (
        "Nombres",
        ["Numbers", "Zahlen", "Numeri", "Números", "Números"],
    ),
    (
        "Monnaie",
        ["Currency", "Währung", "Valuta", "Moneda", "Moeda"],
    ),
    ("Papier", ["Paper", "Papier", "Carta", "Papel", "Papel"]),
    (
        "Unités de mesure",
        [
            "Measurement units",
            "Maßeinheiten",
            "Unità di misura",
            "Unidades de medida",
            "Unidades de medida",
        ],
    ),
    (
        "Identique à la langue",
        [
            "Same as language",
            "Wie Sprache",
            "Come la lingua",
            "Igual que el idioma",
            "Igual ao idioma",
        ],
    ),
    (
        "Imprimante par défaut",
        [
            "Default printer",
            "Standarddrucker",
            "Stampante predefinita",
            "Impresora predeterminada",
            "Impressora predefinida",
        ],
    ),
    (
        "Définir par défaut",
        [
            "Set as default",
            "Als Standard festlegen",
            "Imposta come predefinita",
            "Establecer como predeterminada",
            "Definir como predefinida",
        ],
    ),
    (
        "Page de test",
        [
            "Test page",
            "Testseite",
            "Pagina di prova",
            "Página de prueba",
            "Página de teste",
        ],
    ),
    (
        "Ajouter ou gérer…",
        [
            "Add or manage…",
            "Hinzufügen oder verwalten …",
            "Aggiungi o gestisci…",
            "Añadir o gestionar…",
            "Adicionar ou gerir…",
        ],
    ),
    (
        "Actualiser",
        [
            "Refresh",
            "Aktualisieren",
            "Aggiorna",
            "Actualizar",
            "Atualizar",
        ],
    ),
    (
        "Aucune imprimante",
        [
            "No printers",
            "Keine Drucker",
            "Nessuna stampante",
            "Ninguna impresora",
            "Ninguna impresora",
        ],
    ),
    (
        "CUPS n'est pas installé",
        [
            "CUPS is not installed",
            "CUPS ist nicht installiert",
            "CUPS non è installato",
            "CUPS no está instalado",
            "O CUPS não está instalado",
        ],
    ),
    (
        "Noms des bureaux",
        [
            "Workspace names",
            "Namen der Arbeitsflächen",
            "Nomi delle aree di lavoro",
            "Nombres de los escritorios",
            "Nomes das áreas de trabalho",
        ],
    ),
    (
        "Ajouter un bureau",
        [
            "Add workspace",
            "Arbeitsfläche hinzufügen",
            "Aggiungi area di lavoro",
            "Añadir escritorio",
            "Adicionar área de trabalho",
        ],
    ),
    (
        "Retirer le dernier",
        [
            "Remove last",
            "Letzten entfernen",
            "Rimuovi l'ultimo",
            "Quitar el último",
            "Remover o último",
        ],
    ),
    (
        "Placement des nouvelles fenêtres",
        [
            "New window placement",
            "Platzierung neuer Fenster",
            "Posizionamento delle nuove finestre",
            "Ubicación de las ventanas nuevas",
            "Posicionamento das novas janelas",
        ],
    ),
    (
        "Intelligent",
        [
            "Smart",
            "Intelligent",
            "Intelligente",
            "Inteligente",
            "Inteligente",
        ],
    ),
    (
        "En cascade",
        [
            "Cascade",
            "Kaskadiert",
            "A cascata",
            "En cascada",
            "Em cascata",
        ],
    ),
    (
        "Centré",
        ["Centered", "Zentriert", "Centrato", "Centrado", "Centrado"],
    ),
    (
        "Enregistré et appliqué",
        [
            "Saved and applied",
            "Gespeichert und angewendet",
            "Salvato e applicato",
            "Guardado y aplicado",
            "Guardado e aplicado",
        ],
    ),
    (
        "Appliqué (non enregistré)",
        [
            "Applied (not saved)",
            "Angewendet (nicht gespeichert)",
            "Applicato (non salvato)",
            "Aplicado (sin guardar)",
            "Aplicado (não guardado)",
        ],
    ),
    (
        "Waystep ne répond pas",
        [
            "Waystep is not responding",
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

    /// Every cell is filled in: the English fallback of `translate` remains
    /// a safety net, not an expected behavior.
    #[test]
    fn table_is_fully_translated() {
        for (fr, row) in TABLE {
            for (i, cell) in row.iter().enumerate() {
                assert!(!cell.is_empty(), "« {fr} » : colonne {i} vide");
            }
        }
    }

    /// Translation into each language, and unknown text returned as is.
    #[test]
    fn translate_and_fallback() {
        let _lang = LANG.lock().unwrap_or_else(|e| e.into_inner());
        set(Lang::En);
        assert_eq!(tr("Fenêtres"), "Windows");
        assert_eq!(tr("Mon libellé"), "Mon libellé");
        set(Lang::De);
        assert_eq!(tr("Fenêtres"), "Fenster");
        assert_eq!(tr("Fermer"), "Schließen");
        set(Lang::It);
        assert_eq!(tr("Fenêtres"), "Finestre");
        set(Lang::Es);
        assert_eq!(tr("Fenêtres"), "Ventanas");
        set(Lang::Pt);
        assert_eq!(tr("Fenêtres"), "Janelas");
        assert_eq!(tr("Mon libellé"), "Mon libellé");
        set(Lang::Fr);
        assert_eq!(tr("Fenêtres"), "Fenêtres");
    }

    #[test]
    fn workspace_names() {
        let _lang = LANG.lock().unwrap_or_else(|e| e.into_inner());
        set(Lang::En);
        assert_eq!(workspace_name("Bureau 3"), "Desktop 3");
        set(Lang::De);
        assert_eq!(workspace_name("Bureau 3"), "Arbeitsfläche 3");
        set(Lang::It);
        assert_eq!(workspace_name("Bureau 3"), "Scrivania 3");
        set(Lang::Es);
        assert_eq!(workspace_name("Bureau 3"), "Escritorio 3");
        set(Lang::Pt);
        assert_eq!(workspace_name("Bureau 3"), "Área de trabalho 3");
        assert_eq!(workspace_name("Web"), "Web");
        set(Lang::Fr);
        assert_eq!(workspace_name("Bureau 3"), "Bureau 3");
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
