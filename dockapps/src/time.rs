// SPDX-License-Identifier: GPL-3.0-or-later
//! Horloge (numérique ou à aiguilles) et calendrier, d'après wmclock, wmtime,
//! hvclock et wmcalendar.
//!
//! ## Place dans l'ensemble
//!
//! Ce fichier regroupe deux dock-apps liées au temps, chacune lancée par
//! son propre binaire via [`crate::launch`] : [`Clock`]
//! (`src/bin/waystep-clock.rs`) et [`Date`] (`src/bin/waystep-date.rs`).
//! Les deux reçoivent la langue ([`Lang`]) à la construction, pour les noms
//! de jours et de mois.
//!
//! Le SDK `waystep_dockapp` appelle `tick` à intervalle régulier ; chaque
//! dock-app y décide si un redessin est utile (nouvelle minute, nouveau
//! jour), ce qui évite de redessiner une tuile identique. Comme pour les
//! autres dock-apps, `draw_at` reçoit l'instant en paramètre pour que les
//! tests dessinent une date fixe.
//!
//! ## Notions Rust rencontrées
//!
//! - Deux types et leurs `impl DockApp` dans un même module, séparés par
//!   des commentaires de section.
//! - Fermetures (`polar`, `hand`) qui capturent des variables locales
//!   (centre du cadran) ; `hand` reçoit le `Painter` en `&mut` à chaque
//!   appel plutôt que de le capturer, pour qu'il reste utilisable ailleurs.
//! - Itérateur transformé puis collecté (`(1..=n).map(…).collect()`) pour
//!   construire un `Vec`.
//! - Tuples `(u32, u32, u32)` comme valeurs comparables avec `==` / `!=`.

use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Instant présent, en heure locale (sans fuseau attaché).
fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

// --- Horloge ---------------------------------------------------------------------

/// Heure et date ; un clic bascule entre l'affichage numérique et les aiguilles.
///
/// `analog` est public pour que le binaire et les tests puissent choisir
/// l'affichage ; `shown_minute` retient (jour de l'année, heure, minute) du
/// dernier dessin, pour que `tick` sache si l'affichage numérique a changé.
pub struct Clock {
    text: TextRenderer,
    lang: Lang,
    pub analog: bool,
    /// Minute affichée au dernier dessin (l'affichage numérique ne change
    /// qu'une fois par minute).
    shown_minute: Option<(u32, u32, u32)>,
}

/// Tailles de police (pt) de l'heure et de la date en affichage numérique.
const TIME_PT: f32 = 15.0;
const DATE_PT: f32 = 7.5;

impl Clock {
    /// Crée l'horloge ; `analog` choisit l'affichage de départ.
    pub fn new(analog: bool, lang: Lang) -> Self {
        Clock {
            text: TextRenderer::new(),
            lang,
            analog,
            shown_minute: None,
        }
    }

    /// Textes de l'heure et de la date.
    ///
    /// Heure sur deux chiffres (`{:02}` complète par un zéro), date abrégée
    /// sous la forme « JEU 5 NOV » dans la langue de l'horloge.
    pub fn labels(&self, t: NaiveDateTime) -> (String, String) {
        (
            format!("{:02}:{:02}", t.hour(), t.minute()),
            format!(
                "{} {} {}",
                self.lang
                    .weekday_short(t.weekday().num_days_from_monday() as usize),
                t.day(),
                self.lang.month_short(t.month0() as usize)
            ),
        )
    }

    /// Dessine l'horloge pour l'instant `t` : texte en affichage numérique,
    /// cadran et aiguilles sinon. Retient la minute dessinée pour `tick`.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        self.shown_minute = Some((t.ordinal(), t.hour(), t.minute()));
        let (time, date) = self.labels(t);
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        if !self.analog {
            g.text(
                &time,
                TIME_PT,
                true,
                color::INK,
                INNER.x,
                INNER.w,
                24.0,
                Align::Center,
            );
            g.text(
                &date,
                DATE_PT,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                44.0,
                Align::Center,
            );
            return;
        }

