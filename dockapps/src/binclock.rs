// SPDX-License-Identifier: GPL-3.0-or-later
//! Binary clock, after wmBinClock: you read the time by adding up the lit
//! bits. Two layouts, as in the original; a click switches from one to the
//! other.
//!
//! - **Vertical** (default): six columns, one per decimal digit of
//!   `HH MM SS`, least significant bit at the bottom (rows 8, 4, 2, 1).
//! - **Horizontal**: three rows (hours, minutes, seconds) in plain binary,
//!   most significant bit on the left.
//!
//! ## Place in the whole
//!
//! This module is a library: the binary `src/bin/waystep-binclock.rs` just
//! calls [`crate::launch`] with a [`BinClock`]. The `waystep_dockapp` SDK
//! handles the rest: connecting to the Wayland compositor (the display
//! server, here Waystep, that client programs ask for windows), creating the
//! tile's surface, and calling [`DockApp::draw`] periodically.
//!
//! The computation (which LEDs to light) is kept apart from the drawing:
//! `bcd_leds` and `binary_leds` are pure functions, testable without a
//! screen, and `BinClock::draw_at` takes the time as a parameter so the
//! tests can draw a fixed time.
//!
//! ## Rust notions met here
//!
//! - Fixed-size arrays `[[T; 6]; 4]`: allocated in one block, their size is
//!   part of the type and therefore checked at compile time.
//! - `Option<bool>`: `None` means "no LED here", which tells a missing bit
//!   apart from an unlit bit without any special value.
//! - Implementing a trait (`impl DockApp for BinClock`): the SDK only knows
//!   the `DockApp` contract, and each dock-app fulfils it.
//! - A `#[cfg(test)]` test module, compiled only by `cargo test`.

use std::time::Duration;

