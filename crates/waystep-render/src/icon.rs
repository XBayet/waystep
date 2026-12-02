// SPDX-License-Identifier: GPL-3.0-or-later
//! Icon loading: freedesktop theme name or file path, SVG (resvg), PNG or
//! XPM (the text icons of X11), rendered directly at the desired physical
//! size.
//!
//! # Role in the whole
//!
//! The compositor keeps an [`IconFinder`] (built with the icon theme from
//! the configuration) and uses it for dock tiles, appicons and the
//! distribution logo. A Wayland application identifies itself by its
//! `app_id` (for example `org.mozilla.firefox`); an icon name is derived
//! from it through its `.desktop` file (the freedesktop standard file that
//! describes installed applications), then that name is looked up in the
//! installed icon themes.
//!
//! Icons are rasterized at the final physical size (logical size × output
//! scale): an SVG stays sharp in 4K, a PNG is resampled only once.
//!
//! # Rust notions met here
//!
//! - **`Option` and the `?` operator**: most functions return
//!   `Option<...>` (an icon may be missing or unreadable). Written after an
//!   expression, `?` immediately returns `None` to the caller if the value
//!   is absent, and otherwise extracts the value. On a `Result` (success or
//!   error), `.ok()` first turns it into an `Option`, dropping the error
//!   details.
//! - **Chained iterators**: `iter().find_map(...)`, `chain`, `filter`,
//!   `map`, `collect` describe list processing without an explicit loop;
//!   nothing is computed before the final step (`collect`, `find_map`…), and
//!   `find_map` stops at the first result found.
//! - **`Path` / `PathBuf`**: like `&str` / `String`, one is a borrowed path,
//!   the other an owned, modifiable path.

use std::path::{Path, PathBuf};

use resvg::{
    tiny_skia::{Pixmap, PremultipliedColorU8},
    usvg,
};

/// Themes tried after the user's one. `freedesktop-icons` follows inherited
/// themes by itself, then `hicolor` and `/usr/share/pixmaps`.
const FALLBACK_THEMES: [&str; 3] = ["Adwaita", "breeze", "hicolor"];

/// Icon lookup in an ordered list of themes.
///
/// The fields are private: an `IconFinder` can only be built through
/// [`IconFinder::new`], which guarantees a list without duplicates. The
/// compositor builds a new one when the icon theme changes in the
/// configuration.
#[derive(Debug, Clone)]
pub struct IconFinder {
    themes: Vec<String>,
    /// `applications/` directories where `.desktop` files are looked up.
    app_dirs: Vec<PathBuf>,
}

/// Lookup with the fallback themes only.
impl Default for IconFinder {
    fn default() -> Self {
        Self::new(None)
    }
}

impl IconFinder {
    /// `preferred`: the user's theme, tried first.
    ///
    /// The `applications/` directories are read from the environment once
    /// and for all, at construction time.
    pub fn new(preferred: Option<&str>) -> Self {
        // Preferred theme then fallback themes, skipping empty names and
        // duplicates. `Option::into_iter` yields zero or one element, which
        // allows chaining (`chain`) the option with the array.
        let mut themes: Vec<String> = Vec::new();
        for t in preferred.into_iter().chain(FALLBACK_THEMES.iter().copied()) {
            if !t.is_empty() && !themes.iter().any(|x| x == t) {
                themes.push(t.to_owned());
            }
        }
        IconFinder {
            themes,
            app_dirs: xdg_application_dirs(),
        }
    }

