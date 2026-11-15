// SPDX-License-Identifier: GPL-3.0-or-later
//! Libellés des dock-apps, dans la langue de la locale (français, anglais,
//! allemand, italien, espagnol, portugais).
//!
//! # Rôle
//!
//! Toutes les dock-apps qui affichent du texte (date, batterie, disques…)
//! passent par [`Lang`] plutôt que d'écrire des chaînes en dur. La langue est
//! déterminée une fois au lancement par [`Lang::from_env`] (appelée dans
//! `launch`, voir `lib.rs`) puis transmise aux constructeurs des dock-apps.
//! Il n'y a pas de fichier de traduction externe : les tables sont compilées
//! dans le programme, ce qui suffit pour quelques dizaines de libellés courts
//! et évite toute dépendance.
//!
//! # Notions Rust rencontrées ici
//!
//! - `enum` : type qui prend une valeur parmi une liste fermée de variantes.
//!   Combiné à `match`, le compilateur vérifie que chaque fonction traite
//!   toutes les langues : ajouter une variante sans compléter un `match`
//!   empêche la compilation.
//! - `#[derive(...)]` : génère automatiquement des implémentations de traits
//!   standards (affichage de débogage, copie, comparaison).
//! - `&'static str` : chaîne dont la durée de vie est celle du programme
//!   (littéral stocké dans le binaire) ; on peut la renvoyer sans copie ni
//!   souci de propriété.
//! - `const` : tableau constant évalué à la compilation.

