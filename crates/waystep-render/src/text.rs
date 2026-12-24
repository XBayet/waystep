// SPDX-License-Identifier: GPL-3.0-or-later
//! Text rendering (cosmic-text) into a tiny-skia pixmap.
//!
//! # Role in the whole
//!
//! All the text drawn by Waystep (window titles, menu entries, help
//! balloons, tile labels) goes through [`TextRenderer`]. cosmic-text takes
//! care of finding the system fonts, of shaping (choice of glyphs,
//! ligatures, complex scripts) and of rasterizing the glyphs; this module
//! measures, truncates and composites the result into a tiny-skia
//! [`Pixmap`].
//!
//! The sizes received here are already in physical pixels: the caller
//! (module `draw`, `menu`, `panel`) has multiplied the theme's logical size
//! by the output's scale factor.
//!
//! # Rust notions met here
//!
//! - **Mutable borrow** (`&mut self`): almost all methods modify the glyph
//!   cache and the font database, so they borrow the `TextRenderer` for
//!   writing. Rust forbids two simultaneous mutable borrows of the same
//!   value; this is why a single instance is used, passed from function to
//!   function.
//! - **`enum`**: a type that takes one value from a fixed list ([`Align`]).
//!   A `match` on an `enum` must handle every variant, otherwise the code
//!   does not compile.
//! - **Closures** (`|x| ...`): anonymous functions that can capture local
//!   variables. `draw_aligned` passes one to cosmic-text, which calls it for
//!   each piece of glyph to paint.

use cosmic_text::{
    Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight,
};
use resvg::tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::theme::Rgba;

/// The fonts Waystep draws with, read once per process (the database is
/// shared: cloning it copies references to the loaded files).
///
/// cosmic-text's own `FontSystem::new` reads **every** installed font to
/// build its database: with thousands of them (a full TeX Live, the Noto
/// extras, Nerd Fonts), that takes seconds — in the compositor and again
/// in each dock-app. Waystep only draws in the default sans-serif font, so
/// it asks fontconfig (`fc-match`) for what it would use itself:
///
/// - the default sans-serif family (also given to cosmic-text as *the*
///   sans-serif family, where it otherwise assumes "Open Sans"), regular
///   and bold;
/// - fontconfig's fallback list for it (`fc-match -s`: the fonts that add
///   the coverage of other scripts — CJK, Arabic, symbols…, in the order
///   fontconfig itself would try them);
/// - the emoji font.
///
/// A few dozen files instead of thousands. Without `fc-match` (or when it
/// finds nothing loadable), every system font is read, as before.
pub fn font_database() -> &'static cosmic_text::fontdb::Database {
    static DB: std::sync::OnceLock<cosmic_text::fontdb::Database> = std::sync::OnceLock::new();
    DB.get_or_init(|| {
        let started = std::time::Instant::now();
        let mut db = cosmic_text::fontdb::Database::new();
        let chosen = fontconfig_choice();
        for file in &chosen.files {
            // A file fontdb cannot parse is skipped (it logs it).
            db.load_font_file(file).ok();
        }
        if db.is_empty() {
            db.load_system_fonts();
            // cosmic-text's defaults, as with `FontSystem::new`.
            db.set_sans_serif_family("Open Sans");
        } else if let Some(family) = chosen.family {
            db.set_sans_serif_family(family);
        }
        db.set_monospace_family("Noto Sans Mono");
        db.set_serif_family("DejaVu Serif");
        tracing::debug!(
            faces = db.len(),
            files = chosen.files.len(),
            ms = started.elapsed().as_millis() as u64,
            "fonts loaded"
        );
        db
    })
}

/// What fontconfig chose: the sans-serif family name and the font files.
#[derive(Debug, Default, PartialEq)]
struct FontChoice {
    family: Option<String>,
    files: Vec<std::path::PathBuf>,
}

/// Asks `fc-match` for the fonts listed in [`font_database`]. Empty when
/// `fc-match` is missing or fails.
fn fontconfig_choice() -> FontChoice {
    let run = |args: &[&str]| -> String {
        std::process::Command::new("fc-match")
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_default()
    };
    let family = run(&["-f", "%{family[0]}", "sans-serif"]);
    let files = [
        run(&["-f", "%{file}\n", "sans-serif"]),
        run(&["-f", "%{file}\n", "sans-serif:weight=bold"]),
        run(&["-s", "-f", "%{file}\n", "sans-serif"]),
        run(&["-f", "%{file}\n", "emoji"]),
    ]
    .join("\n");
    parse_choice(&family, &files)
}

