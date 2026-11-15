// SPDX-License-Identifier: GPL-3.0-or-later
//! Calculatrice, d'après wmcalc : quatre opérations en enchaînement immédiat
//! (8 ÷ 2 × 3 = 12). Un clic sur l'afficheur remet à zéro.

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Touche du pavé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    D(u8),
    Dot,
    Plus,
    Minus,
    Mul,
    Div,
    Eq,
    Clear,
}

/// Opération en attente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

fn apply(a: f64, b: f64, op: Op) -> f64 {
    match op {
        Op::Add => a + b,
        Op::Sub => a - b,
        Op::Mul => a * b,
        Op::Div => a / b,
    }
}

/// Affichage d'un résultat : entier sans décimales, sinon six décimales
/// au plus, sans zéros superflus.
pub fn format_result(v: f64) -> String {
    if !v.is_finite() {
        return "∞".into();
    }
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

const KEYS: [[Button; 4]; 4] = [
    [Button::D(7), Button::D(8), Button::D(9), Button::Div],
    [Button::D(4), Button::D(5), Button::D(6), Button::Mul],
    [Button::D(1), Button::D(2), Button::D(3), Button::Minus],
    [Button::D(0), Button::Dot, Button::Eq, Button::Plus],
];

/// Touche d'après des coordonnées logiques (0 à 64 pt) : l'afficheur vaut
/// remise à zéro, le pavé occupe le bas de la tuile.
pub fn button_at(x: f64, y: f64) -> Option<Button> {
    let (x, y) = (x as f32, y as f32);
    let right = INNER.x + INNER.w;
    if (INNER.x..right).contains(&x) {
        if (INNER.y..24.0).contains(&y) {
            return Some(Button::Clear);
        }
        if (24.0..INNER.y + INNER.h).contains(&y) {
            let col = (((x - INNER.x) / (INNER.w / 4.0)) as usize).min(3);
            let row = (((y - 24.0) / ((INNER.y + INNER.h - 24.0) / 4.0)) as usize).min(3);
            return Some(KEYS[row][col]);
        }
    }
    None
}

const DISPLAY: Rgba = Rgba::rgb(130, 220, 255);
const KEY: Rgba = Rgba::rgb(46, 54, 64);

/// Calculatrice à accumulateur.
pub struct Calc {
    text: TextRenderer,
    entry: String,
    acc: f64,
    op: Option<Op>,
    fresh: bool,
    error: bool,
}

impl Calc {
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

    /// Contenu de l'afficheur.
    pub fn display(&self) -> String {
        if self.error {
            return Lang::from_env().error().to_owned();
        }
        if !self.entry.is_empty() {
            return self.entry.clone();
        }
        format_result(self.acc)
    }

    fn value(&self) -> f64 {
        self.entry.parse().unwrap_or(self.acc)
    }

    /// Enfonce une touche ; renvoie `true` si l'affichage a changé.
    pub fn press(&mut self, b: Button) -> bool {
        let before = self.display();
        match b {
            Button::Clear => {
                self.entry.clear();
                self.acc = 0.0;
                self.op = None;
                self.fresh = false;
                self.error = false;
            }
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

    fn finish(&mut self, v: f64) {
        self.acc = v;
        self.op = None;
        self.fresh = true;
        self.entry.clear();
        self.error = !v.is_finite();
    }

    /// Dessin à un contenu d'afficheur donné (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, display: &str) {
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

impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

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
