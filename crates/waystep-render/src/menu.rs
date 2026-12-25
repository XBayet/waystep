// SPDX-License-Identifier: GPL-3.0-or-later
//! Window Maker style menus: black title bar, raised gray entries, arrow for
//! submenus, hovered entry in white.
//!
//! # Role in the whole
//!
//! The compositor's `menu` module handles the logic (menu content, opening
//! submenus, keyboard, scrolling); from it, it derives a [`MenuView`], a
//! frozen description of what to display, and passes it to the functions
//! here. This module does only two things: compute the size of a menu
//! ([`menu_size`]) and draw it ([`menu`]). Separating description and
//! drawing allows testing the rendering without a compositor.
//!
//! # Rust notions met here
//!
//! - **`String` versus `&str`**: `MenuEntryView::label` is a `String`, a text
//!   owned by the view; the view can thus be kept or copied without
//!   depending on the compositor's data.
//! - **`Option<usize>`**: the hovered entry is an optional index; `None`
//!   means no entry is hovered. It is compared directly with `== Some(i)`.
//! - **`enumerate()`**: iterates over a list while providing the index with
//!   each element, like a `for (i, x)` loop in other languages.
//! - **`continue`**: goes straight to the next element of the loop.

use std::collections::HashMap;

use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};

use crate::{
    draw::{bevel, fill, line, new_pixmap},
    text::Align,
    theme::Theme,
    to_physical, TextRenderer,
};

/// An entry as displayed.
///
/// The fields are `pub`: the compositor builds the value directly, field by
/// field. An entry is either a label (possibly with a submenu arrow,
/// possibly grayed out) or a scroll row (`scroll` set, empty label).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MenuEntryView {
    pub label: String,
    /// Opens a submenu (arrow on the right).
    pub submenu: bool,
    /// Grayed out and inactive.
    pub disabled: bool,
    /// Scroll row (upward or downward arrow) instead of an entry, when the
    /// menu does not fit on the screen.
    pub scroll: Option<ScrollArrow>,
    /// Application icon in front of the label. When one entry of a menu
    /// has one, every label moves right by the same space, so that they
    /// stay aligned.
    pub icon: Option<MenuIcon>,
}

/// Which icon an entry shows; the caller loads it (see [`menu`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MenuIcon {
    /// Freedesktop icon name or file path (`Icon=` of a `.desktop` file).
    Name(String),
    /// Application identifier or program name, matched to an icon the way
    /// dock tiles are (`IconFinder::load_for_app`).
    App(String),
}

/// Direction of a scroll row: `Up` at the top of a truncated menu, `Down`
/// at the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScrollArrow {
    Up,
    Down,
}

impl MenuEntryView {
    /// Builds a scroll row: no label, neither submenu nor grayed-out state,
    /// only an arrow.
    pub fn arrow(arrow: ScrollArrow) -> Self {
        MenuEntryView {
            label: String::new(),
            submenu: false,
            disabled: false,
            scroll: Some(arrow),
            icon: None,
        }
    }
}

/// A menu as displayed.
///
/// `highlighted` is the index, in `entries`, of the entry under the pointer
/// (or selected with the keyboard). A grayed-out entry is never shown
/// highlighted, even if its index is given.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MenuView {
    pub title: String,
    pub entries: Vec<MenuEntryView>,
    pub highlighted: Option<usize>,
}

// Layout dimensions (pt): horizontal text margin, space reserved for the
// submenu arrow, minimum and maximum width of a menu. Beyond the maximum
// width, labels are truncated with "…".
const PAD: f64 = 8.0;
const ARROW_SPACE: f64 = 18.0;
const MIN_WIDTH: f64 = 120.0;
const MAX_WIDTH: f64 = 420.0;
/// Gap between an entry's icon and its label (pt).
const ICON_GAP: f64 = 5.0;

