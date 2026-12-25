// SPDX-License-Identifier: GPL-3.0-or-later
//! Builds the list of elements to render for one output, front to back:
//! dock, appicons, then each window with its frame.
//!
//! # Role in the whole
//!
//! This module draws nothing on screen by itself. On every frame, the
//! backends (`winit.rs` for the test window, `udev.rs` for the TTY/DRM,
//! `screencopy.rs` for screenshots) call [`output_elements`] (and
//! [`cursor_elements`] when the cursor is composited in software). They get
//! back a list of "render elements" that they hand to Smithay's renderer.
//! After display, they call [`post_render`] to tell clients that the frame
//! went out.
//!
//! Wayland reminder: the compositor (Waystep here) is the only program that
//! draws on screen. Each application (the "client") draws into its own
//! buffers, attached to "surfaces", then hands them to the compositor, which
//! assembles them. An "output" (`Output`) is a screen.
//!
//! # Smithay render elements
//!
//! Smithay does not keep a retained scene from one frame to the next: on
//! every frame it is given a flat list of elements, **from foreground to
//! background**. Each element knows where it is (in physical pixels), which
//! texture it shows and which area changed since the previous frame (the
//! "damage"). Smithay's damage tracker compares successive lists and only
//! redraws what changed; that is why the order of the list matters (the
//! first element hides those that follow) and why elements must keep a
//! stable identity from one frame to the next.
//!
//! Three kinds of elements are used here, gathered in the
//! [`WaystepElement`] enum:
//! - `Surface`: the contents of a client surface (window, layer-shell,
//!   dock-app, cursor, lock screen);
//! - `Memory`: an in-memory buffer drawn by Waystep (tiles, title bars,
//!   menus, help balloons);
//! - `Solid`: a solid-colour rectangle (snap preview).
//!
//! # Pixmap caches
//!
//! Waystep's decorations are drawn on the CPU with tiny-skia (crate
//! `waystep_render`), into a `Pixmap` (RGBA image). Redrawing a title bar or
//! a tile on every frame would be costly, and would produce a new buffer
//! each time, hence permanent damage. So the result is kept in a
//! [`Cached`]: the uploaded buffer, together with the "key" that produced it
//! (size, title, focus, scale, running or hidden state…). On every frame the
//! key is recomputed; if it is identical, the buffer is reused as is,
//! otherwise it is redrawn. A reused buffer keeps its identity, and Smithay
//! knows there is nothing to redraw.
//!
//! # HiDPI scales
//!
//! Wayland distinguishes two coordinate systems, which Smithay encodes in
//! the types (`Point<i32, Logical>` and `Point<i32, Physical>`) to prevent
//! mixing them up by mistake:
//! - **logical** coordinates, those of the layout (the dock is the same
//!   number of logical units whatever the screen density);
//! - **physical** coordinates, in actual screen pixels.
//!
//! An output's "scale" (1.0, 1.5, 2.0…) converts from one to the other.
//! Decorations are drawn directly at physical resolution (the scale is
//! passed to the `waystep_render` functions), which keeps them sharp on a
//! 4K screen; that is also why the scale is part of every cache key.
//! Positions, on the other hand, are computed in logical units and
//! converted to physical at the last moment, relative to the output's
//! corner. Finally, [`send_preferred_scale`] and its variants tell clients
//! the scale of the screen they are shown on, so that they provide buffers
//! at the right resolution.
//!
//! # Rust notions found here
//!
//! Bounded generics (`R: Renderer + ImportAll`), declarative macros
//! (`render_elements!`), chained `Option` (`and_then`, `map`, `is_none_or`),
//! `let … else`, closures passed as parameters (`impl Fn`), `OnceLock` for a
//! global value computed only once, and a test module.

use smithay::wayland::shell::wlr_layer::Layer;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                utils::{Relocate, RelocateRenderElement},
                AsRenderElements, Kind,
            },
            ImportAll, ImportMem, Renderer,
        },
    },
    output::Output,
    render_elements,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use waystep_render::{icon, Pixmap, TileContent, TitlebarState};

use std::collections::hash_map::Entry;

use crate::{
    shell::{title_and_app_id, toplevel_surface, window_data, Cached, DecoKey},
    Waystep,
};

/// Background colour (until wallpapers become configurable).
pub const CLEAR_COLOR: [f32; 4] = [0.33, 0.35, 0.43, 1.0];

// `render_elements!` is a Smithay macro: it generates the
// `WaystepElement<R>` enum (one variant per kind of element) and the
// implementation of the `RenderElement` trait that delegates to the
// relevant variant. That way a single `Vec<WaystepElement<R>>` list can mix
// surfaces, memory buffers and solid rectangles. A Rust macro (recognisable
// by its `!`) produces code at compile time; here it saves dozens of
// repetitive lines.
//
// `R` is a generic parameter: the renderer (OpenGL ES in practice). The
// `where R: ImportAll + ImportMem` clause requires that this renderer can
// import client buffers and in-memory buffers. A trait is the equivalent of
// an interface; a generic bounded by traits is resolved at compile time, at
// no runtime cost.
render_elements! {
    pub WaystepElement<R> where R: ImportAll + ImportMem;
    Surface = WaylandSurfaceRenderElement<R>,
    Memory = MemoryRenderBufferRenderElement<R>,
    Solid = SolidColorRenderElement,
    // The same three kinds, shifted (workspace slide animation).
    SlidSurface = RelocateRenderElement<WaylandSurfaceRenderElement<R>>,
    SlidMemory = RelocateRenderElement<MemoryRenderBufferRenderElement<R>>,
    SlidSolid = RelocateRenderElement<SolidColorRenderElement>,
}

/// Duration of the workspace slide animation.
const SLIDE: std::time::Duration = std::time::Duration::from_millis(180);

/// Horizontal shift (logical) of the windows of a workspace being slid in,
/// or `None` when no animation runs (it is cleared once over). Ease-out:
/// fast at first, slowing down as the windows reach their place.
fn slide_offset(state: &mut Waystep, width: i32) -> Option<i32> {
    let (start, from) = state.workspace_slide?;
    let t = start.elapsed().as_secs_f64() / SLIDE.as_secs_f64();
    if t >= 1.0 {
        state.workspace_slide = None;
        return None;
    }
    let remaining = (1.0 - t).powi(3);
    Some((f64::from(from * width) * remaining).round() as i32)
}

/// Shifts already built elements by `by` (physical pixels).
fn shifted<R>(elements: Vec<WaystepElement<R>>, by: Point<i32, Physical>) -> Vec<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    elements
        .into_iter()
        .map(|e| match e {
            WaystepElement::Surface(e) => WaystepElement::SlidSurface(
                RelocateRenderElement::from_element(e, by, Relocate::Relative),
            ),
            WaystepElement::Memory(e) => WaystepElement::SlidMemory(
                RelocateRenderElement::from_element(e, by, Relocate::Relative),
            ),
            WaystepElement::Solid(e) => WaystepElement::SlidSolid(
                RelocateRenderElement::from_element(e, by, Relocate::Relative),
            ),
            other => other,
        })
        .collect()
}

/// Uploads a tiny-skia pixmap (premultiplied RGBA) into a memory buffer.
///
/// The buffer is created with a buffer scale of 1: its pixels are taken as
/// they are, the mapping to the logical size being given later by
/// [`element`]. The key is empty (`()`); [`cached`] puts the real one in.
///
/// `&Pixmap` is a read-only borrow: the function reads the pixmap without
/// taking ownership of it, the caller keeps it. In Rust, each value has a
/// single owner; `&` lends read access, `&mut` exclusive write access, and
/// the compiler checks that no borrow outlives the value.
fn to_buffer(p: &Pixmap) -> Cached<()> {
    Cached {
        key: (),
        // ABGR8888 (DRM, little-endian) = bytes R, G, B, A: tiny-skia's order.
        buffer: MemoryRenderBuffer::from_slice(
            p.data(),
            Fourcc::Abgr8888,
            (p.width() as i32, p.height() as i32),
            1,
            Transform::Normal,
            None,
        ),
        size: (p.width(), p.height()),
    }
}

