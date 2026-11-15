// SPDX-License-Identifier: GPL-3.0-or-later
//! Bouteille d'eau, d'après bubblemon : le niveau d'eau suit la mémoire
//! utilisée, la couche sombre du fond le swap, les bulles montent d'autant
//! plus vite que le processeur est actif, et le canard flotte en surface.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

use crate::sources::{self, CpuTimes, Sys};

/// Eau, couche de swap et bulles (la palette commune n'a pas de bleu).
const WATER: Rgba = Rgba::rgb(52, 110, 200);
const DEEP: Rgba = Rgba::rgb(24, 48, 110);
const FOAM: Rgba = Rgba::rgb(210, 230, 255);
const DUCK: Rgba = Rgba::rgb(255, 200, 40);
const BEAK: Rgba = Rgba::rgb(255, 120, 30);

/// Bulles simultanées au maximum.
const BUBBLES_MAX: usize = 24;

/// Bouteille mémoire et bulles processeur.
pub struct Bubble {
    text: TextRenderer,
    sys: Sys,
    /// Mémoire utilisée (0 à 1).
    level: f32,
    /// Swap utilisé (0 à 1).
    swap: f32,
    /// Activité du processeur (0 à 1).
    load: f32,
    prev: Option<CpuTimes>,
    /// Bulles : x, y (pt) et vitesse (pt par tic).
    bubbles: Vec<[f32; 3]>,
    seed: u64,
}

impl Bubble {
    pub fn new(sys: Sys) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9, |d| u64::from(d.subsec_nanos()) | 1)
            | 1;
        let mut app = Bubble {
            text: TextRenderer::new(),
            sys,
            level: 0.0,
            swap: 0.0,
            load: 0.0,
            prev: None,
            bubbles: Vec::new(),
            seed,
        };
        app.sample();
        app
    }

    /// Relève la mémoire, le swap et l'activité, puis fait monter les bulles.
    pub fn sample(&mut self) {
        if let Some(t) = self.sys.read("proc/meminfo") {
            if let Some(mem) = sources::parse_meminfo(&t) {
                self.level = mem.used_fraction();
                self.swap = mem.swap_fraction().unwrap_or(0.0);
            }
        }
        if let Some(t) = self.sys.read("proc/stat") {
            let (Some(all), _) = sources::parse_stat(&t) else {
                return;
            };
            if let Some(prev) = self.prev {
                self.load = sources::cpu_usage(prev, all);
                let spawn = (self.load * 3.0).round() as usize;
                for _ in 0..spawn {
                    if self.bubbles.len() < BUBBLES_MAX {
                        let x = INNER.x + 2.0 + (self.lcg() % 460) as f32 / 10.0;
                        let v = 0.5 + (self.lcg() % 10) as f32 / 10.0;
                        self.bubbles.push([x, INNER.y + INNER.h - 1.0, v]);
                    }
                }
            }
            self.prev = Some(all);
        }
    }

    fn lcg(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.seed >> 33
    }

    /// Avance les bulles ; celles qui atteignent la surface éclatent.
    pub fn rise(&mut self) {
        let surface = INNER.y + INNER.h * (1.0 - self.level.clamp(0.0, 1.0));
        self.bubbles.retain_mut(|b| {
            b[1] -= b[2];
            b[1] > surface + 1.0
        });
    }

    /// Dessin d'un état donné (tests, galerie).
    pub fn draw_at(
        &mut self,
        canvas: &mut Pixmap,
        scale: f64,
        level: f32,
        swap: f32,
        bubbles: &[[f32; 3]],
    ) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let level = level.clamp(0.0, 1.0);
        let bottom = INNER.y + INNER.h;
        // Eau jusqu'au niveau mémoire, couche de swap plus sombre au fond.
        let surface = bottom - INNER.h * level;
        g.rect(INNER.x, surface, INNER.w, INNER.h * level, WATER);
        let swap_h = INNER.h * swap.clamp(0.0, 1.0).min(level);
        g.rect(INNER.x, bottom - swap_h, INNER.w, swap_h, DEEP);
        // Bulles, puis canard flottant en surface.
        for b in bubbles {
            g.disc(b[0], b[1], 1.2, FOAM);
        }
        let duck_y = (surface - 2.0).max(INNER.y + 3.0);
        g.disc(30.0, duck_y, 3.0, DUCK);
        g.disc(34.0, duck_y - 2.5, 1.8, DUCK);
        g.polygon(
            &[
                (35.5, duck_y - 2.5),
                (38.0, duck_y - 2.0),
                (35.5, duck_y - 1.5),
            ],
            BEAK,
        );
    }
}

impl DockApp for Bubble {
    fn app_id(&self) -> String {
        "waystep-bubble".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(100))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        self.rise();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let (level, swap) = (self.level, self.swap);
        let bubbles = self.bubbles.clone();
        self.draw_at(canvas, scale, level, swap, &bubbles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, render, rgb, SCALES};

    const MEMINFO: &str =
        "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\nSwapTotal: 8000000 kB\nSwapFree: 7040000 kB\n";
    const STAT: &str = "cpu  100 0 0 900 0 0 0 0 0 0\ncpu0 100 0 0 900 0 0 0 0 0 0\n";

    #[test]
    fn levels_follow_memory_and_swap() {
        let sys = fixture("bubble", &[("proc/meminfo", MEMINFO), ("proc/stat", STAT)]);
        let app = Bubble::new(sys);
        assert!((app.level - 0.631_25).abs() < 0.01);
        assert!((app.swap - 0.12).abs() < 0.01);
    }

    #[test]
    fn bubbles_rise_and_stay_inside() {
        let sys = fixture("bubble", &[("proc/meminfo", MEMINFO), ("proc/stat", STAT)]);
        let mut app = Bubble::new(sys);
        app.bubbles = vec![[32.0, 50.0, 1.0]];
        for _ in 0..40 {
            app.rise();
        }
        assert!(app.bubbles.is_empty(), "les bulles éclatent en surface");
        app.bubbles = vec![[INNER.x, 40.0, 0.5], [INNER.x + INNER.w, 40.0, 0.5]];
        app.rise();
        for b in &app.bubbles {
            assert!((INNER.x..=INNER.x + INNER.w).contains(&b[0]));
        }
    }

    #[test]
    fn the_water_fills_the_bottom() {
        let sys = fixture("bubble", &[("proc/meminfo", MEMINFO), ("proc/stat", STAT)]);
        let mut app = Bubble::new(sys);
        let (level, swap) = (app.level, app.swap);
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, level, swap, &[]);
            let (x, y) = ((32.0 * scale) as u32, (45.0 * scale) as u32);
            assert_eq!(
                rgb(&p, x, y),
                (52, 110, 200),
                "eau au-dessus du swap, scale {scale}"
            );
            let (sx, sy) = ((32.0 * scale) as u32, (56.0 * scale) as u32);
            assert_eq!(
                rgb(&p, sx, sy),
                (24, 48, 110),
                "couche de swap au fond, scale {scale}"
            );
            let (tx, ty) = ((32.0 * scale) as u32, (8.0 * scale) as u32);
            assert_ne!(
                rgb(&p, tx, ty),
                (52, 110, 200),
                "surface dégagée, scale {scale}"
            );
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let sys = fixture("bubble", &[("proc/meminfo", MEMINFO), ("proc/stat", STAT)]);
        let mut app = Bubble::new(sys);
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
