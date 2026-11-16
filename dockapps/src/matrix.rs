// SPDX-License-Identifier: GPL-3.0-or-later
//! Digital rain, after wmMatrix: columns of glyphs fall each at its own
//! speed, a bright head followed by a fading trail; a click restarts the
//! columns.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-matrix.rs` calls [`crate::launch`] with a
//! [`Matrix`]. The `waystep_dockapp` SDK calls [`DockApp::tick`] every
//! 120 ms, which moves the heads down, then redraws.
//!
//! The glyphs are not text: each one is a tiny 3 × 2 dot pattern drawn
//! with rectangles, its bits derived from the cell position by a hash. No
//! font is needed and the result stays sharp at every scale.
//!
//! ## Rust notions met here
//!
//! - A free function taking `&mut u64` (`lcg`): the caller lends its seed
//!   for modification; `*seed` dereferences the borrow to read or write it.
//! - `for c in &mut self.columns`: iterating with mutable access to each
//!   element.
//! - Associated function without `self` (`Self::glyph`), called on the
//!   type rather than on an instance.
//! - Range patterns in `match` (`1..=2 =>`).
//! - Bit operations (`>>`, `&`, `|`) to read a pattern.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Grid: columns × rows of 5 pt cells.
const COLS: usize = 10;
/// Number of rows.
const ROWS: usize = 10;
/// Side of a cell, in pt.
const CELL_PT: f32 = 5.0;

/// Length of the trail, in cells (head included).
const TRAIL: usize = 6;

/// Head of a column: almost white green.
const HEAD: Rgba = Rgba::rgb(190, 255, 190);
/// First links of the trail.
const MID: Rgba = Rgba::rgb(0, 150, 60);
/// End of the trail, dim.
const TAIL: Rgba = Rgba::rgb(0, 80, 30);

/// Colour of a link of the trail (0 = head).
pub fn trail_color(k: usize) -> Rgba {
    match k {
        0 => HEAD,
        1..=2 => MID,
        _ => TAIL,
    }
}

/// A column of rain: head position and speed, in cells per tick.
pub struct Column {
    /// Row of the head (fractional; negative = still above the grid).
    pub head: f32,
    /// Cells per tick, between 0.3 and about 0.84.
    pub speed: f32,
}

/// Next pseudo-random number from a linear congruential generator
/// (Knuth's MMIX constants), updating `seed` in place; the high bits are
/// returned.
fn lcg(seed: &mut u64) -> u64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *seed >> 33
}

/// Animated digital rain.
pub struct Matrix {
    /// Text rasterizer required by `Painter` (no text is drawn).
    text: TextRenderer,
    /// One entry per column, left to right.
    columns: Vec<Column>,
    /// State of the pseudo-random generator.
    seed: u64,
}