    /// Replaces the `applications/` directories (tests).
    ///
    /// Takes `self` by value (`mut self`) and returns it modified: this
    /// allows chaining `IconFinder::new(None).with_app_dirs(...)`.
    pub fn with_app_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.app_dirs = dirs;
        self
    }

    /// Resolves an icon name (or an absolute path) to a file.
    ///
    /// An absolute path is taken as is if it exists (the size is then
    /// ignored). Otherwise each theme is queried in order through the
    /// `freedesktop-icons` library, and the first file found wins.
    pub fn find(&self, name: &str, size_px: u32) -> Option<PathBuf> {
        let path = Path::new(name);
        if path.is_absolute() {
            return path.exists().then(|| path.to_owned());
        }
        // Closest available size; an SVG fits them all.
        let size = size_px.clamp(16, 512) as u16;
        self.themes.iter().find_map(|theme| {
            freedesktop_icons::lookup(name)
                .with_theme(theme)
                .with_size(size)
                .with_cache()
                .find()
        })
    }

    /// Loads an icon and fits it into a square of `size_px` pixels.
    ///
    /// The longest side measures `size_px`; a non-square icon is not padded.
    /// The format is chosen from the extension: SVG (possibly compressed,
    /// `.svgz`), PNG or XPM. A file that is found but unreadable is reported
    /// in the log (`tracing::warn!`, a logging macro) and gives `None`.
    pub fn load(&self, name: &str, size_px: u32) -> Option<Pixmap> {
        let path = self.find(name, size_px)?;
        let result = match path.extension().and_then(|e| e.to_str()) {
            Some("svg") | Some("svgz") => load_svg(&path, size_px),
            Some("xpm") => load_xpm(&path, size_px),
            _ => load_raster(&path, size_px),
        };
        if result.is_none() {
            tracing::warn!(icon = %path.display(), "unreadable icon");
        }
        result
    }

    /// Icon of an application from its Wayland `app_id` or the name of its
    /// program: first the `Icon=` line of its `.desktop` file, then variants
    /// of the name (`org.mozilla.firefox` → `firefox`).
    ///
    /// The first candidate that loads is kept; `None` if none loads, in
    /// which case the caller displays the initials ([`initials`]).
    pub fn load_for_app(&self, app_id: &str, size_px: u32) -> Option<Pixmap> {
        app_icon_candidates(app_id, &self.app_dirs)
            .iter()
            .find_map(|name| self.load(name, size_px))
    }
}

/// `$XDG_DATA_HOME/applications` then each `$XDG_DATA_DIRS/applications`.
///
/// Applies the defaults of the XDG Base Directory specification when the
/// variables are missing: `~/.local/share` and
/// `/usr/local/share:/usr/share`. A relative `XDG_DATA_HOME` is ignored, as
/// the specification requires.
fn xdg_application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    home.into_iter()
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .map(|d| d.join("applications"))
        .collect()
}

/// `Icon=` value of the `[Desktop Entry]` section of a `.desktop` file.
///
/// Parses line by line while tracking the current section: `Icon` lines of
/// other sections (`[Desktop Action …]` actions) are ignored. Spaces are
/// tolerated around the `=`, a key that merely starts with `Icon`
/// (`IconTheme`, for example) is not taken, and an empty value gives
/// `None`.
fn desktop_icon(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry {
            if let Some(value) = line.strip_prefix("Icon") {
                let value = value.trim_start();
                if let Some(value) = value.strip_prefix('=') {
                    let value = value.trim();
                    return (!value.is_empty()).then(|| value.to_owned());
                }
            }
        }
    }
    None
}

/// Icon names to try for an application, from the most reliable to the
/// vaguest.
///
/// Order: `Icon=` of the `<app_id>.desktop` files (as is, then lowercased),
/// then the `app_id` itself, lowercased, and finally its last segment after
/// the last dot. If the `app_id` is a program path, only the file name is
/// kept. Duplicates are dropped.
fn app_icon_candidates(app_id: &str, app_dirs: &[PathBuf]) -> Vec<String> {
    let base = app_id.rsplit('/').next().unwrap_or(app_id);
    let lower = base.to_lowercase();
    let last = base.rsplit('.').next().unwrap_or(base).to_lowercase();
    let mut out: Vec<String> = Vec::new();
    // Closure that modifies `out`: it borrows the vector mutably for as long
    // as it exists (hence `let mut push`). Rust checks that `out` is not
    // accessed any other way meanwhile; it is only read again at the end.
    let mut push = |s: String| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    for stem in [base, lower.as_str()] {
        for dir in app_dirs {
            if let Ok(text) = std::fs::read_to_string(dir.join(format!("{stem}.desktop"))) {
                if let Some(icon) = desktop_icon(&text) {
                    push(icon);
                }
            }
        }
    }
    push(base.to_owned());
    push(lower.clone());
    push(last);
    out
}

/// Resolves an icon name with the default themes.
///
/// Shortcut for code that has no [`IconFinder`] at hand; it builds one at
/// every call.
pub fn find(name: &str, size_px: u32) -> Option<PathBuf> {
    IconFinder::default().find(name, size_px)
}

/// Loads an icon with the default themes (used by the `preview` example and
/// the tests).
pub fn load(name: &str, size_px: u32) -> Option<Pixmap> {
    IconFinder::default().load(name, size_px)
}

/// Rasterizes an SVG at the desired size: the factor `k` that brings the
/// drawing's longest side to `size_px` is computed, then resvg draws
/// directly at that scale (no loss of sharpness).
fn load_svg(path: &Path, size_px: u32) -> Option<Pixmap> {
    svg_at(&read_capped(path, Bounds::ICON.file)?, size_px)
}

