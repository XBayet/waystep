// SPDX-License-Identifier: GPL-3.0-or-later
//! Fire, after wmfire: a heat grid whose bottom row catches fire and whose
//! heat rises while cooling, animated continuously. No text, no external
//! data.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-fire.rs` calls [`crate::launch`] with a
//! [`Fire`]. The `waystep_dockapp` SDK calls [`DockApp::tick`] every 100 ms
//! (ten frames per second); `tick` advances the simulation by one step and
//! the SDK then calls [`DockApp::draw`].
//!
//! This is the classic "demoscene fire" algorithm: random embers at the
//! bottom, and each cell takes the average of the three cells below it,
//! slightly cooled. Randomness comes from a tiny linear congruential
//! generator (LCG) rather than a crate, since quality does not matter here.
//!
//! ## Rust notions met here
//!
//! - `Vec<f32>` used as a flat 2-D grid (index `y * CELLS + x`).
//! - `vec![0.0; n]`: macro building a vector of `n` copies of a value.
//! - `wrapping_mul` / `wrapping_add`: arithmetic that wraps around on
//!   overflow instead of panicking (Rust checks overflow in debug builds).
//! - `saturating_sub`: subtraction that stops at 0 instead of underflowing
//!   an unsigned `usize`.
//! - `clone()` to work on a copy while reading the original, which keeps
//!   the borrow checker happy (a value cannot be read and mutated at once).

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Heat grid: square 2 pt cells over the inner area (25 × 25 cells).
const CELLS: usize = 25;
/// Side of a cell, in pt.
const CELL_PT: f32 = 2.0;

/// Colour of a heat level (0 to 1): black → red → orange → yellow → white.
/// The range is split into four linear segments, selected by the integer
/// part of `heat × 4`.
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

/// Animated fire.
pub struct Fire {
    /// Text rasterizer required by `Painter` (unused for drawing here).
    text: TextRenderer,
    /// Heat of each cell, 0 to 1, row by row from the top.
    heat: Vec<f32>,
    /// State of the pseudo-random generator.
    seed: u64,
}

impl Fire {
    /// Cold fire, with a seed taken from the clock's nanoseconds so two
    /// instances do not flicker identically. `| 1` keeps the seed odd (and
    /// never zero); `map_or` supplies a constant if the clock is before 1970.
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

    /// Next pseudo-random number (the multiplier and increment are Knuth's
    /// MMIX constants). The high bits are returned, as they are the most
    /// random in an LCG.
    fn lcg(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.seed >> 33
    }

    /// Advances the animation: random embers in the bottom row, and the
    /// heat rises while mixing with its two neighbours and cooling. Always
    /// returns `true` (the picture changes every step).
    pub fn step(&mut self) -> bool {
        // The new grid is computed from the old one, never from cells
        // already updated in this step.
        let mut next = self.heat.clone();
        for y in 0..CELLS {
            for x in 0..CELLS {
                // Bottom row: one ember in three is white-hot, the rest
                // half-hot.
                if y == CELLS - 1 {
                    next[y * CELLS + x] = if self.lcg() % 3 == 0 { 1.0 } else { 0.5 };
                } else {
                    // Other rows: the cooled average of the three cells
                    // below, or a randomly drifting cell below if hotter,
                    // which makes the flames sway sideways.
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

    /// Draws a given heat grid (tests, gallery): one coloured square per
    /// cell, the grid centred in the inner area. `take` guards against a
    /// grid longer than expected.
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

/// Standard "initial value" trait, mirrors `new()`.
impl Default for Fire {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, 100 ms period, one simulation step per
/// tick, drawing.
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
        // A copy is needed: `draw_at` borrows `self` mutably, so it cannot
        // also receive a borrow of `self.heat`.
        let heat = self.heat.clone();
        self.draw_at(canvas, scale, &heat);
    }
}

// Unit tests, compiled only by `cargo test`. They build `Fire` with a fixed
// seed so the simulation is reproducible.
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