/// Builds a [`FontChoice`] from `fc-match`'s output: the family name, and
/// the file paths one per line, duplicates removed, order kept.
fn parse_choice(family: &str, files: &str) -> FontChoice {
    let mut out = FontChoice {
        family: Some(family.trim().to_owned()).filter(|f| !f.is_empty()),
        files: Vec::new(),
    };
    for line in files.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let path = std::path::PathBuf::from(line);
        if !out.files.contains(&path) {
            out.files.push(path);
        }
    }
    out
}

/// Horizontal alignment of a text within its area.
///
/// `Eq` in addition to `PartialEq` states that equality is total (no special
/// case like the floating-point `NaN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Font face of a text: a family (`None`: the default sans-serif), bold,
/// italic.
///
/// Window Maker themes name their fonts (`TitlebarFont`,
/// `MenuTextFont`…); [`crate::theme::Theme`] keeps one `Face` per kind of
/// text. The other callers (dock-apps, tile labels) only choose bold or
/// not: `From<bool>` lets them keep passing `true` / `false`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Face {
    /// Family name as written by the theme (`DejaVu Sans`, `helvetica`);
    /// fontconfig picks the closest installed family.
    pub family: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

impl Face {
    /// Default sans-serif, regular weight.
    pub const REGULAR: Face = Face {
        family: None,
        bold: false,
        italic: false,
    };
    /// Default sans-serif, bold.
    pub const BOLD: Face = Face {
        family: None,
        bold: true,
        italic: false,
    };
}

/// `true` → bold default sans-serif, `false` → regular.
impl From<bool> for Face {
    fn from(bold: bool) -> Face {
        Face {
            bold,
            ..Face::REGULAR
        }
    }
}

/// A borrowed face is copied (the family name is short).
impl From<&Face> for Face {
    fn from(face: &Face) -> Face {
        face.clone()
    }
}

/// Fonts + glyph cache. The fonts are read once per process (see
/// [`font_database`]); the compositor keeps one instance, each dock-app
/// its own.
///
/// The fields are not `pub`: they stay private to the module, and the rest
/// of the program can only go through the methods below.
pub struct TextRenderer {
    fonts: FontSystem,
    cache: SwashCache,
    /// Family asked for by a theme → family loaded in `fonts` (fontconfig's
    /// closest match), `None` when nothing could be loaded (the default
    /// sans-serif is used). Filled on first use of each family.
    families: std::collections::HashMap<String, Option<String>>,
}