/// Rasterizes SVG `data` so that its longest side measures `size_px`.
///
/// Split from `load_svg` so that [`open_image`] can reuse the rendering
/// for `.svg` files without re-reading them.
fn svg_at(data: &[u8], size_px: u32) -> Option<Pixmap> {
    let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
    let ts = tree.size();
    let k = size_px as f32 / ts.width().max(ts.height());
    let (w, h) = (
        (ts.width() * k).round().max(1.0) as u32,
        (ts.height() * k).round().max(1.0) as u32,
    );
    if !Bounds::ICON.fits(w, h) {
        return None;
    }
    let mut p = Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(k, k),
        &mut p.as_mut(),
    );
    Some(p)
}

/// Brings a pixmap to the desired `size_px` (bicubic resampling); the
/// longest side measures `size_px` in the end.
fn scale_to(src: Pixmap, size_px: u32) -> Option<Pixmap> {
    if src.width().max(src.height()) == size_px {
        return Some(src);
    }
    let k = size_px as f32 / src.width().max(src.height()) as f32;
    let (w, h) = (
        (src.width() as f32 * k).round().max(1.0) as u32,
        (src.height() as f32 * k).round().max(1.0) as u32,
    );
    let mut dst = Pixmap::new(w, h)?;
    let paint = resvg::tiny_skia::PixmapPaint {
        quality: resvg::tiny_skia::FilterQuality::Bicubic,
        ..Default::default()
    };
    dst.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        resvg::tiny_skia::Transform::from_scale(k, k),
        None,
    );
    Some(dst)
}

/// Loads a PNG and scales it if its longest side does not already measure
/// `size_px`.
fn load_raster(path: &Path, size_px: u32) -> Option<Pixmap> {
    let data = read_capped(path, Bounds::ICON.file)?;
    scale_to(png_bounded(&data, Bounds::ICON)?, size_px)
}

/// Limits on an image read from a file.
///
/// The files come from third parties — the icon of a `.desktop` entry
/// (exported by a sandboxed application), a theme pack, a shared
/// wallpaper — and a header is a claim, not a guarantee: without bounds a
/// `100000×100000` PNG would have the decoder allocate ~40 GiB before
/// writing a single pixel (a "decompression bomb"), and a multi-gigabyte
/// "icon" would be read whole into memory.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    /// Longest side, in pixels.
    pub dim: u32,
    /// Most pixels (width × height).
    pub pixels: u64,
    /// Largest file, in bytes.
    pub file: u64,
}

impl Bounds {
    /// Icons (dock, menus, appicons): drawn at 64 pt, 192 px at most at
    /// scale 3; the largest themed icons are 1024 px. 4096 px and 16
    /// Mpixels (64 MiB of RGBA) leave a wide margin while keeping a hostile
    /// icon cheap — icons are decoded on the compositor's main thread.
    pub const ICON: Bounds = Bounds {
        dim: 4096,
        pixels: 16 << 20,
        file: 16 << 20,
    };
    /// Wallpapers and theme textures: an 8K photo is 33 Mpixels; 64
    /// Mpixels (256 MiB of RGBA) and 16384 px per side cover it, and a
    /// 128 MiB file covers an uncompressed 8K PNG.
    pub const IMAGE: Bounds = Bounds {
        dim: 16_384,
        pixels: 64 << 20,
        file: 128 << 20,
    };

    /// Whether a `w`×`h` image fits.
    fn fits(self, w: u32, h: u32) -> bool {
        w <= self.dim && h <= self.dim && u64::from(w) * u64::from(h) <= self.pixels
    }
}

/// The bytes of `path`, `None` when it cannot be read or is larger than
/// `max` bytes (checked on the file's size before reading, and again on
/// what is read, in case the file grows meanwhile).
fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > max {
        return None;
    }
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max).then_some(data)
}

/// Dimensions declared in a PNG header (signature + IHDR chunk), without
/// decoding the image. `None` when the data is not a PNG.
fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[0..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    Some((
        u32::from_be_bytes(data[16..20].try_into().ok()?),
        u32::from_be_bytes(data[20..24].try_into().ok()?),
    ))
}

/// A PNG decoded by tiny-skia, after a check of the dimensions it
/// declares: a bomb header is refused before any allocation.
fn png_bounded(data: &[u8], bounds: Bounds) -> Option<Pixmap> {
    let (w, h) = png_dimensions(data)?;
    if !bounds.fits(w, h) {
        return None;
    }
    Pixmap::decode_png(data).ok()
}

/// Loads an XPM3 (text bitmap icon, common in X11 and in dockapps) and
/// scales it like the other bitmaps.
fn load_xpm(path: &Path, size_px: u32) -> Option<Pixmap> {
    let text = String::from_utf8(read_capped(path, Bounds::ICON.file)?).ok()?;
    scale_to(parse_xpm(&text)?, size_px)
}

