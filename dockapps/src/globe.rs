// SPDX-License-Identifier: GPL-3.0-or-later
//! Earth globe, after wmglobe: the Earth seen from space above the user's
//! time zone, with its continents, lit by the Sun where it is day now.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-globe.rs` calls [`crate::launch`] with a
//! [`Globe`]; the `waystep_dockapp` SDK talks to the Wayland compositor and
//! calls [`DockApp::draw`] once a minute (the day/night line moves by a
//! quarter of a degree in a minute).
//!
//! ## How the picture is made
//!
//! - **Where we look from**: the coordinates of the local time zone, read
//!   from the tz database's `zone1970.tab` (`Pacific/Noumea` is at
//!   22°16′ S, 166°27′ E). Without them, the longitude of the UTC offset
//!   on the equator ([`view_centre`]).
//! - **Continents**: a land mask of one bit per degree (360 × 180),
//!   computed from Natural Earth's 1:110m land polygons, which are in the
//!   public domain (`data/land-360x180.bin`, made by
//!   `scripts/gen-land-mask.py`).
//! - **Projection**: orthographic, the view from very far away. Each pixel
//!   of the disc is turned back into a latitude and a longitude
//!   ([`unproject`]), then coloured land or sea.
//! - **Day and night**: the Sun is straight overhead at the subsolar point
//!   ([`subsolar`]): its latitude is the declination of the season, its
//!   longitude follows UTC time. A point is lit when its direction and the
//!   Sun's make an angle under 90°; the twilight band is blended.
//!
//! [`Globe::draw_at`] takes the time and the view as parameters, so the
//! tests can draw a known moment.

use std::time::Duration;

use chrono::{DateTime, Datelike, Timelike, Utc};
use waystep_dockapp::{
    tiny_skia::{Pixmap, PremultipliedColorU8},
    widgets::{color, Painter},
    DockApp, Rgba, TextRenderer,
};

/// Land mask: 180 rows from north to south, 360 bits each from 180° W,
/// most significant bit first; 1 = land.
static LAND_MASK: &[u8; 8100] = include_bytes!("../data/land-360x180.bin");

/// Colours of the sea and of the land by day, then by night.
const OCEAN_DAY: [f32; 3] = [40.0, 95.0, 190.0];
const LAND_DAY: [f32; 3] = [80.0, 160.0, 80.0];
const OCEAN_NIGHT: [f32; 3] = [6.0, 12.0, 36.0];
const LAND_NIGHT: [f32; 3] = [16.0, 32.0, 22.0];
/// Marker of the place the globe is centred on.
const HOME: Rgba = color::RED;

/// Centre and radius of the globe, in pt.
const CX: f32 = 32.0;
const CY: f32 = 32.0;
const R: f32 = 23.0;

/// Half-width of the twilight band, as the cosine of the Sun's angle
/// (about 6° on each side of the day/night line).
const TWILIGHT: f32 = 0.1;

/// Whether the point at `lat`, `lon` (degrees) is land.
pub fn is_land(lat: f32, lon: f32) -> bool {
    let row = (90.0 - lat).floor().clamp(0.0, 179.0) as usize;
    let col = (lon + 180.0).rem_euclid(360.0).floor().min(359.0) as usize;
    LAND_MASK[row * 45 + col / 8] & (0x80 >> (col % 8)) != 0
}

/// Declination of the Sun in degrees (its latitude, so to speak), from the
/// day of the year: a sine approximation, ±23.44° at the solstices and 0
/// around the March equinox (day 81).
pub fn declination(day: u32) -> f32 {
    23.44 * (std::f32::consts::TAU * (day as f32 - 81.0) / 365.0).sin()
}

/// Latitude and longitude (degrees) of the subsolar point at `t`: the
/// declination, and the meridian where it is noon (0° at noon UTC,
/// 15° further west for each hour after).
pub fn subsolar(t: DateTime<Utc>) -> (f32, f32) {
    let hours = t.hour() as f32 + t.minute() as f32 / 60.0 + t.second() as f32 / 3600.0;
    let lon = ((12.0 - hours) * 15.0 + 180.0).rem_euclid(360.0) - 180.0;
    (declination(t.ordinal()), lon)
}

