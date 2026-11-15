// SPDX-License-Identifier: GPL-3.0-or-later
//! Construction de la liste des éléments à rendre pour une sortie, de l'avant
//! vers l'arrière : dock, appicons, puis chaque fenêtre avec son cadre.

use smithay::wayland::shell::wlr_layer::Layer;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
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

use crate::{
    shell::{title_and_app_id, toplevel_surface, window_data, Cached, DecoKey},
    Waystep,
};

/// Couleur du fond d'écran (en attendant les fonds configurables).
pub const CLEAR_COLOR: [f32; 4] = [0.33, 0.35, 0.43, 1.0];

render_elements! {
    pub WaystepElement<R> where R: ImportAll + ImportMem;
    Surface = WaylandSurfaceRenderElement<R>,
    Memory = MemoryRenderBufferRenderElement<R>,
    Solid = SolidColorRenderElement,
}

/// Téléverse un pixmap tiny-skia (RGBA prémultiplié) dans un tampon mémoire.
fn to_buffer(p: &Pixmap) -> Cached<()> {
    Cached {
        key: (),
        // ABGR8888 (DRM, petit-boutiste) = octets R, G, B, A : l'ordre de tiny-skia.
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

fn cached<K>(key: K, p: &Pixmap) -> Cached<K> {
    let c = to_buffer(p);
    Cached {
        key,
        buffer: c.buffer,
        size: c.size,
    }
}

/// Élément pour un tampon dont la taille logique est `logical` et dont les
/// pixels sont déjà à la résolution physique de la sortie.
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
    let loc: Point<i32, Physical> = (at - output_loc).to_physical_precise_round(scale);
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
    .map_err(|err| tracing::warn!(?err, "élément mémoire impossible"))
    .ok()
    .map(WaystepElement::Memory)
}

/// Met à jour l'entrée du cache correspondant à ce scale (`same_scale`) si sa
/// clé a changé, ou la crée ; renvoie son indice.
fn upsert<K: PartialEq + Clone>(
    cache: &mut Vec<Cached<K>>,
    same_scale: impl Fn(&K) -> bool,
    key: &K,
    draw: impl FnOnce() -> Pixmap,
) -> usize {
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

/// Rendu d'une tuile (avec cache par scale).
fn tile_pixmap(state: &mut Waystep, content: TileSource, scale: f64) -> Pixmap {
    let icon_px = (state.theme.tile_size * 0.75 * scale).round() as u32;
    let theme = &state.theme;
    let text = &mut state.text;
    let icons = &state.icons;
    match content {
        TileSource::Logo => match distro_logo(theme, icons, icon_px) {
            Some(i) => waystep_render::tile(theme, text, scale, TileContent::Icon(&i)),
            None => waystep_render::tile(theme, text, scale, TileContent::Logo),
        },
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
            // Nom d'icône explicite d'abord, puis recherche par application
            // (fichier .desktop, variantes du nom).
            let loaded = name
                .as_deref()
                .and_then(|n| icons.load(n, icon_px))
                .or_else(|| icons.load_for_app(&fallback, icon_px));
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

/// Logo de la distribution du thème, tel qu'installé sur le système : ses
/// noms d'icône connus, puis — si c'est la distribution qui tourne — le
/// `LOGO=` d'os-release et `distributor-logo`. Aucun logo n'est livré avec
/// Waystep.
fn distro_logo(theme: &waystep_render::Theme, icons: &icon::IconFinder, px: u32) -> Option<Pixmap> {
    let id = theme.distro_id?;
    let os = os_release();
    let running = os.0.as_deref() == Some(id);
    theme
        .logo_icons
        .iter()
        .copied()
        .chain(running.then_some(os.1.as_deref()).flatten())
        .chain(running.then_some("distributor-logo"))
        .find_map(|name| icons.load(name, px))
}

/// (`ID`, `LOGO`) de `/etc/os-release` (ou `/usr/lib/os-release`), lus une fois.
fn os_release() -> &'static (Option<String>, Option<String>) {
    static OS: std::sync::OnceLock<(Option<String>, Option<String>)> = std::sync::OnceLock::new();
    OS.get_or_init(|| {
        let text = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        parse_os_release(&text)
    })
}

fn parse_os_release(text: &str) -> (Option<String>, Option<String>) {
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim().trim_matches('"').trim_matches('\'');
            (!v.is_empty()).then(|| v.to_owned())
        })
    };
    (get("ID"), get("LOGO"))
}

/// Tuile d'un lanceur (un tiroir sans icône montre ses initiales).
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

/// Clé de cache d'une icône de rangée : (identité, lancée, cachée).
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

enum TileSource {
    Logo,
    Clip,
    App {
        icon: Option<String>,
        fallback: String,
    },
}