/// XPM color: `None` (transparent), `#RGB`/`#RRGGBB` or a short common color
/// name; unknown → opaque black.
fn xpm_color(v: &str) -> resvg::tiny_skia::Color {
    use resvg::tiny_skia::Color;
    if v.eq_ignore_ascii_case("none") {
        return Color::TRANSPARENT;
    }
    if let Some(hex) = v.strip_prefix('#') {
        let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
        return match hex.len() {
            6 => Color::from_rgba8(pair(0), pair(2), pair(4), 255),
            3 => {
                let d = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).unwrap_or(0) * 17;
                Color::from_rgba8(d(0), d(1), d(2), 255)
            }
            _ => Color::BLACK,
        };
    }
    let (r, g, b) = match v.to_ascii_lowercase().as_str() {
        "white" => (255, 255, 255),
        "black" => (0, 0, 0),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "magenta" => (255, 0, 255),
        "cyan" => (0, 255, 255),
        "gray" | "grey" => (128, 128, 128),
        "orange" => (255, 165, 0),
        "purple" => (128, 0, 128),
        "brown" => (165, 42, 42),
        _ => (0, 0, 0),
    };
    Color::from_rgba8(r, g, b, 255)
}

/// Decodes an XPM3: a string `"w h n cpp"` (dimensions, colors, characters
/// per pixel), `n` color definitions (`a c #FF0000`, `<space> c None`), then
/// `h` rows of `w × cpp` characters.
pub fn parse_xpm(text: &str) -> Option<Pixmap> {
    // Strings of the file: between double quotes; comments and C
    // declarations are ignored.
    let strings: Vec<&str> = text
        .lines()
        .filter_map(|l| {
            let a = l.find('"')? + 1;
            let b = l[a..].find('"')? + a;
            Some(&l[a..b])
        })
        .collect();
    let mut it = strings.iter();
    let dims: Vec<&str> = it.next()?.split_whitespace().collect();
    let (w, h, ncolors, cpp) = (
        dims.first()?.parse::<usize>().ok()?,
        dims.get(1)?.parse::<usize>().ok()?,
        dims.get(2)?.parse::<usize>().ok()?,
        dims.get(3)?.parse::<usize>().ok()?,
    );
    // The numbers come from the file, which may be hostile (an icon of a
    // third-party .desktop, a theme pack): the palette length and the
    // characters-per-pixel are bounded, so that a huge `ncolors` cannot
    // turn `with_capacity` into an allocation the machine cannot honor.
    // `checked_mul`: two huge sides could otherwise wrap around to a small
    // product (and panic in a debug build).
    let pixels = w.checked_mul(h)?;
    if w == 0 || h == 0 || cpp == 0 || cpp > 8 || ncolors > 65_536 || pixels > 4_194_304 {
        return None;
    }
    // Palette: sequence of `cpp` characters → color.
    let mut palette: Vec<(String, resvg::tiny_skia::Color)> = Vec::with_capacity(ncolors);
    for _ in 0..ncolors {
        let line = it.next()?;
        let chars = line.get(..cpp)?.to_owned();
        // After the characters: key/value pairs; the color follows the `c`
        // key (the `s`, `m`, `g`… keys name the color or give variants of
        // it).
        let mut color = resvg::tiny_skia::Color::BLACK;
        let mut fields = line.get(cpp..)?.split_whitespace();
        while let Some(k) = fields.next() {
            if k.eq_ignore_ascii_case("c") {
                if let Some(v) = fields.next() {
                    color = xpm_color(v);
                }
                break;
            }
        }
        palette.push((chars, color));
    }
    let mut p = Pixmap::new(w as u32, h as u32)?;
    for (y, row) in (0..h).zip(it) {
        for x in 0..w {
            let chars = row.get(x * cpp..(x + 1) * cpp)?;
            let c = palette
                .iter()
                .find(|(ch, _)| ch == chars)
                .map_or(resvg::tiny_skia::Color::TRANSPARENT, |(_, c)| *c);
            p.pixels_mut()[y * w + x] = c.to_color_u8().premultiply();
        }
    }
    Some(p)
}

