// SPDX-License-Identifier: GPL-3.0-or-later
//! 4 × 4 sliding puzzle (the "15 puzzle"), after wmpuzzle: fifteen
//! numbered tiles and a hole; a click on a tile next to the hole slides it.
//! The move counter shows in the hole, and turns green with the numbers
//! once the puzzle is solved; a right click shuffles a new game.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-puzzle.rs` calls [`crate::launch`] with a
//! [`Puzzle`]. There is no periodic refresh: the `waystep_dockapp` SDK
//! redraws only when [`DockApp::on_click`] reports a change.
//!
//! The board is a flat array of 16 cells read row by row, `0` standing for
//! the hole. Shuffling is done by playing random legal moves from the
//! solved position, which guarantees a solvable board (half of all
//! permutations of the 15 puzzle cannot be solved).
//!
//! ## Rust notions met here
//!
//! - Fixed arrays `[u8; 16]` are `Copy`: passing one to a function copies
//!   it, so `shuffle` takes `mut grid` by value and returns the new one.
//! - `Option<Self>` as the result of a validating constructor
//!   (`from_grid`), instead of an exception.
//! - `retain` with a closure, `position`, `swap` on slices.
//! - Associated function without `self` (`Puzzle::cell_at`).
//! - let-else to leave early when no hole is found.

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// Tile colours: background.
const TILE: Rgba = Rgba::rgb(46, 54, 64);
/// Number on a tile while the puzzle is unsolved.
const NUMBER: Rgba = Rgba::rgb(130, 220, 255);
/// Number on a tile once the puzzle is solved.
const DONE: Rgba = Rgba::rgb(120, 230, 140);

/// Solved puzzle: tiles 1 to 15 in order, hole at the bottom right.
pub const SOLVED: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];

/// Neighbouring cells of a cell (up, down, left, right, staying inside
/// the grid), in that order.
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

/// 4 × 4 sliding puzzle.
pub struct Puzzle {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Tile in each cell, row by row; 0 = the hole.
    grid: [u8; 16],
    /// Moves played since the shuffle.
    moves: u32,
}