/// Coordinates of a tz database entry (`-2216+16627` or `+404251-0740023`:
/// sign, degrees, minutes and maybe seconds, latitude then longitude).
pub fn parse_coords(s: &str) -> Option<(f32, f32)> {
    let split = s[1..].find(['+', '-'])? + 1;
    let (lat, lon) = s.split_at(split);
    let angle = |v: &str, deg_digits: usize| -> Option<f32> {
        let sign = match v.chars().next()? {
            '+' => 1.0,
            '-' => -1.0,
            _ => return None,
        };
        let digits = &v[1..];
        if !digits.bytes().all(|b| b.is_ascii_digit()) || digits.len() < deg_digits + 2 {
            return None;
        }
        let num = |a: usize, b: usize| digits.get(a..b).map_or(Ok(0.0), str::parse::<f32>);
        let d = num(0, deg_digits).ok()?;
        let m = num(deg_digits, deg_digits + 2).ok()?;
        let sec = num(deg_digits + 2, deg_digits + 4).ok()?;
        Some(sign * (d + m / 60.0 + sec / 3600.0))
    };
    Some((angle(lat, 2)?, angle(lon, 3)?))
}

/// Coordinates of `zone` (`Pacific/Noumea`) in the text of `zone1970.tab`
/// or `zone.tab`: tab-separated lines "codes, coordinates, zone…".
pub fn zone_coords(tab: &str, zone: &str) -> Option<(f32, f32)> {
    tab.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|f| f.get(2) == Some(&zone))
        .and_then(|f| parse_coords(f[1]))
}

/// Name of the local time zone: `$TZ`, otherwise the target of
/// `/etc/localtime` after `zoneinfo/`.
pub fn local_zone() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if !tz.is_empty() {
            return Some(
                tz.rsplit_once("zoneinfo/")
                    .map_or(tz, |(_, z)| z)
                    .to_owned(),
            );
        }
    }
    let target = std::fs::read_link("/etc/localtime").ok()?;
    let target = target.to_string_lossy();
    Some(target.rsplit_once("zoneinfo/")?.1.to_owned())
}

/// Latitude and longitude of the local time zone's reference city, from
/// the zone tables of tzdata; `None` without a known zone.
pub fn local_zone_coords() -> Option<(f32, f32)> {
    local_zone().and_then(|zone| {
        ["zone1970.tab", "zone.tab"].iter().find_map(|tab| {
            let text = std::fs::read_to_string(format!("/usr/share/zoneinfo/{tab}")).ok()?;
            zone_coords(&text, &zone)
        })
    })
}

/// Latitude and longitude the globe is centred on: those of the local time
/// zone, otherwise the longitude of the UTC offset on the equator.
pub fn view_centre() -> (f32, f32) {
    local_zone_coords().unwrap_or_else(|| {
        let offset = chrono::Local::now().offset().local_minus_utc() as f32;
        (0.0, offset / 3600.0 * 15.0)
    })
}

/// Latitude and longitude (degrees) of the point seen at `(u, v)` of the
/// unit disc (`u` to the right, `v` up) when the globe is centred on
/// `centre`; `None` outside the disc. Inverse orthographic projection.
pub fn unproject(u: f32, v: f32, centre: (f32, f32)) -> Option<(f32, f32)> {
    let rho2 = u * u + v * v;
    if rho2 > 1.0 {
        return None;
    }
    let z = (1.0 - rho2).sqrt();
    let (phi0, lam0) = (centre.0.to_radians(), centre.1.to_radians());
    let lat = (z * phi0.sin() + v * phi0.cos()).clamp(-1.0, 1.0).asin();
    let lon = lam0 + u.atan2(z * phi0.cos() - v * phi0.sin());
    let lon = (lon.to_degrees() + 180.0).rem_euclid(360.0) - 180.0;
    Some((lat.to_degrees(), lon))
}

