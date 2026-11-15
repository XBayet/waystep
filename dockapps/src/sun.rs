// SPDX-License-Identifier: GPL-3.0-or-later
//! Soleil : levers et couchers, d'après wmsun. Calcul astronomique simplifié
//! (équation du temps + déclinaison, réfraction de -0,833°), position sur un
//! arc de journée. Position par défaut : Paris.
//!
//! ## Le calcul, en termes simples
//!
//! Le Soleil se lève et se couche symétriquement autour de son passage le
//! plus haut dans le ciel, le midi solaire (ou « transit »). Le calcul
//! cherche donc deux choses : l'heure de ce midi solaire, puis la
//! demi-durée du jour, qu'on retranche et qu'on ajoute.
//!
//! 1. **Midi solaire.** À la longitude 0, il tombe vers 12 h UTC ; chaque
//!    degré de longitude vers l'est l'avance de 4 minutes. Il dérive en
//!    outre de plus ou moins un quart d'heure au fil de l'année : c'est
//!    l'équation du temps. Elle vient de deux effets : la Terre va plus vite
//!    sur son orbite quand elle est proche du Soleil (l'orbite est une
//!    ellipse), et son axe est incliné. Pour l'évaluer, on situe la Terre
//!    sur son orbite ce jour-là (anomalie moyenne, puis correction de
//!    l'ellipse appelée « équation du centre », puis longitude du Soleil
//!    dans le ciel).
//! 2. **Hauteur du Soleil dans la saison.** De la longitude du Soleil, on
//!    tire sa déclinaison : sa hauteur au-dessus ou au-dessous de
//!    l'équateur céleste, entre environ -23,4° (hiver boréal) et +23,4°
//!    (été boréal), à cause de l'inclinaison de l'axe terrestre.
//! 3. **Demi-durée du jour.** Connaissant la latitude du lieu et la
//!    déclinaison, on calcule de quel angle la Terre doit tourner entre le
//!    midi solaire et le moment où le Soleil passe sous l'horizon (l'« angle
//!    horaire »). L'horizon retenu est 0,833° sous l'horizon géométrique :
//!    l'atmosphère courbe la lumière (réfraction) et le lever est compté
//!    quand le bord supérieur du disque apparaît, pas son centre. Si aucun
//!    angle ne convient, le Soleil ne se couche pas ou ne se lève pas ce
//!    jour-là (jour ou nuit polaire).
//!
//! Le tout reprend la méthode simplifiée de la NOAA (administration
//! océanique et atmosphérique américaine), précise à une ou deux minutes.
//!
//! ## Place dans l'ensemble
//!
//! Le binaire `src/bin/waystep-sun.rs` lit la position avec
//! [`place_from_args`] puis lance un [`SunApp`] via [`crate::launch`]. Le
//! calcul ([`rise_set`]) est une fonction pure, testée sur des dates
//! connues ; le dessin reçoit l'instant en paramètre (`draw_at`).
//!
//! ## Notions Rust rencontrées
//!
//! - Fermetures (`|p| …`) stockées dans des variables locales et appelées
//!   plusieurs fois ; l'une reçoit le `Painter` en paramètre `&mut` plutôt
//!   que de le capturer, pour qu'il reste utilisable entre deux appels.
//! - `rem_euclid` : reste de division toujours positif (contrairement à
//!   `%`), commode pour ramener un angle entre 0 et 360°.
//! - Intervalles `a..=b` et leur méthode `contains`.

use std::time::Duration;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

///
/// `Default` (Paris) sert quand `--lat` ou `--lon` manque.
/// Position géographique (degrés ; nord et est positifs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
}

impl Default for Place {
    fn default() -> Self {
        Place {
            lat: 48.8566,
            lon: 2.3522,
        }
    }
}