/// Complete cache entry: the uploaded pixmap and the key that produced it.
///
/// `K` is generic: each cache picks its own key (a plain `f64` scale, a
/// `(scale, state)` tuple, a [`DecoKey`] struct…).
fn cached<K>(key: K, p: &Pixmap) -> Cached<K> {
    let c = to_buffer(p);
    Cached {
        key,
        buffer: c.buffer,
        size: c.size,
    }
}

/// Element for a buffer whose logical size is `logical` and whose pixels are
/// already at the output's physical resolution.
///
/// This is the common path for all decorations drawn by Waystep. `at` is the
/// logical position in global space (all outputs together); it is made
/// relative to the output's corner (`output_loc`), then converted to
/// physical pixels with the scale. Smithay is given the whole buffer as the
/// source (`src`) and the logical size as the destination: since the pixmap
/// was drawn at `logical × scale` pixels, no stretching happens and the
/// result stays sharp.
///
/// Returns `None` (with a warning in the log) if importing the buffer
/// fails: the element is then simply left out of the frame. `Option<T>` is
/// Rust's type for an optional value (`Some(v)` or `None`); it replaces null
/// pointers and forces the caller to handle absence. Callers do
/// `elements.extend(element(…))`, which adds nothing when it is `None`.
fn element<R, K>(
    renderer: &mut R,
    cache: &Cached<K>,
    at: Point<i32, Logical>,
    output_loc: Point<i32, Logical>,
    logical: (i32, i32),
    scale: f64,
) -> Option<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    // Rounding is done on the final physical position, so that two elements
    // that touch in logical units still touch in pixels.
    let loc: Point<i32, Physical> = (at - output_loc).to_physical_precise_round(scale);
    // `from_buffer` returns a `Result` (success `Ok` or error `Err`): the
    // error is logged with `map_err`, then `.ok()` converts to an `Option`
    // and `.map(...)` wraps the element in the `Memory` variant.
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        loc.to_f64(),
        &cache.buffer,
        None,
        Some(Rectangle::from_size(
            (cache.size.0 as f64, cache.size.1 as f64).into(),
        )),
        Some(logical.into()),
        Kind::Unspecified,
    )
    .map_err(|err| tracing::warn!(?err, "cannot create memory element"))
    .ok()
    .map(WaystepElement::Memory)
}

/// Updates the cache entry for this scale (`same_scale`) if its key has
/// changed, or creates it; returns its index.
///
/// Used by the window decoration caches, which keep one entry per scale: a
/// window straddling two screens of different densities is rendered twice
/// per frame, once per output, and must not redraw its title bar on every
/// pass. `same_scale` says which entry matches the current scale; the full
/// key says whether it is still valid.
///
/// `draw` is a closure (an anonymous function that captures variables from
/// its context), of type `impl FnOnce() -> Pixmap`: it is only called if
/// drawing is needed, which avoids drawing for nothing. `FnOnce` means it
/// may be called only once; `Fn` (for `same_scale`) that it may be called
/// any number of times without modifying anything. The
/// `K: PartialEq + Clone` bound requires the key to be comparable (`!=`)
/// and copyable (`clone()`).
fn upsert<K: PartialEq + Clone>(
    cache: &mut Vec<Cached<K>>,
    same_scale: impl Fn(&K) -> bool,
    key: &K,
    draw: impl FnOnce() -> Pixmap,
) -> usize {
    // `match` examines both possible cases of an `Option`: an entry for this
    // scale already exists (it is redrawn only if the key changed), or not
    // (it is appended at the end). The compiler rejects a `match` that
    // forgets a case.
    match cache.iter().position(|c| same_scale(&c.key)) {
        Some(i) => {
            if cache[i].key != *key {
                cache[i] = cached(key.clone(), &draw());
            }
            i
        }
        None => {
            cache.push(cached(key.clone(), &draw()));
            cache.len() - 1
        }
    }
}

/// Renders a tile (cached per scale).
///
/// Produces the pixmap of a square tile (logical side `theme.tile_size`) at
/// the requested scale, according to what it represents ([`TileSource`]).
/// This function always draws; it is the callers that keep the result in
/// cache and only call it when the key has changed.
///
/// The icon takes three quarters of the tile; its size in physical pixels
/// is computed here so that the icon loader picks the best available
/// resolution (or rasterises the SVG at the right size).
fn tile_pixmap(state: &mut Waystep, content: TileSource, scale: f64) -> Pixmap {
    let icon_px = (state.theme.tile_size * 0.75 * scale).round() as u32;
    // Three fields of `state` are borrowed separately: the theme and the
    // icons for reading, the text engine for writing (it keeps a glyph
    // cache). Rust allows these simultaneous borrows because they concern
    // distinct fields; borrowing the whole of `state` mutably would forbid
    // it.
    let theme = &state.theme;
    let text = &mut state.text;
    let icons = &state.icons;
    match content {
        // Main dock tile: the distribution's logo if it is installed,
        // otherwise the logo drawn by Waystep.
        TileSource::Logo => match distro_logo(theme, icons, icon_px) {
            Some(i) => waystep_render::tile(theme, text, scale, TileContent::Icon(&i)),
            None => waystep_render::tile(theme, text, scale, TileContent::Logo),
        },
        // The Clip shows the number and name of the current workspace (name
        // translated by `i18n` if it is a default name).
        TileSource::Clip => {
            let index = state.current_workspace;
            let name = state
                .workspaces
                .get(index)
                .map(|w| crate::i18n::workspace_name(&w.name))
                .unwrap_or_default();
            waystep_render::tile(
                theme,
                text,
                scale,
                TileContent::Clip {
                    number: index + 1,
                    name: &name,
                },
            )
        }
        TileSource::App {
            icon: name,
            fallback,
        } => {
            // Explicit icon name first, then lookup by application
            // (.desktop file, name variants).
            let loaded = name
                .as_deref()
                .and_then(|n| icons.load(n, icon_px))
                .or_else(|| icons.load_for_app(&fallback, icon_px))
                // Icon built from the application itself (`emulate-app-icon`),
                // scaled to the physical size the other paths render at.
                .or_else(|| {
                    state
                        .emulated_icons
                        .get(&fallback)
                        .map(|p| icon::scaled(p, icon_px))
                });
            // When no icon is found, the tile shows the name's initials.
            match loaded {
                Some(i) => waystep_render::tile(theme, text, scale, TileContent::Icon(&i)),
                None => {
                    let label = icon::initials(&fallback);
                    waystep_render::tile(theme, text, scale, TileContent::Label(&label))
                }
            }
        }
    }
}

/// The theme's distribution logo, as installed on the system: its known
/// icon names, then — if it is the running distribution — os-release's
/// `LOGO=` and `distributor-logo`. No logo ships with Waystep.
///
/// Returns `None` if the theme is not tied to a distribution or if no
/// candidate icon is installed.
/// Icons of the entries of `view` at `scale`, loaded once into the
/// `menu_icons` cache: an icon name or file through the icon theme, an
/// application the way its dock tile finds its icon (`.desktop` file, name
/// variants, then the icon an X11 application gives itself).
fn menu_icons(
    state: &mut Waystep,
    view: &waystep_render::MenuView,
    scale: f64,
) -> std::collections::HashMap<waystep_render::MenuIcon, Pixmap> {
    use waystep_render::MenuIcon;
    let px = (waystep_render::menu_icon_size(&state.theme) * scale).round() as u32;
    let mut icons = std::collections::HashMap::new();
    for icon in view.entries.iter().filter_map(|e| e.icon.as_ref()) {
        let loaded = state
            .menu_icons
            .entry((icon.clone(), px))
            .or_insert_with(|| match icon {
                MenuIcon::Name(name) => state
                    .icons
                    .load(name, px)
                    .or_else(|| state.icons.load_for_app(name, px)),
                MenuIcon::App(id) => state
                    .icons
                    .load_for_app(id, px)
                    .or_else(|| state.emulated_icons.get(id).map(|p| icon::scaled(p, px))),
            });
        if let Some(p) = loaded {
            icons.insert(icon.clone(), p.clone());
        }
    }
    icons
}

