// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing elements shared by dock-apps: recessed screen, text, gauges,
//! history graphs. All coordinates are in points (pt) inside the tile
//! (64×64 pt); the [`Painter`] converts them to physical pixels and snaps
//! them to the pixel grid, for a crisp result at any scale.
//!
//! This module complements the SDK (`lib.rs`): in
//! [`DockApp::draw`](crate::DockApp::draw) a dock-app receives a `Pixmap`
//! and the scale factor, creates a [`Painter`] on it, then calls its
//! methods (`screen`, `text`, `bar`, `graph`…) with coordinates in points.
//! The *scale* is the ratio between physical pixels and logical points
//! (2.0 on a typical 4K screen); rounding edges to the pixel avoids blurry
//! lines at 1.5×. Text is delegated to the `TextRenderer` of
//! `waystep-render`.
//!
//! Rust notions met here: inline submodule (`pub mod color { … }`),
//! constants (`const`), a struct that *borrows* data (`Painter<'a>`, with
//! a lifetime), `impl Trait` as argument and return type, `VecDeque`
//! (double-ended queue), unit tests with closures (`FnOnce`).

use std::collections::VecDeque;

use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};
use waystep_render::{theme::Rgba, Align, TextRenderer};

/// Shared palette: a dark LCD screen, in the manner of the original
/// dock-apps.
///
/// Module defined inline (between braces) rather than in a separate file:
/// dock-apps write `widgets::color::INK`.
pub mod color {
    use waystep_render::theme::Rgba;

    /// Background of the recessed screen.
    pub const SCREEN: Rgba = Rgba::rgb(24, 28, 34);
    /// Shadow side of the bevel (top and left).
    pub const BEZEL_DARK: Rgba = Rgba::rgb(60, 60, 60);
    /// Lit side of the bevel (bottom and right).
    pub const BEZEL_LIGHT: Rgba = Rgba::rgb(235, 235, 235);
    /// Main value.
    pub const INK: Rgba = Rgba::rgb(130, 220, 255);
    /// Labels and secondary values.
    pub const DIM: Rgba = Rgba::rgb(200, 204, 210);
    /// Gauge background, tick marks.
    pub const TRACK: Rgba = Rgba::rgb(46, 54, 64);
    /// Alert levels, see [`level_color`](super::level_color).
    pub const GREEN: Rgba = Rgba::rgb(120, 230, 140);
    pub const AMBER: Rgba = Rgba::rgb(255, 190, 90);
    pub const RED: Rgba = Rgba::rgb(255, 110, 100);
}

/// Rectangular area in pt.
///
/// `Copy` lets it be passed by value without moving it: it remains usable
/// after the call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

/// Frame of the recessed screen, in pt.
pub const SCREEN: Area = Area {
    x: 4.0,
    y: 4.0,
    w: 56.0,
    h: 56.0,
};
/// Usable area inside the recessed screen, after the bevel and a small
/// margin: this is where the dock-app places its content.
pub const INNER: Area = Area {
    x: 7.0,
    y: 6.0,
    w: 50.0,
    h: 52.0,
};

/// Alert color for a usage ratio (0 to 1): green, amber, red.
///
/// Thresholds: red from 90 %, amber from 70 %, green below.
pub fn level_color(fraction: f32) -> Rgba {
    if fraction >= 0.9 {
        color::RED
    } else if fraction >= 0.7 {
        color::AMBER
    } else {
        color::GREEN
    }
}

/// Bounded history of normalized values (0 to 1), most recent last.
///
/// Used by graphs ([`Painter::graph`]): a dock-app pushes a measurement
/// into it at each `tick`. A `VecDeque` allows appending at the end and
/// removing at the front in constant time, which suits a sliding window.
#[derive(Debug, Clone)]
pub struct History {
    cap: usize,
    values: VecDeque<f32>,
}

impl History {
    /// Empty history with capacity `cap` (at least 1).
    pub fn new(cap: usize) -> Self {
        History {
            cap: cap.max(1),
            values: VecDeque::new(),
        }
    }

    /// Adds a value; the oldest one is dropped when capacity is reached. A
    /// negative value becomes 0, and so does a non-finite one (NaN,
    /// infinity), so as not to distort the drawing.
    pub fn push(&mut self, v: f32) {
        if self.values.len() == self.cap {
            self.values.pop_front();
        }
        self.values
            .push_back(if v.is_finite() { v.max(0.0) } else { 0.0 });
    }

