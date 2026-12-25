// SPDX-License-Identifier: GPL-3.0-or-later
//! Analog clock surrounded by fish, after wmfishtime: two fish swim back
//! and forth behind a dial set on the water.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-fishtime.rs` calls [`crate::launch`] with a
//! [`FishTime`]; the `waystep_dockapp` SDK handles the Wayland side and
//! calls [`DockApp::draw`] ten times a second, so that the fish swim
//! smoothly (once a second, they moved by jumps of about ten points).
//!
//! The fish animation is not stored anywhere: [`fish_position`] derives
//! each fish's position from the current time in milliseconds, so the app
//! has no state to update and the result is the same however often the
//! tile is redrawn.
//!
//! ## Rust notions met here
//!
//! - `rem_euclid`: a remainder that is never negative, unlike `%` on
//!   negative numbers.
//! - `i64::from(lane)`: lossless integer conversion (as opposed to `as`,
//!   which may truncate).
//! - Tuples as return values (`(f32, bool)`) and destructuring with `let`.
//! - Closures, including one taking `&mut Painter` as a parameter: it
//!   cannot capture `g` itself, since `g` is also used mutably outside.

use std::time::Duration;

use chrono::{NaiveDateTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Water and fish (the shared palette has no blue).
const WATER: Rgba = Rgba::rgb(36, 72, 140);
/// Time between two frames: ten a second, as for `waystep-fire`.
const FRAME: Duration = Duration::from_millis(100);

/// Fish colour.
const FISH: Rgba = Rgba::rgb(255, 176, 48);

/// Horizontal bounds of the swim, in pt.
const LEFT: f32 = 8.0;
const RIGHT: f32 = 56.0;

/// Position and direction of a fish: a horizontal round trip between
/// `LEFT` and `RIGHT`, with a period of `9000 + lane * 4000` ms (so the two
/// fish never stay in step), turning around at mid-phase. Returns `(x,
/// going_right)`.
pub fn fish_position(millis: i64, lane: u32) -> (f32, bool) {
    let period = 9000 + i64::from(lane) * 4000;
    // Phase in 0..1 within the period; first half goes right, second half
    // comes back, each half mapped to a 0..1 progress `t`.
    let phase = millis.rem_euclid(period) as f32 / period as f32;
    let going_right = phase < 0.5;
    let t = if going_right {
        phase * 2.0
    } else {
        (phase - 0.5) * 2.0
    };
    let x = if going_right {
        LEFT + t * (RIGHT - LEFT)
    } else {
        RIGHT - t * (RIGHT - LEFT)
    };
    (x, going_right)
}

/// Fish clock. Stateless apart from the text rasterizer `Painter` needs.
pub struct FishTime {
    text: TextRenderer,
}

impl FishTime {
    /// New fish clock.
    pub fn new() -> Self {
        FishTime {
            text: TextRenderer::new(),
        }
    }

    /// Draws the tile at time `t` (logical points, scaled by `scale`):
    /// water, then fish, then the dial on top.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveDateTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.rect(INNER.x, INNER.y, INNER.w, INNER.h, WATER);

        // Fish: a disc for the head and a triangle for the tail, on two
        // lanes near the bottom. The tail is mirrored according to the
        // direction of travel.
        let millis = t.and_utc().timestamp_millis();
        for lane in 0..2u32 {
            let (x, going_right) = fish_position(millis, lane);
            let y = 50.0 + lane as f32 * 5.0;
            let head = if going_right { x + 3.0 } else { x - 3.0 };
            let tail = if going_right { x - 3.0 } else { x + 3.0 };
            g.disc(head, y, 3.0, FISH);
            g.polygon(
                &[
                    (tail, y),
                    (tail - (head - tail), y - 2.5),
                    (tail - (head - tail), y + 2.5),
                ],
                FISH,
            );
        }

        // Dial: a light disc with twelve ticks; `polar` turns a fraction
        // of a turn (0 = 12 o'clock, clockwise) into x/y.
        let (cx, cy, r) = (32.0_f32, 32.0_f32, 15.0_f32);
        g.disc(cx, cy, r, color::DIM);
        let polar = |turns: f32, radius: f32| {
            let a = turns * std::f32::consts::TAU;
            (cx + radius * a.sin(), cy - radius * a.cos())
        };
        for h in 0..12 {
            let quarter = h % 3 == 0;
            let (x0, y0) = polar(h as f32 / 12.0, if quarter { r - 3.0 } else { r - 1.5 });
            let (x1, y1) = polar(h as f32 / 12.0, r - 0.5);
            let c = if quarter { color::INK } else { color::TRACK };
            g.line(x0, y0, x1, y1, if quarter { 1.4 } else { 1.0 }, c);
        }
        // Hands, each including the fraction of the smaller unit so they
        // move smoothly.
        let seconds = t.second() as f32;
        let minutes = t.minute() as f32 + seconds / 60.0;
        let hours = (t.hour() % 12) as f32 + minutes / 60.0;
        let hand = |g: &mut Painter, turns: f32, length: f32, width: f32, c: Rgba| {
            let (x, y) = polar(turns, length);
            g.line(cx, cy, x, y, width, c);
        };
        hand(&mut g, hours / 12.0, 7.5, 2.2, color::INK);
        hand(&mut g, minutes / 60.0, 11.5, 1.6, color::INK);
        hand(&mut g, seconds / 60.0, 12.5, 0.8, color::RED);
    }
}

