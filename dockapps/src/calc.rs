// SPDX-License-Identifier: GPL-3.0-or-later
//! Calculator, after wmcalc: four operations with immediate chaining
//! (8 ÷ 2 × 3 = 12). A click on the display resets it.
//!
//! ## Place in the whole
//!
//! Like every module of this crate, this is a library: the binary
//! `src/bin/waystep-calc.rs` only calls [`crate::launch`] with a [`Calc`].
//! The `waystep_dockapp` SDK handles the Wayland side (connection to the
//! compositor, the tile's surface, scaling, clicks) and calls the
//! [`DockApp`] methods implemented at the bottom of this file.
//!
//! The logic is split in three independent parts so that each can be
//! tested without a screen:
//! - [`button_at`] turns a click position into a key;
//! - [`Calc::press`] updates the calculator state (a small state machine);
//! - [`Calc::draw_at`] paints the display and the keypad.
//!
//! "Immediate chaining" means there is no operator precedence: each new
//! operator first applies the pending one to the accumulator, like a
//! pocket calculator.
//!
//! ## Rust notions met here
//!
//! - `enum` with data (`Button::D(u8)`) and exhaustive `match`: the compiler
//!   refuses a `match` that forgets a variant.
//! - `#[derive(...)]` asks the compiler to generate standard trait
//!   implementations (`Debug` for printing, `Clone`/`Copy` for cheap copies,
//!   `PartialEq`/`Eq` for `==`).
//! - `Option<T>`: a value that may be absent (`Some(x)` or `None`), used
//!   instead of null.
//! - `&self` / `&mut self`: methods that borrow the object read-only or
//!   mutably; Rust guarantees no other mutable access exists meanwhile.
//! - Ranges with `contains` (`(a..b).contains(&x)`, `b` excluded).
//! - `#[cfg(test)]` test module, compiled only by `cargo test`.

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Key of the keypad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// Digit key, 0 to 9.
    D(u8),
    /// Decimal point.
    Dot,
    Plus,
    Minus,
    Mul,
    Div,
    /// Equals: applies the pending operation.
    Eq,
    /// Reset (click on the display).
    Clear,
}

/// Pending operation, remembered until the second operand is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

/// Applies `op` to `a` and `b`. Division by zero is not trapped here: with
/// `f64` it yields infinity, which [`Calc::finish`] turns into an error.
fn apply(a: f64, b: f64, op: Op) -> f64 {
    match op {
        Op::Add => a + b,
        Op::Sub => a - b,
        Op::Mul => a * b,
        Op::Div => a / b,
    }
}