/// Logical side of an entry's icon: the row height less a small margin.
pub fn menu_icon_size(theme: &Theme) -> f64 {
    (theme.menu_item_height - 4.0).max(8.0).round()
}

/// Space taken by the icons in front of the labels: none when no entry of
/// `view` has an icon.
fn icon_space(theme: &Theme, view: &MenuView) -> f64 {
    if view.entries.iter().any(|e| e.icon.is_some()) {
        menu_icon_size(theme) + ICON_GAP
    } else {
        0.0
    }
}

/// Logical size (width, height) of a menu.
///
/// The width is that of the longest label (title or entry) plus the
/// margins, clamped between `MIN_WIDTH` and `MAX_WIDTH`, then rounded up to
/// the next integer. The arrow space is counted for every entry, and so is
/// the icon space when one entry has an icon. The height
/// is the title bar plus one row per entry. Texts are measured at scale 1:
/// the compositor positions menus in logical units.
pub fn menu_size(theme: &Theme, text: &mut TextRenderer, view: &MenuView) -> (f64, f64) {
    let title_w = text.measure(
        &view.title,
        theme.menu_title_font_size as f32,
        &theme.menu_title_face,
    ) as f64
        + 2.0 * PAD;
    let icons = icon_space(theme, view);
    let entries_w = view
        .entries
        .iter()
        .map(|e| {
            text.measure(&e.label, theme.menu_font_size as f32, &theme.menu_face) as f64
                + 2.0 * PAD
                + ARROW_SPACE
                + icons
        })
        .fold(0.0, f64::max);
    let w = title_w.max(entries_w).clamp(MIN_WIDTH, MAX_WIDTH).ceil();
    let h = theme.title_height + view.entries.len() as f64 * theme.menu_item_height;
    (w, h)
}

