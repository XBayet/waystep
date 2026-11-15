// SPDX-License-Identifier: GPL-3.0-or-later
//! Feu, d'après wmfire : une grille de chaleur dont la base s'embrase et qui
//! monte en refroidissant, animée en continu. Sans texte ni donnée externe.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Grille de chaleur : cellules carrées de 2 pt sur la zone intérieure.
const CELLS: usize = 25;
const CELL_PT: f32 = 2.0;

/// Couleur d'une chaleur (0 à 1) : noir → rouge → orange → jaune → blanc.
pub fn flame(heat: f32) -> Rgba {
    let h = heat.clamp(0.0, 1.0) * 4.0;
    let (r, g, b) = match h as usize {
        0 => (h * 120.0, 0.0, 0.0),
        1 => (120.0 + (h - 1.0) * 135.0, (h - 1.0) * 60.0, 0.0),
        2 => (255.0, 60.0 + (h - 2.0) * 170.0, (h - 2.0) * 40.0),
        _ => (255.0, 230.0 + (h - 3.0) * 25.0, 40.0 + (h - 3.0) * 215.0),
    };
    Rgba::rgb(r.round() as u8, g.round() as u8, b.round() as u8)
}

/// Feu animé.
pub struct Fire {
    text: TextRenderer,
    heat: Vec<f32>,
    seed: u64,
}

impl Fire {
    pub fn new() -> Self {
        Fire {
            text: TextRenderer::new(),
            heat: vec![0.0; CELLS * CELLS],
            seed: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0x9e37_79b9, |d| u64::from(d.subsec_nanos()) | 1)
                | 1,
        }
    }

    fn lcg(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.seed >> 33
    }

    /// Avance l'animation : braises aléatoires dans la rangée du bas, la
    /// chaleur monte en se mélangeant aux deux voisines et en refroidissant.
    pub fn step(&mut self) -> bool {
        let mut next = self.heat.clone();
        for y in 0..CELLS {
            for x in 0..CELLS {
                if y == CELLS - 1 {
                    next[y * CELLS + x] = if self.lcg() % 3 == 0 { 1.0 } else { 0.5 };
                } else {
                    let xl = x.saturating_sub(1);
                    let xr = (x + 1).min(CELLS - 1);
                    let below = (y + 1) * CELLS;
                    let rise =
                        (self.heat[below + xl] + self.heat[below + x] + self.heat[below + xr])
                            / 3.0
                            * 0.97;
                    let drift = (x as i32 + (self.lcg() % 3) as i32 - 1).clamp(0, CELLS as i32 - 1)
                        as usize;
                    next[y * CELLS + x] = rise.max(self.heat[below + drift] * 0.9);
                }
            }
        }
        self.heat = next;
        true
    }

    /// Dessin d'une grille de chaleur donnée (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, heat: &[f32]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        let x0 = INNER.x + (INNER.w - CELLS as f32 * CELL_PT) / 2.0;
        let y0 = INNER.y + (INNER.h - CELLS as f32 * CELL_PT) / 2.0;
        for (i, &h) in heat.iter().enumerate().take(CELLS * CELLS) {
            let (col, row) = ((i % CELLS) as f32, (i / CELLS) as f32);
            g.rect(
                x0 + col * CELL_PT,
                y0 + row * CELL_PT,
                CELL_PT,
                CELL_PT,
                flame(h),
            );
        }
    }
}

impl Default for Fire {
    fn default() -> Self {
        Self::new()
    }
}

impl DockApp for Fire {
    fn app_id(&self) -> String {
        "waystep-fire".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(100))
    }

    fn tick(&mut self) -> bool {
        self.step()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let heat = self.heat.clone();
        self.draw_at(canvas, scale, &heat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    #[test]
    fn flame_goes_from_black_to_white() {
        assert_eq!(flame(0.0), Rgba::rgb(0, 0, 0));
        assert_eq!(flame(1.0), Rgba::rgb(255, 255, 255));
        let mut red = 0;
        for i in 0..=20 {
            let c = flame(i as f32 / 20.0);
            assert!(c.0 >= red, "rouge décroissant à {i}");
            red = c.0;
        }
    }

    #[test]
    fn heat_stays_bounded_and_rises() {
        let mut f = Fire {
            text: TextRenderer::new(),
            heat: vec![0.0; CELLS * CELLS],
            seed: 42,
        };
        for _ in 0..30 {
            f.step();
        }
        for &h in &f.heat {
            assert!((0.0..=1.0).contains(&h));
        }
        let bottom: f32 = (0..CELLS).map(|x| f.heat[(CELLS - 1) * CELLS + x]).sum();
        let top: f32 = (0..CELLS).map(|x| f.heat[x]).sum();
        assert!(
            bottom > top,
            "base {bottom} pas plus chaude que le haut {top}"
        );
    }

    #[test]
    fn the_base_of_the_flame_is_red_the_top_is_dark() {
        let mut f = Fire {
            text: TextRenderer::new(),
            heat: vec![0.0; CELLS * CELLS],
            seed: 42,
        };
        for _ in 0..30 {
            f.step();
        }
        let heat = f.heat.clone();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            f.draw_at(&mut p, scale, &heat);
            let s = scale as f32;
            let (bottom, top) = (rgb(&p, 32, 54), rgb(&p, 32, 8));
            assert!(bottom.0 > top.0, "scale {scale} : {bottom:?} vs {top:?}");
            let _ = s;
        }
    }
}