/// Rescales a pixmap to `px × px` by nearest-neighbor sampling.
///
/// Used when the only icon available comes from the application itself
/// (`emulate-app-icon`: `_NET_WM_ICON` arrives at whatever size the
/// application chose) instead of an icon file already rendered at the
/// right size. Nearest neighbor: each destination pixel copies the color
/// of the closest source pixel — quick, and correct for a 64-px tile.
///
/// The pixels are premultiplied RGBA (tiny-skia's format): the red, green
/// and blue channels are already multiplied by the alpha, which the plain
/// copy keeps consistent, and a fully transparent pixel stays irrelevant.
pub fn scaled(src: &Pixmap, px: u32) -> Pixmap {
    // Degenerate requests: an empty source or a zero target gives the
    // source back instead of dividing by zero below.
    if src.width() == 0 || src.height() == 0 || px == 0 {
        return src.clone();
    }
    if src.width() == px && src.height() == px {
        return src.clone();
    }
    let mut out = Pixmap::new(px, px).expect("the target size is not zero");
    // The product is computed in `u64` (`as u64` widens the integers, which
    // a 32-bit multiply could not hold for large icons), then clamped to a
    // valid source column/row.
    let (w64, h64) = (u64::from(src.width()), u64::from(src.height()));
    for (oy, row) in out.pixels_mut().chunks_exact_mut(px as usize).enumerate() {
        let sy = ((oy as u64 * h64 / u64::from(px)) as u32).min(src.height() - 1);
        for (ox, out_px) in row.iter_mut().enumerate() {
            let sx = ((ox as u64 * w64 / u64::from(px)) as u32).min(src.width() - 1);
            *out_px = src
                .pixel(sx, sy)
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
    out
}

/// Decodes an image file at its natural size, whatever the format.
///
/// One function for every format Waystep understands, whatever the file's
/// extension:
///
/// - **XPM** (a text format): read as a string, decoded by
///   [`parse_xpm`];
/// - **SVG**: rasterized by resvg at its intrinsic size;
/// - **PNG**: tiny-skia's own loader (already premultiplied);
/// - **the other formats** (JPEG, TIFF…): the `image` crate, which
///   recognizes every format compiled into its features. Its pixels come
///   out as plain RGBA; they are converted to tiny-skia's premultiplied
///   form here (each channel multiplied by the alpha, exactly what
///   `emulate-app-icon` does on `_NET_WM_ICON`).
pub fn open_image(path: &Path) -> Option<Pixmap> {
    // One bounded read; every decoder below works on these bytes.
    let data = read_capped(path, Bounds::IMAGE.file)?;
    let bounds = Bounds::IMAGE;
    // XPM first. A JPEG read as text just fails (not valid UTF-8), which
    // falls through to the binary decoders below — the same order as
    // `wmtheme.rs` for the textures of Window Maker themes.
    if let Ok(text) = std::str::from_utf8(&data) {
        if let Some(p) = parse_xpm(text) {
            return Some(p);
        }
    }
    // Vector format, rendered at its own size (the callers scale later —
    // `cover` for the backdrops).
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
    {
        let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).ok()?;
        let ts = tree.size();
        let w = ts.width().round().max(1.0) as u32;
        let h = ts.height().round().max(1.0) as u32;
        // A declared size is a claim, not a guarantee.
        if !bounds.fits(w, h) {
            return None;
        }
        let mut p = Pixmap::new(w, h)?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::identity(),
            &mut p.as_mut(),
        );
        return Some(p);
    }
    // PNG without a detour through the `image` crate (dimensions checked
    // first, see [`png_bounded`]).
    if let Some((w, h)) = png_dimensions(&data) {
        if !bounds.fits(w, h) {
            return None;
        }
        if let Ok(p) = Pixmap::decode_png(&data) {
            return Some(p);
        }
        // A PNG tiny-skia cannot read: the `image` crate below may.
    }
    // Binary formats compiled into the `image` crate (JPEG, TIFF…), with
    // the same limits as the PNG path.
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&data[..]))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(bounds.dim);
    limits.max_image_height = Some(bounds.dim);
    limits.max_alloc = Some(bounds.pixels * 4);
    reader.limits(limits);
    let img = reader.decode().ok()?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    let mut out = Pixmap::new(w, h)?;
    for (out_px, p) in out.pixels_mut().iter_mut().zip(img.pixels()) {
        // Premultiply RGB by A: each channel of the final color is worth
        // `color × alpha / 255`, rounded to the nearest (the `+127`).
        let a = u16::from(p[3]);
        let premul = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
        *out_px = PremultipliedColorU8::from_rgba(premul(p[0]), premul(p[1]), premul(p[2]), p[3])
            .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
    Some(out)
}