/// Draws a menu of logical width `width` (see [`menu_size`]).
///
/// `icons` holds the entries' icons already loaded at their physical side
/// (`menu_icon_size × scale`); an entry whose icon is missing from it
/// keeps an empty space, so that its label stays aligned with the others.
///
/// The width is supplied by the caller (not recomputed) so that a menu keeps
/// the same width when it is redrawn after a hover. The compositor only
/// redraws the menu if the hovered entry, the scroll position or the scale
/// changes.
pub fn menu(
    theme: &Theme,
    text: &mut TextRenderer,
    scale: f64,
    width: f64,
    view: &MenuView,
    icons: &HashMap<MenuIcon, Pixmap>,
) -> Pixmap {
    let th = theme.title_height;
    let ih = theme.menu_item_height;
    let height = th + view.entries.len() as f64 * ih;
    let (w, h) = (to_physical(width, scale), to_physical(height, scale));
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    // Closure converting logical → rounded physical. It captures `scale`
    // from the enclosing function, which saves passing it again at every
    // call.
    let px = |v: f64| (v * scale).round() as f32;
    let icon_w = px(icon_space(theme, view));

    // Title bar.
    crate::draw::fill_texture(
        &mut p,
        (0.0, 0.0, w as f32, px(th)),
        theme.title_focused,
        theme
            .menu_title_texture
            .as_ref()
            .or(theme.title_focused_texture.as_ref()),
        scale,
    );
    text.draw_aligned(
        &mut p,
        &view.title,
        (theme.menu_title_font_size * scale) as f32,
        &theme.menu_title_face,
        theme.title_focused_text,
        px(PAD),
        (w as f32 - 2.0 * px(PAD)).max(0.0),
        px(th) / 2.0,
        Align::Left,
    );

    // One row per entry. The physical height of each row is computed as the
    // difference of two rounded positions: at a fractional scale, rows are
    // then one pixel taller or shorter, but follow each other without gap
    // or overlap.
    for (i, entry) in view.entries.iter().enumerate() {
        let y = px(th + i as f64 * ih);
        let y_next = px(th + (i + 1) as f64 * ih);
        let ih_px = y_next - y;
        // Row colors: highlighted, grayed out or normal.
        let highlighted = view.highlighted == Some(i) && !entry.disabled;
        let (bg, fg) = if highlighted {
            (theme.menu_highlight, theme.menu_highlight_text)
        } else if entry.disabled {
            (theme.widget, theme.menu_disabled_text)
        } else {
            (theme.widget, theme.menu_text)
        };
        fill(&mut p, 0.0, y, w as f32, ih_px, bg);
        bevel(&mut p, 0.0, y, w as f32, ih_px, t, theme);
        if let Some(arrow) = entry.scroll {
            // Centered triangle, pointing up or down. `dir` is -1 or 1 and
            // flips the shape: the base is on the side opposite the tip. A
            // scroll row has no label, hence the `continue` that skips the
            // rest.
            let s = px(ih * 0.4);
            let (cx, cy) = (w as f32 / 2.0, y + ih_px / 2.0);
            let dir = if arrow == ScrollArrow::Up { -1.0 } else { 1.0 };
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s, cy - dir * s * 0.5);
            pb.line_to(cx + s, cy - dir * s * 0.5);
            pb.line_to(cx, cy + dir * s * 0.5);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(fg.skia());
                paint.anti_alias = true;
                p.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            continue;
        }
        // Left-aligned label; if there is a submenu arrow, the available
        // width is reduced accordingly so that truncated text does not run
        // under it.
        let arrow_w = if entry.submenu { px(ARROW_SPACE) } else { 0.0 };
        // Icon centred in its square, vertically centred in the row; a
        // grayed-out entry's icon is drawn faded.
        if let Some(icon) = entry.icon.as_ref().and_then(|i| icons.get(i)) {
            let side = px(menu_icon_size(theme));
            let x = px(PAD) + (side - icon.width() as f32) / 2.0;
            let iy = y + (ih_px - icon.height() as f32) / 2.0;
            let paint = PixmapPaint {
                opacity: if entry.disabled { 0.4 } else { 1.0 },
                ..PixmapPaint::default()
            };
            p.draw_pixmap(
                x.round() as i32,
                iy.round() as i32,
                icon.as_ref(),
                &paint,
                Transform::identity(),
                None,
            );
        }
        text.draw_aligned(
            &mut p,
            &entry.label,
            (theme.menu_font_size * scale) as f32,
            &theme.menu_face,
            fg,
            px(PAD) + icon_w,
            (w as f32 - 2.0 * px(PAD) - arrow_w - icon_w).max(0.0),
            y + ih_px / 2.0,
            Align::Left,
        );
        if entry.submenu {
            // Triangle pointing right.
            let s = px(ih * 0.35);
            let cx = w as f32 - px(PAD) - s * 0.5;
            let cy = y + ih_px / 2.0;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s * 0.5, cy - s * 0.5);
            pb.line_to(cx + s * 0.5, cy);
            pb.line_to(cx - s * 0.5, cy + s * 0.5);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(fg.skia());
                paint.anti_alias = true;
                p.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
    // Black edge around the menu, drawn last so that it covers the edges of
    // the rows.
    let black = theme.widget_black;
    fill(&mut p, 0.0, 0.0, w as f32, t, black);
    fill(&mut p, 0.0, h as f32 - t, w as f32, t, black);
    fill(&mut p, 0.0, 0.0, t, h as f32, black);
    fill(&mut p, w as f32 - t, 0.0, t, h as f32, black);
    p
}

// Menu rendering test: computed size, highlight, background and title
// colors, and scroll arrow.
#[cfg(test)]
mod tests {
    use super::*;

    /// Menu of `n` entries "Entry 0", "Entry 1"…; the first one opens a
    /// submenu.
    fn view(n: usize, highlighted: Option<usize>) -> MenuView {
        MenuView {
            title: "Waystep".into(),
            entries: (0..n)
                .map(|i| MenuEntryView {
                    label: format!("Entry {i}"),
                    submenu: i == 0,
                    disabled: false,
                    scroll: None,
                    icon: None,
                })
                .collect(),
            highlighted,
        }
    }

