// SPDX-License-Identifier: GPL-3.0-or-later
//! Fortunes, d'après wmfortune : une phrase tirée d'un fichier de fortunes
//! classique (entrées séparées par une ligne « % »), un clic en montre une
//! autre.

use std::path::PathBuf;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter},
    Align, DockApp, TextRenderer,
};

use crate::i18n::Lang;

/// Chemins usuels du fichier de fortunes, dans l'ordre d'essai.
const DEFAULT_FILES: [&str; 2] = [
    "/usr/share/games/fortunes/fortunes",
    "/usr/share/fortune/fortunes",
];

/// Sépare un fichier de fortunes en entrées non vides.
pub fn parse_fortunes(text: &str) -> Vec<String> {
    text.split("\n%\n")
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Coupe un texte en lignes d'au plus `width` caractères, par mots entiers.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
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

/// Afficheur de fortunes.
pub struct Fortune {
    text: TextRenderer,
    lang: Lang,
    entries: Vec<String>,
    index: usize,
}

impl Fortune {
    /// Lit le fichier donné, sinon les chemins usuels ; sans fichier lisible,
    /// un message de remise est affiché.
    pub fn new(file: Option<PathBuf>, lang: Lang) -> Self {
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

    /// Version de test ou d'embarquement : entrées fournies directement.
    pub fn preset(entries: Vec<String>, lang: Lang) -> Self {
        Fortune {
            text: TextRenderer::new(),
            lang,
            entries,
            index: 0,
        }
    }

    /// Passe à la fortune suivante (boucle).
    pub fn advance(&mut self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.index = (self.index + 1) % self.entries.len();
        true
    }

    /// Fortune courante, ou rien si aucune n'est disponible.
    pub fn current(&self) -> Option<&str> {
        self.entries.get(self.index).map(String::as_str)
    }

    /// Lignes à dessiner pour la fortune courante.
    pub fn lines(&self) -> Vec<String> {
        match self.current() {
            Some(e) => wrap(e, 13),
            None => vec![self.lang.no_fortune().to_owned()],
        }
    }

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

impl DockApp for Fortune {
    fn app_id(&self) -> String {
        "waystep-fortune".into()
    }

    fn interval(&self) -> Option<Duration> {
        None
    }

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