fn distro_logo(theme: &waystep_render::Theme, icons: &icon::IconFinder, px: u32) -> Option<Pixmap> {
    // The `?` operator applied to an `Option` immediately returns `None`
    // from the function if the value is absent; otherwise it extracts the
    // contents. It replaces an `if … == null return`.
    let id = theme.distro_id?;
    let os = os_release();
    let running = os.id.as_deref() == Some(id);
    // Chained iterators: the sequence of candidate names is built without
    // any intermediate list (the theme's names, then, only if the theme
    // matches the installed distribution, os-release's `LOGO=` and
    // `distributor-logo`). `bool::then_some` gives `Some(x)` if true, `None`
    // otherwise; `chain` on an `Option` adds zero or one element.
    // `find_map` stops at the first name whose icon loads.
    theme
        .logo_icons
        .iter()
        .copied()
        .chain(running.then_some(os.logo.as_deref()).flatten())
        .chain(running.then_some("distributor-logo"))
        .find_map(|name| icons.load(name, px))
}

/// Fields of `/etc/os-release` used by Waystep.
#[derive(Debug, Default, PartialEq)]
pub struct OsRelease {
    /// `ID`: the distribution (`arch`, `linuxmint`…).
    pub id: Option<String>,
    /// `ID_LIKE`: the distributions it derives from, space-separated.
    pub id_like: Option<String>,
    /// `LOGO`: name of the distribution's logo icon.
    pub logo: Option<String>,
}

/// `/etc/os-release` (or `/usr/lib/os-release`), read once.
///
/// The logo tile is redrawn on every scale change; no need to reread the
/// file each time. `OnceLock` is a global cell initialised on first access
/// (by the closure passed to `get_or_init`), then read at no cost. The
/// `'static` lifetime of the result says that the reference stays valid
/// until the end of the program, which is true for a `static` variable.
pub fn os_release() -> &'static OsRelease {
    static OS: std::sync::OnceLock<OsRelease> = std::sync::OnceLock::new();
    OS.get_or_init(|| {
        let text = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        parse_os_release(&text)
    })
}

/// Extracts `ID`, `ID_LIKE` and `LOGO` from the text of an os-release file
/// (`KEY=value` format, value optionally in single or double quotes).
/// Kept separate from [`os_release`] so that it can be tested without a file.
fn parse_os_release(text: &str) -> OsRelease {
    // The `get` closure looks for the first `key=…` line; `strip_prefix`
    // returns `None` if the line does not start with the prefix, and `?`
    // then moves on to the next line. The double `strip_prefix` keeps `ID`
    // from matching `ID_LIKE`. An empty value counts as absent.
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim().trim_matches('"').trim_matches('\'');
            (!v.is_empty()).then(|| v.to_owned())
        })
    };
    OsRelease {
        id: get("ID"),
        id_like: get("ID_LIKE"),
        logo: get("LOGO"),
    }
}

/// Tile of a launcher (a drawer without an icon shows its initials).
///
/// The fallback name is used to look up an icon by application, then to
/// form the initials: first word of the command, otherwise the drawer's name.
fn launcher_source(l: &waystep_config::Launcher) -> TileSource {
    TileSource::App {
        icon: l.icon.clone(),
        fallback: l
            .command
            .first()
            .cloned()
            .or_else(|| l.drawer.as_ref().map(|d| d.name.clone()))
            .unwrap_or_default(),
    }
}

/// Cache key of a row icon: (identity, running, hidden).
///
/// Unlike the other caches, stored in the object they draw, the row cache
/// (Clip, drawers) is a shared table indexed by this key (see
/// `rows::RowCache`): two identical items share the same buffer, and an
/// item that changes state (running, hidden) gets another entry. A
/// launcher's identity combines its icon, its command and its drawer; an
/// attracted application is prefixed with `@`.
fn row_key(state: &Waystep, item: &crate::rows::RowItem) -> (String, bool, bool) {
    let id = item.window_id().to_lowercase();
    let ident = match item {
        crate::rows::RowItem::Launcher(l) => format!(
            "{}|{}|{}",
            l.icon.as_deref().unwrap_or_default(),
            l.command.join(" "),
            l.drawer
                .as_ref()
                .map(|d| d.name.as_str())
                .unwrap_or_default()
        ),
        crate::rows::RowItem::Attracted(id) => format!("@{id}"),
    };
    let running = !id.is_empty() && !state.app_windows(&id).is_empty();
    (ident, running, running && state.is_hidden(&id))
}

/// What a tile represents, hence how [`tile_pixmap`] draws it.
///
/// A Rust `enum` is a sum type: a value is exactly one of the variants, and
/// each variant can carry its own data (here `App` carries an optional icon
/// name and a fallback name).
enum TileSource {
    /// Main dock tile (logo).
    Logo,
    /// Clip tile (current workspace).
    Clip,
    /// Application: `icon` is an explicit icon name (configuration),
    /// `fallback` the identifier or command used to look up an icon or,
    /// failing that, to form initials.
    App {
        icon: Option<String>,
        fallback: String,
    },
}