    /// Checks at scale 2 that the physical size is twice the logical size
    /// and that each area has the right color. Pixels are read 20 pt from
    /// the right edge, far from the left-aligned labels. A second part
    /// checks that a scroll row does show its (black) arrow at its center.
    #[test]
    fn size_and_highlight() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let v = view(3, Some(1));
        let (w, h) = menu_size(&theme, &mut text, &v);
        assert!((MIN_WIDTH..=MAX_WIDTH).contains(&w));
        assert_eq!(h, theme.title_height + 3.0 * theme.menu_item_height);
        let p = menu(&theme, &mut text, 2.0, w, &v, &HashMap::new());
        assert_eq!(p.height(), (h * 2.0) as u32);
        // Middle of the 2nd entry (hovered): white; 3rd: widget gray.
        let at = |y: f64| {
            let c = p
                .pixel(((w - 20.0) * 2.0) as u32, (y * 2.0) as u32)
                .unwrap();
            (c.red(), c.green(), c.blue())
        };
        let ih = theme.menu_item_height;
        let mid = |i: f64| theme.title_height + i * ih + ih / 2.0 - 3.0;
        assert_eq!(at(mid(1.0)), (255, 255, 255));
        let wd = theme.widget;
        assert_eq!(at(mid(2.0)), (wd.0, wd.1, wd.2));
        // Black title.
        assert_eq!(at(2.0), (0, 0, 0));

        // Scroll row: black arrow at the center.
        let mut v = view(2, None);
        v.entries.push(MenuEntryView::arrow(ScrollArrow::Down));
        let p = menu(&theme, &mut text, 1.0, w, &v, &HashMap::new());
        let y = (theme.title_height + 2.5 * theme.menu_item_height) as u32;
        let c = p.pixel((w / 2.0) as u32, y).unwrap();
        assert_eq!((c.red(), c.green(), c.blue()), (0, 0, 0));
    }

    /// An entry's icon is drawn in front of its label, the menu widens by
    /// the icon space, and an entry whose icon did not load keeps the
    /// space empty.
    #[test]
    fn icons_in_front_of_labels() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        // A label long enough for the width to exceed `MIN_WIDTH`.
        let mut plain = view(2, None);
        plain.entries[1].label = "An application with a long name".into();
        let mut with = plain.clone();
        with.entries[1].icon = Some(MenuIcon::App("red".into()));
        with.entries[0].icon = Some(MenuIcon::App("missing".into()));
        let (w0, _) = menu_size(&theme, &mut text, &plain);
        let (w1, _) = menu_size(&theme, &mut text, &with);
        let space = menu_icon_size(&theme) + ICON_GAP;
        assert!(w0 > MIN_WIDTH, "{w0}");
        assert!((w1 - w0 - space).abs() <= 1.0, "{w0} {w1}");
        let side = menu_icon_size(&theme) as u32;
        let mut red = Pixmap::new(side, side).unwrap();
        red.fill(resvg::tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let icons = HashMap::from([(MenuIcon::App("red".into()), red)]);
        let p = menu(&theme, &mut text, 1.0, w1, &with, &icons);
        let ih = theme.menu_item_height;
        let cx = (PAD + side as f64 / 2.0) as u32;
        let row = |i: f64| (theme.title_height + i * ih + ih / 2.0) as u32;
        let c = p.pixel(cx, row(1.0)).unwrap();
        assert_eq!((c.red(), c.green(), c.blue()), (255, 0, 0));
        let c = p.pixel(cx, row(0.0)).unwrap();
        let wd = theme.widget;
        assert_eq!((c.red(), c.green(), c.blue()), (wd.0, wd.1, wd.2));
    }
}