/// Unit vector pointing to `lat`, `lon` from the centre of the Earth.
fn direction(lat: f32, lon: f32) -> [f32; 3] {
    let (lat, lon) = (lat.to_radians(), lon.to_radians());
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}

/// Colour of the Earth at `lat`, `lon` when the Sun is overhead at `sun`.
pub fn earth_colour(lat: f32, lon: f32, sun: [f32; 3]) -> [f32; 3] {
    let n = direction(lat, lon);
    let light = n[0] * sun[0] + n[1] * sun[1] + n[2] * sun[2];
    // 0 in the night, 1 in the day, smooth in between.
    let t = ((light + TWILIGHT) / (2.0 * TWILIGHT)).clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    let (day, night) = if is_land(lat, lon) {
        (LAND_DAY, LAND_NIGHT)
    } else {
        (OCEAN_DAY, OCEAN_NIGHT)
    };
    [0, 1, 2].map(|i| night[i] + (day[i] - night[i]) * t)
}

/// The Earth seen from above the local time zone.
pub struct Globe {
    /// Text rasterizer that `Painter` requires (no text is drawn).
    text: TextRenderer,
    /// Latitude and longitude of the centre of the view, in degrees.
    centre: (f32, f32),
}

impl Globe {
    /// Globe centred on the local time zone ([`view_centre`]).
    pub fn new() -> Self {
        Globe::centred_on(view_centre())
    }

    /// Globe centred on `centre` (latitude, longitude in degrees).
    pub fn centred_on(centre: (f32, f32)) -> Self {
        Globe {
            text: TextRenderer::new(),
            centre,
        }
    }

    /// Draws the Earth at time `t`: the tile's screen, then the disc pixel
    /// by pixel, its edge smoothed over one pixel, and a dot on the place
    /// the view is centred on.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: DateTime<Utc>) {
        {
            let mut g = Painter::new(canvas, scale, &mut self.text);
            g.screen();
        }
        let (sun_lat, sun_lon) = subsolar(t);
        let sun = direction(sun_lat, sun_lon);
        let s = scale as f32;
        let (cx, cy, r) = (CX * s, CY * s, R * s);
        let width = canvas.width() as usize;
        let (x0, x1) = ((cx - r).floor() as usize, (cx + r).ceil() as usize);
        let (y0, y1) = ((cy - r).floor() as usize, (cy + r).ceil() as usize);
        let pixels = canvas.pixels_mut();
        for py in y0..y1 {
            for px in x0..x1 {
                let (dx, dy) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
                // Share of the pixel inside the disc, for a smooth edge.
                let cover = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
                if cover == 0.0 {
                    continue;
                }
                let (u, v) = ((dx / r).clamp(-1.0, 1.0), (-dy / r).clamp(-1.0, 1.0));
                let k = (u * u + v * v).sqrt().max(1.0);
                let Some((lat, lon)) = unproject(u / k, v / k, self.centre) else {
                    continue;
                };
                let c = earth_colour(lat, lon, sun);
                let Some(slot) = pixels.get_mut(py * width + px) else {
                    continue;
                };
                let under = slot.demultiply();
                let mix = |a: f32, b: u8| (a * cover + b as f32 * (1.0 - cover)).round() as u8;
                if let Some(p) = PremultipliedColorU8::from_rgba(
                    mix(c[0], under.red()),
                    mix(c[1], under.green()),
                    mix(c[2], under.blue()),
                    255,
                ) {
                    *slot = p;
                }
            }
        }
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.disc(CX, CY, 1.3, HOME);
    }
}

impl Default for Globe {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, one-minute refresh and drawing.
impl DockApp for Globe {
    fn app_id(&self) -> String {
        "waystep-globe".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, Utc::now());
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};
    use chrono::TimeZone;