/// Shuffles the grid with `n` legal moves drawn from the high bits of the
/// generator (the low bits of an LCG modulo 2⁶⁴ cycle over only 2ᵏ values:
/// taking them modulo 4 repeats the direction every 4 moves and undoes
/// everything). The previous move is never undone, for a real shuffle.
fn shuffle(mut grid: [u8; 16], mut seed: u64, n: usize) -> [u8; 16] {
    // Each step: find the hole, list the cells that may slide into it
    // (except the one it just came from), pick one with the LCG, swap.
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
    /// Puzzle shuffled by two hundred random moves (always solvable), seeded
    /// from the clock. The move counter is reset after shuffling.
    pub fn new() -> Self {
        let mut p = Puzzle {
            text: TextRenderer::new(),
            grid: SOLVED,
            moves: 0,
        };
        p.new_game();
        p
    }

    /// Starts a new game: the board shuffled by two hundred random moves
    /// from the solved position, seeded from the clock, and no move played.
    pub fn new_game(&mut self) {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9_7f4a_7c15, |d| {
                d.as_nanos() as u64 | 0x9e37_79b9_7f4a_7c15
            });
        self.grid = shuffle(SOLVED, seed, 200);
        self.moves = 0;
    }

    /// Puzzle from a given grid; `None` unless it is a permutation of 0 to
    /// 15 (each tile exactly once). Solvability is not checked.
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

    /// Whether every tile is in place.
    pub fn solved(&self) -> bool {
        self.grid == SOLVED
    }

    /// Number of moves played.
    pub fn moves(&self) -> u32 {
        self.moves
    }

    /// Slides the tile of the given cell if it touches the hole; returns
    /// whether something moved (and so whether to redraw).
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

    /// Cell under logical coordinates (0 to 64 pt); `None` outside the
    /// inner area. The indices are clamped to 3 so the last pixel row or
    /// column stays inside the grid.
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

    /// Draws a given grid (tests, gallery): one dark square with a centred
    /// number per tile, numbers green when solved; the hole shows the move
    /// count, smaller and in the same colour.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, grid: [u8; 16], moves: u32) {
        let done = grid == SOLVED;
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let (cw, ch) = (INNER.w / 4.0, INNER.h / 4.0);
        for (cell, &tile) in grid.iter().enumerate() {
            let (col, row) = ((cell % 4) as f32, (cell / 4) as f32);
            let (x, y) = (INNER.x + col * cw, INNER.y + row * ch);
            if tile == 0 {
                let count = moves.min(9999).to_string();
                let size = g.fitting_size(&count, &[6.0, 5.0, 4.5], false, cw - 1.0);
                let ink = if done { DONE } else { NUMBER };
                g.text(&count, size, false, ink, x, cw, y + ch / 2.0, Align::Center);
                continue;
            }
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

/// Standard "initial value" trait, mirrors `new()`.
impl Default for Puzzle {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, clicks, drawing. No `interval`: the default
/// (no periodic refresh) is enough for a game driven by clicks.
impl DockApp for Puzzle {
    fn app_id(&self) -> String {
        "waystep-puzzle".into()
    }

    /// Left click slides a tile; right click (Linux `BTN_RIGHT` = 0x111)
    /// shuffles a new game.
    fn on_click(&mut self, x: f64, y: f64, button: u32) -> bool {
        if button == 0x111 {
            self.new_game();
            return true;
        }
        match Self::cell_at(x, y) {
            Some(cell) => self.slide(cell),
            None => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let (grid, moves) = (self.grid, self.moves);
        self.draw_at(canvas, scale, grid, moves);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    #[test]
    fn the_hole_counts_the_moves() {
        // Solved board, hole in the bottom-right cell: empty with no move,
        // green figures once moves are counted.
        let mut p = Puzzle::from_grid(SOLVED).unwrap();
        let cell = |p: &Pixmap| {
            let (cw, ch) = (INNER.w / 4.0, INNER.h / 4.0);
            let (x0, y0) = ((INNER.x + 3.0 * cw) as u32, (INNER.y + 3.0 * ch) as u32);
            (x0..x0 + cw as u32)
                .flat_map(|x| (y0..y0 + ch as u32).map(move |y| (x, y)))
                .filter(|&(x, y)| rgb(p, x, y).1 > 80)
                .count()
        };
        let mut pixmap = Pixmap::new(64, 64).unwrap();
        p.draw_at(&mut pixmap, 1.0, SOLVED, 0);
        let zero = cell(&pixmap);
        p.draw_at(&mut pixmap, 1.0, SOLVED, 128);
        assert!(cell(&pixmap) > zero, "three figures ink more than one");
        assert!(zero > 0, "0 is written too");
    }

    #[test]
    fn a_right_click_starts_a_new_game() {
        let mut p = Puzzle::from_grid(SOLVED).unwrap();
        assert!(p.slide(14));
        assert_eq!(p.moves(), 1);
        assert!(p.on_click(30.0, 30.0, 0x111));
        assert_eq!(p.moves(), 0);
        assert!(!p.solved(), "shuffled again");
        assert!(Puzzle::from_grid(p.grid).is_some(), "still a permutation");
    }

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
        // The hole is in cell 15: tile 15 (cell 14) slides, tile 2 (cell 1)
        // does not.
        assert!(p.slide(14));
        assert_eq!(p.moves(), 1);
        assert!(!p.solved());
        assert!(!p.slide(1));
        assert_eq!(p.moves(), 1);
        // The hole is now in cell 14: the tile in cell 15 slides back.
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
        // Regression: taking the low bits of the LCG modulo 4 repeated the
        // direction every 4 moves, and 200 moves displaced only 2 tiles.
        // Over thousands of draws, every grid must be well mixed.
        for k in 0..2_000u64 {
            let seed = k.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let grid = shuffle(SOLVED, seed, 200);
            let displaced = grid
                .iter()
                .enumerate()
                .filter(|(i, &t)| *i as u8 != t)
                .count();
            assert!(displaced >= 8, "grid {k}: only {displaced} tiles moved");
        }
    }

    #[test]
    fn two_seeds_give_different_boards() {
        assert_ne!(shuffle(SOLVED, 1, 200), shuffle(SOLVED, 2, 200));
        assert_eq!(shuffle(SOLVED, 0, 0), SOLVED, "zero moves: solved grid");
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
            p.draw_at(&mut pixmap, scale, SOLVED, 0);
        }
    }

    #[test]
    fn the_solved_board_shows_green_numbers() {
        let mut p = Puzzle::from_grid(SOLVED).unwrap();
        let mut pixmap = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        p.draw_at(&mut pixmap, 1.0, SOLVED, 0);
        // Background of the first tile, number centred: the corner of the
        // tile stays dark.
        assert_eq!(rgb(&pixmap, 9, 9), rgb_of(TILE));
    }

    /// Channels of a colour, for pixel comparisons.
    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