/// Standard "initial value" trait, mirrors `new()`.
impl Default for FishTime {
    fn default() -> Self {
        Self::new()
    }
}

/// The SDK contract: identity, refresh at ten frames a second and drawing.
impl DockApp for FishTime {
    fn app_id(&self) -> String {
        "waystep-fishtime".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(FRAME)
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let t = chrono::Local::now().naive_local();
        self.draw_at(canvas, scale, t);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    /// Channels of a colour, for pixel comparisons.
    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }

    #[test]
    fn fish_move_by_less_than_a_point_per_frame() {
        // At the fastest lane (9 s for a round trip of about 2 × 48
        // points), one frame moves a fish by about one point: smooth.
        assert_eq!(FishTime::new().interval(), Some(FRAME));
        let step = FRAME.as_millis() as i64;
        for t in (0..20_000).step_by(step as usize) {
            let (a, _) = fish_position(t, 0);
            let (b, _) = fish_position(t + step, 0);
            assert!(
                (a - b).abs() <= 1.5,
                "jump of {} pt at {t} ms",
                (a - b).abs()
            );
        }
    }

    #[test]
    fn fish_position_stays_in_bounds_and_turns_around() {
        for lane in 0..3u32 {
            let mut prev = fish_position(0, lane);
            for ms in (100..20_000).step_by(100) {
                let (x, right) = fish_position(ms, lane);
                assert!((LEFT..=RIGHT).contains(&x), "lane {lane} ms {ms}: {x}");
                let (px, pright) = prev;
                if pright == right {
                    if right {
                        assert!(x >= px, "moving back when going right, ms {ms}");
                    } else {
                        assert!(x <= px, "moving forward when coming back, ms {ms}");
                    }
                }
                prev = (x, right);
            }
        }
    }

    #[test]
    fn the_water_fills_the_tile() {
        let mut app = FishTime::new();
        let t = chrono::NaiveDate::from_ymd_opt(2025, 6, 15)
            .unwrap()
            .and_hms_opt(10, 30, 0)
            .unwrap();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, t);
            let (x, y) = ((8.0 * scale) as u32, (7.0 * scale) as u32);
            assert_eq!(rgb(&p, x, y), rgb_of(WATER), "scale {scale}");
        }
    }

    #[test]
    fn the_dial_is_centered_over_the_water() {
        let mut app = FishTime::new();
        let t = chrono::NaiveDate::from_ymd_opt(2025, 6, 15)
            .unwrap()
            .and_hms_opt(10, 30, 0)
            .unwrap();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, t);
            let (x, y) = ((40.0 * scale) as u32, (26.0 * scale) as u32);
            assert_eq!(rgb(&p, x, y), rgb_of(color::DIM), "scale {scale}");
        }
    }
}