/// Levers et couchers d'un jour (heure UTC), `None` aux latitudes polaires.
///
/// `date` est le jour civil pour lequel on calcule ; `None` signale un jour
/// sans lever ni coucher. Les étapes suivent celles décrites en tête de
/// fichier ; tous les angles sont en radians une fois multipliés par `RAD`.
pub fn rise_set(date: NaiveDate, place: Place) -> Option<(NaiveTime, NaiveTime)> {
    const RAD: f64 = std::f64::consts::PI / 180.0;
    // Jour julien du midi local, puis équation du temps (NOAA simplifiée).
    let n = date.num_days_from_ce() as f64 - 730_120.0;
    let j_star = n + 0.0008 - place.lon / 360.0;
    // Position de la Terre sur son orbite : anomalie moyenne `m` (où elle
    // serait sur une orbite circulaire), puis correction de l'ellipse `c`,
    // puis longitude du Soleil dans le ciel `lambda`.
    let m = (357.5291 + 0.985_600_28 * j_star).rem_euclid(360.0) * RAD;
    let c = 1.9148 * m.sin() + 0.020 * (2.0 * m).sin() + 0.0003 * (3.0 * m).sin();
    let lambda = (m / RAD + c + 180.0 + 102.9372).rem_euclid(360.0) * RAD;
    // Midi solaire en jour julien : midi moyen corrigé de l'équation du temps.
    // Puis déclinaison du Soleil, issue de l'inclinaison de l'axe (23,44°).
    let j_transit = 2_451_545.0 + j_star + 0.0053 * m.sin() - 0.0069 * (2.0 * lambda).sin();
    let decl = (lambda.sin() * 23.4397_f64.to_radians().sin()).asin();
    // Angle horaire du coucher, sous forme de cosinus : hors de [-1, 1], le
    // Soleil reste au-dessus (ou au-dessous) de l'horizon toute la journée.
    let omega = ((-0.833_f64).to_radians().sin() - place.lat.to_radians().sin() * decl.sin())
        / (place.lat.to_radians().cos() * decl.cos());
    if !(-1.0..=1.0).contains(&omega) {
        return None;
    }
    // Angle horaire converti en fraction de jour (360° = 1 jour), retranché
    // et ajouté au midi solaire.
    let omega = omega.acos() / RAD / 360.0;
    Some((jd_time(j_transit - omega), jd_time(j_transit + omega)))
}

/// Levers et couchers en heure locale (secondes depuis minuit), d'après un
/// décalage UTC en secondes — l'affichage et la comparaison à « maintenant »
/// se font dans le fuseau du poste, sinon à Nouméa la tuile resterait en
/// mode nuit.
pub fn local_rise_set_secs(
    date: NaiveDate,
    place: Place,
    utc_offset_secs: i64,
) -> Option<(i64, i64)> {
    let (rise, set) = rise_set(date, place)?;
    Some((
        (rise.num_seconds_from_midnight() as i64 + utc_offset_secs).rem_euclid(86_400),
        (set.num_seconds_from_midnight() as i64 + utc_offset_secs).rem_euclid(86_400),
    ))
}

/// Vrai si le Soleil est levé à `now` (secondes depuis minuit, heure
/// locale), le jour allant de `r` (lever) à `s` (coucher).
///
/// Cas dégénéré : si `r > s` — décalage horaire du système incohérent
/// avec la longitude configurée, ou soleil de minuit — l'intervalle du
/// jour traverse minuit : le Soleil est levé dès `r` et jusqu'à `s`
/// (passé minuit), donc jour = hors de l'intervalle de nuit.
fn is_day(now: f64, r: f64, s: f64) -> bool {
    if r <= s {
        (r..=s).contains(&now)
    } else {
        now >= r || now <= s
    }
}

/// Heure UTC (partie fractionnaire) d'un jour julien.
///
/// Les jours juliens commencent à midi, d'où le décalage d'une demi-journée
/// avant de garder la partie décimale. `unwrap_or` fournit minuit plutôt
/// qu'une panique si la conversion échouait.
fn jd_time(jd: f64) -> NaiveTime {
    let frac = (jd + 0.5).rem_euclid(1.0);
    let secs = (frac * 86_400.0).round() as u32;
    NaiveTime::from_num_seconds_from_midnight_opt(secs % 86_400, 0).unwrap_or(NaiveTime::MIN)
}

/// Couleurs du ciel de jour et de nuit.
const SKY: Rgba = Rgba::rgb(52, 74, 110);
const NIGHT: Rgba = Rgba::rgb(14, 16, 28);
const SUN: Rgba = Rgba::rgb(255, 200, 80);
const HORIZON: Rgba = Rgba::rgb(120, 130, 120);

/// Lève/couche du jour et position du soleil sur son arc.
///
/// La position est fixée au lancement ; tout le reste est recalculé à
/// chaque dessin.
pub struct SunApp {
    text: TextRenderer,
    place: Place,
}

impl SunApp {
    /// Crée la dock-app pour la position `place`.
    pub fn new(place: Place) -> Self {
        SunApp {
            text: TextRenderer::new(),
            place,
        }
    }