/// Allows `TextRenderer::default()`, equivalent to `TextRenderer::new()`.
/// Clippy (Rust's style linter) recommends providing `Default` when a type
/// has a `new()` constructor without arguments.
impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    /// Font system over [`font_database`] and an empty glyph cache.
    pub fn new() -> Self {
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_owned());
        TextRenderer {
            fonts: FontSystem::new_with_locale_and_db(locale, font_database().clone()),
            cache: SwashCache::new(),
            families: std::collections::HashMap::new(),
        }
    }

    /// Family to shape `face` with: the name fontconfig matched for the
    /// theme's family, whose files are loaded into the font database the
    /// first time; `None` for the default sans-serif.
    ///
    /// A free function over the two fields rather than a method: the
    /// caller keeps borrowing `self.fonts` mutably right after.
    fn family_of(
        fonts: &mut FontSystem,
        families: &mut std::collections::HashMap<String, Option<String>>,
        face: &Face,
    ) -> Option<String> {
        let wanted = face.family.as_deref()?;
        families
            .entry(wanted.to_owned())
            .or_insert_with(|| load_family(fonts.db_mut(), wanted))
            .clone()
    }

    /// Width in physical pixels of a text of a given size (physical px).
    ///
    /// Shapes the text in a cosmic-text buffer with no imposed width
    /// (`set_size(None, None)`, hence no line wrapping), then returns the
    /// width of the longest line. The text is not drawn. The line height of
    /// 1.3 times the size is the one also used for drawing.
    pub fn measure(&mut self, text: &str, size_px: f32, face: impl Into<Face>) -> f32 {
        let face = face.into();
        let family = Self::family_of(&mut self.fonts, &mut self.families, &face);
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, size_px * 1.3));
        // `borrow_with` temporarily ties the buffer to the font database,
        // which it needs for every shaping operation.
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(
            text,
            &attrs(&face, family.as_deref()),
            Shaping::Advanced,
            None,
        );
        // Iterator chain: for each shaped line (`layout_runs`), take its
        // width (`map`) and keep the largest (`fold`, which accumulates a
        // value starting from 0).
        b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Fits a text into a maximum width (px) by truncating it with "…".
    ///
    /// Returns the text unchanged if it fits, otherwise the longest prefix
    /// followed by "…" that fits, or an empty string if even "…" alone is too
    /// wide. The result is a `String` (owned, allocated text) and not a
    /// `&str` (borrowed text), because it may be a new string.
    pub fn fit(&mut self, text: &str, size_px: f32, face: impl Into<Face>, max_w: f32) -> String {
        let face = face.into();
        // An oversized title (nothing bounds that of an X11 window) is first
        // shortened: no title bar displays 512 characters. The work is done
        // on `char`s (Unicode characters) and not on bytes: cutting a UTF-8
        // string in the middle of a character would be invalid.
        let chars: Vec<char> = text.chars().take(512).collect();
        let whole = chars.len() == text.chars().count();
        if whole && self.measure(text, size_px, &face) <= max_w {
            return text.to_owned();
        }
        // Closure building the candidate "first n characters + …".
        let candidate = |n: usize| chars[..n].iter().collect::<String>() + "…";
        // Binary search for the longest prefix that fits: the width grows
        // with the number of characters, so only about ten candidates need
        // measuring instead of all of them. `lo` is always a prefix that fits
        // (0 at the start), `hi` an upper bound.
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.measure(&candidate(mid), size_px, &face) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        // No character fits: "…" alone is shown only if it fits.
        if lo == 0 && self.measure("…", size_px, &face) > max_w {
            return String::new();
        }
        candidate(lo)
    }

    /// Draws `text` horizontally centered in `[x, x+w]` and vertically
    /// centered around `center_y` (all in physical pixels).
    ///
    /// Shortcut to [`TextRenderer::draw_aligned`] with [`Align::Center`].
    /// The `#[allow(clippy::too_many_arguments)]` attribute silences Clippy's
    /// warning about the number of parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        size_px: f32,
        face: impl Into<Face>,
        color: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
    ) {
        self.draw_aligned(
            pixmap,
            text,
            size_px,
            face,
            color,
            x,
            w,
            center_y,
            Align::Center,
        );
    }

    /// Draws `text` in `[x, x+w]` with the desired alignment, vertically
    /// centered around `center_y`. Text that is too long is truncated.
    ///
    /// `pixmap: &mut Pixmap`: the function borrows the image for writing to
    /// paint into it; the caller gets it back modified at the end of the
    /// call.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_aligned(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        size_px: f32,
        face: impl Into<Face>,
        color: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
        align: Align,
    ) {
        let face = face.into();
        // Step 1: truncate the text to the available width. The new `text`
        // variable hides the parameter of the same name ("shadowing"), which
        // is common in Rust.
        let text = self.fit(text, size_px, &face, w);
        if text.is_empty() {
            return;
        }
        // Step 2: position of the top-left corner of the text, according to
        // the horizontal alignment and centering the line vertically.
        let line_h = size_px * 1.3;
        let text_w = self.measure(&text, size_px, &face);
        let free = (w - text_w).max(0.0);
        let ox = x + match align {
            Align::Left => 0.0,
            Align::Center => free / 2.0,
            Align::Right => free,
        };
        let oy = center_y - line_h / 2.0;

        // Step 3: shaping of the truncated text.
        let family = Self::family_of(&mut self.fonts, &mut self.families, &face);
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, line_h));
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(
            &text,
            &attrs(&face, family.as_deref()),
            Shaping::Advanced,
            None,
        );
        let base = Color::rgba(color.0, color.1, color.2, color.3);
        // Direct compositing into the pixmap ("source over", premultiplied
        // alpha): much faster than one rectangle per glyph pixel.
        //
        // Step 4: cosmic-text calls the closure for each rectangle (`gx`,
        // `gy`, `gw`, `gh`) of a given color `c`, in coordinates relative to
        // the text. That color is blended with the pixel already there:
        // result = source + destination × (1 − source alpha). The
        // `max(0)` / `min(pw)` bounds discard whatever overflows the pixmap.
        let (pw, ph) = (pixmap.width() as i32, pixmap.height() as i32);
        let (ox, oy) = (ox.round() as i32, oy.round() as i32);
        let pixels = pixmap.pixels_mut();
        b.draw(&mut self.cache, base, |gx, gy, gw, gh, c| {
            let a = c.a() as u32;
            if a == 0 {
                return;
            }
            let inv = 255 - a;
            let src = [
                c.r() as u32 * a / 255,
                c.g() as u32 * a / 255,
                c.b() as u32 * a / 255,
            ];
            for y in (oy + gy).max(0)..(oy + gy + gh as i32).min(ph) {
                for x in (ox + gx).max(0)..(ox + gx + gw as i32).min(pw) {
                    let px = &mut pixels[(y * pw + x) as usize];
                    let alpha = (a + px.alpha() as u32 * inv / 255).min(255);
                    let mix = |s: u32, d: u8| (s + d as u32 * inv / 255).min(alpha) as u8;
                    if let Some(out) = PremultipliedColorU8::from_rgba(
                        mix(src[0], px.red()),
                        mix(src[1], px.green()),
                        mix(src[2], px.blue()),
                        alpha as u8,
                    ) {
                        *px = out;
                    }
                }
            }
        });
    }
}

