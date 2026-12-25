// SPDX-License-Identifier: GPL-3.0-or-later
//! Fortunes, after wmfortune: a saying drawn at random from a classic
//! fortune file (entries separated by a "%" line); a click draws another
//! one. A saying longer than the tile scrolls up line by line
//! ([`scroll_top`]).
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
    widgets::{color, Painter, INNER},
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
    /// State of the pseudo-random generator that picks the entries.
    seed: u64,
    /// Scrolling ticks since the saying appeared ([`scroll_top`]).
    ticks: u32,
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

/// Characters across the tile at the text size.
const WIDTH: usize = 13;
/// Text size, in points.
const SIZE: f32 = 7.0;
/// Space between two lines, in points.
const STEP: f32 = 8.0;
/// Lines that fit in the tile's screen.
pub const VISIBLE: usize = 6;
/// Period of the scrolling clock.
const TICK: Duration = Duration::from_millis(500);
/// Ticks spent on the first and on the last lines before moving on.
const HOLD: u32 = 6;
/// Ticks between two one-line steps.
const STEP_TICKS: u32 = 3;

/// First line shown, `ticks` ticks after a saying of `lines` lines
/// appeared: a saying that fits stays put; a longer one stays on its
/// first lines for [`HOLD`] ticks, moves up one line every
/// [`STEP_TICKS`], stays on its last lines for [`HOLD`] ticks, then starts
/// over. Whole lines only: the kit cannot clip a half-shown line.
pub fn scroll_top(lines: usize, ticks: u32) -> usize {
    let extra = lines.saturating_sub(VISIBLE) as u32;
    if extra == 0 {
        return 0;
    }
    let cycle = 2 * HOLD + extra * STEP_TICKS;
    let t = ticks % cycle;
    if t < HOLD {
        0
    } else {
        (((t - HOLD) / STEP_TICKS) + 1).min(extra) as usize
    }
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
        // Seeded by the clock, so each session starts on another entry.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        let mut f = Fortune::seeded(entries, lang, seed);
        f.index = f.random_index();
        f
    }

    /// Test or embedded version: entries supplied directly, no file read,
    /// the first one shown.
    pub fn preset(entries: Vec<String>, lang: Lang) -> Self {
        Fortune::seeded(entries, lang, 1)
    }

    fn seeded(entries: Vec<String>, lang: Lang, seed: u64) -> Self {
        Fortune {
            text: TextRenderer::new(),
            lang,
            entries,
            index: 0,
            seed,
            ticks: 0,
        }
    }

    /// A random index into the entries (0 when there are none).
    fn random_index(&mut self) -> usize {
        (lcg(&mut self.seed) % self.entries.len().max(1) as u64) as usize
    }

    /// Draws another fortune at random, never the one shown; returns
    /// `false` (no redraw) when there is nothing else to show.
    pub fn advance(&mut self) -> bool {
        let n = self.entries.len();
        if n < 2 {
            return false;
        }
        // A random step of 1 to n − 1 entries: always another one.
        let step = 1 + (lcg(&mut self.seed) % (n as u64 - 1)) as usize;
        self.index = (self.index + step) % n;
        self.ticks = 0;
        true
    }

    /// Current fortune, or `None` if none is available.
    pub fn current(&self) -> Option<&str> {
        self.entries.get(self.index).map(String::as_str)
    }

    /// All the lines of the current fortune, wrapped at [`WIDTH`]
    /// characters.
    pub fn lines(&self) -> Vec<String> {
        match self.current() {
            Some(e) => wrap(e, WIDTH),
            None => vec![self.lang.no_fortune().to_owned()],
        }
    }

    /// The lines on screen now: at most [`VISIBLE`], from [`scroll_top`].
    pub fn shown(&self) -> Vec<String> {
        let lines = self.lines();
        let top = scroll_top(lines.len(), self.ticks);
        lines.into_iter().skip(top).take(VISIBLE).collect()
    }

    /// Draws the given lines, centred, 8 pt apart from the top (tests,
    /// gallery).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, lines: &[String]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        for (i, line) in lines.iter().enumerate() {
            g.text(
                line,
                SIZE,
                false,
                color::INK,
                INNER.x,
                INNER.w,
                INNER.y + 6.0 + i as f32 * STEP,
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

    /// The scrolling clock; a saying that fits is never redrawn by it.
    fn interval(&self) -> Option<Duration> {
        Some(TICK)
    }

    fn tick(&mut self) -> bool {
        let lines = self.lines().len();
        let before = scroll_top(lines, self.ticks);
        self.ticks = self.ticks.wrapping_add(1);
        scroll_top(lines, self.ticks) != before
    }

    /// Left click (Linux button code `BTN_LEFT` = 0x110) draws another
    /// fortune. Parameters starting with `_` are deliberately unused.
    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        if button == 0x110 {
            self.advance()
        } else {
            false
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let lines = self.shown();
        self.draw_at(canvas, scale, &lines);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fortunes_splits_on_percent_lines() {
        let entries = parse_fortunes("First sentence.\n%\nSecond,\non two lines.\n%\n");
        assert_eq!(
            entries,
            vec![
                "First sentence.".to_owned(),
                "Second,\non two lines.".to_owned()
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
    fn a_click_draws_another_entry_at_random() {
        let entries: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let mut f = Fortune::preset(entries, Lang::Fr);
        assert_eq!(f.current(), Some("a"));
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let before = f.index;
            assert!(f.advance());
            assert_ne!(f.index, before, "never the same twice in a row");
            seen.insert(f.index);
        }
        assert_eq!(seen.len(), 4, "every entry comes up");
        // A single entry: nothing else to show.
        let mut one = Fortune::preset(vec!["seul".into()], Lang::Fr);
        assert!(!one.advance());
    }

    #[test]
    fn long_sayings_scroll_line_by_line() {
        // A saying that fits never moves.
        assert!((0..100).all(|t| scroll_top(4, t) == 0));
        // Ten lines: four steps, each line shown at some point.
        let tops: Vec<usize> = (0..60).map(|t| scroll_top(10, t)).collect();
        assert_eq!(tops[0], 0);
        assert_eq!(
            *tops.iter().max().unwrap(),
            4,
            "the last line comes into view"
        );
        assert!(
            tops.windows(2).all(|w| w[1] <= w[0] + 1),
            "one line at a time"
        );
        assert!(tops.contains(&0) && tops[30..].contains(&0), "starts over");

        let long = "Deux : il ne faut pas remettre à demain ce que l'on peut faire \
                    après-demain, disait un sage paresseux en regardant passer les nuages.";
        let mut f = Fortune::preset(vec![long.into()], Lang::Fr);
        let all = f.lines();
        assert!(all.len() > VISIBLE);
        assert_eq!(all.join(" "), long, "nothing lost");
        assert_eq!(f.shown(), all[..VISIBLE]);
        let mut moved = 0;
        // The first step comes after HOLD ticks, the second STEP_TICKS later.
        for _ in 0..HOLD + STEP_TICKS - 1 {
            if f.tick() {
                moved += 1;
            }
        }
        assert_eq!(moved, 1, "a redraw only when a line moves");
        assert_eq!(f.shown()[0], all[1]);
    }

    #[test]
    fn without_entries_the_fallback_is_shown() {
        let mut f = Fortune::new(Some("/path/that/does/not/exist".into()), Lang::En);
        assert_eq!(f.current(), None);
        assert!(!f.advance());
        assert_eq!(f.lines(), vec!["no fortune"]);
    }
}
