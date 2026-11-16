// SPDX-License-Identifier: GPL-3.0-or-later
//! Fortunes, after wmfortune: a saying taken from a classic fortune file
//! (entries separated by a "%" line); a click shows another one.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-fortune.rs` calls [`crate::launch`] with a
//! [`Fortune`], optionally pointing at a fortune file. The
//! `waystep_dockapp` SDK handles the Wayland side; since
//! [`DockApp::interval`] returns `None`, the tile is redrawn only after a
//! click ([`DockApp::on_click`] returning `true`).
//!
//! The text work is in two pure functions, [`parse_fortunes`] and
//! [`wrap`], tested without any drawing. The fallback message comes from
//! [`crate::i18n::Lang`].
//!
//! ## Rust notions met here
//!
//! - `&str` vs `String`: a borrowed view on text vs an owned, growable
//!   buffer; `str::to_owned` copies the former into the latter.
//! - Function paths as closures (`.map(str::trim)`).
//! - `find_map`: the first element for which a closure returns `Some`.
//! - `std::mem::take`: moves the value out of a variable and leaves an
//!   empty default in its place, avoiding a copy.
//! - `Option<&str>` returned from a method: a borrow tied to `self`.

use std::path::PathBuf;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter},
    Align, DockApp, TextRenderer,
};

use crate::i18n::Lang;

/// Usual paths of the fortune file, in the order they are tried (Debian
/// and Arch layouts).
const DEFAULT_FILES: [&str; 2] = [
    "/usr/share/games/fortunes/fortunes",
    "/usr/share/fortune/fortunes",
];

/// Splits a fortune file into non-empty entries, trimmed of surrounding
/// whitespace.
pub fn parse_fortunes(text: &str) -> Vec<String> {
    text.split("\n%\n")
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Cuts a text into lines of at most `width` characters, on whole words.
/// A word longer than `width` gets a line of its own and is not cut.
/// Lengths are counted in `chars` (Unicode scalar values), not bytes, so
/// accented letters count as one.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    // Greedy filling: close the current line when the next word (plus a
    // space) would not fit, then append the word.
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Fortune viewer.
pub struct Fortune {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Language of the fallback message.
    lang: Lang,
    /// All entries of the file, loaded once at start-up.
    entries: Vec<String>,
    /// Index of the entry shown.
    index: usize,
}

impl Fortune {
    /// Reads the given file, otherwise the usual paths; with no readable
    /// file, a fallback message is shown.
    pub fn new(file: Option<PathBuf>, lang: Lang) -> Self {
        // Candidate paths: the explicit file alone, or the defaults.
        // `unwrap_or_default` yields an empty `Vec` when nothing was read.
        let paths = file
            .as_deref()
            .map(|p| vec![p.to_path_buf()])
            .unwrap_or_else(|| DEFAULT_FILES.iter().map(PathBuf::from).collect());
        let entries = paths
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map(|t| parse_fortunes(&t))
            .unwrap_or_default();
        Fortune {
            text: TextRenderer::new(),
            lang,
            entries,
            index: 0,
        }
    }

    /// Test or embedded version: entries supplied directly, no file read.
    pub fn preset(entries: Vec<String>, lang: Lang) -> Self {
        Fortune {
            text: TextRenderer::new(),
            lang,
            entries,
            index: 0,
        }
    }

    /// Moves to the next fortune, wrapping around; returns `false` (no
    /// redraw) when there is nothing to show.
    pub fn advance(&mut self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.index = (self.index + 1) % self.entries.len();
        true
    }

    /// Current fortune, or `None` if none is available.
    pub fn current(&self) -> Option<&str> {
        self.entries.get(self.index).map(String::as_str)
    }

    /// Lines to draw for the current fortune, wrapped at 13 characters
    /// (what fits across the tile at this font size).
    pub fn lines(&self) -> Vec<String> {
        match self.current() {
            Some(e) => wrap(e, 13),
            None => vec![self.lang.no_fortune().to_owned()],
        }
    }

    /// Draws the given lines, centred, 8 pt apart from the top (tests,
    /// gallery).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, lines: &[String]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        for (i, line) in lines.iter().enumerate() {
            g.text(
                line,
                7.0,
                false,
                color::INK,
                7.0,
                50.0,
                12.0 + i as f32 * 8.0,
                Align::Center,
            );
        }
    }
}

/// The SDK contract: identity, no periodic refresh, clicks, drawing.
impl DockApp for Fortune {
    fn app_id(&self) -> String {
        "waystep-fortune".into()
    }

    fn interval(&self) -> Option<Duration> {
        None
    }

    /// Left click (Linux button code `BTN_LEFT` = 0x110) shows the next
    /// fortune. Parameters starting with `_` are deliberately unused.
    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        if button == 0x110 {
            self.advance()
        } else {
            false
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let lines = self.lines();
        self.draw_at(canvas, scale, &lines);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fortunes_splits_on_percent_lines() {
        let entries = parse_fortunes("Première phrase.\n%\nDeuxième,\nsur deux lignes.\n%\n");
        assert_eq!(
            entries,
            vec![
                "Première phrase.".to_owned(),
                "Deuxième,\nsur deux lignes.".to_owned()
            ]
        );
        assert!(parse_fortunes("").is_empty());
    }

    #[test]
    fn wrap_breaks_on_words_only() {
        assert_eq!(
            wrap("un deux trois quatre", 7),
            vec!["un deux", "trois", "quatre"]
        );
        assert_eq!(wrap("mot", 7), vec!["mot"]);
        assert_eq!(wrap("", 7), Vec::<String>::new());
    }

    #[test]
    fn next_loops_through_the_entries() {
        let mut f = Fortune::preset(vec!["a".into(), "b".into(), "c".into()], Lang::Fr);
        assert_eq!(f.current(), Some("a"));
        assert!(f.advance());
        assert_eq!(f.current(), Some("b"));
        assert!(f.advance());
        assert!(f.advance());
        assert_eq!(f.current(), Some("a"));
    }

    #[test]
    fn without_entries_the_fallback_is_shown() {
        let mut f = Fortune::new(Some("/chemin/inexistant".into()), Lang::Fr);
        assert_eq!(f.current(), None);
        assert!(!f.advance());
        assert_eq!(f.lines(), vec!["pas de fortune"]);
    }
}