        // Cadran : douze graduations, les quarts plus marqués.
        // `polar` convertit une fraction de tour (0 = midi, sens horaire) et
        // un rayon en coordonnées : sinus pour x, cosinus inversé pour y, car
        // l'axe y de l'écran descend.
        let (cx, cy, r) = (32.0_f32, 32.0_f32, 24.0_f32);
        let polar = |turns: f32, radius: f32| {
            let a = turns * std::f32::consts::TAU;
            (cx + radius * a.sin(), cy - radius * a.cos())
        };
        for h in 0..12 {
            let quarter = h % 3 == 0;
            let (x0, y0) = polar(h as f32 / 12.0, if quarter { r - 4.0 } else { r - 2.0 });
            let (x1, y1) = polar(h as f32 / 12.0, r);
            let c = if quarter { color::DIM } else { MINOR_TICK };
            g.line(x0, y0, x1, y1, if quarter { 1.6 } else { 1.0 }, c);
        }
        // Aiguilles : chaque aiguille avance en continu, la grande avec les
        // secondes, la petite avec les minutes.
        let seconds = t.second() as f32;
        let minutes = t.minute() as f32 + seconds / 60.0;
        let hours = (t.hour() % 12) as f32 + minutes / 60.0;
        let hand = |g: &mut Painter, turns: f32, length: f32, width: f32, c: Rgba| {
            let (x, y) = polar(turns, length);
            g.line(cx, cy, x, y, width, c);
        };
        hand(&mut g, hours / 12.0, 12.5, 2.6, color::DIM);
        hand(&mut g, minutes / 60.0, 19.0, 1.8, color::INK);
        hand(&mut g, seconds / 60.0, 21.0, 0.8, color::RED);
        g.disc(cx, cy, 1.8, color::RED);
    }
}

/// Contrat avec le SDK : `tick` chaque seconde, mais redessin seulement à
/// chaque nouvelle minute en numérique ; les aiguilles, elles, bougent
/// chaque seconde. Un clic change d'affichage.
impl DockApp for Clock {
    fn app_id(&self) -> String {
        "waystep-clock".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        let t = now();
        self.analog || self.shown_minute != Some((t.ordinal(), t.hour(), t.minute()))
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.analog = !self.analog;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, now());
    }
}

// --- Calendrier -----------------------------------------------------------------------

/// Éphéméride ; un clic affiche la grille du mois.
///
/// `month_view` choisit entre la page d'éphéméride et la grille du mois ;
/// `shown` retient le jour dessiné, pour redessiner au changement de jour.
pub struct Date {
    text: TextRenderer,
    lang: Lang,
    pub month_view: bool,
    shown: Option<NaiveDate>,
}

/// Tailles essayées pour les libellés de longueur variable (jour, mois).
const LABEL_SIZES: [f32; 3] = [7.5, 6.5, 5.5];

/// Grille du mois : toute la largeur de l'écran, sept colonnes, six lignes.
const GRID_LEFT: f32 = 5.0;
const GRID_COL: f32 = 54.0 / 7.0;
const GRID_TOP: f32 = 19.5;
const GRID_ROW: f32 = 6.5;
const GRID_PT: f32 = 5.0;
/// Graduations secondaires du cadran.
const MINOR_TICK: Rgba = Rgba::rgb(110, 118, 130);

const HEADER_RED: Rgba = Rgba::rgb(196, 58, 48);
const WHITE: Rgba = Rgba::rgb(255, 255, 255);