/// Complete list of elements to render for `output`, from foreground to
/// background (cursor excluded, see [`cursor_elements`]).
///
/// Called on every frame by the backends and by screen capture. It takes
/// `state` as `&mut` because it updates the pixmap caches along the way:
/// drawing is lazy, done when an element is requested and only if its key
/// has changed.
///
/// Order produced (front to back):
/// 1. help balloon, Alt-Tab switcher, menus, tile being dragged, snap
///    preview;
/// 2. `Overlay` layer-shell surfaces, windows above the dock (up to the
///    topmost fullscreen window), then `Top`;
/// 3. on the primary output only: dock, dock-apps, open rows, application
///    appicons, miniaturized appicons;
/// 4. other windows, then `Bottom` and `Background` layer-shell.
///
/// Locked session: only the lock surface is rendered.
///
/// `R::TextureId: Send + Clone + 'static` is a bound Smithay requires on the
/// renderer's texture type: transferable between threads, copyable, and
/// holding no borrowed reference of limited lifetime.
pub fn output_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    output: &Output,
) -> Vec<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    // Step 0: output parameters. The first output of the space is the
    // "primary" output, the only one that carries the dock and appicons.
    // `let … else`: if the output has no (or no longer any) place in the
    // space, return an empty list right away; otherwise `out_geo` receives
    // the geometry.
    let scale = output.current_scale().fractional_scale();
    let Some(out_geo) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let output_loc = out_geo.loc;
    let primary = state.space.outputs().next() == Some(output);
    let tile = state.theme.tile_size.round() as i32;
    let mut elements = Vec::new();

    // Applications running without a tile: their row of appicons.
    if primary {
        state.refresh_app_icons();
    }

    // Locked session: only the lock surface (or nothing).
    // The ext-session-lock protocol requires that no other content be
    // visible; without a lock surface, the screen stays at the background
    // colour. `render_elements_from_surface_tree` walks the surface and its
    // subsurfaces and produces one element per buffer.
    if state.is_locked() {
        if let Some(lock) = state.lock_surface_for(output) {
            elements.extend(
                render_elements_from_surface_tree(
                    renderer,
                    lock.wl_surface(),
                    (0, 0),
                    Scale::from(scale),
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(WaystepElement::Surface),
            );
        }
        return elements;
    }

    // Help balloon, in front of everything.
    // Its cache is keyed by the scale alone: the text does not change
    // without `hover` replacing the whole balloon (and thus emptying its
    // cache). The text is cloned before drawing, because a borrow of
    // `state.hover` cannot be kept while `state.text` is borrowed mutably.
    let balloon_rect = state.hover.balloon.as_ref().map(|b| {
        Rectangle::<i32, Logical>::new(
            b.at,
            (b.width, waystep_render::BALLOON_HEIGHT as i32).into(),
        )
    });
    if let Some(rect) = balloon_rect.filter(|r| r.overlaps(out_geo)) {
        let stale = state
            .hover
            .balloon
            .as_ref()
            .is_some_and(|b| b.cache.as_ref().is_none_or(|c| c.key != scale));
        if stale {
            let label = state
                .hover
                .balloon
                .as_ref()
                .map(|b| b.text.clone())
                .unwrap_or_default();
            let p = waystep_render::balloon(
                &state.theme,
                &mut state.text,
                scale,
                rect.size.w as f64,
                &label,
            );
            if let Some(b) = state.hover.balloon.as_mut() {
                b.cache = Some(cached(scale, &p));
            }
        }
        if let Some(c) = state.hover.balloon.as_ref().and_then(|b| b.cache.as_ref()) {
            elements.extend(element(
                renderer,
                c,
                rect.loc,
                output_loc,
                (rect.size.w, rect.size.h),
                scale,
            ));
        }
    }

    // Window switcher (Alt-Tab), in front of everything.
    // It only appears on the output where it was opened. Its key is
    // (selected window, scale): changing the selection redraws the whole
    // panel, tiles included. `range` is the slice of visible windows when
    // they do not all fit on one line.
    if state.switcher.as_ref().and_then(|s| s.output.as_ref()) == Some(output) {
        if let Some((rect, range)) = state.switcher_layout() {
            let index = state.switcher.as_ref().map_or(0, |s| s.index);
            let key = (index, scale);
            let stale = state
                .switcher
                .as_ref()
                .is_none_or(|s| s.cache.as_ref().is_none_or(|c| c.key != key));
            if stale {
                let windows: Vec<smithay::desktop::Window> = state
                    .switcher
                    .as_ref()
                    .map(|s| s.windows[range.clone()].to_vec())
                    .unwrap_or_default();
                let tiles: Vec<Pixmap> = windows
                    .iter()
                    .map(|w| {
                        let (title, app_id) = title_and_app_id(w);
                        let source = TileSource::App {
                            icon: state.app_icon_name(&app_id),
                            fallback: if app_id.is_empty() { title } else { app_id },
                        };
                        tile_pixmap(state, source, scale)
                    })
                    .collect();
                let title = state.switcher_title();
                let p = waystep_render::switch_panel(
                    &state.theme,
                    &mut state.text,
                    scale,
                    &tiles,
                    index - range.start,
                    &title,
                );
                if let Some(s) = state.switcher.as_mut() {
                    s.cache = Some(cached(key, &p));
                }
            }
            if let Some(c) = state.switcher.as_ref().and_then(|s| s.cache.as_ref()) {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (rect.size.w, rect.size.h),
                    scale,
                ));
            }
        }
    }

    // Waystep menus, in front of everything else (deepest first).
    // `state.menus` is the stack of open menus (root then submenus); it is
    // walked in reverse to put the last submenu in the foreground. The loop
    // uses an index rather than an iterator, because the body needs `state`
    // mutably (text engine, menu cache) while it reads the menu.
    for i in (0..state.menus.len()).rev() {
        let rect = state.menus[i].rect;
        if !rect.overlaps(out_geo) {
            continue;
        }
        let key = (state.menus[i].highlighted, state.menus[i].scroll, scale);
        if state.menus[i].cache.as_ref().is_none_or(|c| c.key != key) {
            let view = state.menus[i].view();
            let icons = menu_icons(state, &view, scale);
            let p = waystep_render::menu(
                &state.theme,
                &mut state.text,
                scale,
                rect.size.w as f64,
                &view,
                &icons,
            );
            state.menus[i].cache = Some(cached(key, &p));
        }
        if let Some(c) = state.menus[i].cache.as_ref() {
            elements.extend(element(
                renderer,
                c,
                rect.loc,
                output_loc,
                (rect.size.w, rect.size.h),
                scale,
            ));
        }
    }

    // Tile or appicon being dragged towards the dock, in front of everything.
    // Dragging redraws nothing: it reuses the buffer already cached by the
    // source object, simply placed at the pointer position (`drag.at`).
    // `if let` runs the block only if the `Option` holds a value, naming it
    // along the way.
    if let Some(drag) = state.dock_drag.clone() {
        let dragged = match &drag.source {
            crate::dock::DragSource::Tile(i) => state
                .dock
                .get(*i)
                .and_then(|t| t.cache.as_ref())
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
            crate::dock::DragSource::Row(row, k) => state
                .row_items(*row)
                .get(*k)
                .map(|item| row_key(state, item))
                .and_then(|key| state.row_cache.get(&key))
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
            // The icon of a miniaturized window, otherwise the appicon of
            // its running application (bottom left row, keyed by the
            // lowercase window identifier).
            crate::dock::DragSource::AppIcon(w) => {
                match state.miniaturized.iter().find(|m| &m.window == w) {
                    Some(m) => m.cache.as_ref().and_then(|c| {
                        element(renderer, c, drag.at, output_loc, (tile, tile), scale)
                    }),
                    None => {
                        let app_id = crate::dock::window_id(w).to_lowercase();
                        state
                            .app_icons
                            .iter()
                            .find(|a| a.id == app_id)
                            .and_then(|a| a.cache.as_ref())
                            .and_then(|c| {
                                element(renderer, c, drag.at, output_loc, (tile, tile), scale)
                            })
                    }
                }
            }
            crate::dock::DragSource::Desktop(i) => state
                .workspaces
                .get(state.current_workspace)
                .and_then(|w| w.icons.get(*i))
                .and_then(|d| d.cache.as_ref())
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
            // A dock-app: its live surface over an empty tile, as in the
            // dock (front to back: the surface first).
            crate::dock::DragSource::DockApp(slot) => {
                let loc: Point<i32, Physical> =
                    (drag.at - output_loc).to_physical_precise_round(scale);
                if let Some(surface) = state
                    .dockapps
                    .iter()
                    .find(|d| d.slot == *slot)
                    .and_then(|d| d.surface())
                {
                    elements.extend(
                        render_elements_from_surface_tree(
                            renderer,
                            &surface,
                            loc,
                            Scale::from(scale),
                            1.0,
                            Kind::Unspecified,
                        )
                        .into_iter()
                        .map(WaystepElement::Surface),
                    );
                }
                state
                    .empty_tile
                    .as_ref()
                    .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale))
            }
        };
        elements.extend(dragged);
    }

    // Snap preview, in front of the windows.
    // The rectangle showing where a window will be snapped is made of
    // several flat colour parts (`parts`), rendered as solid elements: no
    // texture to upload.
    if state.snap_preview.rect.is_some_and(|r| r.overlaps(out_geo)) {
        for (buffer, at) in state.snap_preview.parts() {
            let loc: Point<i32, Physical> = (at - output_loc).to_physical_precise_round(scale);
            elements.push(WaystepElement::Solid(SolidColorRenderElement::from_buffer(
                buffer,
                loc,
                scale,
                1.0,
                Kind::Unspecified,
            )));
        }
    }

    // Front to back: windows above the dock (fullscreen), the dock and the
    // appicons, then the other windows.
    // `space.elements()` goes from the bottom to the top of the stack;
    // `rev()` reverses it. The windows are cloned into a `Vec` (a Smithay
    // `Window` is a shared pointer, cloning is cheap) to release the borrow
    // of `state.space` while `state`'s caches are modified. Layer-shell
    // surfaces (bars, wallpapers provided by clients) are interleaved
    // according to their level: `Overlay` and `Top` above, `Bottom` and
    // `Background` below the windows.
    let focused = state.focused_window().and_then(|w| toplevel_surface(&w));
    let windows: Vec<_> = state.space.elements().rev().cloned().collect();
    let (above, below) = windows.split_at(state.windows_above_dock());
    // Workspace slide: the windows of the new workspace (not the
    // omnipresent ones, which stay put) are drawn shifted.
    let slide = slide_offset(state, out_geo.size.w)
        .map(|dx| Point::<i32, Logical>::from((dx, 0)).to_physical_precise_round(scale));
    layer_elements(
        state,
        renderer,
        output,
        Layer::Overlay,
        scale,
        &mut elements,
    );
    for window in above {
        let first = elements.len();
        window_elements(
            state,
            renderer,
            window,
            out_geo,
            scale,
            focused.as_ref(),
            &mut elements,
        );
        if let Some(by) = slide.filter(|_| !window_data(window).borrow().omnipresent) {
            let moved = shifted(elements.split_off(first), by);
            elements.extend(moved);
        }
    }

    layer_elements(state, renderer, output, Layer::Top, scale, &mut elements);

    if primary {
        // Dock.
        // Each tile's key is (scale, `shown`), where `shown` is the current
        // workspace number for the Clip, and 1 or 0 (running or not) for a
        // launcher. The `match` with a guard (`_ if …`) tests the Clip case
        // first before looking at the launcher. `bool as usize` gives 0 or 1.
        let running = state.running_ids();
        for i in 0..state.dock.len() {
            let shown = match &state.dock[i].launcher {
                _ if state.dock[i].clip => state.current_workspace,
                // "Running" indicator: a window of the application exists.
                Some(l) => {
                    let id = l.window_id();
                    running
                        .iter()
                        .any(|r| waystep_config::app_ids_match(&id, r)) as usize
                }
                None => 0,
            };
            let key = (scale, shown);
            let stale = state.dock[i].cache.as_ref().is_none_or(|c| c.key != key);
            if stale {
                let source = match &state.dock[i].launcher {
                    None if state.dock[i].clip => TileSource::Clip,
                    None => TileSource::Logo,
                    Some(l) => launcher_source(l),
                };
                let mut p = tile_pixmap(state, source, scale);
                if state.dock[i].launcher.is_some() && shown == 1 {
                    waystep_render::running_mark(&mut p, scale);
                }
                state.dock[i].cache = Some(cached(key, &p));
            }
            if let (Some(rect), Some(c)) = (state.dock_tile_rect(i), state.dock[i].cache.as_ref()) {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }

        // Dock-apps: the client's surface on top of an empty tile.
        // A dock-app is a small client (clock, monitor…) shown in a dock
        // slot, after the launcher tiles. A single empty tile, cached per
        // scale, serves as the background for all of them. Since the list
        // goes front to back, the client's surface is added before the empty
        // tile it covers.
        if !state.dockapps.is_empty() && state.empty_tile.as_ref().is_none_or(|c| c.key != scale) {
            let p = waystep_render::tile(&state.theme, &mut state.text, scale, TileContent::Empty);
            state.empty_tile = Some(cached(scale, &p));
        }
        for j in 0..state.dockapps.len() {
            let Some(rect) = state.dock_tile_rect(state.dock.len() + j) else {
                continue;
            };
            let loc: Point<i32, Physical> =
                (rect.loc - output_loc).to_physical_precise_round(scale);
            let Some(surface) = state.dockapps[j].surface() else {
                continue;
            };
            elements.extend(
                render_elements_from_surface_tree(
                    renderer,
                    &surface,
                    loc,
                    Scale::from(scale),
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(WaystepElement::Surface),
            );
            if let Some(c) = state.empty_tile.as_ref() {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }

        // Rows open to the left of the dock (Clip, drawer).
        // The cache is the shared `row_cache` table; the key describes the
        // icon (see `row_key`), the stored value keeps the scale that
        // produced it. The "running" marks (`key.1`) and the "hidden"
        // dimming (`key.2`) are applied to the pixmap before caching.
        for row in state.open_rows() {
            let items = state.row_items(row);
            for (k, item) in items.iter().enumerate() {
                let Some(rect) = state.row_rect(row, k) else {
                    continue;
                };
                let key = row_key(state, item);
                let stale = state.row_cache.get(&key).is_none_or(|c| c.key != scale);
                if stale {
                    let source = match item {
                        crate::rows::RowItem::Launcher(l) => launcher_source(l),
                        crate::rows::RowItem::Attracted(id) => TileSource::App {
                            icon: state.app_icon_name(id),
                            fallback: id.clone(),
                        },
                    };
                    let mut p = tile_pixmap(state, source, scale);
                    if key.1 {
                        waystep_render::running_mark(&mut p, scale);
                    }
                    if key.2 {
                        waystep_render::dim(&mut p);
                    }
                    state.row_cache.insert(key.clone(), cached(scale, &p));
                }
                if let Some(c) = state.row_cache.get(&key) {
                    elements.extend(element(
                        renderer,
                        c,
                        rect.loc,
                        output_loc,
                        (tile, tile),
                        scale,
                    ));
                }
            }
        }

        // Appicons of applications running without a tile.
        // Key (scale, hidden): a hidden application has its appicon dimmed.
        for j in 0..state.app_icons.len() {
            let id = state.app_icons[j].id.clone();
            let hidden = state.is_hidden(&id);
            let key = (scale, hidden);
            if state.app_icons[j]
                .cache
                .as_ref()
                .is_none_or(|c| c.key != key)
            {
                let mut p = tile_pixmap(
                    state,
                    TileSource::App {
                        icon: state.app_icon_name(&id),
                        fallback: id.clone(),
                    },
                    scale,
                );
                if hidden {
                    waystep_render::dim(&mut p);
                }
                state.app_icons[j].cache = Some(cached(key, &p));
            }
            if let (Some(rect), Some(c)) =
                (state.app_icon_rect(j), state.app_icons[j].cache.as_ref())
            {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }

        // Appicons of miniaturized windows.
        // Key: the scale alone. The icon is looked up from the window's
        // app_id, or its title if it has none.
        for i in 0..state.miniaturized.len() {
            let stale = state.miniaturized[i]
                .cache
                .as_ref()
                .is_none_or(|c| c.key != scale);
            if stale {
                let (title, app_id) = title_and_app_id(&state.miniaturized[i].window);
                let source = TileSource::App {
                    icon: state.app_icon_name(&app_id),
                    fallback: if app_id.is_empty() { title } else { app_id },
                };
                let p = tile_pixmap(state, source, scale);
                state.miniaturized[i].cache = Some(cached(scale, &p));
            }
            if let (Some(rect), Some(c)) =
                (state.appicon_rect(i), state.miniaturized[i].cache.as_ref())
            {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }
    }

    // Background: ordinary windows, then the bottom layer-shell surfaces.
    // The solid background (`CLEAR_COLOR`) is applied by the backend under
    // everything.
    for window in below {
        let first = elements.len();
        window_elements(
            state,
            renderer,
            window,
            out_geo,
            scale,
            focused.as_ref(),
            &mut elements,
        );
        if let Some(by) = slide.filter(|_| !window_data(window).borrow().omnipresent) {
            let moved = shifted(elements.split_off(first), by);
            elements.extend(moved);
        }
    }
    // Persistent desktop icons, behind the windows and in front of the
    // backdrop: same drawing as the miniaturized appicons (key = the
    // scale alone), at the position the user left them. Same order here
    // as in `target_at` (`shell.rs`), which hit-tests them between the
    // windows and the bottom layer.
    if primary {
        let ws = state.current_workspace;
        let count = state.workspaces.get(ws).map_or(0, |w| w.icons.len());
        for i in 0..count {
            let stale = state
                .workspaces
                .get(ws)
                .and_then(|w| w.icons.get(i))
                .and_then(|d| d.cache.as_ref())
                .is_none_or(|c| c.key != scale);
            if stale {
                let (icon, fallback) = {
                    let d = &state.workspaces[ws].icons[i];
                    (d.launcher.icon.clone(), d.launcher.window_id())
                };
                let p = tile_pixmap(state, TileSource::App { icon, fallback }, scale);
                if let Some(d) = state
                    .workspaces
                    .get_mut(ws)
                    .and_then(|w| w.icons.get_mut(i))
                {
                    d.cache = Some(cached(scale, &p));
                }
            }
            let cache = state
                .workspaces
                .get(ws)
                .and_then(|w| w.icons.get(i))
                .and_then(|d| d.cache.as_ref());
            if let (Some(rect), Some(c)) = (state.desktop_icon_rect(i), cache) {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }
    }
    // Wallpaper of the workspace (the `backdrop` configuration), at the
    // very back: behind the desktop icons, the windows and even the
    // layer-shell surfaces — a client that places itself at
    // `Layer::Background` (a Wallpaper protocol client) draws in front.
    backdrop_element(state, renderer, out_geo, output_loc, scale, &mut elements);
    layer_elements(state, renderer, output, Layer::Bottom, scale, &mut elements);
    layer_elements(
        state,
        renderer,
        output,
        Layer::Background,
        scale,
        &mut elements,
    );
    elements
}

/// Element of the workspace's wallpaper (equivalent of `wmsetbg`).
///
/// The configuration names an image file per workspace
/// (`config.backdrop_of`, `~/` expanded); it is decoded and scaled to
/// *cover* the output **on a background thread** — decoding and
/// resampling a photo of several megapixels in software takes long
/// enough to stall the compositor. The result is kept in
/// `state.backdrops`, keyed by source, physical size and scale:
/// workspaces sharing an image share one copy. `None` in the map means
/// "being decoded" or "failed" (a missing or broken file is not re-read
/// on every frame, only after a configuration change,
/// `invalidate_backdrops` in `ipc.rs`).
///
/// Without an image, or while it is being decoded, or when it cannot be
/// read, the desktop of the Window Maker theme shows (`WorkspaceBack`,
/// when the theme has one), else the desktop gradient
/// (`background "gradient"`, the default: [`desktop_gradient_theme`]);
/// with `background "plain"`, nothing is added and the plain background
/// color shows (the backends clear with it).
#[allow(clippy::too_many_arguments)]
fn backdrop_element<R>(
    state: &mut Waystep,
    renderer: &mut R,
    out_geo: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
    output_loc: Point<i32, Logical>,
    scale: f64,
    elements: &mut Vec<WaystepElement<R>>,
) where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let image = state
        .config
        .backdrop_of(state.current_workspace)
        .map(|p| BackdropSource::Image(expand_home(p)));
    // Without an image: the theme's own desktop (Window Maker's
    // `WorkspaceBack`), else the distribution gradient; neither with
    // `background "plain"`.
    let plain = state.config.background == waystep_config::Background::Plain;
    let gradient = match &state.theme.workspace_back {
        Some(t) if !plain => Some(BackdropSource::Theme(t.clone())),
        _ => desktop_gradient_theme(state).map(BackdropSource::Gradient),
    };
    // Target size in physical pixels: the pixmap is drawn 1 for 1.
    let phys = out_geo
        .size
        .to_f64()
        .to_physical(scale)
        .to_i32_round::<i32>();
    let (pw, ph) = (phys.w.max(1) as u32, phys.h.max(1) as u32);
    // The image first, the gradient underneath as a fallback; the
    // gradient is only prepared when the image is not (yet) there.
    for source in image.into_iter().chain(gradient) {
        // As hash key: the raw bits of the scale (a `f64` cannot be hashed).
        let key = (source.key(), phys.w, phys.h, scale.to_bits());
        if let Entry::Vacant(slot) = state.backdrops.entry(key.clone()) {
            slot.insert(None);
            decode_backdrop(state, key.clone(), source, pw, ph, scale);
        }
        if let Some(Some(cache)) = state.backdrops.get(&key) {
            elements.extend(element(
                renderer,
                cache,
                output_loc,
                output_loc,
                (out_geo.size.w, out_geo.size.h),
                scale,
            ));
            return;
        }
    }
}

/// What a wallpaper is made from.
#[derive(Debug, Clone)]
enum BackdropSource {
    /// An image file (`backdrop` in the configuration).
    Image(String),
    /// The desktop gradient of a built-in theme
    /// ([`waystep_render::Theme::desktop_gradient`]).
    Gradient(&'static str),
    /// The desktop of a Window Maker theme (`WorkspaceBack`): a flat
    /// color, a gradient or an image. Drawn at the output's scale.
    Theme(waystep_render::Texture),
}

impl BackdropSource {
    /// First part of the cache key. A NUL byte cannot appear in a path
    /// read from the configuration, so a gradient never collides with an
    /// image.
    fn key(&self) -> String {
        match self {
            BackdropSource::Image(path) => path.clone(),
            BackdropSource::Gradient(name) => format!("\0gradient:{name}"),
            // One theme at a time: `set_theme` empties the cache.
            BackdropSource::Theme(_) => "\0theme".to_owned(),
        }
    }

    /// Pixmap of `w`×`h` physical pixels at output scale `scale`; runs on
    /// the decoding thread.
    fn render(&self, w: u32, h: u32, scale: f64) -> Option<Pixmap> {
        match self {
            BackdropSource::Image(path) => {
                let p = waystep_render::icon::open_image(std::path::Path::new(path))
                    .and_then(|p| waystep_render::icon::cover(&p, w, h));
                if p.is_none() {
                    tracing::warn!(%path, "wallpaper not readable");
                }
                p
            }
            BackdropSource::Gradient(name) => waystep_render::gradient_pixmap(
                &waystep_render::Theme::desktop_gradient(name),
                w,
                h,
            ),
            BackdropSource::Theme(texture) => waystep_render::texture_pixmap(texture, w, h, scale),
        }
    }
}

/// Theme whose colors the desktop gradient takes, `None` with
/// `background "plain"`.
///
/// A distribution theme (Fedora, Debian…) gives its own colors, even on
/// another distribution: choosing the Ubuntu theme on Arch gives an
/// Ubuntu desktop. The themes tied to no distribution (NeXT, the default,
/// and brushed metal) take the colors of the installed distribution
/// (`/etc/os-release`), and when it has no theme, the neutral gradient.
fn desktop_gradient_theme(state: &Waystep) -> Option<&'static str> {
    if state.config.background == waystep_config::Background::Plain {
        return None;
    }
    let name = state.config.theme.as_str();
    let ours = waystep_render::Theme::NAMES
        .iter()
        .copied()
        .find(|n| *n == name)
        .unwrap_or("next");
    let tied = waystep_render::Theme::built_in(ours).is_some_and(|t| t.distro_id.is_some());
    if tied {
        return Some(ours);
    }
    let os = os_release();
    Some(
        waystep_render::Theme::of_distribution(os.id.as_deref(), os.id_like.as_deref())
            .unwrap_or(ours),
    )
}

/// `~/…` in a configured path: the home directory (the configuration is
/// not read by a shell).
fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_owned(),
    }
}

/// Key of a prepared wallpaper: source ([`BackdropSource::key`]), physical
/// width and height, scale bits.
pub type BackdropKey = (String, i32, i32, u64);

/// Prepares a wallpaper on a thread of its own (decoding an image, or
/// drawing a gradient); the result comes back to the event loop through a
/// calloop channel, created on first use, which stores it and asks for a
/// redraw.
fn decode_backdrop(
    state: &mut Waystep,
    key: BackdropKey,
    source: BackdropSource,
    w: u32,
    h: u32,
    scale: f64,
) {
    use smithay::reexports::calloop::channel::{channel, Event};
    if state.backdrop_tx.is_none() {
        let (tx, rx) = channel::<(BackdropKey, Option<Pixmap>)>();
        let inserted = state.loop_handle.insert_source(rx, |event, _, state| {
            if let Event::Msg((key, pixmap)) = event {
                // Still wanted (no configuration change in between)?
                if let Some(slot) = state.backdrops.get_mut(&key) {
                    *slot = pixmap.map(|p| cached((), &p));
                    state.full_redraw = 2;
                    crate::udev::wake(state);
                }
            }
        });
        if let Err(err) = inserted {
            tracing::warn!(%err, "wallpaper channel");
            return;
        }
        state.backdrop_tx = Some(tx);
    }
    let Some(tx) = state.backdrop_tx.clone() else {
        return;
    };
    std::thread::spawn(move || {
        let _ = tx.send((key, source.render(w, h, scale)));
    });
}

/// Elements of the layer-shell surfaces of one level, front to back.
///
/// The wlr-layer-shell protocol lets a client (task bar, wallpaper,
/// notification) place a surface on one of an output's four fixed levels,
/// outside the window stack. `layers_on` gives the already-placed surfaces;
/// their position is converted to physical pixels relative to the output and
/// Smithay produces the elements (subsurfaces and popups included) thanks to
/// the `AsRenderElements` trait.
fn layer_elements<R>(
    state: &Waystep,
    renderer: &mut R,
    output: &Output,
    level: Layer,
    scale: f64,
    elements: &mut Vec<WaystepElement<R>>,
) where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let Some(out_geo) = state.space.output_geometry(output) else {
        return;
    };
    for placed in state.layers_on(output, level) {
        let loc: Point<i32, Physical> =
            (placed.geometry.loc - out_geo.loc).to_physical_precise_round(scale);
        elements.extend(placed.layer.render_elements::<WaystepElement<R>>(
            renderer,
            loc,
            Scale::from(scale),
            1.0,
        ));
    }
}

/// Elements of a window (frame included), appended to `elements`.
///
/// The frame (title bar at the top, resize bar at the bottom) is only drawn
/// for windows with server-side decorations (SSD); the others draw their own
/// decorations. A shaded window only shows its title bar. As for the whole
/// list, the frame elements come before the window's contents.
///
/// `elements` is passed as `&mut Vec<…>`: the function appends to the
/// caller's list instead of returning a new one, which avoids allocations
/// for every window.
fn window_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    window: &smithay::desktop::Window,
    out_geo: Rectangle<i32, Logical>,
    scale: f64,
    focused: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    elements: &mut Vec<WaystepElement<R>>,
) where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let output_loc = out_geo.loc;
    let Some(loc) = state.space.element_location(window) else {
        return;
    };
    // `window_data` returns the window's Waystep data, shared through a
    // `RefCell`: `borrow()` reads it, `borrow_mut()` modifies it. The
    // `RefCell` checks these borrows at runtime (not at compile time), which
    // allows modifying data reachable from several places; a double mutable
    // borrow would cause a panic.
    let shaded = window_data(window).borrow().shaded;
    let ssd = state.decorated(window);

    // A window entirely outside this output is not rendered on it.
    // The tested area is the union of the frame (bars included) and the
    // window's bounding box (popups and shadows included).
    let size = window.geometry().size;
    let (th, rh) = state.decoration_heights(window);
    let framed = Rectangle::new(
        (loc.x, loc.y - th).into(),
        (size.w, size.h + th + rh).into(),
    );
    let visible = state
        .space
        .element_bbox(window)
        .map_or(framed, |b| b.merge(framed));
    if !visible.overlaps(out_geo) {
        return;
    }

    // Server-side frame. The title bar depends on the width, the title, the
    // focus and the scale (see `DecoKey`); the resize bar only on the width
    // and the scale. Each has a per-scale cache, updated by `upsert`. The
    // `&mut *data` turns the `RefCell` guard into a plain reference, so that
    // its two caches can be borrowed separately.
    if ssd {
        if let Some(frame) = state.frame(window) {
            let (title, _) = title_and_app_id(window);
            let (hide_miniaturize, hide_close) = {
                let d = window_data(window).borrow();
                (d.no_miniaturize_button, d.no_close_button)
            };
            let key = DecoKey {
                width: frame.title.size.w,
                title,
                focused: focused.is_some() && toplevel_surface(window).as_ref() == focused,
                scale,
                hide_miniaturize,
                hide_close,
            };
            let mut data = window_data(window).borrow_mut();
            let data = &mut *data;
            let ti = upsert(
                &mut data.title_cache,
                |k| k.scale == scale,
                &key,
                || {
                    waystep_render::titlebar(
                        &state.theme,
                        &mut state.text,
                        key.width as f64,
                        scale,
                        &key.title,
                        TitlebarState {
                            focused: key.focused,
                            hide_miniaturize: key.hide_miniaturize,
                            hide_close: key.hide_close,
                        },
                    )
                },
            );
            elements.extend(element(
                renderer,
                &data.title_cache[ti],
                frame.title.loc,
                output_loc,
                (frame.title.size.w, frame.title.size.h),
                scale,
            ));
            // No resizebar drawn (`no-resizebar`): the rectangle is
            // already empty (see `decoration_heights`), we skip the whole
            // upload for cleanliness.
            if !shaded && !data.no_resizebar {
                let rkey = (frame.resize.size.w, scale);
                let ri = upsert(
                    &mut data.resize_cache,
                    |k| k.1 == scale,
                    &rkey,
                    || waystep_render::resizebar(&state.theme, rkey.0 as f64, scale),
                );
                elements.extend(element(
                    renderer,
                    &data.resize_cache[ri],
                    frame.resize.loc,
                    output_loc,
                    (frame.resize.size.w, frame.resize.size.h),
                    scale,
                ));
            }
        }
    }

    // Window contents. A window's geometry may not start at the corner of
    // its buffer (shadows drawn by the client): `geometry().loc` is
    // subtracted so that the useful part lands at position `loc` in the
    // space.
    if !shaded {
        let render_loc: Point<i32, Physical> =
            (loc - window.geometry().loc - output_loc).to_physical_precise_round(scale);
        elements.extend(window.render_elements::<WaystepElement<R>>(
            renderer,
            render_loc,
            Scale::from(scale),
            1.0,
        ));
    }
}