    /// Number of stored values (at most the capacity).
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// True as long as no value has been pushed.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Values from oldest to most recent.
    ///
    /// `impl DoubleEndedIterator<…> + '_`: we return "an iterator that can
    /// be walked in both directions" without naming its exact type; `'_`
    /// says it borrows the history. `copied()` yields `f32`s instead of
    /// references.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = f32> + '_ {
        self.values.iter().copied()
    }

    /// Largest value, or 0 if the history is empty. Useful to scale a
    /// graph to its maximum.
    pub fn max(&self) -> f32 {
        self.values.iter().copied().fold(0.0, f32::max)
    }
}

/// Draws into a tile's pixmap, in pt.
///
/// The `Painter` owns neither the image nor the text engine: it *borrows*
/// them mutably (`&'a mut`). The `'a` lifetime guarantees it does not
/// outlive what it borrows; so it is created in `draw` and disappears at
/// the end of the call. Meanwhile, nobody else can modify the image (the
/// exclusivity rule of `&mut`).
pub struct Painter<'a> {
    canvas: &'a mut Pixmap,
    scale: f32,
    text: &'a mut TextRenderer,
}

impl<'a> Painter<'a> {
    /// Prepares drawing on `canvas` at factor `scale` (the one received by
    /// `draw`).
    pub fn new(canvas: &'a mut Pixmap, scale: f64, text: &'a mut TextRenderer) -> Self {
        Painter {
            canvas,
            scale: scale as f32,
            text,
        }
    }

    /// Physical edge (px) matching a coordinate in pt.
    fn px(&self, pt: f32) -> f32 {
        (pt * self.scale).round()
    }

    /// Thickness of a thin line: 1 pt, never less than one pixel.
    fn hairline(&self) -> f32 {
        self.scale.round().max(1.0)
    }

