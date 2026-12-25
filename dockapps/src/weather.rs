// SPDX-License-Identifier: GPL-3.0-or-later
//! Today's weather, after wmforecast. Source: the open API of open-meteo.com,
//! queried through `curl` (no HTTP dependency); minimal JSON parsing of the
//! useful fields. Click: refresh right away.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-weather.rs` reads the location with
//! [`config_from_args`], then launches a [`Weather`] through
//! [`crate::launch`]. The first request starts with the dock-app, in a
//! background thread so the tile never waits on the network; the SDK calls
//! `tick` every two seconds to collect its answer, and a new request is only
//! made once the last one is thirty minutes old.
//!
//! Rather than a full JSON parser, [`json_number`] looks for the few useful
//! numbers directly in the text: open-meteo's response has a fixed, flat
//! shape, which is enough here. Weather codes follow the WMO (World
//! Meteorological Organization) standard: one number per situation (0 clear
//! sky, 61 light rain, 95 thunderstorm…).
//!
//! ## Rust notions met here
//!
//! - `match` with multiple patterns (`1 | 2`) and ranges (`45..=48`).
//! - String slices (`&text[start..]`): a borrowed view on part of the text,
//!   without copying. Indices are in bytes.
//! - The `?` operator in a function returning `Option`: each failing step
//!   makes the function return `None`.
//! - `while let`: loops as long as a search finds an occurrence.
//! - Raw strings `r#"…"#` in the tests, to write JSON without escaping the
//!   quotes.

use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Conditions rendered as vector icons, from open-meteo's WMO codes.
///
/// Each variant corresponds to an icon drawn by `draw_sky`.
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

/// Maps a WMO code to one of the icons. Unknown codes give an overcast sky.
/// `match` checks at compile time that every possible value is covered,
/// hence the final `_` branch.
pub fn sky_from_code(code: u32) -> Sky {
    match code {
        0 => Sky::Clear,
        1 | 2 => Sky::Partly,
        3 => Sky::Cloudy,
        // Fog and rime fog (WMO codes 45 to 48).
        45..=48 => Sky::Fog,
        51..=67 | 80..=82 => Sky::Rain,
        71..=77 | 85 | 86 => Sky::Snow,
        95..=99 => Sky::Storm,
        _ => Sky::Cloudy,
    }
}

/// Current report: temperature, WMO code, today's extremes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    pub temp: f64,
    pub code: u32,
    pub max: f64,
    pub min: f64,
}

/// Numeric value of `key` in the JSON object `section` (`"current"`,
/// `"daily"`), first occurrence. The section is looked up first: the
/// response also contains `current_units`, `daily_units`… where the same
/// keys have a unit as their value (`"°C"`), in an order the API does not
/// guarantee.
pub fn json_number(text: &str, section: &str, key: &str) -> Option<f64> {
    // Step 1: move to the section's object (after `"current":`), keeping
    // only the content between the braces.
    let start = find_key(text, section)?;
    let body = &text[start..];
    let body = body.trim_start().strip_prefix('{')?;
    // End of the section's object (no nested object at open-meteo).
    let body = &body[..body.find('}')?];
    // Step 2: look for the key in that section, then cut out the number
    // that follows (digits, sign, point, exponent).
    let i = find_key(body, key)?;
    let rest = body[i..].trim_start();
    // open-meteo returns the day's extremes in arrays.
    let rest = rest.trim_start_matches('[').trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok()
}

/// Position right after `"key":` in `text`.
///
/// Looks for `"key"` in quotes (so as not to confuse `temperature_2m` with
/// `temperature_2m_max`), then checks that a `:` follows. An occurrence not
/// followed by `:` is a value, not a key: the search carries on past it.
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

/// Extracts the full report from an open-meteo response, or `None` if one
/// of the four numbers is missing. `?` on each field avoids four explicit
/// checks.
pub fn parse_report(text: &str) -> Option<Report> {
    Some(Report {
        temp: json_number(text, "current", "temperature_2m")?,
        code: json_number(text, "current", "weather_code")? as u32,
        max: json_number(text, "daily", "temperature_2m_max")?,
        min: json_number(text, "daily", "temperature_2m_min")?,
    })
}