/// Scales `src` to fill `w × h`, then crops what overflows (the "cover"
/// mode of `wmsetbg` / CSS).
///
/// How it works: with `sw × sh` the source and `w × h` the target, the
/// factor `k = max(w/sw, h/sh)` is the smallest one that leaves no hole
/// in either direction; the scaled drawing `sw·k × sh·k` is therefore at
/// least as big as the target on both sides, and the crop keeps its
/// center. In integer arithmetic (like [`scaled`], to never lose a pixel
/// of a huge wallpaper): the scaled sides are `max(w, sw·h/sh)` and
/// `max(h, sh·w/sw)`, each ≥ the target side by construction.
///
/// Nearest-neighbor sampling: the wallpaper is requested exactly once at
/// the output's physical size, no intermediate resampling happens, and
/// photographic content — unlike icons — suffers little from it.
/// `None` only for a degenerate request (empty source, zero target).
pub fn cover(src: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    if src.width() == 0 || src.height() == 0 || w == 0 || h == 0 {
        return None;
    }
    let (sw, sh) = (u64::from(src.width()), u64::from(src.height()));
    let (rw, rh) = (u64::from(w), u64::from(h));
    // Dimensions after scaling at factor k (deduced above). `sw · rh / sh`
    // is `sw` times the vertical ratio: if it exceeds `w`, the vertical
    // one is the constraining ratio and the other side crops.
    let sw2 = rw.max(sw * rh / sh);
    let sh2 = rh.max(sh * rw / sw);
    // Start of the visible window, so that the crop is centered.
    let (ox, oy) = ((sw2 - rw) / 2, (sh2 - rh) / 2);
    let mut out = Pixmap::new(w, h)?;
    for (y, row) in out.pixels_mut().chunks_exact_mut(w as usize).enumerate() {
        let sy = ((oy + y as u64) * sh / sh2).min(sh - 1) as u32;
        for (x, out_px) in row.iter_mut().enumerate() {
            let sx = ((ox + x as u64) * sw / sw2).min(sw - 1) as u32;
            *out_px = src
                .pixel(sx, sy)
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
    Some(out)
}

/// Fallback initials for an application without an icon ("foot" → "Fo").
///
/// Keeps the last segment of the name (after `/` then after `.`), its first
/// two alphanumeric characters, the first one uppercased; "?" if there are
/// none. `format!` builds a `String` like `printf`.
pub fn initials(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    let base = base.rsplit('.').next().unwrap_or(base);
    let mut chars = base.chars().filter(|c| c.is_alphanumeric());
    // Patterns on a pair of `Option`s: two characters, only one, or none
    // (`_` covers the remaining cases).
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b),
        (Some(a), None) => a.to_uppercase().to_string(),
        _ => "?".to_owned(),
    }
}

// Tests: initials, SVG rendering, `.desktop` parsing and the order of
// candidates and themes. They do not query the system icon themes, which
// vary from one machine to another; the needed files are created in a
// temporary directory.
#[cfg(test)]
mod tests {
    use super::*;

