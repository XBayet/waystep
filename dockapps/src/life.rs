// SPDX-License-Identifier: GPL-3.0-or-later
//! Jeu de la vie de Conway, d'après wmlife : grille torique de cellules qui
//! naissent et meurent en continu ; un clic gauche relance une soupe
//! aléatoire, un clic droit met en pause.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, TextRenderer,
};

/// Grille carrée de cellules de 2 pt, comme le feu.
const CELLS: usize = 25;
const CELL_PT: f32 = 2.0;

/// Densité initiale de la soupe aléatoire.
const DENSITY: u64 = 30; // %

/// Un pas du jeu de la vie sur une grille torique.
pub fn step_grid(grid: &[bool]) -> Vec<bool> {
    let at = |x: i32, y: i32| {
        let (x, y) = (
            x.rem_euclid(CELLS as i32) as usize,
            y.rem_euclid(CELLS as i32) as usize,
        );
        grid[y * CELLS + x]
    };
    let mut next = vec![false; grid.len()];
    for y in 0..CELLS {
        for x in 0..CELLS {
            let mut n = 0u8;
            for (dx, dy) in [
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                n += at(x as i32 + dx, y as i32 + dy) as u8;
            }
            let alive = grid[y * CELLS + x];
            next[y * CELLS + x] = (alive && (2..=3).contains(&n)) || (!alive && n == 3);
        }
    }
    next
}

/// Jeu de la vie animé.
pub struct Life {
    text: TextRenderer,
    grid: Vec<bool>,
    paused: bool,
    seed: u64,
}

impl Life {
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9, |d| u64::from(d.subsec_nanos()) | 1)
            | 1;
        let mut app = Life {
            text: TextRenderer::new(),
            grid: vec![false; CELLS * CELLS],
            paused: false,
            seed,
        };
        app.reseed();
        app
    }

    fn lcg(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.seed >> 33
    }

    /// Soupe aléatoire d'environ 30 % de cellules vivantes.
    pub fn reseed(&mut self) {
        for i in 0..self.grid.len() {
            self.grid[i] = self.lcg() % 100 < DENSITY;
        }
    }

    /// Grille courante (tests, galerie).
    pub fn grid(&self) -> &[bool] {
        &self.grid
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Dessin d'une grille donnée (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, grid: &[bool]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let x0 = INNER.x + (INNER.w - CELLS as f32 * CELL_PT) / 2.0;
        let y0 = INNER.y + (INNER.h - CELLS as f32 * CELL_PT) / 2.0;
        for (i, &alive) in grid.iter().enumerate().take(CELLS * CELLS) {
            if !alive {
                continue;
            }
            let (col, row) = ((i % CELLS) as f32, (i / CELLS) as f32);
            g.rect(
                x0 + col * CELL_PT,
                y0 + row * CELL_PT,
                CELL_PT,
                CELL_PT,
                color::GREEN,
            );
        }
    }
}

impl Default for Life {
    fn default() -> Self {
        Self::new()
    }
}

impl DockApp for Life {
    fn app_id(&self) -> String {
        "waystep-life".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(250))
    }

    fn tick(&mut self) -> bool {
        if !self.paused {
            self.grid = step_grid(&self.grid);
        }
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        match button {
            0x110 => {
                self.reseed();
                true
            }
            0x111 => {
                self.paused = !self.paused;
                true
            }
            _ => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let grid = self.grid.clone();
        self.draw_at(canvas, scale, &grid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{render, rgb, SCALES};

    /// Grille vide sauf un clignotant horizontal au centre.
    fn blinker() -> Vec<bool> {
        let mut grid = vec![false; CELLS * CELLS];
        let (cx, cy) = (CELLS / 2, CELLS / 2);
        for dx in [-1, 0, 1] {
            grid[cy * CELLS + (cx as i32 + dx) as usize] = true;
        }
        grid
    }

    #[test]
    fn the_blinker_oscillates() {
        let g0 = blinker();
        let g1 = step_grid(&g0);
        let g2 = step_grid(&g1);
        assert_ne!(g1, g0, "le clignotant change à chaque pas");
        assert_eq!(g2, g0, "et retrouve sa forme au second pas");
    }

    #[test]
    fn the_block_is_stable() {
        let mut grid = vec![false; CELLS * CELLS];
        let (cx, cy) = (CELLS / 2, CELLS / 2);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            grid[(cy + dy) * CELLS + cx + dx] = true;
        }
        assert_eq!(step_grid(&grid), grid);
    }

    #[test]
    fn reseed_stays_near_the_requested_density() {
        let mut app = Life::new();
        app.seed = 42;
        app.reseed();
        let alive = app.grid.iter().filter(|&&c| c).count();
        let ratio = alive as f32 / (CELLS * CELLS) as f32;
        assert!((0.15..0.45).contains(&ratio), "densité {ratio}");
    }

    #[test]
    fn live_cells_are_green_at_every_scale() {
        let grid = blinker();
        let mut app = Life::new();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, &grid);
            let (x, y) = ((32.0 * scale) as u32, (32.0 * scale) as u32);
            assert_eq!(
                rgb(&p, x, y),
                (color::GREEN.0, color::GREEN.1, color::GREEN.2),
                "cellule vivante, scale {scale}"
            );
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let mut app = Life::new();
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
