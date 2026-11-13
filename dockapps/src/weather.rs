// SPDX-License-Identifier: GPL-3.0-or-later
//! Météo du jour, d'après wmforecast. Source : l'API ouverte open-meteo.com,
//! interrogée via `curl` (pas de dépendance HTTP) ; analyse JSON minimale des
//! champs utiles. Clic : rafraîchir tout de suite.

use std::process::Command;
use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Conditions rendues en vectoriel, d'après les codes WMO d'open-meteo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sky {
    Clear,
    Partly,
    Cloudy,
    Fog,
    Rain,
    Snow,
    Storm,
}

pub fn sky_from_code(code: u32) -> Sky {
    match code {
        0 => Sky::Clear,
        1 | 2 => Sky::Partly,
        3 | 45..=48 => Sky::Cloudy,
        51..=67 | 80..=82 => Sky::Rain,
        71..=77 | 85 | 86 => Sky::Snow,
        95..=99 => Sky::Storm,
        _ => Sky::Cloudy,
    }
}

/// Relevé courant : température, code WMO, extrêmes du jour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    pub temp: f64,
    pub code: u32,
    pub max: f64,
    pub min: f64,
}

/// Valeur numérique de `key` dans l'objet JSON `section` (`"current"`,
/// `"daily"`), première occurrence. La section est cherchée d'abord : la
/// réponse contient aussi `current_units`, `daily_units`… où les mêmes clés
/// ont pour valeur une unité (`"°C"`), dans un ordre que l'API ne garantit pas.
pub fn json_number(text: &str, section: &str, key: &str) -> Option<f64> {
    let start = find_key(text, section)?;
    let body = &text[start..];
    let body = body.trim_start().strip_prefix('{')?;
    // Fin de l'objet de la section (sans objet imbriqué chez open-meteo).
    let body = &body[..body.find('}')?];
    let i = find_key(body, key)?;
    let rest = body[i..].trim_start();
    // open-meteo renvoie les extrêmes du jour dans des tableaux.
    let rest = rest.trim_start_matches('[').trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok()
}

/// Position juste après `"key":` dans `text`.
fn find_key(text: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(i) = text[from..].find(&needle) {
        let after = from + i + needle.len();
        if let Some(rest) = text[after..].trim_start().strip_prefix(':') {
            return Some(text.len() - rest.len());
        }
        from = after;
    }
    None
}

pub fn parse_report(text: &str) -> Option<Report> {
    Some(Report {
        temp: json_number(text, "current", "temperature_2m")?,
        code: json_number(text, "current", "weather_code")? as u32,
        max: json_number(text, "daily", "temperature_2m_max")?,
        min: json_number(text, "daily", "temperature_2m_min")?,
    })
}

/// Météo du lieu ; les extrêmes et le relevé sont mis à jour au plus toutes
/// les trente minutes, et sur clic.
pub struct Weather {
    text: TextRenderer,
    pub lat: f64,
    pub lon: f64,
    pub city: String,
    report: Option<Report>,
    fetched: Option<Instant>,
}

const REFRESH: Duration = Duration::from_secs(30 * 60);

impl Weather {
    pub fn new(lat: f64, lon: f64, city: Option<String>) -> Self {
        Weather {
            text: TextRenderer::new(),
            lat,
            lon,
            city: city.unwrap_or_else(|| "Météo".into()),
            report: None,
            fetched: None,
        }
    }

    /// État figé (galerie, tests) : pas de réseau.
    pub fn preset(report: Report, city: &str) -> Self {
        Weather {
            text: TextRenderer::new(),
            lat: 0.0,
            lon: 0.0,
            city: city.into(),
            report: Some(report),
            fetched: Some(Instant::now()),
        }
    }

    fn url(&self) -> String {
        format!(
            "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}\
             &current=temperature_2m,weather_code\
             &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto",
            self.lat, self.lon
        )
    }

    pub fn fetch(&mut self) -> bool {
        let out = Command::new("curl")
            .args(["-fsS", "--max-time", "8", &self.url()])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        self.fetched = Some(Instant::now());
        let report = out.as_deref().and_then(parse_report);
        let changed = report != self.report;
        self.report = report;
        changed
    }

    fn due(&self) -> bool {
        self.fetched.is_none_or(|t| t.elapsed() >= REFRESH)
    }