    /// Dessin à un instant donné (tests, galerie).
    ///
    /// Mise en page : fond de ciel (jour ou nuit), arc de la course du
    /// Soleil, ligne d'horizon, disque du Soleil placé sur l'arc au prorata
    /// du temps écoulé entre lever et coucher, heures de lever et de coucher
    /// en bas. Les heures de [`rise_set`] sont en UTC, alors que `t` vient de
    /// l'horloge locale dans [`DockApp::draw`].
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let rise_set = rise_set(t.date(), self.place);
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let now = t.time().num_seconds_from_midnight() as f64;

        // Étape 1 : géométrie. `arc_y` donne la hauteur de l'arc pour une
        // position `p` entre 0 (lever) et 1 (coucher), selon un demi-sinus.
        let (x0, x1) = (INNER.x + 2.0, INNER.x + INNER.w - 2.0);
        // Arc entre l'horizon et le haut de l'écran ; les heures en dessous.
        let horizon = 43.0;
        let top = 13.0;
        let arc_y = |p: f32| horizon - (horizon - top) * (std::f32::consts::PI * p).sin();
        // Arc théorique de la journée (lever à gauche, coucher à droite).
        let arc = |g: &mut Painter, c: Rgba| {
            let n = 12;
            for i in 0..n {
                let a = i as f32 / n as f32;
                let b = (i + 1) as f32 / n as f32;
                g.line(
                    x0 + (x1 - x0) * a,
                    arc_y(a),
                    x0 + (x1 - x0) * b,
                    arc_y(b),
                    1.0,
                    c,
                );
            }
        };

        // Étape 2 : dessin selon qu'il y a un lever et un coucher ce jour-là.
        match rise_set {
            Some(_) => {
                let offset = chrono::Local::now().offset().local_minus_utc() as i64;
                let (lr, ls) = local_rise_set_secs(t.date(), self.place, offset).unwrap_or((0, 0));
                let (r, s) = (lr as f64, ls as f64);
                // Jour : le Soleil est levé à cette heure-ci.
                let day = is_day(now, r, s);
                g.rect(
                    INNER.x,
                    INNER.y,
                    INNER.w,
                    INNER.h,
                    if day { SKY } else { NIGHT },
                );
                arc(&mut g, if day { HORIZON } else { color::TRACK });
                // Ligne d'horizon.
                g.line(INNER.x, horizon, INNER.x + INNER.w, horizon, 1.0, HORIZON);
                // Soleil sur son arc (sous l'horizon la nuit, en creux).
                // Position sur l'arc : part du lever, arrive au coucher.
                // `rem_euclid` gère le jour à cheval sur minuit (voir
                // [`is_day`]) ; `max(1.0)` évite la division par zéro.
                let p = if day {
                    let elapsed = (now - r).rem_euclid(86_400.0);
                    let length = (s - r).rem_euclid(86_400.0).max(1.0);
                    (elapsed / length).clamp(0.0, 1.0)
                } else {
                    -0.35
                };
                let sun_y = arc_y(p as f32) - 3.0;
                g.disc(
                    x0 + (x1 - x0) * p as f32,
                    sun_y,
                    5.0,
                    if day { SUN } else { color::DIM },
                );
                // Heures de lever et de coucher.
                let labels = if day { color::INK } else { color::DIM };
                let hhmm = |secs: f64| {
                    format!(
                        "{:02}:{:02}",
                        (secs / 3600.0) as u32,
                        ((secs % 3600.0) / 60.0) as u32
                    )
                };
                g.text(
                    &format!("↑{}", hhmm(r)),
                    6.0,
                    true,
                    labels,
                    INNER.x,
                    INNER.w,
                    51.0,
                    waystep_dockapp::Align::Left,
                );
                g.text(
                    &format!("↓{}", hhmm(s)),
                    6.0,
                    true,
                    labels,
                    INNER.x,
                    INNER.w,
                    51.0,
                    waystep_dockapp::Align::Right,
                );
            }
            None => {
                // Nuit ou jour polaire : pas d'arc, juste la date.
                g.rect(INNER.x, INNER.y, INNER.w, INNER.h, NIGHT);
                g.text(
                    "☀",
                    16.0,
                    false,
                    SUN,
                    INNER.x,
                    INNER.w,
                    30.0,
                    waystep_dockapp::Align::Center,
                );
            }
        }
    }
}

/// Contrat avec le SDK : redessin chaque minute, pour que le Soleil avance
/// sur son arc. Pas de réaction au clic (comportement par défaut du trait).
impl DockApp for SunApp {
    fn app_id(&self) -> String {
        "waystep-sun".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let now = chrono::Local::now().naive_local();
        self.draw_at(canvas, scale, now);
    }
}

