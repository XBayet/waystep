// SPDX-License-Identifier: GPL-3.0-or-later
//! Taquin 4×4, d'après wmpuzzle : quinze tuiles numérotées et un trou ; un
//! clic sur une tuile voisine du trou la fait glisser, et le compteur de
//! coups s'affiche en vert une fois le taquin résolu.

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Couleurs des tuiles.
const TILE: Rgba = Rgba::rgb(46, 54, 64);
const NUMBER: Rgba = Rgba::rgb(130, 220, 255);
const DONE: Rgba = Rgba::rgb(120, 230, 140);

/// Taquin résolu : tuiles 1 à 15 dans l'ordre, trou en bas à droite.
pub const SOLVED: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];

/// Cases voisines d'une case (haut, bas, gauche, droite, dans la grille).
pub fn neighbors(cell: usize) -> Vec<usize> {
    let (col, row) = (cell % 4, cell / 4);
    let mut out = Vec::with_capacity(4);
    if row > 0 {
        out.push(cell - 4);
    }
    if row < 3 {
        out.push(cell + 4);
    }
    if col > 0 {
        out.push(cell - 1);
    }
    if col < 3 {
        out.push(cell + 1);
    }
    out
}

/// Taquin 4×4.
pub struct Puzzle {
    text: TextRenderer,
    grid: [u8; 16],
    moves: u32,
}

/// Mélange la grille par `n` coups légaux tirés des bits hauts du générateur
/// (les bits bas d'un LCG modulo 2⁶⁴ ne cyclent que sur 2ᵏ valeurs : les
/// prendre modulo 4 répète la direction tous les 4 coups et annule tout).
/// Le coup précédent n'est jamais défait, pour un vrai mélange.
fn shuffle(mut grid: [u8; 16], mut seed: u64, n: usize) -> [u8; 16] {
    let mut prev_hole = None;
    for _ in 0..n {
        let hole = grid.iter().position(|&t| t == 0).unwrap();
        let mut targets = neighbors(hole);
        targets.retain(|&c| Some(c) != prev_hole);
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let i = ((seed >> 33) % targets.len() as u64) as usize;
        grid.swap(hole, targets[i]);
        prev_hole = Some(hole);
    }
    grid
}

impl Puzzle {
    /// Taquin mélangé par deux cents coups au hasard (toujours soluble).
    pub fn new() -> Self {
        let mut p = Puzzle {
            text: TextRenderer::new(),
            grid: SOLVED,
            moves: 0,
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9_7f4a_7c15, |d| {
                d.as_nanos() as u64 | 0x9e37_79b9_7f4a_7c15
            });
        p.grid = shuffle(p.grid, seed, 200);
        p.moves = 0;
        p
    }

    /// Taquin à partir d'une grille (permutation des tuiles exigée).
    pub fn from_grid(grid: [u8; 16]) -> Option<Self> {
        let mut seen = [false; 16];
        for &t in &grid {
            if t > 15 || seen[t as usize] {
                return None;
            }
            seen[t as usize] = true;
        }
        Some(Puzzle {
            text: TextRenderer::new(),
            grid,
            moves: 0,
        })
    }

    pub fn solved(&self) -> bool {
        self.grid == SOLVED
    }

    pub fn moves(&self) -> u32 {
        self.moves
    }

    /// Fait glisser la tuile de la case donnée si elle touche le trou.
    pub fn slide(&mut self, cell: usize) -> bool {
        let Some(hole) = self.grid.iter().position(|&t| t == 0) else {
            return false;
        };
        if cell == hole || !neighbors(hole).contains(&cell) {
            return false;
        }
        self.grid.swap(hole, cell);
        self.moves += 1;
        true
    }

    /// Case d'après des coordonnées logiques (0 à 64 pt).
    pub fn cell_at(x: f64, y: f64) -> Option<usize> {
        if !(INNER.x..INNER.x + INNER.w).contains(&(x as f32))
            || !(INNER.y..INNER.y + INNER.h).contains(&(y as f32))
        {
            return None;
        }
        let col = (((x - INNER.x as f64) / (INNER.w / 4.0) as f64) as usize).min(3);
        let row = (((y - INNER.y as f64) / (INNER.h / 4.0) as f64) as usize).min(3);
        Some(row * 4 + col)
    }

