// SPDX-License-Identifier: GPL-3.0-or-later
//! Traductions de l'interface de Waystep. Le français est la langue source :
//! `tr("Fenêtres")` rend « Windows », « Fenster », « Finestre », « Ventanas »
//! ou « Janelas » selon la langue choisie, et le texte d'origine pour toute
//! chaîne inconnue (libellés de l'utilisateur…).
//!
//! # Rôle dans l'ensemble
//!
//! Le code de Waystep écrit ses textes directement en français et les fait
//! passer par [`tr`] au moment de les afficher. Il n'y a pas de fichiers de
//! traduction externes : toutes les traductions sont dans la table
//! `TABLE`, compilée dans l'exécutable. Le compositeur (module `i18n` du
//! crate `waystep`) choisit la langue au démarrage et à chaque rechargement
//! de la configuration avec [`set`] : soit la langue imposée par la
//! configuration, soit celle déduite de la locale ([`from_locale`],
//! [`from_env`]), le français par défaut.
//!
//! # Notions Rust rencontrées ici
//!
//! - **Variable globale atomique** : la langue courante est stockée dans un
//!   `static` de type `AtomicU8`. Rust interdit de modifier une variable
//!   globale ordinaire sans `unsafe`, car plusieurs fils d'exécution
//!   pourraient y accéder en même temps ; un type atomique rend ces lectures
//!   et écritures sûres sans verrou.
//! - **Conversion d'`enum` en entier** (`lang as u8`) : chaque variante
//!   d'une `enum` sans données a un numéro, attribué dans l'ordre de
//!   déclaration à partir de 0.
//! - **Élision des durées de vie** : `fn tr(fr: &str) -> &str` ne précise
//!   pas de durée de vie ; le compilateur considère que le résultat peut
//!   vivre aussi longtemps que l'argument. C'est vrai ici : on renvoie soit
//!   l'argument, soit un texte `'static` de la table, qui vit plus longtemps.
//! - **`Mutex`** (dans les tests) : verrou d'exclusion mutuelle ; un seul
//!   fil à la fois peut détenir le verrou, les autres attendent.

use std::sync::atomic::{AtomicU8, Ordering};

/// Langues de l'interface. `Fr` est la langue source : ses textes sont les
/// clés de la table et n'ont pas besoin d'y être traduits.
///
/// L'ordre des variantes compte : il fixe le numéro stocké par [`set`] et
/// relu par [`current`].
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
    /// Colonne de traduction dans la table (0 : anglais…), `None` pour la
    /// langue source.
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

/// Langue courante, sous forme du numéro de la variante de [`Lang`] (0 :
/// français). Globale au programme : tout appel à [`tr`] l'utilise.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Change la langue de l'interface pour tout le programme.
///
/// `Ordering::Relaxed` : aucune garantie d'ordre avec les autres accès
/// mémoire n'est demandée, seule compte la valeur de la langue elle-même.
/// Les textes déjà affichés ne sont pas retraduits : c'est au compositeur de
/// les redessiner.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Langue courante. Un numéro inconnu (impossible si l'on passe par
/// [`set`]) retombe sur le français.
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

/// Langue d'après une locale (`fr_FR.UTF-8`, `de_DE`…) : préfixe à deux
/// lettres, insensible à la casse ; anglais pour toute langue inconnue ;
/// `None` si la locale est vide ou neutre (C, POSIX).
///
/// Seul le code de langue compte : la région (`_BR`), l'encodage (`.UTF-8`)
/// et le modificateur (`@euro`) sont ignorés. `get(..2)` renvoie `None` si
/// la chaîne a moins de deux octets, au lieu de provoquer une erreur comme
/// le ferait l'indexation directe `l[..2]`.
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

/// Langue des messages de l'environnement (LC_ALL, LC_MESSAGES, LANG).
///
/// Les variables sont consultées dans l'ordre de priorité de POSIX : la
/// première définie et non vide décide, même si elle désigne une locale
/// neutre (`C`), auquel cas le résultat est `None`.
pub fn from_env() -> Option<Lang> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .and_then(|v| from_locale(&v))
}