    /// Filled rectangle, edges snapped to pixels.
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        let (x0, y0) = (self.px(x), self.px(y));
        let (x1, y1) = (self.px(x + w), self.px(y + h));
        self.rect_px(x0, y0, x1 - x0, y1 - y0, c);
    }

    /// Filled rectangle in physical pixels, already rounded. A rectangle of
    /// zero or negative size is ignored (`from_xywh` returns `None`).
    fn rect_px(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        if let Some(r) = Rect::from_xywh(x, y, w, h) {
            let mut paint = Paint::default();
            paint.set_color(c.skia());
            self.canvas
                .fill_rect(r, &paint, Transform::identity(), None);
        }
    }

    /// Recessed LCD screen filling the tile; returns the usable area.
    ///
    /// The background is filled, then the bevel is drawn with a thin line:
    /// dark at the top and left, light at the bottom and right, which gives
    /// the effect of a sunken screen (light coming from the top left).
    pub fn screen(&mut self) -> Area {
        let Area { x, y, w, h } = SCREEN;
        let t = self.hairline();
        let (x0, y0) = (self.px(x), self.px(y));
        let (w0, h0) = (self.px(x + w) - x0, self.px(y + h) - y0);
        self.rect_px(x0, y0, w0, h0, color::SCREEN);
        self.rect_px(x0, y0, w0, t, color::BEZEL_DARK);
        self.rect_px(x0, y0, t, h0, color::BEZEL_DARK);
        self.rect_px(x0, y0 + h0 - t, w0, t, color::BEZEL_LIGHT);
        self.rect_px(x0 + w0 - t, y0, t, h0, color::BEZEL_LIGHT);
        INNER
    }

    /// Text within `[x, x+w]`, vertically centered on `center_y`.
    ///
    /// All sizes are converted to pixels before being handed to the
    /// `TextRenderer`. The `#[allow(…)]` attribute silences the warning of
    /// Clippy (the style linter) about the number of parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        s: &str,
        size: f32,
        bold: bool,
        c: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
        align: Align,
    ) {
        self.text.draw_aligned(
            self.canvas,
            s,
            size * self.scale,
            bold,
            c,
            x * self.scale,
            w * self.scale,
            center_y * self.scale,
            align,
        );
    }

    /// Does the text fit in `w` pt without being truncated?
    pub fn fits(&mut self, s: &str, size: f32, bold: bool, w: f32) -> bool {
        self.text.measure(s, size * self.scale, bold) <= w * self.scale
    }

    /// Largest size from `sizes` (in decreasing order) at which `s` fits in
    /// `w` pt; the last one if none fits (the text will be truncated).
    ///
    /// If `sizes` is empty, 7 pt by default.
    pub fn fitting_size(&mut self, s: &str, sizes: &[f32], bold: bool, w: f32) -> f32 {
        sizes
            .iter()
            .copied()
            .find(|size| self.fits(s, *size, bold, w))
            .or(sizes.last().copied())
            .unwrap_or(7.0)
    }

    /// Horizontal gauge: dark track, fill proportional to `fraction`.
    ///
    /// `fraction` is clamped to 0..=1 (a non-finite value counts as 0). The
    /// filled length is computed in whole pixels from the already rounded
    /// edges of the track, so it stays proportional at any scale.
    pub fn bar(&mut self, x: f32, y: f32, w: f32, h: f32, fraction: f32, c: Rgba) {
        let f = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.rect(x, y, w, h, color::TRACK);
        let (x0, x1) = (self.px(x), self.px(x + w));
        let mut fill = ((x1 - x0) * f).round();
        // A non-zero value is always visible.
        if f > 0.0 {
            fill = fill.max(self.hairline());
        }
        let (y0, y1) = (self.px(y), self.px(y + h));
        self.rect_px(x0, y0, fill, y1 - y0, c);
    }

    /// Vertical gauge (filled from the bottom).
    ///
    /// Same computation as [`Painter::bar`], on the vertical axis.
    pub fn vbar(&mut self, x: f32, y: f32, w: f32, h: f32, fraction: f32, c: Rgba) {
        let f = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.rect(x, y, w, h, color::TRACK);
        let (y0, y1) = (self.px(y), self.px(y + h));
        let mut fill = ((y1 - y0) * f).round();
        if f > 0.0 {
            fill = fill.max(self.hairline());
        }
        let (x0, x1) = (self.px(x), self.px(x + w));
        self.rect_px(x0, y1 - fill, x1 - x0, fill, c);
    }

    /// History graph in 1 pt columns, most recent value on the right.
    /// `values`: from oldest to most recent, in 0..=1.
    ///
    /// `values` accepts any iterator that can be walked backwards
    /// (`impl DoubleEndedIterator`), for example [`History::iter`]. It is
    /// walked from the end (`rev`) to put the most recent value against the
    /// right edge, and we stop when the area is full (`take`). Zero values
    /// leave the column empty; the others are at least one thin line high.
    pub fn graph(
        &mut self,
        area: Area,
        values: impl DoubleEndedIterator<Item = f32>,
        c: Rgba,
        background: bool,
    ) {
        let Area { x, y, w, h } = area;
        if background {
            self.rect(x, y, w, h, color::TRACK);
        }
        let (y0, y1) = (self.px(y), self.px(y + h));
        let columns = w.floor() as usize;
        for (i, v) in values.rev().take(columns).enumerate() {
            let v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if v <= 0.0 {
                continue;
            }
            let right = x + w - i as f32;
            let (cx0, cx1) = (self.px(right - 1.0), self.px(right));
            let height = ((y1 - y0) * v).round().max(self.hairline());
            self.rect_px(cx0, y1 - height, cx1 - cx0, height, c);
        }
    }

    /// Anti-aliased segment of thickness `width` pt (needles, tick marks).
    ///
    /// Unlike rectangles, slanted shapes are not snapped to pixels:
    /// anti-aliasing softens their edges.
    /// `Paint { anti_alias: true, ..Paint::default() }` builds the struct
    /// changing only one field compared with the default values.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgba) {
        let s = self.scale;
        let mut pb = PathBuilder::new();
        pb.move_to(x0 * s, y0 * s);
        pb.line_to(x1 * s, y1 * s);
        let Some(path) = pb.finish() else {
            return;
        };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(c.skia());
        let stroke = Stroke {
            width: (width * s).max(1.0),
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        self.canvas
            .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    /// Anti-aliased filled polygon (arrows, charging bolt…).
    ///
    /// `points` in pt; the polygon is closed automatically. An empty list
    /// draws nothing (`split_first` returns `None`).
    pub fn polygon(&mut self, points: &[(f32, f32)], c: Rgba) {
        let s = self.scale;
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let mut pb = PathBuilder::new();
        pb.move_to(first.0 * s, first.1 * s);
        for p in rest {
            pb.line_to(p.0 * s, p.1 * s);
        }
        pb.close();
        let Some(path) = pb.finish() else {
            return;
        };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(c.skia());
        self.canvas.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    /// Anti-aliased filled disc.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: Rgba) {
        let s = self.scale;
        let Some(path) = PathBuilder::from_circle(cx * s, cy * s, (r * s).max(0.5)) else {
            return;
        };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(c.skia());
        self.canvas.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// Rendering tests: draw into a 64 pt tile at a given scale, then read the
/// color of specific pixels.
#[cfg(test)]
mod tests {
    use super::*;

    /// Color (without alpha) of pixel `(x, y)`.
    fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }

    /// Creates a tile at the wanted scale, runs the drawing `f` on it and
    /// returns the image. `impl FnOnce(&mut Painter)` accepts any closure
    /// called once with the `Painter`.
    fn painter_test(scale: f64, f: impl FnOnce(&mut Painter)) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        let mut pixmap = Pixmap::new(px, px).unwrap();
        let mut text = TextRenderer::new();
        f(&mut Painter::new(&mut pixmap, scale, &mut text));
        pixmap
    }

    /// Capacity is respected (the oldest value leaves), order is kept and a
    /// NaN is recorded as 0.
    #[test]
    fn history_is_bounded_and_ordered() {
        let mut h = History::new(3);
        for v in [0.1, 0.2, f32::NAN, 0.4] {
            h.push(v);
        }
        assert_eq!(h.len(), 3);
        assert_eq!(h.iter().collect::<Vec<_>>(), vec![0.2, 0.0, 0.4]);
        assert_eq!(h.max(), 0.4);
    }

    /// At 1×, 1.5× and 2×, a gauge at 50 % does fill its left half: pixel
    /// rounding does not shift the proportion.
    #[test]
    fn bar_fill_is_proportional_at_every_scale() {
        for scale in [1.0, 1.5, 2.0] {
            let p = painter_test(scale, |g| g.bar(8.0, 20.0, 40.0, 4.0, 0.5, color::GREEN));
            let s = scale as f32;
            let y = (22.0 * s) as u32;
            // The left half is filled, the right half is not.
            assert_eq!(
                rgb(&p, (18.0 * s) as u32, y),
                (120, 230, 140),
                "scale {scale}"
            );
            assert_eq!(rgb(&p, (38.0 * s) as u32, y), (46, 54, 64), "scale {scale}");
        }
    }

    /// A tiny but non-zero value fills at least one pixel; a zero value
    /// fills none.
    #[test]
    fn tiny_values_stay_visible() {
        let p = painter_test(1.0, |g| g.bar(8.0, 20.0, 40.0, 4.0, 0.001, color::RED));
        assert_eq!(rgb(&p, 8, 21), (255, 110, 100));
        let p = painter_test(1.0, |g| g.bar(8.0, 20.0, 40.0, 4.0, 0.0, color::RED));
        assert_eq!(rgb(&p, 8, 21), (46, 54, 64));
    }

    /// Order of the graph's columns, at 2× (1 pt = 2 px).
    #[test]
    fn graph_puts_the_newest_value_on_the_right() {
        let area = Area {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 20.0,
        };
        let p = painter_test(2.0, |g| {
            g.graph(area, [1.0, 0.0, 0.5].into_iter(), color::INK, true)
        });
        // Last column (29..30 pt): 0.5 → bottom half only.
        assert_eq!(rgb(&p, 59, 58), (130, 220, 255));
        assert_eq!(rgb(&p, 59, 22), (46, 54, 64));
        // Second to last (28..29 pt): 0 → empty. Third to last: 1 → full.
        assert_eq!(rgb(&p, 57, 58), (46, 54, 64));
        assert_eq!(rgb(&p, 55, 22), (130, 220, 255));
    }

    /// Screen background, dark bevel on the left and light on the right,
    /// usable area inside the screen, and transparency around it.
    #[test]
    fn screen_bezel_and_inner_area() {
        let p = painter_test(2.0, |g| {
            let inner = g.screen();
            assert!(inner.x >= SCREEN.x && inner.x + inner.w <= SCREEN.x + SCREEN.w);
        });
        assert_eq!(rgb(&p, 64, 64), (24, 28, 34));
        assert_eq!(rgb(&p, 8, 60), (60, 60, 60));
        assert_eq!(rgb(&p, 119, 60), (235, 235, 235));
        // Outside the screen: transparent, the dock tile stays visible.
        assert_eq!(p.pixel(2, 2).unwrap().alpha(), 0);
    }

    /// One ratio in each of the three color ranges.
    #[test]
    fn level_colors() {
        assert_eq!(level_color(0.2), color::GREEN);
        assert_eq!(level_color(0.75), color::AMBER);
        assert_eq!(level_color(0.95), color::RED);
    }
}