/// Tells a surface tree the output's preferred scale
/// (`wp-fractional-scale-v1` and `wl_surface.preferred_buffer_scale`).
///
/// Two protocols coexist: the fractional scale (1.5, 1.25…) for clients
/// that support it, and the core Wayland integer scale for the others,
/// which then draw at the next integer up and let the compositor scale
/// down. Both are sent to every surface of the tree (main surface and
/// subsurfaces).
pub fn send_preferred_scale(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    scale: smithay::output::Scale,
    transform: Transform,
) {
    use smithay::wayland::{
        compositor::{send_surface_state, with_surface_tree_downward, TraversalAction},
        fractional_scale::with_fractional_scale,
    };
    let fractional = scale.fractional_scale();
    let integer = scale.integer_scale();
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |surface, states, _| {
            with_fractional_scale(states, |fs| fs.set_preferred_scale(fractional));
            send_surface_state(surface, states, integer, transform);
        },
        |_, _, _| true,
    );
}

/// Like [`send_preferred_scale`], for a window and all its popups.
///
/// `Window::with_surfaces` already walks all the surfaces tied to the
/// window; the two settings just need to be applied to each.
pub fn send_window_preferred_scale(
    window: &smithay::desktop::Window,
    scale: smithay::output::Scale,
    transform: Transform,
) {
    use smithay::wayland::{
        compositor::send_surface_state, fractional_scale::with_fractional_scale,
    };
    let fractional = scale.fractional_scale();
    let integer = scale.integer_scale();
    window.with_surfaces(|surface, states| {
        with_fractional_scale(states, |fs| fs.set_preferred_scale(fractional));
        send_surface_state(surface, states, integer, transform);
    });
}