/// Nombre de jours du mois de `date`.
///
/// On prend le premier jour du mois suivant (en décembre, celui de janvier
/// de l'année suivante) et on recule d'un jour. `from_ymd_opt` et
/// `pred_opt` renvoient des `Option` car une date peut être invalide ;
/// `and_then` les enchaîne, et `map_or` fournit 30 si l'une échouait.
pub fn days_in_month(date: NaiveDate) -> u32 {
    let (y, m) = (date.year(), date.month());
    let next = if m == 12 {
        NaiveDate::from_ymd_opt(y + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(y, m + 1, 1)
    };
    next.and_then(|n| n.pred_opt()).map_or(30, |d| d.day())
}

/// Grille du mois : pour chaque jour, (ligne, colonne), lundi en colonne 0.
///
/// Le jour 1 est décalé du nombre de jours entre lundi et son jour de la
/// semaine ; chaque cellule est ensuite numérotée en continu, ligne
/// (`cell / 7`) et colonne (`cell % 7`). Un mois peut s'étaler sur 4 à 6
/// lignes.
pub fn month_grid(date: NaiveDate) -> Vec<(u32, u32, u32)> {
    let first = date.with_day(1).unwrap_or(date);
    let offset = first.weekday().num_days_from_monday();
    (1..=days_in_month(date))
        .map(|day| {
            let cell = offset + day - 1;
            (day, cell / 7, cell % 7)
        })
        .collect()
}

impl Date {
    /// Crée le calendrier en vue éphéméride.
    pub fn new(lang: Lang) -> Self {
        Date {
            text: TextRenderer::new(),
            lang,
            month_view: false,
            shown: None,
        }
    }

    /// Dessine le calendrier pour le jour `today`, en éphéméride ou en
    /// grille du mois selon `month_view`.
    ///
    /// La langue est copiée (`let lang = self.lang`) avant de créer le
    /// `Painter` : celui-ci emprunte `self.text` en mutable, et Rust
    /// n'autorise alors plus d'accès à `self` pendant ce temps. `Lang`
    /// étant `Copy`, la copie est gratuite.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, today: NaiveDate) {
        self.shown = Some(today);
        let lang = self.lang;
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let month0 = today.month0() as usize;

        if !self.month_view {
            // Éphéméride : bandeau rouge du jour, quantième, mois.
            g.rect(INNER.x - 2.0, 5.0, INNER.w + 4.0, 12.0, HEADER_RED);
            let weekday = lang.weekday_long(today.weekday().num_days_from_monday() as usize);
            let size = g.fitting_size(weekday, &LABEL_SIZES, true, INNER.w);
            g.text(
                weekday,
                size,
                true,
                WHITE,
                INNER.x,
                INNER.w,
                11.0,
                Align::Center,
            );
            g.text(
                &today.day().to_string(),
                23.0,
                true,
                WHITE,
                INNER.x,
                INNER.w,
                33.0,
                Align::Center,
            );
            let month = lang.month_long(month0);
            let size = g.fitting_size(month, &LABEL_SIZES, false, INNER.w);
            g.text(
                month,
                size,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                52.0,
                Align::Center,
            );
            return;
        }

        // Grille du mois : en-tête, initiales des jours, puis jusqu'à 6 semaines.
        let title = format!("{} {}", lang.month_short(month0), today.year());
        g.text(
            &title,
            6.5,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            9.0,
            Align::Center,
        );
        let (left, col_w) = (GRID_LEFT, GRID_COL);
        for (col, initial) in lang.weekday_initials().iter().enumerate() {
            let c = if col >= 5 { color::AMBER } else { color::DIM };
            g.text(
                initial,
                GRID_PT,
                false,
                c,
                left + col as f32 * col_w,
                col_w,
                16.0,
                Align::Center,
            );
        }
        // Jours du mois : aujourd'hui sur fond rouge, week-end en ambre.
        let (top, row_h) = (GRID_TOP, GRID_ROW);
        for (day, row, col) in month_grid(today) {
            let (x, y) = (left + col as f32 * col_w, top + row as f32 * row_h);
            let is_today = day == today.day();
            if is_today {
                g.rect(x, y, col_w, row_h, HEADER_RED);
            }
            let c = if is_today {
                WHITE
            } else if col >= 5 {
                color::AMBER
            } else {
                color::DIM
            };
            g.text(
                &day.to_string(),
                GRID_PT,
                is_today,
                c,
                x,
                col_w,
                y + row_h / 2.0,
                Align::Center,
            );
        }
    }
}

/// Contrat avec le SDK : vérification toutes les vingt secondes, redessin
/// seulement quand le jour change. Un clic change de vue.
impl DockApp for Date {
    fn app_id(&self) -> String {
        "waystep-date".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(20))
    }

    fn tick(&mut self) -> bool {
        self.shown != Some(now().date())
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.month_view = !self.month_view;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, now().date());
    }
}