    fn utc(month: u32, day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2025, month, day, hour, 0, 0).unwrap()
    }

    #[test]
    fn the_land_mask_knows_the_continents() {
        assert!(is_land(23.0, 10.0), "Sahara");
        assert!(is_land(-25.0, 135.0), "Australia");
        assert!(is_land(45.0, -100.0), "North America");
        assert!(is_land(-80.0, 0.0), "Antarctica");
        assert!(!is_land(0.0, -150.0), "Pacific");
        assert!(!is_land(-30.0, 70.0), "Indian Ocean");
        assert!(!is_land(30.0, -40.0), "Atlantic");
        // Edges of the grid stay in range.
        is_land(90.0, 180.0);
        is_land(-90.0, -180.0);
    }

    #[test]
    fn the_declination_follows_the_seasons() {
        assert!(declination(81).abs() < 0.5, "equinoxes: 0°");
        assert!(declination(172) > 23.0, "June solstice: +23.44°");
        assert!(declination(355) < -23.0, "December solstice: −23.44°");
    }

    #[test]
    fn the_sun_is_overhead_where_it_is_noon() {
        let (lat, lon) = subsolar(utc(6, 21, 12));
        assert!(lat > 23.0 && lon.abs() < 0.01, "{lat} {lon}");
        assert!((subsolar(utc(3, 22, 0)).1.abs() - 180.0).abs() < 0.01);
        // 18:00 UTC: noon at 90° W.
        assert!((subsolar(utc(3, 22, 18)).1 + 90.0).abs() < 0.01);
    }

    #[test]
    fn time_zones_give_their_coordinates() {
        let (lat, lon) = parse_coords("-2216+16627").unwrap();
        assert!((lat + 22.2667).abs() < 0.01 && (lon - 166.45).abs() < 0.01);
        let (lat, lon) = parse_coords("+404251-0740023").unwrap();
        assert!((lat - 40.714).abs() < 0.01 && (lon + 74.006).abs() < 0.01);
        assert_eq!(parse_coords("garbage"), None);
        let tab = "# comment\nFR\t+4852+00220\tEurope/Paris\nNC\t-2216+16627\tPacific/Noumea\n";
        assert!(zone_coords(tab, "Pacific/Noumea").unwrap().1 > 166.0);
        assert!(zone_coords(tab, "Europe/Paris").unwrap().0 > 48.0);
        assert_eq!(zone_coords(tab, "Mars/Olympus"), None);
    }

    #[test]
    fn the_projection_is_centred_on_the_view() {
        let centre = (-22.27, 166.45);
        let (lat, lon) = unproject(0.0, 0.0, centre).unwrap();
        assert!((lat - centre.0).abs() < 0.01 && (lon - centre.1).abs() < 0.01);
        // Up is north, right is east.
        assert!(unproject(0.0, 0.5, centre).unwrap().0 > centre.0);
        assert!(unproject(0.5, 0.0, (0.0, 0.0)).unwrap().1 > 0.0);
        assert_eq!(unproject(0.9, 0.9, centre), None);
    }

    #[test]
    fn the_sunlit_side_is_bright_and_the_night_dark() {
        // Centred on Africa: at noon UTC its centre is in the day and on
        // land, at midnight UTC in the night.
        let mut app = Globe::centred_on((10.0, 20.0));
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let at = (CX * scale as f32) as u32;
            let mut noon = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut noon, scale, utc(3, 22, 12));
            let mut midnight = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut midnight, scale, utc(3, 22, 0));
            // A little off the marker, still on land.
            let probe = at + (3.0 * scale) as u32;
            let day = rgb(&noon, probe, at);
            let night = rgb(&midnight, probe, at);
            assert!(day.1 > day.2, "land is green by day: {day:?}");
            assert!(day.1 > night.1 + 60, "day {day:?} vs night {night:?}");
            // The home marker sits in the middle.
            assert_eq!(rgb(&noon, at, at).0, HOME.0);
        }
    }
}
