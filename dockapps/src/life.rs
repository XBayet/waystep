// SPDX-License-Identifier: GPL-3.0-or-later
//! Conway's Game of Life, after wmlife: a toroidal grid of cells that are
//! born and die continuously; a left click starts a new random soup, a
//! right click pauses (two amber bars in the corner say so). When the soup
//! has settled (nothing left, or only still and blinking shapes), a new
//! one starts by itself a few seconds later ([`Life::tick`]).
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-life.rs` calls [`crate::launch`] with a
//! [`Life`]. The `waystep_dockapp` SDK calls [`DockApp::tick`] every
//! 250 ms (one generation) and forwards clicks to [`DockApp::on_click`].
//!
//! The rules live in the pure function [`step_grid`], tested on classic
//! patterns (the blinker oscillates, the block is stable). "Toroidal"
//! means the edges wrap: a cell on the right edge has neighbours on the
//! left edge, so patterns never hit a wall.
//!
//! ## Rust notions met here
//!
//! - A closure (`at`) capturing the `grid` slice to hide the wrap-around
//!   arithmetic.
//! - `bool as u8` converts `true`/`false` into 1/0 for counting.
//! - Iterating over an array literal of tuples (`for (dx, dy) in [...]`).
//! - Returning a borrow (`fn grid(&self) -> &[bool]`): the caller may read
//!   the grid but not keep it beyond the life of `self`.
//! - `match` on integer values with a `_` catch-all arm.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, TextRenderer,
};

/// Square grid of 2 pt cells, like the fire (25 × 25 cells).
const CELLS: usize = 25;
/// Side of a cell, in pt.
const CELL_PT: f32 = 2.0;

/// Initial density of the random soup, in percent.
const DENSITY: u64 = 30; // %

/// One step of the Game of Life on a toroidal grid: a live cell survives
/// with 2 or 3 live neighbours, a dead cell is born with exactly 3.
/// Returns a new grid; the input is only read.
pub fn step_grid(grid: &[bool]) -> Vec<bool> {
    // `at` reads a cell with wrap-around: `rem_euclid` maps -1 to
    // CELLS - 1 and CELLS to 0.
    let at = |x: i32, y: i32| {
        let (x, y) = (
            x.rem_euclid(CELLS as i32) as usize,
            y.rem_euclid(CELLS as i32) as usize,
        );
        grid[y * CELLS + x]
    };
    // For each cell, count the eight neighbours and apply the rules.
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

/// Animated Game of Life.
pub struct Life {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Cells, row by row from the top; `true` = alive.
    grid: Vec<bool>,
    /// Toggled by a right click; when set, generations stop.
    paused: bool,
    /// State of the pseudo-random generator.
    seed: u64,
    /// Fingerprints of the last [`PERIOD_MAX`] grids, newest last.
    recent: std::collections::VecDeque<u64>,
    /// Generations since the grid started repeating, 0 while it evolves.
    settled: u32,
}

/// Longest cycle recognised as "settled": still lifes (1), blinkers and
/// toads (2), pulsars (3), up to 6. Gliders, which travel round the torus
/// in 100 generations, keep the soup alive.
const PERIOD_MAX: usize = 6;
/// Generations a settled soup stays on screen before a new one: 3 s.
const SETTLED_GENERATIONS: u32 = 12;

/// Fingerprint of a grid, to spot a repeating one cheaply.
fn fingerprint(grid: &[bool]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    grid.hash(&mut h);
    h.finish()
}

impl Life {
    /// Game seeded from the clock's nanoseconds (kept odd and non-zero),
    /// starting with a random soup.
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
            recent: std::collections::VecDeque::new(),
            settled: 0,
        };
        app.reseed();
        app
    }

    /// Next pseudo-random number from a linear congruential generator
    /// (Knuth's MMIX constants); the high bits are returned, as they are the
    /// most random. Same generator as the fire.
    fn lcg(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.seed >> 33
    }

    /// Random soup with about 30 % live cells.
    pub fn reseed(&mut self) {
        for i in 0..self.grid.len() {
            self.grid[i] = self.lcg() % 100 < DENSITY;
        }
        self.recent.clear();
        self.settled = 0;
    }

    /// One generation; a soup that has settled for
    /// [`SETTLED_GENERATIONS`] generations is replaced by a new one.
    pub fn generation(&mut self) {
        self.grid = step_grid(&self.grid);
        let f = fingerprint(&self.grid);
        if self.recent.contains(&f) {
            self.settled += 1;
        } else {
            self.settled = 0;
        }
        self.recent.push_back(f);
        if self.recent.len() > PERIOD_MAX {
            self.recent.pop_front();
        }
        if self.settled >= SETTLED_GENERATIONS {
            self.reseed();
        }
    }

    /// Current grid (tests, gallery).
    pub fn grid(&self) -> &[bool] {
        &self.grid
    }

    /// Whether the animation is paused.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Draws a given grid (tests, gallery): a green square per live cell,
    /// the grid centred in the inner area.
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
        if self.paused {
            // Pause sign in the top-right corner, on a dark backing so it
            // stays readable over live cells.
            let (x, y) = (INNER.x + INNER.w - 11.0, INNER.y + 2.0);
            g.rect(x - 1.0, y - 1.0, 10.0, 11.0, color::SCREEN);
            g.rect(x + 1.0, y + 1.0, 2.5, 7.0, color::AMBER);
            g.rect(x + 4.5, y + 1.0, 2.5, 7.0, color::AMBER);
        }
    }
}

/// Standard "initial value" trait, mirrors `new()`.
impl Default for Life {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, 250 ms period, one generation per tick,
/// clicks, drawing.
impl DockApp for Life {
    fn app_id(&self) -> String {
        "waystep-life".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(250))
    }

    fn tick(&mut self) -> bool {
        if !self.paused {
            self.generation();
        }
        true
    }

    /// Linux button codes: 0x110 = `BTN_LEFT` (new soup), 0x111 =
    /// `BTN_RIGHT` (pause / resume).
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
        // A copy is needed: `draw_at` borrows `self` mutably.
        let grid = self.grid.clone();
        self.draw_at(canvas, scale, &grid);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{render, rgb, SCALES};

    /// Empty grid except a horizontal blinker in the centre (a period-2
    /// oscillator: three cells in a row).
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
        assert_ne!(g1, g0, "the blinker changes at each step");
        assert_eq!(g2, g0, "and gets its shape back at the second step");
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
    fn a_settled_soup_is_replaced_by_a_new_one() {
        let alive = |app: &Life| app.grid.iter().filter(|&&c| c).count();
        let mut app = Life::new();
        // A lone blinker only blinks in place: it stays on screen for the
        // settling delay (plus the two generations needed to see it
        // repeat), then a new soup replaces it.
        app.grid = blinker();
        app.recent.clear();
        app.settled = 0;
        let mut generations = 0;
        while alive(&app) == 3 {
            app.generation();
            generations += 1;
            assert!(generations <= SETTLED_GENERATIONS + 3, "never replaced");
        }
        assert!(
            generations >= SETTLED_GENERATIONS,
            "replaced too soon: {generations}"
        );
        // An empty grid is settled too.
        app.grid = vec![false; CELLS * CELLS];
        app.recent.clear();
        app.settled = 0;
        for _ in 0..SETTLED_GENERATIONS + 3 {
            app.generation();
        }
        assert!(app.grid.iter().any(|&c| c), "a dead grid starts again");
    }

    #[test]
    fn a_glider_keeps_the_soup_alive() {
        let mut app = Life::new();
        app.grid = vec![false; CELLS * CELLS];
        for (x, y) in [(1, 0), (2, 1), (0, 2), (1, 2), (2, 2)] {
            app.grid[y * CELLS + x] = true;
        }
        app.recent.clear();
        for _ in 0..90 {
            app.generation();
            assert_eq!(
                app.grid.iter().filter(|&&c| c).count(),
                5,
                "the glider travels on"
            );
        }
    }

    #[test]
    fn the_pause_is_shown() {
        let mut app = Life::new();
        let grid = vec![false; CELLS * CELLS];
        let (x, y) = ((INNER.x + INNER.w - 9.0) as u32, (INNER.y + 5.0) as u32);
        let mut p = Pixmap::new(64, 64).unwrap();
        app.draw_at(&mut p, 1.0, &grid);
        assert_ne!(
            rgb(&p, x, y),
            (color::AMBER.0, color::AMBER.1, color::AMBER.2)
        );
        assert!(app.on_click(0.0, 0.0, 0x111));
        app.draw_at(&mut p, 1.0, &grid);
        assert_eq!(
            rgb(&p, x, y),
            (color::AMBER.0, color::AMBER.1, color::AMBER.2)
        );
    }

    #[test]
    fn reseed_stays_near_the_requested_density() {
        let mut app = Life::new();
        app.seed = 42;
        app.reseed();
        let alive = app.grid.iter().filter(|&&c| c).count();
        let ratio = alive as f32 / (CELLS * CELLS) as f32;
        assert!((0.15..0.45).contains(&ratio), "density {ratio}");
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
                "live cell, scale {scale}"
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