/// Formats a result: an integer without decimals, otherwise at most six
/// decimals, without useless trailing zeros.
pub fn format_result(v: f64) -> String {
    // Infinity or NaN (not a number) cannot be written as digits.
    if !v.is_finite() {
        return "∞".into();
    }
    // Whole numbers small enough to fit an `i64` are shown without a dot.
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    // Otherwise: six decimals, then strip the zeros (and a lone dot) at the
    // end. `trim_end_matches` returns a borrowed slice of `s`, and
    // `to_owned` copies it into a new `String` we can return.
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Keypad layout, row by row from the top. A fixed-size array of arrays:
/// its dimensions are part of the type and checked at compile time.
const KEYS: [[Button; 4]; 4] = [
    [Button::D(7), Button::D(8), Button::D(9), Button::Div],
    [Button::D(4), Button::D(5), Button::D(6), Button::Mul],
    [Button::D(1), Button::D(2), Button::D(3), Button::Minus],
    [Button::D(0), Button::Dot, Button::Eq, Button::Plus],
];

/// Key under logical coordinates (0 to 64 pt): the display means reset,
/// the keypad fills the bottom of the tile. `None` outside both (the bevel).
pub fn button_at(x: f64, y: f64) -> Option<Button> {
    let (x, y) = (x as f32, y as f32);
    let right = INNER.x + INNER.w;
    if (INNER.x..right).contains(&x) {
        // Top band, above y = 24 pt: the display.
        if (INNER.y..24.0).contains(&y) {
            return Some(Button::Clear);
        }
        // Below: a 4×4 grid. The index is clamped with `min(3)` so that a
        // click on the very last pixel does not fall outside the array.
        if (24.0..INNER.y + INNER.h).contains(&y) {
            let col = (((x - INNER.x) / (INNER.w / 4.0)) as usize).min(3);
            let row = (((y - 24.0) / ((INNER.y + INNER.h - 24.0) / 4.0)) as usize).min(3);
            return Some(KEYS[row][col]);
        }
    }
    None
}

/// Colour of the display digits.
const DISPLAY: Rgba = Rgba::rgb(130, 220, 255);
/// Background colour of a key.
const KEY: Rgba = Rgba::rgb(46, 54, 64);

/// Accumulator calculator: the state of a pocket calculator.
pub struct Calc {
    /// Text rasterizer, kept so that fonts are loaded only once.
    text: TextRenderer,
    /// Number being typed, as text (keeps "0." or "1.50" as typed).
    entry: String,
    /// Accumulator: the running result.
    acc: f64,
    /// Operation waiting for its second operand.
    op: Option<Op>,
    /// True right after an operator or `=`: the next digit starts a new
    /// number instead of extending the shown one.
    fresh: bool,
    /// True after a division by zero (or any non-finite result).
    error: bool,
}

impl Calc {
    /// Calculator at zero, no pending operation.
    pub fn new() -> Self {
        Calc {
            text: TextRenderer::new(),
            entry: String::new(),
            acc: 0.0,
            op: None,
            fresh: false,
            error: false,
        }
    }

    /// Content of the display: the error message, the number being typed,
    /// or else the accumulator.
    pub fn display(&self) -> String {
        if self.error {
            return Lang::from_env().error().to_owned();
        }
        if !self.entry.is_empty() {
            return self.entry.clone();
        }
        format_result(self.acc)
    }

    /// Current operand: the typed number, or the accumulator when nothing
    /// (or nothing parsable) was typed. `parse` returns a `Result`, and
    /// `unwrap_or` supplies the fallback value on error.
    fn value(&self) -> f64 {
        self.entry.parse().unwrap_or(self.acc)
    }

    /// Presses a key; returns `true` if the display changed (the SDK then
    /// redraws the tile).
    pub fn press(&mut self, b: Button) -> bool {
        // Compare the display before and after rather than tracking every
        // case by hand.
        let before = self.display();
        match b {
            Button::Clear => {
                self.entry.clear();
                self.acc = 0.0;
                self.op = None;
                self.fresh = false;
                self.error = false;
            }
            // A digit: start a new number after an operator, cap the length
            // at 12 characters (the width of the display) and avoid leading
            // zeros ("05" becomes "5").
            Button::D(d) => {
                self.error = false;
                if self.fresh {
                    self.entry.clear();
                    self.fresh = false;
                }
                if self.entry.len() < 12 {
                    let digit = char::from(b'0' + d);
                    if !(self.entry == "0" && digit == '0') {
                        if self.entry == "0" {
                            self.entry.clear();
                        }
                        self.entry.push(digit);
                    }
                }
            }
            // The decimal point: only one per number, with a "0" in front
            // when typed first.
            Button::Dot => {
                self.error = false;
                if self.fresh {
                    self.entry.clear();
                    self.fresh = false;
                }
                if !self.entry.contains('.') {
                    if self.entry.is_empty() {
                        self.entry.push('0');
                    }
                    self.entry.push('.');
                }
            }
            Button::Plus => self.operator(Op::Add),
            Button::Minus => self.operator(Op::Sub),
            Button::Mul => self.operator(Op::Mul),
            Button::Div => self.operator(Op::Div),
            // Equals: `if let` runs the block only when an operation is
            // pending. "5 × =" reuses the accumulator as second operand.
            Button::Eq => {
                if let Some(op) = self.op {
                    let b = if self.fresh && self.entry.is_empty() {
                        self.acc
                    } else {
                        self.value()
                    };
                    self.finish(apply(self.acc, b, op));
                }
            }
        }
        self.display() != before
    }

    /// An operator key: applies the pending operation first (immediate
    /// chaining), then remembers the new one. Pressing two operators in a
    /// row only replaces the pending one, since `fresh` is already set.
    fn operator(&mut self, op: Op) {
        if !self.fresh {
            let v = self.value();
            self.acc = match self.op {
                Some(prev) => apply(self.acc, v, prev),
                None => v,
            };
        }
        self.op = Some(op);
        self.fresh = true;
        self.entry.clear();
    }

    /// Stores the result of `=` and flags an error if it is not finite.
    fn finish(&mut self, v: f64) {
        self.acc = v;
        self.op = None;
        self.fresh = true;
        self.entry.clear();
        self.error = !v.is_finite();
    }

    /// Draws the tile with a given display content (used by the tests and
    /// the gallery, which need a fixed content).
    ///
    /// `Painter` works in logical points (0 to 64) and multiplies by
    /// `scale` itself, so the drawing stays sharp at 1×, 2× or 3×.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, display: &str) {
        // Dark "LCD" background, then the display text right-aligned.
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        g.text(
            display,
            9.0,
            true,
            DISPLAY,
            INNER.x,
            INNER.w,
            15.0,
            Align::Right,
        );
        // Keypad: one rectangle and one centred label per key. `enumerate`
        // pairs each element of the iterator with its index.
        let (cw, ch) = (INNER.w / 4.0, (INNER.y + INNER.h - 24.0) / 4.0);
        for (row, keys) in KEYS.iter().enumerate() {
            for (col, key) in keys.iter().enumerate() {
                let (x, y) = (INNER.x + col as f32 * cw, 24.0 + row as f32 * ch);
                g.rect(x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, KEY);
                let label = match key {
                    Button::D(d) => char::from(b'0' + d).to_string(),
                    Button::Dot => ".".into(),
                    Button::Plus => "+".into(),
                    Button::Minus => "−".into(),
                    Button::Mul => "×".into(),
                    Button::Div => "÷".into(),
                    Button::Eq => "=".into(),
                    Button::Clear => "C".into(),
                };
                g.text(
                    &label,
                    6.5,
                    true,
                    color::DIM,
                    x,
                    cw,
                    y + ch / 2.0,
                    Align::Center,
                );
            }
        }
    }
}