/// Langue des libellés.
///
/// `Copy` permet de passer un `Lang` par valeur partout (c'est un simple
/// entier en mémoire) sans se soucier d'emprunt ni de propriété ; les méthodes
/// prennent d'ailleurs `self` et non `&self`. `PartialEq`/`Eq` autorisent la
/// comparaison avec `==`, utilisée par les tests.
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
    /// Langue d'après `LC_ALL`, `LC_TIME`, `LC_MESSAGES` puis `LANG`.
    ///
    /// L'ordre suit la priorité des variables de locale POSIX : la première
    /// variable définie et non vide l'emporte. `LC_TIME` passe avant
    /// `LC_MESSAGES` parce que l'essentiel du texte affiché est des dates.
    /// Sans aucune variable, on obtient l'anglais (via [`Lang::from_locale`]).
    pub fn from_env() -> Self {
        let locale = ["LC_ALL", "LC_TIME", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        // `locale` est une `Option<String>` : `Some(valeur)` ou `None` si
        // aucune variable n'a convenu. `find_map` parcourt les noms et
        // s'arrête au premier pour lequel la fermeture renvoie `Some`.
        // `as_deref()` transforme `Option<String>` en `Option<&str>` (un
        // emprunt) et `unwrap_or("")` fournit la valeur de repli.
        Self::from_locale(locale.as_deref().unwrap_or(""))
    }

    /// Langue d'après une chaîne de locale (`fr_FR.UTF-8`, `de`, `pt_BR`…).
    ///
    /// Seules les deux premières lettres comptent, sans tenir compte de la
    /// casse ; tout code inconnu, ou une chaîne trop courte, donne l'anglais.
    /// `get(..2)` renvoie `None` plutôt que de planter si la chaîne a moins de
    /// deux octets (ou si la coupure tomberait au milieu d'un caractère
    /// multi-octet).
    pub fn from_locale(locale: &str) -> Self {
        let prefix = locale
            .trim()
            .get(..2)
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        match prefix.as_str() {
            "fr" => Lang::Fr,
            "de" => Lang::De,
            "it" => Lang::It,
            "es" => Lang::Es,
            "pt" => Lang::Pt,
            _ => Lang::En,
        }
    }

    /// Jour de la semaine abrégé, lundi = 0.
    ///
    /// Les tables sont en majuscules, style afficheur des dock-apps
    /// d'origine. L'index est pris modulo 7 : une valeur hors bornes ne
    /// provoque jamais de panique (accès hors tableau), elle « reboucle ».
    pub fn weekday_short(self, monday0: usize) -> &'static str {
        const FR: [&str; 7] = ["LUN", "MAR", "MER", "JEU", "VEN", "SAM", "DIM"];
        const EN: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];
        const DE: [&str; 7] = ["MON", "DIE", "MIT", "DON", "FRE", "SAM", "SON"];
        const IT: [&str; 7] = ["LUN", "MAR", "MER", "GIO", "VEN", "SAB", "DOM"];
        const ES: [&str; 7] = ["LUN", "MAR", "MIÉ", "JUE", "VIE", "SÁB", "DOM"];
        const PT: [&str; 7] = ["SEG", "TER", "QUA", "QUI", "SEX", "SÁB", "DOM"];
        match self {
            Lang::Fr => FR[monday0 % 7],
            Lang::En => EN[monday0 % 7],
            Lang::De => DE[monday0 % 7],
            Lang::It => IT[monday0 % 7],
            Lang::Es => ES[monday0 % 7],
            Lang::Pt => PT[monday0 % 7],
        }
    }

    /// Jour de la semaine complet, lundi = 0 (modulo 7 comme ci-dessus).
    pub fn weekday_long(self, monday0: usize) -> &'static str {
        const FR: [&str; 7] = [
            "LUNDI", "MARDI", "MERCREDI", "JEUDI", "VENDREDI", "SAMEDI", "DIMANCHE",
        ];
        const EN: [&str; 7] = [
            "MONDAY",
            "TUESDAY",
            "WEDNESDAY",
            "THURSDAY",
            "FRIDAY",
            "SATURDAY",
            "SUNDAY",
        ];
        const DE: [&str; 7] = [
            "MONTAG",
            "DIENSTAG",
            "MITTWOCH",
            "DONNERSTAG",
            "FREITAG",
            "SAMSTAG",
            "SONNTAG",
        ];
        const IT: [&str; 7] = [
            "LUNEDÌ",
            "MARTEDÌ",
            "MERCOLEDÌ",
            "GIOVEDÌ",
            "VENERDÌ",
            "SABATO",
            "DOMENICA",
        ];
        const ES: [&str; 7] = [
            "LUNES",
            "MARTES",
            "MIÉRCOLES",
            "JUEVES",
            "VIERNES",
            "SÁBADO",
            "DOMINGO",
        ];
        const PT: [&str; 7] = [
            "SEGUNDA", "TERÇA", "QUARTA", "QUINTA", "SEXTA", "SÁBADO", "DOMINGO",
        ];
        match self {
            Lang::Fr => FR[monday0 % 7],
            Lang::En => EN[monday0 % 7],
            Lang::De => DE[monday0 % 7],
            Lang::It => IT[monday0 % 7],
            Lang::Es => ES[monday0 % 7],
            Lang::Pt => PT[monday0 % 7],
        }
    }

    /// Mois abrégé, janvier = 0 (index pris modulo 12).
    pub fn month_short(self, month0: usize) -> &'static str {
        const FR: [&str; 12] = [
            "JAN", "FÉV", "MAR", "AVR", "MAI", "JUN", "JUL", "AOÛ", "SEP", "OCT", "NOV", "DÉC",
        ];
        const EN: [&str; 12] = [
            "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
        ];
        const DE: [&str; 12] = [
            "JAN", "FEB", "MRZ", "APR", "MAI", "JUN", "JUL", "AUG", "SEP", "OKT", "NOV", "DEZ",
        ];
        const IT: [&str; 12] = [
            "GEN", "FEB", "MAR", "APR", "MAG", "GIU", "LUG", "AGO", "SET", "OTT", "NOV", "DIC",
        ];
        const ES: [&str; 12] = [
            "ENE", "FEB", "MAR", "ABR", "MAY", "JUN", "JUL", "AGO", "SEP", "OCT", "NOV", "DIC",
        ];
        const PT: [&str; 12] = [
            "JAN", "FEV", "MAR", "ABR", "MAI", "JUN", "JUL", "AGO", "SET", "OUT", "NOV", "DEZ",
        ];
        match self {
            Lang::Fr => FR[month0 % 12],
            Lang::En => EN[month0 % 12],
            Lang::De => DE[month0 % 12],
            Lang::It => IT[month0 % 12],
            Lang::Es => ES[month0 % 12],
            Lang::Pt => PT[month0 % 12],
        }
    }

    /// Mois complet, janvier = 0 (index pris modulo 12).
    pub fn month_long(self, month0: usize) -> &'static str {
        const FR: [&str; 12] = [
            "JANVIER",
            "FÉVRIER",
            "MARS",
            "AVRIL",
            "MAI",
            "JUIN",
            "JUILLET",
            "AOÛT",
            "SEPTEMBRE",
            "OCTOBRE",
            "NOVEMBRE",
            "DÉCEMBRE",
        ];
        const EN: [&str; 12] = [
            "JANUARY",
            "FEBRUARY",
            "MARCH",
            "APRIL",
            "MAY",
            "JUNE",
            "JULY",
            "AUGUST",
            "SEPTEMBER",
            "OCTOBER",
            "NOVEMBER",
            "DECEMBER",
        ];
        const DE: [&str; 12] = [
            "JANUAR",
            "FEBRUAR",
            "MÄRZ",
            "APRIL",
            "MAI",
            "JUNI",
            "JULI",
            "AUGUST",
            "SEPTEMBER",
            "OKTOBER",
            "NOVEMBER",
            "DEZEMBER",
        ];
        const IT: [&str; 12] = [
            "GENNAIO",
            "FEBBRAIO",
            "MARZO",
            "APRILE",
            "MAGGIO",
            "GIUGNO",
            "LUGLIO",
            "AGOSTO",
            "SETTEMBRE",
            "OTTOBRE",
            "NOVEMBRE",
            "DICEMBRE",
        ];
        const ES: [&str; 12] = [
            "ENERO",
            "FEBRERO",
            "MARZO",
            "ABRIL",
            "MAYO",
            "JUNIO",
            "JULIO",
            "AGOSTO",
            "SEPTIEMBRE",
            "OCTUBRE",
            "NOVIEMBRE",
            "DICIEMBRE",
        ];
        const PT: [&str; 12] = [
            "JANEIRO",
            "FEVEREIRO",
            "MARÇO",
            "ABRIL",
            "MAIO",
            "JUNHO",
            "JULHO",
            "AGOSTO",
            "SETEMBRO",
            "OUTUBRO",
            "NOVEMBRO",
            "DEZEMBRO",
        ];
        match self {
            Lang::Fr => FR[month0 % 12],
            Lang::En => EN[month0 % 12],
            Lang::De => DE[month0 % 12],
            Lang::It => IT[month0 % 12],
            Lang::Es => ES[month0 % 12],
            Lang::Pt => PT[month0 % 12],
        }
    }

    /// Abréviation du jour pour les durées (« 2 j », « 2 d », « 2 T »…).
    pub fn days_short(self) -> &'static str {
        match self {
            Lang::Fr => "j",
            Lang::En => "d",
            Lang::De => "T",
            Lang::It => "g",
            Lang::Es => "d",
            Lang::Pt => "d",
        }
    }

    /// Initiales des jours pour la grille du mois, lundi en premier.
    pub fn weekday_initials(self) -> [&'static str; 7] {
        match self {
            Lang::Fr => ["L", "M", "M", "J", "V", "S", "D"],
            Lang::En => ["M", "T", "W", "T", "F", "S", "S"],
            Lang::De => ["M", "D", "M", "D", "F", "S", "S"],
            Lang::It => ["L", "M", "M", "G", "V", "S", "D"],
            Lang::Es => ["L", "M", "X", "J", "V", "S", "D"],
            Lang::Pt => ["S", "T", "Q", "Q", "S", "S", "D"],
        }
    }

    // Libellés courts des moniteurs (disques, batterie, température, réseau,
    // messagerie) ; chacun n'est utilisé que par une ou deux dock-apps.

    /// Espace libre d'un disque (« 12 G libres »).
    pub fn free(self) -> &'static str {
        match self {
            Lang::Fr => "libres",
            Lang::En => "free",
            Lang::De => "frei",
            Lang::It => "liberi",
            Lang::Es => "libres",
            Lang::Pt => "livres",
        }
    }

    /// État de la batterie : en cours de charge.
    pub fn charging(self) -> &'static str {
        match self {
            Lang::Fr => "en charge",
            Lang::En => "charging",
            Lang::De => "lädt",
            Lang::It => "in carica",
            Lang::Es => "cargando",
            Lang::Pt => "a carregar",
        }
    }

    /// État de la batterie : l'ordinateur fonctionne sur batterie.
    pub fn discharging(self) -> &'static str {
        match self {
            Lang::Fr => "sur batterie",
            Lang::En => "on battery",
            Lang::De => "akku",
            Lang::It => "a batteria",
            Lang::Es => "en batería",
            Lang::Pt => "na bateria",
        }
    }

    /// État de la batterie : chargée.
    pub fn full(self) -> &'static str {
        match self {
            Lang::Fr => "pleine",
            Lang::En => "full",
            Lang::De => "voll",
            Lang::It => "carica",
            Lang::Es => "llena",
            Lang::Pt => "cheia",
        }
    }

    /// État de la batterie : branchée sans charger (ni pleine ni en
    /// décharge).
    pub fn plugged(self) -> &'static str {
        match self {
            Lang::Fr => "branchée",
            Lang::En => "plugged in",
            Lang::De => "angeschlossen",
            Lang::It => "collegata",
            Lang::Es => "enchufada",
            Lang::Pt => "ligada",
        }
    }

    /// Machine sans batterie, alimentée sur secteur.
    pub fn mains(self) -> &'static str {
        match self {
            Lang::Fr => "secteur",
            Lang::En => "mains",
            Lang::De => "netz",
            Lang::It => "rete",
            Lang::Es => "red",
            Lang::Pt => "rede",
        }
    }

    /// Aucune sonde trouvée (température, fréquence processeur).
    pub fn no_sensor(self) -> &'static str {
        match self {
            Lang::Fr => "pas de sonde",
            Lang::En => "no sensor",
            Lang::De => "kein Sensor",
            Lang::It => "nessun sensore",
            Lang::Es => "sin sensor",
            Lang::Pt => "sem sensor",
        }
    }

    /// Aucune interface réseau trouvée.
    pub fn no_network(self) -> &'static str {
        match self {
            Lang::Fr => "pas de réseau",
            Lang::En => "no network",
            Lang::De => "kein Netzwerk",
            Lang::It => "nessuna rete",
            Lang::Es => "sin red",
            Lang::Pt => "sem rede",
        }
    }

    /// Aucune boîte aux lettres trouvée ou lisible.
    /// Pas de système de son (mixeur).
    pub fn no_audio(self) -> &'static str {
        match self {
            Lang::Fr => "pas de son",
            Lang::En => "no audio",
            Lang::De => "kein Ton",
            Lang::It => "nessun audio",
            Lang::Es => "sin sonido",
            Lang::Pt => "sem som",
        }
    }

    pub fn no_mailbox(self) -> &'static str {
        match self {
            Lang::Fr => "pas de boîte",
            Lang::En => "no mailbox",
            Lang::De => "kein Postfach",
            Lang::It => "nessuna casella",
            Lang::Es => "sin buzón",
            Lang::Pt => "sem caixa",
        }
    }

    pub fn no_fortune(self) -> &'static str {
        match self {
            Lang::Fr => "pas de fortune",
            Lang::En => "no fortune",
            Lang::De => "kein Fortune",
            Lang::It => "nessuna frase",
            Lang::Es => "sin frase",
            Lang::Pt => "sem frase",
        }
    }

    pub fn error(self) -> &'static str {
        match self {
            Lang::Fr => "erreur",
            Lang::En => "error",
            Lang::De => "Fehler",
            Lang::It => "errore",
            Lang::Es => "error",
            Lang::Pt => "erro",
        }
    }
}

