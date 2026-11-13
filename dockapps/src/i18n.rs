// SPDX-License-Identifier: GPL-3.0-or-later
//! Libellés des dock-apps, en français ou en anglais selon la locale.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    /// Langue d'après `LC_ALL`, `LC_TIME`, `LC_MESSAGES` puis `LANG`.
    pub fn from_env() -> Self {
        let locale = ["LC_ALL", "LC_TIME", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        Self::from_locale(locale.as_deref().unwrap_or(""))
    }

    pub fn from_locale(locale: &str) -> Self {
        if locale.to_ascii_lowercase().starts_with("fr") {
            Lang::Fr
        } else {
            Lang::En
        }
    }

    /// Jour de la semaine abrégé, lundi = 0.
    pub fn weekday_short(self, monday0: usize) -> &'static str {
        const FR: [&str; 7] = ["LUN", "MAR", "MER", "JEU", "VEN", "SAM", "DIM"];
        const EN: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];
        match self {
            Lang::Fr => FR[monday0 % 7],
            Lang::En => EN[monday0 % 7],
        }
    }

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
        match self {
            Lang::Fr => FR[monday0 % 7],
            Lang::En => EN[monday0 % 7],
        }
    }

    /// Mois abrégé, janvier = 0.
    pub fn month_short(self, month0: usize) -> &'static str {
        const FR: [&str; 12] = [
            "JAN", "FÉV", "MAR", "AVR", "MAI", "JUN", "JUL", "AOÛ", "SEP", "OCT", "NOV", "DÉC",
        ];
        const EN: [&str; 12] = [
            "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
        ];
        match self {
            Lang::Fr => FR[month0 % 12],
            Lang::En => EN[month0 % 12],
        }
    }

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
        match self {
            Lang::Fr => FR[month0 % 12],
            Lang::En => EN[month0 % 12],
        }
    }

    /// Abréviation du jour pour les durées (« 2 j », « 2 d »).
    pub fn days_short(self) -> &'static str {
        match self {
            Lang::Fr => "j",
            Lang::En => "d",
        }
    }

    /// Initiales des jours pour la grille du mois, lundi en premier.
    pub fn weekday_initials(self) -> [&'static str; 7] {
        match self {
            Lang::Fr => ["L", "M", "M", "J", "V", "S", "D"],
            Lang::En => ["M", "T", "W", "T", "F", "S", "S"],
        }
    }

    pub fn free(self) -> &'static str {
        match self {
            Lang::Fr => "libres",
            Lang::En => "free",
        }
    }

    pub fn charging(self) -> &'static str {
        match self {
            Lang::Fr => "en charge",
            Lang::En => "charging",
        }
    }

    pub fn discharging(self) -> &'static str {
        match self {
            Lang::Fr => "sur batterie",
            Lang::En => "on battery",
        }
    }

    pub fn full(self) -> &'static str {
        match self {
            Lang::Fr => "pleine",
            Lang::En => "full",
        }
    }

    pub fn plugged(self) -> &'static str {
        match self {
            Lang::Fr => "branchée",
            Lang::En => "plugged in",
        }
    }

    pub fn mains(self) -> &'static str {
        match self {
            Lang::Fr => "secteur",
            Lang::En => "mains",
        }
    }

    pub fn no_sensor(self) -> &'static str {
        match self {
            Lang::Fr => "pas de sonde",
            Lang::En => "no sensor",
        }
    }

    pub fn no_network(self) -> &'static str {
        match self {
            Lang::Fr => "pas de réseau",
            Lang::En => "no network",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_detection() {
        assert_eq!(Lang::from_locale("fr_FR.UTF-8"), Lang::Fr);
        assert_eq!(Lang::from_locale("FR"), Lang::Fr);
        assert_eq!(Lang::from_locale("en_NZ.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
        assert_eq!(Lang::Fr.weekday_long(3), "JEUDI");
        assert_eq!(Lang::Fr.month_short(10), "NOV");
    }
}