pub fn output_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    output: &Output,
) -> Vec<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let scale = output.current_scale().fractional_scale();
    let Some(out_geo) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let output_loc = out_geo.loc;
    let primary = state.space.outputs().next() == Some(output);
    let tile = state.theme.tile_size.round() as i32;
    let mut elements = Vec::new();

    // Applications lancées sans tuile : leur rangée d'appicons.
    if primary {
        state.refresh_app_icons();
    }

    // Session verrouillée : seulement la surface de verrouillage (ou rien).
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

    // Bulle d'aide, devant tout.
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

    // Sélecteur de fenêtres (Alt-Tab), devant tout.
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
                            icon: None,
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

    // Menus de Waystep, devant tout le reste (le plus profond d'abord).
    for i in (0..state.menus.len()).rev() {
        let rect = state.menus[i].rect;
        if !rect.overlaps(out_geo) {
            continue;
        }
        let key = (state.menus[i].highlighted, state.menus[i].scroll, scale);
        if state.menus[i].cache.as_ref().is_none_or(|c| c.key != key) {
            let view = state.menus[i].view();
            let p = waystep_render::menu(
                &state.theme,
                &mut state.text,
                scale,
                rect.size.w as f64,
                &view,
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

    // Tuile ou appicon qu'on fait glisser vers le dock, devant tout.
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
            crate::dock::DragSource::AppIcon(w) => state
                .miniaturized
                .iter()
                .find(|m| &m.window == w)
                .and_then(|m| m.cache.as_ref())
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
        };
        elements.extend(dragged);
    }

    // Aperçu d'ancrage, devant les fenêtres.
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

    // De l'avant vers l'arrière : les fenêtres au-dessus du dock (plein écran),
    // le dock et les appicons, puis les autres fenêtres.
    let focused = state.focused_window().and_then(|w| toplevel_surface(&w));
    let windows: Vec<_> = state.space.elements().rev().cloned().collect();
    let (above, below) = windows.split_at(state.windows_above_dock());
    layer_elements(
        state,
        renderer,
        output,
        Layer::Overlay,
        scale,
        &mut elements,
    );
    for window in above {
        window_elements(
            state,
            renderer,
            window,
            out_geo,
            scale,
            focused.as_ref(),
            &mut elements,
        );
    }

    layer_elements(state, renderer, output, Layer::Top, scale, &mut elements);

    if primary {
        // Dock.
        let running = state.running_ids();
        for i in 0..state.dock.len() {
            let shown = match &state.dock[i].launcher {
                _ if state.dock[i].clip => state.current_workspace,
                // Témoin « lancée » : une fenêtre de l'application existe.
                Some(l) => running.contains(&l.window_id().to_lowercase()) as usize,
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

        // Dock-apps : la surface du client par-dessus une tuile vide.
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

        // Rangées ouvertes à gauche du dock (Clip, tiroir).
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
                            icon: None,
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

        // Appicons des applications lancées sans tuile.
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
                        icon: None,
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

        // Appicons des fenêtres miniaturisées.
        for i in 0..state.miniaturized.len() {
            let stale = state.miniaturized[i]
                .cache
                .as_ref()
                .is_none_or(|c| c.key != scale);
            if stale {
                let (title, app_id) = title_and_app_id(&state.miniaturized[i].window);
                let source = TileSource::App {
                    icon: None,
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

    for window in below {
        window_elements(
            state,
            renderer,
            window,
            out_geo,
            scale,
            focused.as_ref(),
            &mut elements,
        );
    }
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

/// Éléments des surfaces layer-shell d'un niveau, de l'avant vers l'arrière.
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

/// Éléments d'une fenêtre (cadre compris), ajoutés à `elements`.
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
    let shaded = window_data(window).borrow().shaded;
    let ssd = state.decorated(window);

    // Une fenêtre entièrement hors de cette sortie n'y est pas rendue.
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

    if ssd {
        if let Some(frame) = state.frame(window) {
            let (title, _) = title_and_app_id(window);
            let key = DecoKey {
                width: frame.title.size.w,
                title,
                focused: focused.is_some() && toplevel_surface(window).as_ref() == focused,
                scale,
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
            if !shaded {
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

/// Indique à une arborescence de surfaces le scale préféré de la sortie
/// (`wp-fractional-scale-v1` et `wl_surface.preferred_buffer_scale`).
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

/// Comme [`send_preferred_scale`], pour une fenêtre et toutes ses popups.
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

/// Éléments du curseur (à placer devant tout le reste) pour le backend TTY.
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

    if let CursorImageStatus::Surface(surface) = &state.cursor_status {
        if !surface.alive() {
            state.cursor_status = CursorImageStatus::default_named();
        }
    }
    match state.cursor_status.clone() {
        CursorImageStatus::Hidden => Vec::new(),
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

/// Après le rendu d'une sortie : frame callbacks et scale préféré pour les
/// fenêtres et les dock-apps qu'elle affiche.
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
        // Les écrans ne montrent plus rien d'autre : le client peut le savoir.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_fields() {
        let (id, logo) =
            parse_os_release("NAME=\"Arch Linux\"\nID=arch\nID_LIKE=\nLOGO=archlinux-logo\n");
        assert_eq!(id.as_deref(), Some("arch"));
        assert_eq!(logo.as_deref(), Some("archlinux-logo"));
        let (id, logo) = parse_os_release("ID='linuxmint'\nID_LIKE=\"ubuntu debian\"\n");
        assert_eq!(id.as_deref(), Some("linuxmint"));
        assert_eq!(logo, None);
    }

    #[test]
    fn themes_match_the_configuration() {
        let names: Vec<&str> = waystep_config::THEMES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, waystep_render::Theme::NAMES);
    }
}