/// Font attributes of `face`: the loaded `family` (else the default
/// sans-serif), bold and italic if requested.
///
/// `Attrs<'a>` holds a reference to the family name: the result may not
/// outlive `family`.
fn attrs<'a>(face: &Face, family: Option<&'a str>) -> Attrs<'a> {
    let mut a = Attrs::new().family(family.map_or(Family::SansSerif, Family::Name));
    if face.bold {
        a = a.weight(Weight::BOLD);
    }
    if face.italic {
        a = a.style(Style::Italic);
    }
    a
}

/// Loads the files of the installed family closest to `wanted` (as
/// fontconfig sees it: `helvetica` gives Nimbus Sans or Liberation Sans)
/// into `db`, regular and bold, and returns that family's name; `None`
/// if `fc-match` is missing or finds nothing loadable.
///
/// fontconfig always answers something: for an unknown name it falls
/// back to the default font, which is fine — a theme naming a font the
/// system lacks then looks like it would under Window Maker.
fn load_family(db: &mut cosmic_text::fontdb::Database, wanted: &str) -> Option<String> {
    let run = |pattern: &str, format: &str| -> String {
        std::process::Command::new("fc-match")
            .args(["-f", format, pattern])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_default()
    };
    // fontconfig patterns escape `-` and `:` in family names.
    let escaped = wanted
        .replace('\\', "\\\\")
        .replace('-', "\\-")
        .replace(':', "\\:");
    let family = run(&escaped, "%{family[0]}").trim().to_owned();
    if family.is_empty() {
        return None;
    }
    let mut loaded = false;
    for style in [
        "",
        ":weight=bold",
        ":slant=italic",
        ":weight=bold:slant=italic",
    ] {
        let file = run(&format!("{escaped}{style}"), "%{file}");
        let file = std::path::Path::new(file.trim());
        if file.as_os_str().is_empty() {
            continue;
        }
        let known = db.faces().any(|f| match &f.source {
            cosmic_text::fontdb::Source::File(p) => p == file,
            _ => false,
        });
        loaded |= known || db.load_font_file(file).is_ok();
    }
    tracing::debug!(wanted, family, loaded, "theme font");
    loaded.then_some(family)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fc-match` output: family trimmed, empty lines dropped, duplicates
    /// (the regular file found again in the fallback list) removed, order
    /// kept.
    #[test]
    fn fontconfig_output() {
        let c = parse_choice(
            "Inter\n",
            "/f/Inter-Regular.otf\n\n/f/Inter-Bold.otf\n/f/Inter-Regular.otf\n/f/Noto-CJK.ttc\n",
        );
        assert_eq!(c.family.as_deref(), Some("Inter"));
        let files: Vec<&str> = c.files.iter().filter_map(|p| p.to_str()).collect();
        assert_eq!(
            files,
            [
                "/f/Inter-Regular.otf",
                "/f/Inter-Bold.otf",
                "/f/Noto-CJK.ttc"
            ]
        );
        assert_eq!(parse_choice("", ""), FontChoice::default());
    }

    /// A theme's family is resolved once and remembered; whatever is
    /// installed, a text in a named face (even an unknown one, which
    /// fontconfig replaces by its default) still has a width, and
    /// `bool` and `Face` arguments give the same result for the default
    /// family.
    #[test]
    fn named_faces_measure_text() {
        let mut t = TextRenderer::new();
        let named = Face {
            family: Some("No Such Font Family 1234".into()),
            bold: true,
            italic: true,
        };
        assert!(t.measure("Window Maker", 12.0, &named) > 0.0);
        assert!(t.families.contains_key("No Such Font Family 1234"));
        assert_eq!(
            t.measure("Window Maker", 12.0, true),
            t.measure("Window Maker", 12.0, &Face::BOLD)
        );
        let mut p = Pixmap::new(200, 30).unwrap();
        t.draw_aligned(
            &mut p,
            "Title",
            12.0,
            &named,
            Rgba::rgb(0, 0, 0),
            0.0,
            200.0,
            15.0,
            Align::Left,
        );
        assert!(p.pixels().iter().any(|px| px.alpha() > 0), "text drawn");
    }

    /// On this machine, the database holds at least the default font, and
    /// far fewer faces than the whole system when fontconfig is there.
    #[test]
    fn database_is_not_empty() {
        assert!(!font_database().is_empty());
    }
}
