// SPDX-License-Identifier: GPL-3.0-or-later
//! Dock-app labels, in the language of the locale (French, English,
//! German, Italian, Spanish, Portuguese).
//!
//! # Role
//!
//! Every dock-app that displays text (date, battery, disks…) goes through
//! [`Lang`] instead of hard-coding strings. The language is determined once
//! at startup by [`Lang::from_env`] (called in `launch`, see `lib.rs`) and
//! then passed to the dock-app constructors.
//! There is no external translation file: the tables are compiled into the
//! program, which is enough for a few dozen short labels and avoids any
//! dependency.
//!
//! # Rust notions met here
//!
//! - `enum`: a type that takes one value out of a closed list of variants.
//!   Combined with `match`, the compiler checks that every function handles
//!   all languages: adding a variant without completing a `match`
//!   breaks the build.
//! - `#[derive(...)]`: automatically generates implementations of standard
//!   traits (debug printing, copy, comparison).
//! - `&'static str`: a string whose lifetime is that of the program
//!   (a literal stored in the binary); it can be returned with no copy and no
//!   ownership concern.
//! - `const`: a constant array evaluated at compile time.

/// Language of the labels.
///
/// `Copy` lets a `Lang` be passed by value everywhere (it is a plain integer
/// in memory) without worrying about borrowing or ownership; that is why the
/// methods take `self` rather than `&self`. `PartialEq`/`Eq` allow
/// comparison with `==`, used by the tests.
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
    /// Language from `LC_ALL`, `LC_TIME`, `LC_MESSAGES`, then `LANG`.
    ///
    /// The order follows the priority of POSIX locale variables: the first
    /// variable that is set and non-empty wins. `LC_TIME` comes before
    /// `LC_MESSAGES` because most of the displayed text is dates.
    /// With no variable at all, English is used (via [`Lang::from_locale`]).
    pub fn from_env() -> Self {
        let locale = ["LC_ALL", "LC_TIME", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        // `locale` is an `Option<String>`: `Some(value)`, or `None` if no
        // variable qualified. `find_map` walks the names and stops at the
        // first one for which the closure returns `Some`.
        // `as_deref()` turns `Option<String>` into `Option<&str>` (a
        // borrow) and `unwrap_or("")` supplies the fallback value.
        Self::from_locale(locale.as_deref().unwrap_or(""))
    }

    /// Language from a locale string (`fr_FR.UTF-8`, `de`, `pt_BR`…).
    ///
    /// Only the first two letters count, case-insensitively; any unknown
    /// code, or a string that is too short, gives English.
    /// `get(..2)` returns `None` instead of panicking if the string is shorter
    /// than two bytes (or if the cut would fall in the middle of a multi-byte
    /// character).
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

    /// Abbreviated weekday, Monday = 0.
    ///
    /// The tables are upper-case, in the display style of the original
    /// dock-apps. The index is taken modulo 7: an out-of-range value never
    /// causes a panic (out-of-bounds access), it "wraps around".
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

    /// Full weekday name, Monday = 0 (modulo 7 as above).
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

    /// Abbreviated month, January = 0 (index taken modulo 12).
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

    /// Full month name, January = 0 (index taken modulo 12).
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

    /// Abbreviation of "day" for durations ("2 j", "2 d", "2 T"…).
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

    /// Weekday initials for the month grid, Monday first.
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

    // Short labels of the monitors (disks, battery, temperature, network,
    // mail); each one is used by only one or two dock-apps.

    /// Free space on a disk ("12 G libres").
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

    /// Battery state: charging.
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

    /// Battery state: the computer is running on battery.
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

    /// Battery state: fully charged.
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

    /// Battery state: plugged in but not charging (neither full nor
    /// discharging).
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

    /// Machine without a battery, running on mains power.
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

    /// No sensor found (temperature, CPU frequency).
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

    /// No network interface found.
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

    /// No sound system (mixer).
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

    /// No mailbox found, or none readable.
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

    /// No tray icon registered yet (tray dock-apps).
    pub fn no_tray(self) -> &'static str {
        match self {
            Lang::Fr => "aucune icône",
            Lang::En => "no icon",
            Lang::De => "kein Symbol",
            Lang::It => "nessuna icona",
            Lang::Es => "sin icono",
            Lang::Pt => "sem ícone",
        }
    }

    /// The compositor is not reachable (cnslock dock-app): the lock
    /// state comes from Waystep's command socket.
    pub fn no_waystep(self) -> &'static str {
        match self {
            Lang::Fr => "pas de Waystep",
            Lang::En => "no Waystep",
            Lang::De => "kein Waystep",
            Lang::It => "Waystep assente",
            Lang::Es => "sin Waystep",
            Lang::Pt => "sem Waystep",
        }
    }

    /// Default title of the weather dock-app (no city given).
    pub fn weather(self) -> &'static str {
        match self {
            Lang::Fr => "Météo",
            Lang::En => "Weather",
            Lang::De => "Wetter",
            Lang::It => "Meteo",
            Lang::Es => "Tiempo",
            Lang::Pt => "Tempo",
        }
    }

    /// No quote available (fortune dock-app).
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

    /// Generic error label (e.g. the calculator display after an invalid
    /// operation).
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

// Tests: language detection on real locales (with or without region,
// encoding, case) and a few labels taken from each table to check that the
// indexes really start at Monday = 0 and January = 0.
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