    /// Icône du temps, en vectoriel, centrée en (cx, cy).
    pub(crate) fn draw_sky(g: &mut Painter, sky: Sky, cx: f32, cy: f32) {
        let sun = |g: &mut Painter, x: f32, y: f32, r: f32| {
            for i in 0..8 {
                let a = std::f32::consts::TAU * i as f32 / 8.0;
                g.line(
                    x + (r + 1.5) * a.cos(),
                    y + (r + 1.5) * a.sin(),
                    x + (r + 4.0) * a.cos(),
                    y + (r + 4.0) * a.sin(),
                    1.2,
                    color::AMBER,
                );
            }
            g.disc(x, y, r, color::AMBER);
        };
        let cloud = |g: &mut Painter, x: f32, y: f32, s: f32, c: Rgba| {
            g.disc(x - 5.0 * s, y + 1.0 * s, 4.5 * s, c);
            g.disc(x + 1.0 * s, y - 2.0 * s, 5.5 * s, c);
            g.disc(x + 6.0 * s, y + 1.0 * s, 4.0 * s, c);
            g.rect(x - 8.0 * s, y + 1.0 * s, 17.0 * s, 4.5 * s, c);
        };
        match sky {
            Sky::Clear => sun(g, cx, cy, 7.0),
            Sky::Partly => {
                sun(g, cx + 5.0, cy - 5.0, 5.0);
                cloud(g, cx - 3.0, cy + 3.0, 0.9, color::DIM);
            }
            Sky::Cloudy | Sky::Fog => {
                cloud(g, cx, cy, 1.1, color::DIM);
                if sky == Sky::Fog {
                    for dy in [4.0, 8.0] {
                        g.line(cx - 10.0, cy + dy, cx + 10.0, cy + dy, 1.0, color::DIM);
                    }
                }
            }
            Sky::Rain | Sky::Storm => {
                cloud(g, cx, cy - 4.0, 1.0, color::DIM);
                if sky == Sky::Storm {
                    g.polygon(
                        &[
                            (cx + 1.0, cy + 1.0),
                            (cx - 3.0, cy + 8.0),
                            (cx - 0.5, cy + 8.0),
                            (cx - 2.0, cy + 14.0),
                            (cx + 3.0, cy + 6.0),
                            (cx + 0.5, cy + 6.0),
                        ],
                        color::AMBER,
                    );
                } else {
                    for i in 0..3 {
                        let x = cx - 6.0 + 6.0 * i as f32;
                        g.line(x, cy + 2.0, x - 1.5, cy + 9.0, 1.2, color::INK);
                    }
                }
            }
            Sky::Snow => {
                cloud(g, cx, cy - 4.0, 1.0, color::DIM);
                for i in 0..3 {
                    g.disc(cx - 6.0 + 6.0 * i as f32, cy + 6.0, 1.3, color::DIM);
                }
            }
        }
    }
}

impl DockApp for Weather {
    fn app_id(&self) -> String {
        "waystep-weather".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    fn tick(&mut self) -> bool {
        if self.due() {
            self.fetch()
        } else {
            false
        }
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.fetch()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.text(
            &self.city,
            7.5,
            true,
            color::DIM,
            INNER.x,
            INNER.w,
            11.0,
            Align::Center,
        );
        match self.report {
            Some(r) => {
                Self::draw_sky(&mut g, sky_from_code(r.code), 32.0, 26.0);
                g.text(
                    &format!("{:.0}°", r.temp),
                    12.0,
                    true,
                    color::INK,
                    INNER.x,
                    INNER.w,
                    44.0,
                    Align::Center,
                );
                g.text(
                    &format!("{:.0}° / {:.0}°", r.min, r.max),
                    6.5,
                    false,
                    color::DIM,
                    INNER.x,
                    INNER.w,
                    53.0,
                    Align::Center,
                );
            }
            None => {
                g.text(
                    "…",
                    14.0,
                    false,
                    color::DIM,
                    INNER.x,
                    INNER.w,
                    34.0,
                    Align::Center,
                );
            }
        }
    }
}

/// Position et nom de ville d'après `--lat <v> --lon <v> [--city <nom>]`.
pub fn config_from_args(args: &[String]) -> (f64, f64, Option<String>) {
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
    };
    let lat = value("--lat")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(48.8566)
        .clamp(-89.9, 89.9);
    let lon = value("--lon")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(2.3522)
        .clamp(-180.0, 180.0);
    (lat, lon, value("--city").cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"latitude":48.85,"current":{"time":"2026-11-13T10:00","temperature_2m":12.4,"weather_code":61},"daily":{"time":["2026-11-13"],"temperature_2m_max":[14.2],"temperature_2m_min":[6.8]}}"#;

    #[test]
    fn report_is_extracted_from_open_meteo_json() {
        let r = parse_report(SAMPLE).unwrap();
        assert_eq!(r.temp, 12.4);
        assert_eq!(r.code, 61);
        assert_eq!(r.max, 14.2);
        assert_eq!(r.min, 6.8);
        assert_eq!(sky_from_code(r.code), Sky::Rain);
    }

    /// Réponse réelle d'open-meteo : les unités viennent avant les valeurs.
    #[test]
    fn units_sections_are_skipped() {
        let text = r#"{"latitude":-22.25,"longitude":166.5,"current_units":{"time":"iso8601","interval":"seconds","temperature_2m":"°C","weather_code":"wmo code"},"current":{"time":"2026-11-13T15:00","interval":900,"temperature_2m":27.1,"weather_code":2},"daily_units":{"time":"iso8601","temperature_2m_max":"°C","temperature_2m_min":"°C"},"daily":{"time":["2026-11-13"],"temperature_2m_max":[28.4],"temperature_2m_min":[21.0]}}"#;
        let r = parse_report(text).unwrap();
        assert_eq!((r.temp, r.code, r.max, r.min), (27.1, 2, 28.4, 21.0));
    }

    #[test]
    fn malformed_json_gives_nothing() {
        assert_eq!(parse_report("{\"current\":{}}"), None);
        assert_eq!(parse_report(""), None);
        assert_eq!(json_number("{\"s\":{\"a\":true}}", "s", "a"), None);
    }

    #[test]
    fn weather_codes_map_to_skies() {
        assert_eq!(sky_from_code(0), Sky::Clear);
        assert_eq!(sky_from_code(2), Sky::Partly);
        assert_eq!(sky_from_code(3), Sky::Cloudy);
        assert_eq!(sky_from_code(45), Sky::Cloudy);
        assert_eq!(sky_from_code(63), Sky::Rain);
        assert_eq!(sky_from_code(73), Sky::Snow);
        assert_eq!(sky_from_code(95), Sky::Storm);
        assert_eq!(sky_from_code(42), Sky::Cloudy);
    }

    #[test]
    fn arguments_are_read() {
        let args: Vec<String> = ["--lat", "45.7", "--lon", "4.8", "--city", "Lyon"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(config_from_args(&args), (45.7, 4.8, Some("Lyon".into())));
        assert_eq!(config_from_args(&[]).0, 48.8566);
    }
}
