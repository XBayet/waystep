// SPDX-License-Identifier: GPL-3.0-or-later
//! Fréquence du processeur, d'après wmcpufreq : fréquence actuelle la plus
//! élevée, plage min–max, depuis `/sys/devices/system/cpu/*/cpufreq`.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

use crate::sources::Sys;

/// Fréquences d'un système, en kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Freqs {
    pub cur: u64,
    pub min: u64,
    pub max: u64,
}

/// « 2.45 GHz » au-delà d'un gigahertz, « 812 MHz » en dessous.
pub fn format_freq(khz: u64) -> String {
    if khz >= 1_000_000 {
        format!("{:.2} GHz", khz as f64 / 1_000_000.0)
    } else {
        format!("{} MHz", khz / 1000)
    }
}

/// (« 3.65 », « GHz ») ou (« 812 », « MHz »).
pub fn split_freq(khz: u64) -> (String, &'static str) {
    if khz >= 1_000_000 {
        (format!("{:.2}", khz as f64 / 1_000_000.0), "GHz")
    } else {
        (format!("{}", khz / 1000), "MHz")
    }
}

/// Fréquences d'après un contenu `scaling_*_freq` (kHz).
pub fn parse_freq(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// Affiche la fréquence du processeur.
pub struct CpuFreq {
    text: TextRenderer,
    sys: Sys,
    freqs: Option<Freqs>,
}

impl CpuFreq {
    pub fn new(sys: Sys) -> Self {
        CpuFreq {
            text: TextRenderer::new(),
            sys,
            freqs: None,
        }
    }

    /// État figé (galerie, tests) : pas de lecture de `/sys`.
    pub fn preset(freqs: Freqs) -> Self {
        CpuFreq {
            text: TextRenderer::new(),
            sys: Sys::default(),
            freqs: Some(freqs),
        }
    }

    /// Relève les fréquences ; renvoie `true` si l'affichage change.
    pub fn sample(&mut self) -> bool {
        let base = "sys/devices/system/cpu";
        let cores: Vec<String> = self
            .sys
            .list(base)
            .into_iter()
            .filter(|n| {
                n.starts_with("cpu") && n.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit())
            })
            .collect();
        let mut freqs = None;
        if !cores.is_empty() {
            let mut cur = 0u64;
            let mut min = u64::MAX;
            let mut max = 0u64;
            for core in &cores {
                let cpufreq = format!("{base}/{core}/cpufreq");
                if let Some(f) = self
                    .sys
                    .read(&format!("{cpufreq}/scaling_cur_freq"))
                    .as_deref()
                    .and_then(parse_freq)
                {
                    cur = cur.max(f);
                    min = min.min(f);
                    max = max.max(
                        self.sys
                            .read(&format!("{cpufreq}/scaling_max_freq"))
                            .as_deref()
                            .and_then(parse_freq)
                            .unwrap_or(f),
                    );
                }
            }
            if cur > 0 {
                freqs = Some(Freqs {
                    cur,
                    min: if min == u64::MAX { 0 } else { min },
                    max,
                });
            }
        }
        let changed = freqs != self.freqs;
        self.freqs = freqs;
        changed
    }

    fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, freqs: Option<Freqs>) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(f) = freqs else {
            g.text(
                crate::i18n::Lang::from_env().no_sensor(),
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                32.0,
                Align::Center,
            );
            return;
        };
        // Valeur et unité séparées : « 3.65 GHz » ne tient pas en grand.
        let (value, unit) = split_freq(f.cur);
        g.text(
            &value,
            12.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            19.0,
            Align::Center,
        );
        g.text(
            unit,
            6.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            29.0,
            Align::Center,
        );
        let fraction = if f.max > 0 {
            (f.cur as f32 / f.max as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        g.bar(INNER.x, 35.0, INNER.w, 5.0, fraction, level_color(fraction));
        g.text(
            &format!(
                "{:.1} – {:.1}",
                f.min as f64 / 1_000_000.0,
                f.max as f64 / 1_000_000.0
            ),
            6.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            50.0,
            Align::Center,
        );
    }
}

impl Default for CpuFreq {
    fn default() -> Self {
        Self::new(Sys::default())
    }
}

impl DockApp for CpuFreq {
    fn app_id(&self) -> String {
        "waystep-cpufreq".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let freqs = self.freqs;
        self.draw_at(canvas, scale, freqs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, rgb, SCALES};
    use waystep_dockapp::Rgba;

    #[test]
    fn frequencies_are_formatted() {
        assert_eq!(format_freq(812_500), "812 MHz");
        assert_eq!(format_freq(2_450_000), "2.45 GHz");
        assert_eq!(format_freq(0), "0 MHz");
        assert_eq!(parse_freq("3_700_000\n"), None);
        assert_eq!(parse_freq("3700000\n"), Some(3_700_000));
    }

    #[test]
    fn sysfs_frequencies_are_sampled() {
        let sys = fixture(
            "cpufreq",
            &[
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
                    "3650000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_min_freq",
                    "2200000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
                    "4600000\n",
                ),
                (
                    "sys/devices/system/cpu/cpu1/cpufreq/scaling_cur_freq",
                    "2200000\n",
                ),
                ("sys/devices/system/cpu/cpuidle/state0/time", "5\n"),
            ],
        );
        let mut app = CpuFreq::new(sys);
        assert!(app.sample());
        assert_eq!(
            app.freqs,
            Some(Freqs {
                cur: 3_650_000,
                min: 2_200_000,
                max: 4_600_000
            })
        );
        assert!(!app.sample());
    }

    #[test]
    fn without_cpufreq_there_is_no_sensor() {
        let sys = fixture("cpufreq-vide", &[("proc/stat", "cpu 1 0 0 1\n")]);
        let mut app = CpuFreq::new(sys);
        assert!(!app.sample());
        assert_eq!(app.freqs, None);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = CpuFreq::preset(Freqs {
                cur: 3_650_000,
                min: 2_200_000,
                max: 4_600_000,
            });
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw(&mut p, scale);
        }
    }

    #[test]
    fn bar_tracks_the_current_frequency() {
        let mut app = CpuFreq::preset(Freqs {
            cur: 4_600_000,
            min: 2_200_000,
            max: 4_600_000,
        });
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        app.draw(&mut p, 1.0);
        assert_eq!(rgb(&p, 8, 37), rgb_of(level_color(1.0)));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