    /// Dessin d'une grille donnée (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, grid: [u8; 16]) {
        let done = grid == SOLVED;
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let (cw, ch) = (INNER.w / 4.0, INNER.h / 4.0);
        for (cell, &tile) in grid.iter().enumerate() {
            if tile == 0 {
                continue;
            }
            let (col, row) = ((cell % 4) as f32, (cell / 4) as f32);
            let (x, y) = (INNER.x + col * cw, INNER.y + row * ch);
            g.rect(x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, TILE);
            g.text(
                &tile.to_string(),
                7.0,
                true,
                if done { DONE } else { NUMBER },
                x,
                cw,
                y + ch / 2.0,
                Align::Center,
            );
        }
    }
}

impl Default for Puzzle {
    fn default() -> Self {
        Self::new()
    }
}

impl DockApp for Puzzle {
    fn app_id(&self) -> String {
        "waystep-puzzle".into()
    }

    fn on_click(&mut self, x: f64, y: f64, _button: u32) -> bool {
        match Self::cell_at(x, y) {
            Some(cell) => self.slide(cell),
            None => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let grid = self.grid;
        self.draw_at(canvas, scale, grid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    #[test]
    fn neighbors_stay_inside_the_grid() {
        assert_eq!(neighbors(0), vec![4, 1]);
        assert_eq!(neighbors(5), vec![1, 9, 4, 6]);
        assert_eq!(neighbors(15), vec![11, 14]);
    }

    #[test]
    fn only_tiles_next_to_the_hole_slide() {
        let mut p = Puzzle::from_grid(SOLVED).unwrap();
        assert!(p.solved());
        // Le trou est en case 15 : la tuile 11 (case 14) glisse, pas la 8.
        assert!(p.slide(14));
        assert_eq!(p.moves(), 1);
        assert!(!p.solved());
        assert!(!p.slide(1));
        assert_eq!(p.moves(), 1);
        // Le trou est revenu en 14 : la tuile 12 (case 15) glisse.
        assert!(p.slide(15));
        assert!(p.solved());
    }

    #[test]
    fn grids_are_validated() {
        assert!(Puzzle::from_grid(SOLVED).is_some());
        let mut bad = SOLVED;
        bad[1] = 1;
        assert!(Puzzle::from_grid(bad).is_none());
        let mut big = SOLVED;
        big[0] = 16;
        assert!(Puzzle::from_grid(big).is_none());
    }

    #[test]
    fn clicks_map_to_cells() {
        assert_eq!(Puzzle::cell_at(8.0, 8.0), Some(0));
        assert_eq!(Puzzle::cell_at(56.0, 56.0), Some(15));
        assert_eq!(Puzzle::cell_at(31.0, 32.0), Some(2 * 4 + 1));
        assert_eq!(Puzzle::cell_at(2.0, 8.0), None);
        assert_eq!(Puzzle::cell_at(8.0, 63.0), None);
    }

    #[test]
    fn shuffle_really_mixes_the_tiles() {
        // Régression : prendre les bits bas de l'LCG modulo 4 répétait la
        // direction tous les 4 coups, et 200 coups ne déplacaient que 2 tuiles.
        // Sur des milliers de tirages, chaque grille doit être bien mélangée.
        for k in 0..2_000u64 {
            let seed = k.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let grid = shuffle(SOLVED, seed, 200);
            let displaced = grid
                .iter()
                .enumerate()
                .filter(|(i, &t)| *i as u8 != t)
                .count();
            assert!(
                displaced >= 8,
                "grille {k} : seulement {displaced} tuiles déplacées"
            );
        }
    }

    #[test]
    fn two_seeds_give_different_boards() {
        assert_ne!(shuffle(SOLVED, 1, 200), shuffle(SOLVED, 2, 200));
        assert_eq!(shuffle(SOLVED, 0, 0), SOLVED, "zéro coup : grille résolue");
    }

    #[test]
    fn new_shuffles_into_a_solvable_board() {
        let p = Puzzle::new();
        assert!(!p.solved());
        assert_eq!(p.moves(), 0);
        let mut seen = [false; 16];
        for &t in &p.grid {
            assert!(t <= 15 && !seen[t as usize]);
            seen[t as usize] = true;
        }
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Puzzle::from_grid(SOLVED).unwrap();
            let mut pixmap = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            p.draw_at(&mut pixmap, scale, SOLVED);
        }
    }

    #[test]
    fn the_solved_board_shows_green_numbers() {
        let mut p = Puzzle::from_grid(SOLVED).unwrap();
        let mut pixmap = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        p.draw_at(&mut pixmap, 1.0, SOLVED);
        // Fond de la première tuile, chiffre centré : la tuile reste sombre.
        assert_eq!(rgb(&pixmap, 9, 9), rgb_of(TILE));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