/// Weather at the location; the extremes and the report are updated at
/// most every thirty minutes, and on click.
///
/// `city` is the title shown at the top of the tile; `fetched` is the
/// instant of the last request, successful or not; `rx` receives the
/// answer of the request in progress.
pub struct Weather {
    text: TextRenderer,
    pub lat: f64,
    pub lon: f64,
    pub city: String,
    report: Option<Report>,
    fetched: Option<Instant>,
    rx: Option<Receiver<Option<Report>>>,
}

/// Minimum interval between two automatic requests.
const REFRESH: Duration = Duration::from_secs(30 * 60);

impl Weather {
    /// Creates the dock-app; without a city name, the title is "Weather"
    /// in the locale's language.
    /// `unwrap_or_else` only builds that default title if it is needed.
    pub fn new(lat: f64, lon: f64, city: Option<String>) -> Self {
        Weather {
            text: TextRenderer::new(),
            lat,
            lon,
            city: city.unwrap_or_else(|| crate::i18n::Lang::from_env().weather().into()),
            report: None,
            fetched: None,
            rx: None,
        }
    }

    /// [`Weather::new`] with the first request already on its way: the
    /// report shows up within seconds of the start.
    pub fn started(lat: f64, lon: f64, city: Option<String>) -> Self {
        let mut app = Self::new(lat, lon, city);
        app.request();
        app
    }

    /// Frozen state (gallery, tests): no network.
    pub fn preset(report: Report, city: &str) -> Self {
        Weather {
            text: TextRenderer::new(),
            lat: 0.0,
            lon: 0.0,
            city: city.into(),
            report: Some(report),
            fetched: Some(Instant::now()),
            rx: None,
        }
    }

    /// Request URL: current temperature and weather code, today's
    /// extremes, in the location's time zone (`timezone=auto`). The `\` at
    /// the end of a line continues the string without inserting a line
    /// break.
    fn url(&self) -> String {
        format!(
            "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}\
             &current=temperature_2m,weather_code\
             &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto",
            self.lat, self.lon
        )
    }

    /// Starts a request to open-meteo in a background thread, unless one
    /// is already running. `curl -fsS` fails on an HTTP error and only
    /// prints errors; `--max-time 8` caps the wait. The request time is
    /// recorded even if it fails, so the next automatic attempt happens
    /// thirty minutes later.
    pub fn request(&mut self) {
        if self.rx.is_some() {
            return;
        }
        let url = self.url();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let out = Command::new("curl")
                .args(["-fsS", "--max-time", "8", &url])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
            // The receiver may be gone if the app quit: nothing to do then.
            let _ = tx.send(out.as_deref().and_then(parse_report));
        });
        self.rx = Some(rx);
        self.fetched = Some(Instant::now());
    }

    /// Takes the answer of the request in progress, if it has arrived;
    /// returns `true` if the display changes. A failed request (network
    /// down…) keeps the last weather shown.
    pub fn collect(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(answer) => {
                self.rx = None;
                match answer {
                    Some(report) => {
                        let changed = Some(report) != self.report;
                        self.report = Some(report);
                        changed
                    }
                    None => false,
                }
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                false
            }
        }
    }

    /// True if no request has happened yet, or if the last one is at least
    /// [`REFRESH`] old.
    fn due(&self) -> bool {
        self.fetched.is_none_or(|t| t.elapsed() >= REFRESH)
    }

    /// Weather icon, as vector graphics, centred on (cx, cy).
    pub(crate) fn draw_sky(g: &mut Painter, sky: Sky, cx: f32, cy: f32) {
        // Two drawing closures reused by several icons: a sun (disc and
        // eight rays) and a cloud (three discs resting on a rectangle), at
        // scale `s`. They take the `Painter` as a parameter instead of
        // capturing it, so that every branch of the `match` can still use
        // it.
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

/// Contract with the SDK: check every minute, request at most every thirty
/// minutes; a click forces a request.
impl DockApp for Weather {
    fn app_id(&self) -> String {
        "waystep-weather".into()
    }

    /// Short, to show an answer soon after it arrives; the network is
    /// only used every thirty minutes.
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        let changed = self.collect();
        if self.due() {
            self.request();
        }
        changed
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.request();
        false
    }

    /// Draws the city name, then the icon, the current temperature and
    /// today's extremes; "…" as long as no report is available.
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

/// Where the weather is asked for by default: the reference city of the
/// local time zone (place and name, such as Noumea for Pacific/Noumea),
/// otherwise Paris with no name.
pub fn local_place() -> (f64, f64, Option<String>) {
    let coords = crate::globe::local_zone_coords();
    let name = crate::globe::local_zone().map(|z| crate::tz::city_label(&z));
    match coords {
        Some((lat, lon)) => (lat as f64, lon as f64, name),
        None => (48.8566, 2.3522, None),
    }
}

/// Location and city name from `--lat <v> --lon <v> [--city <name>]`.
///
/// Same principle as `place_from_args` in the `sun` module: a missing or
/// unreadable value is replaced by the local place ([`local_place`]),
/// latitude bounded away from the poles. The name of that place is only
/// used when neither coordinate is given: a place of one's own has no
/// name to borrow.
pub fn config_from_args(args: &[String]) -> (f64, f64, Option<String>) {
    config_with(args, local_place())
}

/// [`config_from_args`] with the default place supplied (tests).
fn config_with(
    args: &[String],
    fallback: (f64, f64, Option<String>),
) -> (f64, f64, Option<String>) {
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
    };
    let number = |key: &str| value(key).and_then(|v| v.parse::<f64>().ok());
    let (lat, lon) = (number("--lat"), number("--lon"));
    let city = value("--city")
        .cloned()
        .or(if lat.is_none() && lon.is_none() {
            fallback.2
        } else {
            None
        });
    (
        lat.unwrap_or(fallback.0).clamp(-89.9, 89.9),
        lon.unwrap_or(fallback.1).clamp(-180.0, 180.0),
        city,
    )
}