/// Traduction d'un texte français de l'interface. Une cellule vide retombe
/// sur l'anglais.
///
/// En français, le texte est rendu tel quel, sans recherche. Sinon, on
/// cherche la ligne dont la clé est exactement `fr` ; un texte absent de la
/// table (nom de bureau ou libellé choisi par l'utilisateur, par exemple)
/// est rendu tel quel. La recherche parcourt la table en entier, ce qui
/// reste rapide pour quelques centaines de lignes.
pub fn tr(fr: &str) -> &str {
    match current() {
        Lang::Fr => fr,
        lang => translate(fr, lang).unwrap_or(fr),
    }
}

/// Cherche la traduction de `fr` dans `lang`. `None` si la langue est le
/// français ou si le texte n'est pas dans la table : les deux `?` arrêtent
/// la fonction dès qu'une étape ne donne rien.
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

/// Nom d'un bureau : les noms par défaut (« Bureau 3 ») suivent la langue.
///
/// Seuls les noms de la forme exacte « Bureau » + espace + chiffres sont
/// traduits ; un nom choisi par l'utilisateur (« Web ») est rendu tel quel.
/// Le numéro ne passe pas par la table, d'où une fonction dédiée plutôt
/// qu'un appel à [`tr`]. `let ... else` sort de la fonction quand le motif
/// ne correspond pas.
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

/// Traductions d'un texte français : [anglais, allemand, italien, espagnol,
/// portugais]. Le français, langue source, est la clé.
type Row = (&'static str, [&'static str; 5]);

/// Table des traductions, regroupée par thème (menus du compositeur,
/// catégories d'applications, outil de préférences…).
///
/// Chaque ligne associe un texte français, tel qu'il est écrit dans le code
/// appelant [`tr`], à ses cinq traductions dans l'ordre de [`Row`]. Pour
/// ajouter un texte traduisible, on ajoute une ligne ici avec la même clé
/// exacte (ponctuation et majuscules comprises) ; les tests vérifient
/// qu'aucune clé n'apparaît deux fois et qu'aucune cellule n'est vide.
///
/// `&[Row]` est une tranche : la longueur n'a pas à être écrite dans le
/// type, contrairement à un tableau `[Row; N]`. Étant une `const`, la table
/// est entièrement construite à la compilation.
const TABLE: &[Row] = &[
    // Menus du compositeur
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
        "Retirer du dock",
        [
            "Remove from dock",
            "Aus dem Dock entfernen",
            "Rimuovi dal dock",
            "Quitar del dock",
            "Remover do dock",
        ],
    ),
    ("Dock", ["Dock", "Dock", "Dock", "Dock", "Dock"]),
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
    // Catégories d'applications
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
    // Outil de préférences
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

// Tests de la table (unicité, complétude), de la traduction et de ses
// replis, des noms de bureau et de la lecture des locales.
#[cfg(test)]
mod tests {
    use super::*;

    /// La langue courante est globale : les tests qui la changent passent
    /// l'un après l'autre.
    ///
    /// `cargo test` exécute les tests en parallèle ; chaque test qui appelle
    /// `set` prend d'abord ce verrou. Si un test a échoué en le détenant, le
    /// verrou est dit « empoisonné » : `unwrap_or_else(|e| e.into_inner())`
    /// le récupère quand même, pour que les autres tests s'exécutent.
    static LANG: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Une clé en double rendrait la seconde ligne inaccessible, puisque
    /// `translate` s'arrête à la première trouvée.
    #[test]
    fn table_has_no_duplicates() {
        let mut keys: Vec<_> = TABLE.iter().map(|(f, _)| *f).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    /// Toutes les cellules sont remplies : le repli sur l'anglais de
    /// `translate` reste une sécurité, pas un comportement attendu.
    #[test]
    fn table_is_fully_translated() {
        for (fr, row) in TABLE {
            for (i, cell) in row.iter().enumerate() {
                assert!(!cell.is_empty(), "« {fr} » : colonne {i} vide");
            }
        }
    }

    /// Traduction dans chaque langue, et texte inconnu rendu tel quel.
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

    /// Région, encodage et modificateur ignorés ; langue non prise en charge
    /// → anglais ; locale neutre ou vide → `None`. Ce test ne touche pas à
    /// la langue courante, il n'a donc pas besoin du verrou.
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