    /// Temporary directory specific to this test and this process, so that
    /// parallel runs do not get in each other's way.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("waystep-icon-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A hostile XPM header (`ncolors` huge) is refused instead of asking
    /// `with_capacity` for an allocation the machine cannot honor.
    #[test]
    fn xpm_with_hostile_palette_is_refused() {
        // `parse_xpm` only reads the quoted strings of each line: the
        // header itself must arrive quoted.
        assert!(parse_xpm(r#""1 1 4294967295 1""#).is_none());
        assert!(parse_xpm(r#""1 1 1000000000 1""#).is_none());
        // Same for a characters-per-pixel beyond what any icon uses.
        assert!(parse_xpm(r#""1 1 1 1000""#).is_none());
        // A small, honest header parses.
        let ok = concat!(r#""1 1 1 1""#, "\n", r#""a c #FF0000""#, "\n", r#""a""#);
        assert!(parse_xpm(ok).is_some());
    }

    /// An SVG (or PNG) claiming enormous dimensions is refused before any
    /// allocation: the declared size is a claim, not a guarantee.
    #[test]
    fn oversized_svg_is_refused() {
        let dir = temp_dir("bomb");
        let svg = dir.join("bomb.svg");
        std::fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="65535" height="65535"></svg>"#,
        )
        .unwrap();
        assert!(open_image(&svg).is_none());
        // A reasonable SVG still renders.
        let ok = dir.join("ok.svg");
        std::fs::write(
            &ok,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#,
        )
        .unwrap();
        assert!(open_image(&ok).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A PNG header claiming 100000×100000 is refused without decoding
    /// (a real one would ask ~40 GiB); the file cap refuses a file larger
    /// than the bound before reading it.
    #[test]
    fn png_bomb_and_big_file_are_refused() {
        let dir = temp_dir("pngbomb");
        // Signature + IHDR header with absurd dimensions; no pixel data.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&100_000u32.to_be_bytes());
        png.extend_from_slice(&100_000u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let bomb = dir.join("bomb.png");
        std::fs::write(&bomb, &png).unwrap();
        assert!(open_image(&bomb).is_none());
        assert!(load_raster(&bomb, 64).is_none());
        // An icon above the icon bounds but within the wallpaper ones.
        assert!(!Bounds::ICON.fits(8192, 8192));
        assert!(Bounds::IMAGE.fits(7680, 4320));
        // File cap.
        let big = dir.join("big.xpm");
        std::fs::write(&big, vec![b' '; 1024]).unwrap();
        assert!(read_capped(&big, 1023).is_none());
        assert_eq!(read_capped(&big, 1024).map(|d| d.len()), Some(1024));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two huge XPM sides whose product wraps around `usize` are refused.
    #[test]
    fn xpm_wrapping_size_is_refused() {
        let wrap = format!("\"{} 4 1 1\"", (1usize << 62) + 2);
        assert!(parse_xpm(&wrap).is_none());
    }

    #[test]
    fn scaled_nearest_neighbor() {
        // A 2 × 1 image: an opaque red pixel then a transparent one.
        let mut src = Pixmap::new(2, 1).unwrap();
        src.pixels_mut()[0] = PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        src.pixels_mut()[1] = PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap();
        // Scaled to 2 × 2: the opaque pixel covers the left column.
        let out = super::scaled(&src, 2);
        assert_eq!((out.width(), out.height()), (2, 2));
        for (x, expected_red) in [(0, 255), (1, 0)] {
            let c = out.pixel(x, 0).unwrap();
            assert_eq!(c.red(), expected_red);
            assert_eq!(c.alpha(), if expected_red == 255 { 255 } else { 0 });
        }
        // A zero target hands the source back untouched.
        assert_eq!(super::scaled(&src, 0).width(), 2);
    }

    /// `cover` scales to the largest side and centers the crop: a 2×2
    /// gradient filled into 4×2 keeps its center row, duplicated
    /// horizontally to fill.
    #[test]
    fn cover_fills_then_crops_centered() {
        // Rows: top red, bottom blue.
        let mut src = Pixmap::new(2, 2).unwrap();
        for x in 0..2 {
            src.pixels_mut()[x] = PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
            src.pixels_mut()[2 + x] = PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        }
        let out = cover(&src, 4, 2).unwrap();
        assert_eq!((out.width(), out.height()), (4, 2));
        // The ratio 2 × 2 into 4 × 2 scales k = 2; the scaled drawing is
        // 4 × 4, the centered crop dropped one row on top and one below:
        // both output rows sample the middle of each source row.
        for y in [0, 1] {
            let expected = if y == 0 { 255 } else { 0 }; // red then blue.
            for x in 0..4 {
                let c = out.pixel(x, y).unwrap();
                assert_eq!(c.red(), expected, "x={x} y={y}");
                assert_eq!(c.blue(), 255 - expected, "x={x} y={y}");
                assert_eq!(c.alpha(), 255, "x={x} y={y}");
            }
        }
        // Degenerate request: no crash, a `None` returned (an empty pixmap
        // cannot even be built by tiny-skia, hence `0 × 0`).
        assert!(cover(&src, 0, 2).is_none());
    }

    /// `open_image` reads every format compiled in: PNG (tiny_skia) and
    /// XPM (our reader) on files written by the test itself.
    #[test]
    fn open_image_reads_png_and_xpm() {
        let dir = temp_dir("open");
        // 2 × 1 PNG: red then blue, written by tiny-skia's own encoder.
        let mut src = Pixmap::new(2, 1).unwrap();
        src.pixels_mut()[0] = PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        src.pixels_mut()[1] = PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        let png = dir.join("w.png");
        src.save_png(&png).unwrap();
        let p = open_image(&png).unwrap();
        assert_eq!(p.pixel(0, 0).unwrap().red(), 255);
        assert_eq!(p.pixel(1, 0).unwrap().blue(), 255);
        // A minimal XPM, extension aside.
        let xpm = dir.join("w.icon");
        std::fs::write(
            &xpm,
            concat!(
                "/* XPM */\n",
                "static char *t = {\n",
                "\"1 1 1 1\",\n",
                "\"r c #FF0000\",\n",
                "\"r\"};\n"
            ),
        )
        .unwrap();
        let p = open_image(&xpm).unwrap();
        assert_eq!(p.pixel(0, 0).unwrap().red(), 255);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn initials_fallback() {
        assert_eq!(initials("foot"), "Fo");
        assert_eq!(initials("/usr/bin/x"), "X");
        assert_eq!(initials("org.mozilla.firefox"), "Fi");
        assert_eq!(initials("--"), "?");
    }

    /// A 16 × 16 SVG requested at 96 px is rendered at 96 × 96 (not enlarged
    /// after the fact) with its color.
    #[test]
    fn svg_renders_at_requested_size() {
        let svg = temp_dir("svg").join("t.svg");
        std::fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#,
        )
        .unwrap();
        let p = load(svg.to_str().unwrap(), 96).unwrap();
        assert_eq!((p.width(), p.height()), (96, 96));
        assert_eq!(p.pixel(48, 48).unwrap().red(), 255);
    }

    /// An XPM decoded pixel by pixel: transparent (`None`), `#RRGGBB`, color
    /// name, and a character missing from the palette (transparent).
    #[test]
    fn parse_xpm_decodes_colors_and_transparency() {
        let text = concat!(
            "/* XPM */\n",
            "static char *t = {\n",
            "\"2 2 3 1\",\n",
            "\"a c None\",\n",
            "\"r c #FF0000\",\n",
            "\"w c white\",\n",
            "\"ar\",\n",
            "\"wx\"};\n"
        );
        let p = parse_xpm(text).unwrap();
        assert_eq!((p.width(), p.height()), (2, 2));
        // `a`: transparent (alpha 0).
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        // `r`: pure opaque red.
        let red = p.pixel(1, 0).unwrap();
        assert_eq!(
            (red.red(), red.green(), red.blue(), red.alpha()),
            (255, 0, 0, 255)
        );
        // `w`: white.
        let white = p.pixel(0, 1).unwrap();
        assert_eq!((white.red(), white.green(), white.blue()), (255, 255, 255));
        // `x`: not in the palette → transparent.
        assert_eq!(p.pixel(1, 1).unwrap().alpha(), 0);
        // Nonsensical header → `None`.
        assert!(parse_xpm("\"0 0 1 1\",\n\"a c None\"\n").is_none());
    }

    /// An `.xpm` file is loaded like the other icons and scaled to the
    /// requested size (here 4 × 4 → 96 × 96).
    #[test]
    fn xpm_file_loads_at_requested_size() {
        let xpm = temp_dir("xpm").join("t.xpm");
        std::fs::write(
            &xpm,
            concat!(
                "/* XPM */\n",
                "static char *t = {\n",
                "\"4 4 2 1\",\n",
                "\"  c None\",\n",
                "\"r c #FF0000\",\n",
                "\" rr \",\n",
                "\"rrrr\",\n",
                "\"rrrr\",\n",
                "\" rr \"};\n"
            ),
        )
        .unwrap();
        let p = load(xpm.to_str().unwrap(), 96).unwrap();
        assert_eq!((p.width(), p.height()), (96, 96));
        // The center of the disc stays red after bicubic filtering (the
        // filter may lose a notch near the transparent corner pixels).
        let c = p.pixel(48, 48).unwrap();
        assert!(c.red() >= 250 && c.green() == 0 && c.blue() == 0 && c.alpha() >= 250);
    }

    /// Only the `[Desktop Entry]` section counts, spaces around `=` are
    /// tolerated, and `IconTheme` or an empty value are not taken.
    #[test]
    fn desktop_entry_icon_line() {
        let text =
            "[Desktop Entry]\nName=Firefox\nIcon = firefox-esr\n[Desktop Action new]\nIcon=autre\n";
        assert_eq!(desktop_icon(text).as_deref(), Some("firefox-esr"));
        assert_eq!(desktop_icon("[Autre]\nIcon=x\n"), None);
        assert_eq!(desktop_icon("[Desktop Entry]\nIconTheme=x\nIcon=\n"), None);
    }

    /// The icon from the `.desktop` file comes before the name variants;
    /// without a file, only the variants are kept, without duplicates.
    #[test]
    fn app_candidates_prefer_the_desktop_file() {
        let dir = temp_dir("apps");
        std::fs::write(
            dir.join("org.mozilla.firefox.desktop"),
            "[Desktop Entry]\nIcon=firefox-esr\n",
        )
        .unwrap();
        assert_eq!(
            app_icon_candidates("org.mozilla.firefox", std::slice::from_ref(&dir)),
            vec!["firefox-esr", "org.mozilla.firefox", "firefox"]
        );
        assert_eq!(app_icon_candidates("Foot", &[dir]), vec!["Foot", "foot"]);
    }

    #[test]
    fn preferred_theme_comes_first_without_duplicates() {
        let f = IconFinder::new(Some("breeze"));
        assert_eq!(f.themes, vec!["breeze", "Adwaita", "hicolor"]);
        assert_eq!(
            IconFinder::new(None).themes,
            vec!["Adwaita", "breeze", "hicolor"]
        );
    }
}