use chrono::{Local, NaiveTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Side of one LED, in pt.
const LED: f32 = 6.0;
/// Light glint in the corner of a lit LED.
const GLINT: Rgba = Rgba::rgb(215, 245, 255);

/// "BCD" encoding (binary-coded decimal): each decimal digit is written
/// separately in binary, which makes the time readable column by column.
///
/// Vertical layout: for each row (8, 4, 2, 1) and each column
/// (`H H M M S S`), `Some(lit)` or `None` when the bit does not exist (the
/// tens of hours never exceed 2, those of minutes and seconds 5).
pub fn bcd_leds(t: NaiveTime) -> [[Option<bool>; 6]; 4] {
    let digits = [
        t.hour() / 10,
        t.hour() % 10,
        t.minute() / 10,
        t.minute() % 10,
        t.second() / 10,
        t.second() % 10,
    ];
    // Number of useful bits per column.
    const BITS: [u32; 6] = [2, 4, 3, 4, 3, 4];
    // Fill the grid. `iter_mut()` yields a mutable reference (`&mut`) to
    // each cell, so it can be written in place with `*led = …`;
    // `enumerate()` adds the index. Row 0 holds the bit of weight 8 (bit 3),
    // row 3 the bit of weight 1 (bit 0). A bit beyond the column's useful
    // width stays `None`.
    let mut leds = [[None; 6]; 4];
    for (row, line) in leds.iter_mut().enumerate() {
        let bit = 3 - row as u32;
        for (col, led) in line.iter_mut().enumerate() {
            if bit < BITS[col] {
                *led = Some(digits[col] >> bit & 1 == 1);
            }
        }
    }
    leds
}

/// Horizontal layout: hours (5 bits), minutes and seconds (6 bits),
/// right-aligned, most significant bit on the left.
///
/// Same principle as [`bcd_leds`], but each value is written whole in
/// binary: 5 bits are enough for 0 to 23, 6 for 0 to 59. Column 0 is bit 5;
/// bits beyond the row's width stay `None`, hence the right alignment.
pub fn binary_leds(t: NaiveTime) -> [[Option<bool>; 6]; 3] {
    let rows = [(t.hour(), 5), (t.minute(), 6), (t.second(), 6)];
    // `zip` walks the grid rows and the (value, bit count) pairs side by
    // side; the pattern `(line, (value, bits))` destructures them right in
    // the loop header.
    let mut leds = [[None; 6]; 3];
    for (line, (value, bits)) in leds.iter_mut().zip(rows) {
        for (col, led) in line.iter_mut().enumerate() {
            let bit = 5 - col as u32;
            if bit < bits {
                *led = Some(value >> bit & 1 == 1);
            }
        }
    }
    leds
}

/// X coordinate (pt) of column `col` in the vertical layout: three groups of
/// two columns (hours, minutes, seconds).
fn bcd_x(col: usize) -> f32 {
    const PAIR_GAP: f32 = 1.5;
    const GROUP_GAP: f32 = 4.5;
    let width = 6.0 * LED + 3.0 * PAIR_GAP + 2.0 * GROUP_GAP;
    let left = INNER.x + (INNER.w - width) / 2.0;
    // Before column `col`: one small gap per pair started, one large gap per group passed.
    left + col as f32 * LED + col.div_ceil(2) as f32 * PAIR_GAP + (col / 2) as f32 * GROUP_GAP
}

/// Y coordinate (pt) of row `row` among `rows` rows spaced by `gap`.
fn row_y(row: usize, rows: usize, gap: f32) -> f32 {
    let height = rows as f32 * LED + (rows - 1) as f32 * gap;
    INNER.y + (INNER.h - height) / 2.0 + row as f32 * (LED + gap)
}

/// Draws one LED at `(x, y)` in pt: a square in the main colour with a small
/// glint when lit, a dark square (the gauge background colour) otherwise.
fn led(g: &mut Painter, x: f32, y: f32, on: bool) {
    if on {
        g.rect(x, y, LED, LED, color::INK);
        g.rect(x + 1.0, y + 1.0, 1.5, 1.5, GLINT);
    } else {
        g.rect(x, y, LED, LED, color::TRACK);
    }
}

/// State of the dock-app: the text engine required by [`Painter`] (unused
/// here, but the painter borrows it) and the current layout, which a click
/// flips.
pub struct BinClock {
    text: TextRenderer,
    pub horizontal: bool,
}

impl BinClock {
    /// Creates the clock; `horizontal` comes from the binary's
    /// `--horizontal` option.
    pub fn new(horizontal: bool) -> Self {
        BinClock {
            text: TextRenderer::new(),
            horizontal,
        }
    }

    /// Draws the clock for time `t` into `canvas` at scale factor `scale`
    /// (1.0, 1.5, 2.0…). Called by [`DockApp::draw`] with the local time,
    /// and directly by the tests with a fixed time.
    ///
    /// Positions are computed in pt; the [`Painter`] converts them to
    /// pixels. It borrows `canvas` and `self.text` mutably for the duration
    /// of the function: Rust guarantees that no other code touches them in
    /// the meantime.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Horizontal layout: six positions spread over the whole usable
        // width, three rows. `if let Some(on) = state` only draws the LEDs
        // that exist and extracts their state along the way.
        if self.horizontal {
            let pitch = (INNER.w - LED) / 5.0;
            for (row, line) in binary_leds(t).iter().enumerate() {
                for (col, state) in line.iter().enumerate() {
                    if let Some(on) = state {
                        led(
                            &mut g,
                            INNER.x + col as f32 * pitch,
                            row_y(row, 3, 8.0),
                            *on,
                        );
                    }
                }
            }
        } else {
            // Vertical layout: columns grouped in pairs, four rows.
            for (row, line) in bcd_leds(t).iter().enumerate() {
                for (col, state) in line.iter().enumerate() {
                    if let Some(on) = state {
                        led(&mut g, bcd_x(col), row_y(row, 4, 3.5), *on);
                    }
                }
            }
        }
    }
}

/// Contract with the SDK: identifier, redraw every second, layout toggle on
/// click. Methods not overridden (`tick`) keep their default behaviour,
/// provided by the trait.
impl DockApp for BinClock {
    fn app_id(&self) -> String {
        "waystep-binclock".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.horizontal = !self.horizontal;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, Local::now().time());
    }
}

