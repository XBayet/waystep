// SPDX-License-Identifier: GPL-3.0-or-later
//! Moniteur système, d'après wmsysmon : temps de fonctionnement, mémoire,
//! swap, interruptions par seconde et charge moyenne — tout depuis `/proc`.

use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::{
    i18n::Lang,
    sources::{self, Mem, Sys},
};

/// Analyse `/proc/uptime` : secondes de fonctionnement.
pub fn parse_uptime(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse::<f64>().ok()
}

/// Nombre d'interruptions cumulées dans `/proc/stat` (ligne `intr NNN …`).
pub fn parse_intr(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("intr "))?;
    line.split_whitespace().nth(1)?.parse::<u64>().ok()
}

/// « 2 j 03:24 » : jours, heures, minutes.
pub fn uptime_label(seconds: f64) -> String {
    let total = seconds.floor().max(0.0) as u64;
    let days = total / 86_400;
    let (h, m) = ((total % 86_400) / 3600, (total % 3600) / 60);
    if days > 0 {
        format!("{days} {} {h:02}:{m:02}", Lang::from_env().days_short())
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// Écran de supervision système.
pub struct SysMon {
    text: TextRenderer,
    sys: Sys,
    uptime: Option<f64>,
    mem: Option<Mem>,
    load: Option<[f32; 3]>,
    prev_intr: Option<(u64, Instant)>,
    intr_rate: Option<f32>,
}

impl SysMon {
    pub fn new(sys: Sys) -> Self {
        SysMon {
            text: TextRenderer::new(),
            sys,
            uptime: None,
            mem: None,
            load: None,
            prev_intr: None,
            intr_rate: None,
        }
    }

    pub fn sample(&mut self) -> bool {
        self.uptime = self
            .sys
            .read("proc/uptime")
            .as_deref()
            .and_then(parse_uptime);
        self.mem = self
            .sys
            .read("proc/meminfo")
            .as_deref()
            .and_then(sources::parse_meminfo);
        self.load = self
            .sys
            .read("proc/loadavg")
            .as_deref()
            .and_then(sources::parse_loadavg);
        if let Some(intr) = self.sys.read("proc/stat").as_deref().and_then(parse_intr) {
            let now = Instant::now();
            if let Some((prev, at)) = self.prev_intr {
                let dt = now.duration_since(at).as_secs_f64();
                if dt > 0.2 {
                    self.intr_rate = Some((intr.saturating_sub(prev) as f64 / dt) as f32);
                    self.prev_intr = Some((intr, now));
                }
            } else {
                self.prev_intr = Some((intr, now));
            }
        }
        true
    }

    fn row(g: &mut Painter, label: &str, value: &str, y: f32, value_color: Rgba) {
        g.text(label, 7.5, false, color::DIM, INNER.x, 20.0, y, Align::Left);
        g.text(
            value,
            9.5,
            true,
            value_color,
            INNER.x + 14.0,
            INNER.w - 14.0,
            y,
            Align::Right,
        );
    }
}

impl DockApp for SysMon {
    fn app_id(&self) -> String {
        "waystep-sysmon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Temps de fonctionnement, en tête.
        let up = self.uptime.map(uptime_label).unwrap_or_else(|| "—".into());
        g.text(
            &up,
            11.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            12.0,
            Align::Center,
        );
        let mem = self.mem.as_ref();
        let mem_used = mem.map_or(0.0, |m| m.used_fraction());
        Self::row(
            &mut g,
            "MEM",
            &format!("{} %", (mem_used * 100.0).round() as u32),
            23.0,
            level_color(mem_used),
        );
        g.bar(INNER.x, 27.0, INNER.w, 4.0, mem_used, level_color(mem_used));
        let swap_used = mem.and_then(|m| m.swap_fraction());
        Self::row(
            &mut g,
            "SWP",
            &swap_used
                .map(|f| format!("{} %", (f * 100.0).round() as u32))
                .unwrap_or_else(|| "—".into()),
            35.0,
            swap_used.map_or(color::DIM, level_color),
        );
        if let Some(f) = swap_used {
            g.bar(INNER.x, 39.0, INNER.w, 4.0, f, level_color(f));
        }
        Self::row(
            &mut g,
            "INT",
            &self
                .intr_rate
                .map(|r| format!("{:.0}/s", r))
                .unwrap_or_else(|| "—".into()),
            46.0,
            color::INK,
        );
        Self::row(
            &mut g,
            "LOAD",
            &self
                .load
                .map(|l| format!("{:.2}", l[0]))
                .unwrap_or_else(|| "—".into()),
            54.0,
            color::INK,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, rgb, SCALES};

    fn app() -> SysMon {
        let mut app = SysMon::new(fixture(
            "sysmon",
            &[
                ("proc/uptime", "189735.24 712304.55\n"),
                (
                    "proc/meminfo",
                    "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\nSwapTotal: 8000000 kB\nSwapFree: 7040000 kB\n",
                ),
                ("proc/loadavg", "0.40 0.90 0.70 2/345 1\n"),
                ("proc/stat", "cpu  1 1 1 1 1 1 1 1 0 0\nintr 123456789\n"),
            ],
        ));
        app.sample();
        app
    }

    #[test]
    fn uptime_is_parsed_and_formatted() {
        assert_eq!(parse_uptime("189735.24 712304.55"), Some(189735.24));
        assert_eq!(parse_uptime(""), None);
        assert_eq!(
            uptime_label(189_735.0),
            format!("2 {} 04:42", Lang::from_env().days_short())
        );
        assert_eq!(uptime_label(3_840.0), "01:04");
    }

    #[test]
    fn interrupts_are_parsed() {
        assert_eq!(
            parse_intr("cpu  1 1\nintr 123456789 blah\n"),
            Some(123_456_789)
        );
        assert_eq!(parse_intr("intr abc\n"), None);
        assert_eq!(parse_intr(""), None);
    }

    #[test]
    fn memory_and_load_are_sampled() {
        let app = app();
        let mem = app.mem.unwrap();
        assert!((mem.used_fraction() - 0.631_25).abs() < 0.01);
        assert_eq!(app.load, Some([0.40, 0.90, 0.70]));
        assert_eq!(app.intr_rate, None, "premier relevé : pas de taux");
    }

    #[test]
    fn interrupt_rate_uses_the_elapsed_time() {
        let mut a = app();
        let (intr, _) = a.prev_intr.unwrap();
        a.prev_intr = Some((intr, Instant::now() - Duration::from_secs(2)));
        a.sample();
        assert!(a.intr_rate.unwrap() >= 0.0);
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let mut a = app();
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            a.draw(&mut p, scale);
            // Le temps de fonctionnement est écrit (pixels clairs en tête).
            let s = scale as f32;
            let lit = ((10.0 * s) as u32..(54.0 * s) as u32)
                .filter(|&x| rgb(&p, x, (12.0 * s) as u32).0 > 128)
                .count();
            assert!(lit > 0, "scale {scale}");
        }
    }
}