/// Cursor elements (to be placed in front of everything else) for the TTY
/// backend.
///
/// On TTY/DRM, Waystep drives the graphics card directly and therefore has
/// to draw the pointer itself (under winit, the host system takes care of
/// it). Also used by screen capture when the client asks for the cursor.
/// Empty list if the pointer is not on this output or if the cursor is
/// hidden.
///
/// Three possible states, set by clients: hidden; a surface provided by the
/// client (with its hotspot, i.e. the pixel that "points"); or a named
/// cursor ("default", "text"…) taken from the cursor theme. The
/// `Kind::Cursor` kind lets the backend put it on a dedicated hardware plane
/// when possible.
pub fn cursor_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    output: &Output,
) -> Vec<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
    use smithay::utils::IsAlive;

    let Some(out_geo) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let Some(pointer) = state.seat.get_pointer() else {
        return Vec::new();
    };
    let pos = pointer.current_location();
    if !out_geo.to_f64().contains(pos) {
        return Vec::new();
    }
    let scale = output.current_scale().fractional_scale();
    let local = pos - out_geo.loc.to_f64();

    // A client that provided the cursor surface may have exited: fall back
    // to the default named cursor.
    if let CursorImageStatus::Surface(surface) = &state.cursor_status {
        if !surface.alive() {
            state.cursor_status = CursorImageStatus::default_named();
        }
    }
    match state.cursor_status.clone() {
        CursorImageStatus::Hidden => Vec::new(),
        // Cursor provided by the client: the hotspot is stored in the
        // surface's data, behind a `Mutex` (mutual exclusion lock).
        // `lock().unwrap()` takes the lock and stops the program if another
        // thread panicked while holding it.
        CursorImageStatus::Surface(surface) => {
            let hotspot = smithay::wayland::compositor::with_states(&surface, |states| {
                states
                    .data_map
                    .get::<std::sync::Mutex<CursorImageAttributes>>()
                    .map(|a| a.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let loc: Point<i32, Physical> =
                (local - hotspot.to_f64()).to_physical(scale).to_i32_round();
            render_elements_from_surface_tree(
                renderer,
                &surface,
                loc,
                Scale::from(scale),
                1.0,
                Kind::Cursor,
            )
            .into_iter()
            .map(WaystepElement::Surface)
            .collect()
        }
        // Named cursor: the image is loaded (and cached by `cursor.rs`) at
        // the desired physical size; its hotspot is in physical pixels. The
        // logical size is derived by dividing by the scale, so that Smithay
        // does not stretch it.
        CursorImageStatus::Named(icon) => {
            let size_px = (crate::cursor::logical_size() as f64 * scale).round() as u32;
            let img = state.cursors.get(icon.name(), size_px);
            let loc: Point<f64, Physical> = local.to_physical(scale)
                - Point::<f64, Physical>::from((img.hotspot.0 as f64, img.hotspot.1 as f64));
            let logical = Size::<i32, Logical>::from((
                (img.size.0 as f64 / scale).round() as i32,
                (img.size.1 as f64 / scale).round() as i32,
            ));
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                loc.to_i32_round::<i32>().to_f64(),
                &img.buffer,
                None,
                Some(Rectangle::from_size(
                    (img.size.0 as f64, img.size.1 as f64).into(),
                )),
                Some(logical),
                Kind::Cursor,
            )
            .ok()
            .map(WaystepElement::Memory)
            .into_iter()
            .collect()
        }
    }
}

/// After rendering an output: frame callbacks and preferred scale for the
/// windows and dock-apps it shows.
///
/// A Wayland client that animates its contents asks for a "frame callback":
/// a notification meaning "now is the time to draw the next frame". The
/// compositor sends it after displaying the frame, which paces clients on
/// the screen's rhythm and keeps a hidden application from drawing for
/// nothing. The preferred scale is sent at the same time, in case the
/// surface's output or its scale changed.
///
/// Only surfaces visible on this output are notified: the lock surface if
/// the session is locked, otherwise dock-apps (primary output), layer-shell
/// surfaces and windows that overlap the output. The closure
/// `|_, _| Some(output.clone())` tells Smithay that each surface's primary
/// output is this one.
pub fn post_render(state: &mut Waystep, output: &Output) {
    let scale = output.current_scale();
    let transform = output.current_transform();
    let now = state.start_time.elapsed();
    let primary = state.space.outputs().next() == Some(output);
    if state.is_locked() {
        if let Some(lock) = state.lock_surface_for(output) {
            send_preferred_scale(lock.wl_surface(), scale, transform);
            smithay::desktop::utils::send_frames_surface_tree(
                lock.wl_surface(),
                output,
                now,
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
        // The screens no longer show anything else: the client may know it.
        state.confirm_lock(output);
        return;
    }
    if primary {
        for surface in state.dockapps.iter().filter_map(|d| d.surface()) {
            send_preferred_scale(&surface, scale, transform);
            smithay::desktop::utils::send_frames_surface_tree(
                &surface,
                output,
                now,
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
    }
    for level in [Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background] {
        for placed in state.layers_on(output, level) {
            placed.layer.with_surfaces(|surface, states| {
                use smithay::wayland::{
                    compositor::send_surface_state, fractional_scale::with_fractional_scale,
                };
                with_fractional_scale(states, |fs| {
                    fs.set_preferred_scale(scale.fractional_scale())
                });
                send_surface_state(surface, states, scale.integer_scale(), transform);
            });
            placed
                .layer
                .send_frame(output, now, Some(std::time::Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
        }
    }
    let out_geo = state.space.output_geometry(output);
    for window in state.space.elements() {
        let on_output = match (state.space.element_geometry(window), out_geo) {
            (Some(w), Some(o)) => w.overlaps(o),
            _ => false,
        };
        if !on_output {
            continue;
        }
        send_window_preferred_scale(window, scale, transform);
        window.send_frame(output, now, Some(std::time::Duration::ZERO), |_, _| {
            Some(output.clone())
        });
    }
}

// Unit tests. `#[cfg(test)]` compiles this module only for `cargo test`;
// `use super::*` imports the whole parent module, including its private
// functions. Each function marked `#[test]` is run by the test runner, and
// fails if an `assert_eq!` does not hold.
#[cfg(test)]
mod tests {
    use super::*;

    /// Reading os-release: double or single quotes removed, `ID` not
    /// confused with `ID_LIKE`, and a missing `LOGO` given as `None`.
    #[test]
    fn os_release_fields() {
        let os = parse_os_release("NAME=\"Arch Linux\"\nID=arch\nID_LIKE=\nLOGO=archlinux-logo\n");
        assert_eq!(os.id.as_deref(), Some("arch"));
        assert_eq!(os.id_like, None);
        assert_eq!(os.logo.as_deref(), Some("archlinux-logo"));
        let os = parse_os_release("ID='linuxmint'\nID_LIKE=\"ubuntu debian\"\n");
        assert_eq!(os.id.as_deref(), Some("linuxmint"));
        assert_eq!(os.id_like.as_deref(), Some("ubuntu debian"));
        assert_eq!(os.logo, None);
    }

    /// The theme names known to the configuration (`waystep_config`) and
    /// those `waystep_render` can draw are the same, in the same order: the
    /// two crates cannot diverge without this test failing.
    #[test]
    fn themes_match_the_configuration() {
        let names: Vec<&str> = waystep_config::THEMES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, waystep_render::Theme::NAMES);
    }
}