/// Tests: round-trip encoding of every time, known patterns, grid geometry
/// and the actual colour of the drawn pixels.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    fn time(h: u32, m: u32, s: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, s).unwrap()
    }
    /// Reads the time back from the LEDs, to check the encoding both ways.
    ///
    /// `digit` is a closure (`|col| …`): an anonymous function that captures
    /// `leds` from its environment. `fold` adds up the weight (8, 4, 2, 1)
    /// of the column's lit LEDs.
    fn decode_bcd(leds: [[Option<bool>; 6]; 4]) -> (u32, u32, u32) {
        let digit = |col: usize| {
            (0..4).fold(0, |acc, row| {
                acc + ((leds[row][col] == Some(true)) as u32) * (8 >> row)
            })
        };
        (
            digit(0) * 10 + digit(1),
            digit(2) * 10 + digit(3),
            digit(4) * 10 + digit(5),
        )
    }

    /// Reads the time back in the horizontal layout: each row reads as a
    /// binary number from left to right.
    fn decode_binary(leds: [[Option<bool>; 6]; 3]) -> (u32, u32, u32) {
        let value = |row: usize| {
            (0..6).fold(0, |acc, col| {
                acc * 2 + (leds[row][col] == Some(true)) as u32
            })
        };
        (value(0), value(1), value(2))
    }

    /// Ensures that decoding always gives back the starting time, in both
    /// layouts (every hour and minute, a sample of seconds covering the
    /// edge cases 0, 9, 10 and 59).
    #[test]
    fn every_second_of_the_day_round_trips() {
        for h in 0..24 {
            for m in 0..60 {
                for s in [0, 1, 9, 10, 37, 59] {
                    let t = time(h, m, s);
                    assert_eq!(decode_bcd(bcd_leds(t)), (h, m, s));
                    assert_eq!(decode_binary(binary_leds(t)), (h, m, s));
                }
            }
        }
    }

    #[test]
    fn known_patterns() {
        // 23:59:58 → digits 2 3 5 9 5 8.
        let leds = bcd_leds(time(23, 59, 58));
        let column = |col: usize| [leds[0][col], leds[1][col], leds[2][col], leds[3][col]];
        // Tens of hours: only 2 bits, "2" = 10.
        assert_eq!(column(0), [None, None, Some(true), Some(false)]);
        assert_eq!(
            column(1),
            [Some(false), Some(false), Some(true), Some(true)]
        );
        // Tens of minutes: 3 bits, "5" = 101.
        assert_eq!(column(2), [None, Some(true), Some(false), Some(true)]);
        assert_eq!(
            column(3),
            [Some(true), Some(false), Some(false), Some(true)]
        );
        assert_eq!(
            column(5),
            [Some(true), Some(false), Some(false), Some(false)]
        );

        // 21 h = 10101 on 5 bits: the first LED of the row does not exist.
        let h = binary_leds(time(21, 0, 3))[0];
        assert_eq!(
            h,
            [
                None,
                Some(true),
                Some(false),
                Some(true),
                Some(false),
                Some(true)
            ]
        );
    }

    #[test]
    fn columns_are_grouped_and_centred() {
        // Tight pairs, spaced groups, grid centred on the screen.
        assert_eq!(bcd_x(1) - bcd_x(0), LED + 1.5);
        assert_eq!(bcd_x(2) - bcd_x(1), LED + 4.5);
        assert_eq!(bcd_x(5) - bcd_x(4), LED + 1.5);
        let (left, right) = (bcd_x(0), bcd_x(5) + LED);
        assert!((left - INNER.x - (INNER.x + INNER.w - right)).abs() < 0.01);
        assert!(left >= INNER.x && right <= INNER.x + INNER.w);
    }

    /// Checks actual pixel colours at the three scales: lit LED, unlit LED,
    /// slot without an LED; then the click toggle to the horizontal layout.
    #[test]
    fn draws_lit_and_unlit_leds_at_every_scale() {
        let mut clock = BinClock::new(false);
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            // 00:00:01: only the "1" LED of the seconds units is lit.
            clock.draw_at(&mut p, scale, time(0, 0, 1));
            let s = scale as f32;
            let at = |col: usize, row: usize| {
                (
                    ((bcd_x(col) + LED - 1.5) * s) as u32,
                    ((row_y(row, 4, 3.5) + LED - 1.5) * s) as u32,
                )
            };
            let (x, y) = at(5, 3);
            assert_eq!(rgb(&p, x, y), (130, 220, 255), "scale {scale}");
            let (x, y) = at(5, 2);
            assert_eq!(rgb(&p, x, y), (46, 54, 64), "scale {scale}");
            // Missing bit (the 8 of the tens of hours): screen background.
            let (x, y) = at(0, 0);
            assert_eq!(rgb(&p, x, y), (24, 28, 34), "scale {scale}");
        }
        // Click: horizontal layout; the last LED of the seconds is lit.
        assert!(clock.on_click(0.0, 0.0, 0x110));
        let mut p = Pixmap::new(128, 128).unwrap();
        clock.draw_at(&mut p, 2.0, time(0, 0, 1));
        let x = ((INNER.x + INNER.w - 1.5) * 2.0) as u32;
        let y = ((row_y(2, 3, 8.0) + LED - 1.5) * 2.0) as u32;
        assert_eq!(rgb(&p, x, y), (130, 220, 255));
        let y = ((row_y(1, 3, 8.0) + LED - 1.5) * 2.0) as u32;
        assert_eq!(rgb(&p, x, y), (46, 54, 64));
    }
}