// Tests : détection de la langue sur des locales réelles (avec ou sans
// région, encodage, casse) et quelques libellés pris dans chaque table pour
// vérifier que les index commencent bien à lundi = 0 et janvier = 0.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_detection() {
        assert_eq!(Lang::from_locale("fr_FR.UTF-8"), Lang::Fr);
        assert_eq!(Lang::from_locale("FR"), Lang::Fr);
        assert_eq!(Lang::from_locale("en_NZ.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("de_DE.UTF-8"), Lang::De);
        assert_eq!(Lang::from_locale("it_IT"), Lang::It);
        assert_eq!(Lang::from_locale("es_AR"), Lang::Es);
        assert_eq!(Lang::from_locale("pt_BR.UTF-8"), Lang::Pt);
        assert_eq!(Lang::from_locale(""), Lang::En);
        assert_eq!(Lang::Fr.weekday_long(3), "JEUDI");
        assert_eq!(Lang::Fr.month_short(10), "NOV");
        assert_eq!(Lang::De.weekday_long(2), "MITTWOCH");
        assert_eq!(Lang::De.month_short(2), "MRZ");
        assert_eq!(Lang::It.month_long(7), "AGOSTO");
        assert_eq!(Lang::Es.weekday_short(2), "MIÉ");
        assert_eq!(Lang::Pt.month_short(9), "OUT");
    }
}