/// `Default` is the standard trait for "a sensible initial value"; Clippy
/// asks for it whenever a type has a `new()` without arguments.
impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

/// The contract with the SDK: identity, clicks, drawing. Implementing a
/// trait for a type is how Rust expresses "this type fulfils this
/// interface".
impl DockApp for Calc {
    fn app_id(&self) -> String {
        "waystep-calc".into()
    }

    fn on_click(&mut self, x: f64, y: f64, _button: u32) -> bool {
        match button_at(x, y) {
            Some(b) => self.press(b),
            None => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let display = self.display();
        self.draw_at(canvas, scale, &display);
    }
}

// Unit tests: `use super::*` brings in everything from the parent module,
// private items included.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    /// Presses a sequence of keys on a new calculator and returns the
    /// display.
    fn shown(presses: &[Button]) -> String {
        let mut c = Calc::new();
        for &b in presses {
            c.press(b);
        }
        c.display()
    }

    #[test]
    fn results_are_formatted() {
        assert_eq!(format_result(46.0), "46");
        assert_eq!(format_result(-3.5), "-3.5");
        assert_eq!(format_result(1.0 / 3.0), "0.333333");
        assert_eq!(format_result(2.0), "2");
    }

    #[test]
    fn digits_build_the_entry() {
        assert_eq!(shown(&[Button::D(1), Button::D(2)]), "12");
        assert_eq!(shown(&[Button::D(0), Button::D(0), Button::D(5)]), "5");
        assert_eq!(shown(&[Button::D(1), Button::Dot, Button::D(5)]), "1.5");
        assert_eq!(shown(&[Button::Dot]), "0.");
    }

    #[test]
    fn operations_chain_immediately() {
        let presses = &[
            Button::D(1),
            Button::D(2),
            Button::Plus,
            Button::D(3),
            Button::D(4),
            Button::Eq,
        ];
        assert_eq!(shown(presses), "46");
        let chained = &[
            Button::D(8),
            Button::Div,
            Button::D(2),
            Button::Mul,
            Button::D(3),
            Button::Eq,
        ];
        assert_eq!(shown(chained), "12");
        assert_eq!(
            shown(&[Button::D(5), Button::Minus, Button::D(7), Button::Eq]),
            "-2"
        );
        assert_eq!(
            shown(&[Button::D(6), Button::Mul, Button::D(7), Button::Eq]),
            "42"
        );
    }

    #[test]
    fn division_by_zero_shows_an_error() {
        let mut c = Calc::new();
        for b in [Button::D(1), Button::Div, Button::D(0), Button::Eq] {
            c.press(b);
        }
        assert_eq!(c.display(), Lang::from_env().error());
        assert!(c.press(Button::Clear));
        assert_eq!(c.display(), "0");
    }

    #[test]
    fn clear_resets_everything() {
        let mut c = Calc::new();
        for b in [Button::D(9), Button::Plus, Button::D(1)] {
            c.press(b);
        }
        c.press(Button::Clear);
        assert_eq!(c.display(), "0");
        assert_eq!(c.acc, 0.0);
        assert_eq!(c.op, None);
    }

    #[test]
    fn clicks_map_to_keys() {
        assert_eq!(button_at(30.0, 12.0), Some(Button::Clear));
        assert_eq!(button_at(9.0, 27.0), Some(Button::D(7)));
        assert_eq!(button_at(55.0, 55.0), Some(Button::Plus));
        assert_eq!(button_at(2.0, 30.0), None);
        assert_eq!(button_at(30.0, 62.0), None);
        let mut c = Calc::new();
        c.press(Button::D(5));
        assert!(c.on_click(30.0, 12.0, 0x110));
        assert_eq!(c.display(), "0");
        assert!(!c.on_click(2.0, 2.0, 0x110));
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut c = Calc::new();
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            c.draw_at(&mut p, scale, "46");
        }
    }

    #[test]
    fn the_keypad_is_drawn() {
        let mut c = Calc::new();
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        c.draw_at(&mut p, 1.0, "0");
        assert_eq!(rgb(&p, 9, 27), rgb_of(KEY));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