/// Tests : libellés dans deux langues, place des libellés les plus longs,
/// orientation des aiguilles, rythme de redessin, grilles de mois et
/// couleurs du calendrier.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};
    use waystep_dockapp::widgets::INNER;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, s)
            .unwrap()
    }

    fn canvas(scale: f64) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        Pixmap::new(px, px).unwrap()
    }

    #[test]
    fn digital_labels_in_both_languages() {
        let t = at(2026, 11, 5, 9, 7, 0);
        assert_eq!(
            Clock::new(false, Lang::Fr).labels(t),
            ("09:07".to_owned(), "JEU 5 NOV".to_owned())
        );
        assert_eq!(Clock::new(false, Lang::En).labels(t).1, "THU 5 NOV");
    }

    /// Garantit que les libellés les plus longs (heure, date abrégée, noms
    /// de jours et de mois complets) tiennent dans la largeur de l'écran à
    /// tous les scales, au besoin dans l'une des tailles de repli.
    #[test]
    fn longest_labels_fit_without_truncation() {
        let mut text = TextRenderer::new();
        for scale in SCALES {
            let w = INNER.w * scale as f32;
            assert_eq!(text.fit("23:59", TIME_PT * scale as f32, true, w), "23:59");
            for date in ["MER 25 NOV", "SAM 30 AOÛ", "WED 28 SEP"] {
                assert_eq!(
                    text.fit(date, DATE_PT * scale as f32, false, w),
                    date,
                    "{scale}"
                );
            }
            // Libellés longs : une des tailles prévues doit convenir.
            let fits_some = |text: &mut TextRenderer, s: &str, bold: bool| {
                LABEL_SIZES
                    .iter()
                    .any(|size| text.fit(s, size * scale as f32, bold, w) == s)
            };
            for long in ["MERCREDI", "VENDREDI", "WEDNESDAY"] {
                assert!(fits_some(&mut text, long, true), "{long} à {scale}");
            }
            for month in ["SEPTEMBRE", "DÉCEMBRE", "SEPTEMBER"] {
                assert!(fits_some(&mut text, month, false), "{month} à {scale}");
            }
        }
    }

    /// Vérifie la couleur de pixels placés au bout de chaque aiguille, et
    /// l'absence de tracé là où aucune aiguille ne pointe.
    #[test]
    fn analog_hands_point_the_right_way() {
        let mut clock = Clock::new(true, Lang::Fr);
        let mut p = canvas(2.0);
        // 3 h 00 min 30 s : petite aiguille à droite, grande en haut, trotteuse en bas.
        clock.draw_at(&mut p, 2.0, at(2026, 11, 5, 3, 0, 30));
        let lit = |x: u32, y: u32| rgb(&p, x, y) != (24, 28, 34);
        assert!(lit(64 + 16, 64), "petite aiguille vers 3 h");
        assert!(lit(64, 64 - 30), "grande aiguille vers 12 h");
        assert!(lit(64, 64 + 36), "trotteuse vers 6 h");
        assert!(!lit(64 - 20, 64), "rien vers 9 h");
    }

    /// Garantit que `tick` ne demande pas de redessin tant que la minute
    /// affichée reste la même, et toujours en mode aiguilles.
    #[test]
    fn digital_clock_redraws_once_per_minute() {
        let mut clock = Clock::new(false, Lang::Fr);
        assert!(clock.tick(), "premier dessin");
        let mut p = canvas(1.0);
        clock.draw(&mut p, 1.0);
        // Juste après un dessin, la minute n'a pas changé (sauf à cheval sur
        // un changement de minute : on tolère alors un redessin).
        let t = now();
        if clock.shown_minute == Some((t.ordinal(), t.hour(), t.minute())) {
            assert!(!clock.tick());
        }
        clock.analog = true;
        assert!(clock.tick(), "les aiguilles bougent chaque seconde");
    }

    /// Grilles de mois de 6 lignes (novembre 2026) et de 4 lignes (février
    /// 2027), et nombre de jours, années bissextiles comprises.
    #[test]
    fn month_grids() {
        // Novembre 2026 commence un dimanche : 6 lignes.
        let nov = NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        let grid = month_grid(nov);
        assert_eq!(grid.len(), 30);
        assert_eq!(grid[0], (1, 0, 6));
        assert_eq!(grid[1], (2, 1, 0));
        assert_eq!(grid[29], (30, 5, 0));
        // Février : 28 jours, 29 les années bissextiles.
        assert_eq!(
            days_in_month(NaiveDate::from_ymd_opt(2026, 2, 10).unwrap()),
            28
        );
        assert_eq!(
            days_in_month(NaiveDate::from_ymd_opt(2028, 2, 10).unwrap()),
            29
        );
        assert_eq!(
            days_in_month(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()),
            31
        );
        // Février 2027 commence un lundi : 4 lignes exactement.
        let feb = month_grid(NaiveDate::from_ymd_opt(2027, 2, 1).unwrap());
        assert_eq!((feb[0], feb[27]), ((1, 0, 0), (28, 3, 6)));
    }

    #[test]
    fn date_views() {
        let mut date = Date::new(Lang::Fr);
        let day = NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        for scale in SCALES {
            let mut p = canvas(scale);
            date.draw_at(&mut p, scale, day);
            // Bandeau rouge du jour de la semaine.
            let s = scale as f32;
            assert_eq!(rgb(&p, (8.0 * s) as u32, (7.0 * s) as u32), (196, 58, 48));
        }
        assert!(date.on_click(0.0, 0.0, 0x110));
        let mut p = canvas(2.0);
        date.draw_at(&mut p, 2.0, day);
        // Le 5 novembre 2026 : ligne 1, colonne 3 (jeudi), surligné en rouge.
        let (x, y) = (GRID_LEFT + 3.0 * GRID_COL + 0.6, GRID_TOP + GRID_ROW + 0.6);
        assert_eq!(rgb(&p, (x * 2.0) as u32, (y * 2.0) as u32), (196, 58, 48));
    }
}