impl Matrix {
    /// Rain with random heads and speeds, seeded from the clock's
    /// nanoseconds. Heads start between 6 rows above the grid and the
    /// bottom, so the first frame is already partly filled.
    pub fn new() -> Self {
        let mut seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9, |d| u64::from(d.subsec_nanos()) | 1)
            | 1;
        let columns = (0..COLS)
            .map(|_| Column {
                head: (lcg(&mut seed) % (ROWS as u64 + 12)) as f32 - 6.0,
                speed: 0.3 + (lcg(&mut seed) % 10) as f32 / 10.0 * 0.6,
            })
            .collect();
        Matrix {
            text: TextRenderer::new(),
            columns,
            seed,
        }
    }

    /// Draws new random heads and speeds for every column (left click).
    fn reseed(&mut self) {
        for c in &mut self.columns {
            c.head = (lcg(&mut self.seed) % (ROWS as u64 + 12)) as f32 - 6.0;
            c.speed = 0.3 + (lcg(&mut self.seed) % 10) as f32 / 10.0 * 0.6;
        }
    }

    /// Moves the heads down; once the whole trail has left the grid, the
    /// column restarts above the top with a new speed.
    pub fn fall(&mut self) {
        for c in &mut self.columns {
            c.head += c.speed;
            if c.head > ROWS as f32 + TRAIL as f32 {
                c.head = -((lcg(&mut self.seed) % 8) as f32);
                c.speed = 0.3 + (lcg(&mut self.seed) % 10) as f32 / 10.0 * 0.6;
            }
        }
    }

    /// Small deterministic 3 × 2 dot glyph (rain without a font): bit `i`
    /// of `bits` lights dot `i`, read left to right then top to bottom.
    fn glyph(g: &mut Painter, x: f32, y: f32, bits: u64, c: Rgba) {
        for i in 0..6u64 {
            if bits >> i & 1 == 1 {
                g.rect(
                    x + (i % 3) as f32 * 1.5,
                    y + (i / 3) as f32 * 2.0,
                    1.0,
                    1.2,
                    c,
                );
            }
        }
    }

    /// Draws a given state (tests, gallery): for each column, the head and
    /// the `TRAIL - 1` cells above it, skipping those outside the grid.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, heads: &[f32]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Grid centred in the inner area.
        let x0 = INNER.x + (INNER.w - COLS as f32 * CELL_PT) / 2.0;
        let y0 = INNER.y + (INNER.h - ROWS as f32 * CELL_PT) / 2.0;
        for (col, &head) in heads.iter().enumerate().take(COLS) {
            for k in 0..TRAIL {
                let row = head as i32 - k as i32;
                if !(0..ROWS as i32).contains(&row) {
                    continue;
                }
                let (x, y) = (
                    x0 + col as f32 * CELL_PT + 1.0,
                    y0 + row as f32 * CELL_PT + 1.5,
                );
                // Hash of the cell position: the same cell always shows the
                // same glyph; `| 0b1001` guarantees at least two lit dots.
                let bits = (((col as u64 + 7) * 31 + (row as u64 + 3)) * 2_525_212_933) | 0b1001;
                Self::glyph(&mut g, x, y, bits, trail_color(k));
            }
        }
    }
}

/// Standard "initial value" trait, mirrors `new()`.
impl Default for Matrix {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, 120 ms period, animation, clicks, drawing.
impl DockApp for Matrix {
    fn app_id(&self) -> String {
        "waystep-matrix".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(120))
    }

    fn tick(&mut self) -> bool {
        self.fall();
        true
    }

    /// Left click (Linux `BTN_LEFT` = 0x110) restarts the columns.
    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        if button == 0x110 {
            self.reseed();
            true
        } else {
            false
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let heads: Vec<f32> = self.columns.iter().map(|c| c.head).collect();
        self.draw_at(canvas, scale, &heads);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{render, rgb, SCALES};

    #[test]
    fn heads_fall_and_restart_above() {
        let mut m = Matrix::new();
        m.seed = 42;
        m.reseed();
        for _ in 0..60 {
            m.fall();
        }
        for c in &m.columns {
            assert!(
                (-8.0..(ROWS + TRAIL) as f32).contains(&c.head),
                "tête hors bornes : {}",
                c.head
            );
        }
    }

    /// Maximum green channel over a pixel area.
    fn max_green(p: &Pixmap, x0: u32, y0: u32, x1: u32, y1: u32) -> u8 {
        let mut m = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                m = m.max(rgb(p, x, y).1);
            }
        }
        m
    }

    #[test]
    fn the_head_is_brighter_than_the_trail() {
        let heads = vec![5.0; COLS];
        let mut m = Matrix::new();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            m.draw_at(&mut p, scale, &heads);
            let s = scale as f32;
            // Cell (column 5, row 5) = head; row 2 = trail link three rows
            // higher.
            let head = max_green(
                &p,
                (33.0 * s) as u32,
                (32.0 * s) as u32,
                (38.0 * s) as u32,
                (37.0 * s) as u32,
            );
            let trail = max_green(
                &p,
                (33.0 * s) as u32,
                (17.0 * s) as u32,
                (38.0 * s) as u32,
                (22.0 * s) as u32,
            );
            assert!(
                head > trail,
                "scale {scale} : tête {head} pas plus claire que traînée {trail}"
            );
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let mut m = Matrix::new();
        for scale in SCALES {
            let p = render(&mut m, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