/// Tests: extraction of values from an open-meteo response (including the
/// unit sections placed before), incomplete JSON, WMO codes, arguments.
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

    /// Real open-meteo response: the units come before the values.
    #[test]
    fn units_sections_are_skipped() {
        let text = r#"{"latitude":-22.25,"longitude":166.5,"current_units":{"time":"iso8601","interval":"seconds","temperature_2m":"°C","weather_code":"wmo code"},"current":{"time":"2026-11-13T15:00","interval":900,"temperature_2m":27.1,"weather_code":2},"daily_units":{"time":"iso8601","temperature_2m_max":"°C","temperature_2m_min":"°C"},"daily":{"time":["2026-11-13"],"temperature_2m_max":[28.4],"temperature_2m_min":[21.0]}}"#;
        let r = parse_report(text).unwrap();
        assert_eq!((r.temp, r.code, r.max, r.min), (27.1, 2, 28.4, 21.0));
    }

    /// Ensures that an empty section, an empty text or a non-numeric value
    /// give `None` rather than a panic.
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
        assert_eq!(sky_from_code(45), Sky::Fog, "fog");
        assert_eq!(sky_from_code(48), Sky::Fog, "rime as fog");
        assert_eq!(sky_from_code(63), Sky::Rain);
        assert_eq!(sky_from_code(73), Sky::Snow);
        assert_eq!(sky_from_code(95), Sky::Storm);
        assert_eq!(sky_from_code(42), Sky::Cloudy);
    }

    #[test]
    fn the_answer_is_collected_without_waiting() {
        // A request in flight: nothing yet, then the report once the
        // answer is sent; a failed answer keeps the last report.
        let mut app = Weather::new(0.0, 0.0, Some("Here".into()));
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        assert!(!app.collect(), "no answer yet");
        let report = parse_report(SAMPLE).unwrap();
        tx.send(Some(report)).unwrap();
        assert!(app.collect());
        assert_eq!(app.report, Some(report));
        assert!(app.rx.is_none(), "a new request may start");
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        tx.send(None).unwrap();
        assert!(!app.collect());
        assert_eq!(app.report, Some(report), "kept after a failure");
    }

    #[test]
    fn arguments_are_read() {
        let args: Vec<String> = ["--lat", "45.7", "--lon", "4.8", "--city", "Lyon"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            config_with(&args, (0.0, 0.0, None)),
            (45.7, 4.8, Some("Lyon".into()))
        );
        // Without arguments: the local place and its name.
        let noumea = || (-22.27, 166.45, Some("Noumea".to_owned()));
        assert_eq!(config_with(&[], noumea()), noumea());
        // Coordinates of one's own: no borrowed name.
        let lima: Vec<String> = ["--lat", "-12", "--lon", "-77"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(config_with(&lima, noumea()), (-12.0, -77.0, None));
    }
}