/// Position d'après les arguments `--lat <v> --lon <v>`.
///
/// `value` est une fermeture qui capture `args` : elle cherche l'option,
/// prend l'argument suivant et tente de le lire comme nombre. Une valeur
/// absente ou illisible prend celle de Paris ; les bornes évitent les
/// pôles exacts, où le calcul n'a plus de sens.
pub fn place_from_args(args: &[String]) -> Place {
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse::<f64>().ok())
    };
    Place {
        lat: value("--lat")
            .unwrap_or(Place::default().lat)
            .clamp(-89.9, 89.9),
        lon: value("--lon")
            .unwrap_or(Place::default().lon)
            .clamp(-180.0, 180.0),
    }
}

/// Tests : levers et couchers à Paris à l'équinoxe et au solstice, nuit
/// polaire, lecture des arguments.
#[cfg(test)]
mod tests {
    use super::*;

    fn paris() -> Place {
        Place::default()
    }

    #[test]
    fn equinox_at_paris() {
        // Équinoxe du 20 mars 2026 : lever ≈ 05 h 55 UTC, coucher ≈ 18 h 05 UTC.
        let (rise, set) = rise_set(NaiveDate::from_ymd_opt(2026, 3, 20).unwrap(), paris()).unwrap();
        let r = rise.num_seconds_from_midnight() as f64 / 3600.0;
        let s = set.num_seconds_from_midnight() as f64 / 3600.0;
        assert!((r - 5.9).abs() < 0.3, "lever {r} h");
        assert!((s - 18.1).abs() < 0.3, "coucher {s} h");
    }

    /// Jour normal (lever < coucher) et jour à cheval sur minuit
    /// (`r > s`, décalage horaire incohérent avec la longitude) : dans ce
    /// cas la nuit est l'intervalle central, pas le jour.
    #[test]
    fn is_day_handles_midnight_crossing() {
        // Lever 7 h, coucher 18 h : jour entre les deux, nuit autour.
        assert!(is_day(7.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        assert!(is_day(12.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        assert!(!is_day(3.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        assert!(!is_day(23.0 * 3600.0, 7.0 * 3600.0, 18.0 * 3600.0));
        // Coucher 0 h 30, lever 23 h : jour de 23 h à 0 h 30 (via minuit).
        let r = 23.0 * 3600.0;
        let s = 0.5 * 3600.0;
        assert!(is_day(r, r, s), "au lever");
        assert!(is_day(0.0, r, s), "minuit");
        assert!(is_day(s, r, s), "au coucher");
        assert!(!is_day(12.0 * 3600.0, r, s), "plein jour de nuit au milieu");
    }

    /// À Nouméa (UTC+11), le matin local tombe en plein jour.
    #[test]
    fn noumea_is_in_daylight_at_local_morning() {
        // À Nouméa (UTC+11), le lever est vers 19 h UTC : comparé à l'heure
        // locale sans conversion, le matin tombait en « nuit ».
        let noumea = Place {
            lat: -22.27,
            lon: 166.44,
        };
        let (rise, set) = local_rise_set_secs(
            NaiveDate::from_ymd_opt(2026, 3, 20).unwrap(),
            noumea,
            11 * 3600,
        )
        .unwrap();
        assert!(set > rise, "lever {rise} s avant coucher {set} s en local");
        assert!((rise..=set).contains(&(10 * 3600)), "10 h locales : jour");
        assert!(!(rise..=set).contains(&(23 * 3600)), "23 h locales : nuit");
    }

    #[test]
    fn solstice_is_long_at_paris() {
        let (rise, set) = rise_set(NaiveDate::from_ymd_opt(2026, 6, 21).unwrap(), paris()).unwrap();
        let len = set.num_seconds_from_midnight() as f64 - rise.num_seconds_from_midnight() as f64;
        assert!(len > 15.5 * 3600.0 && len < 16.5 * 3600.0, "{len} s");
    }

    #[test]
    fn polar_night_has_no_sun() {
        let tromso = Place {
            lat: 69.65,
            lon: 18.96,
        };
        // Solstice d'hiver à Tromsø : soleil de midi sous l'horizon.
        assert_eq!(
            rise_set(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), tromso),
            None
        );
    }

    #[test]
    fn arguments_are_read() {
        let args: Vec<String> = ["--lat", "41.9", "--lon", "12.5"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            place_from_args(&args),
            Place {
                lat: 41.9,
                lon: 12.5
            }
        );
        assert_eq!(place_from_args(&[]), Place::default());
    }
}
